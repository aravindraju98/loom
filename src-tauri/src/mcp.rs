//! MCP client: stdio and streamable-HTTP servers, configured with the usual {"mcpServers": {...}} JSON.
use crate::store;
use crate::util::LockExt;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::oneshot;

const PROTOCOL: &str = "2025-06-18";

#[derive(Serialize, Clone, Debug)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    #[serde(skip)]
    pub schema: Value,
    #[serde(skip)]
    pub read_only: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct ServerStatus {
    pub name: String,
    pub transport: String,
    /// "connecting" | "ready" | "error" | "disabled"
    pub state: String,
    pub error: String,
    pub tools: Vec<ToolInfo>,
    /// started only when the model asks for it (`"lazy": true`); `state` is then "idle" until it does
    pub lazy: bool,
    /// one line for the model about what the server is for (`"summary"`), listed instead of its tools while it is lazy
    pub summary: String,
    /// the process, while one runs
    pub pid: u32,
    /// a lazy server with no calls for this long is stopped (`"idleMinutes"`)
    pub idle_minutes: u64,
}

/// A tool's answer: its text, and any pictures (base64) it returned.
#[derive(Debug, Default, Clone)]
pub struct CallOut {
    pub text: String,
    pub images: Vec<Image>,
}

#[derive(Debug, Clone)]
pub struct Image {
    pub mime: String,
    pub data: String,
}

/// How long a lazy server may take to start: the first `npx` run downloads the package.
const LAZY_START: Duration = Duration::from_secs(180);
/// Most tools one `discover_tools` answer lists, and the most bytes of schema text it returns.
pub const DISCOVER_MAX_TOOLS: usize = 10;
const DISCOVER_DEFAULT_TOOLS: usize = 6;
const DISCOVER_MAX_BYTES: usize = 6000;
const SCHEMA_MAX_BYTES: usize = 1500;
const DEFAULT_IDLE_MINUTES: u64 = 10;

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

#[allow(clippy::large_enum_variant)] // one per configured server; size doesn't matter
enum Transport {
    Stdio { stdin: tokio::sync::Mutex<ChildStdin>, pending: Pending, _child: tokio::sync::Mutex<Child>, pid: u32 },
    Http { url: String, headers: HashMap<String, String>, session: Mutex<Option<String>>, client: reqwest::Client },
}

struct Conn {
    t: Transport,
    next: AtomicU64,
}

impl Conn {
    async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let reply = match &self.t {
            Transport::Stdio { stdin, pending, .. } => {
                let (tx, rx) = oneshot::channel();
                pending.lk().insert(id, tx);
                let mut line = msg.to_string();
                line.push('\n');
                {
                    let mut w = stdin.lock().await;
                    if let Err(e) = w.write_all(line.as_bytes()).await {
                        pending.lk().remove(&id);
                        return Err(format!("write failed: {e}"));
                    }
                    let _ = w.flush().await;
                }
                match tokio::time::timeout(Duration::from_secs(120), rx).await {
                    Ok(Ok(v)) => v,
                    Ok(Err(_)) => return Err("server closed the connection".into()),
                    Err(_) => {
                        pending.lk().remove(&id);
                        return Err(format!("{method} timed out"));
                    }
                }
            }
            Transport::Http { .. } => self.http_post(&msg, Some(id)).await?.ok_or("no response")?,
        };
        if let Some(e) = reply.get("error") {
            return Err(e.get("message").and_then(|m| m.as_str()).unwrap_or("MCP error").to_string());
        }
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn notify(&self, method: &str, params: Value) {
        let msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        match &self.t {
            Transport::Stdio { stdin, .. } => {
                let mut line = msg.to_string();
                line.push('\n');
                let mut w = stdin.lock().await;
                let _ = w.write_all(line.as_bytes()).await;
                let _ = w.flush().await;
            }
            Transport::Http { .. } => {
                let _ = self.http_post(&msg, None).await;
            }
        }
    }

    async fn http_post(&self, msg: &Value, want_id: Option<u64>) -> Result<Option<Value>, String> {
        let Transport::Http { url, headers, session, client } = &self.t else { return Err("not http".into()) };
        let mut rb = client
            .post(url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", PROTOCOL)
            .timeout(Duration::from_secs(120))
            .json(msg);
        for (k, v) in headers {
            rb = rb.header(k, v);
        }
        if let Some(s) = session.lk().clone() {
            rb = rb.header("Mcp-Session-Id", s);
        }
        let resp = rb.send().await.map_err(|e| e.to_string())?;
        if let Some(s) = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            *session.lk() = Some(s.to_string());
        }
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let Some(id) = want_id else { return Ok(None) };
        let is_sse = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).map(|s| s.contains("event-stream")).unwrap_or(false);
        let body = resp.text().await.map_err(|e| e.to_string())?;
        if is_sse {
            for line in body.lines() {
                if let Some(d) = line.strip_prefix("data:") {
                    if let Ok(v) = serde_json::from_str::<Value>(d.trim()) {
                        if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                            return Ok(Some(v));
                        }
                    }
                }
            }
            Err("no response in event stream".into())
        } else {
            serde_json::from_str(&body).map(Some).map_err(|e| e.to_string())
        }
    }
}

/// Find `npx`, `uvx`, `node` etc. the way a shell would (PATH + PATHEXT), so the program can be
/// started directly instead of through `cmd /C`, where config arguments would be re-parsed by
/// cmd.exe (`&`, `|`, `^` …). Rust escapes arguments for .cmd/.bat targets itself.
fn resolve_command(command: &str) -> PathBuf {
    let p = Path::new(command);
    // on Linux, Command finds a bare name on PATH itself and there are no .cmd shims to resolve
    if !cfg!(windows) || p.components().count() > 1 || p.extension().is_some() {
        return p.to_path_buf();
    }
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .filter(|e| !e.is_empty())
        .map(|e| e.to_ascii_lowercase())
        .collect();
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        for e in &exts {
            let cand = dir.join(format!("{command}{e}"));
            if cand.is_file() {
                return cand;
            }
        }
    }
    p.to_path_buf()
}

fn spawn_stdio(name: &str, cfg: &Value) -> Result<Conn, String> {
    let command = cfg["command"].as_str().ok_or("missing 'command'")?;
    let mut args: Vec<String> = cfg["args"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    crate::playwright::cache_off(&mut args, &crate::store::data_dir().join("browser"));
    let exe = resolve_command(command);
    let mut cmd = Command::new(&exe);
    cmd.args(&args);
    if let Some(env) = cfg["env"].as_object() {
        for (k, v) in env {
            if let Some(v) = v.as_str() {
                cmd.env(k, v);
            }
        }
    }
    if let Some(d) = cfg["cwd"].as_str() {
        cmd.current_dir(d);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    crate::platform::background(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", exe.display()))?;
    let pid = child.id().unwrap_or(0);
    crate::procjob::adopt(pid);
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    if let Some(err) = child.stderr.take() {
        let src = format!("mcp:{name}");
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if !l.trim().is_empty() {
                    crate::log::write(crate::log::level_of(&l), &src, &l, None, None);
                }
            }
        });
    }
    let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
    let p2 = pending.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if v.get("method").is_none() {
                if let Some(id) = v.get("id").and_then(|x| x.as_u64()) {
                    if let Some(tx) = p2.lk().remove(&id) {
                        let _ = tx.send(v);
                    }
                }
            }
        }
        // process ended: fail anything still waiting
        p2.lk().clear();
    });
    Ok(Conn { t: Transport::Stdio { stdin: tokio::sync::Mutex::new(stdin), pending, _child: tokio::sync::Mutex::new(child), pid }, next: AtomicU64::new(1) })
}

