//! JSON persistence under %APPDATA%\harness.
use crate::util::{write_atomic, LockExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let d = base.join("harness");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Chats made with no folder open (and older chats not yet placed in a folder): the app's data folder.
fn chats_dir() -> PathBuf {
    let d = data_dir().join("chats");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Where a folder's chats are kept: `<folder>\.harness\chats`, so they belong to the folder (and move with it). The
/// app's data folder when no folder is given, or when the folder can't be written (read-only, a gone network drive).
pub fn chats_dir_for(ws: &str) -> PathBuf {
    let w = ws.trim().trim_end_matches(['\\', '/']);
    if !w.is_empty() && Path::new(w).is_dir() {
        let d = Path::new(w).join(".harness").join("chats");
        if ensure_chat_dir(&d).is_ok() {
            return d;
        }
    }
    chats_dir()
}

/// Create a folder's chat store, keeping it out of git (chats hold code and command output) and out of the agent's
/// file searches (old conversations are not the project).
fn ensure_chat_dir(d: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(d)?;
    for f in [".gitignore", ".ignore"] {
        let p = d.join(f);
        if !p.exists() {
            std::fs::write(p, "# Harness chats of this folder: not for git or search\n*\n")?;
        }
    }
    Ok(())
}

/// The open folder's chat store.
fn current_chats_dir() -> PathBuf {
    chats_dir_for(&load_settings().workspace)
}

/// Same folder, whatever the case and trailing separator (Windows paths).
pub fn same_folder(a: &str, b: &str) -> bool {
    let n = |s: &str| s.trim().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    !a.trim().is_empty() && n(a) == n(b)
}

/// Every chat store to look in: the open folder's, recent folders', and the app's own (each once).
fn all_chat_dirs() -> Vec<(String, PathBuf)> {
    let s = load_settings();
    let mut out: Vec<(String, PathBuf)> = vec![];
    let mut push = |ws: &str| {
        let w = ws.trim().trim_end_matches(['\\', '/']).to_string();
        if w.is_empty() || !Path::new(&w).join(".harness").join("chats").is_dir() || out.iter().any(|(f, _)| same_folder(f, &w)) {
            return;
        }
        out.push((w.clone(), Path::new(&w).join(".harness").join("chats")));
    };
    push(&s.workspace);
    for w in &s.recent_workspaces {
        push(w);
    }
    out.push((String::new(), chats_dir()));
    out
}

/// The project folders the app knows (the open one and the recent ones) that have chats.
pub fn known_projects() -> Vec<PathBuf> {
    all_chat_dirs().into_iter().filter(|(f, _)| !f.is_empty()).map(|(f, _)| PathBuf::from(f)).collect()
}

/// The store holding chat `id`: `folder` first when given ("" is the app's own), then every other store.
fn find_chat_dir(id: &str, folder: Option<&str>) -> Option<PathBuf> {
    let id = safe_id(id).ok()?;
    let mut dirs: Vec<PathBuf> = vec![];
    if let Some(f) = folder {
        dirs.push(if f.trim().is_empty() { chats_dir() } else { Path::new(f.trim()).join(".harness").join("chats") });
    }
    dirs.push(current_chats_dir());
    dirs.extend(all_chat_dirs().into_iter().map(|(_, d)| d));
    dirs.into_iter().find(|d| d.join(format!("{id}.json")).is_file())
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub model_dirs: Vec<String>,
    pub polystrata_dir: String,
    /// where PolyStrata installs save model files (its data folder); empty = PolyStrata's own default
    pub polystrata_data_dir: String,
    /// keep the engine's prompt cache on disk: "auto" (off on an SSD, on for a hard disk when faster), "on", "off"
    pub kv_disk: String,
    /// its folder for llama.cpp (empty: the app's data folder)
    pub kv_disk_dir: String,
    /// the most it may take, in GB
    pub kv_disk_max_gb: u32,
    pub llama_server: String,
    pub workspace: String,
    pub ctx: u32,
    pub max_turns: u32,
    pub auto_approve: bool,
    pub temperature: f32,
    pub system_prompt: String,
    /// index the workspace's definitions: an overview in the prompt plus the code_map tool
    pub code_map: bool,
    /// before the agent says it is done after changing files, run the project's own check (type-check, tests) and
    /// give it the result (verify.rs)
    pub verify_work: bool,
    /// model id (first shard path) -> "polystrata" | "llama"
    pub engine_overrides: HashMap<String, String>,

    // --- hosting (LM Studio "server" options); applied the next time a model is loaded ---
    /// false = 127.0.0.1 only, true = 0.0.0.0 (reachable from other devices on the network)
    pub serve_on_network: bool,
    /// when set, the engine requires it on /v1/* (Bearer); the built-in chat sends it automatically
    pub api_key: String,
    pub poly_port: u16,
    pub llama_port: u16,
    /// llama.cpp: -1 = auto (--fit), otherwise an exact `-ngl`
    pub gpu_layers: i32,
    /// llama.cpp flash attention: "auto" | "on" | "off"
    pub flash_attn: String,
    /// llama.cpp KV cache types, e.g. f16 or q4_0. "" = the harness default, q8_0 (V stays f16 with flash attention off)
    pub cache_type_k: String,
    pub cache_type_v: String,
    /// llama.cpp parallel slots (0 = default)
    pub parallel: u32,
    /// extra llama-server arguments, appended last (quotes allowed)
    pub llama_extra_args: String,
    /// remote OpenAI-compatible endpoints
    pub providers: Vec<Provider>,
    /// optional Hugging Face access token (gated models)
    pub hf_token: String,
    /// web_search and web_fetch for the model (with tools on)
    pub web_tools: bool,
    /// when a background command ends and no run is going on in its chat, start a turn so the model can act on it
    pub bg_autorun: bool,
    /// ask before each file change; off: edits inside the workspace just happen (outside it they are refused anyway)
    pub ask_file_edits: bool,
    /// commands in Agent mode: "ask" (every time), "allowlist" (shell_allow runs, the rest asks) or "auto" (run
    /// everything); "" follows auto_approve, the older switch
    pub run_mode: String,
    /// ask before anything outside the workspace: file tools on other paths, commands naming them or changing the system
    pub protect_external: bool,
    /// ask before deleting files
    pub protect_delete: bool,
    /// ask before changing dotfiles (.env, .git, .vscode…)
    pub protect_dotfiles: bool,
    /// ask before MCP tools that may change things, even when commands run without asking
    pub protect_mcp: bool,
    /// Brave Search API key for web_search; without one it uses DuckDuckGo's plain results page
    pub brave_key: String,
    /// keys above are kept in Windows Credential Manager, not in settings.json
    pub secrets_in_keyring: bool,

    // --- permissions ---
    /// shell commands starting with one of these run without asking (e.g. "git status", "npm test")
    pub shell_allow: Vec<String>,
    /// shell commands containing one of these are refused
    pub shell_deny: Vec<String>,
    /// the first-run setup guide was finished or dismissed: it is not offered again by itself
    pub onboarding_done: bool,
    /// most processes a shell command may have alive at once (0 = no limit); see sandbox.rs for where it is enforced
    pub shell_max_processes: u32,
    /// most memory, in MiB, the processes of a shell command may commit together (0 = no limit)
    pub shell_max_memory_mib: u64,
    /// tools trusted in a workspace without asking: "tool_name@C:\path\to\workspace"
    pub trusted: Vec<String>,

    // --- appearance and workspace ---
    /// "graphite" | "dusk" | "hearth" | "classic" | "glass" | "liquid" | "mist" | "paper" | "light" | "system" |
    /// "system-soft-cool" | "system-soft-warm" (the UI resolves it; unknown values show Graphite)
    pub theme: String,
    /// Frosted glass: how dark the neutral tint over the blurred desktop is, 0-90 percent (hides the Windows accent colour)
    pub glass_tint: u8,
    /// Frosted glass: the tint colour, "#rrggbb"
    pub glass_color: String,
    /// Frosted glass: true = the app's own tint (glass_color), false = Windows' backdrop and tint
    pub glass_own_tint: bool,
    /// Liquid glass: bend what is under floating pieces near their edges
    pub glass_refract: bool,
    /// Liquid glass: how tinted the glass is, 0 (clear) to 90 percent; its own so Frosted glass's tint doesn't carry over
    pub liquid_tint: u8,
    /// a Windows notification when a run finishes or needs approval while the app is in the background
    pub notify: bool,
    /// your changes to each theme: theme name → token (e.g. "bg", "accent", "radius") → value
    pub theme_custom: HashMap<String, HashMap<String, String>>,
    /// names of agent skills turned off (every skill found is on unless listed here)
    pub skills_off: Vec<String>,
    /// most recent first, at most 8
    pub recent_workspaces: Vec<String>,

    /// per-model load options (model id -> overrides of the global engine settings)
    pub model_configs: HashMap<String, LoadConfig>,
}

/// Load options for one model, LM Studio style. Unset fields use the global settings.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct LoadConfig {
    // llama.cpp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ctx: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_layers: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flash_attn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_type_k: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_type_v: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallel: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_args: Option<String>,
    /// -b: tokens per evaluation batch (prompt processing)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch: Option<u32>,
    /// -ub: physical batch size
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ubatch: Option<u32>,
    /// false: keep the KV cache in system RAM (--no-kv-offload)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kv_offload: Option<bool>,
    /// --mlock: keep the model in RAM (no swapping out)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mlock: Option<bool>,
    /// false: read the whole file into memory instead of mapping it (--no-mmap)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mmap: Option<bool>,
    /// MoE: keep the expert weights of the first N layers on the CPU (--n-cpu-moe; all layers = --cpu-moe)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_moe: Option<u32>,
    /// MoE: experts used per token (overrides `<arch>.expert_used_count`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experts_used: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rope_freq_base: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rope_freq_scale: Option<f64>,
    /// --kv-unified: one KV buffer shared by the parallel slots
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kv_unified: Option<bool>,
    /// speculative decoding: a small draft model with the same tokenizer (-md)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft_model: Option<String>,
    /// --draft-max: tokens drafted per step
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft_max: Option<u32>,
    // PolyStrata (strata-poly); ctx above maps to --max-context
    /// --kv: fp16 | q8_0 | q4_0 | int8 | int8k | fp8
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kv: Option<String>,
    /// CPU threads (llama.cpp -t, PolyStrata --threads)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tail_skip: Option<u32>,
    /// env STRATA_HIP_VALUE_SPLIT=1 (AMD: faster attention at long context)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hip_value_split: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_pool: Option<bool>,
    /// --prompt-batch: prompt tokens read at a time
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_batch: Option<u32>,
    /// --expert-swaps: experts that may move into VRAM while an answer is written (0 = the cache stays as loaded)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expert_swaps: Option<u32>,
    /// --ram-experts-mib: RAM held for the experts outside VRAM
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_experts_mib: Option<u32>,
    /// --lock-experts: the experts outside VRAM stay in RAM (Windows can't hand it to other programs)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock_experts: Option<bool>,
    /// false: --no-draft (no guessing ahead)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poly_draft: Option<bool>,
    /// which drafter guesses ahead: "auto" | "mtp" | "dflash2" | "off" (PolyStrata's own "drafting" setting in the run config)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poly_drafting: Option<String>,
    /// any other strata-poly flags, e.g. "--cache-bias 0.5 --kv-whole"; each replaces the same flag in the profile
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poly_extra_args: Option<String>,
}

impl LoadConfig {
    /// The global settings with this model's llama.cpp overrides applied.
    pub fn merged(&self, s: &Settings) -> Settings {
        let mut m = s.clone();
        if let Some(v) = self.ctx {
            m.ctx = v;
        }
        if let Some(v) = self.gpu_layers {
            m.gpu_layers = v;
        }
        if let Some(v) = &self.flash_attn {
            m.flash_attn = v.clone();
        }
        if let Some(v) = &self.cache_type_k {
            m.cache_type_k = v.clone();
        }
        if let Some(v) = &self.cache_type_v {
            m.cache_type_v = v.clone();
        }
        if let Some(v) = self.parallel {
            m.parallel = v;
        }
        if let Some(v) = &self.extra_args {
            m.llama_extra_args = v.clone();
        }
        m
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// e.g. https://api.openai.com/v1 , http://192.168.1.5:1234/v1 , https://openrouter.ai/api/v1
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            // machine-specific paths are chosen in Settings on first run, not baked in
            model_dirs: vec![],
            polystrata_dir: String::new(),
            polystrata_data_dir: String::new(),
            kv_disk: "auto".into(),
            kv_disk_dir: String::new(),
            kv_disk_max_gb: 20,
            llama_server: String::new(),
            workspace: String::new(),
            ctx: 32768,
            max_turns: 60,
            auto_approve: false,
            temperature: 0.7,
            code_map: true,
            verify_work: true,
            system_prompt: "You are a helpful assistant running locally. When tools are available, use them to inspect and change files in the workspace instead of guessing. Be concise.".into(),
            engine_overrides: HashMap::new(),
            serve_on_network: false,
            api_key: String::new(),
            poly_port: 8090,
            llama_port: 8081,
            gpu_layers: -1,
            flash_attn: "auto".into(),
            cache_type_k: String::new(),
            cache_type_v: String::new(),
            parallel: 0,
            llama_extra_args: String::new(),
            providers: vec![],
            hf_token: String::new(),
            web_tools: true,
            bg_autorun: true,
            ask_file_edits: false,
            run_mode: String::new(),
            protect_external: true,
            protect_delete: true,
            protect_dotfiles: true,
            protect_mcp: true,
            brave_key: String::new(),
            secrets_in_keyring: false,
            shell_allow: vec![],
            shell_deny: vec![],
            onboarding_done: false,
            shell_max_processes: 512,
            shell_max_memory_mib: 0,
            trusted: vec![],
            theme: "graphite".into(),
            glass_tint: 55,
            glass_color: "#0a0b0e".into(),
            glass_own_tint: true,
            glass_refract: true,
            liquid_tint: 30,
            notify: true,
            theme_custom: HashMap::new(),
            skills_off: vec![],
            recent_workspaces: vec![],
            model_configs: HashMap::new(),
        }
    }
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

fn load_settings_file() -> Settings {
    std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

pub fn load_settings() -> Settings {
    let mut s = load_settings_file();
    if s.secrets_in_keyring {
        s.api_key = kr_get("api_key").unwrap_or_default();
        s.hf_token = kr_get("hf_token").unwrap_or_default();
        s.brave_key = kr_get("brave_key").unwrap_or_default();
        for p in s.providers.iter_mut() {
            p.api_key = kr_get(&format!("provider:{}", p.id)).unwrap_or_default();
        }
    }
    s
}

// ---- secrets in the OS credential store ------------------------------------------------------

const KR_SERVICE: &str = "harness";

fn kr_get(name: &str) -> Option<String> {
    keyring::Entry::new(KR_SERVICE, name).ok()?.get_password().ok()
}

fn kr_set(name: &str, value: &str) -> Result<(), String> {
    let e = keyring::Entry::new(KR_SERVICE, name).map_err(|e| e.to_string())?;
    if value.is_empty() {
        match e.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(x) => Err(x.to_string()),
        }
    } else {
        e.set_password(value).map_err(|e| e.to_string())
    }
}

/// Store every secret in the credential store; returns a copy with secrets blanked for disk.
fn move_secrets_out(s: &Settings) -> Result<Settings, String> {
    let prev = load_settings_file();
    kr_set("api_key", &s.api_key)?;
    kr_set("hf_token", &s.hf_token)?;
    kr_set("brave_key", &s.brave_key)?;
    for p in &s.providers {
        kr_set(&format!("provider:{}", p.id), &p.api_key)?;
    }
    for old in prev.providers.iter().filter(|o| !s.providers.iter().any(|p| p.id == o.id)) {
        let _ = kr_set(&format!("provider:{}", old.id), "");
    }
    let mut disk = s.clone();
    disk.api_key.clear();
    disk.hf_token.clear();
    disk.brave_key.clear();
    for p in disk.providers.iter_mut() {
        p.api_key.clear();
    }
    disk.secrets_in_keyring = true;
    Ok(disk)
}

/// Serialises every settings read-modify-write so two panels saving at once can't clobber each other.
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

pub fn save_settings(s: &Settings) -> Result<(), String> {
    let disk = match move_secrets_out(s) {
        Ok(d) => d,
        Err(e) => {
            crate::log::error("app", &format!("credential store unavailable, keys saved in settings.json: {e}"));
            Settings { secrets_in_keyring: false, ..s.clone() }
        }
    };
    let t = serde_json::to_string_pretty(&disk).map_err(|e| e.to_string())?;
    write_atomic(&settings_path(), t.as_bytes()).map_err(|e| format!("could not save settings: {e}"))?;
    // keep the log redactor in step with the keys it must hide
    let mut secrets = vec![s.api_key.clone(), s.hf_token.clone(), s.brave_key.clone()];
    secrets.extend(s.providers.iter().map(|p| p.api_key.clone()));
    crate::log::set_secrets(secrets);
    Ok(())
}

/// Merge only the given top-level fields into the stored settings and return the result.
pub fn patch_settings(patch: &Value) -> Result<Settings, String> {
    let Some(p) = patch.as_object() else { return Err("settings patch must be an object".into()) };
    let _g = SETTINGS_LOCK.lk();
    let mut cur = serde_json::to_value(load_settings()).map_err(|e| e.to_string())?;
    let obj = cur.as_object_mut().ok_or("bad settings")?;
    for (k, v) in p {
        if !obj.contains_key(k) {
            return Err(format!("unknown setting '{k}'"));
        }
        obj.insert(k.clone(), v.clone());
    }
    let merged: Settings = serde_json::from_value(cur).map_err(|e| format!("invalid setting value: {e}"))?;
    save_settings(&merged)?;
    Ok(merged)
}

fn safe_id(id: &str) -> Result<&str, String> {
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        Ok(id)
    } else {
        Err("bad chat id".into())
    }
}

