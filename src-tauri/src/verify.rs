//! Checking its own work: before the agent says "done" after changing files, run the project's own check
//! (type-check, tests, compile) and give the model the result, so a broken change is fixed in the same run
//! instead of reaching the user.
//!
//! The harness picks the check; the agent runs it as an ordinary `run_shell` step, so it shows in the chat, follows
//! the user's approval and sandbox settings, and the model reads its output like any other command's. At most
//! [`MAX_CHECKS`] times a run, and only when something changed since the last check, so a failing check that the model
//! cannot fix does not loop.
//!
//! What counts as "the project's check" is kept simple and fast: a type-check or compile in preference to a test
//! suite that may take minutes, a project's own test command where it has one, a syntax check where nothing else
//! exists. `.harness/check` in the folder overrides it: its first line is the command ("off" disables checking).
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// Checks per run.
pub const MAX_CHECKS: u32 = 2;

/// A command to run, why it was picked, and how long it may take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub command: String,
    pub why: String,
    pub timeout_secs: u64,
}

/// What a run has done so far, for deciding when to check.
#[derive(Default)]
pub struct State {
    /// files changed since the last check (paths as the tools reported them)
    pub changed: BTreeSet<String>,
    /// index in the message list of the latest change
    pub last_change: usize,
    /// checks run so far
    pub runs: u32,
}

impl State {
    /// A tool changed a file.
    pub fn changed(&mut self, path: &str, msg_index: usize) {
        self.changed.insert(path.to_string());
        self.last_change = msg_index;
    }
}

fn ext(p: &str) -> String {
    Path::new(p).extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase()
}

fn read(ws: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(ws.join(rel)).ok()
}

fn exists(ws: &Path, rel: &str) -> bool {
    ws.join(rel).exists()
}

/// A path relative to the workspace, with `/` (as given when it already is).
fn rel(ws: &Path, p: &str) -> String {
    let n = p.replace('\\', "/");
    let w = ws.to_string_lossy().replace('\\', "/");
    let w = w.trim_end_matches('/');
    match n.get(..w.len()) {
        Some(head) if head.eq_ignore_ascii_case(w) && n[w.len()..].starts_with('/') => n[w.len() + 1..].to_string(),
        _ => n,
    }
}

/// Quote a file name for the shell (single quotes work in PowerShell and in sh); None when it has a quote in it.
fn quote(p: &str) -> Option<String> {
    (!p.contains('\'')).then(|| format!("'{p}'"))
}

/// package.json scripts, by name.
fn scripts(ws: &Path) -> Vec<(String, String)> {
    let Some(t) = read(ws, "package.json") else { return vec![] };
    let Ok(v) = serde_json::from_str::<Value>(&t) else { return vec![] };
    v["scripts"].as_object().map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect()).unwrap_or_default()
}

/// `npm test`'s placeholder in a project that has no tests.
fn is_placeholder_test(cmd: &str) -> bool {
    cmd.contains("no test specified") || cmd.trim().is_empty()
}

fn js(ws: &Path, changed: &[String]) -> Option<Plan> {
    if !exists(ws, "package.json") {
        return None;
    }
    let sc = scripts(ws);
    let has = |n: &str| sc.iter().any(|(k, _)| k == n);
    let ts_changed = changed.iter().any(|p| matches!(ext(p).as_str(), "ts" | "tsx" | "mts" | "cts" | "vue" | "svelte"));
    for name in ["typecheck", "type-check", "check:types", "tsc"] {
        if has(name) && ts_changed {
            return Some(Plan { command: format!("npm run {name}"), why: format!("the project's `{name}` script"), timeout_secs: 180 });
        }
    }
    if ts_changed && exists(ws, "tsconfig.json") && (exists(ws, "node_modules/.bin/tsc") || exists(ws, "node_modules/.bin/tsc.cmd")) {
        return Some(Plan { command: "npx --no-install tsc --noEmit".into(), why: "a TypeScript project".into(), timeout_secs: 180 });
    }
    if let Some((_, t)) = sc.iter().find(|(k, _)| k == "test") {
        if !is_placeholder_test(t) {
            return Some(Plan { command: "npm test".into(), why: "the project's `test` script".into(), timeout_secs: 180 });
        }
    }
    // plain JavaScript and nothing else to run: at least that the files parse
    let files: Vec<String> = changed.iter().filter(|p| matches!(ext(p).as_str(), "js" | "mjs" | "cjs")).filter_map(|p| quote(p)).collect();
    if !files.is_empty() && files.len() <= 8 {
        let cmd = files.iter().map(|f| format!("node --check {f}")).collect::<Vec<_>>().join("; ");
        return Some(Plan { command: cmd, why: "no test or type-check here: the changed files must at least parse".into(), timeout_secs: 60 });
    }
    None
}

