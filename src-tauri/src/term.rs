//! The terminal panel: one persistent shell per tab, started by the user, fed one line at a time.
//!
//! This is a command console, not a full terminal emulator: the shell's input and output are plain pipes (no
//! pseudo-terminal), so what it runs well is commands that print and end (builds, git, package scripts, `cd`, `dir`).
//! Programs that draw on the screen or ask the terminal questions (vim, a Python prompt, `ssh`) do not work here.
//! Stop ends the shell and everything it started.
//!
//! What the user types here is the user's own action, like a terminal in an editor, so it is not checked by
//! `policy.rs` (that decides what the *agent* may run). The agent never reaches these commands: they are the panel's.
//! Every shell is in the app's job object (`procjob::adopt`), so it ends with the app.
//!
//! After each line the panel sends a second, hidden line that prints a marker and the shell's working folder; the
//! reader strips that line from the output and reports the folder, so the panel can show where you are.
use crate::util::LockExt;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, Command};

/// at most this many shells at once
const MAX_SHELLS: usize = 8;
/// the longest line the panel may send
const MAX_LINE: usize = 16 * 1024;

struct Shell {
    pid: u32,
    stdin: tokio::sync::Mutex<ChildStdin>,
    /// marks the hidden line that reports the working folder
    marker: String,
}

static SHELLS: LazyLock<Mutex<HashMap<String, Arc<Shell>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Serialize, Clone, Debug)]
pub struct TermOpened {
    pub id: String,
    pub shell: String,
    pub cwd: String,
}

/// The line that makes the shell print the marker and its working folder.
fn cwd_line(marker: &str) -> String {
    if cfg!(windows) {
        format!("[Console]::Out.Write(\"{marker}\" + (Get-Location).Path + \"`n\")")
    } else {
        format!("printf '%s%s\\n' '{marker}' \"$PWD\"")
    }
}

/// Take the longest valid UTF-8 text from the front of `bytes` and leave an unfinished character for the next read.
fn take_valid_utf8(bytes: &mut Vec<u8>) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => {
            let s = s.to_string();
            bytes.clear();
            s
        }
        Err(e) => {
            let n = e.valid_up_to();
            // an invalid byte in the middle (not just a cut-off end) is replaced, so it cannot block the stream
            if e.error_len().is_some() {
                let s = String::from_utf8_lossy(bytes).into_owned();
                bytes.clear();
                return s;
            }
            let s = String::from_utf8_lossy(&bytes[..n]).into_owned();
            bytes.drain(..n);
            s
        }
    }
}

/// Splits the shell's output into text to show and the folder reports (the lines that start with the marker).
struct Filter {
    marker: String,
    pending: String,
}

impl Filter {
    fn new(marker: &str) -> Self {
        Filter { marker: marker.to_string(), pending: String::new() }
    }

    /// Feed text; get back (text to show, working folders reported).
    fn feed(&mut self, text: &str) -> (String, Vec<String>) {
        self.pending.push_str(text);
        let mut show = String::new();
        let mut cwds = vec![];
        while let Some(i) = self.pending.find('\n') {
            let line: String = self.pending.drain(..=i).collect();
            match line.strip_prefix(&self.marker) {
                Some(rest) => cwds.push(rest.trim_end_matches(['\r', '\n']).to_string()),
                None => show.push_str(&line),
            }
        }
        // an unfinished line is shown at once (a prompt such as "Password:" has no newline), unless it could still
        // turn out to be the start of the marker
        if !self.pending.is_empty() && !self.marker.starts_with(self.pending.as_str()) && !self.pending.starts_with(&self.marker) {
            show.push_str(&std::mem::take(&mut self.pending));
        }
        (show, cwds)
    }
}

fn shell_command(cwd: &Path) -> (Command, String) {
    #[cfg(windows)]
    let (mut c, name) = {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoLogo", "-NoProfile", "-Command", "-"]);
        (c, "PowerShell".to_string())
    };
    #[cfg(not(windows))]
    let (mut c, name) = {
        let sh = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "sh".into());
        let label = Path::new(&sh).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "sh".into());
        let mut c = Command::new(&sh);
        c.arg("-s");
        (c, label)
    };
    c.current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    crate::platform::background(&mut c);
    (c, name)
}

fn send(app: &AppHandle, event: &str, payload: serde_json::Value) {
    let _ = app.emit(event, payload);
}

