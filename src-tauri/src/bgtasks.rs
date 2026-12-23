//! Background commands: `run_shell` with `background: true`.
//!
//! The command starts and the tool returns at once, so the model is not stuck waiting on a build, a test suite, a
//! server or a slow download (and a command is not cut off at run_shell's 10-minute limit). When it ends, the model
//! is told: inside the run that is going on in that chat, if there is one; otherwise the app adds the result to the
//! chat and starts a turn (`bg_take`, Settings → Agent). Tasks belong to the app's job object, so they end with it.
use crate::util::LockExt;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncReadExt;

/// at most this many background commands at once (all chats)
const MAX_RUNNING: usize = 6;
/// output kept per task: the end of it (errors and summaries come last)
const KEEP_OUTPUT: usize = 256 * 1024;
/// output put in the note the model gets when a task ends
const NOTE_TAIL: usize = 6_000;

#[derive(Clone, Debug)]
struct End {
    code: Option<i32>,
    stopped: bool,
    secs: f64,
}

pub struct Task {
    pub id: String,
    pub chat: String,
    pub command: String,
    started: Instant,
    started_ms: u128,
    pid: u32,
    out: Mutex<String>,
    /// characters dropped from the front of `out`
    cut: AtomicU64,
    end: Mutex<Option<End>>,
    stop_asked: AtomicBool,
    /// the model has been given the result
    delivered: AtomicBool,
}

#[derive(Serialize, Clone, Debug)]
pub struct TaskInfo {
    pub id: String,
    pub command: String,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub stopped: bool,
    pub started_ms: u128,
    pub secs: f64,
    pub delivered: bool,
}

