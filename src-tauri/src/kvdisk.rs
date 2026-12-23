//! Keeping each chat's prompt (KV) cache on disk, so a long chat is not read again after the app or the model is closed
//! and opened another day.
//!
//! The harness saves and restores it itself through the engines' slot API, which llama-server and PolyStrata's server
//! both have (`--slot-save-path DIR`, `POST /slots/0?action=save|restore {"filename"}`): one file per chat and model in
//! the open folder's `.harness\kvcache\slots`, on the workspace's own drive. `slotcache.rs` does the saving and
//! restoring; this module decides whether it is on, where, and what it costs. Each save is a whole snapshot of the chat
//! (the engines have no partial save), so saves are kept rare. The cache holds the model's computed state for the
//! prompt, not text: it adds nothing to the context.
//!
//! The setting is "auto", "on" or "off". Auto follows the drive the cache would be written to:
//! - an SSD: off, to spare its write endurance (the user's choice: speed is not worth the wear by default);
//! - an HDD: on, when reading the cache back is faster than the engine reading the prompt again. That is decided per
//!   token, so the prompt's length does not matter: the drive reads `speed / KV bytes per token` tokens a second,
//!   the engine reads `prefill` tokens a second (measured on this PC, from the engine's own timings);
//! - a drive whose kind is unknown: off.
use crate::util::LockExt;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// What a hard disk reads in sequence, conservatively (bytes per second).
const HDD_BYTES_PER_SEC: f64 = 120e6;
/// The disk has to beat re-reading by this much to be worth it (seeks, a cold file cache).
const MARGIN: f64 = 1.5;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Drive {
    Ssd,
    Hdd,
    Unknown,
}

/// Whether the cache is kept on disk, and why, in words for the settings page.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Decision {
    pub on: bool,
    pub reason: String,
}

/// The pure rule (see the module docs). `disk_tok_s`: how fast the drive gives back a saved prompt, in tokens per
/// second; `prefill_tok_s`: how fast the engine reads one. Either can be unknown.
pub fn decide(mode: &str, drive: Drive, disk_tok_s: Option<f64>, prefill_tok_s: Option<f64>) -> Decision {
    let d = |on: bool, reason: &str| Decision { on, reason: reason.into() };
    match mode {
        "on" => d(true, "On, as you chose."),
        "off" => d(false, "Off, as you chose."),
        _ => match drive {
            Drive::Ssd => d(false, "Off by default: the folder is on an SSD, and saving the cache there spends its write endurance. Not recommended, but you can turn it on."),
            Drive::Unknown => d(false, "Off by default: Windows doesn't say whether this drive is an SSD or a hard disk."),
            Drive::Hdd => match (disk_tok_s, prefill_tok_s) {
                (Some(disk), Some(pre)) if disk < pre * MARGIN => d(
                    false,
                    &format!("Off: this model reads prompts at about {pre:.0} tokens/s, faster than this hard disk would give a saved one back (about {disk:.0} tokens/s)."),
                ),
                (Some(disk), Some(pre)) => d(
                    true,
                    &format!("On: this hard disk gives a saved prompt back at about {disk:.0} tokens/s, faster than the model reads one ({pre:.0} tokens/s)."),
                ),
                _ => d(true, "On: the folder is on a hard disk, which reads a saved prompt back faster than a large local model reads it again."),
            },
        },
    }
}

/// Bytes one cached value takes for a KV cache type (llama.cpp's and PolyStrata's names).
pub fn bytes_per_value(t: &str) -> f64 {
    match t.trim().to_lowercase().as_str() {
        "f32" => 4.0,
        "f16" | "bf16" | "fp16" | "" => 2.0,
        "q8_0" | "int8" => 1.0625,
        "q5_0" | "q5_1" => 0.6875,
        "q4_0" | "q4_1" | "iq4_nl" => 0.5625,
        _ => 2.0,
    }
}

/// The KV cache types of a PolyStrata `--kv` value (k8v4: 8-bit keys, 4-bit values).
pub fn poly_kv_types(kv: &str) -> (&'static str, &'static str) {
    match kv.trim().to_lowercase().as_str() {
        "k8v4" => ("int8", "q4_0"),
        "q4_0" => ("q4_0", "q4_0"),
        "int8" | "q8_0" => ("int8", "int8"),
        _ => ("f16", "f16"),
    }
}