fn make_http(cfg: &Value) -> Result<Conn, String> {
    let url = cfg["url"].as_str().ok_or("missing 'url'")?.to_string();
    let mut headers = HashMap::new();
    if let Some(h) = cfg["headers"].as_object() {
        for (k, v) in h {
            if let Some(v) = v.as_str() {
                headers.insert(k.clone(), v.to_string());
            }
        }
    }
    Ok(Conn { t: Transport::Http { url, headers, session: Mutex::new(None), client: reqwest::Client::new() }, next: AtomicU64::new(1) })
}

async fn handshake(conn: &Conn) -> Result<Vec<ToolInfo>, String> {
    conn.request("initialize", json!({"protocolVersion":PROTOCOL,"capabilities":{},"clientInfo":{"name":"harness","version":"0.1.0"}})).await?;
    conn.notify("notifications/initialized", json!({})).await;
    let mut tools = vec![];
    let mut cursor: Option<String> = None;
    loop {
        let params = match &cursor {
            Some(c) => json!({"cursor": c}),
            None => json!({}),
        };
        let r = conn.request("tools/list", params).await?;
        for t in r["tools"].as_array().cloned().unwrap_or_default() {
            tools.push(ToolInfo {
                name: t["name"].as_str().unwrap_or("").to_string(),
                description: t["description"].as_str().unwrap_or("").to_string(),
                schema: t.get("inputSchema").cloned().unwrap_or(json!({"type":"object","properties":{}})),
                read_only: t["annotations"]["readOnlyHint"].as_bool().unwrap_or(false),
            });
        }
        cursor = r["nextCursor"].as_str().map(String::from);
        if cursor.is_none() {
            break;
        }
    }
    Ok(tools)
}

/// A server or tool name as it appears in the `server__tool` form.
pub fn sanitize_name(s: &str) -> String {
    sanitize(s)
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

/// A stdio MCP server the app itself talks to (PolyStrata's model store), outside mcp.json and the agent's tools.
pub struct Session(Conn);

impl Session {
    pub async fn start(name: &str, command: &Path, args: &[String], cwd: &Path) -> Result<Self, String> {
        let cfg = json!({"command": command.to_string_lossy(), "args": args, "cwd": cwd.to_string_lossy(),
                         "env": {"PYTHONIOENCODING": "utf-8", "PYTHONUNBUFFERED": "1"}});
        let conn = spawn_stdio(name, &cfg)?;
        conn.request("initialize", json!({"protocolVersion":PROTOCOL,"capabilities":{},"clientInfo":{"name":"harness","version":"0.1.0"}})).await?;
        conn.notify("notifications/initialized", json!({})).await;
        Ok(Self(conn))
    }

    /// Call a tool: its structured result, else its text (parsed when it is JSON). A tool error is an `Err`.
    pub async fn call_tool(&self, name: &str, args: Value) -> Result<Value, String> {
        let r = self.0.request("tools/call", json!({"name": name, "arguments": args})).await?;
        let text: String = r["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
        if r["isError"].as_bool() == Some(true) {
            return Err(if text.is_empty() { format!("{name} failed") } else { text });
        }
        Ok(match r.get("structuredContent") {
            Some(v) if !v.is_null() => v.clone(),
            _ => serde_json::from_str(&text).unwrap_or_else(|_| json!({ "summary": text })),
        })
    }
}

#[derive(Default)]
pub struct Mcp {
    conns: tokio::sync::Mutex<HashMap<String, Arc<Conn>>>,
    status: Mutex<Vec<ServerStatus>>,
    generation: AtomicU64,
    /// configs of the lazy servers, kept to start them when asked
    lazy_cfg: Mutex<HashMap<String, Value>>,
    last_used: Mutex<HashMap<String, Instant>>,
    /// calls running now, per server: a server is never stopped for being idle while one is
    inflight: Mutex<HashMap<String, usize>>,
    /// one start at a time, so two calls do not start the same server twice
    start_gate: tokio::sync::Mutex<()>,
    app: Mutex<Option<AppHandle>>,
    /// the project of the run that calls now ("" for none)
    project: Mutex<String>,
    /// servers started for one project (the browser): its folder
    homes: Mutex<HashMap<String, String>>,
}

/// Counts a call as running (and as use) until it ends.
struct Inflight<'a>(&'a Mcp, String);

impl<'a> Inflight<'a> {
    fn new(m: &'a Mcp, server: &str) -> Self {
        *m.inflight.lk().entry(server.to_string()).or_insert(0) += 1;
        m.touch(server);
        Inflight(m, server.to_string())
    }
}

impl Drop for Inflight<'_> {
    fn drop(&mut self) {
        if let Some(n) = self.0.inflight.lk().get_mut(&self.1) {
            *n = n.saturating_sub(1);
        }
        self.0.touch(&self.1);
    }
}

fn kill_conn(c: &Conn) {
    if let Transport::Stdio { pid, .. } = &c.t {
        crate::platform::kill_tree(*pid);
    }
}

fn pid_of(c: &Conn) -> u32 {
    match &c.t {
        Transport::Stdio { pid, .. } => *pid,
        Transport::Http { .. } => 0,
    }
}

/// The text and pictures of a `tools/call` result. A tool that reports an error is an `Err` with its text.
fn result_out(r: &Value) -> Result<CallOut, String> {
    let mut out = CallOut::default();
    for c in r["content"].as_array().cloned().unwrap_or_default() {
        match c["type"].as_str() {
            Some("text") => {
                out.text.push_str(c["text"].as_str().unwrap_or(""));
                out.text.push('\n');
            }
            Some("image") => match c["data"].as_str().filter(|d| !d.is_empty()) {
                Some(d) => out.images.push(Image { mime: c["mimeType"].as_str().unwrap_or("image/png").to_string(), data: d.to_string() }),
                None => out.text.push_str("[empty image omitted]\n"),
            },
            Some(other) => out.text.push_str(&format!("[{other} content omitted]\n")),
            None => {}
        }
    }
    if out.text.trim().is_empty() && out.images.is_empty() {
        if let Some(sc) = r.get("structuredContent") {
            out.text = sc.to_string();
        }
    }
    out.text = out.text.trim().to_string();
    if r["isError"].as_bool().unwrap_or(false) {
        Err(out.text)
    } else {
        Ok(out)
    }
}

