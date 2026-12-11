# Blueprint: a coding agent built for local models

This document defines what a coding agent needs in order to work well with models running on
your own hardware. Each requirement has a level, an acceptance test, and its current status in
this repository, so the document doubles as the project's roadmap.

- **Levels:** **MUST**: the agent is unreliable on local models without it. **SHOULD**: a clear gain in
  success rate, speed or safety. **MAY**: useful, not essential.
- **Status:** ✅ Have · 🟡 Partial · ❌ Missing · 🐞 Bug. "Where" points to the code that implements it.

Keep the status columns true: when a change adds or removes a capability, update the row in the same
pull request.

---

## 0. Target environment

The design assumes:

| | Assumption |
|---|---|
| Models | 4B–35B parameters (dense or MoE), quantized GGUF (Q4–Q8), sometimes a reasoning model |
| Context | 8k–64k tokens in practice, even when the model was trained for more (VRAM limits the KV cache) |
| Server | llama.cpp `llama-server` or another OpenAI-compatible server; one model loaded at a time |
| Hardware | One consumer GPU, or Apple/unified memory; prefill is often the slowest part of a turn |
| Remote | Optional OpenAI-compatible endpoints (Groq, OpenRouter, LAN servers) use the same agent |

These limits shape everything below. A cloud agent can afford to read whole files and resend long
prompts; a local agent can't.

## 1. Design principles

1. **Context is the scarcest resource.** Every token in the prompt is budgeted. Tools return the
   least text that answers the question.
2. **Keep the prompt prefix stable.** A local server reuses its KV cache only for an identical
   prefix. Anything that changes the system prompt or early messages forces a full re-read (seconds to
   minutes on a consumer GPU).
3. **Assume the model is weak at protocol.** Expect malformed tool calls, wrong argument names,
   whitespace mistakes in edits and loops. Recover, explain the fix in the error and stop runaway
   behaviour.
4. **Measure, don't guess.** Defaults (edit format, read sizes, sampling) come from evals run against
   real local models, per model family where it matters.
5. **Every change is reversible.** File edits are checkpointed. Risky actions are shown before they
   run.

---

## 2. Inference and model management

Why: a local agent is only as good as the context window and sampling it gets. Bad defaults here
cause most "the model is dumb" reports.

| ID | Requirement | Level | Status | Where / notes |
|---|---|---|---|---|
| INF-1 | Launch and supervise llama-server (GPU layers or `--fit`, flash attention, KV-cache quantization, parallel slots, vision projector, extra args) | MUST | ✅ | `engine.rs::llama_args` |
| INF-2 | OpenAI-compatible remote endpoints with provider presets and model listing | MUST | ✅ | `engine.rs` (Groq preset, `provider_models`) |
| INF-3 | Read GGUF metadata: architecture, trained context, quantization, experts | MUST | ✅ | `gguf.rs::read_info` |
| INF-4 | Choose the default context size from the model's trained context and available VRAM, not one global setting | MUST | ❌ | `ctx_train` is read but only displayed; loads use `settings.ctx` |
| INF-5 | Context size unknown (remote endpoint reports none): fall back to a conservative 8k budget | MUST | 🐞 | `agent.rs`: `ep.ctx == 0` turns off budgeting, pruning and summaries entirely |
| INF-6 | Sampling profiles per model family: temperature, top_p, top_k, min_p, repeat penalty, with recommended defaults | MUST | 🟡 | only `temperature` is exposed; other fields only through raw `extra` |
| INF-7 | Prompt cache reuse: send `cache_prompt`, keep system prompt and tool list byte-identical per run | MUST | ✅ | `agent.rs` run loop; `cache_n` recorded in traces |
| INF-8 | Save and restore llama.cpp slots (`id_slot`, `/slots?action=save`) when switching chats | SHOULD | ❌ | |
| INF-9 | Thinking on/off for reasoning models; reasoning kept out of the context for later turns | SHOULD | ✅ | thinking toggle sends `chat_template_kwargs.enable_thinking` |
| INF-10 | Speculative decoding (draft model) as a first-class engine option | MAY | 🟡 | possible only through extra llama-server args |

