//! Starts and stops the one active inference engine: PolyStrata's server or llama.cpp's llama-server.
use crate::util::LockExt;
use crate::{models, store};
use serde::Serialize;
use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

/// Not 8080: Steam's web helper holds it on this machine, and PolyStrata refuses to start on a busy port.
pub const POLY_PORT: u16 = 8090;
pub const LLAMA_PORT: u16 = 8081;

struct Running {
    child: Child,
    pid: u32,
    engine: String,
    model_id: String,
    model_name: String,
    port: u16,
    started: Instant,
    api_key: String,
    ctx: u32,
    /// the loaded model accepts images
    vision: bool,
}

/// A remote OpenAI-compatible endpoint used instead of a local engine.
#[derive(Clone)]
pub struct Remote {
    pub id: String,
    pub name: String,
    pub base: String,
    pub model: String,
    pub key: String,
    /// context window reported by the provider (0 = unknown)
    pub ctx: u32,
}

/// Where the chat client sends requests: base URL, model name, optional bearer key.
pub struct Endpoint {
    pub base: String,
    pub model: String,
    pub key: String,
    /// a server this app started (llama.cpp / PolyStrata): llama.cpp-only request fields are safe
    pub local: bool,
    /// "llama" | "polystrata" | "remote"
    pub engine: String,
    /// context window the server was started with (0 = unknown)
    pub ctx: u32,
}

/// Accepts `https://host/v1`, `https://host/v1/`, `https://host` and returns `https://host` (we append /v1/...).
pub fn norm_base(s: &str) -> String {
    let t = s.trim().trim_end_matches('/');
    t.strip_suffix("/v1").unwrap_or(t).trim_end_matches('/').to_string()
}

