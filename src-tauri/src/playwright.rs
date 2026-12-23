//! The Playwright MCP server (`@playwright/mcp`) as a ready-made, lazily started MCP server.
//!
//! What lives here: the config entry the Settings card writes, which browser to point it at (the system's Edge or
//! Chrome, so nothing is downloaded), and which of its tools may run without asking. The server itself is a normal
//! MCP server (see mcp.rs); nothing starts until the model asks for it with `discover_tools`.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const SUMMARY: &str = "Headless browser inspection via accessibility snapshots, scoped element screenshots, console logs, and network requests";

/// Tools that only look at (or move around) a page: no approval. Everything else follows the MCP protection setting.
const LOOKS: &[&str] = &[
    "browser_snapshot",
    "browser_take_screenshot",
    "browser_console_messages",
    "browser_network_requests",
    "browser_navigate",
    "browser_navigate_back",
    "browser_wait_for",
    "browser_resize",
    "browser_close",
];

/// The tool names a server's `tools/list` gave, as the model addresses them.
pub fn is_read_only(tool: &str) -> bool {
    LOOKS.contains(&tool)
}

/// Runs code the model wrote inside the page or the browser: it asks every time, in every run mode, and cannot be
/// allowed for the chat.
pub fn always_ask(tool: &str) -> bool {
    let t = tool.to_ascii_lowercase();
    t.contains("run_code") || t.contains("unsafe")
}

/// Where the browser's files go inside a project: snapshots, screenshots and console logs the agent can open itself.
pub const OUT_DIR: &str = ".harness/browser";

/// Run the server for a project: its files go to the project's `.harness/browser`, and the paths it reports are relative
/// to the project, so the file tools open them without asking. False (nothing changed) without a project, for another
/// server, or when mcp.json has its own output or working folder.
pub fn in_project(cfg: &mut Value, ws: &Path, app_dir: &Path) -> bool {
    let Some(args) = cfg["args"].as_array().cloned() else { return false };
    let has = |p: &str| args.iter().any(|a| a.as_str().is_some_and(|a| a.starts_with(p)));
    let own_cwd = cfg["cwd"].as_str().is_some_and(|c| Path::new(c) != app_dir);
    if cfg["command"] != "npx" || !has("@playwright/mcp") || has("--output-dir") || own_cwd || ws.as_os_str().is_empty() || !ws.is_dir() {
        return false;
    }
    let out = ws.join(".harness").join("browser");
    if crate::util::private_dir(&out).is_err() || std::fs::create_dir_all(app_dir).is_err() {
        return false;
    }
    // npx reads .npmrc and node_modules from the folder it runs in: with --prefix it uses the app's own folder, so a
    // project cannot decide which program is downloaded and run
    let mut all = vec![json!("--prefix"), json!(app_dir.to_string_lossy())];
    all.extend(args);
    all.extend([json!("--output-dir"), json!(out.to_string_lossy())]);
    cfg["args"] = json!(all);
    cfg["cwd"] = json!(ws.to_string_lossy());
    true
}

/// A file the model gave only a name goes to the browser folder too, not among the project's files. One given with a
/// folder stays where it was asked for.
pub fn file_beside_the_others(args: &mut Value) {
    if let Some(f) = args["filename"].as_str().map(|f| f.strip_prefix("./").unwrap_or(f).to_string()) {
        if !f.is_empty() && !f.contains(['/', '\\', ':']) && f != ".." {
            args["filename"] = json!(format!("{OUT_DIR}/{f}"));
        }
    }
}

/// The page logged new errors during this call: Playwright only gives their number and a file outside the workspace, so
/// name the tools that read them. Failed requests are logged by the browser, not by a script's own error listeners.
pub fn console_hint(text: &str) -> Option<String> {
    let errors = text.lines().find_map(|l| l.trim().strip_prefix("- Console: ")?.split(' ').next()?.parse::<u32>().ok())?;
    let new = text.lines().any(|l| l.trim().starts_with("- New console entries:"));
    (errors > 0 && new).then(|| {
        let file = if text.contains(OUT_DIR) || text.contains(".harness\\browser") { "read_file also opens the log file named above." } else { "Do not look for the log file: it is not in your workspace." };
        format!("[Harness: the page logged new console messages, and it has errors. Before you try again, read them with browser_console_messages {{\"level\":\"error\"}}; browser_network_requests shows failed requests. {file} A missing favicon.ico is harmless.]")
    })
}

/// Run by the server for every page: the browser keeps no copies, so a page always shows the files as they are now. Only
/// Chromium browsers have this switch; in others the page works as before.
const CACHE_OFF_JS: &str = "export default async ({ page }) => {
  try {
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Network.enable');
    await cdp.send('Network.setCacheDisabled', { cacheDisabled: true });
  } catch {}
};
";

