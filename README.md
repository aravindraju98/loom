<div align="center">

# Harness

**A local model host and coding agent for your own GPU.**

Load a model, open a folder, and let an agent read, edit and run code in it.
Every step is visible and every change can be undone. Your prompts and files stay on your machine unless you add a remote endpoint or let the agent search the web.

[![CI](https://github.com/aravindraju98/loom/actions/workflows/ci.yml/badge.svg)](https://github.com/aravindraju98/loom/actions/workflows/ci.yml)
[![License: Apache 2.0](https://img.shields.io/badge/license-Apache%202.0-blue.svg)](LICENSE)
![Platform: Windows](https://img.shields.io/badge/platform-Windows-0078D6)
![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB)
![Rust](https://img.shields.io/badge/Rust-backend-B7410E)
![Preact](https://img.shields.io/badge/Preact-UI-673AB8)

<img src="docs/images/hero.png" alt="Harness: a file explorer, a chat with an agent that has just fixed a bug, and the message box" width="900">

</div>

---

## Why Harness

- **Built for models that run on your own hardware.** Local models have small context windows and no server-side cache,
  so Harness keeps the start of every request byte-identical (llama.cpp reuses what it has read), sizes tool output to
  the loaded context, repairs tool calls written as text or with broken JSON, and stops a model that repeats itself.
- **You stay in control.** Every message is a restore point. File changes are shown as diffs you can keep or revert,
  commands ask first unless you say otherwise, and anything outside the workspace always asks.
- **One app instead of five.** Model library and downloads, engine management, chat, a code editor with a file
  explorer, MCP tools, evals and traces. Same window, same settings.

## A look around

<table>
  <tr>
    <td width="50%"><img src="docs/images/thinking-effort.png" alt="The Thinking menu: model default, don't think, low, medium, high effort"><br><sub><b>Thinking effort.</b> Choose how long a reasoning model may think: off, low, medium or high.</sub></td>
    <td width="50%"><img src="docs/images/ask-user.png" alt="A question card from the agent with three options, a free-text field and a You decide button"><br><sub><b>The agent asks.</b> When it is blocked on a decision that is yours, it stops and asks instead of guessing.</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/settings-models.png" alt="The Models page listing local models with engine pickers and load buttons"><br><sub><b>Models.</b> llama.cpp, PolyStrata or any OpenAI-compatible endpoint, with per-model load options.</sub></td>
    <td width="50%"><img src="docs/images/appearance.png" alt="The Appearance page: dark, light and follow-Windows themes, community themes and the thinking animations"><br><sub><b>Themes.</b> Frosted and liquid glass, soft pairs for night and day, community themes from Open VSX.</sub></td>
  </tr>
</table>

## Highlights

**Models and engines**
- llama.cpp (`.gguf`), [PolyStrata](https://github.com/simplexai-labs/PolyStrata) profiles, or any OpenAI-compatible endpoint.
- Download from Hugging Face, with the PolyStrata installer for its model families; per-model context, KV cache and GPU options with a live fit estimate.
- One-click llama.cpp runtime downloads for your GPU (Vulkan, CUDA, ROCm, CPU), checked against the published SHA-256.

**The agent**
- File tools confined to the workspace, with tolerant multi-edit, an outline mode for big files and a code map (tree-sitter) for finding definitions.
- Plan mode (the plan is a Markdown document you edit, then press Build), Ask mode (read-only) and Agent mode.
- Looks at a page it built: a headless Edge or Chrome gives it a screenshot, the page text and the console.
- Asks you when it is blocked (`ask_user`), checks on its own progress every 20 steps, and pauses instead of failing silently.
- Background commands, parallel reads, web search and fetch, and MCP tools, including servers that only start when the model asks for them.

**Control and safety**
- Checkpoints on every message, independent of git; per-hunk Keep and Revert on every change.
- Approvals with allowlists and protections for anything outside the workspace, deletes, dotfiles and MCP tools.
- Read [SECURITY.md](SECURITY.md) before you run it on anything you cannot afford to lose: `run_shell` is not a sandbox.

**Editor and workspace**
- A code editor with tabs, rendered Markdown you edit in place, notebooks, and a command palette (`Ctrl+P`, `Ctrl+Shift+P`).
- Agent skills in the open [Agent Skills](https://agentskills.io) format, with [icm-architect](https://github.com/RinDig/icm-architect) built in.
- Logs, per-run traces (prefill time, cache reuse, time to first token) and small evals for comparing models and settings.

The whole list, with how each part works, is in [docs/FEATURES.md](docs/FEATURES.md).

## How it fits together

```mermaid
flowchart LR
  UI["Preact UI<br/>chat, editor, settings"] <-->|Tauri commands and events| Core
  subgraph Core["Rust backend"]
    direction TB
    Agent["Agent loop<br/>prompt, tools, approvals"]
    Tools["Workspace tools<br/>files, shell, search, screenshot"]
    Store["Checkpoints, chats,<br/>traces, settings"]
    Mcp["MCP client"]
    Eng["Engine manager"]
  end
  Agent --> Tools
  Agent --> Mcp
  Agent --> Store
  Eng --> L["llama.cpp<br/>llama-server"]
  Eng --> P["PolyStrata"]
  Agent -->|OpenAI-style requests| L
  Agent --> P
  Agent --> R["Any OpenAI-compatible<br/>endpoint"]
```

A message's path from Enter to answer, step by step, is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Quick start

Harness is Windows-first. A Linux port is planned ([docs/LINUX_PORT.md](docs/LINUX_PORT.md)) and has not been run on Linux yet.

**You need** Windows 10 or 11 (developed and tested on Windows 11), and a model to run: a `.gguf` file, a PolyStrata install, or the address of an OpenAI-compatible endpoint.

**Build and run** (Node 22 and the stable Rust toolchain):

```
git clone https://github.com/aravindraju98/loom.git
cd loom
npm install
npm run tauri dev
```

On first launch a short checklist walks through what is missing: it checks this PC, can download the llama.cpp build that
fits it, and asks for your model and project folders. After that: load a model from the **Models** page, open a folder,
and describe what you want in the chat.

To try the interface without a model or Tauri, `npm run dev` serves it in a browser with a mock backend and sample data.

## Documentation

| | |
|---|---|
| [Feature reference](docs/FEATURES.md) | Everything Harness does, and how |
| [Architecture](docs/ARCHITECTURE.md) | How a message flows through the app, with diagrams |
| [Blueprint](docs/BLUEPRINT.md) | What a coding agent needs for local models: requirements, acceptance tests, roadmap |
| [PolyStrata tuning](docs/STRATA_TUNING.md) | The PolyStrata options Harness exposes, what they trade, and how to measure them |
| [Linux port](docs/LINUX_PORT.md) | The plan for running on Bazzite and other Linux systems |
| [Security](SECURITY.md) | What stops the agent from doing damage, and what does not |

## Develop

```
npm run tauri dev      # run the app
npm run dev            # UI only, in a browser, with a mock backend and sample data
npm run check          # types, frontend tests, rustfmt, clippy, Rust tests (the same gate as CI)
npm run tauri build    # Windows installer (NSIS)
```

Settings, chats, checkpoints, logs and traces live in `%APPDATA%\harness`. Your API keys stay in Windows Credential Manager.

## License

[Apache 2.0](LICENSE). The bundled [icm-architect](https://github.com/RinDig/icm-architect) skill is MIT-licensed by its authors.
