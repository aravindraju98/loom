# How a message flows through the harness

What happens between pressing Enter and seeing an answer. Names in `code` are the real functions and files.
The diagrams are Mermaid: they render on GitHub and in a Markdown preview with Mermaid support.

## 1. The parts

```mermaid
flowchart LR
  subgraph UI["Window (Preact, src/)"]
    COMP["Composer<br/>state.ts send()"]
    CHAT["Chat view<br/>shows streamed text, tool cards,<br/>diff approvals, restore points"]
    DLG["Load dialog / Settings / Download"]
  end

  subgraph BE["Backend (Rust, src-tauri/src/)"]
    AGENT["agent.rs<br/>run_loop: the agent loop"]
    CTX["context.rs<br/>prune and summarize<br/>to stay inside the context window"]
    TOOLS["tools.rs<br/>read_file, edit_file, run_shell ..."]
    MAP["codemap.rs<br/>functions and classes index"]
    POL["policy.rs<br/>when to ask the user"]
    CKPT["checkpoint.rs<br/>copies of files before each change"]
    MCP["mcp.rs<br/>tools from MCP servers"]
    ENG["engine.rs<br/>starts and stops the model server"]
    TRACE["trace.rs and log.rs<br/>timings, logs"]
  end

  subgraph MODEL["Model server (separate process)"]
    LLAMA["llama-server<br/>.gguf models"]
    POLY["PolyStrata<br/>big MoE models"]
    REMOTE["Any OpenAI-compatible API"]
  end

  DISK[("Workspace folder")]
  SETTINGS[("settings.json<br/>chats, model_configs")]

  COMP -->|"agent_run"| AGENT
  AGENT -->|"events: text, tool_start,<br/>tool_result, permission, usage"| CHAT
  DLG -->|"engine_load"| ENG
  ENG -->|"starts"| LLAMA
  ENG -->|"starts"| POLY
  AGENT <-->|"HTTP /v1/chat/completions<br/>streaming"| MODEL
  AGENT --> CTX
  AGENT --> POL
  AGENT --> TOOLS
  AGENT --> MCP
  TOOLS --> MAP
  TOOLS --> CKPT
  TOOLS <--> DISK
  CKPT --> SETTINGS
  AGENT --> TRACE
  SETTINGS --> AGENT
```

## 2. One message, step by step

```mermaid
flowchart TD
  A["You press Enter<br/>send() in state.ts"] --> B["Build the user message<br/>attached files pasted in as text<br/>new checkpoint_id for this message<br/>chat saved to disk"]
  B --> C["agent_run(RunArgs)<br/>history, workspace, system prompt,<br/>temperature, max_turns, auto_approve,<br/>use_tools, checkpoint_id, thinking on/off"]

  C --> M["Mode: Plan, Ask or Auto<br/>Plan: only read-only tools are offered<br/>and the prompt asks for a plan<br/>Auto: approvals are skipped"]
  M --> S1

  subgraph S["Setup: once per message"]
    direction TB
    S1["Find the model<br/>local llama-server or PolyStrata at 127.0.0.1,<br/>or a remote API. No model loaded: error"]
    S2["Pick a tier from the context size<br/>small 16k or less, medium, large over 64k or remote<br/>sets how much one tool may return"]
    S3["Collect the tool list<br/>built-in tools if a workspace is open<br/>plus code_map plus MCP tools"]
    S4["Build the system prompt ONCE<br/>base prompt + workspace rules +<br/>project instructions + code map<br/>never changes between turns"]
    S1 --> S2 --> S3 --> S4
  end

  S4 --> L1

  subgraph L["Turn loop: repeats up to max_turns"]
    direction TB
    L1["Make room if needed<br/>1. replace old tool outputs with short stubs<br/>2. still over 75 percent: the model summarizes<br/>the oldest messages into a briefing"]
    L2["Send the request<br/>system prompt + history + tool list<br/>stream on, cache_prompt on<br/>retry with backoff on network errors"]
    L3["Read the stream<br/>text and reasoning go to the chat live<br/>tool calls are collected"]
    L4{"Did the model<br/>call tools?"}
    L5["Small models sometimes write a call as text<br/>toolparse tries to recover it"]
    L1 --> L2 --> L3 --> L4
    L4 -->|"no calls"| L5
  end

  L5 -->|"none found"| Z["Done<br/>the answer stays in the chat"]
  L4 -->|"yes"| T1
  L5 -->|"found one"| T1

  subgraph T["For each tool call, in order"]
    direction TB
    T1["Repair the JSON arguments<br/>map common argument names"]
    T2{"Checks"}
    T3["Rejected: unknown tool, bad arguments,<br/>same call repeated too often,<br/>an edit that cannot apply,<br/>a command on your deny list.<br/>The model is told why"]
    T4{"Needs approval?"}
    T5{"Allowed without asking?<br/>auto-approve, trusted tool for this workspace,<br/>allow-listed shell prefix, or always for this chat.<br/>Dangerous commands always ask"}
    T6["Ask you<br/>file edits show a diff<br/>shell shows the command"]
    T7["Run it<br/>tools.rs for built-in tools, mcp.rs for MCP<br/>file tools save a copy first for restore points"]
    T8["Result goes back to the model as a tool message<br/>cut to the tier limit"]
    T1 --> T2
    T2 -->|"fails"| T3
    T2 -->|"ok"| T4
    T4 -->|"no"| T7
    T4 -->|"yes"| T5
    T5 -->|"yes"| T7
    T5 -->|"no"| T6
    T6 -->|"allow"| T7
    T6 -->|"deny"| T3
    T7 --> T8
    T3 --> T8
  end

  T8 -->|"next turn"| L1
```

