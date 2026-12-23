//! Each chat's prompt cache, saved to and restored from disk through the engine's slot API, so a long chat opened again
//! after the app or the model was closed (another day) is not read again from its start.
//!
//! - **Save**: after a run, when the chat has grown by `GROW` tokens since its last save (and is at least `MIN_TOKENS`
//!   long), the chat the engine holds is saved to `chat-<id>-<model tag>.bin`. Each save is a whole snapshot, so it is
//!   kept that rare. The same rule runs once more when the model is unloaded or the app closes.
//! - **Restore**: before a chat's request, when the engine holds another chat (or none) and this chat has a file for
//!   this model, the file is restored first; the request then goes on from it.
//! - The file name carries a tag of the model and its cache settings, so another model never reads it (PolyStrata's
//!   engine also checks its own fingerprint of the model in the file). PolyStrata's tag leaves out the context length:
//!   its session file loads into any context the chat fits in. llama.cpp's keeps it.
//! - Beside each file a `.json` of the same name says which model and load settings made it, so the app can offer to
//!   load them again when the chat is opened with others (`kv_chat_saved`).
//! - Deleting a chat deletes its files. The folder is kept under its size cap, oldest file first.
//!
//! Whether a chat is saved is decided per chat: its own setting ("on" or "off", from the chat's menu), else the global
//! rule (Settings → Server, the drive, the speed) that the engine was started under. A chat that is not saved is
//! never written and never restored.
//!
//! llama-server holds several slots: the requests of a saved chat ask for slot 0 (`id_slot`), the one that is saved and
//! restored. PolyStrata's server has one slot.
use crate::util::LockExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

/// Shorter chats are read again in seconds: not worth a write.
pub const MIN_TOKENS: u64 = 4096;
/// Save again only after the chat grew this much since its last save (every save rewrites the whole file).
pub const GROW: u64 = 4096;
/// Saving or restoring a few GB from a hard disk takes a while.
const IO_TIMEOUT: Duration = Duration::from_secs(180);

/// What a saved file was made with: written beside it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Made {
    pub model_id: String,
    pub model_name: String,
    /// "llama" | "polystrata"
    pub engine: String,
    pub ctx: u32,
    /// the load options to get the same cache again
    pub config: crate::store::LoadConfig,
    /// chat length at the save
    #[serde(default)]
    pub tokens: u64,
}

pub struct SlotCache {
    dir: PathBuf,
    tag: String,
    made: Made,
    /// "llama" | "polystrata"
    pub engine: String,
    /// chats with no setting of their own save when this is true (the global rule)
    default_on: bool,
    base: String,
    key: String,
    max_bytes: u64,
    /// save and restore one at a time, and a request waits for a save of the chat before it to finish
    io: tokio::sync::Mutex<()>,
    st: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// the chat the engine's slot holds now
    holds: Option<String>,
    /// tokens of each chat at its last save
    saved: HashMap<String, u64>,
    /// tokens of each chat after its latest turn
    seen: HashMap<String, u64>,
    /// the server refused the slot API (an older PolyStrata engine): stop asking
    off: bool,
}

static ACTIVE: LazyLock<Mutex<Option<Arc<SlotCache>>>> = LazyLock::new(|| Mutex::new(None));

fn active() -> Option<Arc<SlotCache>> {
    ACTIVE.lk().clone()
}

/// A short tag of the model and the cache settings a saved file depends on.
pub fn model_tag(engine: &str, model_id: &str, model_bytes: u64, ctx: u32, kv: &str) -> String {
    use sha2::{Digest, Sha256};
    let ctx = if engine == "polystrata" { 0 } else { ctx };
    let h = Sha256::digest(format!("{engine}|{}|{model_bytes}|{ctx}|{kv}", model_id.to_lowercase()).as_bytes());
    h.iter().take(5).map(|b| format!("{b:02x}")).collect()
}

/// The chat id as a plain file-name part (the servers accept letters, digits, `-` and `_` without question).
fn safe(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(80).collect()
}

pub fn file_name(chat: &str, tag: &str) -> String {
    format!("chat-{}-{tag}.bin", safe(chat))
}