#[tauri::command]
pub fn settings_get() -> Settings {
    load_settings()
}

/// Kept for compatibility; replaces the whole settings object.
#[tauri::command]
pub fn settings_set(settings: Settings) -> Result<(), String> {
    let _g = SETTINGS_LOCK.lk();
    save_settings(&settings)
}

#[tauri::command]
pub fn settings_patch(patch: Value) -> Result<Settings, String> {
    patch_settings(&patch)
}

// ---- chats -------------------------------------------------------------------------------
// `index.json` holds {id: {title, updated}} so listing chats doesn't parse every chat file.

static CHATS_LOCK: Mutex<()> = Mutex::new(());

fn index_path(dir: &Path) -> PathBuf {
    dir.join("index.json")
}

fn summary(j: &Value) -> Option<(String, Value)> {
    let id = j.get("id")?.as_str()?.to_string();
    Some((id, json!({"title": j.get("title").cloned().unwrap_or(Value::Null), "updated": j.get("updated").cloned().unwrap_or(json!(0))})))
}

fn rebuild_index(dir: &Path) -> Map<String, Value> {
    let mut m = Map::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") || p.file_name() == Some("index.json".as_ref()) {
            continue;
        }
        let Ok(t) = std::fs::read_to_string(&p) else { continue };
        let Ok(j) = serde_json::from_str::<Value>(&t) else { continue };
        if let Some((id, s)) = summary(&j) {
            m.insert(id, s);
        }
    }
    let _ = write_atomic(&index_path(dir), Value::Object(m.clone()).to_string().as_bytes());
    m
}