/// Split a command-line style string into args, honouring "double" and 'single' quotes.
pub fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut q, mut has) = (vec![], String::new(), None::<char>, false);
    for c in s.chars() {
        match (q, c) {
            (Some(x), c) if c == x => q = None,
            (Some(_), c) => cur.push(c),
            (None, '"') | (None, '\'') => {
                q = Some(c);
                has = true;
            }
            (None, c) if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[derive(Default)]
pub struct Engine {
    remote: Mutex<Option<Remote>>,
    running: tokio::sync::Mutex<Option<Running>>,
    /// "idle" | "loading" | "ready" | "error"
    state: Mutex<String>,
    error: Mutex<String>,
    log: Arc<Mutex<VecDeque<String>>>,
    /// bumped on every load/unload so a stale readiness wait can notice it was superseded
    generation: Mutex<u64>,
}

#[derive(Serialize, Clone, Default)]
pub struct EngineStatus {
    pub state: String,
    pub engine: String,
    pub model_id: String,
    pub model_name: String,
    pub port: u16,
    pub base_url: String,
    pub error: String,
    pub uptime_secs: u64,
    /// the loaded model accepts image input (an image projector is loaded; remote endpoints are assumed to)
    pub vision: bool,
    /// the context window it was started with (0 = unknown), for the context meter before the first reply
    pub ctx: u32,
}

/// Does a PolyStrata launch profile load an image reader? (`--mmproj <file>` or `--vision <mode>` other than no/off)
pub fn profile_has_vision(path: &str) -> bool {
    let Ok(bytes) = std::fs::read(path) else { return false };
    let text = crate::textfile::decode(&bytes).text;
    let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    let args: Vec<&str> = j["args"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    let flag =
        args.iter().enumerate().any(|(i, a)| *a == "--mmproj" || (*a == "--vision" && !matches!(args.get(i + 1), Some(&"no") | Some(&"off") | Some(&"false"))));
    // strata-poly has no such flag: its profile carries a "vision" section naming the picture reader and the projector
    let section = j["vision"].as_object().is_some_and(|v| {
        v.get("exe").and_then(|x| x.as_str()).is_some_and(|s| !s.is_empty()) && v.get("mmproj").and_then(|x| x.as_str()).is_some_and(|s| !s.is_empty())
    });
    flag || section
}

use crate::platform::kill_tree;

impl Engine {
    fn push_log(&self, line: String) {
        let mut l = self.log.lk();
        if l.len() >= 400 {
            l.pop_front();
        }
        l.push_back(line);
    }

    fn set_state(&self, app: &AppHandle, st: &str, err: &str) {
        match st {
            "error" => crate::log::error("engine", &format!("engine error: {err}")),
            "ready" => crate::log::info("engine", "engine ready"),
            "loading" => crate::log::info("engine", "loading model…"),
            _ => crate::log::info("engine", &format!("engine {st}")),
        }
        *self.state.lk() = st.to_string();
        *self.error.lk() = err.to_string();
        let _ = app.emit("engine-changed", ());
    }

    pub async fn status(&self) -> EngineStatus {
        if let Some(r) = self.remote.lk().clone() {
            return EngineStatus {
                state: "ready".into(),
                engine: "openai".into(),
                model_id: format!("remote:{}", r.id),
                model_name: format!("{} · {}", r.name, r.model),
                base_url: r.base,
                vision: true,
                ctx: r.ctx,
                ..Default::default()
            };
        }
        let state = self.state.lk().clone();
        let error = self.error.lk().clone();
        let g = self.running.lock().await;
        match g.as_ref() {
            Some(r) => EngineStatus {
                state: if state.is_empty() { "idle".into() } else { state },
                engine: r.engine.clone(),
                model_id: r.model_id.clone(),
                model_name: r.model_name.clone(),
                port: r.port,
                base_url: format!("http://127.0.0.1:{}", r.port),
                error,
                uptime_secs: r.started.elapsed().as_secs(),
                vision: r.vision,
                ctx: r.ctx,
            },
            None => EngineStatus {
                state: if state.is_empty() || state == "ready" || state == "loading" { "idle".into() } else { state },
                error,
                ..Default::default()
            },
        }
    }

    /// Port + served model name of the ready engine, for the chat client.
    pub async fn endpoint(&self) -> Option<Endpoint> {
        if let Some(r) = self.remote.lk().clone() {
            return Some(Endpoint { base: r.base, model: r.model, key: r.key, local: false, engine: "remote".into(), ctx: r.ctx });
        }
        if *self.state.lk() != "ready" {
            return None;
        }
        let g = self.running.lock().await;
        // PolyStrata serves its loaded model under any name ("strata" is its documented default);
        // a different name could trigger its switch-on-request path.
        g.as_ref().map(|r| {
            let served = if r.engine == "polystrata" { "strata".to_string() } else { r.model_name.clone() };
            Endpoint { base: format!("http://127.0.0.1:{}", r.port), model: served, key: r.api_key.clone(), local: true, engine: r.engine.clone(), ctx: r.ctx }
        })
    }

    pub async fn stop(&self, app: Option<&AppHandle>) {
        // the chat the engine holds is saved first when due, or it would be read again next time
        crate::slotcache::flush(Duration::from_secs(60)).await;
        crate::slotcache::deactivate();
        *self.remote.lk() = None;
        *self.generation.lk() += 1;
        let mut g = self.running.lock().await;
        if let Some(mut r) = g.take() {
            kill_tree(r.pid);
            let _ = r.child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(5), r.child.wait()).await;
        }
        drop(g);
        *self.state.lk() = "idle".into();
        self.error.lk().clear();
        if let Some(a) = app {
            let _ = a.emit("engine-changed", ());
        }
    }

    /// The process of the running local engine (PolyStrata's runs the engine as a child of it).
    pub async fn running_pid(&self) -> Option<u32> {
        self.running.lock().await.as_ref().map(|r| r.pid).filter(|p| *p != 0)
    }

    /// Synchronous kill for app exit.
    pub fn kill_blocking(&self) {
        if let Ok(mut g) = self.running.try_lock() {
            if let Some(r) = g.take() {
                kill_tree(r.pid);
            }
        }
    }
}

fn pipe_logs(engine: &Engine, child: &mut Child) {
    fn forward<R: tokio::io::AsyncRead + Unpin + Send + 'static>(r: R, log: Arc<Mutex<VecDeque<String>>>) {
        tokio::spawn(async move {
            let mut l = BufReader::new(r).lines();
            while let Ok(Some(line)) = l.next_line().await {
                if !line.trim().is_empty() {
                    crate::log::write(crate::log::level_of(&line), "engine", &line, None, None);
                }
                let mut g = log.lk();
                if g.len() >= 400 {
                    g.pop_front();
                }
                g.push_back(line);
            }
        });
    }
    if let Some(o) = child.stdout.take() {
        forward(o, engine.log.clone());
    }
    if let Some(o) = child.stderr.take() {
        forward(o, engine.log.clone());
    }
}

/// Profiles written by PolyStrata's setup can point at model files that have since moved. Write a copy (under
/// %APPDATA%\harness\profiles) where every missing .gguf path is replaced by the same file name found in the library.
/// PolyStrata's own files are never modified.
/// Apply load options to a PolyStrata profile's `args` and `env`. Flags already in the profile are replaced
/// in place; everything else in it is kept as it is.
/// PolyStrata's drafter choices (strata_control/drafting.py MODES)
pub const POLY_DRAFTING: [&str; 4] = ["auto", "mtp", "dflash2", "off"];

pub fn apply_poly_config(json: &mut serde_json::Value, c: &store::LoadConfig) {
    use serde_json::{json, Value};
    fn set(args: &mut Vec<Value>, flag: &str, val: String) {
        if let Some(i) = args.iter().position(|a| a.as_str() == Some(flag)) {
            if i + 1 < args.len() && !args[i + 1].as_str().unwrap_or("").starts_with("--") {
                args[i + 1] = Value::String(val);
            } else {
                args.insert(i + 1, Value::String(val));
            }
        } else {
            args.push(Value::String(flag.into()));
            args.push(Value::String(val));
        }
    }
    fn switch(args: &mut Vec<Value>, flag: &str, on: bool) {
        let has = args.iter().any(|a| a.as_str() == Some(flag));
        if on && !has {
            args.push(Value::String(flag.into()));
        } else if !on {
            args.retain(|a| a.as_str() != Some(flag));
        }
    }
    if !json.get("args").is_some_and(Value::is_array) {
        json["args"] = json!([]);
    }
    // PolyStrata's server reads "drafting" from the run config at every start and falls back by itself when the chosen
    // drafter is not on this PC; "mtp": false (setup's Off) would strip the draft layer whatever is chosen here
    if let Some(mode) = c.poly_drafting.as_deref().filter(|m| POLY_DRAFTING.contains(m)) {
        json["drafting"] = json!(mode);
        let off = mode == "off";
        if off {
            json["mtp"] = json!(false);
        } else if json.get("mtp") == Some(&json!(false)) {
            json.as_object_mut().expect("the profile is an object").remove("mtp");
        }
        if !off {
            json["args"].as_array_mut().expect("args is an array").retain(|a| a.as_str() != Some("--no-draft"));
        }
    }
    let default_kv = poly_default_kv(json);
    // the standard engine (strata.exe) stops at an option it does not know, and most options here are strata-poly's
    let poly = is_strata_poly(json);
    if !poly && c.poly_drafting.is_none() && c.poly_draft == Some(false) {
        json["drafting"] = json!("off"); // it has no --no-draft
        json["mtp"] = json!(false);
    }
    let basinkv = json.get("basinkv") == Some(&json!(true));
    let args = json["args"].as_array_mut().expect("args is an array");
    if let Some(v) = c.ctx {
        set(args, "--max-context", v.to_string());
    }
    match c.kv.as_deref().filter(|v| !v.is_empty()) {
        Some(v) => set(args, "--kv", if poly { v } else { strata_kv(v) }.to_string()),
        // none chosen and none in the profile: 8-bit instead of strata-poly's fp16 (a --kv in extra args still wins)
        None => {
            if let (Some(d), false) = (default_kv, args.iter().any(|a| a.as_str() == Some("--kv"))) {
                set(args, "--kv", d.to_string());
            }
        }
    }
    if let Some(v) = c.threads.filter(|v| poly && *v > 0) {
        set(args, "--threads", v.to_string());
    }
    if let Some(v) = c.tail_skip.filter(|_| poly) {
        set(args, "--tail-skip", v.to_string());
    }
    if let Some(on) = c.vram_pool.filter(|_| poly) {
        switch(args, "--vram-pool", on);
    }
    if let Some(false) = c.vision {
        switch(args, "--vision", false);
    }
    if let Some(v) = c.prompt_batch.filter(|v| poly && *v > 0) {
        set(args, "--prompt-batch", v.to_string());
    }
    if let Some(v) = c.expert_swaps.filter(|_| poly) {
        set(args, "--expert-swaps", v.to_string());
    }
    if let Some(v) = c.ram_experts_mib.filter(|v| poly && *v > 0) {
        set(args, "--ram-experts-mib", v.to_string());
    }
    if let Some(on) = c.lock_experts.filter(|_| poly) {
        switch(args, "--lock-experts", on);
    }
    if let Some(on) = c.poly_draft.filter(|_| poly) {
        switch(args, "--no-draft", !on);
    }
    // typed flags last: each replaces the same flag from the profile or the options above
    let extra = split_args(c.poly_extra_args.as_deref().unwrap_or(""));
    let mut i = 0;
    while i < extra.len() {
        let flag = &extra[i];
        if !flag.starts_with("--") {
            i += 1;
            continue;
        }
        match extra.get(i + 1).filter(|v| !v.starts_with("--")) {
            Some(v) => {
                set(args, flag, v.clone());
                i += 2;
            }
            None => {
                switch(args, flag, true);
                i += 1;
            }
        }
    }
    // BasinKV keeps its own KV formats (an FP16 slab in VRAM, int8 / int4 in RAM) and the engine refuses it beside
    // --kv or --kv-resident: the 8-bit default above must not be added then
    if basinkv || args.iter().any(|a| matches!(a.as_str(), Some("--basinkv") | Some("--kv-sparse"))) {
        for flag in ["--kv", "--kv-resident"] {
            if let Some(i) = args.iter().position(|a| a.as_str() == Some(flag)) {
                let with_value = args.get(i + 1).and_then(Value::as_str).is_some_and(|v| !v.starts_with("--"));
                args.drain(i..if with_value { i + 2 } else { i + 1 });
            }
        }
    }
    if let Some(on) = c.hip_value_split.filter(|_| poly) {
        if !json.get("env").is_some_and(Value::is_object) {
            json["env"] = json!({});
        }
        let env = json["env"].as_object_mut().expect("env is an object");
        if on {
            env.insert("STRATA_HIP_VALUE_SPLIT".into(), json!("1"));
        } else {
            env.remove("STRATA_HIP_VALUE_SPLIT");
        }
    }
}

pub fn patched_profile(profile: &str, all: &[models::ModelEntry], cfg: Option<&store::LoadConfig>) -> Result<String, String> {
    use serde_json::Value;
    let text = std::fs::read_to_string(profile).map_err(|e| format!("cannot read profile: {e}"))?;
    let mut json: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("bad profile JSON: {e}"))?;
    let mut by_name: std::collections::HashMap<String, String> = Default::default();
    for m in all {
        for p in m.parts.iter().chain(m.mmproj.iter()) {
            if let Some(n) = Path::new(p).file_name().and_then(|s| s.to_str()) {
                by_name.entry(n.to_lowercase()).or_insert_with(|| p.clone());
            }
        }
    }
    fn walk(v: &mut Value, by_name: &std::collections::HashMap<String, String>, changed: &mut Vec<String>) {
        match v {
            Value::String(s) => {
                if s.to_lowercase().ends_with(".gguf") && !Path::new(s.as_str()).exists() {
                    let name = Path::new(s.as_str()).file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
                    if let Some(found) = by_name.get(&name) {
                        changed.push(format!("{s} -> {found}"));
                        *s = found.clone();
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| walk(x, by_name, changed)),
            Value::Object(o) => o.values_mut().for_each(|x| walk(x, by_name, changed)),
            _ => {}
        }
    }
    let mut changed = vec![];
    walk(&mut json, &by_name, &mut changed);
    if let Some(c) = cfg {
        apply_poly_config(&mut json, c);
    }
    let dir = store::data_dir().join("profiles");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out = dir.join(Path::new(profile).file_name().unwrap_or_default());
    crate::util::write_atomic(&out, serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?.as_bytes()).map_err(|e| e.to_string())?;
    Ok(out.to_string_lossy().into_owned())
}

pub fn bind_host(s: &store::Settings) -> &'static str {
    if s.serve_on_network {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    }
}

/// Does this profile start strata-poly (and not the standard engine)?
fn is_strata_poly(json: &serde_json::Value) -> bool {
    let exe = json.get("exe").and_then(|v| v.as_str()).unwrap_or("");
    exe.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase().starts_with("strata-poly")
}

/// The engine a profile starts: "strata-poly" or "strata".
pub fn profile_engine(profile: &Path) -> &'static str {
    let json: serde_json::Value = std::fs::read(profile).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if is_strata_poly(&json) {
        "strata-poly"
    } else {
        "strata"
    }
}