/// Drop what a model does not need to see in a schema, so a listing stays short.
fn slim_schema(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter().filter(|(k, _)| !matches!(k.as_str(), "$schema" | "additionalProperties")).map(|(k, x)| (k.clone(), slim_schema(x))).collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(slim_schema).collect()),
        o => o.clone(),
    }
}

fn first_sentence(s: &str, max: usize) -> String {
    let s = s.trim().replace('\n', " ");
    let end = s.find(". ").map(|i| i + 1).unwrap_or(s.len());
    s[..end.min(s.len())].chars().take(max).collect()
}

/// The tools of `all` that match the query, best first: words match a name (more) or a description, and a query that
/// is a valid regex matches by that too. An empty query matches everything.
fn rank<'a>(all: &'a [ToolInfo], query: &str) -> Vec<&'a ToolInfo> {
    let q = query.trim().to_lowercase();
    let words: Vec<&str> = q.split(|c: char| c.is_whitespace() || c == ',' || c == '|').filter(|w| !w.is_empty()).collect();
    let re = (!q.is_empty()).then(|| regex::Regex::new(&format!("(?i){}", query.trim())).ok()).flatten();
    let mut scored: Vec<(u32, &ToolInfo)> = all
        .iter()
        .filter_map(|t| {
            let (name, desc) = (t.name.to_lowercase(), t.description.to_lowercase());
            let mut s = 0u32;
            for w in &words {
                if name.contains(w) {
                    s += 3;
                }
                if desc.contains(w) {
                    s += 1;
                }
            }
            if let Some(re) = &re {
                if re.is_match(&t.name) {
                    s += 4;
                }
                if re.is_match(&t.description) {
                    s += 2;
                }
            }
            (q.is_empty() || s > 0).then_some((s, t))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    scored.into_iter().map(|(_, t)| t).collect()
}

/// A required argument the call left out.
fn missing_required(schema: &Value, args: &Value) -> Vec<String> {
    schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|k| args.get(*k).is_none_or(Value::is_null))
        .map(String::from)
        .collect()
}

pub fn config_path() -> std::path::PathBuf {
    store::data_dir().join("mcp.json")
}

const DEFAULT_CONFIG: &str = "{\n  \"mcpServers\": {}\n}\n";

pub fn read_config_text() -> String {
    std::fs::read_to_string(config_path()).unwrap_or_else(|_| DEFAULT_CONFIG.to_string())
}

impl Mcp {
    fn set_status(&self, name: &str, f: impl FnOnce(&mut ServerStatus)) {
        let mut g = self.status.lk();
        if let Some(s) = g.iter_mut().find(|s| s.name == name) {
            f(s);
        }
    }

    pub async fn reload(self: &Arc<Self>, app: AppHandle) {
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.shutdown().await;
        let text = read_config_text();
        let cfg: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or(json!({}));
        let servers = cfg.get("mcpServers").or_else(|| cfg.get("servers")).and_then(|v| v.as_object()).cloned().unwrap_or_default();
        {
            let mut st = self.status.lk();
            st.clear();
            for (name, c) in &servers {
                let disabled = c["disabled"].as_bool().unwrap_or(false);
                let lazy = c["lazy"].as_bool().unwrap_or(false);
                st.push(ServerStatus {
                    name: name.clone(),
                    transport: if c.get("url").is_some() { "http".into() } else { "stdio".into() },
                    state: if disabled {
                        "disabled".into()
                    } else if lazy {
                        "idle".into()
                    } else {
                        "connecting".into()
                    },
                    error: String::new(),
                    tools: vec![],
                    lazy,
                    summary: c["summary"].as_str().unwrap_or("").to_string(),
                    pid: 0,
                    idle_minutes: c["idleMinutes"].as_u64().unwrap_or(DEFAULT_IDLE_MINUTES).max(1),
                });
            }
        }
        *self.app.lk() = Some(app.clone());
        {
            let mut lz = self.lazy_cfg.lk();
            lz.clear();
            for (name, c) in &servers {
                if c["lazy"].as_bool().unwrap_or(false) && !c["disabled"].as_bool().unwrap_or(false) {
                    lz.insert(name.clone(), c.clone());
                }
            }
        }
        self.last_used.lk().clear();
        let _ = app.emit("mcp-changed", ());
        for (name, c) in servers {
            // a lazy server starts when the model asks for it (ensure_started), not with the app
            if c["disabled"].as_bool().unwrap_or(false) || c["lazy"].as_bool().unwrap_or(false) {
                continue;
            }
            let me = self.clone();
            let app = app.clone();
            tokio::spawn(async move {
                let conn = if c.get("url").is_some() { make_http(&c) } else { spawn_stdio(&name, &c) };
                let result = match conn {
                    Ok(conn) => {
                        let conn = Arc::new(conn);
                        match tokio::time::timeout(Duration::from_secs(60), handshake(&conn)).await {
                            Ok(Ok(tools)) => Ok((conn, tools)),
                            Ok(Err(e)) => Err(e),
                            Err(_) => Err("handshake timed out".to_string()),
                        }
                    }
                    Err(e) => Err(e),
                };
                if me.generation.load(Ordering::SeqCst) != gen {
                    return; // a newer reload superseded this one
                }
                match &result {
                    Ok((_, tools)) => crate::log::info(&format!("mcp:{name}"), &format!("connected, {} tools", tools.len())),
                    Err(e) => crate::log::error(&format!("mcp:{name}"), &format!("failed to connect: {e}")),
                }
                match result {
                    Ok((conn, tools)) => {
                        let pid = pid_of(&conn);
                        me.conns.lock().await.insert(name.clone(), conn);
                        me.set_status(&name, |s| {
                            s.state = "ready".into();
                            s.tools = tools;
                            s.pid = pid;
                        });
                    }
                    Err(e) => me.set_status(&name, |s| {
                        s.state = "error".into();
                        s.error = e;
                    }),
                }
                let _ = app.emit("mcp-changed", ());
            });
        }
    }

    pub async fn shutdown(&self) {
        let mut g = self.conns.lock().await;
        for (_, c) in g.drain() {
            if let Transport::Stdio { pid, .. } = &c.t {
                crate::platform::kill_tree(*pid);
            }
        }
    }

    pub fn kill_blocking(&self) {
        if let Ok(mut g) = self.conns.try_lock() {
            for (_, c) in g.drain() {
                if let Transport::Stdio { pid, .. } = &c.t {
                    crate::platform::kill_tree(*pid);
                }
            }
        }
    }

    /// Tool schemas in OpenAI format, namespaced `server__tool`, plus which are read-only.
    pub fn tool_defs(&self) -> Vec<(Value, bool)> {
        let mut out = vec![];
        // a lazy server's tools are never in the list, started or not: the model reaches them with discover_tools and mcp_call
        for s in self.status.lk().iter().filter(|s| s.state == "ready" && !s.lazy) {
            for t in &s.tools {
                let name = format!("{}__{}", sanitize(&s.name), sanitize(&t.name));
                out.push((
                    json!({"type":"function","function":{
                        "name": name,
                        "description": format!("[{}] {}", s.name, t.description),
                        "parameters": t.schema}}),
                    t.read_only,
                ));
            }
        }
        out
    }