fn read_index(dir: &Path) -> Map<String, Value> {
    match std::fs::read_to_string(index_path(dir)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        Some(Value::Object(m)) => m,
        _ => rebuild_index(dir),
    }
}

fn write_index(dir: &Path, m: &Map<String, Value>) -> Result<(), String> {
    write_atomic(&index_path(dir), Value::Object(m.clone()).to_string().as_bytes()).map_err(|e| e.to_string())
}

pub fn list_chats_in(dir: &Path) -> Vec<Value> {
    let _g = CHATS_LOCK.lk();
    let mut v: Vec<Value> = read_index(dir).into_iter().map(|(id, s)| json!({"id": id, "title": s["title"], "updated": s["updated"]})).collect();
    if !dir.exists() {
        v.clear();
    }
    v.sort_by_key(|j| std::cmp::Reverse(j["updated"].as_u64().unwrap_or(0)));
    v
}

pub fn save_chat_in(dir: &Path, id: &str, chat: &Value) -> Result<(), String> {
    let id = safe_id(id)?;
    let text = serde_json::to_string(chat).map_err(|e| e.to_string())?;
    let _g = CHATS_LOCK.lk();
    write_atomic(&dir.join(format!("{id}.json")), text.as_bytes()).map_err(|e| format!("could not save chat: {e}"))?;
    let mut idx = read_index(dir);
    if let Some((_, s)) = summary(chat) {
        idx.insert(id.to_string(), s);
    }
    write_index(dir, &idx)
}