**Acceptance tests**
- INF-4: loading a GGUF whose trained context is 32k on a GPU with room for 16k picks 16k (or less), never more than the trained context.
- INF-5: a run against an endpoint that reports no context still prunes and summarises at ~8k tokens.
- INF-6: selecting a model family applies its recommended sampling; the values appear in the run trace.

## 3. Tool calling

Why: small models often write tool calls as text, misname arguments or repeat themselves. Without
recovery, a single slip ends the task.

| ID | Requirement | Level | Status | Where / notes |
|---|---|---|---|---|
| TOOL-1 | Accept native `tool_calls` and recover calls written as text: `<tool_call>`, `<function=…>`, `[TOOL_CALLS]`, fenced or bare JSON | MUST | ✅ | `toolparse.rs::extract_text_calls` |
| TOOL-2 | Repair broken JSON arguments; map argument aliases; coerce types | MUST | ✅ | `toolparse.rs::repair_json`, `normalize_args` |
| TOOL-3 | Fewer, simpler tools for small context windows (tiers) | MUST | ✅ | `tools.rs::Tier`, `schemas(tier)` |
| TOOL-4 | Stop repeated identical calls | MUST | ✅ | `agent.rs` `REPEAT_LIMIT` |
| TOOL-5 | When a call can't be parsed, reply with the expected format and one example, then let the model retry once | MUST | 🟡 | errors are returned, but there is no format-specific retry prompt |
| TOOL-6 | Run independent read-only calls in parallel | SHOULD | ❌ | tools run one at a time |
| TOOL-7 | Grammar or JSON-schema constrained decoding as a fallback for models that can't produce valid calls | SHOULD | ❌ | llama.cpp supports `json_schema` / GBNF |
| TOOL-8 | Pick the edit format per model from eval results (search/replace vs line ranges vs unified diff) | SHOULD | ❌ | |

**Acceptance tests**
- TOOL-5: a scripted model reply with a malformed call gets one correction message and succeeds on the retry; a second failure ends the turn with a clear error.
- TOOL-6: three `read_file` calls in one assistant message finish in about the time of the slowest one.

## 4. Reading and editing files

Why: rewriting whole files is slow, burns context and loses unrelated lines. Small models need edit
tools that forgive formatting mistakes but never apply an ambiguous change.

| ID | Requirement | Level | Status | Where / notes |
|---|---|---|---|---|
| EDIT-1 | Reads are windowed (line offset and limit sized by tier) and capped by characters | MUST | ✅ | `tools.rs` `read_file`, `Tier::read_lines`, `max_out` |
| EDIT-2 | Re-reading an unchanged range returns a short "unchanged" note instead of the content | MUST | ✅ | `ToolCtx.reads` |
| EDIT-3 | Search/replace edits that tolerate pasted line numbers, whitespace and indentation, and explain failed matches | MUST | ✅ | `apply_edit`, `reindent`, `not_found_hint` |
| EDIT-4 | Several edits to one file in one atomic call | MUST | ✅ | `edit_file` `edits[]` |
| EDIT-5 | Line-range edits only against the version the model last read | MUST | 🟡 | `edit_lines` checks the version, but an outline-only read also counts as "seen" |
| EDIT-6 | Refuse to overwrite a file the model hasn't read | MUST | ✅ | `write_file` guard |
| EDIT-7 | Edits return a short diff, not the file | MUST | ✅ | `commit` → `compact_diff` |
| EDIT-8 | Preserve encoding, BOM and line endings | MUST | ✅ | `textfile.rs` |
| EDIT-9 | After an edit, parse the file and return syntax errors in the same tool result | SHOULD | ❌ | tree-sitter is already linked for the code map |
| EDIT-10 | Unified-diff edit format for models trained on it | MAY | ❌ | |

