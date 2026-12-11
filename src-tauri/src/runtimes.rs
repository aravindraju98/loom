//! Engine runtimes, LM Studio style: download llama.cpp builds from its GitHub releases (checked against the
//! published SHA-256) and switch between them, and update PolyStrata installs that are git clones the way
//! PolyStrata itself does (fetch the release tag, then `START-HERE.bat --update`).
use crate::util::LockExt;
use crate::{engine, models, store, sysmem};
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const LLAMA_REPO: &str = "ggml-org/llama.cpp";
const POLY_REPO: &str = "simplexai-labs/PolyStrata";

#[derive(Default)]
pub struct Runtimes {
    /// the job running now ("llama" / "polystrata"); one at a time
    busy: Mutex<Option<String>>,
    cancel: Arc<AtomicBool>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct LlamaAsset {
    /// "vulkan", "cpu", "cuda-13.5", "rocm-10.0", "sycl"…
    pub variant: String,
    pub name: String,
    pub size: u64,
    pub url: String,
    pub digest: String,
    /// CUDA builds need the CUDA runtime DLLs from a second archive
    pub extra: Option<Box<LlamaAsset>>,
}

#[derive(Serialize, Clone, Debug)]
pub struct LlamaRelease {
    pub tag: String,
    pub published: String,
    pub assets: Vec<LlamaAsset>,
    /// the variant that suits this PC's GPU
    pub recommended: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct LlamaBuild {
    pub tag: String,
    pub variant: String,
    pub dir: String,
    pub server: String,
    /// installed by the harness (can be removed here)
    pub managed: bool,
    pub active: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct PolyInstall {
    pub dir: String,
    /// release tag the clone is on, when it is a git clone
    pub version: Option<String>,
    pub git: bool,
    pub profiles: usize,
}

#[derive(Serialize, Clone, Debug)]
pub struct PolyRelease {
    pub tag: String,
    pub published: String,
    pub url: String,
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().user_agent("harness-app").connect_timeout(Duration::from_secs(15)).build().map_err(|e| e.to_string())
}

async fn github(path: &str) -> Result<Value, String> {
    let r = client()?
        .get(format!("https://api.github.com/{path}"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("cannot reach GitHub: {e}"))?;
    if r.status() == 403 || r.status() == 429 {
        return Err("GitHub's rate limit for this network was reached; try again in an hour".into());
    }
    if !r.status().is_success() {
        return Err(format!("GitHub returned {}", r.status()));
    }
    r.json().await.map_err(|e| e.to_string())
}

pub fn runtimes_dir() -> PathBuf {
    store::data_dir().join("runtimes").join("llama.cpp")
}

/// Windows x64 builds in a llama.cpp release: `llama-<tag>-bin-win-<variant>-x64.zip`, with the CUDA runtime
/// archive (`cudart-llama-bin-win-<variant>-x64.zip`) attached to the CUDA variants.
pub fn llama_assets(tag: &str, assets: &[Value]) -> Vec<LlamaAsset> {
    let asset = |a: &Value, variant: &str| LlamaAsset {
        variant: variant.into(),
        name: a["name"].as_str().unwrap_or("").into(),
        size: a["size"].as_u64().unwrap_or(0),
        url: a["browser_download_url"].as_str().unwrap_or("").into(),
        digest: a["digest"].as_str().unwrap_or("").trim_start_matches("sha256:").to_lowercase(),
        extra: None,
    };
    let prefix = format!("llama-{tag}-bin-win-");
    let mut out: Vec<LlamaAsset> = assets
        .iter()
        .filter_map(|a| {
            let n = a["name"].as_str()?;
            let v = n.strip_prefix(&prefix)?.strip_suffix("-x64.zip")?;
            Some(asset(a, v))
        })
        .collect();
    for o in out.iter_mut().filter(|o| o.variant.starts_with("cuda")) {
        let want = format!("cudart-llama-bin-win-{}-x64.zip", o.variant);
        if let Some(a) = assets.iter().find(|a| a["name"].as_str() == Some(want.as_str())) {
            o.extra = Some(Box::new(asset(a, &o.variant)));
        }
    }
    let rank = |v: &str| ["vulkan", "cuda-13", "cuda-12", "rocm", "cpu", "sycl"].iter().position(|p| v.starts_with(p)).unwrap_or(9);
    out.sort_by_key(|a| (rank(&a.variant), a.variant.clone()));
    out
}

/// What suits the GPU: CUDA on NVIDIA, Vulkan on AMD and Intel (the most dependable there), else the CPU build.
pub fn recommend(gpu: &str, assets: &[LlamaAsset]) -> String {
    let g = gpu.to_lowercase();
    let has = |p: &str| assets.iter().find(|a| a.variant.starts_with(p)).map(|a| a.variant.clone());
    let pick = if g.contains("nvidia") || g.contains("geforce") || g.contains("rtx") {
        has("cuda-13").or_else(|| has("cuda-12"))
    } else if g.contains("amd") || g.contains("radeon") || g.contains("intel") || g.contains("arc") {
        has("vulkan")
    } else {
        None
    };
    pick.or_else(|| has("cpu")).unwrap_or_default()
}

#[tauri::command]
pub async fn llama_latest() -> Result<LlamaRelease, String> {
    let list = github(&format!("repos/{LLAMA_REPO}/releases?per_page=10")).await?;
    // builds are tagged b<number>; other releases (e.g. tools) have no binaries
    let rel = list
        .as_array()
        .and_then(|a| a.iter().find(|r| r["tag_name"].as_str().is_some_and(|t| t.starts_with('b')) && r["assets"].as_array().is_some_and(|x| x.len() > 5)))
        .ok_or("no llama.cpp build found on GitHub")?;
    let tag = rel["tag_name"].as_str().unwrap_or("").to_string();
    let assets = llama_assets(&tag, rel["assets"].as_array().map(Vec::as_slice).unwrap_or(&[]));
    let gpu = tauri::async_runtime::spawn_blocking(|| sysmem::read(None)).await.map(|m| m.gpu).unwrap_or_default();
    let recommended = recommend(&gpu, &assets);
    Ok(LlamaRelease { tag, published: rel["published_at"].as_str().unwrap_or("").into(), assets, recommended })
}

#[tauri::command]
pub async fn polystrata_latest() -> Result<PolyRelease, String> {
    let r = github(&format!("repos/{POLY_REPO}/releases/latest")).await?;
    Ok(PolyRelease {
        tag: r["tag_name"].as_str().unwrap_or("").into(),
        published: r["published_at"].as_str().unwrap_or("").into(),
        url: r["html_url"].as_str().unwrap_or("").into(),
    })
}

pub fn same_path(a: &str, b: &Path) -> bool {
    Path::new(a).to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// `<tag>-<variant>` folders under the runtimes folder, plus the configured server when it is somewhere else.
#[tauri::command]
pub fn llama_builds() -> Vec<LlamaBuild> {
    let s = store::load_settings();
    let mut out = vec![];
    for e in std::fs::read_dir(runtimes_dir()).into_iter().flatten().flatten() {
        let dir = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((tag, variant)) = name.split_once('-') else { continue };
        let Some(server) = find_server(&dir) else { continue };
        out.push(LlamaBuild {
            tag: tag.into(),
            variant: variant.into(),
            dir: dir.to_string_lossy().into(),
            active: same_path(&s.llama_server, &server),
            server: server.to_string_lossy().into(),
            managed: true,
        });
    }
    // newest build first
    out.sort_by_key(|b| std::cmp::Reverse(b.tag.trim_start_matches('b').parse::<u64>().unwrap_or(0)));
    if !s.llama_server.is_empty() && !out.iter().any(|b| b.active) {
        let p = Path::new(&s.llama_server);
        let tag = p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tag = tag.split(['-', '_']).find(|t| t.starts_with('b') && t[1..].parse::<u64>().is_ok()).unwrap_or("").to_string();
        out.push(LlamaBuild {
            tag,
            variant: "your own".into(),
            dir: p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
            server: s.llama_server.clone(),
            managed: false,
            active: true,
        });
    }
    out
}

fn find_server(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join("llama-server.exe");
    if direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path().join("llama-server.exe")).find(|p| p.is_file())
}

fn progress(app: &AppHandle, job: &str, state: &str, extra: Value) {
    let mut p = json!({"job": job, "state": state});
    if let (Some(o), Some(e)) = (p.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    let _ = app.emit("runtime-progress", p);
}

struct Busy<'a>(&'a Runtimes);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        *self.0.busy.lk() = None;
    }
}
fn claim<'a>(rt: &'a Runtimes, job: &str) -> Result<Busy<'a>, String> {
    let mut b = rt.busy.lk();
    if let Some(j) = b.as_ref() {
        return Err(format!("already updating {j}"));
    }
    *b = Some(job.into());
    rt.cancel.store(false, Ordering::SeqCst);
    Ok(Busy(rt))
}