/// How fast a hard disk gives back a saved prompt of a model, in tokens per second.
pub fn hdd_tok_s(bytes_per_token: f64) -> Option<f64> {
    (bytes_per_token > 0.0).then(|| HDD_BYTES_PER_SEC / bytes_per_token)
}

// ---------------------------------------------------------------------------------------------
// Which kind of drive a folder is on

static DRIVES: LazyLock<Mutex<HashMap<String, (Drive, String)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The drive letter of a path ("D"), or None for a network or other path.
fn drive_letter(p: &Path) -> Option<String> {
    let s = p.to_string_lossy();
    let mut c = s.chars();
    match (c.next(), c.next()) {
        (Some(l), Some(':')) if l.is_ascii_alphabetic() => Some(l.to_ascii_uppercase().to_string()),
        _ => None,
    }
}

/// SSD, hard disk or unknown, with the drive's name. Asks Windows once per drive letter (it takes a second).
pub fn drive_of(p: &Path) -> (Drive, String) {
    let Some(letter) = drive_letter(p) else { return (Drive::Unknown, String::new()) };
    if let Some(v) = DRIVES.lk().get(&letter) {
        return v.clone();
    }
    let v = query_drive(&letter);
    DRIVES.lk().insert(letter, v.clone());
    v
}

#[cfg(windows)]
fn query_drive(letter: &str) -> (Drive, String) {
    use std::os::windows::process::CommandExt;
    let script = format!(
        "$p = Get-Partition -DriveLetter {letter} -ErrorAction Stop; $d = Get-PhysicalDisk | Where-Object {{ $_.DeviceId -eq [string]$p.DiskNumber }}; \"$($d.MediaType)|$($d.BusType)|$($d.FriendlyName)\""
    );
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(std::process::Stdio::null())
        .creation_flags(0x0800_0000)
        .output();
    match out {
        Ok(o) if o.status.success() => parse_drive(&String::from_utf8_lossy(&o.stdout)),
        _ => (Drive::Unknown, String::new()),
    }
}

#[cfg(not(windows))]
fn query_drive(_letter: &str) -> (Drive, String) {
    (Drive::Unknown, String::new())
}

/// "SSD|NVMe|Samsung …" → (Ssd, "Samsung …"). An NVMe drive is an SSD even when its media type is not given.
pub fn parse_drive(line: &str) -> (Drive, String) {
    let mut parts = line.trim().splitn(3, '|');
    let (media, bus, name) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or("").trim().to_string());
    let kind = match (media.trim().to_uppercase().as_str(), bus.trim().to_uppercase().as_str()) {
        ("SSD", _) | (_, "NVME") => Drive::Ssd,
        ("HDD", _) => Drive::Hdd,
        _ => Drive::Unknown,
    };
    (kind, name)
}

// ---------------------------------------------------------------------------------------------
// Prefill speed, measured from the engine's timings

fn prefill_path() -> PathBuf {
    crate::store::data_dir().join("kvcache").join("prefill.json")
}

static PREFILL: LazyLock<Mutex<HashMap<String, f64>>> =
    LazyLock::new(|| Mutex::new(std::fs::read_to_string(prefill_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()));

/// Remember how fast a model read a prompt (only reads long enough to measure; the newest one wins).
pub fn note_prefill(model_id: &str, prompt_n: u64, prompt_ms: f64) {
    if model_id.is_empty() || prompt_n < 512 || prompt_ms <= 0.0 {
        return;
    }
    let tok_s = prompt_n as f64 / (prompt_ms / 1000.0);
    let snapshot = {
        let mut m = PREFILL.lk();
        m.insert(model_id.to_string(), tok_s);
        serde_json::to_string(&*m).unwrap_or_default()
    };
    let p = prefill_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, snapshot);
}

pub fn prefill_of(model_id: &str) -> Option<f64> {
    PREFILL.lk().get(model_id).copied()
}

// ---------------------------------------------------------------------------------------------
// Where it goes, and what it holds

/// The chats' cache files: the folder chosen in Settings, else `<workspace>\.harness\kvcache` (so the cache sits on the
/// workspace's own drive and goes with it), else the app's data folder when no folder is open; then `slots`.
pub fn slots_dir(s: &crate::store::Settings) -> PathBuf {
    cache_base(s).join("slots")
}

fn cache_base(s: &crate::store::Settings) -> PathBuf {
    if !s.kv_disk_dir.trim().is_empty() {
        PathBuf::from(s.kv_disk_dir.trim())
    } else if !s.workspace.trim().is_empty() && Path::new(s.workspace.trim()).is_dir() {
        Path::new(s.workspace.trim()).join(".harness").join("kvcache")
    } else {
        crate::store::data_dir().join("kvcache")
    }
}

