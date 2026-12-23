//! The chat/agent loop: stream a completion, run requested tools (with approval), repeat.
use crate::util::LockExt;
use crate::{batch, checkpoint, context, engine::Engine, mcp::Mcp, playwright, policy, shellview, shots, toolparse, tools, trace};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{oneshot, Notify};

#[derive(Default)]
pub struct Agent {
    runs: Mutex<HashMap<String, Arc<RunCtl>>>,
    perms: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    /// questions the model asked the user (ask_user), waiting for an answer
    asks: Mutex<HashMap<String, oneshot::Sender<String>>>,
    always: Mutex<HashSet<(String, String)>>,
}

#[derive(Default)]
pub(crate) struct RunCtl {
    cancelled: AtomicBool,
    notify: Notify,
    /// no user is watching (evals): approvals are denied instead of waiting for a click
    headless: bool,
    /// every message the run produced, for headless callers
    transcript: Mutex<Vec<Value>>,
    /// notes the user sent while the run was working, read before the next model turn
    /// notes from the user (text, and the skill picked with "/name")
    nudges: Mutex<Vec<(String, Option<String>)>>,
    /// the chat the run answers in (background tasks report to it)
    chat_id: String,
    /// results of background tasks that ended during the run: (task id, message), read before the next model turn
    notes: Mutex<Vec<(String, Value)>>,
}

/// A background task ended: give its result to the run going on in its chat, if there is one. The task counts as
/// delivered only when that run has read it; if the run ends first, the app picks it up with `bg_take`.
pub fn offer_note(app: &AppHandle, chat_id: &str, task_id: &str, note: Value) {
    let agent = app.state::<Agent>();
    let runs = agent.runs.lk();
    if let Some(ctl) = runs.values().find(|c| !c.headless && c.chat_id == chat_id && !c.is_cancelled()) {
        ctl.notes.lk().push((task_id.to_string(), note));
    }
}

fn emit_msg(app: &AppHandle, ctl: &RunCtl, run_id: &str, m: &Value) {
    ctl.transcript.lk().push(m.clone());
    ev(app, run_id, "message", json!({ "message": m }));
}

impl RunCtl {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

#[derive(Deserialize, Clone)]
pub struct RunArgs {
    pub run_id: String,
    pub chat_id: String,
    /// OpenAI-format history (user/assistant/tool messages), without the system prompt
    pub messages: Vec<Value>,
    pub workspace: String,
    pub system_prompt: String,
    pub temperature: f32,
    pub max_turns: u32,
    pub auto_approve: bool,
    pub use_tools: bool,
    /// extra top-level request fields (e.g. chat_template_kwargs)
    pub extra: Option<Value>,
    /// restore point for file changes made while answering this message
    #[serde(default)]
    pub checkpoint_id: Option<String>,
    /// force the code map on or off (evals); None follows the setting
    #[serde(default)]
    pub code_map: Option<bool>,
    /// "plan": read-only tools, and the plan is saved for the user to approve
    #[serde(default)]
    pub mode: Option<String>,
    /// commands: "ask", "allowlist" or "auto" (the switch under the message box); None follows the settings
    #[serde(default)]
    pub run_mode: Option<String>,
    /// check its own work before finishing (evals); None follows the setting
    #[serde(default)]
    pub verify: Option<bool>,
    /// this chat's prompt cache on disk: "on", "off", or None to follow the setting (slotcache.rs)
    #[serde(default)]
    pub kv_cache: Option<String>,
}

/// What may run without asking (Cursor's auto-run mode and protections).
pub struct Gate<'a> {
    pub run_mode: &'a str,
    pub protect_external: bool,
    pub protect_delete: bool,
    pub protect_dotfiles: bool,
    pub protect_mcp: bool,
    pub ask_file_edits: bool,
}

/// One tool call, as the gate sees it.
#[derive(Default)]
pub struct CallFacts<'a> {
    pub name: &'a str,
    pub builtin: bool,
    /// may change something (file tools, commands, MCP tools not marked read-only)
    pub risky: bool,
    /// why it reaches outside the workspace
    pub outside: Option<&'a str>,
    pub dangerous: bool,
    pub dotfile: bool,
    /// the user allowed this tool for the chat or workspace
    pub allowed: bool,
    /// the command is on the allow list
    pub listed: bool,
    /// runs code the model wrote inside a browser: asks every time, whatever the mode or earlier answers
    pub always_ask: bool,
    /// worth a question even when commands run by themselves (policy::caution)
    pub caution: Option<&'a str>,
}

impl Gate<'_> {
    /// None: run without asking. Some(warning): ask the user first ("" when there is nothing special to say).
    pub fn check(&self, c: &CallFacts) -> Option<String> {
        if c.always_ask {
            return Some("This runs code the model wrote inside the browser page. It asks every time, even when everything else runs without asking.".into());
        }
        if let Some(why) = c.outside.filter(|_| self.protect_external) {
            return Some(format!("This reaches outside the workspace: {why}."));
        }
        if c.dangerous {
            return Some("This command can change things outside the workspace or can't be undone. Read it carefully.".into());
        }
        if !c.risky {
            return None;
        }
        if c.dotfile && self.protect_dotfiles && c.name != "delete_file" {
            return Some("This changes a dotfile (settings or secrets such as .env or .git).".into());
        }
        if c.allowed {
            return None;
        }
        if c.builtin && tools::is_file_edit(c.name) {
            return self.ask_file_edits.then(String::new);
        }
        if c.name == "delete_file" {
            return self.protect_delete.then(String::new);
        }
        if c.name == "run_shell" {
            return match self.run_mode {
                "auto" => c.caution.filter(|_| !c.listed).map(String::from),
                "allowlist" if c.listed => None,
                _ => Some(c.caution.unwrap_or_default().to_string()),
            };
        }
        if !c.builtin {
            return (self.protect_mcp || self.run_mode != "auto").then(String::new);
        }
        Some(String::new())
    }
}

/// A path with a part that starts with a dot (.env, .git/config, .vscode/settings.json).
fn is_dotfile(path: &str) -> bool {
    path.split(['/', '\\']).any(|p| p.len() > 1 && p.starts_with('.') && p != "..")
}

/// Told to the model in plan mode (part of the system prompt, so it stays the same on every turn).
pub const PLAN_PROMPT: &str = "PLAN MODE: you cannot change code or run commands in this mode (the only file you may edit is the plan document itself). Use the read-only tools to look at the code, then call submit_plan with the plan: it is saved as a document the user reads, edits and approves. Do not write the plan as chat text and do not start the work. If the request is too vague to plan, ask your questions first. Write the plan in Markdown with these sections, short and specific:\n## Goal\none or two sentences.\n## Changes\neach file by path, and what changes in it.\n## Steps\nnumbered, in the order you would do them, each with how to check it works.\n## Risks and questions\nanything the user should decide.";

/// The plan the user has open: the newest submit_plan result, unless an approval came after it (then it is being built).
fn open_plan(messages: &[Value]) -> Option<String> {
    for m in messages.iter().rev() {
        if m["role"] == "user" && m["ui"]["approval"].is_object() {
            return None;
        }
        if let Some(rel) = m["ui"]["plan_doc"]["rel"].as_str() {
            return Some(rel.to_string());
        }
    }
    None
}

/// The tools plan mode may use, on the plan document only.
const PLAN_EDIT_TOOLS: [&str; 2] = ["edit_file", "edit_lines"];

/// A plan document: `.harness/plans/<name>.md`, relative to the workspace, nothing above or below that folder.
fn is_plan_file(path: &str) -> bool {
    let p = path.trim().replace('\\', "/");
    let p = p.strip_prefix("./").unwrap_or(&p);
    p.strip_prefix(".harness/plans/").is_some_and(|n| !n.is_empty() && !n.contains('/') && !n.contains("..") && n.ends_with(".md"))
}

/// Plan mode with a plan already on the user's screen: their message is about that plan.
fn revise_prompt(rel: &str) -> String {
    format!("The user already has a plan open: {rel}. Their message is about that plan. Read the file first (they may have edited it). If they want it changed, change the file itself with edit_file or edit_lines (path \"{rel}\"): touch only what they asked for and leave the rest as it is. Rewrite it with submit_plan (revises=\"{rel}\") only when most of it changes. If they only ask a question, answer it in text and leave the plan alone. If it is a different task, make a new plan for it. Never start the work: the user presses Build when the plan is right.")
}

/// Told to the model in every mode that has tools: asking for a plan must not start the work.
pub const PLAN_REQUEST_HINT: &str = "When the user asks you to plan something, or before a large or risky change, look at the code with the read-only tools, then call submit_plan and stop. Start the work only after the user approves the plan; the approval message names the plan file, which you read first because the user may have edited it. After approval, track progress with update_plan.";

/// Ask mode: questions and explanations, nothing changes.
pub const ASK_PROMPT: &str = "Ask mode: answer the user's questions and explain the code. You can only look: read files, search, list folders, use the code map. You cannot change files or run commands. When the user wants a change, explain it and show the code in your answer, and tell them to switch to Agent mode (or press Build after a plan) to have it made.";

/// In plan and ask mode: tools that only read. Everything that changes files, runs commands or may have side effects is hidden.
pub fn plan_mode_allows(name: &str, mcp_read_only: &HashSet<String>) -> bool {
    if tools::is_builtin(name) {
        !tools::needs_approval(name) && name != "update_plan" && name != "task_stop"
    } else {
        mcp_read_only.contains(name)
    }
}

/// The server and tool an `mcp_call` names.
fn target(args: &Value) -> (&str, &str) {
    (args["server"].as_str().unwrap_or(""), args["tool"].as_str().unwrap_or(""))
}

/// A tool of an optional server that only looks: its own read-only hint, or the browser tools that only look.
fn lazy_read_only(mcp: &Mcp, server: &str, tool: &str) -> bool {
    mcp.tool(server, tool).is_some_and(|t| t.read_only) || playwright::is_read_only(tool)
}

/// A browser tool told the model it saved a picture to a file (`[Screenshot of viewport](./shot1.png)`). Such a file is in
/// the browser server's own folder, not in the workspace, so read_file, glob and a search of the disk find nothing: a model
/// that is not told hunts for it (seven calls and half a minute, in one chat). Say where it is and what to do instead.
fn saved_picture_note(text: &str, no_picture_came_back: bool, vision: bool) -> Option<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)\[(?:screenshot|image|picture)[^\]]*\]\(\.?/?[^)\s]+\.(?:png|jpe?g|webp)\)").unwrap());
    if !no_picture_came_back {
        return None;
    }
    let link = re.find(text)?.as_str();
    // saved in the project (playwright::in_project): read_file shows it
    let path = link.rsplit_once("](")?.1.trim_end_matches(')').trim_start_matches("./").replace('\\', "/");
    if vision && path.starts_with(playwright::OUT_DIR) {
        return Some(format!("[Harness: the picture is saved as {path}; read_file with that path shows it.]"));
    }
    let browser = crate::store::data_dir().join("browser");
    let next = if vision {
        "Call browser_take_screenshot again without a filename to get the picture itself, or use the screenshot tool"
    } else {
        "The loaded model cannot read images anyway: use browser_snapshot (the page as text) instead"
    };
    Some(format!(
        "[Harness: that picture was saved to a file in the browser server's own folder ({}), not in your workspace, so read_file and glob will not find it: do not search for it. {next}.]",
        browser.display()
    ))
}

/// What an MCP tool returned, as a tool message: its text, and its pictures kept as files for the next request
/// (see shots.rs). The picture itself is not put in the tool message.
fn mcp_result(o: crate::mcp::CallOut, ws: &str, chat: &str, vision: bool, max_out: usize) -> (bool, String, Option<Value>) {
    let mut text = trunc_out(o.text, max_out);
    if let Some(note) = saved_picture_note(&text, o.images.is_empty(), vision) {
        text.push_str("\n\n");
        text.push_str(&note);
    }
    if let Some(note) = playwright::console_hint(&text) {
        text.push_str("\n\n");
        text.push_str(&note);
    }
    let mut names: Vec<String> = vec![];
    if !o.images.is_empty() {
        if !vision {
            text.push_str(&format!(
                "\n[{} picture(s) not shown: the loaded model cannot read images. Use a tool that returns text instead, such as a page snapshot.]",
                o.images.len()
            ));
        }
        for im in o.images.iter().filter(|_| vision) {
            match shots::save(std::path::Path::new(ws), chat, &im.mime, &im.data) {
                Ok(n) => names.push(n),
                Err(e) => text.push_str(&format!("\n[a picture was not kept: {e}]")),
            }
        }
        if !names.is_empty() {
            text.push_str(&format!(
                "\n[{} picture(s) returned: they follow in the next message while they are among the latest {}.]",
                names.len(),
                shots::KEEP
            ));
        }
    }
    (true, text, (!names.is_empty()).then(|| json!({"shots": names})))
}

#[derive(Default, Debug)]
pub struct Assembler {
    pub content: String,
    pub reasoning: String,
    pub calls: BTreeMap<usize, (String, String, String)>, // index -> (id, name, args)
    pub finish: Option<String>,
    pub completion_tokens: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub server_tok_s: Option<f64>,
    /// llama.cpp `timings`: prompt tokens evaluated this turn, ms spent on them, tokens reused from the KV cache
    pub prompt_n: Option<u64>,
    pub prompt_ms: Option<f64>,
    pub cache_n: Option<u64>,
    pub chunks: u64,
    /// time from sending the request to the first streamed token
    pub ttft_ms: Option<u64>,
}

pub enum Delta {
    Content(String),
    Reasoning(String),
    /// a tool call is being generated: (tool name, argument characters so far)
    ToolArgs(String, usize),
}

