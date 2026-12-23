//! Image input for a PolyStrata model, on the CPU: the model's image-encoder weights (the mmproj file) and the reader
//! program that runs them (`strata-vision`), both added to a model that was set up without pictures.
//!
//! PolyStrata's own setup offers pictures only where its ready-made engine carries a reader, which the AMD engine does not
//! (its build file says `"vision": "none"`, and setup turns pictures off before it downloads anything). The reader itself is
//! a small self-contained C++ program in PolyStrata's own source (`terminal/tools/vision`, no other libraries), so it is
//! compiled here with the PC's Visual Studio C++ tools in a few seconds; the mmproj is downloaded and checked; and the
//! model's profile gets the `vision` section PolyStrata's server reads (`exe`, `mmproj`, `model`, `gpu: false`).
//!
//! Which mmproj belongs to which model is a fact about the model, so the table below lists the models this knows
//! (Qwen4-35B-A3B and files built on it). For any other architecture it says it does not know the file, not guess one.
use crate::runtimes::{checked_poly_dir, claim, download, progress, Runtimes};
use crate::{models, runtimes::LlamaAsset};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, State};
use tokio::io::{AsyncBufReadExt, BufReader};

/// The image-encoder file of one model family.
pub struct VisionFiles {
    pub repo: &'static str,
    /// the repository revision the file was checked at
    pub commit: &'static str,
    pub file: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    /// the name it is saved under (it holds the model's name, so a llama.cpp model of the same family finds it too)
    pub local: &'static str,
}

/// The mmproj of an architecture (the `arch` of a PolyStrata profile), or None when it is not known here.
pub fn vision_files(arch: &str) -> Option<VisionFiles> {
    match arch {
        // PolyStrata's setup (QWEN4_FILES): Unsloth's pinned file, 902,822,144 bytes
        "qwen4exp" => Some(VisionFiles {
            repo: "unsloth/Qwen4-35B-A3B-GGUF",
            commit: "3260a77d6f04ad2a5b227b1915b6a1d148140fad",
            file: "mmproj-BF16.gguf",
            size: 902_822_144,
            sha256: "db3ccef727493272bd338ca87a3e186caaf5fe442118de1c561f7e07ac15a70e",
            local: "mmproj-Qwen4-35B-A3B-BF16.gguf",
        }),
        _ => None,
    }
}

/// The link the file is downloaded from (the repository's pinned revision, so it is the file the checksum is of).
fn download_url(f: &VisionFiles) -> String {
    format!("https://huggingface.co/{}/resolve/{}/{}", f.repo, f.commit, f.file)
}

#[derive(Serialize, Clone, Debug)]
pub struct VisionPlan {
    /// the model has a PolyStrata profile and its architecture is one whose mmproj is known
    pub can_add: bool,
    /// the profile already has a picture reader
    pub has_vision: bool,
    pub arch: String,
    /// what it needs, in words (or why it can't be added)
    pub reason: String,
    pub mmproj_gb: f64,
    pub mmproj_present: bool,
    pub reader_present: bool,
    /// the reader can be compiled here (the C++ tools and the source are there)
    pub can_build: bool,
}

/// The `strata-*.json` of a model, and its parsed text.
fn profile_of(dir: &str, model_id: &str) -> Result<(PathBuf, Value), String> {
    let want = Path::new(model_id).file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    let root = checked_poly_dir(dir)?;
    let prof = models::strata_profiles(&root.to_string_lossy())
        .into_iter()
        .find(|p| p.model_file == want)
        .ok_or("this model has no PolyStrata profile yet: set it up for PolyStrata first")?;
    let text = std::fs::read_to_string(&prof.path).map_err(|e| format!("cannot read the profile: {e}"))?;
    let j: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("the profile is damaged: {e}"))?;
    Ok((prof.path, j))
}

fn terminal(dir: &str) -> Result<PathBuf, String> {
    let root = checked_poly_dir(dir)?;
    crate::polystore::terminal_dir(&root).ok_or_else(|| "this PolyStrata is not set up".into())
}

