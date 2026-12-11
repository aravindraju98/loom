//! A chat's fixed start: the system prompt and tool list it was started with.
//!
//! A local engine reuses what it has already read only while the start of the conversation is byte-identical. The
//! system prompt is rebuilt on every run from things that can change between runs (AGENTS.md, the code map, skills,
//! settings, MCP servers), and any change made the engine read the whole conversation again: seconds for a short
//! chat, a quarter of an hour at a few hundred thousand tokens. So each chat keeps the frame it started with, on disk
//! (it survives restarts). While a chat is short, a changed frame is simply taken (re-reading is cheap); in a long
//! chat the old frame stays, changed project instructions reach the model as a note, and other changes wait for a
//! new chat.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

/// Below this many tokens of history a chat takes a changed frame: re-reading it costs seconds.
pub const REFRESH_BELOW_TOKENS: usize = 12_000;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Frame {
    pub workspace: String,
    pub sys: String,
    pub tools: Vec<Value>,
    /// project instructions as the model last saw them: (file, text)
    #[serde(default)]
    pub instructions: Option<(String, String)>,
    /// the system prompt without the instructions block, to tell an instructions change from other changes
    #[serde(default)]
    pub sys_rest: String,
    /// fingerprint of the newest frame the user was told about, so a pending change is announced once
    #[serde(default)]
    pub announced: String,
}

impl Frame {
    fn rest_fingerprint(&self) -> String {
        let tools = serde_json::to_string(&self.tools).unwrap_or_default();
        format!("{:016x}", fxhash(&format!("{}\u{1}{tools}", self.sys_rest)))
    }
}

fn fxhash(s: &str) -> u64 {
    // FNV-1a: stable across runs and builds (std's hasher is randomly seeded)
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    /// use the current frame (new chat, nothing changed, or cheap to re-read)
    Fresh,
    /// keep the chat's frame
    Kept {
        /// instructions that changed since the model last saw them: Some((file, text)), or Some((file, "")) when removed
        instructions: Option<(String, String)>,
        /// something else changed (tools, settings, skills, code map) and the user was not told yet
        announce: bool,
    },
}

/// What a run uses, given the chat's saved frame, the frame built now and the size of the history in tokens.
pub fn decide(old: Option<&Frame>, fresh: &Frame, history_tokens: usize) -> Decision {
    let Some(old) = old else { return Decision::Fresh };
    if old.workspace != fresh.workspace || (old.sys == fresh.sys && old.tools == fresh.tools) || history_tokens < REFRESH_BELOW_TOKENS {
        return Decision::Fresh;
    }
    let instructions = (old.instructions != fresh.instructions).then(|| match &fresh.instructions {
        Some(i) => i.clone(),
        None => (old.instructions.as_ref().map(|i| i.0.clone()).unwrap_or_default(), String::new()),
    });
    let rest_changed = old.sys_rest != fresh.sys_rest || old.tools != fresh.tools;
    Decision::Kept { instructions, announce: rest_changed && old.announced != fresh.rest_fingerprint() }
}

/// The frame to save after a decision.
pub fn after(old: Option<Frame>, fresh: Frame, d: &Decision) -> Frame {
    match (d, old) {
        (Decision::Kept { .. }, Some(mut old)) => {
            old.instructions = fresh.instructions.clone();
            if old.sys_rest != fresh.sys_rest || old.tools != fresh.tools {
                old.announced = fresh.rest_fingerprint();
            }
            old
        }
        _ => fresh,
    }
}

/// A frame from a system prompt, its instructions block (as it appears in `sys`) and the tool list.
pub fn build(workspace: &str, sys: String, instructions: Option<(String, String)>, instructions_block: &str, tools: Vec<Value>) -> Frame {
    let sys_rest = if instructions_block.is_empty() { sys.clone() } else { sys.replacen(instructions_block, "", 1) };
    Frame { workspace: workspace.to_string(), sys, tools, instructions, sys_rest, announced: String::new() }
}

fn dir() -> PathBuf {
    if cfg!(test) {
        // unit tests must not write into the user's data folder
        return std::env::temp_dir().join(format!("harness-frames-test-{}", std::process::id()));
    }
    crate::store::data_dir().join("frames")
}