pub fn delete_chat_in(dir: &Path, id: &str) -> Result<(), String> {
    let id = safe_id(id)?;
    let _g = CHATS_LOCK.lk();
    let p = dir.join(format!("{id}.json"));
    if p.exists() {
        std::fs::remove_file(&p).map_err(|e| format!("could not delete chat: {e}"))?;
    }
    let mut idx = read_index(dir);
    idx.remove(id);
    write_index(dir, &idx)
}

/// The open folder's chats, newest first; with `all`, every folder's (recent folders and the app's own), each marked
/// with its folder ("" for the app's own).
#[tauri::command]
pub fn chat_list(all: Option<bool>) -> Vec<Value> {
    let s = load_settings();
    let here = s.workspace.trim().trim_end_matches(['\\', '/']).to_string();
    let dirs: Vec<(String, PathBuf)> = if all == Some(true) {
        all_chat_dirs()
    } else {
        let d = current_chats_dir();
        let folder = if d == chats_dir() { String::new() } else { here };
        vec![(folder, d)]
    };
    let mut out: Vec<Value> = vec![];
    for (folder, d) in dirs {
        for mut c in list_chats_in(&d) {
            if out.iter().any(|x| x["id"] == c["id"]) {
                continue;
            }
            c["folder"] = json!(folder);
            out.push(c);
        }
    }
    out.sort_by_key(|j| std::cmp::Reverse(j["updated"].as_u64().unwrap_or(0)));
    out
}