/// Create the cache folder, keeping it out of git and out of the agent's file searches: `.gitignore` for git (and for
/// the search tools inside a git repository), `.ignore` for the search tools anywhere.
fn make_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let root = dir.parent().filter(|p| p.file_name().is_some_and(|n| n == "kvcache")).unwrap_or(dir);
    for f in [".gitignore", ".ignore"] {
        let p = root.join(f);
        if !p.exists() {
            std::fs::write(p, "# the engine's saved prompt cache (Settings → Server): not for git or search\n*\n")?;
        }
    }
    Ok(())
}

fn dir_bytes(d: &Path) -> u64 {
    walkdir(d).iter().map(|(_, len, _)| len).sum()
}

/// Every file under `d`: (path, size, modified).
fn walkdir(d: &Path) -> Vec<(PathBuf, u64, u64)> {
    let mut out = vec![];
    let mut stack = vec![d.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(md) = e.metadata() else { continue };
            if md.is_dir() {
                stack.push(e.path());
            } else {
                let mt = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                out.push((e.path(), md.len(), mt));
            }
        }
    }
    out
}

/// Bytes written to the cache folders, counted from the files seen there: each new or rewritten file adds its size
/// once. A file rewritten twice between two looks counts once, so this is a lower bound.
fn ledger_path() -> PathBuf {
    crate::store::data_dir().join("kvcache").join("written.json")
}

pub fn count_writes(dirs: &[PathBuf]) -> u64 {
    count_writes_in(&ledger_path(), dirs)
}

fn count_writes_in(ledger_file: &Path, dirs: &[PathBuf]) -> u64 {
    let mut ledger: Value = std::fs::read_to_string(ledger_file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}));
    let mut total = ledger["total"].as_u64().unwrap_or(0);
    let mut seen: HashMap<String, String> = serde_json::from_value(ledger["seen"].clone()).unwrap_or_default();
    let mut now: HashMap<String, String> = HashMap::new();
    for d in dirs {
        for (p, len, mt) in walkdir(d) {
            let key = p.to_string_lossy().into_owned();
            let stamp = format!("{len}:{mt}");
            if seen.get(&key) != Some(&stamp) {
                total += len;
            }
            now.insert(key, stamp);
        }
    }
    seen.retain(|k, _| now.contains_key(k));
    seen.extend(now);
    ledger["total"] = json!(total);
    ledger["seen"] = json!(seen);
    if let Some(d) = ledger_file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(ledger_file, ledger.to_string());
    total
}

// ---------------------------------------------------------------------------------------------
// Engine start

/// The decision for a folder and a model.
pub fn decision_for(s: &crate::store::Settings, dir: &Path, model_id: &str, bytes_per_token: f64) -> (Decision, Drive, String) {
    let probe = dir.ancestors().find(|a| a.exists()).unwrap_or(dir);
    let (drive, name) = drive_of(probe);
    let disk = if drive == Drive::Hdd { hdd_tok_s(bytes_per_token) } else { None };
    (decide(&s.kv_disk, drive, disk, prefill_of(model_id)), drive, name)
}

/// What an engine is started with so chats can save their prompt cache.
pub struct SlotSetup {
    pub dir: PathBuf,
    /// whether chats that have no setting of their own save (the global rule: Settings, the drive, the speed)
    pub default_on: bool,
    /// a line for the engine log
    pub line: String,
}

/// The folder to start an engine with `--slot-save-path`. It is given whether or not the global rule is on, because a
/// chat can turn saving on for itself (slotcache.rs decides per chat); None only when the folder cannot be made.
pub fn engine_slot_setup(s: &crate::store::Settings, model_id: &str, bytes_per_token: f64) -> Option<SlotSetup> {
    let dir = slots_dir(s);
    let (d, _, _) = decision_for(s, &dir, model_id, bytes_per_token);
    if let Err(e) = make_dir(&dir) {
        crate::log::write("warn", "kvcache", &format!("cannot create {}: {e}", dir.display()), None, None);
        return None;
    }
    let line = if d.on {
        format!("[harness] prompt cache on disk: {} (at most {} GB). {}", dir.display(), s.kv_disk_max_gb.max(1), d.reason)
    } else {
        format!("[harness] prompt cache on disk: off for chats by default. {} A chat can turn it on for itself.", d.reason)
    };
    Some(SlotSetup { dir, default_on: d.on, line })
}