impl Assembler {
    /// Feed one parsed SSE chunk; returns text deltas to show.
    pub fn feed(&mut self, v: &Value) -> Vec<Delta> {
        let mut out = vec![];
        // Groq sends streaming usage under `x_groq.usage`
        if let Some(u) = v.get("usage").filter(|u| u.is_object()).or_else(|| v.get("x_groq").and_then(|x| x.get("usage"))) {
            if let Some(x) = u.get("completion_tokens").and_then(|x| x.as_u64()) {
                self.completion_tokens = Some(x);
            }
            if let Some(x) = u.get("prompt_tokens").and_then(|x| x.as_u64()) {
                self.prompt_tokens = Some(x);
            }
        }
        if let Some(t) = v.get("timings") {
            if let Some(x) = t.get("predicted_per_second").and_then(|x| x.as_f64()) {
                self.server_tok_s = Some(x);
            }
            if let Some(x) = t.get("prompt_n").and_then(|x| x.as_u64()) {
                self.prompt_n = Some(x);
            }
            if let Some(x) = t.get("prompt_ms").and_then(|x| x.as_f64()) {
                self.prompt_ms = Some(x);
            }
            if let Some(x) = t.get("cache_n").and_then(|x| x.as_u64()) {
                self.cache_n = Some(x);
            }
        }
        let Some(ch) = v["choices"].get(0) else { return out };
        if let Some(f) = ch["finish_reason"].as_str() {
            self.finish = Some(f.to_string());
        }
        let d = &ch["delta"];
        if let Some(t) = d["content"].as_str() {
            if !t.is_empty() {
                self.content.push_str(t);
                self.chunks += 1;
                out.push(Delta::Content(t.to_string()));
            }
        }
        let r = d["reasoning_content"].as_str().or_else(|| d["reasoning"].as_str());
        if let Some(t) = r {
            if !t.is_empty() {
                self.reasoning.push_str(t);
                self.chunks += 1;
                out.push(Delta::Reasoning(t.to_string()));
            }
        }
        if let Some(tc) = d["tool_calls"].as_array() {
            for c in tc {
                let idx = c["index"].as_u64().unwrap_or(0) as usize;
                let e = self.calls.entry(idx).or_default();
                if let Some(id) = c["id"].as_str() {
                    if !id.is_empty() {
                        e.0 = id.to_string();
                    }
                }
                if let Some(n) = c["function"]["name"].as_str() {
                    e.1.push_str(n);
                }
                if let Some(a) = c["function"]["arguments"].as_str() {
                    e.2.push_str(a);
                }
                out.push(Delta::ToolArgs(e.1.clone(), e.2.chars().count()));
            }
        }
        out
    }
}

fn ev(app: &AppHandle, run_id: &str, ty: &str, mut payload: Value) {
    payload["run_id"] = json!(run_id);
    payload["type"] = json!(ty);
    let _ = app.emit("agent-event", payload);
}

/// The user's attached images (data URLs kept in `ui.images`), as OpenAI `image_url` parts.
fn image_parts(m: &Value) -> Vec<Value> {
    m["ui"]["images"]
        .as_array()
        .map(|a| {
            a.iter().filter_map(|u| u.as_str()).filter(|u| u.starts_with("data:image/")).map(|u| json!({"type":"image_url","image_url":{"url":u}})).collect()
        })
        .unwrap_or_default()
}

/// What the model is told when the user started the message with "/name" (a skill). It goes out with the message but
/// is not part of its text, so the chat shows, and "edit" puts back, what the user typed.
fn skill_note(m: &Value) -> Option<String> {
    let name = m["ui"]["skill"].as_str().filter(|s| m["role"] == "user" && !s.is_empty())?;
    Some(format!("(The user picked the skill \"{name}\" with /{name}. Before anything else, call use_skill with name \"{name}\", then follow its instructions for this request.)"))
}

fn strip_for_send(m: &Value) -> Value {
    let elided = context::is_elided(m).then(|| context::stub(m));
    let images = if m["role"] == "user" { image_parts(m) } else { vec![] };
    let mut m = m.clone();
    if let Some(s) = elided {
        m["content"] = json!(s);
    }
    if let Some(note) = skill_note(&m) {
        m["content"] = json!(format!("{}\n\n{note}", m["content"].as_str().unwrap_or("")));
    }
    if !images.is_empty() {
        // text first, then the pictures: the form every vision server accepts
        let text = m["content"].as_str().unwrap_or("").to_string();
        let mut parts: Vec<Value> = if text.trim().is_empty() { vec![] } else { vec![json!({"type":"text","text":text})] };
        parts.extend(images);
        m["content"] = json!(parts);
    }
    if let Some(o) = m.as_object_mut() {
        o.remove("reasoning_content");
        o.remove("ui");
        if o.get("role").and_then(|r| r.as_str()) == Some("assistant") && o.get("content").map(|c| c.is_null()).unwrap_or(false) {
            o.insert("content".into(), json!(""));
        }
    }
    m
}

/// The message as this engine should get it. PolyStrata's template keeps the thinking of earlier answers in the prompt,
/// and its server puts back what a client leaves out only from memory, which a restart loses: the prompt then differs
/// from the saved cache at the first answer and the whole chat is read again. So the thinking is sent back to it.
fn for_engine(m: &Value, keeps_thinking: bool) -> Value {
    let mut out = strip_for_send(m);
    if keeps_thinking && m["role"] == "assistant" {
        if let Some(r) = m["reasoning_content"].as_str().filter(|r| !r.is_empty()) {
            out["reasoning_content"] = json!(r);
        }
    }
    out
}

pub const CANCELLED_TOOL: &str = "Cancelled by the user before this tool ran.";

/// Make history valid for strict OpenAI-style servers: every assistant `tool_calls` entry must be
/// followed by one `tool` message per call id, and no `tool` message may lack its call.
/// Old chats saved after a mid-tool cancel are repaired here instead of failing with a 400.
pub fn repair_history(msgs: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(msgs.len());
    let mut i = 0;
    while i < msgs.len() {
        let m = &msgs[i];
        let role = m["role"].as_str().unwrap_or("");
        if role == "tool" {
            // orphan: its assistant call was handled (or never existed)
            i += 1;
            continue;
        }
        out.push(m.clone());
        i += 1;
        if role != "assistant" {
            continue;
        }
        let ids: Vec<(String, String)> = m["tool_calls"]
            .as_array()
            .map(|a| a.iter().map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["function"]["name"].as_str().unwrap_or("").to_string())).collect())
            .unwrap_or_default();
        if ids.is_empty() {
            continue;
        }
        let mut answered: HashMap<String, Value> = HashMap::new();
        while i < msgs.len() && msgs[i]["role"].as_str() == Some("tool") {
            if let Some(id) = msgs[i]["tool_call_id"].as_str() {
                answered.entry(id.to_string()).or_insert_with(|| msgs[i].clone());
            }
            i += 1;
        }
        for (id, name) in ids {
            match answered.remove(&id) {
                Some(t) => out.push(t),
                None => out.push(json!({"role":"tool","tool_call_id":id,"name":name,"content":CANCELLED_TOOL,"ui":{"ok":false,"cancelled":true}})),
            }
        }
    }
    out
}

/// What went wrong talking to the engine, classified so the loop can react.
#[derive(Debug, PartialEq)]
enum EngineErr {
    /// worth retrying: connection refused/reset, 429, 502/503/504
    Transient(String),
    /// the prompt no longer fits the model's context window
    ContextOverflow(String),
    Fatal(String),
}

fn classify_status(status: u16, body: &str) -> EngineErr {
    let low = body.to_ascii_lowercase();
    let short: String = body.chars().take(400).collect();
    let msg = format!("engine returned {status}: {short}");
    let overflow = (low.contains("context") && (low.contains("exceed") || low.contains("too long") || low.contains("length")))
        || low.contains("n_ctx")
        || low.contains("maximum context")
        || low.contains("context_length_exceeded");
    if overflow {
        EngineErr::ContextOverflow(msg)
    } else if matches!(status, 429 | 502 | 503 | 504) || (status == 500 && low.contains("loading")) {
        EngineErr::Transient(msg)
    } else {
        EngineErr::Fatal(msg)
    }
}

enum Streamed {
    Done(Assembler),
    /// the user pressed Stop mid-stream; whatever arrived so far
    Cancelled(Assembler),
}