/// Download one archive into `dest`, hashing as it goes; fails unless the SHA-256 matches the published one.
async fn download(app: &AppHandle, a: &LlamaAsset, dest: &Path, base: u64, total: u64, cancel: &AtomicBool) -> Result<(), String> {
    if a.digest.len() != 64 {
        return Err(format!("{} has no published checksum; not installing it", a.name));
    }
    let resp = client()?.get(&a.url).send().await.map_err(|e| format!("download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("{} returned {}", a.name, resp.status()));
    }
    let mut out = tokio::fs::File::create(dest).await.map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
    let (mut hash, mut done, mut last) = (Sha256::new(), 0u64, Instant::now());
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let chunk = chunk.map_err(|e| format!("download interrupted: {e}"))?;
        hash.update(&chunk);
        out.write_all(&chunk).await.map_err(|e| format!("disk write failed: {e}"))?;
        done += chunk.len() as u64;
        if last.elapsed() > Duration::from_millis(250) {
            last = Instant::now();
            progress(app, "llama", "downloading", json!({"done": base + done, "total": total, "msg": format!("Downloading {}", a.name)}));
        }
    }
    out.flush().await.map_err(|e| e.to_string())?;
    let got = format!("{:x}", hash.finalize());
    if got != a.digest {
        return Err(format!("{} failed its checksum (got {got}, expected {}); nothing was installed", a.name, a.digest));
    }
    Ok(())
}