/// Chats whose title, messages or changed files contain every word of `query` (case ignored), newest first,
/// each with a short snippet around the first match.
pub fn search_chats_in(dir: &Path, query: &str, limit: usize) -> Vec<Value> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    if words.is_empty() {
        return vec![];
    }
    let mut out = vec![];
    for c in list_chats_in(dir) {
        let Some(id) = c["id"].as_str() else { continue };
        let Ok(t) = std::fs::read_to_string(dir.join(format!("{id}.json"))) else { continue };
        let Ok(j) = serde_json::from_str::<Value>(&t) else { continue };
        let title = j["title"].as_str().unwrap_or("");
        // what can be searched: the title, what was said, and the files the agent changed
        let mut parts: Vec<&str> = vec![title];
        for m in j["messages"].as_array().into_iter().flatten() {
            if let Some(s) = m["content"].as_str() {
                if m["role"] != "tool" && m["role"] != "summary" {
                    parts.push(s);
                }
            }
            if let Some(p) = m["ui"]["change"]["path"].as_str() {
                parts.push(p);
            }
        }
        let lower: Vec<String> = parts.iter().map(|s| s.to_lowercase()).collect();
        if !words.iter().all(|w| lower.iter().any(|s| s.contains(w.as_str()))) {
            continue;
        }
        // snippet: the first message (not the title) holding the first word
        let snippet =
            lower.iter().zip(&parts).skip(1).find_map(|(l, p)| l.find(words[0].as_str()).map(|at| snippet_at(p, at, words[0].len()))).unwrap_or_default();
        out.push(json!({"id": id, "title": title, "updated": c["updated"], "snippet": snippet, "folder": c["folder"].clone()}));
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// About 90 characters of `s` around byte offset `at` (from a lowercased copy, so it is clamped to char edges).
fn snippet_at(s: &str, at: usize, len: usize) -> String {
    let edge = |i: usize| (0..=i.min(s.len())).rev().find(|&k| s.is_char_boundary(k)).unwrap_or(0);
    let from = edge(at.saturating_sub(40));
    let to = edge((at + len + 50).min(s.len()));
    let mid: String = s[from..to].split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}{}{}", if from > 0 { "…" } else { "" }, mid, if to < s.len() { "…" } else { "" })
}