**Acceptance tests**
- EDIT-5: `edit_lines` after `read_file outline=true` only is refused with "read the lines first".
- EDIT-9: an edit that leaves an unclosed brace returns the edit result plus the parse error with its line number.

## 5. Context engineering

Why: a local model's window fills within a few tool calls. The agent must decide what stays,
what shrinks and what the model can look up instead of holding in context.

| ID | Requirement | Level | Status | Where / notes |
|---|---|---|---|---|
| CTX-1 | Token budget with a learned characters-per-token ratio | MUST | ✅ | `context.rs::Budget`, recalibrated each turn |
| CTX-2 | Prune superseded reads and old tool outputs first; persist the decision so the cache stays valid | MUST | ✅ | `context.rs::plan_prune`, `pruned` event |
| CTX-3 | Summarise older conversation when pruning isn't enough, keeping the user's requests verbatim | MUST | 🟡 | `context.rs` summary role + `agent.rs::summarize`: in progress, needs tests for failure paths |
| CTX-4 | When the server reports a context overflow, summarise and retry instead of ending the run | MUST | ❌ | `agent.rs`: `ContextOverflow` ends the run with "start a new chat" |
| CTX-5 | Code map: workspace index of definitions and uses; ranked overview in the prompt; lookup tool | MUST | 🟡 | `codemap.rs`, `code_map` tool; overview frozen per chat. Built and unit-tested; the A/B eval below hasn't been run on a local model yet |
| CTX-6 | Project instructions from AGENTS.md, CLAUDE.md, `.cursorrules` and similar | MUST | ✅ | `agent.rs::project_instructions` |
| CTX-7 | Context meter in the UI | SHOULD | ✅ | `ChatView.tsx` |
| CTX-8 | Optional semantic search (local embedding model) for questions the code map can't answer | MAY | ❌ | |

**Acceptance tests**
- CTX-3: a 30-turn scripted session on an 8k context completes; the user's first request is still in the prompt word for word.
- CTX-4: a forced overflow error from the server leads to one summary and a successful retry of the same turn.
- CTX-5: the `cross_file_bug`, `find_definition` and `rename_symbol_multi` evals use fewer turns with the code map on than off, on a Small-tier model.

## 6. Agent loop and planning

Why: small models lose track of multi-step work and declare success too early. The loop has to
structure the work and check it.

| ID | Requirement | Level | Status | Where / notes |
|---|---|---|---|---|
| LOOP-1 | Turn limit, retry with backoff on transient errors, cancellation at every wait | MUST | ✅ | `agent.rs` run loop, `RunCtl` |
| LOOP-2 | Repair broken history (missing or orphaned tool results) before sending | MUST | ✅ | `repair_history` |
| LOOP-3 | Plan tool: a short checklist the model keeps up to date | MUST | ✅ | `update_plan` |
| LOOP-4 | Verify step: after edits, run the project's test or lint command (configured per workspace) and feed failures back | MUST | ❌ | |
| LOOP-5 | Sub-agents with their own context, e.g. an explorer that returns only a summary | SHOULD | ❌ | the biggest lever for small windows after the code map |
| LOOP-6 | Plan-then-act mode for the Small tier: one planning pass without tools, then execution | SHOULD | ❌ | |
| LOOP-7 | Hooks: commands that run before or after a tool, or when the agent stops | MAY | ❌ | |

**Acceptance tests**
- LOOP-4: with a failing test configured, an edit that breaks it gets the failure output in the next turn without the model asking.
- LOOP-5: an "explore" sub-agent reads 10 files; the parent's context grows only by its summary.

## 7. Safety and reversibility

Why: the agent runs shell commands and edits real files on the user's machine.

