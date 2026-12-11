# Harness: feature reference

The complete list of what Harness does and how, kept in one place. The [README](../README.md) is the short tour;
this page is the detail. Names in `code` are real settings, files and functions.

## What it does

- **Engines**: llama.cpp (`llama-server.exe`) for `.gguf` models, PolyStrata for models with a
  `strata-*.json` profile, or any OpenAI-compatible endpoint. One model is loaded at a time.
  Several PolyStrata installs can be listed, separated by `;`; each profile runs with the install it belongs to.
  Tuning notes: [docs/STRATA_TUNING.md](STRATA_TUNING.md).
- **Downloads**: any GGUF from Hugging Face (runs on llama.cpp), or **PolyStrata models**: the families your
  PolyStrata install supports, listed with PolyStrata's own check of whether each size fits this PC, and installed
  by PolyStrata's installer in the background (download, SHA-256 check, profile). Files you already have can be
  used instead of downloading.
- **Agent**: pick a workspace in the Files tab. Tools: `read_file` (with outline mode), `list_dir`,
  `glob`, `grep`, `edit_file` (several edits per call, tolerant matching), `edit_lines`, `write_file`,
  `move_file`, `delete_file`, `run_shell`, `update_plan`, plus MCP tools.
  File tools are confined to the workspace; `run_shell` runs in it but is not sandboxed (see Permissions).
- **Keeping long tasks on track.** The workspace part of the prompt is in labelled sections (Looking, Changing, Running,
  Working). The Working rules: get a thin version working end to end first, check a change on one example, put independent
  calls in one turn, edit instead of rewriting, stop and say so when an approach has failed twice, report only what the
  tool output showed, and end with what is done and what is not. `ask_user` lets the model stop and ask you one question
  (with options and a free-text answer) when it is blocked on a decision only you can make; an eval run, with nobody to ask,
  tells it to choose and say what it chose. Every 20 steps of a run the last tool result carries a progress check (where
  are you against the plan; has the approach failed twice), and two steps before the turn limit a note to wrap up. The
  edit tool takes `old_text`/`new_text` as well as `old_string`/`new_string`, treats a call without `path` as the file the
  model just read or changed (the result says so; the old text must still be found there), and after a near miss on a
  long block points at `edit_lines` with the line numbers to use.
