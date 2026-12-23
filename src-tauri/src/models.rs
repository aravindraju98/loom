//! Model library: scan GGUF files, read their headers, and decide which engine runs them.
use crate::util::LockExt;
use crate::{gguf, store};
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone, Debug, Default)]
pub struct ModelEntry {
    /// first shard path; unique id
    pub id: String,
    pub name: String,
    pub arch: String,
    pub quant: String,
    pub size_bytes: u64,
    pub ctx_train: u64,
    pub moe: bool,
    pub parts: Vec<String>,
    pub mmproj: Option<String>,
    /// "polystrata" | "llama" (after override)
    pub engine: String,
    /// "polystrata" | "llama" (before override)
    pub auto_engine: String,
    pub profile: Option<String>,
    /// PolyStrata: the KV cache format a load uses when none is chosen ("" = no profile), for the memory estimate
    pub poly_kv: String,
    /// PolyStrata: the engine its profile starts, "strata-poly" | "strata" ("" = no profile); their options differ
    pub poly_engine: String,
    /// PolyStrata pictures: "has" (its profile reads them), "can" (it can be added here), or ""
    pub poly_vision: String,
    /// attention shape from the GGUF header, for the load dialog's memory estimate
    pub kv: gguf::KvShape,
    /// MoE: experts per layer and experts used per token (0 = dense or not in the file), the load dialog's limits
    pub experts: u64,
    pub experts_used: u64,
}

#[derive(Clone, Debug)]
pub struct Profile {
    pub path: PathBuf,
    pub display: String,
    pub model_file: String, // lowercase file name of the main model gguf
}

/// The PolyStrata folders in the setting: several can be given, separated by `;` (e.g. an older install
/// beside a newer one). Each profile is started by the install it belongs to.
pub fn polystrata_roots(setting: &str) -> Vec<PathBuf> {
    setting.split(';').map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from).collect()
}

/// The PolyStrata install a profile belongs to: profiles live in `<install>\terminal\`.
pub fn profile_root(profile: &str) -> Option<PathBuf> {
    let dir = Path::new(profile).parent()?;
    (dir.file_name()?.eq_ignore_ascii_case("terminal")).then(|| dir.parent().map(Path::to_path_buf)).flatten()
}

pub fn strata_profiles(polystrata_dir: &str) -> Vec<Profile> {
    let mut out = vec![];
    for root in polystrata_roots(polystrata_dir) {
        out.extend(strata_profiles_in(&root));
    }
    out
}

fn strata_profiles_in(root: &Path) -> Vec<Profile> {
    let dir = root.join("terminal");
    let mut out = vec![];
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let p = e.path();
        let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
        if !(n.starts_with("strata-") && n.ends_with(".json")) {
            continue;
        }
        let Ok(t) = std::fs::read_to_string(&p) else { continue };
        let Ok(j) = serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')) else { continue };
        let args: Vec<String> = j["args"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        // the main model follows --model or --native
        let mut model = None;
        for w in args.windows(2) {
            if w[0] == "--model" || w[0] == "--native" {
                model = Some(w[1].clone());
                break;
            }
        }
        let Some(m) = model else { continue };
        let file = Path::new(&m).file_name().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        let display = j["display_name"].as_str().or(j["model_name"].as_str()).unwrap_or(&n).to_string();
        out.push(Profile { path: p, display, model_file: file });
    }
    out
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, depth + 1, out);
        } else if p.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("gguf")).unwrap_or(false) {
            out.push(p);
        }
    }
}

/// "foo-00002-of-00005.gguf" -> Some((2, 5))
fn shard_of(name: &str) -> Option<(u32, u32)> {
    let stem = name.strip_suffix(".gguf")?;
    let i = stem.rfind("-of-")?;
    let total: u32 = stem[i + 4..].parse().ok()?;
    let head = &stem[..i];
    let j = head.rfind('-')?;
    let idx: u32 = head[j + 1..].parse().ok()?;
    Some((idx, total))
}

