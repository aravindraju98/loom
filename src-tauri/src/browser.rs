//! Looking at a web page the way a person does, from the command line: the Edge, Chrome or Chromium that is already on
//! the computer is started headless (no window, a throwaway profile), loads the page, waits for its scripts, and ends.
//! No Node, no server, nothing to install. One run gives a screenshot; a second, alongside it, gives the page's text
//! after its scripts ran; the console messages come from the browser's own log.
//!
//! The `screenshot` tool (tools.rs) is built on this, and the picture reaches the model like any image the tool
//! returns (shots.rs).
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;
use std::time::Duration;

pub const DEFAULT_WIDTH: u32 = 1280;
pub const DEFAULT_HEIGHT: u32 = 800;
pub const DEFAULT_WAIT_MS: u64 = 1000;
const MAX_WAIT_MS: u64 = 10_000;
/// Most console lines and most characters of each that go back to the model.
const MAX_CONSOLE: usize = 20;
const MAX_LINE: usize = 300;
/// The most of the page's HTML read from the browser.
const MAX_DOM: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleLine {
    pub text: String,
    pub source: String,
    pub line: u32,
}

pub struct Look {
    pub png: Vec<u8>,
    pub title: String,
    pub text: String,
    pub console: Vec<ConsoleLine>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Opts {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub wait_ms: u64,
}

impl Opts {
    /// Sizes and wait from a tool call's arguments, kept in a sensible range.
    pub fn from_args(url: String, args: &Value) -> Opts {
        let n = |k: &str| args.get(k).and_then(|v| v.as_u64());
        Opts {
            url,
            width: n("width").unwrap_or(DEFAULT_WIDTH as u64).clamp(200, 3000) as u32,
            height: n("height").unwrap_or(DEFAULT_HEIGHT as u64).clamp(200, 4000) as u32,
            wait_ms: n("wait_ms").unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS),
        }
    }
}

/// The browser to use: `HARNESS_BROWSER` (a path) if set, else the first Edge, Chrome or Chromium found.
pub fn find() -> Option<PathBuf> {
    find_with(std::env::var("HARNESS_BROWSER").ok().as_deref())
}

pub fn find_with(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = override_path.map(str::trim).filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let first = |c: Vec<PathBuf>| c.into_iter().find(|p| p.is_file());
    if cfg!(windows) {
        let under = |k: &str, rel: &str| std::env::var_os(k).map(|b| PathBuf::from(b).join(rel));
        let edge = ["ProgramFiles(x86)", "ProgramFiles"].iter().filter_map(|k| under(k, "Microsoft/Edge/Application/msedge.exe")).collect();
        let chrome = ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"].iter().filter_map(|k| under(k, "Google/Chrome/Application/chrome.exe")).collect();
        return first(edge).or_else(|| first(chrome));
    }
    if cfg!(target_os = "macos") {
        return first(
            [
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/Applications/Chromium.app/Contents/MacOS/Chromium",
            ]
            .iter()
            .map(PathBuf::from)
            .collect(),
        );
    }
    let path = std::env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    ["microsoft-edge", "microsoft-edge-stable", "google-chrome", "google-chrome-stable", "chromium", "chromium-browser"]
        .iter()
        .find_map(|n| dirs.iter().map(|d| d.join(n)).find(|p| p.is_file()))
}

pub const NO_BROWSER: &str = "No Edge, Chrome or Chromium was found on this computer. Install one, or set the HARNESS_BROWSER environment variable to the browser's executable, then try again. Until then, check the page another way (read its files, run its tests).";

