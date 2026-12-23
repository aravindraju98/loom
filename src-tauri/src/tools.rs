//! Built-in agent tools, confined to the workspace folder.
//!
//! Tuned for local models: small outputs (they cost context and prefill time), forgiving edit
//! matching with precise hints when a match fails, and edits that return a short diff instead of
//! asking the model to regenerate whole files.
use crate::checkpoint::Recorder;
use crate::textfile::{self, TextFile};
use crate::util::LockExt;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::AsyncReadExt;

/// How much the loaded model can take in; sets read windows and output caps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tier {
    /// local model with a small window (≤16k)
    Small,
    /// local model with a mid-size window
    Medium,
    /// remote API or big window
    Large,
}

impl Tier {
    pub fn from_ctx(ctx: u32, local: bool) -> Tier {
        match (local, ctx) {
            (false, _) => Tier::Large,
            (true, c) if c > 0 && c <= 16_384 => Tier::Small,
            (true, c) if c > 65_536 => Tier::Large,
            _ => Tier::Medium,
        }
    }
    fn read_lines(self) -> usize {
        match self {
            Tier::Small => 150,
            Tier::Medium => 250,
            Tier::Large => 400,
        }
    }
    /// characters per tool result (~4 chars per token)
    pub fn max_out(self) -> usize {
        match self {
            Tier::Small => 12_000,
            Tier::Medium => 20_000,
            Tier::Large => 30_000,
        }
    }
}

/// Per-run tool state.
pub struct ToolCtx {
    pub ws: PathBuf,
    pub tier: Tier,
    /// file -> content version the model has seen (by reading or writing it)
    seen: Mutex<HashMap<PathBuf, String>>,
    /// (file, offset, limit) -> version, for answering repeat reads without resending content
    reads: Mutex<HashMap<(PathBuf, usize, usize), String>>,
    pub recorder: Option<Recorder>,
    /// the chat the tools run for (background tasks report back to it)
    pub chat: String,
    /// paths outside the workspace the user allowed in this run (each one and everything under it)
    outside: Mutex<Vec<PathBuf>>,
    /// the file the model last read or changed: what an edit_file call that left out `path` is taken to mean
    last_file: Mutex<Option<PathBuf>>,
    /// the loaded model reads pictures: a screenshot or an image file is shown to it, else only described
    pub vision: bool,
    /// limits for the commands run_shell starts
    pub sandbox: crate::sandbox::Policy,
}

impl ToolCtx {
    pub fn new(ws: PathBuf, tier: Tier, recorder: Option<Recorder>) -> Self {
        ToolCtx {
            ws,
            tier,
            seen: Mutex::new(HashMap::new()),
            reads: Mutex::new(HashMap::new()),
            recorder,
            chat: String::new(),
            outside: Mutex::new(vec![]),
            last_file: Mutex::new(None),
            vision: false,
            sandbox: Default::default(),
        }
    }
    pub fn with_sandbox(mut self, policy: crate::sandbox::Policy) -> Self {
        self.sandbox = policy;
        self
    }
    pub fn with_vision(mut self, vision: bool) -> Self {
        self.vision = vision;
        self
    }
    pub fn with_chat(mut self, chat: &str) -> Self {
        self.chat = chat.to_string();
        self
    }
    fn saw(&self, p: &Path, ver: &str) {
        *self.last_file.lk() = Some(p.to_path_buf());
        self.seen.lk().insert(p.to_path_buf(), ver.to_string());
        self.reads.lk().retain(|(f, _, _), v| f != p || v == ver);
    }
    fn has_seen(&self, p: &Path) -> Option<String> {
        self.seen.lk().get(p).cloned()
    }
    /// forget repeat-read dedup (after context pruning the model no longer has earlier reads)
    pub fn forget_reads(&self) {
        self.reads.lk().clear();
    }
    /// Resolve a path the model gave: inside the workspace, or outside it where the user allowed that path.
    pub fn resolve(&self, p: &str) -> Result<PathBuf, String> {
        let (real, inside) = resolve_any(&self.ws, p)?;
        if inside || self.outside.lk().iter().any(|a| real.starts_with(a)) {
            Ok(real)
        } else {
            Err(format!("path '{}' is outside the workspace", p.trim()))
        }
    }
    /// The user allowed the tool to use this path outside the workspace (and everything under it).
    pub fn allow_outside(&self, p: PathBuf) {
        self.outside.lk().push(p);
    }
    fn rel(&self, p: &Path) -> String {
        let root = crate::util::canon(&self.ws).unwrap_or_else(|_| self.ws.clone());
        p.strip_prefix(&root).unwrap_or(p).to_string_lossy().replace('\\', "/")
    }
}

/// Files the agent wrote, with the version it left them at, across runs and chats (this app session). A file still at
/// that version was not changed by anyone since, so the agent may replace it without reading it first (its own
/// scratch scripts, rewritten between runs); a file someone else changed still needs a read.
static AGENT_WRITES: std::sync::LazyLock<Mutex<HashMap<PathBuf, String>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

fn agent_wrote(p: &Path, ver: &str) {
    let mut g = AGENT_WRITES.lk();
    if g.len() > 5000 {
        g.clear();
    }
    g.insert(p.to_path_buf(), ver.to_string());
}

/// Is this file exactly as the agent last wrote it?
fn unchanged_since_agent_wrote(p: &Path) -> bool {
    let Some(v) = AGENT_WRITES.lk().get(p).cloned() else { return false };
    std::fs::read(p).map(|b| textfile::version_of(&b) == v).unwrap_or(false)
}

/// Result of a tool: text for the model, optional extra data for the UI (e.g. a full diff).
#[derive(Debug, Default)]
pub struct ToolOut {
    pub text: String,
    pub ui: Option<Value>,
}

impl From<String> for ToolOut {
    fn from(text: String) -> Self {
        ToolOut { text, ui: None }
    }
}

pub fn schemas(tier: Tier) -> Vec<Value> {
    fn f(name: &str, desc: &str, props: Value, req: &[&str]) -> Value {
        json!({"type":"function","function":{"name":name,"description":desc,
            "parameters":{"type":"object","properties":props,"required":req}}})
    }
    let mut v = vec![
        f("read_file", "Read a text file. Output lines look like `   12\tcode`: the number and tab are NOT part of the file. Use outline=true first on big files.",
          json!({"path":{"type":"string"},
                 "offset":{"type":"integer","description":"first line, 1-based"},
                 "limit":{"type":"integer","description":"max lines"},
                 "outline":{"type":"boolean","description":"list only headings/functions/classes with line numbers"}}), &["path"]),
        f("list_dir", "List a directory.", json!({"path":{"type":"string","description":"default: workspace root"}}), &[]),
        f("glob", "Find files by pattern, e.g. **/*.rs (respects .gitignore).", json!({"pattern":{"type":"string"}}), &["pattern"]),
        f("grep", "Search file contents with a regex. Returns path:line: text.",
          json!({"pattern":{"type":"string"},"path":{"type":"string"},"glob":{"type":"string","description":"only files matching, e.g. *.ts"}}), &["pattern"]),
        f("edit_file", "Change part of a file: replace old_string (copied exactly from the file, without line numbers, with enough lines to be unique) by new_string. Keep old_string short: the lines that change plus a line or two around them, copied from the file as it is now, not from memory. To replace a whole function or block, use edit_lines with line numbers from read_file. Preferred way to change existing files.",
          json!({"path":{"type":"string"},"old_string":{"type":"string"},"new_string":{"type":"string"},
                 "replace_all":{"type":"boolean","description":"replace every occurrence"},
                 "edits":{"type":"array","description":"several replacements in one call, applied in order",
                          "items":{"type":"object","properties":{"old_string":{"type":"string"},"new_string":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["old_string","new_string"]}}}),
          &["path"]),
        f("edit_lines", "Replace lines start..end (inclusive, numbers from your latest read_file) with new_text. new_text \"\" deletes them. To insert before line N without replacing, use start=N, end=N-1.",
          json!({"path":{"type":"string"},"start":{"type":"integer"},"end":{"type":"integer"},"new_text":{"type":"string"}}), &["path", "start", "end", "new_text"]),
        f("write_file", "Create a new file, or replace a whole file you have read (set overwrite=true). To change part of an existing file use edit_file or edit_lines: writing a whole big file takes minutes and is refused if it has nothing in common with what is there. For big new files write the first ~150 lines, then call again with append=true.",
          json!({"path":{"type":"string"},"content":{"type":"string"},
                 "append":{"type":"boolean","description":"add to the end"},
                 "overwrite":{"type":"boolean","description":"replace an existing file entirely"}}), &["path", "content"]),
        f("run_shell", &format!("Run a shell command ({}) in the workspace and return its output. Use it for what the other tools cannot do: build, test, git, run a program. To look at files use list_dir (a folder), glob (files by pattern), grep (search inside files) and read_file instead: they take milliseconds and need no approval, while a shell takes seconds and asks every time. For a long command (build, tests, server, download) set background=true: it returns at once and you are given the result when the command ends.", crate::platform::SHELL_LABEL),
          json!({"command":{"type":"string"},"timeout_secs":{"type":"integer","description":"default 60, max 600 (not for background)"},
                 "background":{"type":"boolean","description":"start it and return at once; its result comes to you when it ends"}}), &["command"]),
        f("screenshot", "Look at a web page: opens it in a headless Edge/Chrome and returns a picture of it, its visible text and what it wrote to the console. Use it to check a page or UI you built or changed: start its dev server first (run_shell with background=true), then give its address. Read-only; it cannot click or type. For a phone layout use width=390, height=844.",
          json!({"url":{"type":"string","description":"http://localhost:5173, localhost:3000, or the path of an .html file in the workspace"},
                 "width":{"type":"integer","description":"viewport width in pixels (default 1280)"},
                 "height":{"type":"integer","description":"viewport height in pixels (default 800)"},
                 "wait_ms":{"type":"integer","description":"how long to let the page's scripts run before looking (default 1000, at most 10000)"}}), &["url"]),
        f("task_output", "Show the status and latest output of a background task (from run_shell background=true). You get its result automatically when it ends: use this only when you need the output before that.",
          json!({"id":{"type":"string","description":"e.g. bg-1"}}), &["id"]),
        f("task_stop", "Stop a background task and everything it started.", json!({"id":{"type":"string"}}), &["id"]),
        f("update_plan", "Keep a short checklist for multi-step tasks. Send the whole list each time; mark one step in_progress at a time.",
          json!({"steps":{"type":"array","items":{"type":"object","properties":{
                    "step":{"type":"string"},"status":{"type":"string","enum":["pending","in_progress","done"]}},"required":["step","status"]}}}), &["steps"]),
        f("submit_plan", "Show the user a plan to approve before you change anything. Use it when the user asks for a plan, and before a large or risky change. `plan` is Markdown with the sections: ## Goal, ## Changes (each file and what changes in it), ## Steps (numbered, each with how to check it works), ## Risks and questions. After calling it, stop: the user will approve it or edit it first.",
          json!({"title":{"type":"string","description":"a short name for the plan"},"plan":{"type":"string","description":"the plan, in Markdown"},"revises":{"type":"string","description":"only when changing a plan the user already has open: its path (.harness/plans/NN-name.md). The file is replaced by `plan`, which must then be the whole updated plan."}}), &["plan"]),
    ];
    if tier != Tier::Small {
        v.push(f("move_file", "Move or rename a file.", json!({"from":{"type":"string"},"to":{"type":"string"}}), &["from", "to"]));
        v.push(f("delete_file", "Delete a file.", json!({"path":{"type":"string"}}), &["path"]));
    }
    v
}

/// The `use_skill` tool, offered when at least one agent skill is on (see skills.rs).
pub fn skill_schema() -> Value {
    json!({"type":"function","function":{"name":"use_skill",
        "description":"Load an agent skill's instructions (from the Skills list in your instructions), or one of its files. Read-only.",
        "parameters":{"type":"object","properties":{
            "name":{"type":"string","description":"the skill's name"},
            "file":{"type":"string","description":"a file of the skill, relative to its folder, e.g. references/forms.md; omit for its main instructions"}},
        "required":["name"]}}})
}

/// `ask_user`: put a question to the user and wait for the answer. The one way for the model to stop and ask in the middle of a task.
pub fn ask_schema() -> Value {
    json!({"type":"function","function":{"name":"ask_user",
        "description":"Ask the user one question and wait for the answer. Use it only when you are blocked on a decision that is the user's (which approach, which of several options, a missing fact you cannot find in the files), not for things you can look up or choose sensibly yourself. Give 2-4 short options when the choices are clear, with your recommended one first.",
        "parameters":{"type":"object","properties":{
            "question":{"type":"string","description":"one clear question"},
            "options":{"type":"array","items":{"type":"string"},"description":"2-4 short answers the user can pick; they can always type their own"}},
        "required":["question"]}}})
}

/// `discover_tools` and `mcp_call`: the only two tool definitions optional (lazy) MCP servers add. Fixed text, so the
/// tool list never changes with what a server offers (the engine keeps what it has read of the prompt).
pub fn lazy_schemas() -> Vec<Value> {
    vec![
        json!({"type":"function","function":{"name":"discover_tools",
            "description":"Optional tool servers (listed in your instructions) are not loaded until you ask. This starts the server and returns the tools that match the query, with what each does and its arguments. Read-only.",
            "parameters":{"type":"object","properties":{
                "server":{"type":"string","description":"a server name from the list in your instructions"},
                "query":{"type":"string","description":"words or a regex for the tool you need, e.g. screenshot; empty lists every tool by name"},
                "max":{"type":"integer","description":"most tools to describe (default 6, at most 10)"}},
            "required":["server"]}}}),
        json!({"type":"function","function":{"name":"mcp_call",
            "description":"Call a tool of an optional tool server, with the arguments discover_tools showed for it.",
            "parameters":{"type":"object","properties":{
                "server":{"type":"string"},"tool":{"type":"string","description":"the tool's name"},
                "arguments":{"type":"object","description":"the tool's arguments"}},
            "required":["server","tool"]}}}),
    ]
}

/// The tool an `mcp_call` reaches, in the `server__tool` form eager MCP tools use: what the permission gate, the
/// always-allow list and the read-only set are keyed by. Any other call is its own name.
pub fn effective_name(name: &str, args: &Value) -> String {
    match (name, args["server"].as_str(), args["tool"].as_str()) {
        ("mcp_call", Some(s), Some(t)) => format!("{}__{}", crate::mcp::sanitize_name(s), crate::mcp::sanitize_name(t)),
        _ => name.to_string(),
    }
}

const MUTATING: &[&str] = &["write_file", "edit_file", "edit_lines", "move_file", "delete_file"];

/// Tools that change things and need the user's approval.
/// Writing, editing or moving a file: only inside the workspace (paths outside are refused), and undone by Restore
/// checkpoint, so these run without asking unless the user wants to be asked. Deleting still asks.
pub fn is_file_edit(name: &str) -> bool {
    matches!(name, "write_file" | "edit_file" | "edit_lines" | "move_file")
}

pub fn needs_approval(name: &str) -> bool {
    MUTATING.contains(&name) || name == "run_shell"
}

pub fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "read_file"
            | "list_dir"
            | "glob"
            | "grep"
            | "run_shell"
            | "task_output"
            | "task_stop"
            | "update_plan"
            | "submit_plan"
            | "code_map"
            | "use_skill"
            | "ask_user"
            | "screenshot"
    ) || MUTATING.contains(&name)
}