fn quant_from_name(name: &str) -> Option<String> {
    let re = regex::Regex::new(r"(?i)((?:UD-)?(?:IQ\d_[A-Z0-9]+|Q\d_[A-Z0-9_]+|Q\d_\d|BF16|F16|F32))").ok()?;
    re.captures(name).map(|c| c[1].to_uppercase())
}

pub fn scan(settings: &store::Settings) -> Vec<ModelEntry> {
    let profiles = strata_profiles(&settings.polystrata_dir);
    let mut files = vec![];
    for d in &settings.model_dirs {
        walk(Path::new(d), 0, &mut files);
    }
    let mmprojs: Vec<PathBuf> =
        files.iter().filter(|p| p.file_name().and_then(|s| s.to_str()).map(|s| s.to_lowercase().contains("mmproj")).unwrap_or(false)).cloned().collect();
    let mut seen: HashSet<(String, u64)> = HashSet::new();
    let mut out = vec![];
    for f in &files {
        let fname = f.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
        if fname.to_lowercase().contains("mmproj") {
            continue;
        }
        let shard = shard_of(&fname);
        if matches!(shard, Some((i, _)) if i != 1) {
            continue;
        }
        let mut parts = vec![f.clone()];
        if let Some((_, total)) = shard {
            let prefix = &fname[..fname.rfind("-of-").unwrap()];
            let prefix = &prefix[..prefix.rfind('-').unwrap()];
            for k in 2..=total {
                let p = f.with_file_name(format!("{prefix}-{k:05}-of-{total:05}.gguf"));
                if p.exists() {
                    parts.push(p);
                }
            }
        }
        let size: u64 = parts.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
        if !seen.insert((fname.to_lowercase(), size)) {
            continue; // same file reachable from two folders
        }
        let info = gguf::read_info(f).unwrap_or_default();
        let quant = quant_from_name(&fname).or_else(|| info.file_type.and_then(gguf::file_type_name).map(String::from)).unwrap_or_else(|| "?".into());
        let dir = f.parent();
        let mmproj = mmprojs
            .iter()
            .find(|m| m.parent() == dir)
            .or_else(|| {
                // a projector for the same family anywhere in the library
                let stem = fname.split(['-', '_']).next().unwrap_or("").to_lowercase();
                mmprojs.iter().find(|m| !stem.is_empty() && m.file_name().and_then(|s| s.to_str()).map(|s| s.to_lowercase().contains(&stem)).unwrap_or(false))
            })
            .map(|m| m.to_string_lossy().into_owned());
        let id = f.to_string_lossy().into_owned();
        let profile = profiles.iter().find(|p| p.model_file == fname.to_lowercase());
        let auto_engine = if profile.is_some() { "polystrata" } else { "llama" };
        let mut engine = settings.engine_overrides.get(&id).map(String::as_str).unwrap_or(auto_engine).to_string();
        if engine == "polystrata" && profile.is_none() {
            engine = "llama".into(); // no launch profile: PolyStrata can't start it
        }
        // some GGUFs carry a useless general.name ("Hf"); fall back to the file name then
        let name = if info.name.chars().count() >= 5 { info.name.clone() } else { fname.trim_end_matches(".gguf").to_string() };
        out.push(ModelEntry {
            id,
            name: profile.map(|p| p.display.clone()).unwrap_or(name),
            arch: info.arch,
            quant,
            size_bytes: size,
            ctx_train: info.ctx_train.unwrap_or(0),
            moe: info.expert_count.unwrap_or(0) > 1,
            parts: parts.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
            mmproj,
            engine,
            auto_engine: auto_engine.into(),
            poly_kv: profile.map(|p| crate::engine::profile_kv(&p.path)).unwrap_or_default(),
            poly_engine: profile.map(|p| crate::engine::profile_engine(&p.path).to_string()).unwrap_or_default(),
            profile: profile.map(|p| p.path.to_string_lossy().into_owned()),
            poly_vision: profile.map(|p| crate::polyvision::state_of(&p.path)).unwrap_or_default(),
            kv: info.kv,
            experts: info.expert_count.unwrap_or(0),
            experts_used: info.expert_used.unwrap_or(0),
        });
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

static CACHE: std::sync::Mutex<Vec<ModelEntry>> = std::sync::Mutex::new(Vec::new());

/// The last scan's result, scanning once if there is none yet. Loading a model uses this so Load starts at once.
pub fn cached_or_scan(settings: &store::Settings) -> Vec<ModelEntry> {
    {
        let c = CACHE.lk();
        if !c.is_empty() {
            return c.clone();
        }
    }
    let v = scan(settings);
    *CACHE.lk() = v.clone();
    v
}

/// Why the first model folder that is there but cannot be read fails (a damaged drive, no permission): without this
/// it looks like an empty folder. On a damaged drive the folder opens and only reading its entries fails.
pub fn unreadable(dirs: &[String]) -> Option<String> {
    dirs.iter().filter(|d| !d.trim().is_empty()).find_map(|d| match std::fs::read_dir(d).and_then(|mut entries| entries.try_for_each(|e| e.map(|_| ()))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Some(format!("Windows could not read the model folder {d}: {e}")),
        _ => None,
    })
}

#[tauri::command]
pub async fn models_scan() -> Result<Vec<ModelEntry>, String> {
    let s = store::load_settings();
    let (v, bad) = tauri::async_runtime::spawn_blocking(move || (scan(&s), unreadable(&s.model_dirs))).await.map_err(|e| format!("scan crashed: {e}"))?;
    *CACHE.lk() = v.clone();
    if let Some(why) = bad {
        crate::log::error("models", &why);
        if v.is_empty() {
            return Err(why);
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn several_polystrata_folders() {
        assert_eq!(polystrata_roots(r" D:\PolyStrata ; D:\PolyStrata2;"), vec![PathBuf::from(r"D:\PolyStrata"), PathBuf::from(r"D:\PolyStrata2")]);
        assert_eq!(profile_root(r"D:\PolyStrata2\terminal\strata-qwen4.json"), Some(PathBuf::from(r"D:\PolyStrata2")));
        assert_eq!(profile_root(r"C:\elsewhere\strata-x.json"), None);
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_named() {
        let d = std::env::temp_dir().join(format!("harness-unreadable-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let file = d.join("not-a-folder");
        std::fs::write(&file, "x").unwrap();
        let s = |p: &Path| p.to_string_lossy().to_string();
        assert_eq!(unreadable(&[s(&d), s(&d.join("gone")), String::new()]), None);
        assert!(unreadable(&[s(&d), s(&file)]).unwrap().contains("not-a-folder"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn shard_parse() {
        assert_eq!(shard_of("Model-Q2_0-00002-of-00005.gguf"), Some((2, 5)));
        assert_eq!(shard_of("Model-Q4_K_M.gguf"), None);
    }
    #[test]
    fn quant_parse() {
        assert_eq!(quant_from_name("Qwen3.6-35B-A3B-UD-Q4_K_M.gguf").as_deref(), Some("UD-Q4_K_M"));
        assert_eq!(quant_from_name("x-GSQ-RCO-Q2_0-00001-of-00002.gguf").as_deref(), Some("Q2_0"));
    }
}

#[cfg(test)]
mod scan_debug {
    #[test]
    fn scan_default_settings() {
        let t = std::time::Instant::now();
        let r = std::panic::catch_unwind(|| super::scan(&crate::store::Settings::default()));
        println!("scan took {:?}", t.elapsed());
        match r {
            Ok(v) => {
                println!("{} models", v.len());
                for m in v {
                    println!("{} | {} | {}", m.name, m.engine, m.id);
                }
            }
            Err(_) => println!("PANIC in scan"),
        }
    }
}