/// The save rule: long enough to be worth it, and grown enough since the last save.
pub fn should_save(seen: u64, saved: u64) -> bool {
    seen >= MIN_TOKENS && seen >= saved + GROW
}

/// Chats that are not the user's (evals run in folders of their own): never saved.
fn is_users_chat(chat: &str) -> bool {
    !chat.is_empty() && !chat.starts_with("eval_")
}

/// Does this chat save? Its own setting wins; a chat with none follows the global rule.
pub fn effective(chat_setting: Option<&str>, default_on: bool) -> bool {
    match chat_setting {
        Some("on") => true,
        Some("off") => false,
        _ => default_on,
    }
}

/// The engine started with `--slot-save-path dir`: use it for this model until it stops. `default_on`: whether chats
/// with no setting of their own save.
pub fn activate(dir: PathBuf, tag: String, made: Made, port: u16, key: &str, max_gb: u32, default_on: bool) {
    *ACTIVE.lk() = Some(Arc::new(SlotCache {
        dir,
        tag,
        engine: made.engine.clone(),
        made,
        default_on,
        base: format!("http://127.0.0.1:{port}"),
        key: key.into(),
        max_bytes: u64::from(max_gb.max(1)) << 30,
        io: tokio::sync::Mutex::new(()),
        st: Mutex::new(State::default()),
    }));
}

pub fn deactivate() {
    *ACTIVE.lk() = None;
}

/// The slot llama-server should run this chat's request in when the chat is saved (None: any).
pub fn slot_for_request(chat_setting: Option<&str>) -> Option<u32> {
    active().filter(|c| c.engine == "llama" && !c.st.lk().off && effective(chat_setting, c.default_on)).map(|_| 0)
}

impl SlotCache {
    fn path(&self, chat: &str) -> PathBuf {
        self.dir.join(file_name(chat, &self.tag))
    }

    async fn call(&self, action: &str, chat: &str) -> Result<Value, String> {
        let mut r = reqwest::Client::new()
            .post(format!("{}/slots/0?action={action}", self.base))
            .json(&json!({"filename": file_name(chat, &self.tag)}))
            .timeout(IO_TIMEOUT);
        if !self.key.is_empty() {
            r = r.bearer_auth(&self.key);
        }
        let resp = r.send().await.map_err(|e| e.to_string())?;
        let code = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if code.as_u16() == 501 {
            self.st.lk().off = true; // the engine has no slot save: do not try again with this model
        }
        if !code.is_success() {
            return Err(body["error"]["message"].as_str().map(String::from).unwrap_or_else(|| format!("HTTP {code}")));
        }
        Ok(body)
    }

    /// Delete the oldest files until the folder fits its cap (never `keep`).
    fn enforce_cap(&self, keep: &Path) {
        enforce_cap(&self.dir, self.max_bytes, keep);
    }
}

/// Before a chat's request: restore its saved cache when the engine holds another chat. A chat that is not saved
/// takes the slot without restoring anything, so the chat that was in it is no longer held there.
pub async fn before_request(chat: &str, chat_setting: Option<&str>) {
    let Some(c) = active() else { return };
    if !is_users_chat(chat) {
        // an eval or other side run takes the slot: the chat that was there is gone from it
        c.st.lk().holds = None;
        return;
    }
    let _io = c.io.lock().await; // a save of the chat before this one finishes first
    if !effective(chat_setting, c.default_on) {
        c.st.lk().holds = None;
        return;
    }
    if c.st.lk().off || c.st.lk().holds.as_deref() == Some(chat) {
        return;
    }
    c.st.lk().holds = Some(chat.to_string()); // after this request it holds this chat either way
    if !c.path(chat).is_file() {
        return;
    }
    match c.call("restore", chat).await {
        Ok(b) => crate::log::info(
            "kvcache",
            &format!(
                "restored chat {chat}: {} tokens in {:.1} s",
                b["n_restored"].as_u64().unwrap_or(0),
                b["timings"]["restore_ms"].as_f64().unwrap_or(0.0) / 1000.0
            ),
        ),
        // a file from another engine version, or a damaged one: the prompt is read as usual
        Err(e) => crate::log::write("warn", "kvcache", &format!("could not restore chat {chat}: {e}"), None, None),
    }
}