The loop ends with one of: `done` (no more tool calls), `length` (the model hit its output limit),
`max_turns`, `cancelled` (Stop button) or `error`. The UI gets a `done` or `error` event either way.

## 3. What is inside the prompt

The system prompt is built once per message and must stay byte-for-byte identical on every turn, so the model
server can reuse its KV cache instead of re-reading everything.

| Part | Where it comes from | Always there? |
| --- | --- | --- |
| Base instructions | Settings → Agent → System prompt. Default: "You are a helpful assistant running locally. When tools are available, use them to inspect and change files in the workspace instead of guessing. Be concise." | yes |
| Workspace and editing rules | The open folder, plus fixed rules: use `edit_file` or `edit_lines` for changes, `read_file` with `outline=true` on big files, write big new files in parts | with a workspace |
| Project instructions | The first of `AGENTS.md`, `CLAUDE.md`, `.harness/instructions.md`, `.github/copilot-instructions.md`, `.cursorrules` in the workspace | if the file exists |
| Plan instructions | Only in Plan mode: the model may not change anything, and answers with Goal, Changes, Steps, Risks and questions (`PLAN_PROMPT` in `agent.rs`) | in Plan mode |
| Code map hint and overview | `codemap.rs`: the most-used files and their definitions, sized to the context. Built on the chat's first message, then reused unchanged | if the code map setting is on |

The request body sent each turn:

```
messages = [ system prompt ]                       fixed for the whole message
         + [ summary of older work ]               only after a summarize step
         + [ your messages, the model's replies,   old tool outputs may be replaced
             tool results ]                        by short stubs
tools        = built-in tools + code_map + MCP tools      fixed for the whole message
tool_choice  = "auto"
stream       = true
cache_prompt = true                                local engines only
temperature  = Settings
chat_template_kwargs.enable_thinking = true/false  only if you set thinking on or off
```

A second, separate prompt exists: when the context fills up, the same model is asked to write a briefing of the
oldest messages (`SUMMARY_SYSTEM` in `context.rs`: Objective, Directives, Plan, Progress, Findings, Next).

## 4. Before any message: loading a model

`engine_load` (`engine.rs`) merges the global settings with the model's saved load options, then:

- **llama.cpp:** starts `llama-server` with arguments built from the options (context, GPU layers, KV cache
  types, flash attention, batch sizes, experts on the CPU, draft model ...).
- **PolyStrata:** writes a patched copy of the model's `strata-*.json` (context, KV type, threads, tail skip ...)
  and starts PolyStrata's server with it.
- Waits for the health check, then the agent talks to it over HTTP. One model is loaded at a time.

## 5. Where to look in the code

| I want to change... | File |
| --- | --- |
| What the model is told | `agent.rs` `run_loop` (system prompt), `store.rs` (default prompt) |
| What happens each turn | `agent.rs` `run_loop` |
| How history is trimmed or summarized | `context.rs` |
| A tool or its arguments | `tools.rs` (`schemas` lists them), `toolparse.rs` (repairing calls) |
| When the user is asked | `policy.rs`, `agent.rs` (the approval step) |
| Restore points | `checkpoint.rs` |
| What the UI shows | `src/state.ts` (`onAgent` handles each event), `src/` components |