fn safe(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(80).collect()
}

fn file(chat: &str, mode: &str) -> PathBuf {
    dir().join(format!("{}.{}.json", safe(chat), safe(mode)))
}

pub fn load(chat: &str, mode: &str) -> Option<Frame> {
    if chat.is_empty() {
        return None;
    }
    serde_json::from_slice(&std::fs::read(file(chat, mode)).ok()?).ok()
}

pub fn save(chat: &str, mode: &str, f: &Frame) {
    if chat.is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(dir());
    let path = file(chat, mode);
    let tmp = path.with_extension("json.tmp");
    if let Ok(bytes) = serde_json::to_vec(f) {
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// Forget a deleted chat's frames.
pub fn delete_chat(chat: &str) {
    let prefix = format!("{}.", safe(chat));
    if let Ok(rd) = std::fs::read_dir(dir()) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// The note that tells the model about changed project instructions, in a chat that keeps its first frame.
pub fn instructions_note(file: &str, text: &str) -> String {
    if text.is_empty() {
        format!("[Project instructions update] {file} was removed since this chat started: ignore the instructions from it.")
    } else {
        format!("[Project instructions update] {file} changed since this chat started. Follow this version instead of the earlier one:\n\n{text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frame(instr: Option<&str>, extra: &str, tools: usize) -> Frame {
        let i = instr.map(|t| ("AGENTS.md".to_string(), t.to_string()));
        let block = i.as_ref().map(|(f, t)| format!("\n\nProject instructions from {f}:\n{t}")).unwrap_or_default();
        let sys = format!("You are an agent.{block}{extra}");
        build("D:/w", sys, i, &block, (0..tools).map(|n| json!({"name": n})).collect())
    }

    #[test]
    fn short_chats_take_the_new_frame_long_ones_keep_theirs() {
        let old = frame(None, "", 3);
        let new = frame(Some("use tabs"), "", 3);
        assert_eq!(decide(None, &new, 50_000), Decision::Fresh);
        assert_eq!(decide(Some(&old), &old.clone(), 50_000), Decision::Fresh);
        assert_eq!(decide(Some(&old), &new, 2_000), Decision::Fresh);
        // AGENTS.md appeared in a long chat: the frame stays, the instructions come as a note, nothing else to announce
        let d = decide(Some(&old), &new, 50_000);
        assert_eq!(d, Decision::Kept { instructions: Some(("AGENTS.md".into(), "use tabs".into())), announce: false });
        let saved = after(Some(old.clone()), new.clone(), &d);
        assert_eq!(saved.sys, old.sys, "the prompt the engine has read stays byte-identical");
        // the next run with the same files: nothing new to say
        assert_eq!(decide(Some(&saved), &new, 60_000), Decision::Kept { instructions: None, announce: false });
    }

    #[test]
    fn other_changes_are_announced_once_and_removed_instructions_noted() {
        let old = frame(Some("a"), "", 3);
        let new = frame(Some("a"), "", 4); // an MCP server added a tool
        let d = decide(Some(&old), &new, 50_000);
        assert_eq!(d, Decision::Kept { instructions: None, announce: true });
        let saved = after(Some(old), new.clone(), &d);
        assert_eq!(saved.tools.len(), 3);
        assert_eq!(decide(Some(&saved), &new, 50_000), Decision::Kept { instructions: None, announce: false });
        let gone = frame(None, "", 4);
        assert!(matches!(decide(Some(&saved), &gone, 50_000), Decision::Kept { instructions: Some((f, t)), .. } if f == "AGENTS.md" && t.is_empty()));
        // another workspace is another conversation start altogether
        let other = Frame { workspace: "E:/x".into(), ..frame(None, "", 1) };
        assert_eq!(decide(Some(&saved), &other, 50_000), Decision::Fresh);
    }

    #[test]
    fn saved_frames_round_trip() {
        let id = format!("test-{}", std::process::id());
        let f = frame(Some("x"), "", 2);
        save(&id, "normal", &f);
        assert_eq!(load(&id, "normal"), Some(f));
        delete_chat(&id);
        assert_eq!(load(&id, "normal"), None);
    }
}