// ---------------------------------------------------------------------------------------------
// The settings page

#[derive(Serialize)]
pub struct KvDiskInfo {
    pub mode: String,
    pub dir: String,
    pub drive: Drive,
    pub drive_name: String,
    /// the decision for the loaded model (or for a typical model when none is loaded)
    pub decision: Decision,
    pub used_bytes: u64,
    /// at least this much was written to the cache folders so far
    pub written_bytes: u64,
    pub max_gb: u32,
    pub prefill_tok_s: Option<f64>,
    pub disk_tok_s: Option<f64>,
}

/// KV bytes per token of the model loaded now, from its GGUF header and the cache type it runs with.
async fn loaded_model(eng: &crate::engine::Engine) -> Option<(String, f64)> {
    let st = eng.status().await;
    if st.model_id.is_empty() {
        return None;
    }
    let s = crate::store::load_settings();
    let m = crate::models::cached_or_scan(&s).into_iter().find(|m| m.id == st.model_id)?;
    let per_token = if st.engine == "polystrata" {
        let (k, v) = poly_kv_types(s.model_configs.get(&m.id).and_then(|c| c.kv.as_deref()).unwrap_or("int8"));
        m.kv.bytes_per_token(bytes_per_value(k), bytes_per_value(v))
    } else {
        let (k, v) = crate::engine::kv_types(&s);
        m.kv.bytes_per_token(bytes_per_value(&k), bytes_per_value(&v))
    };
    Some((m.id.clone(), per_token))
}

