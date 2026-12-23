//! PolyStrata's model store. PolyStrata runs only the model families its setup knows, so the catalog, the fit
//! verdicts for this PC and the installs all come from the PolyStrata install itself, through its own MCP server
//! (`terminal/tools/strata_mcp.py`, tools `strata_models` and `strata_install`). Nothing here is tied to one PC:
//! the install folders come from the settings, the hardware check and the downloads are PolyStrata's.
use crate::{engine, mcp, models, runtimes, store};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;

#[derive(Default)]
pub struct PolyStore {
    /// one MCP session per PolyStrata install, started on first use
    sessions: tokio::sync::Mutex<HashMap<PathBuf, Arc<mcp::Session>>>,
}

/// The folder with setup.py and tools/ (the `terminal` folder since PolyStrata 0.2.16, the install folder before).
pub fn terminal_dir(root: &Path) -> Option<PathBuf> {
    [root.join("terminal"), root.to_path_buf()].into_iter().find(|d| d.join("tools").join("strata_mcp.py").is_file())
}

/// The Python PolyStrata set up for itself (bundled, then its venv), else the one on PATH: its MCP server creates
/// the venv when an install needs one.
pub fn python_for(term: &Path) -> PathBuf {
    let candidates =
        [term.join("python").join("python.exe"), term.join(".venv").join("Scripts").join("python.exe"), term.join(".venv").join("bin").join("python")];
    candidates.into_iter().find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "python" } else { "python3" }))
}

/// The options the harness passes to `strata_install`; anything else is dropped.
const INSTALL_KEYS: &[&str] = &["family", "model", "context", "vision", "kv", "backend", "data_dir", "gguf_dir", "drafter", "mtp"];

pub fn install_args(given: &Value) -> Value {
    let mut out = Map::new();
    if let Some(o) = given.as_object() {
        for k in INSTALL_KEYS {
            match o.get(*k) {
                None | Some(Value::Null) => {}
                Some(Value::String(s)) if s.trim().is_empty() => {}
                Some(v) => {
                    out.insert((*k).to_string(), v.clone());
                }
            }
        }
    }
    Value::Object(out)
}

/// `install_args`, with the data folder from Settings filled in when the call names none: where model files go is
/// one setting for every install, not a choice made per model.
fn install_args_with_settings(given: &Value) -> Value {
    let mut a = install_args(given);
    let data = store::load_settings().polystrata_data_dir;
    if a.get("data_dir").is_none() && !data.trim().is_empty() {
        a["data_dir"] = json!(data.trim());
    }
    a
}

/// `dir` must be one of the PolyStrata folders in the settings.
fn checked_root(dir: &str) -> Result<PathBuf, String> {
    let s = store::load_settings();
    models::polystrata_roots(&s.polystrata_dir)
        .into_iter()
        .find(|r| runtimes::same_path(&r.to_string_lossy(), Path::new(dir)))
        .ok_or_else(|| "that folder is not one of the PolyStrata folders in Settings".to_string())
}

impl PolyStore {
    async fn session(&self, root: &Path) -> Result<Arc<mcp::Session>, String> {
        let mut g = self.sessions.lock().await;
        if let Some(s) = g.get(root) {
            return Ok(s.clone());
        }
        if !root.is_dir() {
            return Err(format!("{} no longer exists: install PolyStrata in Settings → Runtimes, or fix the folder in Settings", root.display()));
        }
        let term = terminal_dir(root).ok_or("this PolyStrata version has no model store (tools/strata_mcp.py); update it in Settings → Runtimes")?;
        let py = python_for(&term);
        let script = term.join("tools").join("strata_mcp.py");
        let args = vec![script.to_string_lossy().into_owned(), "--root".into(), term.to_string_lossy().into_owned()];
        let s = mcp::Session::start("polystrata-store", &py, &args, &term).await.map_err(|e| {
            format!("could not start PolyStrata's model store with {}: {e}. Run PolyStrata's START-HERE.bat once so it sets up Python.", py.display())
        })?;
        let s = Arc::new(s);
        g.insert(root.to_path_buf(), s.clone());
        Ok(s)
    }

    /// Call a tool; a session whose server ended is started again once.
    pub async fn call(&self, root: &Path, tool: &str, args: Value) -> Result<Value, String> {
        let s = self.session(root).await?;
        match s.call_tool(tool, args.clone()).await {
            Err(e) if e.contains("closed the connection") || e.starts_with("write failed") => {
                self.sessions.lock().await.remove(root);
                self.session(root).await?.call_tool(tool, args).await
            }
            r => r,
        }
    }
}