/// `Quick fix: login` -> `quick-fix-login`: a short, safe file name part.
fn plan_slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(40).collect();
    if out.is_empty() {
        "plan".into()
    } else {
        out.trim_end_matches('-').to_string()
    }
}

/// A plan written for the user to read, edit and approve: saved as `.harness/plans/NN-title.md` in the workspace
/// (it opens in the editor, and the model reads the user's edited version after approval). The run ends after it
/// (see agent.rs); the path goes to the UI as `ui.plan_doc`.
fn plan_doc_tool(args: &Value, ctx: &ToolCtx) -> Result<ToolOut, String> {
    let md = args.get("plan").and_then(|p| p.as_str()).map(str::trim).unwrap_or("");
    if md.chars().count() < 20 {
        return Err("give the plan as Markdown in `plan`: goal, the files to change, and numbered steps".into());
    }
    let title = args.get("title").and_then(|t| t.as_str()).map(str::trim).filter(|t| !t.is_empty()).unwrap_or("Plan");
    let md: String = md.chars().take(12_000).collect();
    let title: String = title.chars().take(120).collect();
    let dir = ctx.ws.join(".harness").join("plans");
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    // a revision replaces the plan the user has open instead of starting another numbered file
    let revised = args
        .get("revises")
        .and_then(|r| r.as_str())
        .and_then(|r| r.trim().replace('\\', "/").strip_prefix(".harness/plans/").map(str::to_string))
        .filter(|n| !n.is_empty() && !n.contains('/') && !n.contains("..") && n.ends_with(".md") && dir.join(n).is_file());
    let next = std::fs::read_dir(&dir)
        .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_string_lossy().split('-').next().and_then(|n| n.parse::<u32>().ok())).max().unwrap_or(0) + 1)
        .unwrap_or(1);
    let file = match &revised {
        Some(n) => dir.join(n),
        None => dir.join(format!("{next:02}-{}.md", plan_slug(&title))),
    };
    let body = if md.starts_with("# ") {
        format!(
            "{md}
"
        )
    } else {
        format!(
            "# {title}

{md}
"
        )
    };
    std::fs::write(&file, body).map_err(|e| format!("could not write the plan: {e}"))?;
    let rel = format!(".harness/plans/{}", file.file_name().unwrap_or_default().to_string_lossy());
    Ok(ToolOut {
        text: format!(
            "The plan is saved to {rel} and shown to the user. Stop here and wait: change nothing until they approve it (they may edit the file first)."
        ),
        ui: Some(json!({"plan_doc": {"title": title, "path": file.to_string_lossy(), "rel": rel}})),
    })
}

/// Validate a plan from `update_plan` and summarise it.
fn plan_tool(args: &Value) -> Result<ToolOut, String> {
    let steps = args.get("steps").and_then(|s| s.as_array()).ok_or("give steps: [{step, status}]")?;
    if steps.is_empty() || steps.len() > 30 {
        return Err("a plan needs 1 to 30 steps".into());
    }
    let mut clean = vec![];
    for s in steps {
        let text = s.get("step").and_then(|x| x.as_str()).map(str::trim).filter(|t| !t.is_empty()).ok_or("every step needs text")?;
        let status = match s.get("status").and_then(|x| x.as_str()).unwrap_or("pending") {
            "done" | "completed" | "complete" => "done",
            "in_progress" | "in progress" | "active" | "doing" => "in_progress",
            _ => "pending",
        };
        clean.push(json!({"step": text.chars().take(200).collect::<String>(), "status": status}));
    }
    let done = clean.iter().filter(|s| s["status"] == "done").count();
    let next = clean.iter().find(|s| s["status"] != "done").and_then(|s| s["step"].as_str()).unwrap_or("");
    let text =
        if next.is_empty() { format!("Plan updated: all {done} steps done.") } else { format!("Plan updated: {done}/{} done. Next: {next}", clean.len()) };
    Ok(ToolOut { text, ui: Some(json!({"plan": clean})) })
}

/// Resolve `p` against the workspace and refuse anything that lands outside it (.., symlinks, other drives).
pub fn resolve(ws: &Path, p: &str) -> Result<PathBuf, String> {
    match resolve_any(ws, p)? {
        (real, true) => Ok(real),
        _ => Err(format!("path '{}' is outside the workspace", p.trim())),
    }
}

/// The first path argument of a file tool that lands outside the workspace and was not allowed yet: the user is
/// asked before the tool may use it.
pub fn outside_path(name: &str, args: &Value, ctx: &ToolCtx) -> Option<PathBuf> {
    let keys: &[&str] = match name {
        "move_file" => &["from", "to"],
        "read_file" | "list_dir" | "grep" | "write_file" | "edit_file" | "edit_lines" | "delete_file" => &["path"],
        _ => &[],
    };
    keys.iter().filter_map(|k| args.get(*k).and_then(|v| v.as_str())).find_map(|p| match resolve_any(&ctx.ws, p) {
        Ok((real, false)) if ctx.resolve(p).is_err() => Some(real),
        _ => None,
    })
}

/// Resolve `p` against the workspace: the real path, and whether it is inside the workspace.
fn resolve_any(ws: &Path, p: &str) -> Result<(PathBuf, bool), String> {
    let root = crate::util::canon(ws).map_err(|e| format!("workspace unavailable: {e}"))?;
    let p = p.trim().trim_matches('"').trim_matches('`');
    let raw = Path::new(p);
    let joined = if raw.is_absolute() { raw.to_path_buf() } else { root.join(raw) };
    // normalise lexically first so `..` cannot hide behind a non-existent directory
    let mut norm = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                norm.pop();
            }
            Component::CurDir => {}
            other => norm.push(other.as_os_str()),
        }
    }
    // canonicalise the deepest existing ancestor to resolve symlinks
    let mut existing = norm.clone();
    let mut tail: Vec<std::ffi::OsString> = vec![];
    while !existing.exists() {
        match existing.file_name() {
            Some(n) => tail.push(n.to_os_string()),
            None => break,
        }
        if !existing.pop() {
            break;
        }
    }
    let mut real = crate::util::canon(&existing).map_err(|e| format!("bad path: {e}"))?;
    for t in tail.into_iter().rev() {
        real.push(t);
    }
    let inside = real.starts_with(&root);
    Ok((real, inside))
}

fn trunc(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut cut = max;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n...[output truncated]");
    }
    s
}

/// What an edit_file call needs, and which fields this one had: a model that mixed up tools or left a field out sees what to fix.
fn edit_args_help(args: &Value) -> String {
    let got: Vec<&str> = args.as_object().map(|m| m.keys().map(String::as_str).collect()).unwrap_or_default();
    format!(
        "edit_file needs `path` and either `old_string` + `new_string`, or an `edits` list of {{old_string, new_string}}. This call had: {}. Call it again with those fields.",
        if got.is_empty() { "no fields".to_string() } else { got.join(", ") }
    )
}

fn arg_str<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    a.get(k).and_then(|v| v.as_str()).ok_or_else(|| format!("missing string argument '{k}'"))
}

/// The mime type of a picture file the model can be shown.
fn image_mime(p: &Path) -> Option<&'static str> {
    match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// Width and height of a PNG, from its header.
fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    (b.len() > 24 && b[..8] == SIGNATURE).then(|| (u32::from_be_bytes([b[16], b[17], b[18], b[19]]), u32::from_be_bytes([b[20], b[21], b[22], b[23]])))
}