/// The address to open: an http(s) address (`localhost:3000` is taken as http), or a file of the workspace (an .html page).
/// Other kinds of address (file:, chrome:, javascript:, data:) are refused.
pub fn page_url(arg: &str, resolve: &dyn Fn(&str) -> Result<PathBuf, String>) -> Result<String, String> {
    let a = arg.trim();
    if a.is_empty() {
        return Err("give the page's address (for example http://localhost:5173) or the path of an .html file in the workspace".into());
    }
    let lower = a.to_ascii_lowercase();
    let local_host = ["localhost", "127.0.0.1", "[::1]", "0.0.0.0"]
        .iter()
        .any(|h| lower.starts_with(h) && lower[h.len()..].starts_with([':', '/', '?', '#']) || lower == *h);
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return reqwest::Url::parse(a).map(|u| u.to_string()).map_err(|e| format!("'{a}' is not a valid address: {e}"));
    }
    if local_host {
        return reqwest::Url::parse(&format!("http://{a}")).map(|u| u.to_string()).map_err(|e| format!("'{a}' is not a valid address: {e}"));
    }
    if let Some((scheme, _)) = a.split_once(':').filter(|(s, _)| s.len() > 1 && s.chars().all(|c| c.is_ascii_alphabetic())) {
        return Err(format!("'{scheme}:' addresses are not opened. Use http(s)://... or the path of an .html file in the workspace."));
    }
    let p = resolve(a)?;
    if !p.is_file() {
        return Err(format!("'{a}' is not a file in the workspace"));
    }
    reqwest::Url::from_file_path(&p).map(|u| u.to_string()).map_err(|_| format!("could not make an address of '{a}'"))
}

static CONSOLE_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#":CONSOLE:\d+\] "(.*)", source: (\S+) \((\d+)\)\s*$"#).unwrap());