#[tauri::command]
pub async fn chat_search(query: String, all: Option<bool>) -> Vec<Value> {
    tokio::task::spawn_blocking(move || {
        let s = load_settings();
        let dirs: Vec<(String, PathBuf)> = if all == Some(true) { all_chat_dirs() } else { vec![(s.workspace.clone(), current_chats_dir())] };
        let mut out = vec![];
        for (folder, d) in dirs {
            for mut h in search_chats_in(&d, &query, 50) {
                h["folder"] = json!(folder);
                out.push(h);
            }
        }
        out.truncate(50);
        out
    })
    .await
    .unwrap_or_default()
}

/// A chat, from its folder's store (`folder`: where the list found it) or any store. It carries `workspace`: the folder
/// it belongs to ("" for the app's own), so the app knows whether the agent may continue it here.
#[tauri::command]
pub fn chat_load(id: String, folder: Option<String>) -> Result<Value, String> {
    let dir = find_chat_dir(&id, folder.as_deref()).ok_or("could not open chat: it is not in this folder or a recent one")?;
    let t = std::fs::read_to_string(dir.join(format!("{}.json", safe_id(&id)?))).map_err(|e| format!("could not open chat: {e}"))?;
    let mut j: Value = serde_json::from_str(&t).map_err(|e| format!("chat file is damaged: {e}"))?;
    if j["workspace"].as_str().unwrap_or("").is_empty() && dir != chats_dir() {
        // a folder's store: the folder holding it (its .harness\chats)
        if let Some(ws) = dir.parent().and_then(Path::parent) {
            j["workspace"] = json!(ws.to_string_lossy());
        }
    }
    Ok(j)
}

/// Save a chat into the store of the folder it belongs to. A chat that belongs to no folder yet is given the open one
/// (and leaves the app's own store, so it is not listed twice).
#[tauri::command]
pub fn chat_save(id: String, mut chat: Value) -> Result<(), String> {
    let ws = chat["workspace"].as_str().unwrap_or("").to_string();
    let here = load_settings().workspace;
    if ws.is_empty() && !here.trim().is_empty() && Path::new(here.trim()).is_dir() {
        let dir = chats_dir_for(&here);
        if dir != chats_dir() {
            chat["workspace"] = json!(here.trim().trim_end_matches(['\\', '/']));
            save_chat_in(&dir, &id, &chat)?;
            let _ = delete_chat_in(&chats_dir(), &id);
            return Ok(());
        }
    }
    save_chat_in(&chats_dir_for(&ws), &id, &chat)
}

#[tauri::command]
pub fn chat_rename(id: String, title: String, folder: Option<String>) -> Result<(), String> {
    let dir = find_chat_dir(&id, folder.as_deref()).ok_or("could not find the chat")?;
    let p = dir.join(format!("{}.json", safe_id(&id)?));
    let t = std::fs::read_to_string(&p).map_err(|e| format!("could not open chat: {e}"))?;
    let mut j: Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
    let title: String = title.trim().chars().take(120).collect();
    j["title"] = json!(if title.is_empty() { "Untitled".to_string() } else { title });
    save_chat_in(&dir, &id, &j)
}

/// Save text the user chose to export (chat as Markdown, logs…) to a path from a save dialog.
#[tauri::command]
pub fn save_text_file(path: String, text: String) -> Result<(), String> {
    let p = PathBuf::from(&path);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if !matches!(ext.as_str(), "md" | "txt" | "json" | "jsonl") {
        return Err("only .md, .txt, .json or .jsonl files can be exported".into());
    }
    write_atomic(&p, text.as_bytes()).map_err(|e| format!("could not write {path}: {e}"))
}

#[tauri::command]
pub fn chat_delete(id: String, folder: Option<String>) -> Result<(), String> {
    let mut project = PathBuf::new();
    if let Some(dir) = find_chat_dir(&id, folder.as_deref()) {
        delete_chat_in(&dir, &id)?;
        // <project>\.harness\chats
        if let Some(h) = dir.parent().filter(|h| h.file_name().is_some_and(|n| n == ".harness")) {
            project = h.parent().unwrap_or(Path::new("")).to_path_buf();
        }
    }
    crate::checkpoint::delete_chat(&id);
    crate::frames::delete_chat(&id);
    crate::shots::delete_chat(&project, &id);
    crate::slotcache::delete_chat(&id);
    Ok(())
}

/// The folder a chat was about, from the full paths in it (files changed, plans, attachments, tool arguments): the one
/// of `folders` most of them are inside. None when no path is inside any of them.
pub fn infer_chat_folder(chat: &Value, folders: &[String]) -> Option<String> {
    let mut paths: Vec<String> = vec![];
    for m in chat["messages"].as_array().into_iter().flatten() {
        let ui = &m["ui"];
        for p in [&ui["change"]["path"], &ui["plan_doc"]["path"], &ui["approval"]["path"]] {
            paths.extend(p.as_str().map(String::from));
        }
        paths.extend(ui["attachments"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)));
        for tc in m["tool_calls"].as_array().into_iter().flatten() {
            if let Ok(a) = serde_json::from_str::<Value>(tc["function"]["arguments"].as_str().unwrap_or("")) {
                for k in ["path", "file", "from", "to", "cwd"] {
                    paths.extend(a[k].as_str().map(String::from));
                }
            }
        }
    }
    let norm = |s: &str| s.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let mut best: Option<(usize, &String)> = None;
    for f in folders {
        let root = format!("{}\\", norm(f));
        let n = paths.iter().filter(|p| norm(p).starts_with(&root)).count();
        if n > 0 && best.is_none_or(|(b, _)| n > b) {
            best = Some((n, f));
        }
    }
    best.map(|(_, f)| f.trim().trim_end_matches(['\\', '/']).to_string())
}

