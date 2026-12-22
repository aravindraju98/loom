//! What the agent is running in a shell right now, for the "Agent runs" view in the terminal panel.
//!
//! Background commands (`bgtasks.rs`) already keep their output; foreground `run_shell` calls used to read it all
//! at the end, so nothing could look at them while they ran. A foreground call now registers here, and its output
//! goes into a live tail as it arrives. `agent_runs` lists both kinds across every chat.
//!
//! This is a window onto the agent's commands, not a way to change them: the only thing the view can do is stop one,
//! which ends the command and everything it started, as `task_stop` does for a background command.
use crate::util::LockExt;
use serde::Serialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

/// output kept per command: the end of it
const KEEP_OUTPUT: usize = 128 * 1024;
/// ended foreground commands kept for a look back
const KEEP_ENDED: usize = 20;

pub struct Run {
    id: String,
    chat: String,
    command: String,
    pid: u32,
    started: Instant,
    started_ms: u128,
    out: Mutex<String>,
    /// (exit code, seconds) once it has ended
    end: Mutex<Option<(Option<i32>, f64)>>,
    stop_asked: AtomicBool,
}

static RUNS: LazyLock<Mutex<Vec<Arc<Run>>>> = LazyLock::new(|| Mutex::new(vec![]));
static NEXT: AtomicU64 = AtomicU64::new(1);
static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn init(app: AppHandle) {
    let _ = APP.set(app);
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

fn emit(id: &str, state: &str) {
    if let Some(app) = APP.get() {
        let _ = app.emit("agent-run", json!({"id": id, "state": state}));
    }
}

/// One command the agent is running (or ran), as the view shows it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct AgentRun {
    pub id: String,
    pub chat_id: String,
    pub command: String,
    /// "foreground": the agent waits for it; "background": it keeps running while the agent works
    pub kind: &'static str,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub stopped: bool,
    pub started_ms: u128,
    pub secs: f64,
}

impl Run {
    fn info(&self) -> AgentRun {
        let end = *self.end.lk();
        AgentRun {
            id: self.id.clone(),
            chat_id: self.chat.clone(),
            command: self.command.clone(),
            kind: "foreground",
            running: end.is_none(),
            exit_code: end.and_then(|e| e.0),
            stopped: self.stop_asked.load(Ordering::SeqCst),
            started_ms: self.started_ms,
            secs: end.map(|e| e.1).unwrap_or_else(|| self.started.elapsed().as_secs_f64()),
        }
    }

    /// Add output as it arrives.
    pub fn push(&self, s: &str) {
        let mut o = self.out.lk();
        o.push_str(s);
        if o.len() > KEEP_OUTPUT + KEEP_OUTPUT / 4 {
            let drop = o.len() - KEEP_OUTPUT;
            let drop = (drop..o.len()).find(|i| o.is_char_boundary(*i)).unwrap_or(drop);
            o.drain(..drop);
        }
    }

    fn finish(&self, code: Option<i32>) {
        let mut e = self.end.lk();
        if e.is_none() {
            *e = Some((code, self.started.elapsed().as_secs_f64()));
            drop(e);
            emit(&self.id, "done");
        }
    }
}

/// Registered while a foreground command runs; ends it in the list when dropped (finished, timed out or failed).
pub struct Guard(Arc<Run>);

impl Guard {
    pub fn run(&self) -> &Run {
        &self.0
    }
    /// Say how it ended.
    pub fn finish(&self, code: Option<i32>) {
        self.0.finish(code);
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.finish(None);
    }
}

/// Register a foreground command that has just started.
pub fn begin(chat: &str, command: &str, pid: u32) -> Guard {
    let run = Arc::new(Run {
        id: format!("fg-{}", NEXT.fetch_add(1, Ordering::SeqCst)),
        chat: chat.to_string(),
        command: command.to_string(),
        pid,
        started: Instant::now(),
        started_ms: now_ms(),
        out: Mutex::new(String::new()),
        end: Mutex::new(None),
        stop_asked: AtomicBool::new(false),
    });
    {
        let mut all = RUNS.lk();
        // forget the oldest ended ones beyond the few kept
        let ended = all.iter().filter(|r| r.end.lk().is_some()).count();
        if ended > KEEP_ENDED {
            let mut drop_n = ended - KEEP_ENDED;
            all.retain(|r| {
                if drop_n > 0 && r.end.lk().is_some() {
                    drop_n -= 1;
                    false
                } else {
                    true
                }
            });
        }
        all.push(run.clone());
    }
    emit(&run.id, "running");
    Guard(run)
}