/// After each turn: how long the chat is now (prompt and answer).
pub fn after_turn(chat: &str, tokens: u64) {
    if let Some(c) = active() {
        if is_users_chat(chat) && c.st.lk().holds.as_deref() == Some(chat) {
            c.st.lk().seen.insert(chat.to_string(), tokens);
        }
    }
}

/// Another request used the slot (a summary of the chat, a title): it no longer holds the chat.
pub fn slot_taken() {
    if let Some(c) = active() {
        c.st.lk().holds = None;
    }
}

/// Save the chat the slot holds when the save rule says so.
async fn save_if_due(c: Arc<SlotCache>) {
    let _io = c.io.lock().await;
    let (chat, seen) = {
        let st = c.st.lk();
        let Some(chat) = st.holds.clone() else { return };
        let seen = st.seen.get(&chat).copied().unwrap_or(0);
        if st.off || !should_save(seen, st.saved.get(&chat).copied().unwrap_or(0)) {
            return;
        }
        (chat, seen)
    };
    match c.call("save", &chat).await {
        Ok(b) => {
            c.st.lk().saved.insert(chat.clone(), seen);
            let made = Made { tokens: b["n_saved"].as_u64().unwrap_or(seen), ..c.made.clone() };
            let _ = std::fs::write(c.path(&chat).with_extension("json"), serde_json::to_vec(&made).unwrap_or_default());
            let written = b["n_written"].as_u64().unwrap_or(0);
            crate::log::info(
                "kvcache",
                &format!(
                    "saved chat {chat}: {} tokens, {} MB in {:.1} s",
                    b["n_saved"].as_u64().unwrap_or(0),
                    written >> 20,
                    b["timings"]["save_ms"].as_f64().unwrap_or(0.0) / 1000.0
                ),
            );
            remove_replaced(&c.dir, &chat, &c.path(&chat), &c.made.model_id);
            c.enforce_cap(&c.path(&chat));
        }
        Err(e) => crate::log::write("warn", "kvcache", &format!("could not save chat {chat}: {e}"), None, None),
    }
}

/// After a run: save in the background when due (the next request of any chat waits for it).
pub fn after_run(chat: &str) {
    let Some(c) = active() else { return };
    if !is_users_chat(chat) || c.st.lk().holds.as_deref() != Some(chat) {
        return;
    }
    tauri::async_runtime::spawn(save_if_due(c));
}

/// Before the model is unloaded or the app closes: the last save, when due, waited for (at most `limit`).
pub async fn flush(limit: Duration) {
    if let Some(c) = active() {
        let _ = tokio::time::timeout(limit, save_if_due(c)).await;
    }
}