/// What the page wrote to the console, from the browser's log (`--enable-logging=stderr`). The log does not say whether a
/// line was an error, a warning or plain output, so none is labelled. The browser's own extensions are left out.
pub fn parse_console(log: &str) -> Vec<ConsoleLine> {
    log.lines()
        .filter_map(|l| CONSOLE_LINE.captures(l))
        .filter(|c| !["chrome-extension://", "devtools://", "chrome://", "edge://"].iter().any(|p| c[2].starts_with(p)))
        .map(|c| ConsoleLine { text: c[1].chars().take(MAX_LINE).collect(), source: c[2].to_string(), line: c[3].parse().unwrap_or(0) })
        .take(MAX_CONSOLE)
        .collect()
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn common_args(profile: &Path, o: &Opts) -> Vec<String> {
    vec![
        "--headless=new".into(),
        "--disable-gpu".into(),
        "--hide-scrollbars".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-extensions".into(),
        "--disable-background-networking".into(),
        format!("--user-data-dir={}", profile.display()),
        "--enable-logging=stderr".into(),
        "--v=0".into(),
        // pages run on a fast clock for this long: timers, transitions and loading settle before the picture is taken
        format!("--virtual-time-budget={}", o.wait_ms.max(200)),
        format!("--window-size={},{}", o.width, o.height),
    ]
}

/// Run the browser once; its stdout and stderr. A run that overstays its time is ended with everything it started.
async fn run_once(exe: &Path, args: Vec<String>, limit: Duration) -> Result<(Vec<u8>, String), String> {
    let mut cmd = tokio::process::Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    crate::platform::background(&mut cmd);
    let child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", exe.display()))?;
    let pid = child.id().unwrap_or(0);
    let out = tokio::time::timeout(limit, child.wait_with_output()).await;
    // headless Chromium starts helper processes: end them all, finished or not
    crate::platform::kill_tree(pid);
    match out {
        Ok(Ok(o)) => Ok((o.stdout, String::from_utf8_lossy(&o.stderr).into_owned())),
        Ok(Err(e)) => Err(format!("the browser failed: {e}")),
        Err(_) => Err(format!("the page did not finish loading in {} s", limit.as_secs())),
    }
}

/// Open the page and look at it: screenshot, text and console, from two browser runs at the same time.
pub async fn look(exe: &Path, o: &Opts) -> Result<Look, String> {
    let work = std::env::temp_dir().join(format!("harness-look-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
    let (p1, p2, png_path) = (work.join("p1"), work.join("p2"), work.join("page.png"));
    std::fs::create_dir_all(&work).map_err(|e| format!("could not make a work folder: {e}"))?;
    let limit = Duration::from_millis(o.wait_ms) + Duration::from_secs(25);

    let mut shot_args = common_args(&p1, o);
    shot_args.push(format!("--screenshot={}", png_path.display()));
    shot_args.push(o.url.clone());
    let mut dom_args = common_args(&p2, o);
    dom_args.push("--dump-dom".into());
    dom_args.push(o.url.clone());

    let (shot, dom) = tokio::join!(run_once(exe, shot_args, limit), run_once(exe, dom_args, limit));
    let result = (|| {
        let (_, log) = shot?;
        let png = std::fs::read(&png_path).map_err(|_| {
            let tail: String = log.lines().rev().take(3).collect::<Vec<_>>().join(" | ");
            format!("the browser made no screenshot. Is the address right and the server running? ({})", tail.chars().take(300).collect::<String>())
        })?;
        let html = dom.map(|(out, _)| String::from_utf8_lossy(&out[..out.len().min(MAX_DOM)]).into_owned()).unwrap_or_default();
        let base = reqwest::Url::parse(&o.url).unwrap_or_else(|_| reqwest::Url::parse("http://localhost/").unwrap());
        let (title, text) = if html.is_empty() { (String::new(), String::new()) } else { crate::web::html_to_text(&html, &base) };
        Ok(Look { png, title, text, console: parse_console(&log) })
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// The tool result's text. With a model that reads pictures the page text is a short note beside the picture; without
/// one the text is all it gets, so it is longer.
pub fn describe(o: &Opts, l: &Look, picture: &str) -> String {
    let cap = if picture.is_empty() { 3000 } else { 800 };
    let mut s = format!("Opened {} at {}x{} (waited {} ms).", o.url, o.width, o.height, o.wait_ms);
    if !l.title.is_empty() {
        s.push_str(&format!(" Title: \"{}\".", l.title));
    }
    if !picture.is_empty() {
        s.push('\n');
        s.push_str(picture);
    }
    if l.console.is_empty() {
        s.push_str("\nConsole: nothing was logged.");
    } else {
        s.push_str(&format!("\nConsole ({}; the browser does not say which are errors):", l.console.len()));
        for c in &l.console {
            let file = c.source.rsplit('/').next().unwrap_or(&c.source);
            s.push_str(&format!("\n  - {} ({file}:{})", c.text, c.line));
        }
    }
    let text = l.text.trim();
    if text.is_empty() {
        s.push_str("\nThe page has no visible text.");
    } else {
        let cut: String = text.chars().take(cap).collect();
        s.push_str(&format!("\nPage text{}:\n{cut}", if text.chars().count() > cap { " (start)" } else { "" }));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no_files(_: &str) -> Result<PathBuf, String> {
        Err("outside".into())
    }

    #[test]
    fn addresses_are_http_localhost_or_a_workspace_page_and_nothing_else() {
        assert_eq!(page_url("http://localhost:5173/", &no_files).unwrap(), "http://localhost:5173/");
        assert_eq!(page_url("localhost:3000", &no_files).unwrap(), "http://localhost:3000/");
        assert_eq!(page_url(" 127.0.0.1:8080/app?x=1 ", &no_files).unwrap(), "http://127.0.0.1:8080/app?x=1");
        assert_eq!(page_url("https://example.com/a", &no_files).unwrap(), "https://example.com/a");
        for bad in ["", "file:///C:/Windows/win.ini", "chrome://settings", "javascript:alert(1)", "data:text/html,hi", "devtools://x", "C:\\Windows\\win.ini"] {
            assert!(page_url(bad, &no_files).is_err(), "{bad:?} must be refused");
        }
        // "localhost" must be the host, not the start of another name
        assert!(page_url("localhostile.example/x", &no_files).is_err());
        // a path is resolved by the workspace; only a real file counts
        let dir = std::env::temp_dir().join(format!("harness-url-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<p>x</p>").unwrap();
        let d = dir.clone();
        let inside = move |p: &str| Ok(d.join(p));
        let u = page_url("index.html", &inside).unwrap();
        assert!(u.starts_with("file:///") && u.ends_with("/index.html"), "{u}");
        assert!(page_url("missing.html", &inside).unwrap_err().contains("not a file"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sizes_and_wait_stay_in_range() {
        let d = Opts::from_args("u".into(), &json!({}));
        assert_eq!((d.width, d.height, d.wait_ms), (DEFAULT_WIDTH, DEFAULT_HEIGHT, DEFAULT_WAIT_MS));
        let big = Opts::from_args("u".into(), &json!({"width": 99999, "height": 5, "wait_ms": 10_000_000}));
        assert_eq!((big.width, big.height, big.wait_ms), (3000, 200, MAX_WAIT_MS));
        let phone = Opts::from_args("u".into(), &json!({"width": 390, "height": 844}));
        assert_eq!((phone.width, phone.height), (390, 844));
    }

    #[test]
    fn console_lines_come_from_the_log_without_the_browsers_own_noise() {
        let log = r#"[1:2:0101/000000.000:INFO:CONSOLE:4] "boom from the page", source: file:///C:/x/page.html (4)
[1:2:0101/000000.001:INFO:CONSOLE:0] "Failed to load resource: the server responded with a status of 404 (Not Found)", source: http://localhost:5173/nope.js (0)
[1:2:0101/000000.002:INFO:CONSOLE:6821] "[ProtocolLaunch] handler constructed", source: chrome-extension://abc/background.js (6821)
[1:2:0101/000000.003:ERROR:something_else.cc(1)] not a console line
"#;
        let c = parse_console(log);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], ConsoleLine { text: "boom from the page".into(), source: "file:///C:/x/page.html".into(), line: 4 });
        assert!(c[1].text.starts_with("Failed to load resource"));
        // a flood is cut, and a long line too
        let many: String =
            (0..60).map(|i| format!("[1:2:0:INFO:CONSOLE:1] \"{}\", source: http://a/b.js (1)\n", "x".repeat(if i == 0 { 900 } else { 5 }))).collect();
        let c = parse_console(&many);
        assert_eq!(c.len(), MAX_CONSOLE);
        assert_eq!(c[0].text.len(), MAX_LINE);
    }

    #[test]
    fn the_description_shows_console_and_text_and_is_longer_without_a_picture() {
        let long = "word ".repeat(1500);
        let l = Look {
            png: vec![],
            title: "Home".into(),
            text: long.clone(),
            console: vec![ConsoleLine { text: "oops".into(), source: "http://h/app.js".into(), line: 9 }],
        };
        let o = Opts::from_args("http://localhost:3000/".into(), &json!({"width": 390, "height": 844}));
        let with = describe(&o, &l, "[the picture follows]");
        assert!(
            with.contains("at 390x844") && with.contains("Title: \"Home\"") && with.contains("[the picture follows]") && with.contains("oops (app.js:9)"),
            "{with}"
        );
        let without = describe(&o, &l, "");
        assert!(without.len() > with.len() + 1500, "no picture: the text is what it gets ({} vs {})", without.len(), with.len());
        assert!(without.contains("Page text (start)"));
        let quiet = describe(&o, &Look { png: vec![], title: String::new(), text: String::new(), console: vec![] }, "");
        assert!(quiet.contains("nothing was logged") && quiet.contains("no visible text"), "{quiet}");
    }

    #[test]
    fn an_override_must_exist() {
        assert!(find_with(Some("Z:/nope/browser.exe")).is_none());
        let me = std::env::current_exe().unwrap();
        assert_eq!(find_with(Some(me.to_str().unwrap())), Some(me));
    }

    /// Runs the real browser when there is one (skipped on a machine without): a page whose text arrives by timer, and
    /// which logs to the console, is seen after its scripts ran.
    #[tokio::test]
    async fn a_real_browser_sees_the_page_after_its_scripts_ran() {
        let Some(exe) = find() else { return };
        let dir = std::env::temp_dir().join(format!("harness-look-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("page.html");
        std::fs::write(
            &page,
            "<!doctype html><title>Look test</title><body style='background:#246'><h1>Hello page</h1><p id=late></p><script>console.log('hello from the page');setTimeout(()=>{document.getElementById('late').textContent='Rendered by a timer'},500)</script>",
        )
        .unwrap();
        let url = reqwest::Url::from_file_path(&page).unwrap().to_string();
        let o = Opts { url, width: 600, height: 400, wait_ms: 2000 };
        let l = look(&exe, &o).await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(&l.png[..4], b"\x89PNG", "a PNG came back");
        assert_eq!(l.title, "Look test");
        assert!(l.text.contains("Hello page") && l.text.contains("Rendered by a timer"), "{:?}", l.text);
        assert!(l.console.iter().any(|c| c.text == "hello from the page"), "{:?}", l.console);
        // the width asked for is the picture's width
        let w = u32::from_be_bytes([l.png[16], l.png[17], l.png[18], l.png[19]]);
        assert_eq!(w, 600);
        // an address nothing answers on returns (the browser's error page) instead of hanging
        let t = std::time::Instant::now();
        let _ = look(&exe, &Opts { url: "http://127.0.0.1:9/".into(), width: 400, height: 300, wait_ms: 300 }).await;
        assert!(t.elapsed() < Duration::from_secs(25));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