/// The option a PolyStrata engine stopped at on its last start, from the log its profile names. The app only sees the
/// end of the help text the engine prints after it.
fn refused_option(profile: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(profile).ok()?).ok()?;
    let log = std::fs::read(json["log"].as_str()?).ok()?;
    refused_in(&String::from_utf8_lossy(&log))
}

fn refused_in(log: &str) -> Option<String> {
    let last = log.rfind("engine started:").map_or(log, |i| &log[i..]);
    last.lines().find_map(|l| l.trim().strip_prefix("unknown argument: ")).map(|o| o.trim().to_string())
}

/// The standard engine's name for a KV format chosen under strata-poly's.
fn strata_kv(kv: &str) -> &str {
    match kv {
        "q8_0" | "int8k" | "fp8" => "int8",
        other => other,
    }
}

/// What to do about a load failure the engine's log explains, in plain words.
pub fn load_hint(log: &[String]) -> Option<String> {
    let line = log.iter().find(|l| l.contains("unknown model architecture"))?;
    let arch = line.split("unknown model architecture:").nth(1).map(|s| s.trim().trim_matches(['\'', '"']).to_string()).unwrap_or_default();
    let what = if arch.is_empty() { "this model's architecture".to_string() } else { format!("the model's architecture ({arch})") };
    Some(format!("This llama.cpp build doesn't support {what} yet. Get a newer build in Settings → Runtimes, then load it again."))
}

/// The KV cache type when none is chosen: 8-bit, half the memory of llama.cpp's own f16 default.
pub const DEFAULT_KV: &str = "q8_0";

/// llama.cpp's K and V cache types: the chosen ones, else q8_0. A quantized V cache needs flash attention, so with
/// flash attention off an unchosen V stays f16 (llama.cpp refuses to start otherwise).
pub fn kv_types(s: &store::Settings) -> (String, String) {
    let pick = |t: &str, fallback: &str| if t.trim().is_empty() { fallback.to_string() } else { t.trim().to_string() };
    let v_default = if s.flash_attn == "off" { "f16" } else { DEFAULT_KV };
    (pick(&s.cache_type_k, DEFAULT_KV), pick(&s.cache_type_v, v_default))
}

/// The `--kv` a profile loads with when none is chosen: its own, else its family's 8-bit format, else fp16.
pub fn profile_kv(profile: &Path) -> String {
    let json: serde_json::Value = std::fs::read(profile).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let args: Vec<&str> = json["args"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
    args.windows(2).find(|w| w[0] == "--kv").map(|w| w[1]).or_else(|| poly_default_kv(&json)).unwrap_or("fp16").to_string()
}

/// The 8-bit `--kv` a strata-poly profile's model family takes (PolyStrata's setup.py POLY_KV), found from the pack
/// folder its files sit in (`packs\<family>-<model>`). None for the older strata.exe engine (its default is already
/// int8) and for families with no 8-bit format, which keep fp16.
pub fn poly_default_kv(json: &serde_json::Value) -> Option<&'static str> {
    let exe = json.get("exe").and_then(|v| v.as_str()).unwrap_or("");
    let exe_name = Path::new(exe).file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    if !exe_name.starts_with("strata-poly") {
        return None;
    }
    let mut texts: Vec<&str> = json.get("args").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
    texts.extend(json.get("tokenizer").and_then(|v| v.as_str()));
    let family = texts.iter().find_map(|t| {
        let parts: Vec<&str> = t.split(['\\', '/']).collect();
        let i = parts.iter().position(|p| p.eq_ignore_ascii_case("packs"))?;
        let tag = parts.get(i + 1)?.to_lowercase();
        Some(tag.split('-').next().unwrap_or("").to_string())
    })?;
    match family.as_str() {
        "qwen36" | "ornith" | "ornith122" | "tiel" | "minicpmv" | "kolibri" | "flint" | "lfm25" => Some("q8_0"),
        "gemma4" => Some("int8"),
        _ => None,
    }
}