/// Turn the browser cache off for a server that is `@playwright/mcp`. Done when it starts and not in mcp.json, so entries
/// saved earlier get it too. Without the file the server starts as before.
pub fn cache_off(args: &mut Vec<String>, dir: &Path) {
    if !args.iter().any(|a| a.starts_with("@playwright/mcp")) {
        return;
    }
    let file = dir.join("cache-off.mjs");
    if std::fs::create_dir_all(dir).is_ok() && std::fs::write(&file, CACHE_OFF_JS).is_ok() {
        args.push("--init-page".into());
        args.push(file.to_string_lossy().into_owned());
    }
}

/// How to point `@playwright/mcp` at an installed browser.
#[derive(Debug, PartialEq, Clone)]
pub enum Browser {
    /// `--browser msedge` / `--browser chrome`: Playwright finds the installed channel itself
    Channel(&'static str),
    /// `--executable-path`: a Chromium build the channels do not name
    Exe(PathBuf),
}

impl Browser {
    pub fn args(&self) -> Vec<String> {
        match self {
            Browser::Channel(c) => vec!["--browser".into(), (*c).into()],
            Browser::Exe(p) => vec!["--executable-path".into(), p.to_string_lossy().into_owned()],
        }
    }
}

fn first_file(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| p.is_file())
}

fn on_path(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
}

/// Edge first (always there on Windows 10/11), then Chrome, then a Chromium the system has.
pub fn detect_browser() -> Option<Browser> {
    if cfg!(windows) {
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let under = |k: &str, rel: &str| var(k).map(|b| b.join(rel)).into_iter().collect::<Vec<_>>();
        let edge: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles"].iter().flat_map(|k| under(k, "Microsoft/Edge/Application/msedge.exe")).collect();
        let chrome: Vec<PathBuf> =
            ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"].iter().flat_map(|k| under(k, "Google/Chrome/Application/chrome.exe")).collect();
        if first_file(&edge) {
            return Some(Browser::Channel("msedge"));
        }
        if first_file(&chrome) {
            return Some(Browser::Channel("chrome"));
        }
        return None;
    }
    if cfg!(target_os = "macos") {
        let app = |p: &str| Path::new(p).is_file();
        if app("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge") {
            return Some(Browser::Channel("msedge"));
        }
        if app("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") {
            return Some(Browser::Channel("chrome"));
        }
        return None;
    }
    if on_path(&["microsoft-edge", "microsoft-edge-stable"]).is_some() {
        return Some(Browser::Channel("msedge"));
    }
    if on_path(&["google-chrome", "google-chrome-stable"]).is_some() {
        return Some(Browser::Channel("chrome"));
    }
    on_path(&["chromium", "chromium-browser"]).map(Browser::Exe)
}

/// The mcp.json entry for the Settings card. No `--allowed-origins`: localhost pages and the web both open.
pub fn preset(headless: bool, isolated: bool, browser: Option<&Browser>, work_dir: &Path) -> Value {
    let mut args: Vec<String> = vec!["-y".into(), "@playwright/mcp@latest".into()];
    if headless {
        args.push("--headless".into());
    }
    if isolated {
        args.push("--isolated".into());
    }
    if let Some(b) = browser {
        args.extend(b.args());
    }
    json!({
        "command": "npx",
        "args": args,
        "cwd": work_dir.to_string_lossy(),
        "lazy": true,
        "idleMinutes": 10,
        "summary": SUMMARY,
    })
}

/// The server saves a copy of every snapshot and screenshot it takes in `.playwright-mcp` under its working folder.
/// Remove the ones older than `days` (at start), so they do not pile up.
pub fn sweep_output(days: u64, projects: &[PathBuf]) {
    for p in projects {
        sweep_files(&p.join(".harness").join("browser"), days * 86_400);
    }
    sweep_files(&crate::store::data_dir().join("browser").join(".playwright-mcp"), days * 86_400);
}