/// `read_file` on a picture: shown to the model when it can read pictures (kept as a file, like a tool's screenshot),
/// else described. The picture goes with the next request, not in the tool message.
fn show_image(p: &Path, rel: &str, mime: &str, ctx: &ToolCtx) -> Result<ToolOut, String> {
    let bytes = std::fs::read(p).map_err(|e| format!("could not read {rel}: {e}"))?;
    let size = png_size(&bytes).map(|(w, h)| format!(", {w}x{h}")).unwrap_or_default();
    let what = format!("{rel} · picture · {} KB{size}", bytes.len().div_ceil(1000));
    if !ctx.vision {
        return Ok(format!(
            "{what}
The loaded model cannot read images, so the picture is not shown. Describe it from its name and where it is used, or ask the user what it shows."
        )
        .into());
    }
    let name = crate::shots::save(&ctx.ws, &ctx.chat, mime, &crate::shots::encode_b64(&bytes))?;
    Ok(ToolOut {
        text: format!(
            "{what}
[The picture follows in the next message while it is among the latest {}.]",
            crate::shots::KEEP
        ),
        ui: Some(json!({"shots": [name]})),
    })
}

/// The `screenshot` tool: open the page in a headless browser; picture, text and console come back.
async fn look_at_page(args: &Value, ctx: &ToolCtx) -> Result<ToolOut, String> {
    let exe = crate::browser::find().ok_or(crate::browser::NO_BROWSER)?;
    let url = crate::browser::page_url(arg_str(args, "url")?, &|p| ctx.resolve(p))?;
    let o = crate::browser::Opts::from_args(url, args);
    let look = crate::browser::look(&exe, &o).await?;
    if !ctx.vision {
        return Ok(crate::browser::describe(&o, &look, "").into());
    }
    match crate::shots::save(&ctx.ws, &ctx.chat, "image/png", &crate::shots::encode_b64(&look.png)) {
        Ok(name) => Ok(ToolOut {
            text: crate::browser::describe(
                &o,
                &look,
                &format!("[A picture of the page follows in the next message while it is among the latest {}.]", crate::shots::KEEP),
            ),
            ui: Some(json!({"shots": [name]})),
        }),
        Err(e) => Ok(crate::browser::describe(&o, &look, &format!("[The picture could not be kept: {e}]")).into()),
    }
}

/// The first of these keys that holds a string: models sometimes call old_string `old_text`, or the reverse.
fn arg_alias<'a>(a: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| a.get(*k).and_then(|v| v.as_str()))
}

fn arg_u(a: &Value, k: &str) -> Option<usize> {
    a.get(k).and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|i| i.max(0) as u64))).map(|n| n as usize)
}

fn arg_bool(a: &Value, k: &str) -> bool {
    a.get(k).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Split into lines without the trailing empty element a final newline would create.
fn split_lines(t: &str) -> Vec<&str> {
    if t.is_empty() {
        return vec![];
    }
    let mut v: Vec<&str> = t.split('\n').collect();
    if t.ends_with('\n') {
        v.pop();
    }
    v
}

fn gutter(n: usize, line: &str) -> String {
    const MAX_LINE: usize = 400;
    if line.len() > MAX_LINE {
        let cut = line.floor_char_boundary(MAX_LINE);
        format!("{n:>5}\t{}…[line truncated, {} chars]\n", &line[..cut], line.len())
    } else {
        format!("{n:>5}\t{line}\n")
    }
}

/// Models often paste read_file output (with `   12\t` prefixes) into edits; strip it when every line has it.
fn strip_gutter(s: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^\s*\d+\t").unwrap());
    let lines: Vec<&str> = s.split('\n').collect();
    let nonempty: Vec<&&str> = lines.iter().filter(|l| !l.is_empty()).collect();
    if nonempty.is_empty() || !nonempty.iter().all(|l| re.is_match(l)) {
        return s.to_string();
    }
    lines.iter().map(|l| re.replace(l, "").into_owned()).collect::<Vec<_>>().join("\n")
}

/// Definitions with line numbers: parsed with tree-sitter for languages the code map knows,
/// a regex for the rest (and for headings in Markdown).
fn outline(path: &Path, text: &str) -> String {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ipynb")) {
        if let Some(o) = notebook_outline(text) {
            return o;
        }
    }
    if let Some(lines) = crate::codemap::outline_lines(path, text) {
        let all = split_lines(text);
        let out: String = lines.iter().filter_map(|&n| all.get(n - 1).map(|l| gutter(n, l.trim_end()))).collect();
        return if out.is_empty() { "(no functions, classes or types found; use offset/limit)".into() } else { out };
    }
    outline_regex(text)
}

/// Byte ranges of the elements of the notebook's top-level "cells" array.
fn notebook_cell_spans(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let (mut depth, mut in_str, mut esc) = (0usize, false, false);
    let (mut str_start, mut last_key, mut in_cells, mut start) = (0usize, "", false, 0usize);
    let mut out = vec![];
    for (i, &c) in b.iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
                if depth == 1 {
                    last_key = &text[str_start..i];
                }
            }
            continue;
        }
        match c {
            b'"' => {
                in_str = true;
                str_start = i + 1;
            }
            b'{' | b'[' => {
                depth += 1;
                if depth == 2 && c == b'[' && last_key == "cells" {
                    in_cells = true;
                } else if in_cells && depth == 3 {
                    start = i;
                }
            }
            b'}' | b']' => {
                if in_cells && depth == 3 {
                    out.push((start, i + 1));
                } else if in_cells && depth == 2 {
                    return out;
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    out
}

/// A notebook as a list of cells with the JSON lines each one spans, so the model can read and edit one cell.
fn notebook_outline(text: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let cells = v["cells"].as_array()?;
    let spans = notebook_cell_spans(text);
    if spans.len() != cells.len() {
        return None;
    }
    let line_of = |off: usize| text[..off].bytes().filter(|&c| c == b'\n').count() + 1;
    let lang = v["metadata"]["language_info"]["name"].as_str().or(v["metadata"]["kernelspec"]["language"].as_str()).unwrap_or("python");
    let mut out = format!("Jupyter notebook ({lang}), {} cells. Line numbers are lines of the JSON file:\n", cells.len());
    for (i, (c, (s, e))) in cells.iter().zip(spans).enumerate() {
        let src = match &c["source"] {
            serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str()).collect::<String>(),
            serde_json::Value::String(s) => s.clone(),
            _ => String::new(),
        };
        let first = src.lines().find(|l| !l.trim().is_empty()).unwrap_or("(empty)").trim();
        let first: String = first.chars().take(80).collect();
        let outs = c["outputs"].as_array().map_or(0, |a| a.len());
        let kind = c["cell_type"].as_str().unwrap_or("?");
        out.push_str(&format!(
            "cell {} [{kind}] lines {}-{}: {first}{}\n",
            i + 1,
            line_of(s),
            line_of(e),
            if outs > 0 { format!(" ({outs} output{})", if outs == 1 { "" } else { "s" }) } else { String::new() }
        ));
    }
    Some(out)
}

fn outline_regex(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"^\s*(#{1,6}\s|(pub(\([a-z]+\))?\s+)?(async\s+)?(fn|struct|enum|trait|impl|mod|macro_rules!)\b|(export\s+)?(default\s+)?(async\s+)?(function|class|interface|type|enum|const\s+\w+\s*=\s*(async\s*)?\()|(async\s+)?def\s|class\s|func\s|(public|private|protected|internal|static)\s+[\w<>\[\], ]+\s+\w+\s*\()",
        )
        .unwrap()
    });
    let mut out = String::new();
    for (i, l) in split_lines(text).iter().enumerate() {
        if re.is_match(l) {
            out.push_str(&gutter(i + 1, l.trim_end()));
        }
    }
    if out.is_empty() {
        "(no headings, functions or classes recognised; use offset/limit)".into()
    } else {
        out
    }
}

// ---------------------------------------------------------------------------------------------
// Edit matching

#[derive(Debug, PartialEq)]
enum Found {
    /// byte ranges in the text
    Ranges(Vec<(usize, usize)>),
    /// line window [start, end) matched loosely; replacement may need re-indenting
    Lines { start: usize, end: usize, reindent: Option<(String, String)> },
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut v = vec![0];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            v.push(i + 1);
        }
    }
    v
}

fn line_of(starts: &[usize], byte: usize) -> usize {
    match starts.binary_search(&byte) {
        Ok(i) => i + 1,
        Err(i) => i,
    }
}

fn indent_of(l: &str) -> &str {
    &l[..l.len() - l.trim_start().len()]
}

fn trim_blank_edges<'a>(v: &[&'a str]) -> Vec<&'a str> {
    let a = v.iter().position(|l| !l.trim().is_empty()).unwrap_or(v.len());
    let b = v.iter().rposition(|l| !l.trim().is_empty()).map(|x| x + 1).unwrap_or(a);
    v[a..b].to_vec()
}

/// Find `old` in `text`: exactly, then ignoring trailing whitespace, then ignoring indentation.
fn find(text: &str, old: &str) -> Result<Found, String> {
    let exact: Vec<(usize, usize)> = text.match_indices(old).map(|(i, m)| (i, i + m.len())).collect();
    if !exact.is_empty() {
        return Ok(Found::Ranges(exact));
    }
    let tl = split_lines(text);
    let ol = trim_blank_edges(&split_lines(old));
    if ol.is_empty() {
        return Err("old_string is empty or only whitespace".into());
    }
    for (pass, eq) in [(1, &(|a: &str, b: &str| a.trim_end() == b.trim_end()) as &dyn Fn(&str, &str) -> bool), (2, &|a: &str, b: &str| a.trim() == b.trim())] {
        let hits: Vec<usize> = (0..tl.len().saturating_sub(ol.len() - 1)).filter(|&i| ol.iter().enumerate().all(|(j, o)| eq(tl[i + j], o))).collect();
        match hits.len() {
            0 => continue,
            1 => {
                let i = hits[0];
                let reindent = if pass == 2 {
                    let first = (0..ol.len()).find(|&j| !ol[j].trim().is_empty()).unwrap_or(0);
                    let (have, want) = (indent_of(ol[first]).to_string(), indent_of(tl[i + first]).to_string());
                    (have != want).then_some((have, want))
                } else {
                    None
                };
                return Ok(Found::Lines { start: i, end: i + ol.len(), reindent });
            }
            n => {
                let at: Vec<String> = hits.iter().take(5).map(|i| (i + 1).to_string()).collect();
                return Err(format!("old_string matches {n} places (lines {}); include more surrounding lines to make it unique", at.join(", ")));
            }
        }
    }
    Err(not_found_hint(&tl, &ol))
}

/// Point the model at the most similar region so it can retry with the exact text.
fn not_found_hint(tl: &[&str], ol: &[&str]) -> String {
    let n = ol.len();
    let mut best = (0usize, 0usize);
    if tl.len() >= n {
        for i in 0..=tl.len() - n {
            let score = (0..n).filter(|&j| tl[i + j].trim() == ol[j].trim()).count();
            if score > best.1 {
                best = (i, score);
            }
        }
    }
    if best.1 == 0 {
        // try a single distinctive line
        if let Some(probe) = ol.iter().map(|l| l.trim()).filter(|l| l.len() > 8).max_by_key(|l| l.len()) {
            if let Some(i) = tl.iter().position(|l| l.contains(probe)) {
                best = (i.saturating_sub(1), 1);
            }
        }
    }
    if best.1 == 0 {
        return "old_string not found. read_file the region again and copy the text exactly, or use edit_lines with line numbers.".into();
    }
    let (a, b) = (best.0, (best.0 + n.max(3) + 1).min(tl.len()));
    let mut s = format!("old_string not found exactly. Closest text is at lines {}-{} ({} of {} lines match). Current text there:\n", a + 1, b, best.1, n);
    for (k, l) in tl[a..b].iter().enumerate() {
        s.push_str(&gutter(a + k + 1, l));
    }
    let big = n > 25;
    s.push_str(&format!(
        "Do not retype a long block from memory{}: call edit_lines with start={}, end={} and the new text for those lines (read_file the file first if you have not read this version), or copy the current text exactly, without line numbers.",
        if big { " (this old_string is long: use only the lines that change plus one line around them)" } else { "" },
        a + 1,
        b
    ));
    s
}