/// Start a shell in `cwd` (the open folder, or the home folder). Its output arrives as `term-out` events.
#[tauri::command]
pub async fn term_open(app: AppHandle, cwd: Option<String>) -> Result<TermOpened, String> {
    if SHELLS.lk().len() >= MAX_SHELLS {
        return Err(format!("{MAX_SHELLS} terminals are open: close one first"));
    }
    let dir = cwd
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(std::path::PathBuf::from))
        .ok_or("no folder to start the terminal in")?;
    let (mut cmd, name) = shell_command(&dir);
    let mut child = cmd.spawn().map_err(|e| format!("could not start the shell: {e}"))?;
    let pid = child.id().unwrap_or(0);
    crate::procjob::adopt(pid);
    let mut stdin = child.stdin.take().ok_or("no shell input")?;
    let (mut out, mut err) = (child.stdout.take().ok_or("no shell output")?, child.stderr.take().ok_or("no shell output")?);
    let id = format!("t{}", NEXT.fetch_add(1, Ordering::SeqCst));
    let marker = format!("\u{1f}HTERM{}\u{1f}", NEXT.fetch_add(1, Ordering::SeqCst) ^ u64::from(std::process::id()));

    // UTF-8 in and out, no progress bars in a pipe
    if cfg!(windows) {
        let init = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; [Console]::InputEncoding=[Text.Encoding]::UTF8; $ProgressPreference='SilentlyContinue'\n";
        stdin.write_all(init.as_bytes()).await.map_err(|e| e.to_string())?;
    }
    stdin.write_all(format!("{}\n", cwd_line(&marker)).as_bytes()).await.map_err(|e| e.to_string())?;
    let _ = stdin.flush().await;

    let shell = Arc::new(Shell { pid, stdin: tokio::sync::Mutex::new(stdin), marker: marker.clone() });
    SHELLS.lk().insert(id.clone(), shell);

    let (a1, id1, m1) = (app.clone(), id.clone(), marker.clone());
    tauri::async_runtime::spawn(async move {
        let (mut buf, mut bytes, mut filter) = (vec![0u8; 8192], Vec::new(), Filter::new(&m1));
        loop {
            match out.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    bytes.extend_from_slice(&buf[..n]);
                    let text = take_valid_utf8(&mut bytes);
                    let (show, cwds) = filter.feed(&text);
                    if !show.is_empty() {
                        send(&a1, "term-out", json!({"id": id1, "data": show}));
                    }
                    for c in cwds {
                        send(&a1, "term-cwd", json!({"id": id1, "cwd": c}));
                    }
                }
            }
        }
    });
    let (a2, id2) = (app.clone(), id.clone());
    tauri::async_runtime::spawn(async move {
        let (mut buf, mut bytes) = (vec![0u8; 8192], Vec::new());
        loop {
            match err.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    bytes.extend_from_slice(&buf[..n]);
                    let text = take_valid_utf8(&mut bytes);
                    if !text.is_empty() {
                        send(&a2, "term-out", json!({"id": id2, "data": text, "err": true}));
                    }
                }
            }
        }
    });
    let (a3, id3) = (app, id.clone());
    tauri::async_runtime::spawn(async move {
        let code = child.wait().await.ok().and_then(|s| s.code());
        SHELLS.lk().remove(&id3);
        send(&a3, "term-exit", json!({"id": id3, "code": code}));
    });
    crate::log::info("terminal", &format!("{name} opened in {}", dir.display()));
    Ok(TermOpened { id, shell: name, cwd: dir.to_string_lossy().into_owned() })
}

/// Send one line to a shell, then the hidden line that reports where it is afterwards.
#[tauri::command]
pub async fn term_write(id: String, line: String) -> Result<(), String> {
    if line.len() > MAX_LINE {
        return Err("that line is too long".into());
    }
    let shell = SHELLS.lk().get(&id).cloned().ok_or("that terminal has ended")?;
    let line = line.replace(['\r', '\n'], " ");
    let mut stdin = shell.stdin.lock().await;
    let text = format!("{line}\n{}\n", cwd_line(&shell.marker));
    stdin.write_all(text.as_bytes()).await.map_err(|_| "that terminal has ended".to_string())?;
    stdin.flush().await.map_err(|e| e.to_string())
}

/// End a shell and everything it started.
#[tauri::command]
pub fn term_kill(id: String) {
    let shell = SHELLS.lk().remove(&id);
    if let Some(s) = shell {
        crate::platform::kill_tree(s.pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_split_across_reads_is_kept_whole() {
        let snow = "☃".as_bytes();
        let mut b = vec![b'a'];
        b.extend_from_slice(&snow[..2]);
        assert_eq!(take_valid_utf8(&mut b), "a");
        assert_eq!(b.len(), 2);
        b.push(snow[2]);
        assert_eq!(take_valid_utf8(&mut b), "☃");
        assert!(b.is_empty());
        // a byte that can never be valid does not hold the stream back
        let mut bad = vec![b'x', 0xff, b'y'];
        assert_eq!(take_valid_utf8(&mut bad), "x\u{fffd}y");
        assert!(bad.is_empty());
    }

    #[test]
    fn marker_lines_are_removed_and_report_the_folder() {
        let mut f = Filter::new("\u{1f}M\u{1f}");
        let (show, cwds) = f.feed("hello\n\u{1f}M\u{1f}C:\\work\r\nbye\n");
        assert_eq!(show, "hello\nbye\n");
        assert_eq!(cwds, vec!["C:\\work".to_string()]);
    }

    #[test]
    fn a_marker_split_across_reads_is_still_removed() {
        let mut f = Filter::new("\u{1f}M\u{1f}");
        let (s1, c1) = f.feed("out\n\u{1f}M");
        assert_eq!((s1.as_str(), c1.len()), ("out\n", 0));
        let (s2, c2) = f.feed("\u{1f}/home/me\n");
        assert_eq!(s2, "");
        assert_eq!(c2, vec!["/home/me".to_string()]);
    }

    #[test]
    fn an_unfinished_line_is_shown_at_once() {
        let mut f = Filter::new("\u{1f}M\u{1f}");
        let (show, _) = f.feed("Password: ");
        assert_eq!(show, "Password: ");
        assert_eq!(f.feed("\n").0, "\n");
    }

    #[test]
    fn the_cwd_line_prints_the_marker() {
        assert!(cwd_line("MARK").contains("MARK"));
    }
}