| ID | Requirement | Level | Status | Where / notes |
|---|---|---|---|---|
| SAFE-1 | Approval for file changes (with a diff preview) and shell commands; "always" per chat or workspace | MUST | ✅ | `agent.rs` permissions, `ui/Diff.tsx` |
| SAFE-2 | Shell allow-list by prefix (no chaining or redirects), deny-list, and a danger pattern list that always asks | MUST | ✅ | `policy.rs` |
| SAFE-3 | File tools confined to the workspace (no `..`, symlinks or other drives) | MUST | ✅ | `tools.rs::resolve` |
| SAFE-4 | Checkpoint before every change; restore and undo restore; detect edits made outside the agent | MUST | ✅ | `checkpoint.rs` |
| SAFE-5 | Secrets in the OS credential store, redacted from logs | MUST | ✅ | `store.rs` (Windows Credential Manager) |
| SAFE-6 | Shell sandbox: job object limits and a restricted token; optional network-off mode | SHOULD | ❌ | `run_shell` only sets the working folder |

## 8. Extensibility

| ID | Requirement | Level | Status | Where / notes |
|---|---|---|---|---|
| EXT-1 | MCP tools over stdio and streamable HTTP; read-only hint honoured | MUST | ✅ | `mcp.rs` |
| EXT-2 | MCP resources and prompts | SHOULD | ❌ | tools only |
| EXT-3 | MCP OAuth and sampling | MAY | ❌ | |

## 9. Observability and evaluation

Why: without numbers, every change to prompts or tools is a guess, and what helps one model can hurt
another.

| ID | Requirement | Level | Status | Where / notes |
|---|---|---|---|---|
| OBS-1 | Per-run trace: prefill time, cache reuse, time to first token, tool timings and errors | MUST | ✅ | `trace.rs`, Logs tab |
| OBS-2 | Eval suite run against the loaded model, checked by inspecting files afterwards | MUST | ✅ | `eval.rs`: 9 scenarios |
| OBS-3 | Long-context evals that force pruning and summaries; an eval for recovering from a malformed call | MUST | ❌ | current evals are short |
| OBS-4 | A/B switches in the eval runner for features that change behaviour | SHOULD | 🟡 | code map on/off only |
| OBS-5 | Per-model scorecard that feeds the defaults (edit format, tier, sampling) | SHOULD | ❌ | |

## 10. User experience

| ID | Requirement | Level | Status | Where / notes |
|---|---|---|---|---|
| UX-1 | Chat with streaming, tool progress, approvals and restore | MUST | ✅ | `ChatView.tsx`, `RestoreDialog.tsx` |
| UX-2 | Workbench: file explorer and editor with a merge view; save with conflict check | SHOULD | ✅ | `src/workbench/`, `fsx.rs` |
| UX-3 | Model hub (browse, search, download) and server settings | SHOULD | ✅ | `HubPanel`, `ServerPanel`, `hf.rs` |
| UX-4 | Command palette; resizable panels | SHOULD | ❌ | |
| UX-5 | Image attachments for vision models | MAY | ❌ | engine supports `--mmproj` |
| UX-6 | Auto-updater and signed builds | MAY | ❌ | |

---

## Roadmap

Ordered by how much each item improves results on local models.

| Phase | Goal | Items |
|---|---|---|
| **P0** | Long chats don't break | INF-5, CTX-3, CTX-4 |
| **P1** | Better defaults and fewer wasted turns | INF-4, INF-6, TOOL-5, EDIT-5, EDIT-9, LOOP-4, OBS-3 |
| **P2** | Scale to bigger tasks | LOOP-5, TOOL-6, INF-8, OBS-5 |
| **P3** | Hardening and reach | TOOL-7, TOOL-8, SAFE-6, EXT-2, UX-4, UX-5 |

Built, waiting for eval results: CTX-5 (code map).

## How to change this document

- A pull request that adds, removes or changes a capability updates its row in the same PR.
- A new requirement needs a level, an acceptance test, and a reason tied to the target environment.
- A requirement moves to ✅ only when its acceptance test exists as an automated test or an eval.