/// Windows' own tar.exe unpacks zip files.
async fn unzip(zip: &Path, into: &Path) -> Result<(), String> {
    std::fs::create_dir_all(into).map_err(|e| e.to_string())?;
    let tar = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("tar.exe")).filter(|p| p.is_file()).unwrap_or_else(|| "tar".into());
    let mut c = tokio::process::Command::new(tar);
    c.arg("-xf").arg(zip).arg("-C").arg(into).stdout(Stdio::null()).stderr(Stdio::piped());
    crate::platform::background(&mut c);
    let o = c.output().await.map_err(|e| format!("cannot unpack: {e}"))?;
    if !o.status.success() {
        return Err(format!("unpacking {} failed: {}", zip.display(), String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(())
}

/// `llama-server --version` must run (catches a build that doesn't start on this PC, e.g. a missing driver).
async fn server_version(server: &Path) -> Result<String, String> {
    let mut c = tokio::process::Command::new(server);
    c.arg("--version").current_dir(server.parent().unwrap_or(Path::new("."))).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    crate::platform::background(&mut c);
    let o = tokio::time::timeout(Duration::from_secs(30), c.output())
        .await
        .map_err(|_| "llama-server --version did not finish".to_string())?
        .map_err(|e| e.to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let line = text.lines().find(|l| l.contains("version")).unwrap_or("").trim().to_string();
    if line.is_empty() {
        return Err(format!("this build did not start on this PC: {}", text.lines().last().unwrap_or("no output").trim()));
    }
    Ok(line)
}

/// Download a llama.cpp build into `runtimes/llama.cpp/<tag>-<variant>/`, check it starts, and use it if asked.
#[tauri::command]
pub async fn llama_install(app: AppHandle, rt: State<'_, Runtimes>, tag: String, variant: String, activate: bool) -> Result<String, String> {
    let _busy = claim(&rt, "llama.cpp")?;
    let res = install(&app, &rt.cancel, &tag, &variant, activate).await;
    match &res {
        Ok(server) => progress(&app, "llama", "done", json!({"msg": format!("Installed {tag} ({variant})"), "server": server})),
        Err(e) => progress(&app, "llama", "error", json!({"msg": e})),
    }
    res
}

async fn install(app: &AppHandle, cancel: &AtomicBool, tag: &str, variant: &str, activate: bool) -> Result<String, String> {
    let ok_name = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !ok_name(tag) || !ok_name(variant) {
        return Err("bad build name".into());
    }
    let rel = github(&format!("repos/{LLAMA_REPO}/releases/tags/{tag}")).await?;
    let assets = llama_assets(tag, rel["assets"].as_array().map(Vec::as_slice).unwrap_or(&[]));
    let a = assets.into_iter().find(|a| a.variant == variant).ok_or_else(|| format!("{tag} has no Windows {variant} build"))?;
    let root = runtimes_dir();
    let dest = root.join(format!("{tag}-{variant}"));
    if let Some(server) = find_server(&dest) {
        if activate {
            store::patch_settings(&json!({"llama_server": server.to_string_lossy()}))?;
        }
        return Ok(server.to_string_lossy().into());
    }
    let tmp = root.join(format!(".{tag}-{variant}.tmp"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    let result = async {
        let total = a.size + a.extra.as_ref().map_or(0, |x| x.size);
        let mut base = 0;
        for part in std::iter::once(&a).chain(a.extra.as_deref()) {
            let zip = tmp.join(&part.name);
            download(app, part, &zip, base, total, cancel).await?;
            base += part.size;
            progress(app, "llama", "unpacking", json!({"done": base, "total": total, "msg": format!("Unpacking {}", part.name)}));
            unzip(&zip, &tmp.join("files")).await?;
            let _ = std::fs::remove_file(&zip);
        }
        let server = find_server(&tmp.join("files")).ok_or("the archive has no llama-server.exe")?;
        progress(app, "llama", "checking", json!({"msg": "Checking that it starts"}));
        server_version(&server).await?;
        Ok::<(), String>(())
    }
    .await;
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    std::fs::rename(tmp.join("files"), &dest).map_err(|e| format!("cannot move the build into place: {e}"))?;
    let _ = std::fs::remove_dir_all(&tmp);
    let server = find_server(&dest).ok_or("llama-server.exe went missing")?;
    if activate {
        store::patch_settings(&json!({"llama_server": server.to_string_lossy()}))?;
    }
    crate::log::info("runtimes", &format!("installed llama.cpp {tag} ({variant}) at {}", dest.display()));
    Ok(server.to_string_lossy().into())
}

/// Delete a build the harness installed (never the one in use, never anything outside the runtimes folder).
#[tauri::command]
pub fn llama_remove(dir: String) -> Result<(), String> {
    let root = runtimes_dir().canonicalize().map_err(|e| e.to_string())?;
    let d = Path::new(&dir).canonicalize().map_err(|e| e.to_string())?;
    if d.parent() != Some(root.as_path()) {
        return Err("only builds installed here can be removed".into());
    }
    let s = store::load_settings();
    if find_server(&d).is_some_and(|srv| same_path(&s.llama_server, &srv)) {
        return Err("this build is in use; pick another one first".into());
    }
    std::fs::remove_dir_all(&d).map_err(|e| format!("cannot remove {}: {e}", d.display()))
}

#[tauri::command]
pub async fn llama_version(server: String) -> Result<String, String> {
    server_version(Path::new(&server)).await
}

#[tauri::command]
pub fn runtime_cancel(rt: State<'_, Runtimes>) {
    rt.cancel.store(true, Ordering::SeqCst);
}

fn git_cmd(dir: &Path) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("git");
    c.arg("-C").arg(dir).stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::platform::background(&mut c);
    c
}

async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let o = git_cmd(dir).args(args).output().await.map_err(|e| format!("git is needed to update PolyStrata: {e}"))?;
    if !o.status.success() {
        return Err(format!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// The PolyStrata folders in the settings, with the release each git clone is on.
#[tauri::command]
pub async fn polystrata_installs() -> Vec<PolyInstall> {
    let s = store::load_settings();
    let mut out = vec![];
    for root in models::polystrata_roots(&s.polystrata_dir) {
        let is_git = root.join(".git").exists();
        let version = if is_git { git(&root, &["describe", "--tags"]).await.ok() } else { None };
        let profiles = std::fs::read_dir(root.join("terminal"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_lowercase();
                n.starts_with("strata-") && n.ends_with(".json")
            })
            .count();
        out.push(PolyInstall { dir: root.to_string_lossy().into(), version, git: is_git, profiles });
    }
    out
}

/// Update a PolyStrata git clone to `tag`, then run its own updater (engine, Python packages, model configs).
#[tauri::command]
pub async fn polystrata_update(app: AppHandle, rt: State<'_, Runtimes>, eng: State<'_, engine::Engine>, dir: String, tag: String) -> Result<(), String> {
    let _busy = claim(&rt, "PolyStrata")?;
    let res = poly_update(&app, &rt.cancel, &eng, Path::new(&dir), &tag).await;
    match &res {
        Ok(()) => progress(&app, "polystrata", "done", json!({"msg": format!("PolyStrata is on {tag}")})),
        Err(e) => progress(&app, "polystrata", "error", json!({"msg": e})),
    }
    res
}

async fn poly_update(app: &AppHandle, cancel: &AtomicBool, eng: &engine::Engine, dir: &Path, tag: &str) -> Result<(), String> {
    let s = store::load_settings();
    if !models::polystrata_roots(&s.polystrata_dir).iter().any(|r| same_path(&r.to_string_lossy(), dir)) {
        return Err("that folder is not one of the PolyStrata folders in Settings".into());
    }
    if !tag.starts_with('v') || !tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return Err("bad release name".into());
    }
    if !dir.join(".git").exists() {
        return Err("this PolyStrata copy was not made with git, so it cannot update itself".into());
    }
    // its engine files are replaced: a model it is running is stopped first
    if eng.status().await.engine == "polystrata" {
        progress(app, "polystrata", "running", json!({"msg": "Stopping the PolyStrata model that is loaded"}));
        eng.stop(Some(app)).await;
    }
    let say = |m: String| progress(app, "polystrata", "running", json!({"msg": m}));
    say(format!("Fetching {tag}"));
    git(dir, &["fetch", "--depth", "1", "origin", &format!("refs/tags/{tag}:refs/tags/{tag}")]).await?;
    git(dir, &["-c", "advice.detachedHead=false", "checkout", "-q", tag]).await?;
    say("Running PolyStrata's updater (engine, packages, model configs)".into());
    let bat = dir.join("START-HERE.bat");
    let mut c = tokio::process::Command::new("cmd");
    c.arg("/c").arg(&bat).args(["--update", "--yes"]).current_dir(dir).env("STRATA_UPDATE_PULLED", "1").env("PYTHONUTF8", "1");
    c.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null()).kill_on_drop(true);
    crate::platform::background(&mut c);
    let mut child = c.spawn().map_err(|e| format!("cannot run {}: {e}", bat.display()))?;
    let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let mut lines = BufReader::new(out).lines();
    let mut errs = BufReader::new(err).lines();
    let mut tail: Vec<String> = vec![];
    loop {
        tokio::select! {
            l = lines.next_line() => match l { Ok(Some(l)) => { say(l.clone()); tail.push(l); } _ => break },
            l = errs.next_line() => if let Ok(Some(l)) = l { say(l.clone()); tail.push(l); },
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill().await;
            return Err("cancelled; run the update again to finish it".into());
        }
        if tail.len() > 40 {
            tail.remove(0);
        }
    }
    let st = child.wait().await.map_err(|e| e.to_string())?;
    // profiles may have changed: rescan so loads use the new ones
    let _ = models::models_scan().await;
    if !st.success() {
        return Err(format!("PolyStrata's updater stopped (exit {}): {}", st.code().unwrap_or(-1), tail.last().cloned().unwrap_or_default()));
    }
    crate::log::info("runtimes", &format!("PolyStrata at {} updated to {tag}", dir.display()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(name: &str) -> Value {
        json!({"name": name, "size": 10, "browser_download_url": format!("https://x/{name}"), "digest": "sha256:ABC"})
    }

    #[test]
    fn picks_windows_builds_and_cuda_runtimes() {
        let assets = vec![
            a("llama-b13002-bin-win-vulkan-x64.zip"),
            a("llama-b13002-bin-win-vulkan-arm64.zip"),
            a("llama-b13002-bin-win-cpu-x64.zip"),
            a("llama-b13002-bin-win-cuda-13.5-x64.zip"),
            a("cudart-llama-bin-win-cuda-13.5-x64.zip"),
            a("llama-b13002-bin-win-rocm-10.0-x64.zip"),
            a("llama-b13002-bin-ubuntu-vulkan-x64.tar.gz"),
        ];
        let l = llama_assets("b13002", &assets);
        let v: Vec<&str> = l.iter().map(|x| x.variant.as_str()).collect();
        assert_eq!(v, ["vulkan", "cuda-13.5", "rocm-10.0", "cpu"]);
        assert_eq!(l[0].digest, "abc");
        assert_eq!(l[1].extra.as_ref().unwrap().name, "cudart-llama-bin-win-cuda-13.5-x64.zip");
        assert!(l[0].extra.is_none());
        assert_eq!(recommend("AMD Radeon RX 9070", &l), "vulkan");
        assert_eq!(recommend("NVIDIA GeForce RTX 4090", &l), "cuda-13.5");
        assert_eq!(recommend("", &l), "cpu");
    }
}