/// Delete the oldest `.bin` files in `dir` until it holds at most `max` bytes, never `keep`.
pub fn enforce_cap(dir: &Path, max: u64, keep: &Path) {
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
        .filter_map(|e| {
            let md = e.metadata().ok()?;
            Some((md.modified().ok()?, md.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, p) in files {
        if total <= max {
            break;
        }
        if p == keep {
            continue;
        }
        if std::fs::remove_file(&p).is_ok() {
            let _ = std::fs::remove_file(p.with_extension("json"));
            total -= len;
            crate::log::info("kvcache", &format!("removed {} to stay under the size cap", p.display()));
        }
    }
}

/// The chat's menu: this chat is not saved. Its saved caches are deleted, so nothing of it stays on disk.
#[tauri::command]
pub fn kv_chat_clear(id: String) {
    delete_chat(&id);
}

/// A chat was deleted: delete its saved caches (every model's) in the cache folder.
pub fn delete_chat(chat: &str) {
    let mut dirs = vec![crate::kvdisk::slots_dir(&crate::store::load_settings())];
    if let Some(c) = active() {
        dirs.push(c.dir.clone());
        let mut st = c.st.lk();
        st.saved.remove(chat);
        st.seen.remove(chat);
        if st.holds.as_deref() == Some(chat) {
            st.holds = None;
        }
    }
    delete_chat_in(&dirs, chat);
}

/// A chat keeps one saved cache per model: after a save, delete the ones it made with this model under other settings
/// (a context length for llama.cpp, a KV format). A file with no note is left alone: its model is unknown.
fn remove_replaced(dir: &Path, chat: &str, keep: &Path, model_id: &str) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let ours = p != keep && p.extension().is_some_and(|x| x == "bin") && is_file_of(&e.file_name().to_string_lossy(), chat);
        if ours && read_made(&p).is_some_and(|m| m.model_id == model_id) && std::fs::remove_file(&p).is_ok() {
            let _ = std::fs::remove_file(p.with_extension("json"));
        }
    }
}

/// The newest saved cache of a chat, and whether the model loaded now can use it.
#[derive(Serialize)]
pub struct SavedCache {
    #[serde(flatten)]
    pub made: Made,
    pub reusable: bool,
}

#[tauri::command]
pub fn kv_chat_saved(id: String) -> Option<SavedCache> {
    let now = active();
    let mut dirs = vec![crate::kvdisk::slots_dir(&crate::store::load_settings())];
    dirs.extend(now.as_ref().map(|c| c.dir.clone()));
    // the loaded model's own file, when there is one and the chat fits its context
    if let Some(c) = &now {
        if let Some(made) = read_made(&c.path(&id)) {
            if made.tokens < u64::from(c.made.ctx) {
                return Some(SavedCache { made, reusable: true });
            }
        }
    }
    newest_in(&dirs, &id).map(|made| SavedCache { made, reusable: false })
}

/// What the cache file `bin` was made with; None when either file is missing.
fn read_made(bin: &Path) -> Option<Made> {
    if !bin.is_file() {
        return None;
    }
    serde_json::from_slice(&std::fs::read(bin.with_extension("json")).ok()?).ok()
}

fn newest_in(dirs: &[PathBuf], chat: &str) -> Option<Made> {
    dirs.iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
        .filter(|e| e.path().extension().is_some_and(|x| x == "bin") && is_file_of(&e.file_name().to_string_lossy(), chat))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, read_made(&e.path())?)))
        .max_by_key(|(t, _)| *t)
        .map(|(_, made)| made)
}

/// Is `name` a cache file (or its note) of exactly this chat: `chat-<id>-<10 hex>.bin` or `.json` (not of a chat whose id only starts the same)?
fn is_file_of(name: &str, chat: &str) -> bool {
    name.strip_prefix(&format!("chat-{}-", safe(chat)))
        .and_then(|rest| rest.strip_suffix(".bin").or_else(|| rest.strip_suffix(".json")))
        .is_some_and(|tag| tag.len() == 10 && tag.chars().all(|c| c.is_ascii_hexdigit()))
}