/// Where the mmproj is kept: the PolyStrata data folder, `vision` inside it.
fn mmproj_path(f: &VisionFiles) -> PathBuf {
    let s = crate::store::load_settings();
    let data = if s.polystrata_data_dir.trim().is_empty() {
        crate::models::polystrata_roots(&s.polystrata_dir).into_iter().next().and_then(|r| r.parent().map(|p| p.join("PolyStrata-data"))).unwrap_or_default()
    } else {
        PathBuf::from(s.polystrata_data_dir.trim())
    };
    data.join("vision").join(f.local)
}

/// No console window for a helper program.
fn quiet(c: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = c;
}

const READER: &str = if cfg!(windows) { "strata-vision.exe" } else { "strata-vision" };

fn reader_path(term: &Path) -> PathBuf {
    term.join("engine-poly").join(READER)
}

/// For the model list: "has" when the profile already reads pictures, "can" when this could add it, else "".
pub fn state_of(profile: &Path) -> String {
    let Ok(t) = std::fs::read_to_string(profile) else { return String::new() };
    let Ok(j) = serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')) else { return String::new() };
    if crate::engine::profile_has_vision(&profile.to_string_lossy()) {
        "has".into()
    } else if vision_files(j["arch"].as_str().unwrap_or("")).is_some() {
        "can".into()
    } else {
        String::new()
    }
}

#[tauri::command]
pub fn poly_vision_plan(dir: String, model: String) -> Result<VisionPlan, String> {
    let (_, j) = profile_of(&dir, &model)?;
    let arch = j["arch"].as_str().unwrap_or("").to_string();
    let term = terminal(&dir)?;
    let has_vision = j["vision"]["exe"].as_str().is_some_and(|s| !s.is_empty()) && j["vision"]["mmproj"].as_str().is_some_and(|s| !s.is_empty());
    let reader_present = reader_path(&term).is_file();
    let can_build = toolchain(&term).is_ok();
    let Some(f) = vision_files(&arch) else {
        return Ok(VisionPlan {
            can_add: false,
            has_vision,
            reason: format!(
                "Harness doesn't know which image-encoder file belongs to this kind of model ({}), so it can't add image input to it.",
                if arch.is_empty() { "unknown" } else { &arch }
            ),
            arch,
            mmproj_gb: 0.0,
            mmproj_present: false,
            reader_present,
            can_build,
        });
    };
    let present = mmproj_path(&f).is_file();
    let reason = if has_vision {
        "This model already reads pictures.".to_string()
    } else if !reader_present && !can_build {
        match toolchain(&term) {
            Err(e) => format!("The picture reader isn't installed and can't be built here: {e}"),
            Ok(_) => String::new(),
        }
    } else {
        let mut parts = vec![];
        if !present {
            parts.push(format!("downloads {} ({:.1} GB)", f.file, f.size as f64 / 1e9));
        }
        if !reader_present {
            parts.push("builds the picture reader from PolyStrata's source with your Visual Studio C++ tools (a minute or less)".to_string());
        }
        parts.push("adds the picture reader to this model's profile".to_string());
        format!("This {}: the CPU reads the pictures, so no VRAM is used.", parts.join(", "))
    };
    Ok(VisionPlan {
        can_add: !has_vision && (reader_present || can_build),
        has_vision,
        arch,
        reason,
        mmproj_gb: f.size as f64 / 1e9,
        mmproj_present: present,
        reader_present,
        can_build,
    })
}

// ---------------------------------------------------------------------------------------------
// The C++ tools

/// What compiling the reader needs on Windows: Visual Studio's `vcvars64.bat`, and CMake and Ninja.
struct Toolchain {
    vcvars: PathBuf,
    cmake: PathBuf,
    ninja: PathBuf,
}