/// The folder each chat's latest agent run worked in, from the run summaries (`traces\index.jsonl`: chat_id, workspace,
/// started): the surest sign of where a chat belongs. Only the last 500 runs are kept, so older chats may be missing.
pub fn run_folders(index_jsonl: &str) -> HashMap<String, String> {
    let mut latest: HashMap<String, (u64, String)> = HashMap::new();
    for line in index_jsonl.lines() {
        let Ok(r) = serde_json::from_str::<Value>(line) else { continue };
        let (Some(chat), Some(ws)) = (r["chat_id"].as_str(), r["workspace"].as_str()) else { continue };
        if chat.is_empty() || ws.trim().is_empty() {
            continue;
        }
        let t = r["started"].as_u64().unwrap_or(0);
        if latest.get(chat).is_none_or(|(old, _)| t >= *old) {
            latest.insert(chat.to_string(), (t, ws.to_string()));
        }
    }
    latest.into_iter().map(|(c, (_, w))| (c, w)).collect()
}

/// Move the chats kept in the app's data folder into the folders they belong to (once per chat: what can't be placed
/// stays, and is tried again at the next start, when there may be more recent folders). A chat is written to its
/// folder and read back before the old copy is removed. Returns how many moved.
pub fn place_chats() -> usize {
    let s = load_settings();
    let mut folders: Vec<String> = s.recent_workspaces.clone();
    folders.push(s.workspace.clone());
    folders.retain(|f| !f.trim().is_empty() && Path::new(f.trim()).is_dir());
    let global = chats_dir();
    let runs = run_folders(&std::fs::read_to_string(data_dir().join("traces").join("index.jsonl")).unwrap_or_default());
    let mut moved = 0;
    for c in list_chats_in(&global) {
        let Some(id) = c["id"].as_str() else { continue };
        let Ok(t) = std::fs::read_to_string(global.join(format!("{id}.json"))) else { continue };
        let Ok(mut j) = serde_json::from_str::<Value>(&t) else { continue };
        // its own stamp, else where its runs worked, else the folder its full paths point into
        let ws = match j["workspace"].as_str().filter(|w| !w.is_empty()) {
            Some(w) => w.to_string(),
            None => match runs.get(id).filter(|w| Path::new(w.trim()).is_dir()) {
                Some(w) => w.trim().trim_end_matches(['\\', '/']).to_string(),
                None => match infer_chat_folder(&j, &folders) {
                    Some(f) => f,
                    None => continue,
                },
            },
        };
        let dir = chats_dir_for(&ws);
        if dir == global {
            continue;
        }
        j["workspace"] = json!(ws);
        let ok = save_chat_in(&dir, id, &j).is_ok()
            && std::fs::read_to_string(dir.join(format!("{id}.json"))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some();
        if ok && delete_chat_in(&global, id).is_ok() {
            moved += 1;
        }
    }
    if moved > 0 {
        crate::log::info("chats", &format!("moved {moved} chats into the .harness folders of their projects"));
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("harness_store_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn chat_index_tracks_saves_and_deletes() {
        let d = tmp("idx");
        save_chat_in(&d, "a1", &json!({"id":"a1","title":"First","updated":1,"messages":[]})).unwrap();
        save_chat_in(&d, "b2", &json!({"id":"b2","title":"Second","updated":5,"messages":[]})).unwrap();
        let l = list_chats_in(&d);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0]["id"], "b2"); // newest first
        delete_chat_in(&d, "b2").unwrap();
        assert_eq!(list_chats_in(&d).len(), 1);
        // a missing or corrupt index is rebuilt from the chat files
        std::fs::write(d.join("index.json"), "{broken").unwrap();
        assert_eq!(list_chats_in(&d)[0]["title"], "First");
        assert!(save_chat_in(&d, "../evil", &json!({})).is_err());
    }

    #[test]
    fn chat_search_matches_words_and_files() {
        let d = tmp("search");
        let msgs = json!([
            {"role":"user","content":"Fix the download résumé bug in the engine please"},
            {"role":"tool","content":"secret tool output","ui":{"change":{"path":"app/engine.py"}}},
        ]);
        save_chat_in(&d, "a1", &json!({"id":"a1","title":"Downloads","updated":1,"messages":msgs})).unwrap();
        save_chat_in(&d, "b2", &json!({"id":"b2","title":"Themes","updated":2,"messages":[{"role":"user","content":"softer colours"}]})).unwrap();
        let r = search_chats_in(&d, "RÉSUMÉ engine", 10);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["id"], "a1");
        assert!(r[0]["snippet"].as_str().unwrap().contains("résumé"));
        assert_eq!(search_chats_in(&d, "engine.py", 10).len(), 1); // a changed file
        assert!(search_chats_in(&d, "secret", 10).is_empty()); // tool output is not searched
        assert_eq!(search_chats_in(&d, "colours", 10)[0]["id"], "b2");
        assert!(search_chats_in(&d, "  ", 10).is_empty());
    }

    #[test]
    fn load_config_overrides_only_set_fields() {
        let s = Settings::default();
        let c = LoadConfig { ctx: Some(16384), cache_type_k: Some("q8_0".into()), extra_args: Some("--mlock".into()), ..Default::default() };
        let m = c.merged(&s);
        assert_eq!(m.ctx, 16384);
        assert_eq!(m.cache_type_k, "q8_0");
        assert_eq!(m.cache_type_v, s.cache_type_v);
        assert_eq!(m.gpu_layers, s.gpu_layers);
        assert_eq!(m.llama_extra_args, "--mlock");
        // unset fields are left out of settings.json, and old files without the new keys still load
        assert_eq!(serde_json::to_value(&c).unwrap(), json!({"ctx":16384,"cache_type_k":"q8_0","extra_args":"--mlock"}));
        let old: Settings = serde_json::from_value(json!({"ctx": 8192})).unwrap();
        assert_eq!(old.theme, "graphite");
        assert_eq!(old.glass_tint, 55);
        assert_eq!(old.glass_color, "#0a0b0e");
        assert!(old.glass_own_tint);
        assert!(old.notify);
        assert!(old.theme_custom.is_empty());
        assert!(old.skills_off.is_empty());
        assert!(old.glass_refract);
        assert_eq!(old.liquid_tint, 30);
        assert!(old.model_configs.is_empty());
    }

    #[test]
    fn a_chat_is_placed_in_the_folder_its_paths_are_in() {
        let chat = json!({"messages": [
            {"role": "assistant", "tool_calls": [{"function": {"name": "read_file", "arguments": "{\"path\": \"D:\\\\Projects\\\\MY SITE\\\\index.html\"}"}}]},
            {"role": "tool", "ui": {"change": {"path": "D:\\Projects\\MY SITE\\style.css"}}},
            {"role": "tool", "ui": {"plan_doc": {"path": "d:/projects/my site/.harness/plans/01-plan.md"}}},
            {"role": "tool", "ui": {"change": {"path": "D:\\Other\\x.py"}}},
        ]});
        let folders = vec![r"D:\Other".to_string(), r"D:\Projects\MY SITE\".to_string(), r"D:\Projects\MY".to_string()];
        // the folder most paths are in; a folder whose name only starts the same ("MY") is not it
        assert_eq!(infer_chat_folder(&chat, &folders).as_deref(), Some(r"D:\Projects\MY SITE"));
        assert_eq!(infer_chat_folder(&json!({"messages": [{"role": "user", "content": "hi"}]}), &folders), None);
        assert!(same_folder(r"D:\A\", "d:/a") && !same_folder("", ""));
    }

    #[test]
    fn a_folders_chats_live_in_its_harness_folder_out_of_git_and_search() {
        let ws = tmp("chatws");
        let d = chats_dir_for(&ws.to_string_lossy());
        assert_eq!(d, ws.join(".harness").join("chats"));
        for f in [".gitignore", ".ignore"] {
            assert!(std::fs::read_to_string(d.join(f)).unwrap().lines().any(|l| l == "*"));
        }
        save_chat_in(&d, "c1", &json!({"id": "c1", "title": "t", "updated": 1, "messages": []})).unwrap();
        assert_eq!(list_chats_in(&d).len(), 1);
        // the agent's search tools walk with the ignore crate: the chat is not listed
        std::fs::write(ws.join("main.py"), "x").unwrap();
        let seen: Vec<String> = ignore::WalkBuilder::new(&ws).hidden(false).build().flatten().map(|e| e.path().to_string_lossy().into_owned()).collect();
        assert!(seen.iter().any(|p| p.ends_with("main.py")) && !seen.iter().any(|p| p.ends_with("c1.json")), "{seen:?}");
        // no folder, or one that is not there: the app's own store
        assert_eq!(chats_dir_for(""), chats_dir());
        assert_eq!(chats_dir_for(&ws.join("gone").to_string_lossy()), chats_dir());
    }

    #[test]
    fn a_chats_folder_is_where_its_latest_run_worked() {
        let idx = [
            r#"{"chat_id":"a","workspace":"D:\\Old","started":10}"#,
            r#"{"chat_id":"a","workspace":"D:\\New","started":20}"#,
            r#"{"chat_id":"b","workspace":"","started":5}"#,
            "not json",
            r#"{"chat_id":"c","workspace":"E:\\X","started":1}"#,
        ]
        .join("\n");
        let m = run_folders(&idx);
        assert_eq!(m.get("a").map(String::as_str), Some(r"D:\New"), "the latest run wins");
        assert_eq!(m.get("c").map(String::as_str), Some(r"E:\X"));
        assert!(!m.contains_key("b"), "a run with no folder says nothing");
    }
}