static TASKS: LazyLock<Mutex<Vec<Arc<Task>>>> = LazyLock::new(|| Mutex::new(vec![]));
static NEXT: AtomicU64 = AtomicU64::new(1);
static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn init(app: AppHandle) {
    let _ = APP.set(app);
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

fn emit(chat: &str, id: &str, state: &str) {
    if let Some(app) = APP.get() {
        let _ = app.emit("bg-task", json!({"chat_id": chat, "id": id, "state": state}));
    }
}

fn find(id: &str) -> Option<Arc<Task>> {
    let id = id.trim();
    TASKS.lk().iter().find(|t| t.id.eq_ignore_ascii_case(id)).cloned()
}

impl Task {
    fn push_out(&self, s: &str) {
        let mut o = self.out.lk();
        o.push_str(s);
        if o.len() > KEEP_OUTPUT + KEEP_OUTPUT / 4 {
            let drop = o.len() - KEEP_OUTPUT;
            let drop = (drop..o.len()).find(|i| o.is_char_boundary(*i)).unwrap_or(drop);
            o.drain(..drop);
            self.cut.fetch_add(drop as u64, Ordering::Relaxed);
        }
    }

    fn tail(&self, max: usize) -> String {
        let o = self.out.lk();
        let earlier = self.cut.load(Ordering::Relaxed) as usize;
        if o.len() <= max {
            return if earlier > 0 { format!("…[{earlier} earlier characters not kept]\n{}", o.trim_end()) } else { o.trim_end().to_string() };
        }
        let from = o.len() - max;
        let from = (from..o.len()).find(|i| o.is_char_boundary(*i)).unwrap_or(from);
        format!("…[{} earlier characters cut]\n{}", from + earlier, o[from..].trim_end())
    }

    pub fn info(&self) -> TaskInfo {
        let end = self.end.lk().clone();
        TaskInfo {
            id: self.id.clone(),
            command: self.command.clone(),
            running: end.is_none(),
            exit_code: end.as_ref().and_then(|e| e.code),
            stopped: end.as_ref().is_some_and(|e| e.stopped),
            started_ms: self.started_ms,
            secs: end.as_ref().map(|e| e.secs).unwrap_or_else(|| self.started.elapsed().as_secs_f64()),
            delivered: self.delivered.load(Ordering::SeqCst),
        }
    }

    fn status_line(&self) -> String {
        let i = self.info();
        let took = fmt_secs(i.secs);
        match (i.running, i.stopped, i.exit_code) {
            (true, _, _) => format!("{} is still running ({took} so far): `{}`", i.id, i.command),
            (false, true, _) => format!("{} was stopped after {took}: `{}`", i.id, i.command),
            (false, false, Some(c)) => format!("{} finished after {took} with exit code {c}: `{}`", i.id, i.command),
            (false, false, None) => format!("{} ended after {took} (no exit code): `{}`", i.id, i.command),
        }
    }

    /// The message the model gets when the task has ended.
    pub fn note(&self) -> Value {
        let tail = self.tail(NOTE_TAIL);
        let text = format!(
            "[Background task {}]\n{}\n\nLast output:\n{}",
            self.id,
            self.status_line(),
            if tail.is_empty() { "(no output)".to_string() } else { tail }
        );
        json!({"role":"user","content":text,"ui":{"nudge":true,"notice":"bg","task":self.id}})
    }
}

fn fmt_secs(s: f64) -> String {
    let s = s.round() as u64;
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

use crate::platform::kill_tree;

/// Start a command in the background. The returned text is the tool result the model sees.
pub fn start(ws: &Path, chat: &str, command: &str, policy: &crate::sandbox::Policy) -> Result<String, String> {
    {
        let mut all = TASKS.lk();
        // forget tasks that ended and were delivered more than an hour ago
        all.retain(|t| !(t.delivered.load(Ordering::SeqCst) && t.end.lk().is_some() && t.started.elapsed().as_secs() > 3600));
        let running = all.iter().filter(|t| t.end.lk().is_none()).count();
        if running >= MAX_RUNNING {
            return Err(format!(
                "{running} background tasks are already running (the most at once is {MAX_RUNNING}): wait for one, or stop one with task_stop."
            ));
        }
    }
    let mut c = crate::platform::shell_command(command);
    crate::platform::background(&mut c).current_dir(ws).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("could not start the command: {e}"))?;
    let pid = child.id().unwrap_or(0);
    crate::procjob::adopt(pid);
    // after adopt: the limit group nests inside the app's group (the other order is refused by Windows)
    crate::sandbox::confine_or_kill(pid, policy)?;
    let id = format!("bg-{}", NEXT.fetch_add(1, Ordering::SeqCst));
    let task = Arc::new(Task {
        id: id.clone(),
        chat: chat.to_string(),
        command: command.to_string(),
        started: Instant::now(),
        started_ms: now_ms(),
        pid,
        out: Mutex::new(String::new()),
        cut: AtomicU64::new(0),
        end: Mutex::new(None),
        stop_asked: AtomicBool::new(false),
        delivered: AtomicBool::new(false),
    });
    TASKS.lk().push(task.clone());
    let (mut so, mut se) = (child.stdout.take(), child.stderr.take());
    let t = task.clone();
    tauri::async_runtime::spawn(async move {
        async fn pump<R: tokio::io::AsyncRead + Unpin>(r: Option<R>, t: &Task, label: &str) {
            let Some(mut r) = r else { return };
            let mut buf = vec![0u8; 8192];
            let mut first = true;
            while let Ok(n) = r.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let s = String::from_utf8_lossy(&buf[..n]);
                if first && !label.is_empty() {
                    t.push_out(label);
                }
                first = false;
                t.push_out(&s);
            }
        }
        tokio::join!(pump(so.as_mut(), &t, ""), pump(se.as_mut(), &t, "\n[stderr]\n"));
        let st = child.wait().await;
        *t.end.lk() = Some(End { code: st.ok().and_then(|s| s.code()), stopped: t.stop_asked.load(Ordering::SeqCst), secs: t.started.elapsed().as_secs_f64() });
        crate::log::write("info", "agent", &format!("background task {} ended: {}", t.id, t.status_line()), None, None);
        // a run going on in this chat reads it before its next step; otherwise the app picks it up (bg_take)
        // not when the model stopped it itself: it knows, and the note would cost another turn
        if let Some(app) = APP.get().filter(|_| !t.delivered.load(Ordering::SeqCst)) {
            crate::agent::offer_note(app, &t.chat, &t.id, t.note());
        }
        emit(&t.chat, &t.id, "done");
    });
    emit(chat, &id, "running");
    Ok(format!(
        "Started background task {id}: `{command}`. It keeps running; you will be given its result automatically when it ends, so do not poll it. Meanwhile continue with other work, or end your turn. task_output {id} shows its output so far; task_stop {id} stops it. If it is a server, it needs a moment to start: before you open its address, wait until it answers, with one command that tries every second for up to 30 seconds."
    ))
}

/// The `task_output` tool: status and the end of the output so far.
pub fn output(id: &str, max: usize) -> Result<String, String> {
    let t = find(id).ok_or_else(|| format!("no background task '{id}'"))?;
    let tail = t.tail(max);
    Ok(format!("{}\n\nOutput so far:\n{}", t.status_line(), if tail.is_empty() { "(none yet)".into() } else { tail }))
}