fn delete_chat_in(dirs: &[PathBuf], chat: &str) {
    for d in dirs {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if is_file_of(&e.file_name().to_string_lossy(), chat) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_plain_and_carry_the_model() {
        let t = model_tag("llama", r"E:\Models\Q.gguf", 123, 32768, "q8_0/q8_0");
        assert_eq!(t.len(), 10);
        assert_eq!(t, model_tag("llama", r"e:\models\q.gguf", 123, 32768, "q8_0/q8_0"), "the path's case does not matter");
        assert_ne!(t, model_tag("llama", r"E:\Models\Q.gguf", 123, 65536, "q8_0/q8_0"), "another context is another file");
        assert_eq!(file_name("c_123-ab", &t), format!("chat-c_123-ab-{t}.bin"));
        assert_eq!(file_name("a/b\\c:d", "x"), "chat-a_b_c_d-x.bin");
    }

    #[test]
    fn a_chats_own_setting_beats_the_global_rule() {
        // no setting of its own: the global rule
        assert!(effective(None, true) && !effective(None, false));
        assert!(effective(Some("follow"), true) && !effective(Some("follow"), false), "anything else follows");
        // its own: on even when the rule is off (an SSD), off even when the rule is on (a private chat)
        assert!(effective(Some("on"), false));
        assert!(!effective(Some("off"), true));
    }

    #[test]
    fn polystrata_keeps_its_file_across_context_lengths() {
        let tag = |engine: &str, ctx| model_tag(engine, "m.gguf", 1, ctx, "int8");
        assert_eq!(tag("polystrata", 32768), tag("polystrata", 95232));
        assert_ne!(tag("llama", 32768), tag("llama", 95232));
    }

    #[test]
    fn the_newest_cache_says_what_made_it() {
        let d = std::env::temp_dir().join(format!("harness_slotmade_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let bin = d.join(file_name("c1", "aaaaaaaaaa"));
        std::fs::write(&bin, b"x").unwrap();
        assert_eq!(newest_in(std::slice::from_ref(&d), "c1"), None, "no note beside it (saved by an older version)");
        let made = Made { model_id: "m".into(), ctx: 95232, tokens: 40000, ..Default::default() };
        std::fs::write(bin.with_extension("json"), serde_json::to_vec(&made).unwrap()).unwrap();
        assert_eq!(newest_in(std::slice::from_ref(&d), "c1"), Some(made));
        delete_chat_in(std::slice::from_ref(&d), "c1");
        assert!(!bin.exists() && !bin.with_extension("json").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_save_replaces_the_chats_older_cache_of_the_same_model() {
        let d = std::env::temp_dir().join(format!("harness_slotrepl_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let file = |chat: &str, tag: &str, model: Option<&str>| {
            let bin = d.join(file_name(chat, tag));
            std::fs::write(&bin, b"x").unwrap();
            if let Some(m) = model {
                let made = Made { model_id: m.into(), ..Default::default() };
                std::fs::write(bin.with_extension("json"), serde_json::to_vec(&made).unwrap()).unwrap();
            }
            bin
        };
        let new = file("c1", "aaaaaaaaaa", Some("m"));
        let old = file("c1", "bbbbbbbbbb", Some("m"));
        let kept = [file("c1", "cccccccccc", Some("other")), file("c1", "dddddddddd", None), file("c2", "bbbbbbbbbb", Some("m"))];
        remove_replaced(&d, "c1", &new, "m");
        assert!(new.exists() && !old.exists() && !old.with_extension("json").exists());
        assert!(kept.iter().all(|f| f.exists()), "another model's, an unknown one's and another chat's stay");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn saves_are_rare() {
        assert!(!should_save(3000, 0), "a short chat is read again quickly");
        assert!(should_save(5000, 0));
        assert!(!should_save(7000, 5000), "grew too little since the last save");
        assert!(should_save(9200, 5000));
        assert!(!is_users_chat("eval_123") && !is_users_chat("") && is_users_chat("c1"));
    }

    #[test]
    fn the_size_cap_removes_the_oldest_but_never_the_one_just_saved() {
        let d = std::env::temp_dir().join(format!("harness_slotcap_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (i, n) in ["old.bin", "mid.bin", "new.bin"].iter().enumerate() {
            std::fs::write(d.join(n), vec![0u8; 1000]).unwrap();
            let t = std::time::SystemTime::now() - Duration::from_secs(1000 - i as u64 * 100);
            std::fs::File::options().write(true).open(d.join(n)).unwrap().set_modified(t).unwrap();
        }
        std::fs::write(d.join("note.txt"), vec![0u8; 5000]).unwrap(); // not a cache file: left alone
        enforce_cap(&d, 2000, &d.join("old.bin"));
        assert!(d.join("old.bin").exists(), "the file just saved stays");
        assert!(!d.join("mid.bin").exists() && d.join("new.bin").exists() && d.join("note.txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn deleting_a_chat_deletes_its_files_only() {
        let d = std::env::temp_dir().join(format!("harness_slotdel_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mine = [d.join(file_name("c1", "aaaaaaaaaa")), d.join(file_name("c1", "0123456789"))];
        let others = [d.join(file_name("c1-2", "aaaaaaaaaa")), d.join(file_name("c12", "aaaaaaaaaa")), d.join("chat-c1-notes.txt")];
        for f in mine.iter().chain(others.iter()) {
            std::fs::write(f, b"x").unwrap();
        }
        delete_chat_in(std::slice::from_ref(&d), "c1");
        assert!(mine.iter().all(|f| !f.exists()), "every model's file of the chat goes");
        assert!(others.iter().all(|f| f.exists()), "a chat whose id only starts the same is kept");
        let _ = std::fs::remove_dir_all(&d);
    }
}