/// The families and sizes this PolyStrata can install, with download size, RAM needed and whether each fits this PC.
#[tauri::command]
pub async fn poly_catalog(ps: State<'_, PolyStore>, dir: String, fresh: Option<bool>) -> Result<Value, String> {
    let root = checked_root(&dir)?;
    if fresh == Some(true) {
        // PolyStrata keeps what it found about the PC for 10 minutes, and loads its setup module once per session: a
        // new session looks at the GPUs and RAM again (an install runs on its own and is not stopped by this)
        ps.sessions.lock().await.remove(&root);
    }
    ps.call(&root, "strata_models", json!({})).await
}

/// What an install would do (download size, disk space, folders) without starting it.
#[tauri::command]
pub async fn poly_install_plan(ps: State<'_, PolyStore>, dir: String, args: Value) -> Result<Value, String> {
    let root = checked_root(&dir)?;
    let a = install_args_with_settings(&args);
    if a.get("family").is_none() || a.get("model").is_none() {
        return Err("pick a model and size".into());
    }
    ps.call(&root, "strata_install", a).await
}

/// Start an install in the background (PolyStrata's own setup: download, checks, model config). It keeps running
/// if the app is closed; `poly_install_status` follows it.
#[tauri::command]
pub async fn poly_install_start(ps: State<'_, PolyStore>, eng: State<'_, engine::Engine>, dir: String, args: Value) -> Result<Value, String> {
    let root = checked_root(&dir)?;
    let st = eng.status().await;
    if st.engine == "polystrata" && models::profile_root(&st.model_id).is_none_or(|r| runtimes::same_path(&r.to_string_lossy(), &root)) {
        return Err("unload the PolyStrata model first: setup may update the engine it is running on".into());
    }
    let mut a = install_args_with_settings(&args);
    if a.get("family").is_none() || a.get("model").is_none() {
        return Err("pick a model and size".into());
    }
    a["confirm"] = json!(true);
    let r = ps.call(&root, "strata_install", a).await?;
    crate::log::info("polystrata", r["summary"].as_str().unwrap_or("install started"));
    Ok(r)
}

/// The install running (or last run) in this PolyStrata folder: `{install: {running, step, download, label, result,
/// error, …} | null, summary}`. When one has just finished, the model list is scanned for its new config.
#[tauri::command]
pub async fn poly_install_status(ps: State<'_, PolyStore>, dir: String) -> Result<Value, String> {
    let root = checked_root(&dir)?;
    let r = ps.call(&root, "strata_install", json!({})).await?;
    let job = r.get("install").cloned().unwrap_or(Value::Null);
    if job["result"] == "installed" {
        let _ = models::models_scan().await;
    }
    Ok(json!({ "install": job, "summary": r["summary"] }))
}

/// Stop the install (it resumes where it stopped when started again).
#[tauri::command]
pub async fn poly_install_cancel(ps: State<'_, PolyStore>, dir: String) -> Result<Value, String> {
    let root = checked_root(&dir)?;
    ps.call(&root, "strata_install", json!({"cancel": true})).await
}

const ENGINE_FIX: &str = include_str!("poly_engine_fix.py");

/// PolyStrata tries a new standard engine with an installed model, and may pick one made for its other engine
/// (strata-poly); the engine then refuses `--model`, and setup says there is no ready-made engine. Returns the GPU
/// backend ("hip", "cuda") of the newest failed try when that is what its log shows.
fn tested_with_the_wrong_model(term: &Path) -> Option<String> {
    let logs = term.join("engine-feed").join(".updates").join("logs");
    let newest = std::fs::read_dir(logs)
        .ok()?
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("test-start-") && n.ends_with("-failed")
        })
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?
        .path();
    let log = std::fs::read(newest.join("engine.log")).ok()?;
    if !String::from_utf8_lossy(&log).lines().any(|l| l.trim() == "unknown argument: --model") {
        return None;
    }
    let run: Value = serde_json::from_slice(&std::fs::read(newest.join("run.json")).ok()?).ok()?;
    run["backend"].as_str().filter(|b| !b.is_empty()).map(str::to_string)
}