- **Looking at a page** (`screenshot` tool, no MCP and nothing to install): the agent opens a page in the Edge, Chrome or
  Chromium already on the computer, headless with a throwaway profile, and gets a picture of it, the page's visible text
  after its scripts ran, and what it wrote to the console. It takes an address (`http://localhost:5173`, `localhost:3000`) or
  an .html file in the workspace, a size (`width=390, height=844` for a phone) and how long to let scripts run. The prompt
  tells the agent to start the dev server in the background, look, fix and look again, at most three rounds. A model that
  can read images is shown the picture with its next request (kept as a file under `shots\`, never saved in the chat);
  one that cannot gets a longer page text. `read_file` on a .png/.jpg/.gif/.webp does the same for any picture file.
  It cannot click or type, and the console lines are not labelled error or warning (the browser's log does not say). Set
  `HARNESS_BROWSER` to a browser's path to use a different one.
- **Browser** (Settings → MCP → Browser (Playwright)): lets the agent open a web page it built and look at it: an
  accessibility snapshot, screenshots (the newest two go back to the model, so the model must read images), console
  messages and network requests. It runs `@playwright/mcp` through `npx` (needs Node.js) on the Edge or Chrome you
  already have, headless with a fresh in-memory profile by default, and no site limits (localhost and the web both
  open). It is an *optional* tool server (`"lazy": true` in `mcp.json`, works for any MCP server): nothing starts with
  the app, the prompt carries one line per optional server plus two small tools, `discover_tools` and `mcp_call`, and
  the server starts only when the model asks for its tools. Their descriptions come back as text at the end of the
  conversation, so the start of the prompt never changes and a local engine keeps what it has read (at most 10 tools
  and about 6 KB per answer). The server stops after `idleMinutes` (default 10) without a call, from the Stop button,
  or when the app closes. Looking tools (snapshot, screenshot, console, network, navigate) run without asking; others
  follow the MCP protection setting, and a tool that runs code inside the page (`browser_run_code_unsafe`) asks every
  time, in every run mode. Screenshots are files under `shots\` (a week; a chat's are removed with it), never part
  of the saved conversation.
- **Skills** (Settings → Skills): agent skills in the open [Agent Skills](https://agentskills.io) format, a folder
  with a `SKILL.md`. The agent sees each skill's name and description and loads the full instructions with
  `use_skill` only when a request matches, so unused skills cost a line of context each. Skills come from the
  project (`.agents/skills/`, `.claude/skills/`), your user folder (`~/.agents/skills/`), GitHub (paste a link to
  install) and Harness itself. Built in: [icm-architect](https://github.com/RinDig/icm-architect) (MIT, by its
  authors; copy in `src-tauri/skills/`), which designs a process or restructures a folder into an ICM workspace,
  folder structure as agent architecture. The workspaces it builds start at `AGENTS.md`, which the agent already
  reads as project instructions. Turn any skill off in Settings.
- **Picture input**: attach pictures with the image button or paste them into the message box (up to 6, shrunk
  to 1280 px). They go to the model as `image_url` parts, so the loaded model needs an image projector (the button
  is greyed out and explains it when it hasn't). Remote OpenAI-compatible endpoints are assumed to accept them.
- **Checkpoints**: every message is a restore point. Hover a message → Restore checkpoint to put files
  and/or the conversation back to before it (Cursor-style; independent of git). Restores can be undone.
- **Plans** (Agent / Ask / Plan switch under the message box): ask for a plan ("make a plan to…", "plan the…",
  "/plan …") in any mode, or switch to **Plan**, and the model looks at the code with read-only tools, then saves
  a plan as a Markdown document in `.harness/plans/` (add that folder to `.gitignore` if you don't want to commit
  it). It opens rendered in the editor with an approval bar: read it, click any part to edit it, press Ctrl+S, then press **Build**.
  The model reads your edited file, and Build sets auto-run to Run everything. **Agent** (default) makes file changes
  in the workspace without asking (shown as diffs, undone by Restore checkpoint). Commands follow **auto-run**, as in
  Cursor (picker next to the mode switch, default in Settings → Agent): Ask every time, Use allowlist (prefixes you
  allow) or Run everything. **Protections** still ask, whatever auto-run says: anything outside the workspace (file tools
  on other paths, commands that name them, global installs, system settings), deleting files, dotfiles and MCP tools
  that can change things; each can be turned off. Dangerous commands always ask, and a deny list always refuses.
  **Ask** is read-only: it answers questions and changes nothing.
- **While it works**: steps the model takes without saying anything fold into one line ("Worked · read 3 files,
  changed 2 files, ran 2 commands"). Type in the message box during a run to **steer** it: the note is read before its
  next step, without stopping. A Windows notification tells you when a run finishes or needs your approval while the
  app is in the background (Settings → Agent). A run that reaches the step limit (Settings → Agent, default 60) or whose
  last 4 steps all failed **pauses** with a Continue button instead of just stopping.
- **Background commands**: for builds, test suites, servers and downloads the model uses `run_shell` with
  `background=true`: the command starts, the model carries on (or ends its turn), and when the command ends its result
  goes to the model, inside the running turn or as a new turn started for it (Settings → Agent; off: the result waits in
  the chat). Running commands show above the message box with a Stop button; `task_output` / `task_stop` for the model.
  They end with the app.
- **Reviewing changes**: after a run, the files it changed are listed above the message box; open each as a diff,
  **Keep** or **Revert** it, or all at once. In the diff, each changed block has its own Keep / Revert.
- **@ to attach a file**: type `@` and part of a file name in the message box, pick it, and the file goes with the
  message. **Chat search** (the chat title menu) looks in titles, messages and the names of changed files.
- **Project instructions**: `AGENTS.md`, `CLAUDE.md`, `.harness/instructions.md`,
  `.github/copilot-instructions.md` or `.cursorrules` in the workspace are added to the system prompt.
- **Logs tab**: live log (app, agent, engine, MCP), per-run traces (prefill time, KV-cache reuse,
  time to first token, tool timings) and **Evals**: small agent tasks to compare models and settings.
- **Code map**: the workspace's functions, classes and types are indexed with tree-sitter (Python,
  JS/TS, Rust, Go, Java, C/C++, C#). The model gets a short overview and a `code_map` tool to find
  definitions and uses instead of reading files to search.
- **Web search** (Settings → Agent → Web): `web_search` and `web_fetch` tools, nothing to install. Search uses the
  Brave Search API with your key (kept in Windows Credential Manager), or DuckDuckGo's results page without one.
  Pages come back as readable text (headings, lists, links and code blocks kept), long ones in parts, marked as web
  content the model must not take instructions from. Both only read, so they run without asking and in Plan mode;
  `web_fetch` never reads this computer or the local network, also through a redirect or a name that points there.
- **Load options per model** (gear icon in the model picker or the Models tab, or Alt+click): context
  length, KV cache type, GPU layers, flash attention, parallel slots, vision, extra arguments; for
  PolyStrata the KV type, threads, tail-skip, `--vram-pool`, AMD value-split, the drafter that guesses ahead (Auto, MTP,
  DFlash2 or Off; also chosen when installing a PolyStrata model, where Off skips the draft layer's download), prompt batch, expert
  swaps, RAM for experts, `--lock-experts`, and any other strata-poly flag as extra arguments. A live estimate shows
  whether it fits in free VRAM/RAM. "Remember for this model" keeps them for later loads.
  The KV cache is 8-bit unless you pick another type (f16, bf16 and f32 are still offered): llama.cpp gets
  `-ctk q8_0 -ctv q8_0` (V stays f16 when flash attention is off, which a quantized V cache needs), and a strata-poly
  profile without `--kv` gets its family's 8-bit format (`q8_0`, or `int8` for Gemma 4). The older strata.exe
  engine already defaults to int8.
- **Runtimes** (Settings → Runtimes): download the latest llama.cpp build for your GPU (Vulkan, CUDA,
  ROCm or CPU) from its GitHub releases, checked against the published SHA-256, and switch between
  installed builds. PolyStrata folders that are git clones update to the latest release with one click
  (PolyStrata's own updater then refreshes its engine and model configs).
- **Command palette**: `Ctrl+P` finds a file by name and opens it; `Ctrl+Shift+P` (or typing `>`) runs a command; `@`
  picks a file to attach to the message. Commands are the same actions the buttons and menus call: switch Agent / Ask /
  Plan mode, the auto-run choice and Thinking, load or unload a model (Alt+Enter loads it with options), open a recent
  folder, go back to a checkpoint of this chat, open any Settings page, or start the setup guide. Letters need only
  appear in order (`nc` finds "New chat"); the file name counts for more than its folders. `Ctrl+K` stays a prefix, so
  `Ctrl+K Ctrl+O` still opens a folder.
- **First-run setup**: until a model can run (an engine and a model), the empty editor screen shows a short checklist:
  this PC (graphics card, memory), an engine (one click downloads the llama.cpp build that fits this PC, or choose your
  own `llama-server`), model folders, and a project folder. It appears once, and only for a setup that cannot run a
  model yet; Done or Skip is remembered. The command palette's "Set up Harness" brings it back as a dialog.
- **Thinking effort** (the lightbulb under the message box, or the palette): Model default, Don't think, Low, Medium or
  High effort, or Think with no limit; the choice is kept. An effort level sends `reasoning_effort` (and the same inside
  `chat_template_kwargs`, for templates that read it there), and for local engines also a cap on the thinking tokens
  (about 1,000 for Low, 4,000 for Medium, none for High), because Qwen-style templates have no effort setting of their
  own. A remote endpoint gets only `reasoning_effort`. The caps are in `src/reasoningEffort.ts`.
- **Thinking animation**: whenever the chat is waiting on the model it shows ONE small row: an animation made of text
  (a square, about 32 px at the default size) and words for what is going on: "Reading prompt…", "Thinking…",
  "Reading tool result…", or the name of a tool call being written. When the model has reasoned, that row is also the
  button that opens the reasoning (it has a chevron); nothing of the reasoning is shown unless you click it, and an
  opened one stays open as more arrives. After the message is done the line says "Thinking" and works the same way. In a run with several tool steps, the
  reasoning of those steps is one folded "Thinking" line above the "Explored"/"Worked" group (all of it, in order),
  not scattered between the tool calls inside the group; the group lists only the calls.
  There are 13 animations, all maths drawn with Braille characters (a 2 x 4 grid of dots per character, so the 6 x 3
  characters of the box are a 12 x 12 dot square) or, for the last, plain letters: an orbiting comet (the default), a
  spiral galaxy, water rings, a radar sweep, a double helix, a Lissajous knot, the Lorenz attractor, a turning cube,
  plasma, Conway's Game of Life, digital rain, an equaliser and an ASCII wave. Shapes are round, not stretched: the
  mark measures the real width of a character in whatever font draws the dots and sets the line height so the dots are
  evenly spaced. Choose one in Settings -> Appearance (every tile is the animation, running) and adjust its size
  (small to huge), speed (slow to frantic) and colour (accent, plain or rainbow); the same choices are in the command
  palette (`Ctrl+Shift+P` -> "Thinking ..."), and are kept. With the system's reduced motion setting it shows one
  still picture. `node scripts/build-ascii-preview.mjs` writes a single HTML page with all of them moving. The empty
  chat shows a still bubble inside a bubble. The code is `src/asciiAnim.ts` (the scenes, tested),
  `src/ui/ThinkingGlyph.tsx`, `src/ThinkingSettings.tsx` and `LiveBlock` in `src/ChatView.tsx`.
- **Approvals**: when a command or file change needs your approval, you get a card with just that (the command or the
  diff, and the buttons). The steps the model took before it stay folded in their "Working" line above, one click
  away, instead of being opened up around the question.
- **Workspace switching**: the folder name in the title bar opens a menu with Open folder (Ctrl+O),
  recent folders and Show in File Explorer.
- **Markdown files** open rendered: click any heading, paragraph, list or table to edit its Markdown right there,
  tick `- [ ]` task boxes directly, add text at the end; Ctrl+S saves. Only the part you change is rewritten. A
  Preview / Source switch shows the plain text editor (same buffer and undo). Agent changes are shown as a diff.
- **Notebooks**: `.ipynb` files open as cells: edit code and Markdown, add/move/delete cells, see the
  saved outputs (text, tables, images, errors). Cells are not run. "Raw JSON" shows the file itself.
- **Themes** (Settings → Appearance, with a preview of each and a live preview while customizing): Frosted glass (the window is see-through: the desktop is blurred behind translucent
  panels, tinted with a colour and strength you choose; or let Windows draw the glass with its own tint), two soft,
  low-contrast pairs (Dusk / Mist, cool; Hearth / Paper, warm, easy at night) that can follow Windows' light/dark
  setting, Graphite (dark, glossy; default), Classic dark, Light, or follow Windows. **Liquid glass**: clear glass
  panes floating over the see-through window, with bright rims and pill-shaped controls; the message box, menus and
  dialogs bend what is under them near their edges (an SVG lens filter; can be turned off). **Customize** any theme: every
  colour (backgrounds, text, borders, buttons, accent, status, code), corner roundness, interface size and fonts; each
  theme keeps its own changes, and a theme can be copied and pasted to share it. **Community themes**: browse and
  search the colour themes on [Open VSX](https://open-vsx.org/?category=Themes), most downloaded first, and apply one
  with a click (packages with several variants let you pick one). Or import a file: a VS Code colour theme (.json or
  the .vsix package) or a Base16 scheme (.yaml). Either way it is mapped onto the app's colours as a starting point
  you can adjust. The catalog is the only part of the app that contacts open-vsx.org, and only while it is open.

## Built for local models

- The system prompt and tool list stay byte-identical across turns and `cache_prompt` is sent, so
  llama.cpp reuses its KV cache instead of re-reading the whole conversation every turn. Each chat also keeps the
  system prompt and tools it started with across runs and restarts (`%APPDATA%\harness\frames`): once a chat is long,
  a changed `AGENTS.md` reaches the model as a note and other changes (tools, skills, settings) apply to new chats, so a
  long conversation is not read again from the start.
- Tool output and read windows are sized to the loaded context; near the limit, old tool outputs are
  replaced by stubs in one step (and the decision is saved, so the cache keeps matching).
- Tool calls written as text (`<tool_call>`, `<function=…>`, `[TOOL_CALLS]`, bare JSON) are recovered;
  malformed JSON arguments are repaired and common argument aliases mapped. Repeated identical calls
  are stopped.
- Looking at files is steered to the tools made for it. `run_shell` says in its description to use `list_dir`, `glob`,
  `grep` and `read_file` instead (they take milliseconds and never ask; a shell takes seconds and asks every time), and so
  does the system prompt. A shell command that only looks (`Get-ChildItem`, `Get-Content`, `dir`, `cat`, `Select-String`,
  with `| Select-Object` style filters and `echo ---` between parts) is recognised: its result ends with a reminder of the
  right tools, it does not count as having changed anything, and folders and files already looked at more than twice with
  nothing changed since (counted across `list_dir`, `read_file` and the shell; `src`, `./src/` and `dir src` are one
  place) are noted in the result, and a command that only looks at such places again is refused, before any approval is
  asked. A call that changes something starts the counts again. (Chats started before this keep the system prompt they began
  with; the tool descriptions and the checks apply to all.)
- Edits return a short diff to the model instead of the whole file. If an edit leaves a Python, JavaScript, TypeScript,
  TSX or Rust file that does not parse, the same reply says so, with the line numbers, so the model fixes it at once
  (the file is still written; it is a hint, not a refusal). Only problems the edit made are reported, a file written in
  parts is not judged until it is whole, and a valid `.json` file that stops being valid is reported too. C and C++ are
  not checked: without a preprocessor most real headers look broken to a parser.
- Reads that follow each other in one turn (`read_file`, `list_dir`, `glob`, `grep`, `code_map`) run at the same time;
  they go through the same checks and approvals, in the order the model wrote them, and their results are recorded in
  that order. Anything that changes something waits for the reads before it.
- Thinking on/off for reasoning models (Qwen3 etc.) from the composer.

What a local-first coding agent needs, and where this one stands, is in
[docs/BLUEPRINT.md](BLUEPRINT.md): requirements, acceptance tests and the roadmap.

## Data

`%APPDATA%\harness`: `settings.json` (API keys are in Windows Credential Manager), `chats\`,
`checkpoints\`, `logs\` (14 days), `traces\` (last 500 runs), `evals\results.jsonl`, `mcp.json`,
`shots\` (screenshots a browser tool returned), `browser\` (the browser server's working folder).

## Develop

```
npm install
npm run tauri dev      # run the app
npm run dev            # UI only, in a browser, with a mock backend and sample data
npm run check          # types, frontend tests, rustfmt, clippy, Rust tests (same as CI)
npm run tauri build    # NSIS installer
```