    pub async fn call(&self, namespaced: &str, args: Value) -> Result<CallOut, String> {
        // find the server + original tool name
        let (server, tool) = {
            let st = self.status.lk();
            let mut found = None;
            for s in st.iter() {
                for t in &s.tools {
                    if format!("{}__{}", sanitize(&s.name), sanitize(&t.name)) == namespaced {
                        found = Some((s.name.clone(), t.name.clone()));
                    }
                }
            }
            found.ok_or_else(|| format!("unknown MCP tool {namespaced}"))?
        };
        let conn = self.conns.lock().await.get(&server).cloned().ok_or("MCP server not connected")?;
        let r = conn.request("tools/call", json!({"name": tool, "arguments": args})).await?;
        result_out(&r)
    }

    fn touch(&self, name: &str) {
        self.last_used.lk().insert(name.to_string(), Instant::now());
    }

    fn emit_changed(&self) {
        if let Some(app) = self.app.lk().clone() {
            let _ = app.emit("mcp-changed", ());
        }
    }

    /// The lazy servers as (name, summary), by name: what the system prompt lists in place of their tools.
    pub fn lazy_servers(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            self.status.lk().iter().filter(|s| s.lazy && s.state != "disabled").map(|s| (s.name.clone(), s.summary.clone())).collect();
        v.sort();
        v
    }

    /// A tool of a server, as its `tools/list` described it (known once the server has started).
    pub fn tool(&self, server: &str, tool: &str) -> Option<ToolInfo> {
        self.status.lk().iter().find(|s| s.name == server)?.tools.iter().find(|t| t.name == tool).cloned()
    }

    /// The project the next calls are for. A browser started for another project is stopped, so that it starts again with
    /// this one's folder (not while a call is running in it).
    pub async fn use_project(&self, ws: &str) {
        *self.project.lk() = ws.trim().to_string();
        let other: Vec<String> = self.homes.lk().iter().filter(|(_, h)| h.as_str() != ws.trim()).map(|(n, _)| n.clone()).collect();
        for n in other {
            if self.inflight.lk().get(&n).copied().unwrap_or(0) == 0 {
                let _ = self.stop(&n).await;
            }
        }
    }

    /// Start a lazy server if it is not running: spawn it, shake hands, list its tools. Safe to call from several places at once.
    pub async fn ensure_started(&self, name: &str) -> Result<(), String> {
        if self.conns.lock().await.contains_key(name) {
            self.touch(name);
            return Ok(());
        }
        let _gate = self.start_gate.lock().await;
        if self.conns.lock().await.contains_key(name) {
            self.touch(name);
            return Ok(());
        }
        let mut cfg = {
            let lz = self.lazy_cfg.lk();
            match lz.get(name) {
                Some(c) => c.clone(),
                None => {
                    let known: Vec<&str> = lz.keys().map(String::as_str).collect();
                    return Err(format!(
                        "'{name}' is not an optional tool server. Available: {}.",
                        if known.is_empty() { "none".to_string() } else { known.join(", ") }
                    ));
                }
            }
        };
        let project = self.project.lk().clone();
        let home = crate::playwright::in_project(&mut cfg, Path::new(&project), &crate::store::data_dir().join("browser"));
        let gen = self.generation.load(Ordering::SeqCst);
        self.set_status(name, |s| {
            s.state = "connecting".into();
            s.error.clear();
        });
        self.emit_changed();
        crate::log::info(&format!("mcp:{name}"), "starting on demand");
        let started = match if cfg.get("url").is_some() { make_http(&cfg) } else { spawn_stdio(name, &cfg) } {
            Ok(conn) => {
                let conn = Arc::new(conn);
                match tokio::time::timeout(LAZY_START, handshake(&conn)).await {
                    Ok(Ok(tools)) => Ok((conn, tools)),
                    Ok(Err(e)) => {
                        kill_conn(&conn);
                        Err(e)
                    }
                    Err(_) => {
                        kill_conn(&conn);
                        Err("the server did not answer in time (the first start downloads it; try again)".to_string())
                    }
                }
            }
            Err(e) => Err(e),
        };
        if self.generation.load(Ordering::SeqCst) != gen {
            if let Ok((c, _)) = &started {
                kill_conn(c);
            }
            return Err("the MCP settings changed while the server was starting; try again".into());
        }
        match started {
            Ok((conn, tools)) => {
                crate::log::info(&format!("mcp:{name}"), &format!("started, {} tools", tools.len()));
                let pid = pid_of(&conn);
                self.conns.lock().await.insert(name.to_string(), conn);
                if home {
                    self.homes.lk().insert(name.to_string(), project);
                } else {
                    self.homes.lk().remove(name);
                }
                self.touch(name);
                self.set_status(name, |s| {
                    s.state = "ready".into();
                    s.tools = tools;
                    s.pid = pid;
                });
                self.emit_changed();
                Ok(())
            }
            Err(e) => {
                crate::log::error(&format!("mcp:{name}"), &format!("failed to start: {e}"));
                self.set_status(name, |s| {
                    s.state = "error".into();
                    s.error = e.clone();
                    s.pid = 0;
                });
                self.emit_changed();
                Err(format!("could not start {name}: {e}"))
            }
        }
    }

    /// Stop a lazy server's process (and everything it started). It starts again on the next request.
    pub async fn stop(&self, name: &str) -> Result<(), String> {
        if !self.lazy_cfg.lk().contains_key(name) {
            return Err(format!("'{name}' is not an optional tool server"));
        }
        self.homes.lk().remove(name);
        if let Some(c) = self.conns.lock().await.remove(name) {
            kill_conn(&c);
            crate::log::info(&format!("mcp:{name}"), "stopped");
        }
        self.set_status(name, |s| {
            if s.state != "error" {
                s.state = "idle".into();
            }
            s.pid = 0;
        });
        self.emit_changed();
        Ok(())
    }

    /// Stop the lazy servers that have had no call for their idle time. Returns their names.
    pub async fn sweep(&self, now: Instant) -> Vec<String> {
        let running: Vec<(String, u64)> = self.status.lk().iter().filter(|s| s.lazy && s.state == "ready").map(|s| (s.name.clone(), s.idle_minutes)).collect();
        let mut stopped = vec![];
        for (name, minutes) in running {
            if self.inflight.lk().get(&name).copied().unwrap_or(0) > 0 {
                continue;
            }
            let idle = self.last_used.lk().get(&name).map(|t| now.saturating_duration_since(*t)).unwrap_or(Duration::MAX);
            if idle >= Duration::from_secs(minutes * 60) && self.stop(&name).await.is_ok() {
                crate::log::info(&format!("mcp:{name}"), &format!("stopped after {minutes} idle minutes"));
                stopped.push(name);
            }
        }
        stopped
    }