fn rust(ws: &Path) -> Option<Plan> {
    exists(ws, "Cargo.toml").then(|| Plan { command: "cargo check --quiet".into(), why: "a Rust project".into(), timeout_secs: 240 })
}

fn python(ws: &Path, changed: &[String]) -> Option<Plan> {
    let pytest = exists(ws, "pytest.ini")
        || exists(ws, "conftest.py")
        || exists(ws, "tox.ini")
        || read(ws, "pyproject.toml").is_some_and(|t| t.contains("[tool.pytest"))
        || read(ws, "setup.cfg").is_some_and(|t| t.contains("[tool:pytest"));
    if pytest {
        return Some(Plan { command: "python -m pytest -x -q".into(), why: "this project is set up for pytest".into(), timeout_secs: 180 });
    }
    let has_tests = exists(ws, "tests") || std::fs::read_dir(ws).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with("test_"));
    if has_tests {
        return Some(Plan { command: "python -m unittest discover -q".into(), why: "this project has tests".into(), timeout_secs: 180 });
    }
    let files: Vec<String> = changed.iter().filter(|p| ext(p) == "py").filter_map(|p| quote(p)).collect();
    if !files.is_empty() && files.len() <= 8 {
        return Some(Plan {
            command: format!("python -m py_compile {}", files.join(" ")),
            why: "no tests here: the changed files must at least compile".into(),
            timeout_secs: 60,
        });
    }
    None
}

fn go(ws: &Path) -> Option<Plan> {
    exists(ws, "go.mod").then(|| Plan { command: "go build ./...".into(), why: "a Go project".into(), timeout_secs: 180 })
}