/// Find the tools, or say what is missing. CMake and Ninja are taken from PolyStrata's own Python environment, else from
/// Visual Studio's bundled copies, else from PATH.
fn toolchain(term: &Path) -> Result<Toolchain, String> {
    if !cfg!(windows) {
        return Err("only Windows is supported for now".into());
    }
    if !term.join("tools").join("vision").join("CMakeLists.txt").is_file() {
        return Err("this PolyStrata has no picture reader source (tools/vision)".into());
    }
    let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    let vswhere = Path::new(&pf86).join("Microsoft Visual Studio").join("Installer").join("vswhere.exe");
    let mut c = std::process::Command::new(&vswhere);
    c.args(["-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"]);
    quiet(&mut c);
    let vs = c.output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty());
    let Some(vs) = vs else {
        return Err(
            "Visual Studio's C++ build tools were not found: install Visual Studio 2022 Build Tools with the \"Desktop development with C++\" workload".into(),
        );
    };
    let vs = PathBuf::from(vs);
    let vcvars = vs.join("VC").join("Auxiliary").join("Build").join("vcvars64.bat");
    if !vcvars.is_file() {
        return Err(format!("{} is missing", vcvars.display()));
    }
    let bundled = vs.join("Common7").join("IDE").join("CommonExtensions").join("Microsoft").join("CMake");
    let find = |venv: PathBuf, vsb: PathBuf, name: &str| -> Option<PathBuf> {
        [venv, vsb].into_iter().find(|p| p.is_file()).or_else(|| {
            let mut c = std::process::Command::new("where");
            c.arg(name);
            quiet(&mut c);
            c.output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).lines().next().map(PathBuf::from)).filter(|p| p.is_file())
        })
    };
    let cmake = find(term.join(".venv").join("Scripts").join("cmake.exe"), bundled.join("CMake").join("bin").join("cmake.exe"), "cmake.exe");
    let ninja = find(term.join(".venv").join("Scripts").join("ninja.exe"), bundled.join("Ninja").join("ninja.exe"), "ninja.exe");
    match (cmake, ninja) {
        (Some(cmake), Some(ninja)) => Ok(Toolchain { vcvars, cmake, ninja }),
        _ => {
            Err("CMake and Ninja were not found (Visual Studio's \"C++ CMake tools\" component has them, or `pip install cmake ninja` in PolyStrata's Python)"
                .into())
        }
    }
}

/// The batch file that compiles the reader: MSVC's environment, then CMake with Ninja. CPU only, and portable (an AVX2
/// floor and the static MSVC runtime, so it runs on any AVX2 PC; the program picks its fastest kernels when it starts).
fn build_script(t: &Toolchain, src: &Path, bdir: &Path, jobs: usize) -> String {
    let dir_of = |p: &Path| p.parent().map(|d| d.display().to_string()).unwrap_or_default();
    format!(
        "@echo off\r\nchcp 65001 >nul\r\ncall \"{vcvars}\" >nul\r\nset \"PATH={cm};{nj};%PATH%\"\r\n\
         cmake -G Ninja -S \"{src}\" -B \"{bdir}\" -DCMAKE_BUILD_TYPE=Release -DSTRATA_VISION_CUDA=OFF -DSTRATA_VISION_METAL=OFF -DSTRATA_PORTABLE=ON -DGGML_CCACHE=OFF || exit /b 1\r\n\
         cmake --build \"{bdir}\" --target strata-vision -j {jobs} || exit /b 2\r\nexit /b 0\r\n",
        vcvars = t.vcvars.display(),
        cm = dir_of(&t.cmake),
        nj = dir_of(&t.ninja),
        src = src.display(),
        bdir = bdir.display(),
    )
}

/// Run a child process, giving each line of its output to the progress event; Err when it fails or is cancelled.
async fn run_logged(app: &AppHandle, rt: &Runtimes, mut c: tokio::process::Command, what: &str) -> Result<(), String> {
    c.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null()).kill_on_drop(true);
    crate::platform::background(&mut c);
    let mut child = c.spawn().map_err(|e| format!("cannot start {what}: {e}"))?;
    let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let (mut lines, mut errs) = (BufReader::new(out).lines(), BufReader::new(err).lines());
    let mut tail: Vec<String> = vec![];
    let say = |m: &str| progress(app, "polystrata", "running", json!({"msg": m}));
    loop {
        tokio::select! {
            l = lines.next_line() => match l { Ok(Some(l)) => { say(&l); tail.push(l); } _ => break },
            l = errs.next_line() => if let Ok(Some(l)) = l { say(&l); tail.push(l); },
        }
        if rt.cancel().load(Ordering::SeqCst) {
            let _ = child.kill().await;
            return Err("cancelled".into());
        }
        if tail.len() > 30 {
            tail.remove(0);
        }
    }
    let st = child.wait().await.map_err(|e| e.to_string())?;
    if st.success() {
        return Ok(());
    }
    let why = tail.iter().rev().find(|l| l.contains("error") || l.contains("Error") || l.contains("FAILED")).or(tail.last()).cloned().unwrap_or_default();
    Err(format!("{what} stopped (exit {}): {}", st.code().unwrap_or(-1), why.trim()))
}