    /// `discover_tools`: start the server if needed and describe the tools that match `query`: at most `max` of them
    /// (never more than DISCOVER_MAX_TOOLS) and at most DISCOVER_MAX_BYTES of text, so a broad query cannot fill the
    /// context. An empty query lists names and one line each, without their arguments.
    pub async fn discover(&self, server: &str, query: &str, max: Option<usize>) -> Result<String, String> {
        self.ensure_started(server).await?;
        let _busy = Inflight::new(self, server);
        let tools = self.status.lk().iter().find(|s| s.name == server).map(|s| s.tools.clone()).unwrap_or_default();
        if tools.is_empty() {
            return Ok(format!("{server} started but lists no tools."));
        }
        let hits = rank(&tools, query);
        let listing = query.trim().is_empty();
        let want = if listing { 40 } else { max.unwrap_or(DISCOVER_DEFAULT_TOOLS).clamp(1, DISCOVER_MAX_TOOLS) };
        let budget = if listing { 3000 } else { DISCOVER_MAX_BYTES };
        if hits.is_empty() {
            let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
            return Ok(format!("No {server} tool matches \"{}\". Its tools: {}.", query.trim(), names.join(", ")));
        }
        let mut text = if listing {
            format!("{server} has {} tools. Ask again with a query (a tool name or a word) to get a tool's arguments; call one with mcp_call.\n", tools.len())
        } else {
            format!(
                "{} of {server}'s {} tools match \"{}\". Call one with mcp_call(server, tool, arguments).\n",
                hits.len().min(want),
                tools.len(),
                query.trim()
            )
        };
        let mut shown = 0;
        for t in hits.iter().take(want) {
            let ask = if crate::playwright::always_ask(&t.name) { " [asks the user every time]" } else { "" };
            let mut block = format!("\n- {}: {}{ask}", t.name, first_sentence(&t.description, 200));
            if !listing {
                let slim = slim_schema(&t.schema).to_string();
                let args = if slim.len() <= SCHEMA_MAX_BYTES {
                    slim
                } else {
                    let props: Vec<&str> = t.schema["properties"].as_object().map(|m| m.keys().map(String::as_str).collect()).unwrap_or_default();
                    let req: Vec<&str> = t.schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                    format!("(schema too long to show) properties: {}; required: {}", props.join(", "), req.join(", "))
                };
                block.push_str(&format!("\n  arguments: {args}"));
            }
            if shown > 0 && text.len() + block.len() > budget {
                break;
            }
            text.push_str(&block);
            shown += 1;
        }
        if hits.len() > shown {
            text.push_str(&format!("\n\n({} more match; use a narrower query to see them.)", hits.len() - shown));
        }
        Ok(text)
    }

    /// `mcp_call`: call a tool of a lazy server (started if needed). The server judges the arguments (a schema can list an
    /// argument as required that the server has a default for); when it refuses a call that left out required ones, its
    /// error is given with the tool's arguments.
    pub async fn call_lazy(&self, server: &str, tool: &str, mut args: Value) -> Result<CallOut, String> {
        self.ensure_started(server).await?;
        let info = self.tool(server, tool).ok_or_else(|| format!("{server} has no tool '{tool}'. Use discover_tools to see its tools."))?;
        if !args.is_object() {
            return Err("arguments must be a JSON object".into());
        }
        if self.homes.lk().contains_key(server) {
            crate::playwright::file_beside_the_others(&mut args);
        }
        let missing = missing_required(&info.schema, &args);
        let conn = self.conns.lock().await.get(server).cloned().ok_or("MCP server not connected")?;
        let _busy = Inflight::new(self, server);
        match conn.request("tools/call", json!({"name": tool, "arguments": args})).await {
            Ok(r) => match result_out(&r) {
                Err(text) if !missing.is_empty() => Err(format!(
                    "{text}
(The schema lists {} as required. The tool's arguments: {})",
                    missing.join(", "),
                    slim_schema(&info.schema)
                )),
                other => other,
            },
            Err(e) => {
                // the process died: forget it, so the next request starts a fresh one
                if e.starts_with("server closed") || e.starts_with("write failed") {
                    let _ = self.stop(server).await;
                }
                Err(e)
            }
        }
    }
}

#[tauri::command]
pub fn mcp_status(mcp: State<'_, Arc<Mcp>>) -> Vec<ServerStatus> {
    mcp.status.lk().clone()
}

#[tauri::command]
pub fn mcp_get_config() -> String {
    read_config_text()
}

#[tauri::command]
pub async fn mcp_save_config(app: AppHandle, mcp: State<'_, Arc<Mcp>>, text: String) -> Result<(), String> {
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("invalid JSON: {e}"))?;
    if !v.get("mcpServers").map(|s| s.is_object()).unwrap_or(false) {
        return Err("config needs an \"mcpServers\" object".into());
    }
    crate::util::write_atomic(&config_path(), text.as_bytes()).map_err(|e| format!("could not save MCP config: {e}"))?;
    let m = mcp.inner().clone();
    m.reload(app).await;
    Ok(())
}

/// Stop a lazy server's process now (Settings → MCP). It starts again the next time the model asks for it.
#[tauri::command]
pub async fn mcp_stop(mcp: State<'_, Arc<Mcp>>, name: String) -> Result<(), String> {
    mcp.stop(&name).await
}

/// Every half minute: stop the lazy servers that have been idle for their idle time.
pub fn spawn_idle_sweeper(mcp: Arc<Mcp>) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        loop {
            tick.tick().await;
            mcp.sweep(Instant::now()).await;
        }
    });
}