/// The check for a folder after these files changed (`changed` may be absolute or relative paths), or None when there
/// is nothing worth running (only documents changed, or no way to check this kind of project).
pub fn plan(ws: &Path, changed: &[String]) -> Option<Plan> {
    let changed: Vec<String> = changed.iter().map(|p| rel(ws, p)).filter(|p| !p.starts_with(".harness/")).collect();
    if changed.is_empty() {
        return None;
    }
    if let Some(t) = read(ws, ".harness/check") {
        let first = t.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'));
        return match first {
            Some(c) if c.eq_ignore_ascii_case("off") => None,
            Some(c) => Some(Plan { command: c.to_string(), why: "this folder's .harness/check".into(), timeout_secs: 300 }),
            None => None,
        };
    }
    let any = |exts: &[&str]| changed.iter().any(|p| exts.contains(&ext(p).as_str()));
    if any(&["rs"]) || changed.iter().any(|p| p.ends_with("Cargo.toml")) {
        if let Some(p) = rust(ws) {
            return Some(p);
        }
    }
    if any(&["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "svelte"]) {
        if let Some(p) = js(ws, &changed) {
            return Some(p);
        }
    }
    if any(&["py"]) {
        if let Some(p) = python(ws, &changed) {
            return Some(p);
        }
    }
    if any(&["go"]) {
        if let Some(p) = go(ws) {
            return Some(p);
        }
    }
    None
}

/// Does a shell command look like the model checking its own work (a test, type-check, compile or lint)?
pub fn looks_like_a_check(cmd: &str) -> bool {
    let c = cmd.to_lowercase();
    const WORDS: &[&str] = &[
        " test",
        "pytest",
        "unittest",
        "tsc",
        "typecheck",
        "type-check",
        "cargo check",
        "cargo test",
        "cargo build",
        "cargo clippy",
        "go build",
        "go vet",
        "go test",
        "npm run build",
        "npm run check",
        "npm run lint",
        "mypy",
        "py_compile",
        "node --check",
        "eslint",
        "vitest",
        "jest",
        "make check",
        "make test",
    ];
    WORDS.iter().any(|w| c.contains(w)) || c.starts_with("test") || c.starts_with("pytest")
}

/// Did the model already run a check after its last change? Then the harness does not run another one.
pub fn already_checked(msgs: &[Value], from: usize) -> bool {
    msgs.iter().skip(from).any(|m| {
        m["tool_calls"].as_array().into_iter().flatten().any(|tc| {
            tc["function"]["name"] == "run_shell"
                && serde_json::from_str::<Value>(tc["function"]["arguments"].as_str().unwrap_or(""))
                    .is_ok_and(|a| a["command"].as_str().is_some_and(looks_like_a_check))
        })
    })
}

/// The check to run now, if one is due: something changed since the last check, the model has not checked itself, the run
/// has checks left, and the folder has something to run. Marks the changes as checked.
pub fn next(ws: &Path, st: &mut State, msgs: &[Value], enabled: bool) -> Option<Plan> {
    if !enabled || st.runs >= MAX_CHECKS || st.changed.is_empty() {
        return None;
    }
    let changed: Vec<String> = st.changed.iter().cloned().collect();
    if already_checked(msgs, st.last_change) {
        st.changed.clear(); // it checked: those changes are covered
        return None;
    }
    let p = plan(ws, &changed)?;
    st.runs += 1;
    st.changed.clear();
    Some(p)
}

/// The assistant step that runs the check: its call id, the call's arguments (JSON text) and the message that goes in
/// the transcript. The text before the call is a caption, which the chat folds in with the step.
pub fn step(plan: &Plan) -> (String, String, Value) {
    let id = format!("call_{}", uuid::Uuid::new_v4().simple());
    let args = serde_json::json!({"command": plan.command, "timeout_secs": plan.timeout_secs}).to_string();
    let msg = serde_json::json!({
        "role": "assistant",
        "content": format!("Checking the changes before finishing: `{}`", plan.command),
        "tool_calls": [{"id": id, "type": "function", "function": {"name": "run_shell", "arguments": args}}],
        "ui": {"verify": true},
    });
    (id, args, msg)
}

/// What the model is told after the check, from the command's output (`run_shell` ends it with `[exit code N]`).
pub fn result_note(output: &str, run: u32) -> String {
    let code = output.rsplit("[exit code ").next().and_then(|t| t.split(']').next()).and_then(|n| n.trim().parse::<i32>().ok());
    let timed_out = output.contains("timed out after");
    if timed_out {
        "[Harness check: it did not finish in time, so the changes are NOT verified. Say so in your answer; do not claim they work.]".into()
    } else if code == Some(0) {
        "[Harness check: it passed. Finish with one short line (for example \"Checks pass.\"); do not repeat your earlier summary.]".into()
    } else if run >= MAX_CHECKS {
        "[Harness check: it FAILED, and this was the last check of this run. Say plainly that it fails and what the failure is; do not claim the task is done.]"
            .into()
    } else {
        "[Harness check: it FAILED after your changes. Fix what it reports, then say what you changed. Do not claim the task is done while it fails.]".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ws(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("harness_verify_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (p, t) in files {
            let f = d.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        }
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn a_typescript_project_gets_its_typecheck() {
        let d = ws("ts", &[("package.json", r#"{"scripts":{"typecheck":"tsc --noEmit","test":"vitest"}}"#), ("tsconfig.json", "{}")]);
        let p = plan(&d, &s(&["src/a.ts"])).unwrap();
        assert_eq!(p.command, "npm run typecheck");
        // a plain JS change in the same project: no type-check needed, the test script instead
        assert_eq!(plan(&d, &s(&["src/a.js"])).unwrap().command, "npm test");
        // absolute paths work too
        assert!(plan(&d, &[d.join("src").join("a.ts").to_string_lossy().into_owned()]).is_some());
    }

    #[test]
    fn without_a_script_tsc_is_used_only_when_installed() {
        let d = ws("tsc", &[("package.json", r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#), ("tsconfig.json", "{}")]);
        assert_eq!(plan(&d, &s(&["a.ts"])), None, "no tsc installed, and the test script is npm's placeholder");
        std::fs::create_dir_all(d.join("node_modules/.bin")).unwrap();
        std::fs::write(d.join("node_modules/.bin/tsc"), "").unwrap();
        assert_eq!(plan(&d, &s(&["a.ts"])).unwrap().command, "npx --no-install tsc --noEmit");
    }

    #[test]
    fn plain_javascript_is_at_least_parsed() {
        let d = ws("js", &[("package.json", "{}"), ("main.js", "")]);
        let p = plan(&d, &s(&["main.js", "src/util.mjs"])).unwrap();
        assert_eq!(p.command, "node --check 'main.js'; node --check 'src/util.mjs'");
        assert_eq!(plan(&d, &s(&["it's.js"])), None, "a name with a quote is not put in a command");
    }

    #[test]
    fn rust_python_and_go() {
        let r = ws("rs", &[("Cargo.toml", "[package]")]);
        assert_eq!(plan(&r, &s(&["src/main.rs"])).unwrap().command, "cargo check --quiet");
        assert_eq!(plan(&r, &s(&["README.md"])), None, "a document changed: nothing to check");
        let py = ws("py_pytest", &[("pytest.ini", ""), ("a.py", "")]);
        assert_eq!(plan(&py, &s(&["a.py"])).unwrap().command, "python -m pytest -x -q");
        let ut = ws("py_ut", &[("tests/test_a.py", ""), ("a.py", "")]);
        assert_eq!(plan(&ut, &s(&["a.py"])).unwrap().command, "python -m unittest discover -q");
        let bare = ws("py_bare", &[("a.py", "")]);
        assert_eq!(plan(&bare, &s(&["a.py"])).unwrap().command, "python -m py_compile 'a.py'");
        let g = ws("go", &[("go.mod", "module x")]);
        assert_eq!(plan(&g, &s(&["main.go"])).unwrap().command, "go build ./...");
    }

    #[test]
    fn the_folder_can_choose_its_own_check_or_turn_it_off() {
        let d = ws("own", &[("Cargo.toml", ""), (".harness/check", "# our gate\nmake verify\n")]);
        let p = plan(&d, &s(&["src/main.rs"])).unwrap();
        assert_eq!((p.command.as_str(), p.timeout_secs), ("make verify", 300));
        std::fs::write(d.join(".harness/check"), "off\n").unwrap();
        assert_eq!(plan(&d, &s(&["src/main.rs"])), None);
        // the harness's own files are not project changes
        assert_eq!(plan(&ws("own2", &[("Cargo.toml", "")]), &s(&[".harness/plans/01-plan.md"])), None);
    }

    fn shell_call(cmd: &str) -> Value {
        json!({"role": "assistant", "content": "", "tool_calls": [{"id": "x", "type": "function", "function": {"name": "run_shell", "arguments": json!({"command": cmd}).to_string()}}]})
    }

    #[test]
    fn a_check_the_model_ran_itself_is_not_repeated() {
        assert!(looks_like_a_check("python -m unittest discover"));
        assert!(looks_like_a_check("npx tsc --noEmit"));
        assert!(looks_like_a_check("cargo test --lib"));
        assert!(!looks_like_a_check("git status"));
        assert!(!looks_like_a_check("dir"));
        let msgs = vec![json!({"role": "user", "content": "fix it"}), shell_call("git diff"), shell_call("npm test")];
        assert!(already_checked(&msgs, 1), "it ran the tests after the change");
        assert!(!already_checked(&msgs, 3), "nothing after the latest change");
        assert!(!already_checked(&[shell_call("ls")], 0));
    }

    #[test]
    fn checks_are_due_after_changes_only_and_are_limited() {
        let d = ws("due", &[("Cargo.toml", "")]);
        let mut st = State::default();
        let msgs = vec![json!({"role": "user", "content": "go"})];
        assert_eq!(next(&d, &mut st, &msgs, true), None, "nothing changed");
        st.changed("src/main.rs", 1);
        assert_eq!(next(&d, &mut st, &msgs, false), None, "switched off");
        assert!(next(&d, &mut st, &msgs, true).is_some());
        assert_eq!(next(&d, &mut st, &msgs, true), None, "nothing new since");
        st.changed("src/main.rs", 4);
        assert!(next(&d, &mut st, &msgs, true).is_some(), "a second check after more changes");
        st.changed("src/main.rs", 7);
        assert_eq!(next(&d, &mut st, &msgs, true), None, "at most {MAX_CHECKS} a run");
        // the model checked itself after its change: covered
        let mut st2 = State::default();
        st2.changed("src/main.rs", 1);
        let own = vec![json!({"role": "user"}), json!({"role": "tool"}), shell_call("cargo test")];
        assert_eq!(next(&d, &mut st2, &own, true), None);
        assert!(st2.changed.is_empty());
    }

    #[test]
    fn the_check_step_is_a_run_shell_call_the_chat_can_show() {
        let (id, args, msg) = step(&Plan { command: "npm test".into(), why: "x".into(), timeout_secs: 180 });
        assert_eq!(msg["role"], "assistant");
        assert_eq!(msg["tool_calls"][0]["id"], id.as_str());
        assert_eq!(msg["tool_calls"][0]["function"]["name"], "run_shell");
        assert_eq!(msg["tool_calls"][0]["function"]["arguments"], args.as_str());
        let a: Value = serde_json::from_str(&args).unwrap();
        assert_eq!((a["command"].as_str(), a["timeout_secs"].as_u64()), (Some("npm test"), Some(180)));
        assert_eq!(msg["ui"]["verify"], true);
        assert!(msg["content"].as_str().unwrap().contains("`npm test`"));
        // a short one-paragraph caption: the chat folds it in with the step (timeline.ts)
        assert!(msg["content"].as_str().unwrap().len() < 200);
    }

    #[test]
    fn the_note_after_the_check_says_what_to_do() {
        assert!(result_note("ok\n[exit code 0]", 1).contains("passed"));
        assert!(result_note("error TS2322\n[exit code 2]", 1).contains("Fix what it reports"));
        assert!(result_note("error\n[exit code 1]", 2).contains("last check"));
        assert!(result_note("timed out after 180s and was stopped.", 1).contains("NOT verified"));
    }
}