fn reindent(new: &str, have: &str, want: &str) -> String {
    new.split('\n')
        .map(|l| {
            if l.trim().is_empty() {
                l.to_string()
            } else if let Some(rest) = l.strip_prefix(have) {
                format!("{want}{rest}")
            } else if have.is_empty() {
                format!("{want}{l}")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Apply one replacement; returns the new text and a note about how it matched.
fn apply_edit(text: &str, old: &str, new: &str, all: bool) -> Result<(String, &'static str), String> {
    let old = strip_gutter(&old.replace("\r\n", "\n"));
    let new = strip_gutter(&new.replace("\r\n", "\n"));
    if old.is_empty() {
        return Err("old_string is empty; to create a file use write_file, to insert use edit_lines".into());
    }
    if old == new {
        return Err("old_string and new_string are identical; nothing to change".into());
    }
    match find(text, &old)? {
        Found::Ranges(r) if r.len() == 1 || all => Ok((if all { text.replace(&old, &new) } else { text.replacen(&old, &new, 1) }, "")),
        Found::Ranges(r) => {
            let starts = line_starts(text);
            let at: Vec<String> = r.iter().take(5).map(|(b, _)| line_of(&starts, *b).to_string()).collect();
            Err(format!(
                "old_string matches {} places (lines {}); include more surrounding lines to make it unique, or set replace_all",
                r.len(),
                at.join(", ")
            ))
        }
        Found::Lines { start, end, reindent: ri } => {
            let starts = line_starts(text);
            let a = starts[start];
            let b = if end < starts.len() { starts[end] - 1 } else { text.len() };
            let b = b.max(a);
            let body = new.strip_suffix('\n').unwrap_or(&new);
            let body = match &ri {
                Some((have, want)) => reindent(body, have, want),
                None => body.to_string(),
            };
            let mut out = String::with_capacity(text.len() + body.len());
            out.push_str(&text[..a]);
            out.push_str(&body);
            out.push_str(&text[b..]);
            Ok((out, if ri.is_some() { " (matched ignoring indentation; re-indented)" } else { " (matched ignoring trailing spaces)" }))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Planned file changes: computed first (for the approval diff), written after approval.

pub struct Change {
    path: PathBuf,
    rel: String,
    /// existing file, if any
    before: Option<TextFile>,
    new_text: String,
    kind: &'static str,
    note: String,
    /// moves/deletes: (from, to)
    mv: Option<(PathBuf, Option<PathBuf>)>,
}

impl Change {
    fn old_text(&self) -> &str {
        self.before.as_ref().map(|t| t.text.as_str()).unwrap_or("")
    }
    pub fn preview(&self) -> Value {
        let (added, removed) = textfile::diff_stat(self.old_text(), &self.new_text);
        json!({
            "path": self.rel, "kind": self.kind, "added": added, "removed": removed,
            "diff": textfile::unified(self.old_text(), &self.new_text, &self.rel, 3),
        })
    }
}

fn load_existing(p: &Path) -> Result<Option<TextFile>, String> {
    if !p.exists() {
        return Ok(None);
    }
    if p.is_dir() {
        return Err(format!("{} is a directory", p.display()));
    }
    let (tf, _) = textfile::read(p)?;
    if tf.lossy {
        return Err("file is not valid UTF-8 text; refusing to edit it (it would be corrupted)".into());
    }
    Ok(Some(tf))
}

/// Does `new` reproduce much of `old`, line by line (ignoring indentation)? Then whoever wrote it worked from `old`.
/// Only lines that say something count (6 characters or more); a file with fewer than 6 of them proves nothing either way.
fn reproduces_much_of(old: &str, new: &str) -> bool {
    use std::collections::HashSet;
    let lines = |t: &str| -> HashSet<String> { t.lines().map(str::trim).filter(|l| l.chars().count() >= 6).map(String::from).collect() };
    let old = lines(old);
    if old.len() < 6 {
        return false;
    }
    let new = lines(new);
    old.intersection(&new).count() * 100 >= old.len() * 40
}

fn current_version(p: &Path) -> Option<String> {
    std::fs::read(p).ok().map(|b| textfile::version_of(&b))
}

/// The app's own data inside a workspace (`.harness\chats`, `.harness\kvcache`): the agent never changes it.
pub fn is_app_data(p: &Path) -> bool {
    let names: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    names.windows(2).any(|w| w[0] == ".harness" && (w[1] == "chats" || w[1] == "kvcache"))
}

/// Work out what a mutating tool would do, without touching disk. Errors here go straight back
/// to the model, without bothering the user for approval.
pub fn plan(name: &str, args: &Value, ctx: &ToolCtx) -> Result<Change, String> {
    let c = plan_change(name, args, ctx)?;
    let to = c.mv.as_ref().and_then(|(_, to)| to.as_deref());
    if is_app_data(&c.path) || to.is_some_and(is_app_data) {
        return Err(format!("{} is Harness's own data (saved chats, the prompt cache): it is not part of the project and can't be changed with tools", c.rel));
    }
    Ok(c)
}

fn plan_change(name: &str, args: &Value, ctx: &ToolCtx) -> Result<Change, String> {
    match name {
        "edit_file" => {
            // a call without `path` means the file the model just read or changed: its old_string must be found in
            // that file for anything to happen, so a wrong guess fails instead of changing the wrong place
            let (p, inferred) = match args.get("path").and_then(|v| v.as_str()) {
                Some(path) => (ctx.resolve(path)?, false),
                None => match ctx.last_file.lk().clone() {
                    Some(f) => (f, true),
                    None => return Err(edit_args_help(args)),
                },
            };
            let rel = ctx.rel(&p);
            let tf = load_existing(&p)?.ok_or_else(|| format!("{rel} does not exist; use write_file to create it"))?;
            let mut edits: Vec<(String, String, bool)> = vec![];
            if let Some(arr) = args.get("edits").and_then(|e| e.as_array()) {
                for e in arr {
                    let (Some(o), Some(n)) = (arg_alias(e, &["old_string", "old_text"]), arg_alias(e, &["new_string", "new_text"])) else {
                        return Err(edit_args_help(e));
                    };
                    edits.push((o.to_string(), n.to_string(), arg_bool(e, "replace_all")));
                }
            }
            if let (Some(o), Some(n)) = (arg_alias(args, &["old_string", "old_text"]), arg_alias(args, &["new_string", "new_text"])) {
                edits.insert(0, (o.to_string(), n.to_string(), arg_bool(args, "replace_all")));
            }
            if edits.is_empty() {
                return Err(edit_args_help(args));
            }
            let mut text = tf.text.clone();
            let mut notes = vec![];
            let multi = edits.len() > 1;
            for (i, (o, n, all)) in edits.iter().enumerate() {
                let (t, note) = apply_edit(&text, o, n, *all).map_err(|e| if multi { format!("edit {}: {e}. No edits were applied.", i + 1) } else { e })?;
                if !note.is_empty() {
                    notes.push(note.trim().to_string());
                }
                text = t;
            }
            if inferred {
                notes.insert(0, format!("no path was given: edited {rel}, the file you last read or changed. Give path next time"));
            }
            Ok(Change { path: p, rel, before: Some(tf), new_text: text, kind: "edit", note: notes.join("; "), mv: None })
        }
        "edit_lines" => {
            let p = ctx.resolve(arg_str(args, "path")?)?;
            let rel = ctx.rel(&p);
            let tf = load_existing(&p)?.ok_or_else(|| format!("{rel} does not exist; use write_file to create it"))?;
            let cur = current_version(&p).unwrap_or_default();
            if ctx.has_seen(&p).as_deref() != Some(cur.as_str()) {
                return Err(format!("read_file {rel} first: line numbers must come from the current version of the file"));
            }
            let lines = split_lines(&tf.text);
            let n = lines.len();
            let start = arg_u(args, "start").ok_or("missing integer 'start'")?;
            let end = arg_u(args, "end").ok_or("missing integer 'end'")?;
            if start < 1 || start > n + 1 || end + 1 < start || end > n {
                return Err(format!("bad range {start}-{end}: the file has {n} lines (to insert before line N use start=N, end=N-1)"));
            }
            let new_text = arg_str(args, "new_text")?.replace("\r\n", "\n");
            let new_text = strip_gutter(&new_text);
            let body = new_text.strip_suffix('\n').unwrap_or(&new_text);
            let mut out: Vec<String> = lines[..start - 1].iter().map(|s| s.to_string()).collect();
            if !body.is_empty() {
                out.extend(body.split('\n').map(String::from));
            }
            out.extend(lines[end..].iter().map(|s| s.to_string()));
            let mut text = out.join("\n");
            if tf.text.ends_with('\n') || (n == 0 && !text.is_empty()) {
                text.push('\n');
            }
            let replaced = end + 1 - start;
            let inserted = if body.is_empty() { 0 } else { body.split('\n').count() };
            let delta = inserted as i64 - replaced as i64;
            let note = if delta != 0 && end < n { format!("lines after {end} moved by {delta:+}") } else { String::new() };
            Ok(Change { path: p, rel, before: Some(tf), new_text: text, kind: "edit", note, mv: None })
        }
        "write_file" => {
            let p = ctx.resolve(arg_str(args, "path")?)?;
            let rel = ctx.rel(&p);
            let content = arg_str(args, "content")?.replace("\r\n", "\n");
            let before = load_existing(&p)?;
            let append = arg_bool(args, "append");
            if let Some(tf) = &before {
                let unread = ctx.has_seen(&p).is_none() && !unchanged_since_agent_wrote(&p);
                // Reads are counted per run, so a file read in an earlier run of the chat looks unread: its content
                // proves the model knows it, because the new text reproduces much of the old. Refusing that wastes the
                // whole generation (minutes, for a big file) and the model then writes it again.
                if !append && !tf.text.is_empty() && !arg_bool(args, "overwrite") && unread && !reproduces_much_of(&tf.text, &content) {
                    return Err(format!(
                        "{rel} already exists ({} lines). Use edit_file to change part of it, or read it and call write_file with overwrite=true to replace it all.",
                        split_lines(&tf.text).len()
                    ));
                }
            }
            let (new_text, kind) = match (&before, append) {
                (Some(tf), true) => {
                    let mut t = tf.text.clone();
                    if !t.is_empty() && !t.ends_with('\n') && !content.starts_with('\n') {
                        t.push('\n');
                    }
                    t.push_str(&content);
                    (t, "append")
                }
                (Some(_), false) => (content, "overwrite"),
                (None, _) => (content, "create"),
            };
            Ok(Change { path: p, rel, before, new_text, kind, note: String::new(), mv: None })
        }
        "move_file" => {
            let from = ctx.resolve(arg_str(args, "from")?)?;
            let to = ctx.resolve(arg_str(args, "to")?)?;
            if !from.is_file() {
                return Err(format!("{} is not a file", ctx.rel(&from)));
            }
            if to.exists() {
                return Err(format!("{} already exists", ctx.rel(&to)));
            }
            let rel = format!("{} → {}", ctx.rel(&from), ctx.rel(&to));
            Ok(Change { path: from.clone(), rel, before: None, new_text: String::new(), kind: "move", note: String::new(), mv: Some((from, Some(to))) })
        }
        "delete_file" => {
            let p = ctx.resolve(arg_str(args, "path")?)?;
            if !p.is_file() {
                return Err(format!("{} is not a file", ctx.rel(&p)));
            }
            let before = textfile::read(&p).ok().map(|(t, _)| t);
            Ok(Change { rel: ctx.rel(&p), path: p.clone(), before, new_text: String::new(), kind: "delete", note: String::new(), mv: Some((p, None)) })
        }
        _ => Err(format!("{name} does not change files")),
    }
}

/// Write a planned change to disk (with checkpointing) and describe it for the model.
pub fn commit(c: Change, ctx: &ToolCtx) -> Result<ToolOut, String> {
    let rec = |p: &Path, before: bool| {
        if let Some(r) = &ctx.recorder {
            if before {
                r.before(p)
            } else {
                r.after(p)
            }
        }
    };
    if let Some((from, to)) = &c.mv {
        rec(from, true);
        if let Some(to) = to {
            rec(to, true);
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::rename(from, to).map_err(|e| format!("move failed: {e}"))?;
            rec(to, false);
        } else {
            std::fs::remove_file(from).map_err(|e| format!("delete failed: {e}"))?;
        }
        rec(from, false);
        crate::codemap::invalidate(&[from.clone(), to.clone().unwrap_or_default()]);
        let verb = if to.is_some() { "Moved" } else { "Deleted" };
        return Ok(ToolOut { text: format!("{verb} {}", c.rel), ui: Some(json!({"path": c.rel, "kind": c.kind})) });
    }
    let like = c.before.clone().unwrap_or_else(|| textfile::new_file_like(&c.new_text));
    let bytes = textfile::encode(&c.new_text, &like);
    if let Some(d) = c.path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("cannot create folder: {e}"))?;
    }
    rec(&c.path, true);
    crate::util::write_atomic(&c.path, &bytes).map_err(|e| format!("write failed: {e}"))?;
    rec(&c.path, false);
    crate::codemap::invalidate(std::slice::from_ref(&c.path));
    let ver = textfile::version_of(&bytes);
    ctx.saw(&c.path, &ver);
    agent_wrote(&c.path, &ver);

    let old = c.old_text();
    let (added, removed) = textfile::diff_stat(old, &c.new_text);
    let lines = split_lines(&c.new_text).len();
    let mut text = match c.kind {
        "create" => format!("Created {} ({lines} lines) · version {ver}", c.rel),
        "append" => format!("Appended to {} (now {lines} lines) · version {ver}", c.rel),
        _ => format!("Edited {} (+{added} -{removed}, now {lines} lines) · version {ver}", c.rel),
    };
    if !c.note.is_empty() {
        text.push_str(&format!("\nNote: {}", c.note));
    }
    // show the model what changed, briefly; it doesn't need its own new file echoed back
    if c.kind == "edit" || c.kind == "overwrite" {
        let max = if ctx.tier == Tier::Small { 30 } else { 50 };
        let d = textfile::compact_diff(old, &c.new_text, max);
        if !d.is_empty() {
            text.push('\n');
            text.push_str(&d);
        }
    }
    // an edit that leaves a file that does not parse is easiest to fix right now, while the model still has it in view
    let max = if ctx.tier == Tier::Small { 3 } else { 5 };
    if let Some(report) = crate::codemap::syntax_report(&c.path, &c.rel, c.before.as_ref().map(|b| b.text.as_str()), &c.new_text, c.kind, max) {
        text.push('\n');
        text.push_str(&report);
    }
    let ui = json!({
        "path": c.rel, "kind": c.kind, "added": added, "removed": removed,
        "diff": textfile::unified(old, &c.new_text, &c.rel, 3),
    });
    Ok(ToolOut { text, ui: Some(ui) })
}

pub async fn run(name: &str, args: &Value, ctx: &ToolCtx) -> Result<ToolOut, String> {
    let ws = ctx.ws.as_path();
    let max = ctx.tier.max_out();
    match name {
        n if MUTATING.contains(&n) => {
            let c = plan(name, args, ctx)?;
            commit(c, ctx)
        }
        "update_plan" => plan_tool(args),
        "submit_plan" => plan_doc_tool(args, ctx),
        "use_skill" => {
            let (ws, args) = (ws.to_path_buf(), args.clone());
            tokio::task::spawn_blocking(move || crate::skills::tool(&ws, &args)).await.map_err(|e| e.to_string())?.map(ToolOut::from)
        }
        "code_map" => {
            let (ws, args) = (ws.to_path_buf(), args.clone());
            tokio::task::spawn_blocking(move || crate::codemap::tool(&ws, &args, max)).await.map_err(|e| e.to_string())?.map(ToolOut::from)
        }
        "screenshot" => look_at_page(args, ctx).await,
        "read_file" => {
            let p = ctx.resolve(arg_str(args, "path")?)?;
            let rel = ctx.rel(&p);
            if p.is_dir() {
                return Err(format!("{rel} is a directory; use list_dir"));
            }
            if let Some(mime) = image_mime(&p) {
                return show_image(&p, &rel, mime, ctx);
            }
            let (tf, bytes) = textfile::read(&p)?;
            let ver = textfile::version_of(&bytes);
            let lines = split_lines(&tf.text);
            let total = lines.len();
            if arg_bool(args, "outline") {
                ctx.saw(&p, &ver);
                return Ok(format!("{rel} · outline · {total} lines · version {ver}\n{}", trunc(outline(&p, &tf.text), max)).into());
            }
            let off = arg_u(args, "offset").unwrap_or(1).max(1);
            let lim = arg_u(args, "limit").unwrap_or(ctx.tier.read_lines()).clamp(1, 2000);
            if total == 0 {
                ctx.saw(&p, &ver);
                return Ok(format!("{rel} is empty · version {ver}").into());
            }
            if off > total {
                return Err(format!("offset {off} is past the end: {rel} has {total} lines"));
            }
            let key = (p.clone(), off, lim);
            if ctx.reads.lk().get(&key) == Some(&ver) {
                return Ok(format!("{rel} lines {off}+ are unchanged since your previous read (version {ver}); use that output.").into());
            }
            let mut body = String::new();
            let mut last = off - 1;
            for (i, l) in lines.iter().enumerate().skip(off - 1).take(lim) {
                let g = gutter(i + 1, l);
                if body.len() + g.len() > max {
                    break;
                }
                body.push_str(&g);
                last = i + 1;
            }
            let mut head = format!("{rel} · lines {off}-{last} of {total} · version {ver}");
            if tf.lossy {
                head.push_str(" · not valid UTF-8 (shown lossily)");
            }
            let more = if last < total { format!("\n… {} more lines: read_file with offset={}", total - last, last + 1) } else { String::new() };
            ctx.saw(&p, &ver);
            ctx.reads.lk().insert(key, ver);
            Ok(format!("{head}\n{body}{more}").into())
        }
        "list_dir" => {
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            let p = ctx.resolve(rel)?;
            let mut rd = tokio::fs::read_dir(&p).await.map_err(|e| e.to_string())?;
            let mut rows = vec![];
            while let Ok(Some(e)) = rd.next_entry().await {
                let md = e.metadata().await.ok();
                let dir = md.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                rows.push((!dir, e.file_name().to_string_lossy().into_owned(), md.map(|m| m.len()).unwrap_or(0)));
            }
            rows.sort();
            if rows.is_empty() {
                return Ok("(empty directory)".to_string().into());
            }
            Ok(trunc(rows.into_iter().map(|(f, n, s)| if f { format!("{n}  ({s} bytes)") } else { format!("{n}/") }).collect::<Vec<_>>().join("\n"), max)
                .into())
        }
        "glob" => {
            let pat = arg_str(args, "pattern")?.to_string();
            let ws = ws.to_path_buf();
            tokio::task::spawn_blocking(move || {
                let g = globset::Glob::new(&pat).map_err(|e| e.to_string())?.compile_matcher();
                let mut out = vec![];
                for e in ignore::WalkBuilder::new(&ws).build().flatten() {
                    if let Ok(rel) = e.path().strip_prefix(&ws) {
                        if e.path().is_file() && (g.is_match(rel) || g.is_match(e.path().file_name().unwrap_or_default())) {
                            out.push(rel.to_string_lossy().replace('\\', "/"));
                            if out.len() >= 300 {
                                out.push("… (more matches; narrow the pattern)".into());
                                break;
                            }
                        }
                    }
                }
                Ok(if out.is_empty() { "(no matches)".to_string() } else { trunc(out.join("\n"), max) }.into())
            })
            .await
            .map_err(|e| e.to_string())?
        }
        "grep" => {
            let pat = arg_str(args, "pattern")?.to_string();
            let base = ctx.resolve(args.get("path").and_then(|v| v.as_str()).unwrap_or("."))?;
            let glob = args.get("glob").and_then(|v| v.as_str()).map(String::from);
            let ws = crate::util::canon(ws).map_err(|e| e.to_string())?;
            tokio::task::spawn_blocking(move || {
                let re = regex::Regex::new(&pat).or_else(|_| regex::Regex::new(&regex::escape(&pat))).map_err(|e| format!("bad regex: {e}"))?;
                let gm = match glob {
                    Some(g) => Some(globset::Glob::new(&g).map_err(|e| e.to_string())?.compile_matcher()),
                    None => None,
                };
                let mut out = vec![];
                let mut size = 0;
                'files: for e in ignore::WalkBuilder::new(&base).build().flatten() {
                    let p = e.path();
                    if !p.is_file() {
                        continue;
                    }
                    let rel = p.strip_prefix(&ws).unwrap_or(p);
                    if let Some(g) = &gm {
                        if !g.is_match(rel) && !g.is_match(p.file_name().unwrap_or_default()) {
                            continue;
                        }
                    }
                    let Ok(bytes) = std::fs::read(p) else { continue };
                    if bytes.len() > 2_000_000 || textfile::looks_binary(&bytes) {
                        continue;
                    }
                    let text = textfile::decode(&bytes).text;
                    for (i, l) in text.lines().enumerate() {
                        if re.is_match(l) {
                            let l = if l.len() > 200 { &l[..l.floor_char_boundary(200)] } else { l };
                            let row = format!("{}:{}: {}", rel.to_string_lossy().replace('\\', "/"), i + 1, l.trim());
                            size += row.len() + 1;
                            out.push(row);
                            if out.len() >= 150 || size > max {
                                out.push("… (more matches; narrow the pattern or path)".into());
                                break 'files;
                            }
                        }
                    }
                }
                Ok(if out.is_empty() { "(no matches)".to_string() } else { out.join("\n") }.into())
            })
            .await
            .map_err(|e| e.to_string())?
        }
        "run_shell" if arg_bool(args, "background") => {
            let cmd = arg_str(args, "command")?.to_string();
            crate::bgtasks::start(ws, &ctx.chat, &cmd, &ctx.sandbox).map(ToolOut::from)
        }
        "task_output" => crate::bgtasks::output(arg_str(args, "id")?, max).map(ToolOut::from),
        "task_stop" => crate::bgtasks::stop_by_model(arg_str(args, "id")?).map(ToolOut::from),
        "run_shell" => {
            let cmd = arg_str(args, "command")?.to_string();
            let secs = args.get("timeout_secs").and_then(|v| v.as_u64()).unwrap_or(60).clamp(1, 600);
            let mut c = crate::platform::shell_command(&cmd);
            crate::platform::background(&mut c).current_dir(ws).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
            let mut child = c.spawn().map_err(|e| e.to_string())?;
            let pid = child.id().unwrap_or(0);
            crate::sandbox::confine_or_kill(pid, &ctx.sandbox)?;
            let mut so = child.stdout.take().ok_or("no stdout")?;
            let mut se = child.stderr.take().ok_or("no stderr")?;
            // listed in the Agent runs view while it runs; its output goes there as it arrives
            let live = crate::agentruns::begin(&ctx.chat, &cmd, pid);
            async fn pump<R: tokio::io::AsyncRead + Unpin>(mut r: R, run: &crate::agentruns::Run) -> Vec<u8> {
                let (mut all, mut buf) = (vec![], vec![0u8; 8192]);
                while let Ok(n) = r.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    all.extend_from_slice(&buf[..n]);
                    run.push(&String::from_utf8_lossy(&buf[..n]));
                }
                all
            }
            let fut = async {
                let (a, b) = tokio::join!(pump(&mut so, live.run()), pump(&mut se, live.run()));
                let st = child.wait().await;
                (a, b, st)
            };
            match tokio::time::timeout(Duration::from_secs(secs), fut).await {
                Ok((a, b, st)) => {
                    let code = st.ok().and_then(|s| s.code()).unwrap_or(-1);
                    live.finish(Some(code));
                    let mut out = String::from_utf8_lossy(&a).into_owned();
                    let err = String::from_utf8_lossy(&b);
                    if !err.trim().is_empty() {
                        out.push_str("\n[stderr]\n");
                        out.push_str(&err);
                    }
                    // keep the end of long output: errors and summaries are usually last
                    if out.len() > max {
                        let cut = out.len() - max;
                        let cut = (cut..out.len()).find(|i| out.is_char_boundary(*i)).unwrap_or(cut);
                        out = format!("…[{} earlier characters cut]\n{}", cut, &out[cut..]);
                    }
                    Ok(format!("{}\n[exit code {code}]", out.trim_end()).into())
                }
                Err(_) => {
                    // the shell alone would end on drop; this ends what it started too
                    crate::platform::kill_tree(pid);
                    Err(format!("timed out after {secs}s and was stopped. For a long command use run_shell with background=true."))
                }
            }
        }
        _ => Err(format!("unknown tool {name}")),
    }
}

/// The exit code at the end of a `run_shell` result; None when the command did not run to its end.
pub fn shell_exit(output: &str) -> Option<i32> {
    output.rsplit_once("[exit code ")?.1.split(']').next()?.trim().parse().ok()
}

/// A finished command that exits with an error is a failed call, and says so first. The exceptions are searches and
/// comparisons, where 1 means "nothing found" or "they differ".
pub fn shell_result(cmd: &str, output: String) -> (bool, String) {
    const ONE_IS_FINE: &[&str] = &["grep", "rg", "egrep", "fgrep", "findstr", "find", "diff", "test", "["];
    let code = shell_exit(&output).unwrap_or(0);
    let last = crate::policy::parts(cmd).and_then(|p| p.last().cloned()).unwrap_or_default().to_ascii_lowercase();
    let mut w = last.split_whitespace();
    let fine = match w.next() {
        Some("git") => matches!(w.next(), Some("diff" | "grep")),
        Some(c) => ONE_IS_FINE.contains(&c),
        None => false,
    };
    if code == 0 || (code == 1 && fine) {
        (true, output)
    } else {
        (false, format!("Error: exit code {code}\n{output}"))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_command_that_exits_with_an_error_failed() {
        let r = |cmd: &str, code: i32| shell_result(cmd, format!("x\n[exit code {code}]"));
        assert!(r("npm test", 0).0);
        let (ok, text) = r("npm test", 1);
        assert!(!ok && text.starts_with("Error: exit code 1") && shell_exit(&text) == Some(1), "{text}");
        assert!(r("cd a; rg foo", 1).0 && r("git diff --quiet", 1).0, "nothing found is an answer");
        assert!(!r("rg foo", 2).0 && !r("rg foo; npm test", 1).0);
        assert_eq!(shell_exit("timed out after 5s"), None);
    }

    #[test]
    fn plan_names_are_short_and_safe() {
        assert_eq!(plan_slug("Quick fix: login!"), "quick-fix-login");
        assert_eq!(plan_slug("  ../../etc/passwd  "), "etc-passwd");
        assert_eq!(plan_slug("???"), "plan");
        assert!(plan_slug(&"a".repeat(100)).len() <= 40);
    }

    #[tokio::test]
    async fn submit_plan_saves_a_numbered_markdown_file() {
        let ws = std::env::temp_dir().join(format!("harness-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let c = ctx(&ws);
        assert!(run("submit_plan", &json!({"plan": "too short"}), &c).await.is_err());
        let a = run(
            "submit_plan",
            &json!({"title": "Add login", "plan": "## Goal
let users sign in
## Steps
1. add the form"}),
            &c,
        )
        .await
        .unwrap();
        let ui = a.ui.unwrap();
        assert_eq!(ui["plan_doc"]["rel"], ".harness/plans/01-add-login.md");
        let text = std::fs::read_to_string(ws.join(".harness/plans/01-add-login.md")).unwrap();
        assert!(
            text.starts_with(
                "# Add login

## Goal"
            ),
            "{text}"
        );
        assert!(a.text.contains(".harness/plans/01-add-login.md") && a.text.contains("wait"));
        // a second plan gets the next number, and a plan that has its own heading keeps it
        let b = run(
            "submit_plan",
            &json!({"plan": "# Rework auth
## Steps
1. do it"}),
            &c,
        )
        .await
        .unwrap();
        assert_eq!(b.ui.unwrap()["plan_doc"]["rel"], ".harness/plans/02-plan.md");
        assert!(std::fs::read_to_string(ws.join(".harness/plans/02-plan.md")).unwrap().starts_with("# Rework auth"));
        assert!(!needs_approval("submit_plan") && is_builtin("submit_plan"));
        // a revision replaces the open plan in place; a bad or outside path falls back to a new numbered file
        let r = run("submit_plan", &json!({"plan": "# Add login\n## Steps\n1. add the form, shorter", "revises": ".harness/plans/01-add-login.md"}), &c)
            .await
            .unwrap();
        assert_eq!(r.ui.unwrap()["plan_doc"]["rel"], ".harness/plans/01-add-login.md");
        assert!(std::fs::read_to_string(ws.join(".harness/plans/01-add-login.md")).unwrap().contains("shorter"));
        for bad in ["../secret.md", ".harness/plans/../x.md", ".harness/plans/missing.md"] {
            let n = run("submit_plan", &json!({"plan": "# Other\n## Steps\n1. step one", "revises": bad}), &c).await.unwrap();
            assert!(!n.ui.unwrap()["plan_doc"]["rel"].as_str().unwrap().ends_with("01-add-login.md"), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    use super::*;

    #[test]
    fn notebook_outline_lists_cells_with_json_lines() {
        let nb = serde_json::json!({
            "cells": [
                {"cell_type": "markdown", "metadata": {}, "source": ["# Load data\n", "text with a \"quote\" and ] bracket"]},
                {"cell_type": "code", "execution_count": 1, "metadata": {}, "outputs": [{"output_type": "stream", "name": "stdout", "text": ["ok\n"]}],
                 "source": ["\n", "import pandas as pd\n", "df = pd.read_csv('x.csv')"]}
            ],
            "metadata": {"language_info": {"name": "python"}},
            "nbformat": 4, "nbformat_minor": 5
        });
        let text = serde_json::to_string_pretty(&nb).unwrap();
        let o = outline(Path::new("a.ipynb"), &text);
        assert!(o.starts_with("Jupyter notebook (python), 2 cells"), "{o}");
        assert!(o.contains("cell 1 [markdown] lines 3-"), "{o}");
        assert!(o.contains("[code]") && o.contains(": import pandas as pd (1 output)"), "{o}");
        // the reported lines really are the cell's JSON
        let line2: usize = o.lines().nth(2).unwrap().split("lines ").nth(1).unwrap().split('-').next().unwrap().parse().unwrap();
        assert_eq!(text.lines().nth(line2 - 1).unwrap().trim(), "{");
        assert!(text.lines().nth(line2).unwrap().contains("cell_type"));
        // not a notebook: the regular outline
        assert!(!outline(Path::new("b.ipynb"), "{oops").starts_with("Jupyter"));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("harness_ws_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn ctx(ws: &Path) -> ToolCtx {
        ToolCtx::new(ws.to_path_buf(), Tier::Medium, None)
    }

    async fn ok(name: &str, a: Value, c: &ToolCtx) -> String {
        run(name, &a, c).await.unwrap_or_else(|e| panic!("{name} failed: {e}")).text
    }

    #[tokio::test]
    async fn an_edit_that_breaks_the_syntax_is_told_to_the_model_and_a_good_one_is_not() {
        let ws = tmp("syntax");
        let c = ctx(&ws);
        // a new file in parts: the unfinished first part is not judged, nor the appended one
        let part1 = ok("write_file", json!({"path":"m.py","content":"def f(x):\n    if x:\n        return [\n"}), &c).await;
        assert!(!part1.contains("Syntax check"), "{part1}");
        let part2 = ok("write_file", json!({"path":"m.py","content":"            1, 2,\n        ]\n    return 0\n","append":true}), &c).await;
        assert!(!part2.contains("Syntax check"), "{part2}");
        ok("read_file", json!({"path":"m.py"}), &c).await;
        // a good edit says nothing extra
        let good = ok("edit_file", json!({"path":"m.py","old_string":"return 0","new_string":"return 3"}), &c).await;
        assert!(!good.contains("Syntax check"), "{good}");
        // a bad one is told, with the line, after the usual summary and diff
        let bad = ok("edit_file", json!({"path":"m.py","old_string":"def f(x):","new_string":"def f(x:"}), &c).await;
        assert!(bad.starts_with("Edited m.py"), "{bad}");
        assert!(bad.contains("Syntax check (python): m.py has") && bad.contains("line 1:"), "{bad}");
        // the file was written all the same: the check informs, it does not refuse
        assert!(std::fs::read_to_string(ws.join("m.py")).unwrap().contains("def f(x:"));
        // fixing it is silent, and a whole-file write that breaks it again is told
        let fixed = ok("edit_file", json!({"path":"m.py","old_string":"def f(x:","new_string":"def f(x):"}), &c).await;
        assert!(!fixed.contains("Syntax check"), "{fixed}");
        ok("read_file", json!({"path":"m.py"}), &c).await;
        let over = ok("write_file", json!({"path":"m.py","content":"def f(x):\n    return (1 +\n\nx = 2\n","overwrite":true}), &c).await;
        assert!(over.contains("Syntax check"), "{over}");
        // a text file is not code
        let txt = ok("write_file", json!({"path":"n.txt","content":"def f(:\n"}), &c).await;
        assert!(!txt.contains("Syntax check"), "{txt}");
    }

    #[test]
    fn confines_paths() {
        let ws = tmp("conf");
        assert!(resolve(&ws, "a/b.txt").is_ok());
        assert!(resolve(&ws, "new_dir/new.txt").is_ok());
        assert!(resolve(&ws, "../x").is_err());
        assert!(resolve(&ws, "a/../../x").is_err());
        assert!(resolve(&ws, "C:\\Windows\\win.ini").is_err());
        assert!(resolve(&ws, ws.join("ok.txt").to_str().unwrap()).is_ok());
    }

    #[tokio::test]
    async fn write_read_edit_grep_shell() {
        let ws = tmp("rw");
        let c = ctx(&ws);
        ok("write_file", json!({"path":"d/hello.txt","content":"one\ntwo\nthree\n"}), &c).await;
        let r = ok("read_file", json!({"path":"d/hello.txt"}), &c).await;
        assert!(r.contains("lines 1-3 of 3") && r.contains("    2\ttwo"), "{r}");
        // a repeat read of the same unchanged range doesn't resend the content
        assert!(ok("read_file", json!({"path":"d/hello.txt"}), &c).await.contains("unchanged"));
        ok("write_file", json!({"path":"d/chunks.txt","content":"A\n"}), &c).await;
        ok("write_file", json!({"path":"d/chunks.txt","content":"B\n","append":true}), &c).await;
        assert_eq!(std::fs::read_to_string(ws.join("d/chunks.txt")).unwrap(), "A\nB\n");
        let e = ok("edit_file", json!({"path":"d/hello.txt","old_string":"two","new_string":"2"}), &c).await;
        assert!(e.contains("+1 -1") && e.contains("+2"), "{e}");
        let g = ok("grep", json!({"pattern":"^2$"}), &c).await;
        assert!(g.contains("hello.txt:2"), "{g}");
        assert!(run("edit_file", &json!({"path":"d/hello.txt","old_string":"zzz","new_string":"y"}), &c).await.is_err());
        let o = ok("run_shell", json!({"command":"Write-Output hi"}), &c).await;
        assert!(o.contains("hi") && o.contains("exit code 0"), "{o}");
        assert!(run("read_file", &json!({"path":"..\\evil"}), &c).await.is_err());
    }

    #[tokio::test]
    async fn write_guard_protects_unread_files() {
        let ws = tmp("guard");
        std::fs::write(ws.join("big.rs"), "fn main() {}\n").unwrap();
        let c = ctx(&ws);
        let e = run("write_file", &json!({"path":"big.rs","content":"x"}), &c).await.unwrap_err();
        assert!(e.contains("already exists"), "{e}");
        ok("read_file", json!({"path":"big.rs"}), &c).await;
        ok("write_file", json!({"path":"big.rs","content":"x\n","overwrite":true}), &c).await;
        assert_eq!(std::fs::read_to_string(ws.join("big.rs")).unwrap(), "x\n");
    }

    #[tokio::test]
    async fn edit_tolerates_gutters_whitespace_and_indent() {
        let ws = tmp("fuzzy");
        let f = ws.join("a.py");
        std::fs::write(&f, "def f():\r\n    x = 1  \r\n    return x\r\n").unwrap();
        let c = ctx(&ws);
        // copied from read_file output, with line numbers
        ok("edit_file", json!({"path":"a.py","old_string":"    2\t    x = 1  ","new_string":"    2\t    x = 2  "}), &c).await;
        // trailing spaces missing in old_string
        ok("edit_file", json!({"path":"a.py","old_string":"    x = 2\n    return x","new_string":"    x = 3\n    return x"}), &c).await;
        // indentation lost by the model: matched and re-indented
        let out = ok("edit_file", json!({"path":"a.py","old_string":"return x","new_string":"return x + 1"}), &c).await;
        assert!(!out.contains("re-indented"), "exact substring should match first: {out}");
        let out = ok("edit_file", json!({"path":"a.py","old_string":"x = 3\nreturn x + 1","new_string":"y = 3\nreturn y"}), &c).await;
        assert!(out.contains("re-indented"), "{out}");
        // CRLF preserved throughout
        assert_eq!(std::fs::read(&f).unwrap(), b"def f():\r\n    y = 3\r\n    return y\r\n");
    }

    #[tokio::test]
    async fn edit_failures_point_at_the_right_place() {
        let ws = tmp("hint");
        std::fs::write(ws.join("m.rs"), "fn a() {\n    let v = compute(1, 2);\n    v\n}\nfn b() {}\nfn b() {}\n").unwrap();
        let c = ctx(&ws);
        let e = run("edit_file", &json!({"path":"m.rs","old_string":"let v = compute(1, 3);\n    v","new_string":"z"}), &c).await.unwrap_err();
        assert!(e.contains("Closest text is at lines") && e.contains("compute(1, 2)"), "{e}");
        let e = run("edit_file", &json!({"path":"m.rs","old_string":"fn b() {}","new_string":"fn c() {}"}), &c).await.unwrap_err();
        assert!(e.contains("matches 2 places (lines 5, 6)"), "{e}");
        // multi-edit is all-or-nothing
        let before = std::fs::read_to_string(ws.join("m.rs")).unwrap();
        let e = run("edit_file", &json!({"path":"m.rs","edits":[{"old_string":"fn a()","new_string":"fn a2()"},{"old_string":"nope","new_string":"x"}]}), &c)
            .await
            .unwrap_err();
        assert!(e.starts_with("edit 2:") && e.contains("No edits were applied"), "{e}");
        assert_eq!(std::fs::read_to_string(ws.join("m.rs")).unwrap(), before);
        ok(
            "edit_file",
            json!({"path":"m.rs","edits":[{"old_string":"fn a()","new_string":"fn a2()"},{"old_string":"compute(1, 2)","new_string":"compute(3, 4)"}]}),
            &c,
        )
        .await;
        let t = std::fs::read_to_string(ws.join("m.rs")).unwrap();
        assert!(t.contains("fn a2()") && t.contains("compute(3, 4)"));
    }

    #[tokio::test]
    async fn an_edit_without_a_path_goes_to_the_file_just_read_and_says_so() {
        let ws = tmp("nopath");
        std::fs::write(ws.join("a.py"), "x = 1\ny = 2\n").unwrap();
        std::fs::write(ws.join("b.py"), "x = 1\nz = 3\n").unwrap();
        let c = ctx(&ws);
        // nothing read or changed yet: no guess, and the error says what the call had and what it needs
        let e = run("edit_file", &json!({"old_string":"x = 1","new_string":"x = 9"}), &c).await.unwrap_err();
        assert!(e.contains("needs `path`") && e.contains("old_string, new_string"), "{e}");
        let e = run("edit_file", &json!({"run_shell":"python -c 1"}), &c).await.unwrap_err();
        assert!(e.contains("This call had: run_shell"), "{e}");
        // after reading b.py, a pathless edit means b.py, and the result says it was not told
        ok("read_file", json!({"path":"b.py"}), &c).await;
        let out = ok("edit_file", json!({"old_string":"z = 3","new_string":"z = 4"}), &c).await;
        assert!(out.contains("no path was given: edited b.py"), "{out}");
        assert!(std::fs::read_to_string(ws.join("b.py")).unwrap().contains("z = 4"));
        assert!(std::fs::read_to_string(ws.join("a.py")).unwrap().contains("y = 2"), "the other file is untouched");
        // a wrong guess changes nothing: the text is not in the file it fell on
        let e = run("edit_file", &json!({"old_string":"y = 2","new_string":"y = 7"}), &c).await.unwrap_err();
        assert!(e.contains("not found"), "{e}");
        assert!(std::fs::read_to_string(ws.join("a.py")).unwrap().contains("y = 2"));
    }

    #[tokio::test]
    async fn edits_may_name_their_fields_old_text_and_new_text() {
        let ws = tmp("alias");
        std::fs::write(ws.join("m.txt"), "one\ntwo\n").unwrap();
        let c = ctx(&ws);
        ok("edit_file", json!({"path":"m.txt","edits":[{"old_text":"one","new_text":"1"}]}), &c).await;
        ok("edit_file", json!({"path":"m.txt","old_text":"two","new_text":"2"}), &c).await;
        assert_eq!(std::fs::read_to_string(ws.join("m.txt")).unwrap(), "1\n2\n");
        // an edit with only one half still says what is needed
        let e = run("edit_file", &json!({"path":"m.txt","edits":[{"old_string":"1"}]}), &c).await.unwrap_err();
        assert!(e.contains("needs `path`") && e.contains("old_string"), "{e}");
    }

    #[tokio::test]
    async fn a_near_miss_on_a_long_block_points_to_edit_lines_with_the_numbers() {
        let ws = tmp("nearmiss");
        let body: String = (1..=40).map(|i| format!("    step_{i}()\n")).collect();
        std::fs::write(ws.join("m.py"), format!("def run():\n{body}")).unwrap();
        let c = ctx(&ws);
        // a 30-line old_string with one line wrong
        let mut old: Vec<String> = (1..=30).map(|i| format!("    step_{i}()")).collect();
        old[12] = "    step_13_typo()".into();
        let e = run("edit_file", &json!({"path":"m.py","old_string":old.join("\n"),"new_string":"pass"}), &c).await.unwrap_err();
        assert!(e.contains("call edit_lines with start=") && e.contains("end="), "{e}");
        assert!(e.contains("use only the lines that change"), "a long old_string is told to be shorter: {e}");
        // a short one gets the numbers but not the lecture
        let e = run("edit_file", &json!({"path":"m.py","old_string":"    step_2()\n    step_3_typo()","new_string":"x"}), &c).await.unwrap_err();
        assert!(e.contains("call edit_lines with start=") && !e.contains("use only the lines that change"), "{e}");
    }

    /// A PNG header for a 2x1 picture: enough for the signature and the size (not a picture a viewer could draw).
    fn tiny_png() -> Vec<u8> {
        let mut b = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 2, 0, 0, 0, 1];
        b.extend_from_slice(&[8, 2, 0, 0, 0]);
        b
    }

    #[tokio::test]
    async fn read_file_shows_a_picture_to_a_model_that_can_see_and_describes_it_to_one_that_cannot() {
        let ws = tmp("img");
        std::fs::write(ws.join("shot.png"), tiny_png()).unwrap();
        // can see: the picture is kept as a file and the tool result names it; the picture is not in the text
        let c = ToolCtx::new(ws.clone(), Tier::Medium, None).with_chat("img-chat").with_vision(true);
        let out = run("read_file", &json!({"path":"shot.png"}), &c).await.unwrap();
        assert!(out.text.contains("shot.png · picture · 1 KB, 2x1") && out.text.contains("follows in the next message"), "{}", out.text);
        let name = out.ui.as_ref().unwrap()["shots"][0].as_str().unwrap().to_string();
        assert!(crate::shots::data_url(&c.ws, "img-chat", &name).unwrap().starts_with("data:image/png;base64,"));
        crate::shots::delete_chat(&c.ws, "img-chat");
        // cannot see: told so, nothing kept
        let blind = ToolCtx::new(ws.clone(), Tier::Medium, None).with_chat("img-chat2");
        let out = run("read_file", &json!({"path":"shot.png"}), &blind).await.unwrap();
        assert!(out.text.contains("cannot read images") && out.ui.is_none(), "{}", out.text);
        // not read as text: no garbage characters
        assert!(!out.text.contains('\u{fffd}'));
    }

    #[tokio::test]
    async fn the_screenshot_tool_refuses_bad_addresses_and_looks_at_a_workspace_page() {
        let ws = tmp("look");
        std::fs::write(ws.join("page.html"), "<!doctype html><title>Tool test</title><h1>Hello tool</h1><script>console.log('from the tool test')</script>")
            .unwrap();
        let c = ToolCtx::new(ws.clone(), Tier::Medium, None).with_chat("look-chat").with_vision(true);
        for bad in ["chrome://settings", "file:///C:/Windows/win.ini", "../../secret.html", ""] {
            // with no browser the answer is "none found"; with one it is the address that is refused: either way it does not open
            assert!(run("screenshot", &json!({"url": bad}), &c).await.is_err(), "{bad:?} must not open");
        }
        assert!(run("screenshot", &json!({}), &c).await.is_err(), "url is required");
        if crate::browser::find().is_none() {
            return;
        }
        let out = run("screenshot", &json!({"url":"page.html","width":500,"height":300}), &c).await.unwrap();
        assert!(out.text.contains("Title: \"Tool test\"") && out.text.contains("Hello tool") && out.text.contains("from the tool test"), "{}", out.text);
        assert!(out.text.contains("A picture of the page follows"), "{}", out.text);
        let name = out.ui.unwrap()["shots"][0].as_str().unwrap().to_string();
        assert!(crate::shots::data_url(&c.ws, "look-chat", &name).is_some());
        crate::shots::delete_chat(&c.ws, "look-chat");
        // a model that cannot see gets the text, longer, and no picture
        let blind = ToolCtx::new(ws.clone(), Tier::Medium, None).with_chat("look-chat2");
        let out = run("screenshot", &json!({"url":"page.html"}), &blind).await.unwrap();
        assert!(out.ui.is_none() && out.text.contains("Hello tool") && !out.text.contains("A picture of the page"), "{}", out.text);
    }

    /// The loop the model is told to follow, on Harness's own frontend: start the dev server, look at it with the tool at a
    /// phone size. Needs Node and an installed browser; run by hand with
    /// `cargo test live_screenshot_of_a_dev_server -- --ignored --nocapture` (HARNESS_LIVE_SHOT=<png> keeps the picture).
    #[tokio::test]
    #[ignore]
    async fn live_screenshot_of_a_dev_server() {
        struct Dev(std::process::Child);
        impl Drop for Dev {
            fn drop(&mut self) {
                crate::platform::kill_tree(self.0.id());
                let _ = self.0.wait();
            }
        }
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
        let npx = if cfg!(windows) { "npx.cmd" } else { "npx" };
        let child = std::process::Command::new(npx)
            .args(["vite", "--port", "5197", "--strictPort"])
            .current_dir(&app)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let _dev = Dev(child);
        let mut up = false;
        for _ in 0..120 {
            // Vite listens on ::1 only on some machines: try both, briefly
            let reach = |a: &str| {
                a.parse::<std::net::SocketAddr>().is_ok_and(|s| std::net::TcpStream::connect_timeout(&s, std::time::Duration::from_millis(300)).is_ok())
            };
            if reach("127.0.0.1:5197") || reach("[::1]:5197") {
                up = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        assert!(up, "the dev server did not come up");
        let ws = tmp("live");
        let c = ToolCtx::new(ws, Tier::Medium, None).with_chat("live-ui").with_vision(true);
        let t = std::time::Instant::now();
        let out = run("screenshot", &json!({"url":"localhost:5197","width":390,"height":844,"wait_ms":2500}), &c).await.unwrap_or_else(|e| panic!("{e}"));
        println!("took {:?}\n{}", t.elapsed(), out.text);
        let name = out.ui.unwrap()["shots"][0].as_str().unwrap().to_string();
        let url = crate::shots::data_url(&c.ws, "live-ui", &name).unwrap();
        if let Ok(path) = std::env::var("HARNESS_LIVE_SHOT") {
            std::fs::write(path, crate::shots::decode_b64(url.split(',').nth(1).unwrap()).unwrap()).unwrap();
        }
        crate::shots::delete_chat(&c.ws, "live-ui");
    }

    #[tokio::test]
    async fn edit_lines_needs_fresh_read_and_reports_shift() {
        let ws = tmp("lines");
        std::fs::write(ws.join("l.txt"), "1\n2\n3\n4\n").unwrap();
        let c = ctx(&ws);
        assert!(run("edit_lines", &json!({"path":"l.txt","start":2,"end":2,"new_text":"x"}), &c).await.unwrap_err().contains("read_file"));
        ok("read_file", json!({"path":"l.txt"}), &c).await;
        let o = ok("edit_lines", json!({"path":"l.txt","start":2,"end":3,"new_text":"a\nb\nc\n"}), &c).await;
        assert!(o.contains("moved by +1"), "{o}");
        assert_eq!(std::fs::read_to_string(ws.join("l.txt")).unwrap(), "1\na\nb\nc\n4\n");
        // insert before line 1, then delete the last line; own edits keep the file "seen"
        ok("edit_lines", json!({"path":"l.txt","start":1,"end":0,"new_text":"top"}), &c).await;
        ok("edit_lines", json!({"path":"l.txt","start":6,"end":6,"new_text":""}), &c).await;
        assert_eq!(std::fs::read_to_string(ws.join("l.txt")).unwrap(), "top\n1\na\nb\nc\n");
        // an outside change invalidates line numbers
        std::fs::write(ws.join("l.txt"), "changed\n").unwrap();
        assert!(run("edit_lines", &json!({"path":"l.txt","start":1,"end":1,"new_text":"y"}), &c).await.is_err());
        assert!(run("edit_lines", &json!({"path":"l.txt","start":5,"end":9,"new_text":"y"}), &c).await.is_err());
    }

    #[tokio::test]
    async fn the_agent_may_replace_its_own_file_but_not_one_changed_since() {
        let ws = tmp("ownwrite");
        ok("write_file", json!({"path":"dbg.py","content":"print(1)\n"}), &ctx(&ws)).await;
        // a later run (a new context that never read it) replaces it directly
        ok("write_file", json!({"path":"dbg.py","content":"print(2)\n"}), &ctx(&ws)).await;
        assert_eq!(std::fs::read_to_string(ws.join("dbg.py")).unwrap(), "print(2)\n");
        // someone edits it: back to read-first
        std::fs::write(ws.join("dbg.py"), "print('mine')\n").unwrap();
        let e = run("write_file", &json!({"path":"dbg.py","content":"print(3)\n"}), &ctx(&ws)).await.unwrap_err();
        assert!(e.contains("already exists"), "{e}");
    }

    #[tokio::test]
    async fn code_map_tool_runs_and_sees_edits() {
        let ws = tmp("codemap");
        std::fs::write(ws.join("a.py"), "def alpha():\n    return beta()\n").unwrap();
        std::fs::write(ws.join("b.py"), "def beta():\n    return 1\n").unwrap();
        let c = ctx(&ws);
        assert!(is_builtin("code_map") && !needs_approval("code_map"));
        assert!(ok("code_map", json!({"action":"find","name":"beta"}), &c).await.contains("b.py:1"));
        assert!(ok("code_map", json!({"action":"refs","name":"beta"}), &c).await.contains("a.py:2: return beta()"));
        // an agent edit shows up in the next query without waiting for a rescan
        ok("edit_file", json!({"path":"b.py","old_string":"def beta():","new_string":"def gamma():"}), &c).await;
        assert!(ok("code_map", json!({"action":"find","name":"gamma"}), &c).await.contains("b.py:1"));
        // read_file outline uses the parser for known languages and the regex for the rest
        std::fs::write(ws.join("n.md"), "# Title\ntext\n## Sub\n").unwrap();
        let o = ok("read_file", json!({"path":"n.md","outline":true}), &c).await;
        assert!(o.contains("1\t# Title") && o.contains("3\t## Sub"), "{o}");
    }

    #[tokio::test]
    async fn outline_move_delete_and_preview() {
        let ws = tmp("misc");
        std::fs::write(ws.join("s.rs"), "use x;\npub fn alpha() {}\nstruct B;\nimpl B {\n    fn c(&self) {}\n}\n").unwrap();
        let c = ToolCtx::new(ws.clone(), Tier::Large, None);
        let o = ok("read_file", json!({"path":"s.rs","outline":true}), &c).await;
        assert!(o.contains("2\tpub fn alpha") && o.contains("5\t    fn c") && !o.contains("use x"), "{o}");
        let p = plan("edit_file", &json!({"path":"s.rs","old_string":"alpha","new_string":"beta"}), &c).unwrap().preview();
        assert_eq!((p["added"].as_u64(), p["removed"].as_u64()), (Some(1), Some(1)));
        assert!(p["diff"].as_str().unwrap().contains("+pub fn beta"));
        ok("move_file", json!({"from":"s.rs","to":"sub/t.rs"}), &c).await;
        assert!(ws.join("sub/t.rs").exists() && !ws.join("s.rs").exists());
        ok("delete_file", json!({"path":"sub/t.rs"}), &c).await;
        assert!(!ws.join("sub/t.rs").exists());
        assert!(schemas(Tier::Small).iter().all(|s| s["function"]["name"] != "move_file"));
    }

    #[tokio::test]
    async fn plan_tool_normalises_statuses() {
        let ws = tmp("plan");
        let c = ctx(&ws);
        let o = run(
            "update_plan",
            &json!({"steps":[{"step":"read","status":"completed"},{"step":"fix","status":"in progress"},{"step":"test","status":"todo"}]}),
            &c,
        )
        .await
        .unwrap();
        assert_eq!(o.text, "Plan updated: 1/3 done. Next: fix");
        assert_eq!(o.ui.unwrap()["plan"][1]["status"], "in_progress");
        assert!(run("update_plan", &json!({"steps":[]}), &c).await.is_err());
    }

    #[test]
    fn the_apps_own_data_in_a_workspace_is_off_limits() {
        assert!(is_app_data(Path::new(r"D:\proj\.harness\chats\c1.json")));
        assert!(is_app_data(Path::new(r"D:\proj\.harness\kvcache\slots\x.bin")));
        assert!(is_app_data(Path::new("/p/.HARNESS/Chats/index.json")));
        assert!(!is_app_data(Path::new(r"D:\proj\.harness\plans\01-plan.md")), "plans are the agent's to write");
        assert!(!is_app_data(Path::new(r"D:\proj\src\chats\list.ts")), "a project folder named chats is not it");
    }

    #[test]
    fn a_rewrite_that_reproduces_the_file_is_taken_as_knowing_it() {
        let old: String = (1..=20).map(|i| format!("    let value_{i} = compute({i});\n")).collect();
        // an improved version of the same file: most lines are the same
        let improved: String = (1..=20)
            .map(|i| if i % 4 == 0 { format!("    let renamed_{i} = compute({i}) + 1;\n") } else { format!("    let value_{i} = compute({i});\n") })
            .collect();
        assert!(reproduces_much_of(&old, &improved), "15 of 20 lines are the same");
        // indentation does not matter
        assert!(reproduces_much_of(&old, &old.replace("    ", "\t")));
        // a different file
        let other: String = (1..=20).map(|i| format!("print('something else entirely {i}')\n")).collect();
        assert!(!reproduces_much_of(&old, &other));
        // a few shared lines are not enough
        let few = format!("{}{other}", (1..=4).map(|i| format!("    let value_{i} = compute({i});\n")).collect::<String>());
        assert!(!reproduces_much_of(&old, &few));
        // a tiny file proves nothing: it is refused as before (writing it again is cheap)
        assert!(!reproduces_much_of("a = 1\nb = 2\n", "a = 1\nb = 2\nc = 3\n"));
    }

    #[tokio::test]
    async fn write_file_replaces_a_file_it_clearly_knows_but_refuses_a_stranger() {
        let ws = tmp("wf_known");
        let c = ctx(&ws);
        let old: String = (1..=20).map(|i| format!("    let value_{i} = compute({i});\n")).collect();
        std::fs::write(ws.join("calc.rs"), &old).unwrap();
        // not read in this run, no overwrite flag, but the content is the file with changes: accepted
        let improved: String = old.replace("value_3", "renamed_3").replace("value_7", "renamed_7");
        let r = ok("write_file", json!({"path": "calc.rs", "content": improved}), &c).await;
        assert!(!r.contains("already exists"), "{r}");
        assert!(std::fs::read_to_string(ws.join("calc.rs")).unwrap().contains("renamed_7"));
        // a file the model has not seen, and content that has nothing to do with it: refused, with the way forward
        std::fs::write(ws.join("other.rs"), &old).unwrap();
        let unrelated: String = (1..=20).map(|i| format!("fn unrelated_{i}() {{}}\n")).collect();
        let e = run("write_file", &json!({"path": "other.rs", "content": unrelated}), &c).await.expect_err("refused");
        assert!(e.contains("already exists"), "{e}");
        assert_eq!(std::fs::read_to_string(ws.join("other.rs")).unwrap(), old, "the file is untouched");
    }
}