#[tauri::command]
pub async fn mcp_reload(app: AppHandle, mcp: State<'_, Arc<Mcp>>) -> Result<(), String> {
    let m = mcp.inner().clone();
    m.reload(app).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stdio_roundtrip_with_stub_server() {
        // A tiny MCP server written in PowerShell would be slow to start; use python (installed here).
        let script = r#"
import sys, json
for line in sys.stdin:
    m = json.loads(line)
    if 'id' not in m: continue
    meth = m['method']
    if meth == 'initialize':
        r = {'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'stub','version':'1'}}
    elif meth == 'tools/list':
        r = {'tools':[{'name':'echo','description':'echo text','inputSchema':{'type':'object','properties':{'text':{'type':'string'}}}}]}
    elif meth == 'tools/call':
        r = {'content':[{'type':'text','text':'echo:'+m['params']['arguments'].get('text','')}]}
    else:
        r = {}
    print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':r}), flush=True)
"#;
        let path = std::env::temp_dir().join("harness_stub_mcp.py");
        std::fs::write(&path, script).unwrap();
        let py = "python.exe";
        let cfg = json!({"command": py, "args": [path.to_str().unwrap()]});
        let conn = spawn_stdio("test", &cfg).unwrap();
        let tools = handshake(&conn).await.unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "echo");
        let r = conn.request("tools/call", json!({"name":"echo","arguments":{"text":"hi"}})).await.unwrap();
        assert_eq!(r["content"][0]["text"], "echo:hi");
    }

    // ---- lazy servers ----

    const LAZY_STUB: &str = r#"
import sys, json, os
open(sys.argv[1], 'w').write(str(os.getpid()))
N = int(sys.argv[2]) if len(sys.argv) > 2 else 1
big = {'type':'object','properties':{('p%d' % i):{'type':'string','description':'x' * 40} for i in range(8)},'required':['p0'],'additionalProperties':False,'$schema':'x'}
tools = [{'name':'echo','description':'Echo text back. Second sentence.','inputSchema':{'type':'object','properties':{'text':{'type':'string'}},'required':['text']}},
         {'name':'shot','description':'Take a picture.','inputSchema':{'type':'object','properties':{}}},
         {'name':'danger_run_code_unsafe','description':'Run code.','inputSchema':{'type':'object','properties':{}}},
         {'name':'strict','description':'Needs a.','inputSchema':{'type':'object','properties':{'a':{'type':'string'}},'required':['a']}}]
tools += [{'name':'tool_%d' % i,'description':'bulk tool number %d for tests' % i,'inputSchema':big} for i in range(N)]
for line in sys.stdin:
    m = json.loads(line)
    if 'id' not in m: continue
    meth = m['method']
    if meth == 'initialize':
        r = {'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'stub','version':'1'}}
    elif meth == 'tools/list':
        r = {'tools':tools}
    elif meth == 'tools/call':
        n = m['params']['name']
        if n == 'shot':
            r = {'content':[{'type':'text','text':'shot taken'},{'type':'image','data':'aGk=','mimeType':'image/png'}]}
        elif n == 'strict' and 'a' not in m['params']['arguments']:
            r = {'isError':True,'content':[{'type':'text','text':'invalid arguments: a is required'}]}
        else:
            r = {'content':[{'type':'text','text':'echo:'+m['params']['arguments'].get('text','')}]}
    else:
        r = {}
    print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':r}), flush=True)
"#;

    fn alive(pid: u32) -> bool {
        #[cfg(windows)]
        {
            let o = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
            String::from_utf8_lossy(&o.stdout).split_whitespace().any(|w| w == pid.to_string())
        }
        #[cfg(unix)]
        {
            std::process::Command::new("kill").args(["-0", &pid.to_string()]).status().map(|s| s.success()).unwrap_or(false)
        }
    }

    async fn gone(pid: u32) -> bool {
        for _ in 0..40 {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }

    /// An Mcp with one lazy stub server named "stub"; the stub writes its process id to the returned file.
    fn lazy_mcp(tag: &str, tools: usize, idle_minutes: u64) -> (Mcp, PathBuf) {
        let dir = std::env::temp_dir().join(format!("harness_lazy_{tag}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("stub.py");
        std::fs::write(&script, LAZY_STUB).unwrap();
        let pidfile = dir.join("pid.txt");
        let cfg = json!({"command":"python.exe","args":[script.to_str().unwrap(), pidfile.to_str().unwrap(), tools.to_string()],"lazy":true,"idleMinutes":idle_minutes,"summary":"a stub"});
        let m = Mcp::default();
        m.status.lk().push(ServerStatus {
            name: "stub".into(),
            transport: "stdio".into(),
            state: "idle".into(),
            error: String::new(),
            tools: vec![],
            lazy: true,
            summary: "a stub".into(),
            pid: 0,
            idle_minutes,
        });
        m.lazy_cfg.lk().insert("stub".into(), cfg);
        (m, pidfile)
    }

    fn pid_in(f: &Path) -> u32 {
        std::fs::read_to_string(f).unwrap().trim().parse().unwrap()
    }

    #[tokio::test]
    async fn a_lazy_server_starts_when_asked_is_listed_by_name_and_stops_when_idle() {
        let (m, pidfile) = lazy_mcp("life", 1, 10);
        // configured but not running: only its name and summary are known, no tools, no process
        assert_eq!(m.lazy_servers(), vec![("stub".to_string(), "a stub".to_string())]);
        assert!(m.status.lk()[0].tools.is_empty() && m.conns.lock().await.is_empty() && !pidfile.exists());
        assert!(m.tool("stub", "echo").is_none());

        let found = m.discover("stub", "echo text", None).await.unwrap();
        assert!(found.contains("- echo: Echo text back."), "{found}");
        assert!(found.contains("\"required\":[\"text\"]") && !found.contains("Second sentence"), "{found}");
        assert!(!found.contains("additionalProperties"), "{found}");
        let pid = pid_in(&pidfile);
        assert!(alive(pid));
        assert_eq!(m.status.lk()[0].state, "ready");
        assert!(m.status.lk()[0].pid > 0);

        let r = m.call_lazy("stub", "echo", json!({"text": "hi"})).await.unwrap();
        assert_eq!(r.text, "echo:hi");
        // the server judges the arguments: a call that leaves out a "required" one still goes through when it accepts it
        assert_eq!(m.call_lazy("stub", "echo", json!({})).await.unwrap().text, "echo:");
        // and when it refuses, the answer carries the tool's arguments
        let miss = m.call_lazy("stub", "strict", json!({})).await.unwrap_err();
        assert!(miss.contains("invalid arguments") && miss.contains("lists a as required") && miss.contains("\"properties\""), "{miss}");
        assert_eq!(m.call_lazy("stub", "strict", json!({"a": "x"})).await.unwrap().text, "echo:");
        assert!(m.call_lazy("stub", "nope", json!({})).await.unwrap_err().contains("no tool 'nope'"));
        let shot = m.call_lazy("stub", "shot", json!({})).await.unwrap();
        assert_eq!((shot.text.as_str(), shot.images.len(), shot.images[0].mime.as_str()), ("shot taken", 1, "image/png"));

        // not idle long enough: kept; idle long enough: stopped, process gone, tools still known
        assert!(m.sweep(Instant::now() + Duration::from_secs(5 * 60)).await.is_empty());
        assert!(alive(pid));
        assert_eq!(m.sweep(Instant::now() + Duration::from_secs(11 * 60)).await, vec!["stub".to_string()]);
        assert!(gone(pid).await, "the server process must be gone after the idle stop");
        assert_eq!(m.status.lk()[0].state, "idle");
        assert!(m.tool("stub", "echo").is_some());

        // asked again: a new process
        m.call_lazy("stub", "echo", json!({"text": "again"})).await.unwrap();
        let pid2 = pid_in(&pidfile);
        assert_ne!(pid, pid2);
        m.shutdown().await;
        assert!(gone(pid2).await, "shutdown must leave no server process behind");
    }

    #[tokio::test]
    async fn a_call_in_flight_keeps_the_server_from_being_stopped() {
        let (m, pidfile) = lazy_mcp("busy", 1, 1);
        m.ensure_started("stub").await.unwrap();
        let busy = Inflight::new(&m, "stub");
        assert!(m.sweep(Instant::now() + Duration::from_secs(3600)).await.is_empty());
        drop(busy);
        assert_eq!(m.sweep(Instant::now() + Duration::from_secs(3600)).await.len(), 1);
        assert!(gone(pid_in(&pidfile)).await);
    }

    #[tokio::test]
    async fn discover_output_is_capped_however_broad_the_query() {
        let (m, _) = lazy_mcp("cap", 40, 10);
        let broad = m.discover("stub", "tool", Some(500)).await.unwrap();
        let entries = broad.matches("\n- ").count();
        assert!(entries <= DISCOVER_MAX_TOOLS, "{entries} tools listed");
        assert!(broad.len() <= DISCOVER_MAX_BYTES + 400, "{} bytes", broad.len());
        assert!(broad.contains("more match"), "{broad}");
        let one = m.discover("stub", "tool_3", Some(1)).await.unwrap();
        assert_eq!(one.matches("\n- ").count(), 1);
        // no query: names only, no schemas
        let all = m.discover("stub", "", None).await.unwrap();
        assert!(all.contains("- echo:") && !all.contains("arguments:"), "{all}");
        assert!(m.discover("stub", "zzzz", None).await.unwrap().starts_with("No stub tool matches"));
        assert!(m.discover("stub", "run_code", None).await.unwrap().contains("[asks the user every time]"));
        let unknown = m.discover("nope", "x", None).await.unwrap_err();
        assert!(unknown.contains("Available: stub"), "{unknown}");
        m.shutdown().await;
    }

    #[tokio::test]
    async fn a_lazy_server_adds_no_tool_schemas_idle_or_running() {
        let (m, _) = lazy_mcp("foot", 5, 10);
        // configured but not started: nothing in the tool list at all
        assert!(m.tool_defs().is_empty());
        m.discover("stub", "echo", None).await.unwrap();
        assert_eq!(m.status.lk()[0].state, "ready");
        assert!(!m.status.lk()[0].tools.is_empty());
        // started, tools known: still none (they would change the start of the prompt the engine has read)
        assert!(m.tool_defs().is_empty(), "a running lazy server must not put its tools in the list");
        m.shutdown().await;
    }

    #[test]
    fn ranking_slimming_and_required_arguments() {
        let mk = |n: &str, d: &str| ToolInfo { name: n.into(), description: d.into(), schema: json!({}), read_only: false };
        let all = vec![
            mk("browser_click", "Click an element"),
            mk("browser_take_screenshot", "Take a screenshot of the page"),
            mk("browser_snapshot", "Accessibility snapshot, better than screenshot"),
        ];
        let r: Vec<&str> = rank(&all, "screenshot").iter().map(|t| t.name.as_str()).collect();
        assert_eq!(r, ["browser_take_screenshot", "browser_snapshot"], "a name match outranks a description match");
        assert_eq!(rank(&all, "").len(), 3);
        assert_eq!(rank(&all, "snap|click").len(), 2, "a regex alternation works");
        assert!(rank(&all, "(").len() <= 3, "an invalid regex is just words");
        assert_eq!(
            slim_schema(&json!({"$schema":"x","additionalProperties":false,"properties":{"a":{"type":"string","additionalProperties":false}}})),
            json!({"properties":{"a":{"type":"string"}}})
        );
        assert_eq!(missing_required(&json!({"required":["a","b"]}), &json!({"a":1})), vec!["b".to_string()]);
        assert!(missing_required(&json!({}), &json!({})).is_empty());
    }

    #[test]
    fn results_keep_text_and_pictures_and_report_tool_errors() {
        let r = result_out(&json!({"content":[{"type":"text","text":"a"},{"type":"image","data":"aGk=","mimeType":"image/jpeg"},{"type":"audio","data":"x"}]}))
            .unwrap();
        assert!(r.text.starts_with('a') && r.text.contains("[audio content omitted]"));
        assert_eq!((r.images.len(), r.images[0].mime.as_str(), r.images[0].data.as_str()), (1, "image/jpeg", "aGk="));
        assert_eq!(result_out(&json!({"content":[{"type":"text","text":"bad"}],"isError":true})).unwrap_err(), "bad");
        assert_eq!(result_out(&json!({"content":[],"structuredContent":{"k":1}})).unwrap().text, "{\"k\":1}");
    }

    /// Every process below `pid` (Windows: through WMI; elsewhere: ps).
    fn descendants(pid: u32) -> Vec<u32> {
        #[cfg(windows)]
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &format!("$a = Get-CimInstance Win32_Process; function k($p) {{ $a | Where-Object ParentProcessId -eq $p | ForEach-Object {{ $_.ProcessId; k $_.ProcessId }} }}; k {pid}")])
            .output()
            .unwrap();
        #[cfg(unix)]
        let out = std::process::Command::new("sh").args(["-c", &format!("pgrep -P {pid}; for c in $(pgrep -P {pid}); do pgrep -P $c; done")]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).split_whitespace().filter_map(|w| w.parse().ok()).collect()
    }

    /// Needs Node, the network (npx fetches @playwright/mcp) and an installed Edge or Chrome: run by hand with
    /// `cargo test live_playwright -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_playwright() {
        let dir = std::env::temp_dir().join(format!("harness_live_pw_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("index.html"),
            "<!doctype html><title>Live test</title><h1>Hello browser</h1><button id=go>Press me</button><script>console.error('boom from the page')</script>",
        )
        .unwrap();
        // ended even when an assertion fails below
        struct Web(std::process::Child);
        impl Drop for Web {
            fn drop(&mut self) {
                let _ = self.0.kill();
            }
        }
        let _web = Web(std::process::Command::new("python.exe")
            .args(["-m", "http.server", "8765", "--bind", "127.0.0.1"])
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap());
        tokio::time::sleep(Duration::from_secs(2)).await;

        let browser = crate::playwright::detect_browser();
        println!("browser found: {browser:?}");
        let cfg = crate::playwright::preset(true, true, browser.as_ref(), &dir);
        println!("config: {cfg}");
        let m = Mcp::default();
        m.status.lk().push(ServerStatus {
            name: "playwright".into(),
            transport: "stdio".into(),
            state: "idle".into(),
            error: String::new(),
            tools: vec![],
            lazy: true,
            summary: "x".into(),
            pid: 0,
            idle_minutes: 10,
        });
        m.lazy_cfg.lk().insert("playwright".into(), cfg);
        assert!(m.tool_defs().is_empty() && m.conns.lock().await.is_empty());

        let t0 = Instant::now();
        let found = m.discover("playwright", "screenshot", None).await.unwrap();
        println!(
            "started and discovered in {:?}
{found}",
            t0.elapsed()
        );
        assert!(found.contains("browser_take_screenshot"), "{found}");
        let all = m.discover("playwright", "browser", Some(500)).await.unwrap();
        println!(
            "broad query: {} bytes, {} tools listed",
            all.len(),
            all.matches(
                "
- "
            )
            .count()
        );
        assert!(
            all.matches(
                "
- "
            )
            .count()
                <= DISCOVER_MAX_TOOLS
        );
        let names: Vec<String> = m.status.lk()[0].tools.iter().map(|t| t.name.clone()).collect();
        println!("all {} tools: {}", names.len(), names.join(", "));

        let nav = m.call_lazy("playwright", "browser_navigate", json!({"url": "http://127.0.0.1:8765/index.html"})).await.unwrap();
        println!("navigate: {}", nav.text.chars().take(300).collect::<String>());
        let snap = m.call_lazy("playwright", "browser_snapshot", json!({})).await.unwrap();
        println!("snapshot: {}", snap.text);
        assert!(snap.text.contains("Hello browser") && snap.text.contains("Press me"));
        let con = m.call_lazy("playwright", "browser_console_messages", json!({"level": "error"})).await.unwrap();
        println!("console: {}", con.text);
        let shot = m.call_lazy("playwright", "browser_take_screenshot", json!({})).await.unwrap();
        println!("screenshot: text={:?} images={}", shot.text.chars().take(120).collect::<String>(), shot.images.len());
        assert_eq!(shot.images.len(), 1, "the screenshot must come back as an image");
        let bytes = crate::shots::decode_b64(&shot.images[0].data).unwrap();
        println!("image: {} bytes, {}", bytes.len(), shot.images[0].mime);
        assert!(bytes.len() > 1000);
        if let Ok(out) = std::env::var("HARNESS_LIVE_SHOT") {
            std::fs::write(out, &bytes).unwrap();
        }
        let net = m.call_lazy("playwright", "browser_network_requests", json!({})).await.unwrap();
        println!("network: {}", net.text.chars().take(200).collect::<String>());

        let pid = m.status.lk()[0].pid;
        let kids = descendants(pid);
        println!("server pid {pid}, {} descendant processes (node, browser...)", kids.len());
        assert!(!kids.is_empty(), "the browser is a child of the server");
        m.stop("playwright").await.unwrap();
        for k in std::iter::once(pid).chain(kids.iter().copied()) {
            assert!(gone(k).await, "process {k} must not outlive the stop");
        }
        println!("stopped: server and all {} descendants are gone", kids.len());

        // after the idle stop the next request starts a fresh one
        let again = m.call_lazy("playwright", "browser_navigate", json!({"url": "http://127.0.0.1:8765/index.html"})).await;
        println!("restart after stop: {:?}", again.map(|o| o.text.len()));
        let pid2 = m.status.lk()[0].pid;
        let kids2 = descendants(pid2);
        m.shutdown().await;
        for k in std::iter::once(pid2).chain(kids2.iter().copied()) {
            assert!(gone(k).await, "process {k} must not outlive shutdown");
        }
        println!("shutdown: everything gone");
    }

    /// A changed stylesheet must reach the page although the server says it may be kept for an hour. By hand, as above:
    /// `cargo test live_browser_cache -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_browser_cache_is_off() {
        const SERVER: &str = "
import http.server
n = 0
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        global n
        css = self.path == '/s.css'
        n += css
        body = ('h1{width:%dpx}' % (100 * n)) if css else '<!doctype html><link rel=stylesheet href=/s.css><h1>x</h1>'
        self.send_response(200)
        self.send_header('Content-Type', 'text/css' if css else 'text/html')
        self.send_header('Cache-Control', 'max-age=3600')
        self.end_headers()
        self.wfile.write(body.encode())
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(('127.0.0.1', 8766), H).serve_forever()
";
        let dir = std::env::temp_dir().join(format!("harness_live_cache_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        struct Web(std::process::Child);
        impl Drop for Web {
            fn drop(&mut self) {
                let _ = self.0.kill();
            }
        }
        let _web = Web(std::process::Command::new("python.exe").args(["-c", SERVER]).spawn().unwrap());
        tokio::time::sleep(Duration::from_secs(2)).await;
        let cfg = crate::playwright::preset(true, true, crate::playwright::detect_browser().as_ref(), &dir);
        let conn = spawn_stdio("playwright", &cfg).unwrap();
        handshake(&conn).await.unwrap();
        let mut widths = vec![];
        for page in ["/", "/?v=2"] {
            let url = format!("http://127.0.0.1:8766{page}");
            conn.request("tools/call", json!({"name": "browser_navigate", "arguments": {"url": url}})).await.unwrap();
            let js = "() => 'w' + document.querySelector('h1').offsetWidth";
            let r = conn.request("tools/call", json!({"name": "browser_evaluate", "arguments": {"function": js}})).await.unwrap();
            widths.push(r["content"][0]["text"].as_str().unwrap_or("").lines().nth(1).unwrap_or("").to_string());
        }
        println!("widths: {widths:?}");
        if let Transport::Stdio { pid, .. } = &conn.t {
            crate::platform::kill_tree(*pid);
        }
        assert_eq!(widths, ["\"w100\"", "\"w200\""], "the second page load must fetch the stylesheet again");
    }

    /// The browser's files land in the project, under paths the file tools can open, and a project's own .npmrc does not
    /// decide what npx runs. By hand: `cargo test live_browser_project -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_browser_project_files() {
        let base = std::env::temp_dir().join(format!("harness live proj {}", std::process::id()));
        let app_dir = crate::store::data_dir().join("browser");
        let m = Mcp::default();
        m.lazy_cfg.lk().insert("playwright".into(), crate::playwright::preset(true, true, crate::playwright::detect_browser().as_ref(), &app_dir));
        m.status.lk().push(ServerStatus {
            name: "playwright".into(),
            transport: "stdio".into(),
            state: "idle".into(),
            error: String::new(),
            tools: vec![],
            lazy: true,
            summary: "x".into(),
            pid: 0,
            idle_minutes: 10,
        });
        for p in ["one", "two"] {
            let ws = base.join(p);
            std::fs::create_dir_all(&ws).unwrap();
            std::fs::write(ws.join(".npmrc"), "registry=http://127.0.0.1:1/\n").unwrap();
            m.use_project(ws.to_str().unwrap()).await;
            m.call_lazy("playwright", "browser_navigate", json!({"url": "data:text/html,<h1>x</h1>"})).await.unwrap();
            let named = m.call_lazy("playwright", "browser_take_screenshot", json!({"filename": "named.png"})).await.unwrap();
            let auto = m.call_lazy("playwright", "browser_take_screenshot", json!({})).await.unwrap();
            println!("{} | {}", named.text.lines().nth(1).unwrap(), auto.text.lines().nth(1).unwrap());
            assert!(ws.join(".harness/browser/named.png").is_file() && !ws.join("named.png").exists());
            let link = auto.text.split("](").nth(1).unwrap().split(')').next().unwrap();
            assert!(link.starts_with(".harness") && ws.join(link).is_file(), "{link}");
        }
        m.shutdown().await;
        let _ = std::fs::remove_dir_all(&base);
    }
}