#[tauri::command]
pub async fn kv_disk_info(eng: tauri::State<'_, crate::engine::Engine>) -> Result<KvDiskInfo, String> {
    let s = crate::store::load_settings();
    let loaded = loaded_model(&eng).await;
    tokio::task::spawn_blocking(move || {
        let dir = slots_dir(&s);
        let (model, bpt) = loaded.unwrap_or_default();
        let (decision, drive, drive_name) = decision_for(&s, &dir, &model, bpt);
        let dirs = vec![dir.clone()];
        KvDiskInfo {
            mode: if s.kv_disk.is_empty() { "auto".into() } else { s.kv_disk.clone() },
            dir: dir.to_string_lossy().into_owned(),
            drive,
            drive_name,
            decision,
            used_bytes: dirs.iter().map(|d| dir_bytes(d)).sum(),
            written_bytes: count_writes(&dirs),
            max_gb: s.kv_disk_max_gb,
            prefill_tok_s: prefill_of(&model),
            disk_tok_s: if drive == Drive::Hdd { hdd_tok_s(bpt) } else { None },
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// Delete the saved caches. Refused while a model is loaded: its engine may be writing them.
#[tauri::command]
pub async fn kv_disk_clear(eng: tauri::State<'_, crate::engine::Engine>) -> Result<u64, String> {
    if !eng.status().await.model_id.is_empty() {
        return Err("unload the model first: its engine may be using the saved cache".into());
    }
    let s = crate::store::load_settings();
    let mut freed = 0;
    for d in [slots_dir(&s)] {
        if !d.is_dir() {
            continue;
        }
        freed += dir_bytes(&d);
        std::fs::remove_dir_all(&d).map_err(|e| format!("could not delete {}: {e}", d.display()))?;
    }
    crate::log::info("kvdisk", &format!("cleared the prompt cache on disk ({freed} bytes)"));
    Ok(freed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_the_drive() {
        assert!(!decide("auto", Drive::Ssd, None, None).on);
        assert!(decide("auto", Drive::Ssd, None, None).reason.contains("Not recommended"));
        assert!(!decide("auto", Drive::Unknown, None, None).on);
        assert!(decide("auto", Drive::Hdd, None, None).on);
        assert!(decide("", Drive::Hdd, None, None).on, "an unset mode is auto");
    }

    #[test]
    fn an_hdd_is_used_only_when_it_beats_reading_the_prompt_again() {
        // a large model reading 300 tokens/s; the disk gives back 3000: on
        assert!(decide("auto", Drive::Hdd, Some(3000.0), Some(300.0)).on);
        // a fast GPU reading 4000 tokens/s; the disk gives back 1000: off
        let d = decide("auto", Drive::Hdd, Some(1000.0), Some(4000.0));
        assert!(!d.on && d.reason.contains("faster than this hard disk"));
        // close calls stay off (seeks, a cold file cache)
        assert!(!decide("auto", Drive::Hdd, Some(1200.0), Some(1000.0)).on);
    }

    #[test]
    fn the_user_can_override_either_way() {
        assert!(decide("on", Drive::Ssd, None, None).on);
        assert!(!decide("off", Drive::Hdd, Some(9e9), Some(1.0)).on);
    }

    #[test]
    fn drive_kinds_are_read_from_windows_answer() {
        assert_eq!(parse_drive("SSD|SATA|Samsung SSD 870 EVO 500GB\r\n"), (Drive::Ssd, "Samsung SSD 870 EVO 500GB".into()));
        assert_eq!(parse_drive("HDD|SATA|WDC WD10EZRZ").0, Drive::Hdd);
        assert_eq!(parse_drive("Unspecified|NVMe|Some NVMe").0, Drive::Ssd);
        assert_eq!(parse_drive("Unspecified|USB|Stick").0, Drive::Unknown);
        assert_eq!(parse_drive("").0, Drive::Unknown);
        assert_eq!(drive_letter(Path::new(r"d:\x")), Some("D".into()));
        assert_eq!(drive_letter(Path::new(r"\\server\share")), None);
    }

    #[test]
    fn cache_types_and_disk_speed() {
        assert_eq!(bytes_per_value("f16"), 2.0);
        assert_eq!(bytes_per_value("q8_0"), 1.0625);
        assert_eq!(poly_kv_types("k8v4"), ("int8", "q4_0"));
        // 120 MB/s over 60 KB per token: 2000 tokens a second
        assert_eq!(hdd_tok_s(60_000.0).map(|t| t.round()), Some(2000.0));
        assert_eq!(hdd_tok_s(0.0), None);
    }

    #[test]
    fn writes_are_counted_once_per_new_or_changed_file() {
        let d = std::env::temp_dir().join(format!("harness_kvdisk_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cache = d.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let ledger = d.join("written.json");
        let dirs = std::slice::from_ref(&cache);
        assert_eq!(count_writes_in(&ledger, dirs), 0);
        std::fs::write(cache.join("a.bin"), vec![0u8; 1000]).unwrap();
        assert_eq!(count_writes_in(&ledger, dirs), 1000);
        assert_eq!(count_writes_in(&ledger, dirs), 1000, "an unchanged file is not counted again");
        std::fs::write(cache.join("a.bin"), vec![0u8; 3000]).unwrap();
        assert_eq!(count_writes_in(&ledger, dirs), 4000, "a rewritten file counts again");
        std::fs::remove_file(cache.join("a.bin")).unwrap();
        assert_eq!(count_writes_in(&ledger, dirs), 4000, "deleting is not writing");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_cache_folder_keeps_out_of_git_and_search() {
        let ws = std::env::temp_dir().join(format!("harness_kvws_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let s = crate::store::Settings { workspace: ws.to_string_lossy().into_owned(), ..Default::default() };
        let dir = slots_dir(&s);
        assert_eq!(dir, ws.join(".harness").join("kvcache").join("slots"));
        make_dir(&dir).unwrap();
        for f in [".gitignore", ".ignore"] {
            assert!(std::fs::read_to_string(ws.join(".harness/kvcache").join(f)).unwrap().lines().any(|l| l == "*"));
        }
        // the agent's search tools walk with the ignore crate: nothing in the cache is listed
        std::fs::write(dir.join("slot.bin"), b"x").unwrap();
        std::fs::write(ws.join("main.py"), b"x").unwrap();
        let seen: Vec<String> = ignore::WalkBuilder::new(&ws).hidden(false).build().flatten().map(|e| e.path().to_string_lossy().into_owned()).collect();
        assert!(seen.iter().any(|p| p.ends_with("main.py")) && !seen.iter().any(|p| p.ends_with("slot.bin")), "{seen:?}");
        // a chosen folder wins; no folder open falls back to the app's data folder
        let chosen = crate::store::Settings { kv_disk_dir: r"D:\cache".into(), ..s.clone() };
        assert_eq!(slots_dir(&chosen), PathBuf::from(r"D:\cache").join("slots"));
        assert!(slots_dir(&crate::store::Settings::default()).starts_with(crate::store::data_dir()));
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// Asks Windows about this PC's drives: run by hand with `cargo test real_drives -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_drives() {
        for l in ["C", "D", "E"] {
            println!("{l}: {:?}", drive_of(Path::new(&format!("{l}:\\"))));
        }
    }
}