fn sweep_files(dir: &Path, max_age_secs: u64) {
    let limit = std::time::Duration::from_secs(max_age_secs);
    let Ok(files) = std::fs::read_dir(dir) else { return };
    // not .gitignore and .ignore
    for f in files.flatten().filter(|f| !f.file_name().to_string_lossy().starts_with('.')) {
        let old = f.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age > limit);
        if old {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

#[tauri::command]
pub fn playwright_preset(headless: bool, isolated: bool) -> Value {
    let dir = crate::store::data_dir().join("browser");
    let _ = std::fs::create_dir_all(&dir);
    let b = detect_browser();
    let mut v = preset(headless, isolated, b.as_ref(), &dir);
    v["detected"] = json!(match &b {
        Some(Browser::Channel(c)) => c.to_string(),
        Some(Browser::Exe(p)) => p.to_string_lossy().into_owned(),
        None => String::new(),
    });
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unsafe_tool_always_asks_and_looking_tools_do_not() {
        assert!(always_ask("browser_run_code_unsafe"));
        assert!(always_ask("browser_run_code"));
        assert!(!always_ask("browser_click"));
        assert!(is_read_only("browser_snapshot") && is_read_only("browser_take_screenshot"));
        assert!(!is_read_only("browser_click") && !is_read_only("browser_evaluate") && !is_read_only("browser_run_code_unsafe"));
        // nothing that asks every time is also on the quiet list
        assert!(LOOKS.iter().all(|t| !always_ask(t)));
    }

    #[test]
    fn new_console_errors_name_the_tool_that_reads_them() {
        let page = |n: u32, events: &str| format!("### Page\n- Page URL: http://x/\n- Console: {n} errors, 0 warnings\n{events}");
        let new = "### Events\n- New console entries: .playwright-mcp\\console-1.log#L2-L3";
        assert!(console_hint(&page(3, new)).unwrap().contains("browser_console_messages"));
        assert_eq!(console_hint(&page(3, "")), None, "nothing new in this call");
        assert_eq!(console_hint(&page(0, new)), None);
        assert_eq!(console_hint("### Result\n5"), None);
    }

    #[test]
    fn in_a_project_the_files_go_to_its_harness_folder() {
        let base = std::env::temp_dir().join(format!("harness pw project {}", std::process::id()));
        let (ws, app) = (base.join("my app"), base.join("data"));
        std::fs::create_dir_all(&ws).unwrap();
        let mut cfg = preset(true, true, None, &app);
        assert!(in_project(&mut cfg, &ws, &app));
        let args: Vec<&str> = cfg["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
        assert_eq!(args[..2], ["--prefix", app.to_str().unwrap()], "npx must not take its settings from the project");
        assert_eq!(args[args.len() - 1], ws.join(".harness").join("browser").to_str().unwrap());
        assert_eq!(cfg["cwd"], ws.to_str().unwrap());
        assert!(ws.join(".harness/browser/.gitignore").is_file());
        assert!(!in_project(&mut cfg, &ws, &app), "only once");
        assert!(!in_project(&mut preset(true, true, None, &app), Path::new(""), &app));
        assert!(!in_project(&mut preset(true, true, None, Path::new("D:/mine")), &ws, &app), "a folder set by hand stays");
        assert!(!in_project(&mut json!({"command": "npx", "args": ["other"]}), &ws, &app));
        let named = |f: &str| {
            let mut a = json!({ "filename": f });
            file_beside_the_others(&mut a);
            a["filename"].as_str().unwrap().to_string()
        };
        assert_eq!(named("shot.png"), ".harness/browser/shot.png");
        assert_eq!(named("./shot.png"), ".harness/browser/shot.png");
        assert_eq!(named("docs/shot.png"), "docs/shot.png");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn only_playwright_gets_the_cache_switch() {
        let dir = std::env::temp_dir().join(format!("harness-pw-cache-{}", std::process::id()));
        let mut other = vec!["-y".to_string(), "some-server".to_string()];
        cache_off(&mut other, &dir);
        assert!(other.len() == 2 && !dir.exists());
        let mut pw = vec!["-y".to_string(), "@playwright/mcp@latest".to_string()];
        cache_off(&mut pw, &dir);
        assert_eq!(pw[2], "--init-page");
        assert!(std::fs::read_to_string(&pw[3]).unwrap().contains("setCacheDisabled"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_saved_copies_are_swept_and_fresh_ones_stay() {
        let dir = std::env::temp_dir().join(format!("harness-pw-out-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("page.png"), b"x").unwrap();
        sweep_files(&dir, 7 * 86_400);
        assert!(dir.join("page.png").exists());
        std::thread::sleep(std::time::Duration::from_millis(1100));
        sweep_files(&dir, 1);
        assert!(!dir.join("page.png").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_preset_is_lazy_headless_and_isolated_by_default() {
        let dir = Path::new("D:/data/browser");
        let v = preset(true, true, Some(&Browser::Channel("msedge")), dir);
        let args: Vec<&str> = v["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
        assert_eq!(args, ["-y", "@playwright/mcp@latest", "--headless", "--isolated", "--browser", "msedge"]);
        assert_eq!(v["command"], "npx");
        assert_eq!(v["lazy"], true);
        assert_eq!(v["idleMinutes"], 10);
        assert!(!args.iter().any(|a| a.contains("allowed-origins")));
        let headed = preset(false, false, None, dir);
        assert_eq!(headed["args"], json!(["-y", "@playwright/mcp@latest"]));
        let exe = preset(true, true, Some(&Browser::Exe("/usr/bin/chromium".into())), dir);
        assert!(exe["args"].as_array().unwrap().iter().any(|a| a == "--executable-path"));
    }
}