fn find(id: &str) -> Option<Arc<Run>> {
    RUNS.lk().iter().find(|r| r.id == id).cloned()
}

/// Every command the agent is running or ran lately, in every chat: running first, then the newest.
pub fn all() -> Vec<AgentRun> {
    let mut out: Vec<AgentRun> = RUNS.lk().iter().map(|r| r.info()).collect();
    out.extend(crate::bgtasks::all_info().into_iter().map(|(chat, t)| AgentRun {
        id: t.id,
        chat_id: chat,
        command: t.command,
        kind: "background",
        running: t.running,
        exit_code: t.exit_code,
        stopped: t.stopped,
        started_ms: t.started_ms,
        secs: t.secs,
    }));
    out.sort_by(|a, b| b.running.cmp(&a.running).then(b.started_ms.cmp(&a.started_ms)));
    out
}

#[tauri::command]
pub fn agent_runs() -> Vec<AgentRun> {
    all()
}

/// The end of a command's output so far (at most `max` characters, default 40 000).
#[tauri::command]
pub fn agent_run_output(id: String, max: Option<usize>) -> Result<String, String> {
    let max = max.unwrap_or(40_000).clamp(1_000, KEEP_OUTPUT);
    if id.starts_with("bg-") {
        return crate::bgtasks::raw_tail(&id, max).ok_or_else(|| format!("no command '{id}'"));
    }
    let r = find(&id).ok_or_else(|| format!("no command '{id}'"))?;
    let o = r.out.lk();
    if o.len() <= max {
        return Ok(o.clone());
    }
    let from = (o.len() - max..o.len()).find(|i| o.is_char_boundary(*i)).unwrap_or(o.len() - max);
    Ok(format!("…[earlier output cut]\n{}", &o[from..]))
}

/// Stop a command and everything it started.
#[tauri::command]
pub fn agent_run_stop(id: String) -> Result<(), String> {
    if id.starts_with("bg-") {
        return crate::bgtasks::stop(&id).map(|_| ());
    }
    let r = find(&id).ok_or_else(|| format!("no command '{id}'"))?;
    if r.end.lk().is_some() {
        return Ok(());
    }
    r.stop_asked.store(true, Ordering::SeqCst);
    crate::platform::kill_tree(r.pid);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_foreground_command_is_listed_while_it_runs_and_after() {
        let g = begin("chat-a", "npm test", 0);
        g.run().push("starting\n");
        let id = g.run().id.clone();
        let mine = |v: Vec<AgentRun>| v.into_iter().find(|r| r.id == id).unwrap();
        let live = mine(all());
        assert!(live.running && live.kind == "foreground" && live.chat_id == "chat-a" && live.command == "npm test");
        assert_eq!(agent_run_output(id.clone(), None).unwrap(), "starting\n");
        g.finish(Some(2));
        let done = mine(all());
        assert!(!done.running && done.exit_code == Some(2));
        drop(g);
        // dropping after finish does not change how it ended
        assert_eq!(mine(all()).exit_code, Some(2));
    }

    #[test]
    fn a_command_that_is_dropped_without_finishing_is_marked_ended() {
        let id = {
            let g = begin("chat-b", "build", 0);
            g.run().id.clone()
        };
        let r = all().into_iter().find(|r| r.id == id).unwrap();
        assert!(!r.running && r.exit_code.is_none());
    }

    #[test]
    fn long_output_keeps_the_end() {
        let g = begin("chat-c", "noisy", 0);
        for i in 0..30_000 {
            g.run().push(&format!("line {i}\n"));
        }
        let t = agent_run_output(g.run().id.clone(), Some(2_000)).unwrap();
        assert!(t.starts_with("…[earlier output cut]") && t.trim_end().ends_with("line 29999"), "{}", &t[t.len().saturating_sub(40)..]);
        assert!(g.run().out.lk().len() <= KEEP_OUTPUT + KEEP_OUTPUT / 4);
    }

    #[test]
    fn stopping_an_unknown_command_is_an_error() {
        assert!(agent_run_stop("fg-none".into()).is_err());
        assert!(agent_run_output("fg-none".into(), None).is_err());
    }
}