/// After an install stopped without a ready-made engine: when the cause is the mix-up above, install the engine
/// through PolyStrata's own updater without that model. True = the engine is in place, start the install again.
#[tauri::command]
pub async fn poly_engine_repair(dir: String) -> Result<bool, String> {
    let root = checked_root(&dir)?;
    let term = terminal_dir(&root).ok_or("this PolyStrata version has no model store")?;
    let Some(backend) = tested_with_the_wrong_model(&term) else { return Ok(false) };
    crate::log::info("polystrata", "setup tested its engine with a model made for the other one; installing the engine without that test");
    let mut c = tokio::process::Command::new(python_for(&term));
    c.arg("-c").arg(ENGINE_FIX).arg(&term).arg(&backend).current_dir(&term).env("PYTHONUTF8", "1");
    c.stdin(std::process::Stdio::null()).kill_on_drop(true);
    crate::platform::background(&mut c);
    let o = tokio::time::timeout(std::time::Duration::from_secs(3600), c.output())
        .await
        .map_err(|_| "the engine download took over an hour".to_string())?
        .map_err(|e| format!("could not run PolyStrata's updater: {e}"))?;
    let text = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no output").trim().to_string();
    if !o.status.success() {
        crate::log::write("warn", "polystrata", &format!("the engine could not be installed: {}", text.trim()), None, None);
        return Err(last);
    }
    crate::log::info("polystrata", &format!("engine: {last}"));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_wrong_model_mix_up_is_repaired() {
        let tmp = std::env::temp_dir().join(format!("harness-polyfix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(tested_with_the_wrong_model(&tmp), None);
        let d = tmp.join("engine-feed").join(".updates").join("logs").join("test-start-0.1.66-failed");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("run.json"), r#"{"backend":"hip"}"#).unwrap();
        std::fs::write(d.join("engine.log"), "engine started\r\nunknown argument: --model\r\nstrata generate --pack DIR\r\n").unwrap();
        assert_eq!(tested_with_the_wrong_model(&tmp).as_deref(), Some("hip"));
        // an engine that really failed keeps its error
        std::fs::write(d.join("engine.log"), "engine started --model x\nhipErrorNoBinaryForGpu\n").unwrap();
        assert_eq!(tested_with_the_wrong_model(&tmp), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn install_args_keep_known_non_empty_options() {
        let a = install_args(&json!({"family": "qwen36", "model": "UD-Q4_K_M", "context": 32768, "data_dir": "", "gguf_dir": null,
                                     "confirm": true, "port": 9}));
        assert_eq!(a, json!({"family": "qwen36", "model": "UD-Q4_K_M", "context": 32768}));
    }

    #[test]
    fn finds_the_terminal_folder_in_either_layout() {
        let tmp = std::env::temp_dir().join(format!("harness-polystore-{}", std::process::id()));
        let new = tmp.join("new");
        let old = tmp.join("old");
        std::fs::create_dir_all(new.join("terminal").join("tools")).unwrap();
        std::fs::create_dir_all(old.join("tools")).unwrap();
        std::fs::write(new.join("terminal").join("tools").join("strata_mcp.py"), "").unwrap();
        std::fs::write(old.join("tools").join("strata_mcp.py"), "").unwrap();
        assert_eq!(terminal_dir(&new), Some(new.join("terminal")));
        assert_eq!(terminal_dir(&old), Some(old.clone()));
        assert_eq!(terminal_dir(&tmp), None);
        // no venv yet: the Python on PATH
        assert!(!python_for(&new.join("terminal")).is_absolute());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Against a real install: `POLYSTRATA_DIR=<folder> cargo test real_catalog -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn real_catalog_and_plan() {
        let root = PathBuf::from(std::env::var("POLYSTRATA_DIR").expect("set POLYSTRATA_DIR"));
        let ps = PolyStore::default();
        let cat = ps.call(&root, "strata_models", json!({})).await.unwrap();
        let fams = cat["families"].as_array().unwrap();
        assert!(!fams.is_empty());
        let f = &fams[0];
        let size = &f["sizes"][0];
        println!("{} families; first {} {} ({} GB, {})", fams.len(), f["family"], size["model"], size["download_gb"], size["on_this_pc"]);
        // a plan only (no confirm): nothing is downloaded
        let plan = ps.call(&root, "strata_install", install_args(&json!({"family": f["family"], "model": size["model"]}))).await.unwrap();
        println!("{}", plan["summary"]);
        assert!(plan["plan"]["download_gb"].is_number());
        let st = ps.call(&root, "strata_install", json!({})).await.unwrap();
        println!("status: {}", st["summary"]);
    }
}