pub fn llama_args(m: &models::ModelEntry, s: &store::Settings, cfg: &store::LoadConfig, ctx: u32, port: u16, vision: bool) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "-m".into(),
        m.id.clone(),
        "--host".into(),
        bind_host(s).into(),
        "--port".into(),
        port.to_string(),
        "-c".into(),
        ctx.to_string(),
        "--jinja".into(),
    ];
    if s.gpu_layers >= 0 {
        a.extend(["-ngl".into(), s.gpu_layers.to_string()]);
    } else {
        a.extend(["--fit".into(), "on".into()]);
    }
    if matches!(s.flash_attn.as_str(), "on" | "off") {
        a.extend(["-fa".into(), s.flash_attn.clone()]);
    }
    let (ctk, ctv) = kv_types(s);
    a.extend(["-ctk".into(), ctk, "-ctv".into(), ctv]);
    if s.parallel > 0 {
        a.extend(["-np".into(), s.parallel.to_string()]);
    }
    let mut opt = |flag: &str, v: Option<String>| {
        if let Some(v) = v {
            a.extend([flag.to_string(), v]);
        }
    };
    opt("-t", cfg.threads.filter(|n| *n > 0).map(|n| n.to_string()));
    opt("-b", cfg.batch.filter(|n| *n > 0).map(|n| n.to_string()));
    opt("-ub", cfg.ubatch.filter(|n| *n > 0).map(|n| n.to_string()));
    opt("--rope-freq-base", cfg.rope_freq_base.filter(|f| *f > 0.0).map(|f| f.to_string()));
    opt("--rope-freq-scale", cfg.rope_freq_scale.filter(|f| *f > 0.0).map(|f| f.to_string()));
    if !m.arch.is_empty() {
        opt("--override-kv", cfg.experts_used.filter(|n| *n > 0).map(|n| format!("{}.expert_used_count=int:{n}", m.arch)));
    }
    opt("-md", cfg.draft_model.clone().filter(|p| !p.trim().is_empty()));
    if cfg.draft_model.as_deref().is_some_and(|p| !p.trim().is_empty()) {
        opt("--draft-max", cfg.draft_max.filter(|n| *n > 0).map(|n| n.to_string()));
    }
    match cfg.cpu_moe {
        Some(n) if n > 0 && m.kv.layers > 0 && u64::from(n) >= m.kv.layers => a.push("--cpu-moe".into()),
        Some(n) if n > 0 => a.extend(["--n-cpu-moe".into(), n.to_string()]),
        _ => {}
    }
    if cfg.kv_offload == Some(false) {
        a.push("--no-kv-offload".into());
    }
    if cfg.kv_unified == Some(true) {
        a.push("--kv-unified".into());
    }
    // the API key goes in LLAMA_API_KEY (set by engine_load), not argv, so it isn't visible in the process list
    if vision {
        if let Some(p) = &m.mmproj {
            a.push("--mmproj".into());
            a.push(p.clone());
        }
    }
    a.extend(split_args(&s.llama_extra_args));
    a
}

/// mlock / mmap as environment variables: newer llama-server builds replaced `--mlock` and `--no-mmap` with
/// `--load-mode`, and an unknown flag stops the server, while an unknown `LLAMA_ARG_*` variable is ignored. Both
/// spellings are set so any build gets the one it reads.
pub fn llama_env(cfg: &store::LoadConfig) -> Vec<(&'static str, String)> {
    let mlock = cfg.mlock == Some(true);
    let mmap = cfg.mmap != Some(false);
    if !mlock && mmap {
        return vec![];
    }
    let mode = match (mmap, mlock) {
        (true, true) => "mmap+mlock",
        (false, true) => "mlock",
        _ => "none",
    };
    let mut v = vec![("LLAMA_ARG_LOAD_MODE", mode.to_string())];
    if mlock {
        v.push(("LLAMA_ARG_MLOCK", "1".into()));
    }
    if !mmap {
        v.push(("LLAMA_ARG_NO_MMAP", "1".into()));
    }
    v
}

/// List model ids from a remote OpenAI-compatible endpoint (also serves as a connection test).
/// Context window from the provider's model info, where it is reported:
/// Groq (`context_window`), OpenRouter (`context_length`), vLLM/llama.cpp (`max_model_len`, `meta.n_ctx_train`).
pub fn context_from_model_info(m: &serde_json::Value) -> Option<u32> {
    ["context_window", "context_length", "max_model_len", "max_context_length"]
        .iter()
        .find_map(|k| m.get(*k).and_then(|v| v.as_u64()))
        .or_else(|| m["meta"]["n_ctx_train"].as_u64())
        .or_else(|| m["top_provider"]["context_length"].as_u64())
        .filter(|n| *n >= 512)
        .map(|n| n.min(u32::MAX as u64) as u32)
}

async fn remote_context_window(base: &str, key: &str, model: &str) -> Option<u32> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(8)).build().ok()?;
    let get = |url: String| {
        let mut rq = client.get(url);
        if !key.is_empty() {
            rq = rq.bearer_auth(key);
        }
        rq
    };
    // one model (Groq, OpenAI) …
    if let Ok(r) = get(format!("{base}/v1/models/{model}")).send().await {
        if r.status().is_success() {
            if let Ok(v) = r.json::<serde_json::Value>().await {
                if let Some(n) = context_from_model_info(&v) {
                    return Some(n);
                }
            }
        }
    }
    // … or find it in the list (OpenRouter, vLLM)
    let v: serde_json::Value = get(format!("{base}/v1/models")).send().await.ok()?.json().await.ok()?;
    v["data"].as_array()?.iter().find(|m| m["id"].as_str() == Some(model)).and_then(context_from_model_info)
}

/// Models that can't chat (speech, transcription, moderation, embeddings) are left out of the picker.
pub fn is_chat_model_id(id: &str) -> bool {
    let l = id.to_ascii_lowercase();
    !["whisper", "tts", "playai", "-guard", "guard-", "embed", "moderation", "dall-e", "transcribe", "orpheus"].iter().any(|x| l.contains(x))
}