/// Stop a task and everything it started.
pub fn stop(id: &str) -> Result<String, String> {
    let t = find(id).ok_or_else(|| format!("no background task '{id}'"))?;
    if t.end.lk().is_some() {
        return Ok(format!("{} had already ended.", t.status_line()));
    }
    t.stop_asked.store(true, Ordering::SeqCst);
    kill_tree(t.pid);
    Ok(format!("Stopping {}: `{}`. Its result follows when it has ended.", t.id, t.command))
}

/// The `task_stop` tool: the model asked, so the result is not sent back to it (nor does it start a new turn).
pub fn stop_by_model(id: &str) -> Result<String, String> {
    let t = find(id).ok_or_else(|| format!("no background task '{id}'"))?;
    if t.end.lk().is_some() {
        return stop(id);
    }
    t.delivered.store(true, Ordering::SeqCst);
    stop(id)?;
    Ok(format!("Stopped {}: `{}`.", t.id, t.command))
}

pub fn mark_delivered(id: &str) {
    if let Some(t) = find(id) {
        t.delivered.store(true, Ordering::SeqCst);
    }
}

/// Every task of every chat with the chat it belongs to (the Agent runs view).
pub fn all_info() -> Vec<(String, TaskInfo)> {
    TASKS.lk().iter().map(|t| (t.chat.clone(), t.info())).collect()
}

/// The end of a task's output so far, without the status text `task_output` adds for the model.
pub fn raw_tail(id: &str, max: usize) -> Option<String> {
    find(id).map(|t| t.tail(max))
}

/// The tasks of a chat, oldest first.
#[tauri::command]
pub fn bg_list(chat_id: String) -> Vec<TaskInfo> {
    TASKS.lk().iter().filter(|t| t.chat == chat_id).map(|t| t.info()).collect()
}

#[tauri::command]
pub fn bg_stop(id: String) -> Result<String, String> {
    stop(&id)
}

/// Results of a chat's ended tasks that no run has given the model yet; they count as delivered from now on.
#[tauri::command]
pub fn bg_take(chat_id: String) -> Vec<Value> {
    let tasks: Vec<Arc<Task>> = TASKS.lk().iter().filter(|t| t.chat == chat_id).cloned().collect();
    tasks.into_iter().filter(|t| t.end.lk().is_some() && !t.delivered.swap(true, Ordering::SeqCst)).map(|t| t.note()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_reports_and_is_taken_once() {
        let ws = std::env::temp_dir();
        let chat = format!("bgtest-{}", std::process::id());
        let r = start(&ws, &chat, "Write-Output 'hello from bg'; exit 3", &Default::default()).unwrap();
        assert!(r.contains("bg-"), "{r}");
        let id = bg_list(chat.clone())[0].id.clone();
        // a cold PowerShell on a busy CI runner (other tests start python, node and shells at the same time) can take
        // well over 20 s to start: wait up to two minutes, returning as soon as it has ended
        for _ in 0..1200 {
            if !bg_list(chat.clone())[0].running {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let info = &bg_list(chat.clone())[0];
        assert_eq!((info.running, info.exit_code), (false, Some(3)));
        assert!(output(&id, 1000).unwrap().contains("hello from bg"));
        let notes = bg_take(chat.clone());
        assert_eq!(notes.len(), 1);
        let text = notes[0]["content"].as_str().unwrap();
        assert!(text.contains("exit code 3") && text.contains("hello from bg"), "{text}");
        assert!(bg_take(chat).is_empty(), "a result is given once");
    }

    #[tokio::test]
    async fn stop_ends_the_whole_tree() {
        let ws = std::env::temp_dir();
        let chat = format!("bgstop-{}", std::process::id());
        start(&ws, &chat, "Start-Sleep -Seconds 60", &Default::default()).unwrap();
        let id = bg_list(chat.clone())[0].id.clone();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert!(stop(&id).unwrap().starts_with("Stopping"));
        for _ in 0..600 {
            if !bg_list(chat.clone())[0].running {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let info = &bg_list(chat)[0];
        assert!(!info.running && info.stopped, "{info:?}");
    }

    #[test]
    fn keeps_the_end_of_long_output() {
        let t = Task {
            id: "bg-x".into(),
            chat: "c".into(),
            command: "x".into(),
            started: Instant::now(),
            started_ms: 0,
            pid: 0,
            out: Mutex::new(String::new()),
            cut: AtomicU64::new(0),
            end: Mutex::new(None),
            stop_asked: AtomicBool::new(false),
            delivered: AtomicBool::new(false),
        };
        for i in 0..40_000 {
            t.push_out(&format!("line {i}\n"));
        }
        let tail = t.tail(200);
        assert!(tail.contains("line 39999") && tail.starts_with("…["), "{tail}");
        assert!(t.out.lk().len() <= KEEP_OUTPUT + KEEP_OUTPUT / 4);
    }
}