async fn stream_turn(
    client: &reqwest::Client,
    base: &str,
    key: &str,
    body: &Value,
    ctl: &RunCtl,
    app: &AppHandle,
    run_id: &str,
) -> Result<Streamed, EngineErr> {
    let mut rq = client.post(format!("{base}/v1/chat/completions")).json(body);
    if !key.is_empty() {
        rq = rq.bearer_auth(key);
    }
    let send = tokio::select! {
        r = rq.send() => Some(r),
        _ = ctl.notify.notified() => None,
    };
    let Some(resp) = send else { return Ok(Streamed::Cancelled(Assembler::default())) };
    let resp = resp.map_err(|e| {
        if e.is_connect() || e.is_timeout() {
            EngineErr::Transient(format!("could not reach the engine: {e}"))
        } else {
            EngineErr::Fatal(format!("request failed: {e}"))
        }
    })?;
    if !resp.status().is_success() {
        let st = resp.status().as_u16();
        let t = resp.text().await.unwrap_or_default();
        return Err(classify_status(st, &t));
    }
    let mut asm = Assembler::default();
    let mut last_progress = Instant::now() - Duration::from_secs(1);
    let mut first_token = true;
    let started = Instant::now();
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = vec![];
    loop {
        let next = tokio::select! {
            n = stream.next() => n,
            _ = ctl.notify.notified() => None,
        };
        if ctl.is_cancelled() {
            return Ok(Streamed::Cancelled(asm));
        }
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|e| EngineErr::Fatal(format!("stream interrupted: {e}")))?;
        buf.extend_from_slice(&chunk);
        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            let Some(data) = line.strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                return Ok(Streamed::Done(asm));
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                if let Some(err) = v.get("error") {
                    let m = err.get("message").and_then(|m| m.as_str()).unwrap_or("unknown error").to_string();
                    return Err(classify_status(500, &m));
                }
                for d in asm.feed(&v) {
                    if first_token {
                        first_token = false;
                        let ms = started.elapsed().as_millis() as u64;
                        asm.ttft_ms = Some(ms);
                        ev(app, run_id, "first_token", json!({"ms": ms}));
                    }
                    match d {
                        Delta::Content(t) => ev(app, run_id, "delta", json!({"kind":"content","text":t})),
                        Delta::Reasoning(t) => ev(app, run_id, "delta", json!({"kind":"reasoning","text":t})),
                        Delta::ToolArgs(name, chars) => {
                            // a long write_file can take minutes to generate; keep the UI informed (throttled)
                            if last_progress.elapsed() >= Duration::from_millis(400) {
                                last_progress = Instant::now();
                                ev(app, run_id, "tool_progress", json!({"name":name,"chars":chars}));
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(Streamed::Done(asm))
}

#[allow(clippy::too_many_arguments)]
async fn await_permission(app: &AppHandle, agent: &Agent, ctl: &RunCtl, run_id: &str, call_id: &str, name: &str, args: &Value, preview: Option<Value>) -> bool {
    if ctl.headless {
        return false;
    }
    let (tx, rx) = oneshot::channel();
    agent.perms.lk().insert(call_id.to_string(), tx);
    ev(app, run_id, "permission", json!({"call_id":call_id,"name":name,"args":args,"preview":preview}));
    let allowed = tokio::select! {
        r = rx => r.unwrap_or(false),
        _ = ctl.notify.notified() => false,
    };
    agent.perms.lk().remove(call_id);
    allowed && !ctl.is_cancelled()
}

/// Put the model's question to the user and wait. None: nobody to ask (an eval), or the run was stopped first.
async fn await_answer(app: &AppHandle, agent: &Agent, ctl: &RunCtl, run_id: &str, call_id: &str, question: &str, options: &[String]) -> Option<String> {
    if ctl.headless {
        return None;
    }
    let (tx, rx) = oneshot::channel();
    agent.asks.lk().insert(call_id.to_string(), tx);
    ev(app, run_id, "ask", json!({"call_id":call_id,"question":question,"options":options}));
    let answer = tokio::select! {
        r = rx => r.ok(),
        _ = ctl.notify.notified() => None,
    };
    agent.asks.lk().remove(call_id);
    answer.filter(|_| !ctl.is_cancelled())
}

/// The user's answer to `ask_user`.
#[tauri::command]
pub fn ask_reply(agent: State<'_, Agent>, call_id: String, answer: String) {
    if let Some(tx) = agent.asks.lk().remove(&call_id) {
        let _ = tx.send(answer);
    }
}

/// The options of an ask_user call: strings only, short, at most four.
fn ask_options(args: &Value) -> Vec<String> {
    args["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| s.trim().chars().take(120).collect::<String>())
        .filter(|s| !s.is_empty())
        .take(4)
        .collect()
}

/// Every this many steps of one run the model is asked to say where it stands.
const PROGRESS_EVERY: u32 = 20;

/// A note added to the last tool result of step `turn` (0-based): a check on progress every PROGRESS_EVERY steps, and a
/// warning two steps before the step limit. It rides on a tool result, so the run goes on instead of ending on a
/// message that has no tool call. None on the steps in between.
pub fn progress_note(turn: u32, max_turns: u32) -> Option<String> {
    let n = turn + 1;
    if max_turns >= 10 && n + 2 == max_turns {
        return Some(format!(
            "[Harness: step {n} of at most {max_turns}; the run stops soon. Finish the step you are on, then say what is done, what is not, and how to run it.]"
        ));
    }
    n.is_multiple_of(PROGRESS_EVERY).then(|| {
        format!(
            "[Harness progress check, step {n} of at most {max_turns}: before your next call, say in one or two sentences where you are against the plan and what is left. If the approach you are on has failed twice, stop and tell the user why, or use ask_user. Otherwise carry on.]"
        )
    })
}

/// The workspace part of the system prompt: where the model is, and how to look, change, run and work.
pub fn workspace_prompt(ws: &str, shell: &str) -> String {
    format!(
        "Workspace folder: {ws}\nShell: {shell}.\n\n\
Looking: use list_dir, glob, grep and read_file: they are instant and need no approval. Use run_shell only for what they cannot do (build, test, git, run a program). Do not look at the same folder again when nothing has changed.\n\n\
Changing: use edit_file (or edit_lines with line numbers from read_file) on existing files; never rewrite a whole file to change a few lines, and keep old_string short. For a big file, read_file with outline=true first, then read only the part you need. Large new files: write the first part, then write_file with append=true for each next part (about 150 lines per call).\n\n\
Running: for a long command (a build, a test suite, a server, a big download) use run_shell with background=true: it returns at once and you are given the result when it ends. When a website or API refuses requests (HTTP 429 or 503), wait once before retrying, or run the work in the background; do not poll it step after step. Stop a server you started with task_stop once you are done with it, unless the user wants it left running.\n\n\
Working:\n\
- Get a thin version working end to end first and run it once; then improve it. Check a change on one example, not by tuning against several.\n\
- Put calls that do not depend on each other in the same turn.\n\
- Keep scratch scripts in one file and edit it; do not create a new one for every try.\n\
- After you change a web page or UI, look at it: start its dev server with run_shell background=true, call screenshot with its address, fix what is wrong, and look again (at most three rounds).\n\
- If an approach has failed twice, stop and say so, or try a different one. If you are blocked on a decision only the user can make, use ask_user; otherwise keep going without asking.\n\
- Say in a sentence what you are about to do and why. Report only what the tool output showed, and say what failed or was skipped.\n\
- When you finish, say what is done, what is not, and how to run it."
    )
}

/// Instructions a project keeps for coding agents, if the workspace has them.
pub fn project_instructions(ws: &std::path::Path) -> Option<(String, String)> {
    const NAMES: &[&str] = &["AGENTS.md", "CLAUDE.md", ".harness/instructions.md", ".github/copilot-instructions.md", ".cursorrules"];
    const MAX: usize = 8_000;
    for n in NAMES {
        let p = ws.join(n);
        if let Ok(bytes) = std::fs::read(&p) {
            let text = crate::textfile::decode(&bytes).text;
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let body = if text.len() > MAX { format!("{}\n…[truncated]", &text[..text.floor_char_boundary(MAX)]) } else { text.to_string() };
            return Some((n.to_string(), body));
        }
    }
    None
}

fn trunc_out(s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let cut = s.floor_char_boundary(max);
    format!("{}\n...[output truncated: {} more characters]", &s[..cut], s.len() - cut)
}

/// What the loop needs to record a tool call once it has finished (see `batch`).
struct Pending {
    id: String,
    name: String,
    args: Value,
    key: String,
    builtin: bool,
}

/// The same call this many times in a row means the model is stuck. Any other call in between and it may run again.
const REPEAT_LIMIT: usize = 2;
/// For a tool of an MCP server that only looks: what it looks at (a web page, a service) can change by itself.
const REPEAT_LIMIT_MCP_LOOK: usize = 5;
/// And for one that acts: pressing a key or clicking "next" many times over is progress, not a loop.
const REPEAT_LIMIT_MCP_ACT: usize = 20;

/// A tool of an MCP server: through mcp_call, or offered by its own name (server__tool).
fn is_mcp(name: &str, builtin: bool) -> bool {
    name == "mcp_call" || (!builtin && name.contains("__"))
}

/// How many times in a row this same call may be made.
fn repeat_limit(name: &str, args: &Value, builtin: bool, mcp_read_only: &HashSet<String>) -> usize {
    match (is_mcp(name, builtin), makes_changes(name, args, builtin, mcp_read_only)) {
        (false, _) => REPEAT_LIMIT,
        (true, false) => REPEAT_LIMIT_MCP_LOOK,
        (true, true) => REPEAT_LIMIT_MCP_ACT,
    }
}

/// What the model is told when a call is refused as a repeat (`times`: how often it was made before).
fn repeat_refusal(name: &str, args: &Value, builtin: bool, times: usize) -> String {
    if is_mcp(name, builtin) {
        let tool = if name == "mcp_call" { target(args).1 } else { name };
        format!("You already called {tool} with these exact arguments {times} times in a row, so this one was not run. Do something different, or answer the user with what you have.")
    } else {
        format!("You already called {name} with these exact arguments {times} times in a row; the result will not change. Try a different approach or answer the user.")
    }
}

/// Counts the same call made in a row, and how often each folder or file was looked at. The looks only count while
/// nothing changed in between: after a successful edit (or any other call that changes things) looking again is right.
#[derive(Default)]
pub struct RepeatGuard {
    /// bumped by every successful call that changes state
    epoch: usize,
    /// place looked at -> (times, epoch of the last look)
    seen: HashMap<String, (usize, usize)>,
    /// the latest call, and how many times in a row it was made
    row: (String, usize),
}

impl RepeatGuard {
    /// Count a look at a place; returns how many times it has now been looked at since the last change.
    pub fn count(&mut self, key: &str) -> usize {
        let e = self.seen.entry(key.to_string()).or_insert((0, self.epoch));
        if e.1 != self.epoch {
            *e = (0, self.epoch);
        }
        e.0 += 1;
        e.0
    }
    /// Count a call before it runs; returns how many times in a row it has now been made.
    pub fn in_a_row(&mut self, key: &str) -> usize {
        if self.row.0 != key {
            self.row = (key.to_string(), 0);
        }
        self.row.1 += 1;
        self.row.1
    }
    /// Record a finished call; `changed` when it succeeded and may have changed files or other state.
    pub fn done(&mut self, changed: bool) {
        if changed {
            self.epoch += 1;
        }
    }
}

/// Can a successful call have changed files or other state? Then what the repeat guard has counted starts again. A
/// shell command that only looks at files changes nothing, so it must not reset the counts (it used to: every shell
/// command did, and that is why the same folders could be listed over and over).
fn makes_changes(name: &str, args: &Value, builtin: bool, mcp_read_only: &HashSet<String>) -> bool {
    if name == "mcp_call" {
        let (_, tool) = target(args);
        return !(mcp_read_only.contains(&tools::effective_name(name, args)) || playwright::is_read_only(tool));
    }
    if builtin {
        tools::needs_approval(name) && !(name == "run_shell" && shellview::parse(args["command"].as_str().unwrap_or("")).is_some())
    } else {
        !mcp_read_only.contains(name)
    }
}

/// How many times the same folder or file may be looked at, since something last changed, before another look is
/// remarked on (or refused, see LookCheck::settle).
const LOOK_LIMIT: usize = 2;

/// What the guard has to say about a call that looks at folders or files (`list_dir`, `read_file`, or a shell command
/// that only looks: see shellview.rs).
#[derive(Default, Debug, PartialEq, Eq)]
pub struct LookCheck {
    /// every place it looks at was already seen more than LOOK_LIMIT times and nothing changed: not run when it is also the same call again and again (see settle)
    pub refuse: Option<String>,
    /// some places were seen many times already: added to the result
    pub note: Option<String>,
    /// a shell command that only looked: use the dedicated tools instead (added to the result)
    pub hint: Option<String>,
}

impl LookCheck {
    /// A look at places seen before is refused only when it is the very same call too many times in a row. After any
    /// other call it runs, and the model is told that it has seen this already.
    fn settle(mut self, in_a_row: usize) -> Self {
        if in_a_row <= REPEAT_LIMIT {
            if let Some(why) = self.refuse.take() {
                self.note = Some(format!("[Harness: {why}]"));
            }
        }
        self
    }
}

/// Count what a call looks at, and judge it. Places are counted across `list_dir`, `read_file` and shell commands alike
/// (`src`, `./src/` and `Get-ChildItem src` are one place), and the counts start again whenever a call that
/// changes something succeeds, as for identical calls.
pub fn look_check(name: &str, args: &Value, seen: &mut RepeatGuard) -> LookCheck {
    let mut c = LookCheck::default();
    let key = |kind: &str, p: &str| format!("look\u{1}{kind}\u{1}{p}");
    let (lists, reads, looking) = match name {
        "list_dir" => (vec![shellview::norm_path(args["path"].as_str().unwrap_or("."))], vec![], None),
        "read_file" => {
            // only counted, so that a shell command reading the same file is recognised; read_file has its own handling
            if let Some(p) = args["path"].as_str() {
                seen.count(&key("read", &shellview::norm_path(p)));
            }
            return c;
        }
        "run_shell" if !args["background"].as_bool().unwrap_or(false) => match shellview::parse(args["command"].as_str().unwrap_or("")) {
            Some(l) => (l.lists.clone(), l.reads.clone(), Some(l)),
            None => return c,
        },
        _ => return c,
    };
    let mut places: Vec<(&str, usize)> = vec![];
    for p in &lists {
        places.push((p, seen.count(&key("list", p))));
    }
    for p in &reads {
        places.push((p, seen.count(&key("read", p))));
    }
    let again: Vec<&str> = places.iter().filter(|(_, n)| *n > LOOK_LIMIT).map(|(p, _)| *p).collect();
    let names = |v: &[&str]| v.iter().map(|p| if *p == "." { "the workspace folder" } else { *p }).collect::<Vec<_>>().join(", ");
    if !places.is_empty() && again.len() == places.len() {
        c.refuse = Some(format!(
            "You already looked at {} more than {LOOK_LIMIT} times and nothing has changed since, so this shows the same thing. Use what you already have, or look somewhere new.",
            names(&again)
        ));
    } else if !again.is_empty() {
        c.note = Some(format!(
            "[Harness: {} {} already looked at more than {LOOK_LIMIT} times and nothing has changed since.]",
            names(&again),
            if again.len() == 1 { "was" } else { "were" }
        ));
    }
    if let Some(l) = &looking {
        c.hint = Some(shellview::hint(l));
    }
    c
}

/// This many failed tool calls in a row (denials not counted) pause the run: the model is going in circles.
pub const STUCK_AFTER: usize = 4;

/// Counts failed tool calls in a row; a success resets it. A call the user denied says nothing about the model.
#[derive(Default)]
pub struct FailStreak(usize);

impl FailStreak {
    pub fn record(&mut self, ok: bool, output: &str) {
        if ok {
            self.0 = 0;
        } else if output != DENIED && output != CANCELLED_TOOL {
            self.0 += 1;
        }
    }
    pub fn stuck(&self) -> bool {
        self.0 >= STUCK_AFTER
    }
}

const DENIED: &str = "The user denied this tool call.";

/// A call whose arguments are another tool's call, e.g. edit_file with {"run_shell": "..."}: the model mixed up its tools.
/// Returns that other tool's name. Never rerouted: running it that way would skip its approval.
pub fn mixed_up_call<'a>(name: &str, args: &Value, known: &'a HashSet<String>) -> Option<&'a str> {
    let o = args.as_object()?;
    if o.len() != 1 {
        return None;
    }
    let k = o.keys().next()?;
    known.iter().find(|t| t.as_str() == k && t.as_str() != name).map(String::as_str)
}

fn tool_props(defs: &[Value], name: &str) -> Option<Map<String, Value>> {
    defs.iter().find(|d| d["function"]["name"].as_str() == Some(name)).and_then(|d| d["function"]["parameters"]["properties"].as_object().cloned())
}

/// Delay before retry `n` (0-based): 1s, 2s, 4s.
fn backoff(n: u32) -> Duration {
    Duration::from_millis(1000 * (1u64 << n.min(4)))
}

const MAX_RETRIES: u32 = 3;

/// Ask the loaded model to write the briefing that replaces old messages. One plain
/// (non-streaming, no tools) completion; the caller keeps going without a summary if it fails.
async fn summarize(client: &reqwest::Client, ep: &crate::engine::Endpoint, log: &str, cancel: &RunCtl) -> Result<String, String> {
    let mut body = json!({
        "model": ep.model, "stream": false, "temperature": 0.2, "max_tokens": 900,
        "messages": [
            {"role": "system", "content": context::SUMMARY_SYSTEM},
            {"role": "user", "content": format!("Work log to compress:\n\n{log}")},
        ],
    });
    if ep.local {
        // a briefing needs no chain of thought, and local reasoning models would spend the budget on it
        body["chat_template_kwargs"] = json!({"enable_thinking": false});
    }
    // a summary takes the engine's slot: it no longer holds the chat
    crate::slotcache::slot_taken();
    let mut rq = client.post(format!("{}/v1/chat/completions", ep.base)).timeout(Duration::from_secs(300)).json(&body);
    if !ep.key.is_empty() {
        rq = rq.bearer_auth(&ep.key);
    }
    let resp = tokio::select! {
        r = rq.send() => r.map_err(|e| format!("summary request failed: {e}"))?,
        _ = cancel.notify.notified() => return Err("cancelled".into()),
    };
    if !resp.status().is_success() {
        let st = resp.status().as_u16();
        return Err(format!("summary request returned {st}: {}", resp.text().await.unwrap_or_default().chars().take(200).collect::<String>()));
    }
    let v: Value = resp.json().await.map_err(|e| format!("bad summary response: {e}"))?;
    let text = v["choices"][0]["message"]["content"].as_str().unwrap_or("").trim().to_string();
    if text.len() < 40 {
        return Err("the model returned an empty summary".into());
    }
    Ok(text.chars().take(4000).collect())
}

async fn run_loop(app: AppHandle, a: RunArgs, ctl: Arc<RunCtl>, run: &trace::Run) -> Result<&'static str, String> {
    let eng = app.state::<Engine>();
    let mcp = app.state::<Arc<Mcp>>();
    let agent = app.state::<Agent>();
    let ep = eng.endpoint().await.ok_or("no model loaded: load one from the Models tab")?;
    run.set(json!({"model": ep.model, "engine": ep.engine, "ctx": ep.ctx, "local": ep.local}));
    // the model behind the endpoint, for remembering how fast it reads prompts (the prompt cache on disk uses it)
    let model_key = if ep.local { eng.status().await.model_id } else { String::new() };
    let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).build().map_err(|e| e.to_string())?;
    // pictures a tool returns go back to the model only when it can read them
    let vision = eng.status().await.vision;

    let ws = if a.workspace.is_empty() { None } else { Some(PathBuf::from(&a.workspace)) };
    let tier = tools::Tier::from_ctx(ep.ctx, ep.local);
    let recorder = a.checkpoint_id.as_ref().map(|id| checkpoint::Recorder { chat: a.chat_id.clone(), id: id.clone() });
    let perms = crate::store::load_settings();
    // shared, so a read-only tool can keep running in the background while the loop goes on (see batch.rs)
    let tctx = ws.as_ref().map(|w| {
        Arc::new(
            tools::ToolCtx::new(w.clone(), tier, recorder)
                .with_chat(&a.chat_id)
                .with_vision(vision)
                .with_sandbox(crate::sandbox::Policy::from_settings(&perms)),
        )
    });
    let run_mode = match (a.run_mode.as_deref(), perms.run_mode.as_str()) {
        (Some(m), _) if !m.is_empty() => m.to_string(),
        (_, m) if !m.is_empty() => m.to_string(),
        _ if a.auto_approve || perms.auto_approve => "auto".to_string(),
        _ => "allowlist".to_string(),
    };
    // evals run in a scratch folder with nobody to ask: only dangerous commands are held back there
    let guard = !ctl.headless;
    let gate = Gate {
        run_mode: &run_mode,
        protect_external: perms.protect_external && guard,
        protect_delete: perms.protect_delete && guard,
        protect_dotfiles: perms.protect_dotfiles && guard,
        protect_mcp: perms.protect_mcp && guard,
        ask_file_edits: perms.ask_file_edits && guard,
    };
    let code_map = a.use_tools && ws.is_some() && a.code_map.unwrap_or(perms.code_map);
    // optional (lazy) MCP servers: only their names are known until the model asks for one
    let lazy = if a.use_tools { mcp.lazy_servers() } else { vec![] };
    let mut tool_defs: Vec<Value> = vec![];
    let mut mcp_ro: HashSet<String> = HashSet::new();
    // agent skills: one line each in the prompt, loaded with use_skill when a task calls for one
    let skills_prompt = match (&ws, a.use_tools) {
        (Some(w), true) => {
            let w = w.clone();
            let list = tokio::task::spawn_blocking(move || crate::skills::list(Some(&w))).await.unwrap_or_default();
            crate::skills::prompt(&list, tier)
        }
        _ => None,
    };
    if a.use_tools {
        if ws.is_some() {
            tool_defs.extend(tools::schemas(tier));
        }
        // asking the user does not need a workspace
        tool_defs.push(tools::ask_schema());
        if skills_prompt.is_some() {
            tool_defs.push(tools::skill_schema());
        }
        if code_map {
            tool_defs.push(crate::codemap::schema());
        }
        // web_search / web_fetch only read: no approval, and allowed in plan mode
        if perms.web_tools {
            tool_defs.extend(crate::web::schemas());
            mcp_ro.extend(crate::web::NAMES.iter().map(|n| n.to_string()));
        }
        for (d, ro) in mcp.tool_defs() {
            if ro {
                if let Some(n) = d["function"]["name"].as_str() {
                    mcp_ro.insert(n.to_string());
                }
            }
            tool_defs.push(d);
        }
        if !lazy.is_empty() {
            tool_defs.extend(tools::lazy_schemas());
            // both only look at the tool list; what mcp_call may do is judged per call
            mcp_ro.insert("discover_tools".into());
            mcp_ro.insert("mcp_call".into());
        }
    }
    let plan_mode = a.mode.as_deref() == Some("plan");
    let ask_mode = a.mode.as_deref() == Some("ask");
    if ctl.headless || ask_mode {
        // evals run with nobody to approve a plan
        tool_defs.retain(|d| d["function"]["name"] != "submit_plan");
    }
    if plan_mode || ask_mode {
        // plan mode may also edit the plan document itself (the call is refused for any other file, see is_plan_file)
        tool_defs.retain(|d| d["function"]["name"].as_str().is_some_and(|n| plan_mode_allows(n, &mcp_ro) || (plan_mode && PLAN_EDIT_TOOLS.contains(&n))));
    }
    let mode_name = if plan_mode {
        "plan"
    } else if ask_mode {
        "ask"
    } else {
        "normal"
    };
    let mut known: HashSet<String> = tool_defs.iter().filter_map(|d| d["function"]["name"].as_str().map(String::from)).collect();
    run.set(json!({"tier": format!("{tier:?}").to_lowercase(), "tools": known.len(), "mode": mode_name}));

    // Built once: the system prompt and tool list must stay byte-identical across turns so a
    // local server can reuse its KV cache for the whole prefix instead of re-reading it.
    let mut sys = a.system_prompt.clone();
    let (mut instr, mut instr_block): (Option<(String, String)>, String) = (None, String::new());
    if plan_mode {
        sys.push_str(&format!("\n\n{PLAN_PROMPT}"));
        if let Some(rel) = open_plan(&a.messages) {
            sys.push_str(&format!("\n\n{}", revise_prompt(&rel)));
        }
    }
    if ask_mode {
        sys.push_str(&format!("\n\n{ASK_PROMPT}"));
    }
    if let Some(w) = &ws {
        sys.push_str(&format!("\n\n{}", workspace_prompt(&w.display().to_string(), crate::platform::SHELL_LABEL)));
        if let Some((file, text)) = project_instructions(w) {
            run.set(json!({"instructions": file}));
            instr_block = format!("\n\nProject instructions from {file} (follow them):\n{text}");
            sys.push_str(&instr_block);
            instr = Some((file, text));
        }
        if let Some(sp) = &skills_prompt {
            sys.push_str(&format!("\n\n{sp}"));
        }
        if known.contains("submit_plan") && !plan_mode {
            sys.push_str(&format!("\n\n{PLAN_REQUEST_HINT}"));
        }
        if code_map {
            sys.push_str(
                "\n\nTo find where a function, class or type is defined or used, call code_map (action=find or refs) instead of reading files to search.",
            );
            // Built on the chat's first run and reused unchanged afterwards (see codemap::prompt_map).
            let focus = a.messages.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or("").to_string();
            let (w, chat, budget) = (w.clone(), a.chat_id.clone(), crate::codemap::prompt_budget(tier, ep.ctx));
            let t0 = Instant::now();
            let pm = tokio::task::spawn_blocking(move || crate::codemap::prompt_map(&w, &chat, budget, &focus)).await.ok().flatten();
            if let Some(pm) = pm {
                run.set(json!({"code_map": {"files": pm.files, "symbols": pm.symbols, "chars": pm.text.len(), "ms": t0.elapsed().as_millis() as u64}}));
                sys.push_str(&format!(
                    "\n\nCode map (taken when this chat started: the most-used files and their definitions, `:N` = line; use code_map for current details):\n{}",
                    pm.text
                ));
            }
        }
    }

    if !lazy.is_empty() {
        sys.push_str("\n\nOptional tool servers (nothing is loaded until you use one: call discover_tools with the server's name and what you need, then mcp_call with a tool and its arguments):");
        for (n, s) in &lazy {
            sys.push_str(&format!("\n- {n}: {}", if s.is_empty() { "no description" } else { s }));
        }
        sys.push_str("\nUse one when the work needs it, for example to look at a web page you made and fix what is wrong before you say it is done.");
    }

    let mut msgs: Vec<Value> = repair_history(&a.messages);
    // the chat keeps the system prompt and tools it started with once re-reading it would cost real time (frames.rs)
    if !ctl.headless {
        let frame_mode = format!("{}{}", mode_name, if a.use_tools { "" } else { "-notools" });
        let fresh = crate::frames::build(&a.workspace, sys.clone(), instr.take(), &instr_block, tool_defs.clone());
        let history_tokens = msgs.iter().map(context::sent_chars).sum::<usize>() / 3;
        let old = crate::frames::load(&a.chat_id, &frame_mode);
        let d = crate::frames::decide(old.as_ref(), &fresh, history_tokens);
        let keep = crate::frames::after(old, fresh, &d);
        crate::frames::save(&a.chat_id, &frame_mode, &keep);
        if let crate::frames::Decision::Kept { instructions, announce } = &d {
            run.set(json!({"frame": "kept"}));
            sys = keep.sys.clone();
            tool_defs = keep.tools.clone();
            known = tool_defs.iter().filter_map(|d| d["function"]["name"].as_str().map(String::from)).collect();
            if let Some((file, text)) = instructions {
                let um = json!({"role":"user","content":crate::frames::instructions_note(file, text),"ui":{"nudge":true,"notice":"instructions","file":file}});
                msgs.push(um.clone());
                emit_msg(&app, &ctl, &a.run_id, &um);
            }
            if *announce {
                ev(
                    &app,
                    &a.run_id,
                    "notice",
                    json!({"text":"This chat keeps the tools and settings it started with, so the model can reuse what it has already read. Changes to tools, skills or settings apply to new chats."}),
                );
            }
        }
    }
    let mut seen = RepeatGuard::default();
    let pictures = if vision && !lazy.is_empty() { shots::KEEP * context::IMAGE_CHARS } else { 0 };
    let mut budget = (ep.ctx > 0).then(|| context::Budget::new(ep.ctx as usize, sys.len() + Value::from(tool_defs.clone()).to_string().len() + pictures));
    // after a failed summary, wait until the history has grown before trying again
    let mut summary_retry_at = 0usize;
    let mut fails = FailStreak::default();
    let verify_on = a.use_tools && ws.is_some() && a.verify.unwrap_or(perms.verify_work);
    let mut verify = crate::verify::State::default();
    let mut wrap = crate::wrapup::State::default();
    let run_started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    for turn in 0..a.max_turns.max(1) {
        // the harness's own check of the changes, when this turn runs one (see below)
        let mut verify_call: Option<String> = None;
        // the user steered while the model worked: their note goes in before the next turn
        for (text, skill) in std::mem::take(&mut *ctl.nudges.lk()) {
            let mut um = json!({"role":"user","content":text,"ui":{"nudge":true}});
            if let Some(s) = skill {
                um["ui"]["skill"] = json!(s);
            }
            run.event("nudge", json!({"chars": text.len()}));
            msgs.push(um.clone());
            emit_msg(&app, &ctl, &a.run_id, &um);
        }
        // background tasks that ended while the model worked
        for (task, note) in std::mem::take(&mut *ctl.notes.lk()) {
            crate::bgtasks::mark_delivered(&task);
            run.event("bg_note", json!({"task": task}));
            msgs.push(note.clone());
            emit_msg(&app, &ctl, &a.run_id, &note);
        }
        if let Some(b) = &budget {
            let start = context::live_start(&msgs);
            let idx: Vec<usize> = context::plan_prune(&msgs[start..], b, 2).into_iter().map(|i| i + start).collect();
            if !idx.is_empty() {
                context::apply(&mut msgs, &idx);
                let ids: Vec<&str> = idx.iter().filter_map(|&i| msgs[i]["tool_call_id"].as_str()).collect();
                run.event("prune", json!({"removed": ids.len()}));
                ev(&app, &a.run_id, "pruned", json!({"call_ids":ids}));
                ev(&app, &a.run_id, "notice", json!({"text":format!("Context nearly full: removed {} old tool outputs from the prompt.", ids.len())}));
                if let Some(c) = &tctx {
                    c.forget_reads();
                }
            }
            // Dropping tool outputs was not enough: replace the oldest part of the conversation
            // with a briefing (objective, directives, plan, progress) written by the model.
            let start = context::live_start(&msgs);
            if msgs.len() >= summary_retry_at && context::needs_summary(&msgs[start..], b) {
                if let Some(cut) = context::plan_summary(&msgs[start..], b).map(|c| c + start) {
                    ev(&app, &a.run_id, "notice", json!({"text":"Context filling up: summarizing earlier conversation…"}));
                    let max_chars = (b.ctx.saturating_sub(2200) * 3).clamp(2000, 48_000);
                    let log = context::render_for_summary(&msgs[start..cut], max_chars);
                    match summarize(&client, &ep, &log, &ctl).await {
                        Ok(notes) => {
                            let summary = context::build_summary(context::collect_requests(&msgs[start..cut]), &notes, cut - start);
                            let before = b.used(&msgs[start..]);
                            msgs.insert(cut, summary.clone());
                            let keep_tail = msgs.len() - cut - 1;
                            let after = b.used(&msgs[cut..]);
                            run.event("summary", json!({"covered": cut - start, "tokens_before": before, "tokens_after": after, "chars": notes.len()}));
                            ev(&app, &a.run_id, "summarized", json!({"message": summary, "keep_tail": keep_tail}));
                            ev(
                                &app,
                                &a.run_id,
                                "notice",
                                json!({"text":format!("Summarized {} earlier messages (~{before} → ~{after} tokens).", cut - start)}),
                            );
                            if let Some(c) = &tctx {
                                c.forget_reads();
                            }
                        }
                        Err(e) if ctl.is_cancelled() => {
                            let _ = e;
                            return Ok("cancelled");
                        }
                        Err(e) => {
                            summary_retry_at = msgs.len() + 8;
                            crate::log::write("warn", "agent", &format!("summary failed: {e}"), Some(&a.run_id), None);
                            run.event("summary_failed", json!({"error": e}));
                        }
                    }
                }
            }
        }
        let start = context::live_start(&msgs);
        let mut send: Vec<Value> = vec![json!({"role":"system","content":sys})];
        // the newest pictures a tool returned ride along as a user message that is built here and never stored
        let with_shots;
        let live: &[Value] = if msgs[start..].iter().any(|m| m["ui"]["shots"].is_array()) {
            with_shots = shots::inject(&msgs[start..], std::path::Path::new(&a.workspace), &a.chat_id, vision);
            &with_shots
        } else {
            &msgs[start..]
        };
        // PolyStrata keeps each answer's thinking in the prompt (see for_engine)
        let thinks = ep.engine == "polystrata";
        send.extend(context::wire(live, &|m| for_engine(m, thinks)));
        let mut body = json!({
            "model": ep.model, "messages": send, "stream": true,
            "stream_options": {"include_usage": true}, "temperature": a.temperature,
        });
        if ep.local {
            body["cache_prompt"] = json!(true);
            // the chats' saved caches are kept in llama-server's slot 0: the request runs there
            if let Some(id) = crate::slotcache::slot_for_request(a.kv_cache.as_deref()).filter(|_| ep.engine == "llama") {
                body["id_slot"] = json!(id);
            }
        }
        if !tool_defs.is_empty() {
            body["tools"] = json!(tool_defs);
            body["tool_choice"] = json!("auto");
        }
        if let Some(Value::Object(x)) = &a.extra {
            for (k, v) in x {
                body[k] = v.clone();
            }
        }

        if ep.local {
            // a chat opened again (another day, after a reload): its saved cache goes back into the engine first
            crate::slotcache::before_request(&a.chat_id, a.kv_cache.as_deref()).await;
        }
        let started = Instant::now();
        let mut attempt = 0;
        let streamed = loop {
            match stream_turn(&client, &ep.base, &ep.key, &body, &ctl, &app, &a.run_id).await {
                Ok(s) => break s,
                Err(EngineErr::Transient(e)) if attempt < MAX_RETRIES && !ctl.is_cancelled() => {
                    let wait = backoff(attempt);
                    attempt += 1;
                    crate::log::write("warn", "agent", &format!("retry {attempt}/{MAX_RETRIES}: {e}"), Some(&a.run_id), None);
                    run.event("retry", json!({"attempt":attempt,"reason":e}));
                    ev(&app, &a.run_id, "retry", json!({"attempt":attempt,"max":MAX_RETRIES,"wait_ms":wait.as_millis() as u64,"reason":e}));
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {},
                        _ = ctl.notify.notified() => {},
                    }
                    if ctl.is_cancelled() {
                        return Ok("cancelled");
                    }
                }
                Err(EngineErr::Transient(e)) | Err(EngineErr::Fatal(e)) => return Err(e),
                Err(EngineErr::ContextOverflow(e)) => {
                    return Err(format!("context_overflow: the conversation no longer fits the model's context window. Start a new chat or load the model with a larger context. ({e})"))
                }
            }
        };
        let asm = match streamed {
            Streamed::Done(asm) => asm,
            Streamed::Cancelled(asm) => {
                // keep what the user already saw; drop half-generated tool calls
                if !asm.content.trim().is_empty() || !asm.reasoning.trim().is_empty() {
                    let mut am = json!({"role":"assistant","content":asm.content,"ui":{"cancelled":true}});
                    if !asm.reasoning.is_empty() {
                        am["reasoning_content"] = json!(asm.reasoning);
                    }
                    emit_msg(&app, &ctl, &a.run_id, &am);
                }
                return Ok("cancelled");
            }
        };
        // learn this model's real chars-per-token so the budget gets accurate
        let prompt_total = asm.prompt_tokens.or(asm.prompt_n.zip(asm.cache_n).map(|(p, c)| p + c));
        if let (Some(b), Some(pt)) = (budget.as_mut(), prompt_total) {
            let sent: usize = msgs[context::live_start(&msgs)..].iter().map(context::sent_chars).sum::<usize>();
            let fixed_chars = sys.len() + Value::from(tool_defs.clone()).to_string().len();
            if pt > 200 {
                b.chars_per_token = Some((sent + fixed_chars) as f64 / pt as f64);
                b.fixed = b.tokens(fixed_chars);
            }
        }
        let secs = started.elapsed().as_secs_f64();
        let toks = asm.completion_tokens.unwrap_or(asm.chunks);
        let tok_s = asm.server_tok_s.unwrap_or(if secs > 0.0 { toks as f64 / secs } else { 0.0 });
        ev(
            &app,
            &a.run_id,
            "usage",
            json!({
                "tokens": toks, "secs": secs, "tok_s": tok_s,
                "prompt_tokens": asm.prompt_tokens.or(asm.prompt_n.zip(asm.cache_n).map(|(p, c)| p + c)),
                "prompt_n": asm.prompt_n, "prompt_ms": asm.prompt_ms, "cache_n": asm.cache_n,
                "ctx": ep.ctx,
            }),
        );

        if let (Some(n), Some(ms)) = (asm.prompt_n, asm.prompt_ms) {
            crate::kvdisk::note_prefill(&model_key, n, ms);
        }
        if let Some(p) = prompt_total {
            crate::slotcache::after_turn(&a.chat_id, p + toks);
        }
        run.event(
            "turn",
            json!({
                "prompt_tokens": prompt_total, "prompt_n": asm.prompt_n, "cache_n": asm.cache_n, "prompt_ms": asm.prompt_ms,
                "ttft_ms": asm.ttft_ms, "tokens": toks, "tok_s": tok_s, "secs": secs, "finish": asm.finish,
                "calls": asm.calls.len(), "chars": asm.content.len(), "reasoning_chars": asm.reasoning.len(),
            }),
        );
        let mut content = asm.content.clone();
        let mut calls: Vec<(String, String, String)> = asm
            .calls
            .values()
            .filter(|(_, n, _)| !n.is_empty())
            .map(|(id, n, args)| {
                let id = if id.is_empty() { format!("call_{}", uuid::Uuid::new_v4().simple()) } else { id.clone() };
                (id, n.clone(), args.clone())
            })
            .collect();
        // small models often write the call as text instead of using the tool_calls field
        if calls.is_empty() && !known.is_empty() {
            let (found, rest) = toolparse::extract_text_calls(&content, &|n| known.contains(n));
            if !found.is_empty() {
                content = rest;
                calls = found.into_iter().map(|c| (format!("call_{}", uuid::Uuid::new_v4().simple()), c.name, c.args.to_string())).collect();
                run.event("recovered_text_calls", json!({"count": calls.len()}));
                crate::log::write("info", "agent", "recovered tool call(s) written as text", Some(&a.run_id), None);
                ev(&app, &a.run_id, "notice", json!({"text":"Recovered a tool call the model wrote as text."}));
            }
        }

        let mut am = json!({"role":"assistant","content":content});
        if !asm.reasoning.is_empty() {
            am["reasoning_content"] = json!(asm.reasoning);
        }
        if !calls.is_empty() {
            am["tool_calls"] =
                json!(calls.iter().map(|(id, n, args)| json!({"id":id,"type":"function","function":{"name":n,"arguments":args}})).collect::<Vec<_>>());
        }
        msgs.push(am.clone());
        emit_msg(&app, &ctl, &a.run_id, &am);
        if calls.is_empty() {
            if asm.finish.as_deref() == Some("length") {
                return Ok("length");
            }
            if !ctl.nudges.lk().is_empty() || !ctl.notes.lk().is_empty() {
                // a note (or a background task's result) arrived while the model was writing its answer: answer it too
                continue;
            }
            // Before "done": check the changes. The check runs as an ordinary run_shell step of this run (shown in the
            // chat, through the same approvals), and the model reads its result and fixes what it shows.
            let due = match (&ws, ctl.is_cancelled()) {
                (Some(w), false) => crate::verify::next(w, &mut verify, &msgs, verify_on),
                _ => None,
            };
            let Some(plan) = due else {
                // left open: unticked plan steps, or a server this run started (not in plan or ask mode, which only look)
                if !plan_mode && !ask_mode && !ctl.is_cancelled() && turn + 2 < a.max_turns && known.contains("task_stop") {
                    let servers: Vec<(String, String)> = crate::bgtasks::bg_list(a.chat_id.clone())
                        .into_iter()
                        .filter(|t| t.running && t.started_ms >= run_started && crate::wrapup::is_server(&t.command))
                        .map(|t| (t.id, t.command))
                        .collect();
                    if let Some(note) = wrap.note(&servers) {
                        run.event("wrapup", json!({"servers": servers.len()}));
                        msgs.push(note.clone());
                        emit_msg(&app, &ctl, &a.run_id, &note);
                        continue;
                    }
                }
                return Ok("done");
            };
            let (id, call_args, vm) = crate::verify::step(&plan);
            msgs.push(vm.clone());
            emit_msg(&app, &ctl, &a.run_id, &vm);
            run.event("verify", json!({"command": plan.command, "why": plan.why, "run": verify.runs}));
            calls = vec![(id.clone(), "run_shell".to_string(), call_args)];
            verify_call = Some(id);
        }

        let mut cancelled = false;
        let mut plan_submitted = false;
        // Read-only calls that follow each other run at the same time (batch.rs); each is recorded below in call order.
        let mut batch: batch::Batch<Pending> = batch::Batch::new();
        // Record the finished calls of the batch: events, the tool message, and the repeat and stuck counters.
        macro_rules! flush_batch {
            () => {
                for (p, d) in batch.finish().await {
                    let Pending { id, name, args, builtin, .. } = p;
                    let batch::Done { ok, output, extra, ms } = d;
                    // pictures a tool returned are kept as files; the tool message only names them
                    let shots_made = extra.as_ref().and_then(|x| x.get("shots").cloned());
                    let extra = extra.filter(|x| x.get("shots").is_none());
                    if ctl.is_cancelled() {
                        cancelled = true;
                    }
                    plan_submitted |= ok && name == "submit_plan";
                    // a command that ran and exited with an error is shown as failed, but it is not the model going in
                    // circles (tests fail while they are being fixed), and it may have changed something
                    let ran = ok || (name == "run_shell" && tools::shell_exit(&output).is_some());
                    fails.record(ran, &output);
                    seen.done(ran && makes_changes(&name, &args, builtin, &mcp_ro));
                    let args_short: String = args.to_string().chars().take(400).collect();
                    run.event(
                        "tool",
                        json!({
                            "name": name, "args": args_short, "ok": ok, "ms": ms, "out_chars": output.len(),
                            "error": (!ok).then(|| output.chars().take(300).collect::<String>()),
                            "change": extra.as_ref().map(|c| json!({"path": c["path"], "kind": c["kind"], "added": c["added"], "removed": c["removed"]})),
                        }),
                    );
                    if !ok && !cancelled {
                        crate::log::write("warn", "agent", &format!("{name} failed: {}", output.chars().take(200).collect::<String>()), Some(&a.run_id), None);
                    }
                    ev(&app, &a.run_id, "tool_result", json!({"call_id":id,"ok":ok,"output":output,"ms":ms,"change":extra}));
                    let mut ui = json!({"ok":ok,"ms":ms,"cancelled":cancelled});
                    if let Some(s) = shots_made {
                        ui["shots"] = s;
                    }
                    // a changed file counts for the check before finishing
                    if ok && !cancelled {
                        if let Some(p) = extra.as_ref().and_then(|x| x["path"].as_str()).filter(|_| extra.as_ref().is_some_and(|x| x.get("kind").is_some())) {
                            verify.changed(p, msgs.len());
                        }
                    }
                    match extra {
                        Some(x) if x.get("plan").is_some() => {
                            wrap.plan(&x["plan"]);
                            ui["plan"] = x["plan"].clone();
                        }
                        Some(x) if x.get("plan_doc").is_some() => ui["plan_doc"] = x["plan_doc"].clone(),
                        Some(x) => ui["change"] = x,
                        None => {}
                    }
                    let tm = json!({"role":"tool","tool_call_id":id,"name":name,"content":output,"ui":ui});
                    msgs.push(tm.clone());
                    emit_msg(&app, &ctl, &a.run_id, &tm);
                }
            };
        }
        let n_calls = calls.len();
        for (call_no, (id, name, args_s)) in calls.into_iter().enumerate() {
            if cancelled || ctl.is_cancelled() {
                flush_batch!();
                cancelled = true;
                let tm = json!({"role":"tool","tool_call_id":id,"name":name,"content":CANCELLED_TOOL,"ui":{"ok":false,"cancelled":true}});
                msgs.push(tm.clone());
                emit_msg(&app, &ctl, &a.run_id, &tm);
                continue;
            }
            let mut args = toolparse::repair_json(&args_s).unwrap_or(Value::Null);
            if let (Some(props), true) = (tool_props(&tool_defs, &name), args.is_object()) {
                toolparse::normalize_args(&mut args, &props);
            }
            let key = format!("{name}\u{1}{args}");
            // Anything but a read waits for the reads before it to be recorded (it may depend on what they found, and a
            // read after it must see its change). So does a repeat of a call still waiting: its answer can say "unchanged".
            let parallel = batch::is_parallel_read(&name);
            if !parallel || batch.any(|p| p.key == key) {
                flush_batch!();
            }
            ev(&app, &a.run_id, "tool_start", json!({"call_id":id,"name":name,"args":args}));
            let t0 = Instant::now();
            let n_seen = seen.in_a_row(&key);
            // what it looks at, counted across list_dir, read_file and shell commands that only look
            let look = if args.is_object() { look_check(&name, &args, &mut seen).settle(n_seen) } else { LookCheck::default() };
            let builtin = tools::is_builtin(&name);
            // a file tool on a path outside the workspace: the user decides first (external-file protection), then
            // the tool may use that path for the rest of the run
            let mut outside_denied = false;
            let mut outside_asked = false;
            if let (Some(c), true) = (&tctx, builtin && known.contains(&name) && args.is_object() && !ctl.is_cancelled()) {
                if let Some(p) = tools::outside_path(&name, &args, c) {
                    let warn = format!("This reaches outside the workspace: {}.", p.display());
                    let ok = (!ctl.headless && !gate.protect_external) || {
                        outside_asked = true;
                        let preview = json!({"kind":"outside","path":p.display().to_string(),"warn":warn,"noscope":true});
                        await_permission(&app, &agent, &ctl, &a.run_id, &id, &name, &args, Some(preview)).await
                    };
                    if ok {
                        c.allow_outside(p);
                    } else {
                        outside_denied = true;
                    }
                }
            }
            // file changes are worked out before asking, so a bad edit fails fast and a good one
            // is shown to the user as a diff
            let planned = match (&tctx, builtin && tools::needs_approval(&name) && name != "run_shell") {
                (Some(c), true) if args.is_object() => Some(tools::plan(&name, &args, c).map(|ch| ch.preview())),
                _ => None,
            };
            if ["mcp_call", "discover_tools"].contains(&name.as_str()) {
                mcp.use_project(&a.workspace).await;
            }
            // an optional server's tool: it must exist (the server is started to find out) before anyone is asked about it
            let lazy_err: Option<String> = if name == "mcp_call" && args.is_object() && known.contains(&name) && !outside_denied {
                let (s, t) = target(&args);
                if !lazy.iter().any(|(n, _)| n == s) {
                    Some(format!("'{s}' is not an optional tool server. Available: {}.", lazy.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")))
                } else if mcp.tool(s, t).is_some() {
                    None
                } else {
                    match mcp.ensure_started(s).await {
                        Err(e) => Some(e),
                        Ok(()) => mcp.tool(s, t).is_none().then(|| format!("{s} has no tool '{t}'. Use discover_tools to see its tools.")),
                    }
                }
            } else {
                None
            };
            // set when a read-only tool was started in the background instead of waited for
            let mut running = None;
            let (ok, mut output, extra) = if !known.contains(&name) {
                (false, format!("Unknown tool '{name}'. Available tools: {}.", known.iter().cloned().collect::<Vec<_>>().join(", ")), None)
            } else if !args.is_object() {
                (false, format!("Arguments must be a JSON object; could not parse: {}", args_s.chars().take(300).collect::<String>()), None)
            } else if let Some(other) = mixed_up_call(&name, &args, &known) {
                (false, format!("These are not {name}'s arguments: they look like a call to {other}. Call {other} itself, with its own arguments."), None)
            } else if outside_denied {
                (false, if ctl.is_cancelled() { CANCELLED_TOOL.to_string() } else { DENIED.to_string() }, None)
            } else if let Some(msg) = &look.refuse {
                (false, msg.clone(), None)
            } else if n_seen > repeat_limit(&name, &args, builtin, &mcp_ro) {
                (false, repeat_refusal(&name, &args, builtin, n_seen - 1), None)
            } else if let Some(e) = &lazy_err {
                (false, e.clone(), None)
            } else if (plan_mode || ask_mode) && name == "mcp_call" && !lazy_read_only(&mcp, target(&args).0, target(&args).1) {
                (false, "Plan and ask mode only allow tools that look; this one can change things.".to_string(), None)
            } else if plan_mode && PLAN_EDIT_TOOLS.contains(&name.as_str()) && !args["path"].as_str().is_some_and(is_plan_file) {
                (false, "In plan mode you can only edit the plan file (.harness/plans/NN-name.md), and `path` must name it.".to_string(), None)
            } else if let Some(Err(e)) = &planned {
                (false, e.clone(), None)
            } else if let Some(d) = (name == "run_shell").then(|| policy::denied_by(args["command"].as_str().unwrap_or(""), &perms.shell_deny)).flatten() {
                (false, format!("Blocked: the command matches \"{d}\" on the user's shell deny list. Do not retry it; find another way or ask the user."), None)
            } else {
                // an optional server's tool is judged as the tool it reaches (server__tool), not as "mcp_call"
                let gate_name = tools::effective_name(&name, &args);
                let (risky, always_ask) = if name == "mcp_call" {
                    let (s, t) = target(&args);
                    (!lazy_read_only(&mcp, s, t), playwright::always_ask(t))
                } else if builtin {
                    // the plan document is the one file plan mode edits, and it is meant to be edited: no approval prompt
                    let plan_edit = plan_mode && PLAN_EDIT_TOOLS.contains(&name.as_str()) && args["path"].as_str().is_some_and(is_plan_file);
                    (tools::needs_approval(&name) && !plan_edit, false)
                } else {
                    (!mcp_ro.contains(&name), playwright::always_ask(name.rsplit("__").next().unwrap_or("")))
                };
                let cmd = args["command"].as_str().unwrap_or("");
                let dangerous = name == "run_shell" && policy::is_dangerous(cmd);
                let trusted = perms.trusted.contains(&policy::trust_key(&gate_name, &a.workspace));
                let outside_cmd = (name == "run_shell").then(|| policy::outside_reason(cmd, &a.workspace)).flatten();
                let caution = (name == "run_shell").then(|| policy::caution(cmd)).flatten();
                let paths = ["path", "from", "to"].iter().filter_map(|k| args[*k].as_str()).collect::<Vec<_>>();
                let facts = CallFacts {
                    name: &gate_name,
                    builtin,
                    risky,
                    outside: outside_cmd.as_deref(),
                    dangerous,
                    dotfile: builtin && paths.iter().any(|p| is_dotfile(p) && !(plan_mode && is_plan_file(p))),
                    allowed: trusted || agent.always.lk().contains(&(a.chat_id.clone(), gate_name.clone())),
                    listed: name == "run_shell" && policy::allowed_by(cmd, &perms.shell_allow, &a.workspace),
                    always_ask,
                    caution: caution.as_deref(),
                };
                // asked already about the outside path: one question per call
                let ask = if outside_asked { None } else { gate.check(&facts) };
                let mut preview = planned.as_ref().and_then(|p| p.as_ref().ok()).cloned();
                if name == "run_shell" {
                    preview = Some(
                        json!({"kind":"shell","command":cmd,"dangerous":dangerous,"prefix":policy::suggest_prefix(cmd, &perms.shell_allow, &a.workspace)}),
                    );
                }
                if always_ask && preview.is_none() {
                    preview = Some(json!({"kind":"mcp"}));
                }
                if let (Some(w), Some(p)) = (ask.as_ref().filter(|w| !w.is_empty()), preview.as_mut().filter(|p| p.is_object())) {
                    p["warn"] = json!(w);
                    p["noscope"] = json!(dangerous || outside_cmd.is_some() || always_ask);
                }
                // the card names the tool reached and shows its own arguments
                let shown_args = if name == "mcp_call" { args["arguments"].clone() } else { args.clone() };
                let allowed = ask.is_none() || await_permission(&app, &agent, &ctl, &a.run_id, &id, &gate_name, &shown_args, preview).await;
                if ctl.is_cancelled() {
                    (false, CANCELLED_TOOL.to_string(), None)
                } else if !allowed {
                    (false, DENIED.to_string(), None)
                } else if crate::web::is_web(&name) && !perms.web_tools {
                    (false, "Web search is turned off in Settings → Agent; do not call web tools.".to_string(), None)
                } else if crate::web::is_web(&name) {
                    match crate::web::run(&name, &args, &perms.brave_key, tier.max_out()).await {
                        Ok(o) => (true, o, None),
                        Err(e) => (false, e, None),
                    }
                } else if name == "ask_user" {
                    let q = args["question"].as_str().unwrap_or("").trim();
                    if q.is_empty() {
                        (false, "give a question to ask".to_string(), None)
                    } else {
                        match await_answer(&app, &agent, &ctl, &a.run_id, &id, q, &ask_options(&args)).await {
                            Some(ans) => (true, format!("The user answered: {ans}"), None),
                            None if ctl.is_cancelled() => (false, CANCELLED_TOOL.to_string(), None),
                            None => (
                                false,
                                "Nobody can answer right now. Choose the most reasonable option yourself, say which one you chose, and carry on.".to_string(),
                                None,
                            ),
                        }
                    }
                } else if name == "discover_tools" {
                    let q = args["query"].as_str().unwrap_or("");
                    match mcp.discover(args["server"].as_str().unwrap_or(""), q, args["max"].as_u64().map(|n| n as usize)).await {
                        Ok(o) => (true, o, None),
                        Err(e) => (false, e, None),
                    }
                } else if name == "mcp_call" {
                    let (s, t) = target(&args);
                    // some models send the arguments as a JSON string
                    let inner = match args.get("arguments") {
                        Some(Value::String(j)) => toolparse::repair_json(j).unwrap_or(Value::Null),
                        Some(v) => v.clone(),
                        None => json!({}),
                    };
                    match mcp.call_lazy(s, t, inner).await {
                        Ok(o) => mcp_result(o, &a.workspace, &a.chat_id, vision, tier.max_out()),
                        Err(e) => (false, e, None),
                    }
                } else if builtin {
                    match &tctx {
                        // it passed every check above: start it and carry on with the next call
                        Some(c) if parallel => {
                            let (ctx, tool, targs, note) = (c.clone(), name.clone(), args.clone(), look.note.clone());
                            running = Some(tokio::spawn(async move {
                                let t = Instant::now();
                                let mut r = tools::run(&tool, &targs, &ctx).await;
                                // a folder seen many times already: say so
                                if let (Ok(o), Some(n)) = (&mut r, note) {
                                    o.text.push_str(&format!("\n\n{n}"));
                                }
                                (r, t.elapsed().as_millis() as u64)
                            }));
                            (true, String::new(), None)
                        }
                        Some(c) => match tools::run(&name, &args, c).await {
                            Ok(o) if name == "run_shell" => {
                                let (ok, text) = tools::shell_result(cmd, o.text);
                                (ok, text, o.ui)
                            }
                            Ok(o) => (true, o.text, o.ui),
                            Err(e) => (false, e, None),
                        },
                        None => (false, "no workspace folder is selected".to_string(), None),
                    }
                } else {
                    match mcp.call(&name, args.clone()).await {
                        Ok(o) => mcp_result(o, &a.workspace, &a.chat_id, vision, tier.max_out()),
                        Err(e) => (false, e, None),
                    }
                }
            };
            // a shell command that only looked: say what to use instead; places seen too often: say so
            if (ok || (name == "run_shell" && tools::shell_exit(&output).is_some())) && running.is_none() {
                for extra_line in [&look.hint, &look.note].into_iter().flatten() {
                    output.push_str("\n\n");
                    output.push_str(extra_line);
                }
            }
            // every so many steps: where do you stand? (on the last result of the step, so the run goes on)
            if running.is_none() && call_no + 1 == n_calls {
                if let Some(note) = progress_note(turn, a.max_turns.max(1)) {
                    output.push_str("\n\n");
                    output.push_str(&note);
                }
            }
            if verify_call.as_deref() == Some(id.as_str()) {
                output.push_str("\n\n");
                output.push_str(&crate::verify::result_note(&output, verify.runs));
            }
            let ms = t0.elapsed().as_millis() as u64;
            let outcome = match running {
                Some(handle) => batch::Outcome::Running(handle),
                None => batch::Outcome::Ready(batch::Done { ok, output, extra, ms }),
            };
            batch.push(Pending { id, name, args, key, builtin }, outcome);
            // a read waits for the next call in case that is a read too; anything else is recorded at once
            if !parallel {
                flush_batch!();
            }
        }
        flush_batch!();
        if cancelled {
            return Ok("cancelled");
        }
        if plan_submitted {
            return Ok("plan");
        }
        if fails.stuck() {
            run.event("stuck", json!({"failed_in_a_row": STUCK_AFTER}));
            return Ok("stuck");
        }
    }
    Ok("max_turns")
}

#[tauri::command]
pub async fn agent_run(app: AppHandle, agent: State<'_, Agent>, args: RunArgs) -> Result<(), String> {
    let ctl = Arc::new(RunCtl { chat_id: args.chat_id.clone(), ..Default::default() });
    agent.runs.lk().insert(args.run_id.clone(), ctl.clone());
    let run_id = args.run_id.clone();
    let app2 = app.clone();
    let run =
        trace::Run::start(&run_id, json!({"chat_id": args.chat_id, "messages": args.messages.len(), "use_tools": args.use_tools, "workspace": args.workspace}));
    crate::log::write("info", "agent", "run started", Some(&run_id), Some(json!({"chat_id": args.chat_id})));
    tauri::async_runtime::spawn(async move {
        let chat_id = args.chat_id.clone();
        let r = run_loop(app2.clone(), args, ctl, &run).await;
        // the chat grew: save its prompt cache when due (in the background)
        crate::slotcache::after_run(&chat_id);
        match &r {
            Ok(reason) => {
                run.finish(reason, None);
                crate::log::write("info", "agent", &format!("run finished: {reason}"), Some(&run_id), None);
                ev(&app2, &run_id, "done", json!({"reason":reason}));
            }
            Err(e) => {
                run.finish("error", Some(e));
                crate::log::write("error", "agent", &format!("run failed: {e}"), Some(&run_id), None);
                ev(&app2, &run_id, "error", json!({"message":e}));
            }
        }
        app2.state::<Agent>().runs.lk().remove(&run_id);
    });
    Ok(())
}

/// Run the agent with nobody watching (evals): approvals are denied, nothing is persisted as a chat.
/// Returns how the run ended and every message it produced. Cancel it with `agent_cancel(run_id)`.
pub(crate) async fn run_headless(app: &AppHandle, args: RunArgs) -> (Result<&'static str, String>, Vec<Value>) {
    let ctl = Arc::new(RunCtl { headless: true, ..Default::default() });
    let agent = app.state::<Agent>();
    agent.runs.lk().insert(args.run_id.clone(), ctl.clone());
    let run_id = args.run_id.clone();
    let run = trace::Run::start(&run_id, json!({"chat_id": args.chat_id, "eval": true, "workspace": args.workspace}));
    let r = run_loop(app.clone(), args, ctl.clone(), &run).await;
    match &r {
        Ok(reason) => run.finish(reason, None),
        Err(e) => run.finish("error", Some(e)),
    }
    agent.runs.lk().remove(&run_id);
    let transcript = std::mem::take(&mut *ctl.transcript.lk());
    (r, transcript)
}

/// Add a note to a running run: the model reads it before its next step. Fails when the run has ended,
/// so the caller can send it as a normal message instead.
#[tauri::command]
pub fn agent_nudge(agent: State<'_, Agent>, run_id: String, text: String, skill: Option<String>) -> Result<(), String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("empty note".into());
    }
    let runs = agent.runs.lk();
    let c = runs.get(&run_id).ok_or("the run has finished")?;
    if c.is_cancelled() {
        return Err("the run was stopped".into());
    }
    c.nudges.lk().push((text, skill));
    Ok(())
}

#[tauri::command]
pub fn agent_cancel(agent: State<'_, Agent>, run_id: String) {
    if let Some(c) = agent.runs.lk().get(&run_id) {
        c.cancelled.store(true, Ordering::SeqCst);
        c.notify.notify_waiters();
        // wake a waiter that registered after notify_waiters
        c.notify.notify_one();
    }
}

/// `scope`: "once" | "chat" (until the app closes) | "workspace" (saved: trust this tool here) |
/// "prefix" (saved: run_shell commands starting with `prefix` no longer ask).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn permission_reply(
    agent: State<'_, Agent>,
    call_id: String,
    chat_id: String,
    tool: String,
    allow: bool,
    always: bool,
    scope: Option<String>,
    workspace: Option<String>,
    prefix: Option<String>,
) {
    let scope = scope.unwrap_or_else(|| if always { "chat".into() } else { "once".into() });
    if allow {
        match scope.as_str() {
            "chat" => {
                agent.always.lk().insert((chat_id, tool.clone()));
            }
            "workspace" => {
                if let Some(ws) = workspace.filter(|w| !w.is_empty()) {
                    let mut s = crate::store::load_settings();
                    let k = policy::trust_key(&tool, &ws);
                    if !s.trusted.contains(&k) {
                        s.trusted.push(k);
                        let _ = crate::store::patch_settings(&json!({"trusted": s.trusted}));
                    }
                }
            }
            "prefix" => {
                if let Some(p) = prefix.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()) {
                    let mut s = crate::store::load_settings();
                    let new: Vec<String> =
                        p.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !s.shell_allow.iter().any(|x| x.eq_ignore_ascii_case(l))).collect();
                    if !new.is_empty() {
                        s.shell_allow.extend(new);
                        let _ = crate::store::patch_settings(&json!({"shell_allow": s.shell_allow}));
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(tx) = agent.perms.lk().remove(&call_id) {
        let _ = tx.send(allow);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn thinking_goes_back_only_to_an_engine_that_keeps_it() {
        let m = json!({"role":"assistant","content":"done","reasoning_content":"hm","ui":{"ok":true}});
        assert_eq!(for_engine(&m, true), json!({"role":"assistant","content":"done","reasoning_content":"hm"}));
        assert_eq!(for_engine(&m, false), json!({"role":"assistant","content":"done"}));
    }

    #[test]
    fn auto_run_asks_only_outside_the_workspace() {
        let auto = Gate { run_mode: "auto", protect_external: true, protect_delete: true, protect_dotfiles: true, protect_mcp: true, ask_file_edits: false };
        let shell = |cmd_outside: Option<&'static str>| CallFacts { name: "run_shell", builtin: true, risky: true, outside: cmd_outside, ..Default::default() };
        let edit = |dotfile| CallFacts { name: "edit_file", builtin: true, risky: true, dotfile, ..Default::default() };
        // after Build: commands and edits in the workspace just run
        assert_eq!(auto.check(&shell(None)), None);
        assert_eq!(auto.check(&edit(false)), None);
        assert_eq!(auto.check(&CallFacts { name: "read_file", builtin: true, ..Default::default() }), None);
        // what still asks: outside the workspace, damage, deletes, dotfiles, MCP tools
        assert!(auto.check(&shell(Some("it uses C:\\x"))).unwrap().contains("outside the workspace"));
        assert!(auto.check(&CallFacts { name: "run_shell", builtin: true, risky: true, dangerous: true, ..Default::default() }).is_some());
        assert!(auto.check(&CallFacts { name: "delete_file", builtin: true, risky: true, ..Default::default() }).is_some());
        assert!(auto.check(&edit(true)).is_some());
        assert!(auto.check(&CallFacts { name: "mcp_write", risky: true, ..Default::default() }).is_some());
        // a folder delete or a new package asks in Auto too, unless the user put the command on the allow list
        let del = CallFacts { caution: Some("This deletes folders"), ..shell(None) };
        assert!(auto.check(&del).unwrap().contains("deletes"));
        assert_eq!(auto.check(&CallFacts { listed: true, ..del }), None);
        // protections off: outside the workspace is like inside
        let open = Gate { protect_external: false, protect_mcp: false, ..auto };
        assert_eq!(open.check(&shell(Some("it uses C:\\x"))), None);
        assert_eq!(open.check(&CallFacts { name: "mcp_write", risky: true, ..Default::default() }), None);
        // allow list: listed commands run, others ask; "always allow" from a prompt counts
        let list = Gate { run_mode: "allowlist", ..open };
        assert_eq!(list.check(&CallFacts { listed: true, ..shell(None) }), None);
        assert!(list.check(&shell(None)).is_some());
        assert_eq!(list.check(&CallFacts { allowed: true, ..shell(None) }), None);
        let ask = Gate { run_mode: "ask", ..list };
        assert!(ask.check(&CallFacts { listed: true, ..shell(None) }).is_some());
        assert!(is_dotfile(".env") && is_dotfile("a/.git/config") && !is_dotfile("./app/x.py") && !is_dotfile("../x"));
    }

    #[test]
    fn plan_mode_only_allows_read_only_tools() {
        let ro: HashSet<String> = ["mcp_search".to_string()].into();
        for n in ["read_file", "list_dir", "glob", "grep", "code_map", "submit_plan", "mcp_search"] {
            assert!(plan_mode_allows(n, &ro), "{n}");
        }
        for n in ["write_file", "edit_file", "edit_lines", "move_file", "delete_file", "run_shell", "update_plan", "mcp_delete_everything"] {
            assert!(!plan_mode_allows(n, &ro), "{n}");
        }
        assert!(PLAN_PROMPT.contains("submit_plan") && PLAN_REQUEST_HINT.contains("approval"));
        // a plan on screen is revised in place; once approved it is no longer open
        let plan = json!({"role":"tool","name":"submit_plan","content":"saved","ui":{"plan_doc":{"rel":".harness/plans/01-a.md"}}});
        let ask = json!({"role":"user","content":"make step 2 shorter"});
        let ok = json!({"role":"user","content":"approved","ui":{"approval":{"mode":"build"}}});
        assert_eq!(open_plan(&[plan.clone(), ask.clone()]).as_deref(), Some(".harness/plans/01-a.md"));
        assert_eq!(open_plan(&[plan.clone(), ok.clone(), ask.clone()]), None);
        assert!(open_plan(&[ask]).is_none() && revise_prompt(".harness/plans/01-a.md").contains("edit_file"));
        // plan mode edits the plan document and nothing else
        for ok in [".harness/plans/01-a.md", "./.harness/plans/01-a.md", ".harness\\plans\\01-a.md"] {
            assert!(is_plan_file(ok), "{ok}");
        }
        for bad in ["src/main.rs", ".harness/plans/x.txt", ".harness/plans/../x.md", ".harness/plans/sub/x.md", ".harness/settings.md", "/etc/x.md", ""] {
            assert!(!is_plan_file(bad), "{bad}");
        }
    }

    #[test]
    fn a_picked_skill_is_named_to_the_model() {
        let png = "data:image/png;base64,iVBORw0KGgo=";
        let sent = strip_for_send(&json!({"role":"user","content":"/docs write it","ui":{"skill":"docs"}}));
        let text = sent["content"].as_str().unwrap();
        assert!(text.starts_with("/docs write it\n\n") && text.contains("call use_skill with name \"docs\""), "{text}");
        assert!(sent.get("ui").is_none());
        // with a picture, the note stays in the text part
        let sent = strip_for_send(&json!({"role":"user","content":"/docs this","ui":{"skill":"docs","images":[png]}}));
        assert!(sent["content"][0]["text"].as_str().unwrap().contains("use_skill"));
        // only the user picks skills
        assert_eq!(strip_for_send(&json!({"role":"assistant","content":"hi","ui":{"skill":"docs"}}))["content"], "hi");
    }

    #[test]
    fn user_images_are_sent_as_image_parts() {
        let png = "data:image/png;base64,iVBORw0KGgo=";
        let m = json!({"role":"user","content":"what is this?","ui":{"images":[png, "file:///etc/passwd"]}});
        let sent = strip_for_send(&m);
        assert!(sent.get("ui").is_none());
        let parts = sent["content"].as_array().expect("content becomes a list of parts");
        assert_eq!(parts.len(), 2); // the text and the one real data URL; anything else is dropped
        assert_eq!(parts[0], json!({"type":"text","text":"what is this?"}));
        assert_eq!(parts[1], json!({"type":"image_url","image_url":{"url":png}}));
        let only = strip_for_send(&json!({"role":"user","content":"","ui":{"images":[png]}}));
        assert_eq!(only["content"].as_array().unwrap().len(), 1);
        assert_eq!(strip_for_send(&json!({"role":"user","content":"hi"}))["content"], "hi");
        assert_eq!(strip_for_send(&json!({"role":"assistant","content":"hi","ui":{"images":[png]}}))["content"], "hi");
    }

    #[test]
    fn pictures_cost_context_and_survive_a_summary() {
        let png = "data:image/png;base64,AAAA";
        let plain = json!({"role":"user","content":"hello"});
        let with = json!({"role":"user","content":"hello","ui":{"images":[png, png]}});
        assert_eq!(context::sent_chars(&with), context::sent_chars(&plain) + 2 * context::IMAGE_CHARS);
        let summary = context::build_summary(vec!["earlier".into()], "notes", 3);
        let live = vec![summary, with];
        let w = context::wire(&live, &strip_for_send);
        assert_eq!(w.len(), 1);
        let parts = w[0]["content"].as_array().unwrap();
        assert!(parts[0]["text"].as_str().unwrap().contains("## Current request"));
        assert_eq!(parts.len(), 4); // briefing, the text, two pictures
    }

    use super::*;

    #[test]
    fn assembles_streamed_tool_calls() {
        let mut a = Assembler::default();
        let chunks = [
            json!({"choices":[{"delta":{"reasoning_content":"hm "}}]}),
            json!({"choices":[{"delta":{"content":"Let me look."}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"read_","arguments":"{\"pa"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"file","arguments":"th\":\"a.txt\"}"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":1,"id":"c2","function":{"name":"list_dir","arguments":"{}"}}]}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"completion_tokens":42,"prompt_tokens":900},
                   "timings":{"prompt_n":100,"prompt_ms":250.0,"cache_n":800,"predicted_per_second":30.5}}),
        ];
        let (mut shown, mut progress) = (0, vec![]);
        for c in &chunks {
            for d in a.feed(c) {
                match d {
                    Delta::ToolArgs(n, chars) => progress.push((n, chars)),
                    _ => shown += 1,
                }
            }
        }
        assert_eq!(shown, 2); // text deltas only
        assert_eq!(progress.last().unwrap().0, "list_dir"); // tool-generation progress is reported separately
        assert!(progress.iter().any(|(n, c)| n == "read_file" && *c == 16));
        assert_eq!(a.reasoning, "hm ");
        assert_eq!(a.content, "Let me look.");
        assert_eq!(a.calls[&0], ("c1".to_string(), "read_file".to_string(), "{\"path\":\"a.txt\"}".to_string()));
        assert_eq!(a.calls[&1].1, "list_dir");
        assert_eq!(a.finish.as_deref(), Some("tool_calls"));
        assert_eq!(a.completion_tokens, Some(42));
        assert_eq!((a.prompt_tokens, a.prompt_n, a.cache_n), (Some(900), Some(100), Some(800)));
        assert_eq!(a.server_tok_s, Some(30.5));
    }

    #[test]
    fn reads_groq_usage() {
        let mut a = Assembler::default();
        a.feed(&json!({"choices":[{"delta":{},"finish_reason":"stop"}],"x_groq":{"usage":{"prompt_tokens":1200,"completion_tokens":80}}}));
        assert_eq!((a.prompt_tokens, a.completion_tokens), (Some(1200), Some(80)));
        // a null `usage` doesn't hide it
        let mut b = Assembler::default();
        b.feed(&json!({"usage":null,"choices":[],"x_groq":{"usage":{"prompt_tokens":5,"completion_tokens":6}}}));
        assert_eq!(b.completion_tokens, Some(6));
    }

    #[test]
    fn repair_fills_missing_tool_results_and_drops_orphans() {
        let h = vec![
            json!({"role":"user","content":"hi"}),
            json!({"role":"assistant","content":"","tool_calls":[
                {"id":"a","type":"function","function":{"name":"read_file","arguments":"{}"}},
                {"id":"b","type":"function","function":{"name":"list_dir","arguments":"{}"}}]}),
            json!({"role":"tool","tool_call_id":"a","content":"ok"}),
            // cancelled before "b" ran; then the user typed again
            json!({"role":"user","content":"again"}),
            json!({"role":"tool","tool_call_id":"zzz","content":"orphan"}),
        ];
        let r = repair_history(&h);
        let roles: Vec<&str> = r.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "tool", "user"]);
        assert_eq!(r[2]["content"], "ok");
        assert_eq!(r[3]["tool_call_id"], "b");
        assert_eq!(r[3]["content"], CANCELLED_TOOL);
        // valid history is unchanged
        assert_eq!(repair_history(&r[..4]), r[..4].to_vec());
    }

    #[test]
    fn spots_a_call_wrapped_in_another_tool() {
        let known: HashSet<String> = ["edit_file", "run_shell", "read_file"].iter().map(|s| s.to_string()).collect();
        assert_eq!(mixed_up_call("edit_file", &json!({"run_shell": "python - <<'EOF'\nEOF"}), &known), Some("run_shell"));
        assert_eq!(mixed_up_call("edit_file", &json!({"path": "a", "edits": []}), &known), None);
        assert_eq!(mixed_up_call("read_file", &json!({"read_file": "a"}), &known), None);
    }

    #[test]
    fn the_same_call_may_run_again_after_any_other_call() {
        let mut g = RepeatGuard::default();
        for _ in 0..REPEAT_LIMIT {
            assert!(g.in_a_row("run_shell python t.py") <= REPEAT_LIMIT);
        }
        assert!(g.in_a_row("run_shell python t.py") > REPEAT_LIMIT, "a third time in a row: refused");
        assert_eq!(g.in_a_row("read_file a"), 1);
        assert_eq!(g.in_a_row("run_shell python t.py"), 1, "one other call in between: it runs");
    }

    /// The calls of the saved chat whose last screenshot was refused: the window was resized before each one.
    #[test]
    fn an_mcp_call_may_repeat_more_often() {
        let ro: HashSet<String> = ["playwright__browser_take_screenshot".to_string()].into();
        let mut g = RepeatGuard::default();
        for _ in 0..10 {
            assert_eq!(g.in_a_row("shot"), 1);
            assert_eq!(g.in_a_row("resize"), 1);
        }
        // the same call back to back is still stopped, only later than for Harness's own tools
        let shot = json!({"server":"playwright","tool":"browser_take_screenshot","arguments":{"scale":"css"}});
        let limit = repeat_limit("mcp_call", &shot, false, &ro);
        assert_eq!(limit, REPEAT_LIMIT_MCP_LOOK);
        assert!((0..=limit).map(|_| g.in_a_row("shot")).last().unwrap() > limit);
        // a key may be pressed many times
        let press = json!({"server":"playwright","tool":"browser_press_key","arguments":{"key":"ArrowRight"}});
        assert_eq!(repeat_limit("mcp_call", &press, false, &ro), REPEAT_LIMIT_MCP_ACT);
        // tools offered by their own name count the same way
        assert_eq!(repeat_limit("playwright__browser_take_screenshot", &json!({}), false, &ro), REPEAT_LIMIT_MCP_LOOK);
        assert_eq!(repeat_limit("grep", &json!({}), true, &ro), REPEAT_LIMIT);
        assert!(repeat_refusal("mcp_call", &shot, false, 5).contains("browser_take_screenshot"));
    }

    #[test]
    fn four_failures_in_a_row_mean_stuck() {
        let mut f = FailStreak::default();
        for _ in 0..3 {
            f.record(false, "old_string not found");
        }
        f.record(false, DENIED); // the user said no: not the model going in circles
        assert!(!f.stuck());
        f.record(true, "ok");
        for _ in 0..STUCK_AFTER {
            f.record(false, "missing string argument 'path'");
        }
        assert!(f.stuck());
    }

    #[test]
    fn classifies_engine_errors() {
        assert!(matches!(classify_status(503, "Loading model"), EngineErr::Transient(_)));
        assert!(matches!(classify_status(429, "slow down"), EngineErr::Transient(_)));
        assert!(matches!(classify_status(400, "the request exceeds the available context size, try increasing it"), EngineErr::ContextOverflow(_)));
        assert!(matches!(classify_status(400, "This model's maximum context length is 8192"), EngineErr::ContextOverflow(_)));
        assert!(matches!(classify_status(401, "bad key"), EngineErr::Fatal(_)));
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(2), Duration::from_secs(4));
    }
}

#[cfg(test)]
mod look_tests {
    use super::*;

    /// One call as the loop makes it: counted by key and by what it looks at, then recorded as done (these only look).
    fn step(seen: &mut RepeatGuard, name: &str, args: Value) -> LookCheck {
        let key = format!("{name}{args}");
        seen.in_a_row(&key);
        let look = look_check(name, &args, seen);
        seen.done(false);
        look
    }
    fn shell(cmd: &str) -> Value {
        json!({ "command": cmd })
    }

    /// The thirteen calls of the saved chat that showed the problem, in order (the folders were listed six times).
    #[test]
    fn the_real_run_is_caught_at_the_end_and_noted_on_the_way() {
        let mut s = RepeatGuard::default();
        for p in [".", "webapp", "app", "jobs"] {
            let l = step(&mut s, "list_dir", json!({ "path": p }));
            assert_eq!(l, LookCheck::default(), "the first look at {p} says nothing");
        }
        step(&mut s, "read_file", json!({ "path": "webapp/README.md" }));
        let c6 = step(&mut s, "run_shell", shell("Get-ChildItem -Recurse -Depth 2 -Name | Where-Object { $_ -notmatch 'a|b' } | Select-Object -First 80"));
        assert!(c6.refuse.is_none() && c6.note.is_none(), "{c6:?}");
        assert!(c6.hint.as_deref().is_some_and(|h| h.contains("list_dir")), "a shell command that only looked is told about the tools");
        let c7 = step(&mut s, "run_shell", shell("Get-ChildItem -Recurse -Depth 3 -Name jobs,tooling,common,skeletons,app,.harness | Select-Object -First 60"));
        assert!(c7.refuse.is_none() && c7.note.is_none(), "second look at jobs and app is still fine: {c7:?}");
        let c9 = step(
            &mut s,
            "run_shell",
            shell("Get-ChildItem -Recurse jobs,common,skeletons,app,.harness -Name | Select-Object -First 40; echo ---; Get-Content app/requirements.txt"),
        );
        assert!(c9.refuse.is_none(), "it also reads a file not read before, so it runs");
        let n9 = c9.note.expect("jobs and app have been listed three times now");
        assert!(n9.contains("jobs") && n9.contains("app") && n9.contains("were") && !n9.contains("tooling"), "{n9}");
        let c10 = step(&mut s, "run_shell", shell("Get-ChildItem -Recurse jobs -Name; echo ---; Get-Content tooling/links.py -TotalCount 30"));
        assert!(c10.refuse.is_none() && c10.note.as_deref().is_some_and(|n| n.contains("jobs") && n.contains("was")), "{c10:?}");
        let c11 = step(
            &mut s,
            "run_shell",
            shell("Get-ChildItem -Recurse common,skeletons,jobs,app -Name -Force | Select-Object -First 30; echo ---; Get-Content webapp/requirements.txt"),
        );
        assert!(c11.refuse.is_none() && c11.note.is_some());
        let c12 = step(
            &mut s,
            "run_shell",
            shell("Get-ChildItem jobs/01_build -Recurse -Force | Select-Object FullName,Length; echo ---; Get-Content vendor-tool/settings.ini -TotalCount 10"),
        );
        assert!(c12.refuse.is_none() && c12.note.is_none(), "a new folder and a new file: nothing to say: {c12:?}");
        // the thirteenth only lists the same four folders again, for the fifth time or more
        let c13 = step(&mut s, "run_shell", shell("Get-ChildItem -Recurse jobs -Force | Select-Object FullName,Length; echo ---; Get-ChildItem common,skeletons -Force | Select-Object Name,Length; echo ---; Get-ChildItem app -Force | Select-Object Name,Length"));
        let why = c13.refuse.expect("nothing new in it: it is not run");
        assert!(why.contains("jobs") && why.contains("nothing has changed"), "{why}");
    }

    #[test]
    fn a_change_starts_the_counting_again() {
        let mut s = RepeatGuard::default();
        for _ in 0..4 {
            step(&mut s, "list_dir", json!({ "path": "src" }));
        }
        assert!(look_check("run_shell", &shell("Get-ChildItem src"), &mut s).refuse.is_some(), "listed again and again with nothing changed");
        // the model changes a file: what is in the folder may be different now
        s.done(true);
        let l = look_check("run_shell", &shell("Get-ChildItem src"), &mut s);
        assert!(l.refuse.is_none() && l.note.is_none(), "after a change it may look again: {l:?}");
    }

    #[test]
    fn looking_again_after_another_call_runs_with_a_remark() {
        let mut s = RepeatGuard::default();
        let mut l = LookCheck::default();
        for _ in 0..3 {
            for p in ["src", "docs"] {
                let n = s.in_a_row(p);
                l = look_check("list_dir", &json!({ "path": p }), &mut s).settle(n);
                assert!(l.refuse.is_none(), "{l:?}");
            }
        }
        assert!(l.note.is_some_and(|n| n.contains("already looked at docs")));
        // the very same call three times in a row is refused
        for _ in 0..2 {
            s.in_a_row("docs");
        }
        let n = s.in_a_row("docs");
        assert!(look_check("list_dir", &json!({ "path": "docs" }), &mut s).settle(n).refuse.is_some());
    }

    #[test]
    fn list_dir_read_file_and_the_shell_count_as_one_place() {
        let mut s = RepeatGuard::default();
        for _ in 0..3 {
            step(&mut s, "read_file", json!({ "path": "Config/Settings.TOML" }));
        }
        let r = look_check("run_shell", &shell("Get-Content config\\settings.toml"), &mut s);
        assert!(r.refuse.is_some(), "read three times with read_file, then once more with the shell: {r:?}");
        let mut s = RepeatGuard::default();
        step(&mut s, "list_dir", json!({ "path": "jobs/" }));
        step(&mut s, "list_dir", json!({ "path": "./jobs" }));
        let third = look_check("run_shell", &shell("dir jobs"), &mut s);
        assert!(third.refuse.is_some(), "jobs/, ./jobs and dir jobs are the same folder: {third:?}");
    }

    #[test]
    fn only_a_call_that_can_change_something_restarts_the_counting() {
        let ro: HashSet<String> = ["web__read".to_string()].into();
        let chg = |n: &str, a: Value, builtin: bool| makes_changes(n, &a, builtin, &ro);
        assert!(!chg("run_shell", shell("Get-ChildItem -Recurse jobs; echo ---; Get-Content a.txt"), true), "only looking");
        assert!(chg("run_shell", shell("npm test"), true));
        assert!(chg("run_shell", shell("Get-ChildItem | Remove-Item"), true));
        assert!(chg("run_shell", shell("Get-ChildItem > out.txt"), true));
        for n in ["edit_file", "write_file", "edit_lines", "move_file", "delete_file"] {
            assert!(chg(n, json!({ "path": "a" }), true), "{n}");
        }
        for n in ["read_file", "list_dir", "glob", "grep", "code_map"] {
            assert!(!chg(n, json!({ "path": "a" }), true), "{n}");
        }
        assert!(chg("web__write", json!({}), false) && !chg("web__read", json!({}), false), "tools of a server: unless known to only read");
    }

    #[test]
    fn only_commands_that_look_are_judged() {
        let mut s = RepeatGuard::default();
        for cmd in ["npm test", "git status", "cargo build", "Get-ChildItem | Remove-Item", "python -m pytest"] {
            for _ in 0..5 {
                assert_eq!(look_check("run_shell", &shell(cmd), &mut s), LookCheck::default(), "{cmd}");
            }
        }
        // a background command and other tools are not looked at either
        for _ in 0..5 {
            assert_eq!(look_check("run_shell", &json!({ "command": "Get-ChildItem", "background": true }), &mut s), LookCheck::default());
            assert_eq!(look_check("glob", &json!({ "pattern": "*.rs" }), &mut s), LookCheck::default());
            assert_eq!(look_check("edit_file", &json!({ "path": "a" }), &mut s), LookCheck::default());
        }
    }

    #[test]
    fn a_list_dir_that_repeats_is_refused_and_one_elsewhere_is_not() {
        let mut s = RepeatGuard::default();
        for _ in 0..2 {
            assert!(look_check("list_dir", &json!({ "path": "docs" }), &mut s).refuse.is_none());
        }
        assert!(look_check("list_dir", &json!({ "path": "docs" }), &mut s).refuse.is_some());
        assert!(look_check("list_dir", &json!({ "path": "src" }), &mut s).refuse.is_none());
        assert!(look_check("list_dir", &json!({}), &mut s).refuse.is_none(), "no path means the workspace folder");
    }

    #[test]
    fn the_model_is_steered_towards_the_dedicated_tools_before_it_chooses() {
        let defs = tools::schemas(tools::Tier::Medium).iter().map(|d| d.to_string()).collect::<Vec<_>>().join(" ");
        let sh = tools::schemas(tools::Tier::Medium).into_iter().find(|d| d["function"]["name"] == "run_shell").unwrap().to_string();
        assert!(sh.contains("list_dir") && sh.contains("read_file") && sh.contains("need no approval"), "{sh}");
        assert!(defs.contains("run_shell"));
    }
}

#[cfg(test)]
mod lazy_tests {
    use super::*;

    fn open_gate() -> Gate<'static> {
        Gate { run_mode: "auto", protect_external: true, protect_delete: true, protect_dotfiles: true, protect_mcp: false, ask_file_edits: false }
    }

    #[test]
    fn the_two_meta_tools_are_small_fixed_and_name_no_browser_tool() {
        let defs = tools::lazy_schemas();
        let names: Vec<&str> = defs.iter().map(|d| d["function"]["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["discover_tools", "mcp_call"]);
        let json = Value::from(defs.clone()).to_string();
        // about 200 tokens at 3.5 characters each: a fixed cost whatever the servers offer
        assert!(json.len() < 1400, "{} chars", json.len());
        assert!(!json.contains("browser_") && !json.contains("playwright"));
        assert_eq!(json, Value::from(tools::lazy_schemas()).to_string(), "byte-identical every time: the engine keeps its prompt");
    }

    #[test]
    fn the_unsafe_browser_tool_asks_even_when_everything_is_allowed() {
        let ask = |tool: &str, allowed: bool| {
            let facts = CallFacts {
                name: "playwright__x",
                risky: !playwright::is_read_only(tool),
                allowed,
                always_ask: playwright::always_ask(tool),
                ..Default::default()
            };
            open_gate().check(&facts)
        };
        // protect_mcp is off and the run mode is auto: an ordinary browser click runs, the unsafe one still asks
        assert_eq!(ask("browser_click", false), None);
        assert!(ask("browser_run_code_unsafe", false).is_some());
        // an "always allow" given earlier does not carry over to it
        assert!(ask("browser_run_code_unsafe", true).is_some());
        // looking never asks
        assert_eq!(ask("browser_snapshot", false), None);
        assert_eq!(ask("browser_take_screenshot", false), None);
    }

    #[test]
    fn an_mcp_call_is_judged_as_the_tool_it_reaches() {
        let call = json!({"server":"playwright","tool":"browser_click","arguments":{}});
        assert_eq!(tools::effective_name("mcp_call", &call), "playwright__browser_click");
        assert_eq!(tools::effective_name("read_file", &json!({"path":"a"})), "read_file");
        let none = HashSet::new();
        assert!(makes_changes("mcp_call", &call, false, &none));
        assert!(!makes_changes("mcp_call", &json!({"server":"playwright","tool":"browser_snapshot"}), false, &none));
        assert!(!makes_changes("mcp_call", &json!({"server":"x","tool":"read_thing"}), false, &["x__read_thing".to_string()].into()));
    }

    #[test]
    fn a_picture_from_a_tool_is_kept_as_a_file_and_the_message_names_it() {
        let o = crate::mcp::CallOut { text: "taken".into(), images: vec![crate::mcp::Image { mime: "image/png".into(), data: shots::encode_b64(b"png") }] };
        let (ok, text, extra) = mcp_result(o.clone(), "", "agent-test", true, 10_000);
        assert!(ok && text.starts_with("taken") && text.contains("follow in the next message"));
        let name = extra.unwrap()["shots"][0].as_str().unwrap().to_string();
        assert!(shots::data_url(std::path::Path::new(""), "agent-test", &name).is_some());
        assert!(!text.contains("cG5n"), "the picture's bytes are not in the tool message");
        shots::delete_chat(std::path::Path::new(""), "agent-test");
        // a model that cannot read pictures is told to use text, and nothing is kept
        let (_, text, extra) = mcp_result(o, "", "agent-test", false, 10_000);
        assert!(text.contains("cannot read images") && extra.is_none());
    }
}

#[cfg(test)]
mod working_tests {
    use super::*;

    #[test]
    fn a_progress_check_comes_every_twenty_steps_and_a_warning_before_the_limit() {
        let due: Vec<u32> = (0..100).filter(|t| progress_note(*t, 500).is_some()).collect();
        assert_eq!(due, [19, 39, 59, 79, 99], "steps 20, 40, 60 ... (0-based turn 19, 39 ...)");
        let n = progress_note(19, 500).unwrap();
        assert!(n.contains("step 20 of at most 500") && n.contains("failed twice") && n.contains("ask_user"), "{n}");
        // two steps before the limit: finish up (and that wins over a check on the same step)
        let w = progress_note(57, 60).unwrap();
        assert!(w.contains("step 58 of at most 60") && w.contains("what is done"), "{w}");
        assert!(progress_note(58, 60).is_none() && progress_note(56, 60).is_none());
        let both = progress_note(19, 22).unwrap();
        assert!(both.contains("the run stops soon"), "{both}");
        // a tiny limit (a test run) gets no warning
        assert!(progress_note(1, 4).is_none());
    }

    #[test]
    fn the_workspace_prompt_has_the_sections_and_the_working_rules() {
        let p = workspace_prompt("D:/w", "PowerShell");
        for s in ["Workspace folder: D:/w", "Shell: PowerShell.", "\nLooking:", "\nChanging:", "\nRunning:", "\nWorking:"] {
            assert!(p.contains(s), "missing {s:?}");
        }
        for rule in [
            "thin version working end to end",
            "call screenshot with its address",
            "failed twice",
            "ask_user",
            "Report only what the tool output showed",
            "what is done, what is not",
            "not by tuning against several",
        ] {
            assert!(p.contains(rule), "missing rule {rule:?}");
        }
        // the earlier rules are still there
        for old in ["list_dir, glob, grep and read_file", "edit_lines", "outline=true", "append=true", "background=true", "HTTP 429 or 503"] {
            assert!(p.contains(old), "lost {old:?}");
        }
        assert!(p.len() < 3200, "{} chars: a small model reads all of it on every turn", p.len());
    }

    #[test]
    fn ask_user_options_are_short_strings_at_most_four() {
        let long = "x".repeat(300);
        let args = json!({"question":"q","options":["a", " b ", "", 5, long, "d", "e"]});
        let o = ask_options(&args);
        assert_eq!(o.len(), 4);
        assert_eq!((o[0].as_str(), o[1].as_str()), ("a", "b"));
        assert_eq!(o[2].len(), 120);
        assert!(ask_options(&json!({"question":"q"})).is_empty());
    }

    #[test]
    fn ask_user_is_a_tool_that_needs_no_approval_and_may_be_used_in_plan_mode() {
        let def = tools::ask_schema();
        assert_eq!(def["function"]["name"], "ask_user");
        assert_eq!(def["function"]["parameters"]["required"], json!(["question"]));
        assert!(tools::is_builtin("ask_user") && !tools::needs_approval("ask_user"));
        // looking at a page changes nothing: no approval, and fine in plan and ask mode
        assert!(tools::is_builtin("screenshot") && !tools::needs_approval("screenshot") && plan_mode_allows("screenshot", &HashSet::new()));
        assert!(plan_mode_allows("ask_user", &HashSet::new()));
        assert!(!crate::batch::is_parallel_read("ask_user"), "it waits for a person: nothing runs beside it");
    }

    #[test]
    fn a_picture_saved_by_the_browser_server_is_explained_not_hunted_for() {
        let said = "### Result\n- [Screenshot of viewport](./shot1.png)\n### Ran Playwright code";
        let with_vision = saved_picture_note(said, true, true).unwrap();
        assert!(with_vision.contains("without a filename") && with_vision.contains("do not search for it"), "{with_vision}");
        let without = saved_picture_note(said, true, false).unwrap();
        assert!(without.contains("browser_snapshot") && !without.contains("without a filename"), "{without}");
        // a picture that came back with the result, or no picture at all: nothing to say
        assert_eq!(saved_picture_note(said, false, true), None);
        let here = "### Result\n- [Screenshot of viewport](./.harness/browser/shot1.png)";
        assert!(
            saved_picture_note(here, true, true).unwrap().contains("read_file")
                && saved_picture_note(here, true, true).unwrap().contains(".harness/browser/shot1.png")
        );
        assert_eq!(saved_picture_note("### Page\n- Title: x", true, true), None);
        assert_eq!(saved_picture_note("see [the docs](./readme.md)", true, true), None);
    }
}