#[tauri::command]
pub async fn provider_models(base_url: String, api_key: String) -> Result<Vec<String>, String> {
    let url = format!("{}/v1/models", norm_base(&base_url));
    let client = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().map_err(|e| e.to_string())?;
    let mut rq = client.get(&url);
    if !api_key.is_empty() {
        rq = rq.bearer_auth(api_key);
    }
    let r = rq.send().await.map_err(|e| format!("cannot reach {url}: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("{url} returned {}", r.status()));
    }
    let v: serde_json::Value = r.json().await.map_err(|e| format!("not an OpenAI-style /v1/models response: {e}"))?;
    let mut ids: Vec<String> = v["data"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|m| m["active"].as_bool() != Some(false))
                .filter_map(|m| m["id"].as_str().map(String::from))
                .filter(|id| is_chat_model_id(id))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    Ok(ids)
}

#[tauri::command]
pub async fn engine_status(eng: State<'_, Engine>) -> Result<EngineStatus, String> {
    Ok(eng.status().await)
}

#[tauri::command]
pub fn engine_log(eng: State<'_, Engine>, lines: Option<usize>) -> Vec<String> {
    let l = eng.log.lk();
    let n = lines.unwrap_or(120).min(l.len());
    l.iter().skip(l.len() - n).cloned().collect()
}

#[tauri::command]
pub async fn engine_unload(app: AppHandle, eng: State<'_, Engine>) -> Result<(), String> {
    eng.stop(Some(&app)).await;
    Ok(())
}

/// Load a model on the engine that suits it (or the `engine` override). Returns when it answers.
#[tauri::command]
pub async fn engine_load(
    app: AppHandle,
    eng: State<'_, Engine>,
    model_id: String,
    engine: Option<String>,
    ctx: Option<u32>,
    vision: Option<bool>,
    config: Option<store::LoadConfig>,
) -> Result<(), String> {
    let global = store::load_settings();
    // this load's options, else the ones remembered for the model; unset fields fall back to the global settings
    let cfg = config.or_else(|| global.model_configs.get(&model_id).cloned()).unwrap_or_default();
    let settings = cfg.merged(&global);
    let ctx = ctx.or(cfg.ctx);
    let vision = vision.or(cfg.vision);

    // remote OpenAI-compatible endpoint: no process to start
    if let Some(pid) = model_id.strip_prefix("remote:") {
        let p = settings.providers.iter().find(|p| p.id == pid).ok_or("endpoint not found; check Models → Remote endpoints")?;
        if p.model.trim().is_empty() {
            return Err("pick a model name for this endpoint first".into());
        }
        eng.stop(None).await;
        let base = norm_base(&p.base_url);
        let model = p.model.trim().to_string();
        // knowing the window lets the agent trim old tool output before the provider rejects the request
        let ctx = remote_context_window(&base, &p.api_key, &model).await.unwrap_or(0);
        if ctx > 0 {
            crate::log::info("engine", &format!("{model}: context window {ctx} tokens"));
        }
        *eng.remote.lk() = Some(Remote { id: p.id.clone(), name: p.name.clone(), base, model, key: p.api_key.clone(), ctx });
        eng.set_state(&app, "ready", "");
        return Ok(());
    }

    let all = {
        let s = settings.clone();
        tauri::async_runtime::spawn_blocking(move || models::cached_or_scan(&s)).await.map_err(|e| e.to_string())?
    };
    let m = all
        .iter()
        .find(|m| m.id == model_id)
        .cloned()
        .ok_or_else(|| models::unreadable(&settings.model_dirs).unwrap_or_else(|| format!("model not in the library ({model_id}); press Rescan")))?;
    let use_engine = engine.unwrap_or_else(|| m.engine.clone());
    let ctx = ctx.unwrap_or(settings.ctx);
    if settings.serve_on_network && settings.api_key.trim().len() < 8 {
        return Err(
            "Serving on the network needs an API key of at least 8 characters (Server tab). Without one, anyone on your network could use this machine.".into(),
        );
    }

    eng.stop(None).await;
    eng.log.lk().clear();
    let my_gen = *eng.generation.lk();

    let mut has_vision = m.mmproj.is_some() && vision.unwrap_or(true);
    // the chats' saved prompt caches: (folder, model tag) when on for this model
    let mut slot: Option<(std::path::PathBuf, String, bool, store::LoadConfig)> = None;
    let (mut cmd, port, health, display) = if use_engine == "polystrata" {
        let original = m.profile.clone().ok_or("no PolyStrata launch profile (strata-*.json) matches this model")?;
        let profile = patched_profile(&original, &all, Some(&cfg))?;
        has_vision = profile_has_vision(&profile);
        {
            let kv = cfg.kv.as_deref().unwrap_or("int8");
            let (k, v) = crate::kvdisk::poly_kv_types(kv);
            let per_token = m.kv.bytes_per_token(crate::kvdisk::bytes_per_value(k), crate::kvdisk::bytes_per_value(v));
            slot = crate::kvdisk::engine_slot_setup(&settings, &m.id, per_token).map(|su| {
                eng.push_log(su.line.clone());
                let made_with = store::LoadConfig { ctx: Some(ctx), ..cfg.clone() };
                (su.dir, crate::slotcache::model_tag("polystrata", &m.id, m.size_bytes, ctx, kv), su.default_on, made_with)
            });
        }
        // the install the profile came from (several can be configured), else the first configured folder
        let root = models::profile_root(&original)
            .or_else(|| models::polystrata_roots(&settings.polystrata_dir).into_iter().next())
            .ok_or("no PolyStrata folder is set")?;
        let py = root.join("terminal").join(".venv").join("Scripts").join("python.exe");
        let server = root.join("terminal").join("serve").join("server.py");
        if !py.exists() || !server.exists() {
            return Err(format!("PolyStrata not found under {}", root.display()));
        }
        eng.push_log(format!("[harness] PolyStrata {} with {}", root.display(), Path::new(&original).file_name().unwrap_or_default().to_string_lossy()));
        // the profile's display name is the id the server serves
        let port = if settings.poly_port == 0 { POLY_PORT } else { settings.poly_port };
        let mut c = Command::new(py);
        c.current_dir(root.join("terminal")).env("PYTHONUTF8", "1").args(["-u"]).arg(&server).args([
            "--engine",
            "strata",
            "--config",
            &profile,
            "--host",
            bind_host(&settings),
            "--port",
            &port.to_string(),
        ]);
        // an older PolyStrata server has no slot API: it would refuse the flag and not start
        if let Some((dir, ..)) = &slot {
            if std::fs::read_to_string(&server).is_ok_and(|t| t.contains("--slot-save-path")) {
                c.arg("--slot-save-path").arg(dir);
            } else {
                eng.push_log("[harness] prompt cache on disk: this PolyStrata has no slot save (update it in Settings → Runtimes)".into());
                slot = None;
            }
        }
        if !settings.api_key.is_empty() {
            c.env("STRATA_API_KEY", &settings.api_key); // env, not argv, so it isn't visible in the process list
        }
        (c, port, "/api/health", m.name.clone())
    } else {
        let exe = Path::new(&settings.llama_server);
        if !exe.exists() {
            return Err(format!("llama-server not found at {}", settings.llama_server));
        }
        let port = if settings.llama_port == 0 { LLAMA_PORT } else { settings.llama_port };
        let mut c = Command::new(exe);
        let args = llama_args(&m, &settings, &cfg, ctx, port, vision.unwrap_or(true));
        eng.push_log(format!("[harness] llama-server {}", args.join(" ")));
        c.current_dir(exe.parent().unwrap_or(Path::new("."))).args(args);
        for (k, v) in llama_env(&cfg) {
            eng.push_log(format!("[harness] {k}={v}"));
            c.env(k, v);
        }
        let (kk, kv) = kv_types(&settings);
        let (tk, tv) = (cfg.cache_type_k.clone().unwrap_or(kk), cfg.cache_type_v.clone().unwrap_or(kv));
        let per_token = m.kv.bytes_per_token(crate::kvdisk::bytes_per_value(&tk), crate::kvdisk::bytes_per_value(&tv));
        if let Some(su) = crate::kvdisk::engine_slot_setup(&settings, &m.id, per_token) {
            eng.push_log(su.line.clone());
            // an environment variable: a build without slot save ignores it, where an unknown flag stops the server
            c.env("LLAMA_ARG_SLOT_SAVE_PATH", &su.dir);
            let made_with = store::LoadConfig { ctx: Some(ctx), cache_type_k: Some(tk.clone()), cache_type_v: Some(tv.clone()), ..cfg.clone() };
            slot = Some((su.dir, crate::slotcache::model_tag("llama", &m.id, m.size_bytes, ctx, &format!("{tk}/{tv}")), su.default_on, made_with));
        }
        if !settings.api_key.is_empty() {
            c.env("LLAMA_API_KEY", &settings.api_key);
        } else {
            c.env_remove("LLAMA_API_KEY");
        }
        (c, port, "/health", m.name.clone())
    };
    // a model left running by an earlier session (or another program) holds the port: say who, instead of the engine's usage text
    if crate::procjob::port_busy(port) {
        let who = match crate::procjob::port_owner(port) {
            Some((pid, name)) => format!("{name} (process {pid})"),
            None => "another program".into(),
        };
        let msg = format!(
            "port {port} is already in use by {who}. It may be a model left running by an earlier Harness session: end that process in              Task Manager (it frees its VRAM too), or pick another port in Settings → Server."
        );
        eng.set_state(&app, "error", &msg);
        return Err(msg);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    crate::platform::background(&mut cmd);
    eng.push_log(format!("[harness] starting {use_engine} for {}", m.name));
    let mut child = cmd.spawn().map_err(|e| format!("could not start {use_engine}: {e}"))?;
    let pid = child.id().unwrap_or(0);
    crate::procjob::adopt(pid); // ends with the app, however the app ends
    pipe_logs(&eng, &mut child);
    {
        let mut g = eng.running.lock().await;
        *g = Some(Running {
            child,
            pid,
            engine: use_engine.clone(),
            model_id: m.id.clone(),
            model_name: display,
            port,
            started: Instant::now(),
            api_key: settings.api_key.clone(),
            ctx,
            vision: has_vision,
        });
    }
    if let Some((dir, tag, default_on, config)) = slot {
        let made = crate::slotcache::Made { model_id: m.id.clone(), model_name: m.name.clone(), engine: use_engine.clone(), ctx, config, tokens: 0 };
        crate::slotcache::activate(dir, tag, made, port, &settings.api_key, settings.kv_disk_max_gb, default_on);
    }
    eng.set_state(&app, "loading", "");

    // wait until it answers (model load can take minutes for big files)
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}{health}");
    let deadline = Instant::now() + Duration::from_secs(900);
    loop {
        tokio::time::sleep(Duration::from_millis(700)).await;
        if *eng.generation.lk() != my_gen {
            return Err("load cancelled".into());
        }
        {
            let mut g = eng.running.lock().await;
            match g.as_mut() {
                Some(r) => {
                    if let Ok(Some(status)) = r.child.try_wait() {
                        *g = None;
                        drop(g);
                        let tail: Vec<String> = {
                            let l = eng.log.lk();
                            l.iter().rev().take(6).rev().cloned().collect()
                        };
                        if let Some(opt) = m.profile.as_deref().filter(|_| use_engine == "polystrata").and_then(refused_option) {
                            let msg = format!("PolyStrata's engine doesn't know the option {opt}. Remove it in the model's load options (Extra PolyStrata arguments), then load again.");
                            eng.set_state(&app, "error", &msg);
                            return Err(msg);
                        }
                        let hint = load_hint(&tail).map(|h| format!("{h} ")).unwrap_or_default();
                        let msg = format!("{hint}{use_engine} exited ({status}) while loading. {}", tail.join(" | "));
                        eng.set_state(&app, "error", &msg);
                        return Err(msg);
                    }
                }
                None => return Err("load cancelled".into()),
            }
        }
        if let Ok(r) = client.get(&url).timeout(Duration::from_secs(3)).send().await {
            if r.status().is_success() {
                break;
            }
        }
        if Instant::now() > deadline {
            eng.stop(None).await;
            let msg = "timed out waiting for the engine to load the model".to_string();
            eng.set_state(&app, "error", &msg);
            return Err(msg);
        }
    }
    eng.set_state(&app, "ready", "");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn vision_in_a_polystrata_profile() {
        let dir = std::env::temp_dir().join(format!("harness-vision-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, args: serde_json::Value| {
            let p = dir.join(name);
            std::fs::write(&p, serde_json::json!({"args": args}).to_string()).unwrap();
            p.to_string_lossy().into_owned()
        };
        assert!(profile_has_vision(&write("a.json", serde_json::json!(["--model", "m.gguf", "--mmproj", "p.gguf"]))));
        assert!(profile_has_vision(&write("b.json", serde_json::json!(["--vision", "cpu"]))));
        assert!(!profile_has_vision(&write("c.json", serde_json::json!(["--vision", "no"]))));
        assert!(!profile_has_vision(&write("d.json", serde_json::json!(["--model", "m.gguf", "--kv-whole"]))));
        let raw = |name: &str, v: serde_json::Value| {
            let p = dir.join(name);
            std::fs::write(&p, v.to_string()).unwrap();
            p.to_string_lossy().into_owned()
        };
        assert!(profile_has_vision(&raw(
            "e.json",
            serde_json::json!({"args": ["--model", "m.gguf"], "vision": {"exe": "strata-vision.exe", "mmproj": "p.gguf"}})
        )));
        assert!(!profile_has_vision(&raw("f.json", serde_json::json!({"args": ["--model", "m.gguf"], "vision": {}}))));
        assert!(!profile_has_vision(dir.join("missing.json").to_str().unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn remote_model_info_and_filters() {
        use serde_json::json;
        assert_eq!(context_from_model_info(&json!({"id":"llama-3.3-70b-versatile","context_window":131072})), Some(131072));
        assert_eq!(context_from_model_info(&json!({"id":"x","context_length":32768})), Some(32768));
        assert_eq!(context_from_model_info(&json!({"id":"x","meta":{"n_ctx_train":8192}})), Some(8192));
        assert_eq!(context_from_model_info(&json!({"id":"gpt-4o"})), None);
        assert_eq!(norm_base("https://api.groq.com/openai/v1"), "https://api.groq.com/openai");
        assert!(is_chat_model_id("llama-3.3-70b-versatile"));
        assert!(is_chat_model_id("openai/gpt-oss-120b"));
        assert!(!is_chat_model_id("whisper-large-v3-turbo"));
        assert!(!is_chat_model_id("meta-llama/llama-guard-4-12b"));
        assert!(!is_chat_model_id("playai-tts"));
    }

    #[test]
    fn base_and_args_helpers() {
        assert_eq!(norm_base(" https://api.openai.com/v1/ "), "https://api.openai.com");
        assert_eq!(norm_base("http://h:1234"), "http://h:1234");
        assert_eq!(norm_base("https://openrouter.ai/api/v1"), "https://openrouter.ai/api");
        assert_eq!(split_args(r#"--a 1 --b "x y" 'p q' """#), vec!["--a", "1", "--b", "x y", "p q", ""]);
        assert!(split_args("  ").is_empty());
    }

    #[test]
    fn patches_missing_gguf_paths() {
        let dir = std::env::temp_dir().join("harness_prof_test");
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("Real-Model-Q4.gguf");
        std::fs::write(&real, b"x").unwrap();
        let prof = dir.join("strata-test.json");
        std::fs::write(
            &prof,
            r#"{"args":["--model","Z:/gone/Real-Model-Q4.gguf","--keep","Z:/gone/other.gguf"],"vision":{"model":"Z:/gone/real-model-q4.GGUF"}}"#,
        )
        .unwrap();
        let entry = models::ModelEntry {
            id: real.to_string_lossy().into(),
            name: "r".into(),
            arch: "".into(),
            quant: "".into(),
            size_bytes: 1,
            ctx_train: 0,
            moe: false,
            parts: vec![real.to_string_lossy().into()],
            mmproj: None,
            engine: "polystrata".into(),
            auto_engine: "polystrata".into(),
            profile: None,
            ..Default::default()
        };
        let out = patched_profile(prof.to_str().unwrap(), &[entry], None).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(out).unwrap()).unwrap();
        assert_eq!(v["args"][1].as_str().unwrap(), real.to_str().unwrap());
        assert_eq!(v["args"][3], "Z:/gone/other.gguf"); // unknown file left alone
        assert_eq!(v["vision"]["model"].as_str().unwrap(), real.to_str().unwrap());
    }

    #[test]
    fn load_config_rewrites_polystrata_profile() {
        let mut p = serde_json::json!({
            "exe": "strata-poly.exe",
            "args": ["--pack", "x", "--max-context", "65536", "--kv", "int8", "--mmap-experts", "--vision"],
            "env": {"STRATA_HIPBLASLT_TUNING": "t.txt"}
        });
        let c = store::LoadConfig {
            ctx: Some(32768),
            kv: Some("q8_0".into()),
            threads: Some(8),
            vram_pool: Some(true),
            vision: Some(false),
            hip_value_split: Some(true),
            ..Default::default()
        };
        apply_poly_config(&mut p, &c);
        let args: Vec<&str> = p["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
        assert_eq!(args, ["--pack", "x", "--max-context", "32768", "--kv", "q8_0", "--mmap-experts", "--threads", "8", "--vram-pool"]);
        assert_eq!(p["env"]["STRATA_HIP_VALUE_SPLIT"], "1");
        assert_eq!(p["env"]["STRATA_HIPBLASLT_TUNING"], "t.txt");
        // turning things off again
        apply_poly_config(&mut p, &store::LoadConfig { vram_pool: Some(false), hip_value_split: Some(false), ..Default::default() });
        assert!(!p["args"].as_array().unwrap().iter().any(|a| a == "--vram-pool"));
        assert!(p["env"].get("STRATA_HIP_VALUE_SPLIT").is_none());
        // no options: unchanged
        let before = p.clone();
        apply_poly_config(&mut p, &store::LoadConfig::default());
        assert_eq!(p, before);
    }

    #[test]
    fn more_polystrata_options_and_typed_flags() {
        let mut p = serde_json::json!({ "exe": "strata-poly.exe", "args": ["--pack", "x", "--tail-skip", "6", "--prompt-batch", "512"] });
        let c = store::LoadConfig {
            prompt_batch: Some(2048),
            expert_swaps: Some(128),
            ram_experts_mib: Some(12288),
            lock_experts: Some(true),
            poly_draft: Some(false),
            poly_extra_args: Some("--tail-skip 2 --kv-whole --cache-bias 0.5".into()),
            ..Default::default()
        };
        apply_poly_config(&mut p, &c);
        let args: Vec<&str> = p["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
        assert_eq!(
            args,
            [
                "--pack",
                "x",
                "--tail-skip",
                "2",
                "--prompt-batch",
                "2048",
                "--expert-swaps",
                "128",
                "--ram-experts-mib",
                "12288",
                "--lock-experts",
                "--no-draft",
                "--kv-whole",
                "--cache-bias",
                "0.5"
            ]
        );
        // guessing ahead back on removes --no-draft
        apply_poly_config(&mut p, &store::LoadConfig { poly_draft: Some(true), ..Default::default() });
        assert!(!p["args"].as_array().unwrap().iter().any(|a| a == "--no-draft"));
    }

    #[test]
    fn basinkv_gets_no_kv_format() {
        // BasinKV from the extra arguments: no 8-bit default, and a --kv in the profile goes
        let mut p = serde_json::json!({ "args": ["--model", "E:/m/packs/qwen4-x/m.gguf", "--kv", "q8_0", "--kv-whole"] });
        apply_poly_config(&mut p, &store::LoadConfig { poly_extra_args: Some("--basinkv --basinkv-kv-quant wht_int4".into()), ..Default::default() });
        let args: Vec<&str> = p["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
        assert_eq!(args, ["--model", "E:/m/packs/qwen4-x/m.gguf", "--kv-whole", "--basinkv", "--basinkv-kv-quant", "wht_int4"]);
        // or from the run config's own "basinkv": true
        let mut p = serde_json::json!({ "basinkv": true, "args": ["--model", "E:/m/packs/qwen36-x/m.gguf"] });
        apply_poly_config(&mut p, &store::LoadConfig::default());
        assert!(!p["args"].as_array().unwrap().iter().any(|a| a == "--kv"));
    }

    #[test]
    fn polystrata_drafter_choice() {
        let mut p = serde_json::json!({ "args": ["--pack", "x", "--no-draft"], "mtp": false });
        apply_poly_config(&mut p, &store::LoadConfig { poly_drafting: Some("dflash2".into()), ..Default::default() });
        assert_eq!(p["drafting"], "dflash2");
        assert!(p.get("mtp").is_none(), "setup's Off no longer strips the draft layer");
        assert!(!p["args"].as_array().unwrap().iter().any(|a| a == "--no-draft"));
        apply_poly_config(&mut p, &store::LoadConfig { poly_drafting: Some("off".into()), ..Default::default() });
        assert_eq!((p["drafting"].as_str(), p["mtp"].as_bool()), (Some("off"), Some(false)));
        // anything else is ignored, and no choice leaves the profile's own
        let before = p.clone();
        apply_poly_config(&mut p, &store::LoadConfig { poly_drafting: Some("--evil".into()), ..Default::default() });
        apply_poly_config(&mut p, &store::LoadConfig::default());
        assert_eq!(p, before);
    }

    #[test]
    fn llama_args_use_the_model_config() {
        let m = models::ModelEntry {
            id: "D:/m/model.gguf".into(),
            name: "m".into(),
            arch: "qwen3moe".into(),
            size_bytes: 1,
            mmproj: Some("D:/m/mmproj.gguf".into()),
            engine: "llama".into(),
            auto_engine: "llama".into(),
            kv: crate::gguf::KvShape { layers: 48, ..Default::default() },
            experts: 128,
            experts_used: 8,
            ..Default::default()
        };
        let cfg = store::LoadConfig { gpu_layers: Some(40), cache_type_k: Some("q8_0".into()), cache_type_v: Some("q8_0".into()), ..Default::default() };
        let s = cfg.merged(&store::Settings::default());
        let a = llama_args(&m, &s, &cfg, 16384, 8081, false).join(" ");
        assert!(a.contains("-c 16384"), "{a}");
        assert!(a.contains("-ngl 40") && !a.contains("--fit"), "{a}");
        assert!(a.contains("-ctk q8_0 -ctv q8_0"), "{a}");
        assert!(!a.contains("--mmproj"), "{a}");
        assert!(!a.contains("--n-cpu-moe") && !a.contains("--no-mmap") && !a.contains(" -t "), "{a}");

        // the advanced options
        let cfg = store::LoadConfig {
            threads: Some(6),
            batch: Some(1024),
            cpu_moe: Some(12),
            experts_used: Some(6),
            kv_offload: Some(false),
            mmap: Some(false),
            mlock: Some(true),
            draft_model: Some("D:/m/small.gguf".into()),
            draft_max: Some(8),
            ..Default::default()
        };
        let a = llama_args(&m, &cfg.merged(&store::Settings::default()), &cfg, 8192, 8081, false).join(" ");
        for want in
            ["-t 6", "-b 1024", "--n-cpu-moe 12", "--override-kv qwen3moe.expert_used_count=int:6", "--no-kv-offload", "-md D:/m/small.gguf", "--draft-max 8"]
        {
            assert!(a.contains(want), "{want} missing: {a}");
        }
        // mlock / mmap go in the environment, in the spellings of old and new builds
        assert!(!a.contains("mlock") && !a.contains("mmap"), "{a}");
        assert_eq!(llama_env(&cfg), vec![("LLAMA_ARG_LOAD_MODE", "mlock".to_string()), ("LLAMA_ARG_MLOCK", "1".into()), ("LLAMA_ARG_NO_MMAP", "1".into())]);
        assert!(llama_env(&store::LoadConfig::default()).is_empty());
        // every layer's experts on the CPU
        let cfg = store::LoadConfig { cpu_moe: Some(48), ..Default::default() };
        let a = llama_args(&m, &store::Settings::default(), &cfg, 8192, 8081, false).join(" ");
        assert!(a.contains("--cpu-moe") && !a.contains("--n-cpu-moe"), "{a}");
    }

    #[test]
    fn explains_an_unknown_architecture() {
        let log = vec![
            "0.00.490.181 E llama_model_load: error loading model: unknown model architecture: 'inkling2_loop'".to_string(),
            "0.00.490.193 E llama_model_load_from_file_impl: failed to load model".into(),
        ];
        let h = load_hint(&log).unwrap();
        assert!(h.contains("(inkling2_loop)") && h.contains("Settings → Runtimes"), "{h}");
        assert_eq!(load_hint(&["out of memory".to_string()]), None);
    }

    #[test]
    fn kv_cache_defaults_to_8_bit() {
        let m = models::ModelEntry { id: "m.gguf".into(), engine: "llama".into(), ..Default::default() };
        let s = store::Settings::default();
        let a = llama_args(&m, &s, &store::LoadConfig::default(), 8192, 8081, false).join(" ");
        assert!(a.contains("-ctk q8_0 -ctv q8_0"), "{a}");
        // larger types stay available when chosen
        let cfg = store::LoadConfig { cache_type_k: Some("f16".into()), cache_type_v: Some("bf16".into()), ..Default::default() };
        let a = llama_args(&m, &cfg.merged(&s), &cfg, 8192, 8081, false).join(" ");
        assert!(a.contains("-ctk f16 -ctv bf16"), "{a}");
        // a quantized V cache needs flash attention: with it off, an unchosen V stays f16
        let cfg = store::LoadConfig { flash_attn: Some("off".into()), ..Default::default() };
        let a = llama_args(&m, &cfg.merged(&s), &cfg, 8192, 8081, false).join(" ");
        assert!(a.contains("-fa off") && a.contains("-ctk q8_0 -ctv f16"), "{a}");
    }

    #[test]
    fn names_the_option_the_last_start_was_refused_for() {
        let bad = "[strata] engine started: strata.exe --vram-pool\r\nunknown argument: --vram-pool\r\nstrata generate --pack DIR\r\n";
        assert_eq!(refused_in(bad).as_deref(), Some("--vram-pool"));
        // an earlier start's refusal does not count
        assert_eq!(refused_in(&format!("{bad}[strata] engine started: strata.exe\nout of memory\n")), None);
    }

    #[test]
    fn the_standard_engine_gets_only_options_it_knows() {
        use serde_json::json;
        let all = store::LoadConfig {
            ctx: Some(89088),
            kv: Some("q8_0".into()),
            threads: Some(8),
            tail_skip: Some(6),
            vram_pool: Some(true),
            prompt_batch: Some(512),
            expert_swaps: Some(24),
            ram_experts_mib: Some(24576),
            lock_experts: Some(true),
            poly_draft: Some(false),
            hip_value_split: Some(true),
            ..Default::default()
        };
        let mut p = json!({"exe": "D:\\P\\engine\\strata.exe", "args": ["--pack", "x", "--max-context", "131072", "--kv", "int8"]});
        apply_poly_config(&mut p, &all);
        assert_eq!(p["args"], json!(["--pack", "x", "--max-context", "89088", "--kv", "int8"]));
        assert_eq!(p["drafting"], "off");
        assert!(p.get("env").is_none());
        let mut p = json!({"exe": "D:/P/engine-poly/strata-poly.exe", "args": ["--model", "x"]});
        apply_poly_config(&mut p, &all);
        for flag in ["--vram-pool", "--prompt-batch", "--expert-swaps", "--ram-experts-mib", "--lock-experts", "--no-draft", "--threads", "--tail-skip"] {
            assert!(p["args"].as_array().unwrap().contains(&json!(flag)), "{flag}");
        }
    }

    #[test]
    fn poly_kv_defaults_to_the_familys_8_bit_format() {
        use serde_json::json;
        let args = |p: &serde_json::Value| p["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect::<Vec<_>>().join(" ");
        let none = store::LoadConfig::default();
        let qwen =
            json!({"exe": "D:\\P\\engine-poly\\strata-poly.exe", "args": ["--model", "m.gguf"], "tokenizer": "E:\\data\\packs\\qwen36-qwen3.6-35b\\tokenizer"});
        let mut p = qwen.clone();
        apply_poly_config(&mut p, &none);
        assert_eq!(args(&p), "--model m.gguf --kv q8_0");
        // Gemma 4 takes int8; the family is also read from an argument's pack folder
        let mut p = json!({"exe": "strata-poly.exe", "args": ["--expert-profile", "E:/d/packs/gemma4-26b/expert-profile.txt"]});
        apply_poly_config(&mut p, &none);
        assert!(args(&p).ends_with("--kv int8"), "{}", args(&p));
        // the profile's own --kv, a chosen one (fp16 too) and one in extra args are kept
        let mut p = json!({"exe": "strata-poly.exe", "args": ["--kv", "q4_0"], "tokenizer": "packs/qwen36-x/tokenizer"});
        apply_poly_config(&mut p, &none);
        assert_eq!(args(&p), "--kv q4_0");
        let mut p = qwen.clone();
        apply_poly_config(&mut p, &store::LoadConfig { kv: Some("fp16".into()), ..Default::default() });
        assert_eq!(args(&p), "--model m.gguf --kv fp16");
        let mut p = qwen.clone();
        apply_poly_config(&mut p, &store::LoadConfig { poly_extra_args: Some("--kv fp16".into()), ..Default::default() });
        assert_eq!(args(&p), "--model m.gguf --kv fp16");
        // the older engine (int8 by default) and unknown families are left alone
        for exe in ["D:\\P\\engine\\strata.exe", "strata-poly.exe"] {
            let mut p = json!({"exe": exe, "args": ["--pack", "E:\\packs\\newfamily-x"]});
            apply_poly_config(&mut p, &none);
            assert!(!args(&p).contains("--kv"), "{}", args(&p));
        }
    }
}