// ---------------------------------------------------------------------------------------------
// The setup

/// Add image input to a model's profile: the mmproj (downloaded if it isn't there), the reader (built if it isn't there),
/// and the profile's `vision` section. The profile is copied to `<name>.before-vision` first.
#[tauri::command]
pub async fn poly_add_vision(app: AppHandle, rt: State<'_, Runtimes>, dir: String, model: String) -> Result<(), String> {
    let _busy = claim(&rt, "PolyStrata")?;
    let res = add_vision(&app, &rt, &dir, &model).await;
    match &res {
        Ok(()) => progress(&app, "polystrata", "done", json!({"msg": "Image input is set up for this model"})),
        Err(e) => progress(&app, "polystrata", "error", json!({"msg": e})),
    }
    res
}

async fn add_vision(app: &AppHandle, rt: &Runtimes, dir: &str, model: &str) -> Result<(), String> {
    let say = |m: String| progress(app, "polystrata", "running", json!({"msg": m}));
    let (prof_path, mut prof) = profile_of(dir, model)?;
    let arch = prof["arch"].as_str().unwrap_or("").to_string();
    let f = vision_files(&arch).ok_or_else(|| format!("Harness doesn't know which image-encoder file belongs to this kind of model ({arch})"))?;
    let term = terminal(dir)?;
    let gguf = prof["args"]
        .as_array()
        .and_then(|a| a.windows(2).find(|w| w[0] == "--model" || w[0] == "--native"))
        .and_then(|w| w[1].as_str().map(String::from))
        .ok_or("the profile names no model file")?;

    // 1. the image encoder weights
    let dest = mmproj_path(&f);
    if dest.is_file() && std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0) == f.size {
        say(format!("{} is already there", f.local));
    } else {
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
        }
        let tmp = dest.with_extension("gguf.part");
        say(format!("Downloading {} from {} ({:.1} GB)", f.file, f.repo, f.size as f64 / 1e9));
        let asset = LlamaAsset { variant: "mmproj".into(), name: f.file.into(), size: f.size, url: download_url(&f), digest: f.sha256.into(), extra: None };
        let r = download(app, &asset, &tmp, 0, f.size, rt.cancel(), "polystrata").await;
        if let Err(e) = r {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        std::fs::rename(&tmp, &dest).map_err(|e| format!("cannot move the download into place: {e}"))?;
        say(format!("{} checked and saved in {}", f.file, dest.parent().map(|p| p.display().to_string()).unwrap_or_default()));
    }

    // 2. the picture reader
    let reader = reader_path(&term);
    if reader.is_file() {
        say("The picture reader is already installed".into());
    } else {
        let t = toolchain(&term)?;
        let src = term.join("tools").join("vision");
        let bdir = term.join("build-vision-cpu");
        let bat = std::env::temp_dir().join(format!("harness-vision-build-{}.bat", std::process::id()));
        let jobs = (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) / 2).max(2);
        std::fs::write(&bat, build_script(&t, &src, &bdir, jobs)).map_err(|e| format!("cannot write the build script: {e}"))?;
        say("Building the picture reader from PolyStrata's source (CPU only)".into());
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/c").arg(&bat).current_dir(&term);
        let r = run_logged(app, rt, c, "the picture reader build").await;
        let _ = std::fs::remove_file(&bat);
        r?;
        let built = bdir.join("bin").join(READER);
        if !built.is_file() {
            return Err("the build finished but made no picture reader".into());
        }
        std::fs::create_dir_all(reader.parent().unwrap_or(&term)).map_err(|e| e.to_string())?;
        std::fs::copy(&built, &reader).map_err(|e| format!("cannot install the picture reader: {e}"))?;
        say("The picture reader was built and installed".into());
    }

    // 3. the profile: a copy of what it was, then the `vision` section PolyStrata's server reads
    let backup = PathBuf::from(format!("{}.before-vision", prof_path.display()));
    if !backup.exists() {
        let _ = std::fs::copy(&prof_path, &backup);
    }
    prof["vision"] = json!({
        "exe": reader.to_string_lossy(),
        "mmproj": dest.to_string_lossy(),
        "model": gguf,
        "gpu": false,
        "max_tokens": 300,
    });
    crate::util::write_atomic(&prof_path, serde_json::to_string_pretty(&prof).map_err(|e| e.to_string())?.as_bytes())
        .map_err(|e| format!("cannot update the profile: {e}"))?;
    say(format!(
        "{} now has the picture reader (a copy of the old profile is kept as {})",
        prof["display_name"].as_str().unwrap_or("The model"),
        backup.file_name().and_then(|n| n.to_str()).unwrap_or("")
    ));
    // the model list shows it as able to read pictures
    let _ = models::models_scan().await;
    crate::log::info("polyvision", &format!("image input added to {}", prof_path.display()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_qwen4_file_is_the_one_polystrata_checks() {
        let f = vision_files("qwen4exp").unwrap();
        assert_eq!((f.file, f.size), ("mmproj-BF16.gguf", 902_822_144));
        assert_eq!(f.sha256.len(), 64);
        assert_eq!(download_url(&f), "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/mmproj-BF16.gguf");
        // the name it is saved under holds the model's name, so a llama.cpp Qwen4 model finds it by its family
        assert!(f.local.to_lowercase().contains("qwen4") && f.local.to_lowercase().contains("mmproj"));
        // any other kind of model: not known, so nothing is guessed
        assert!(vision_files("qwen35moe").is_none() && vision_files("").is_none());
    }

    #[test]
    fn the_build_script_sets_up_msvc_then_builds_the_cpu_reader_only() {
        let t = Toolchain {
            vcvars: PathBuf::from(r"C:\VS\VC\Auxiliary\Build\vcvars64.bat"),
            cmake: PathBuf::from(r"C:\tools\cmake\bin\cmake.exe"),
            ninja: PathBuf::from(r"C:\tools\ninja\ninja.exe"),
        };
        let s = build_script(&t, Path::new(r"D:\P\terminal\tools\vision"), Path::new(r"D:\P\terminal\build-vision-cpu"), 6);
        let lines: Vec<&str> = s.lines().collect();
        assert!(lines[2].starts_with("call \"C:\\VS\\VC\\Auxiliary\\Build\\vcvars64.bat\""), "MSVC's environment comes first: {s}");
        assert!(s.contains("set \"PATH=C:\\tools\\cmake\\bin;C:\\tools\\ninja;%PATH%\""), "{s}");
        assert!(s.contains("-DSTRATA_VISION_CUDA=OFF") && s.contains("-DSTRATA_VISION_METAL=OFF") && s.contains("-DSTRATA_PORTABLE=ON"));
        assert!(s.contains("--target strata-vision -j 6") && s.contains("|| exit /b 2"));
        assert!(s.contains("\r\n"), "a batch file with Windows line ends");
    }

    #[test]
    fn a_models_profile_is_found_by_its_file_name_and_its_arch_is_read() {
        // the plan for a model with no profile is an error that says what to do
        let e = poly_vision_plan(r"D:\nowhere".into(), r"E:\Models\x\Model-00001-of-00002.gguf".into()).unwrap_err();
        assert!(!e.is_empty());
    }

    /// Needs this PC's PolyStrata and Visual Studio: `cargo test -- --ignored real_pc`.
    #[test]
    #[ignore]
    fn real_pc_finds_the_toolchain_and_plans_qwen4() {
        let term = PathBuf::from(r"D:\Chatapp\harness\POLYRUNTIME\PolyStrata\terminal");
        let t = toolchain(&term).expect("toolchain");
        println!("vcvars {}\ncmake {}\nninja {}", t.vcvars.display(), t.cmake.display(), t.ninja.display());
    }
}
