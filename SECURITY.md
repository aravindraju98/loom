# Security

Harness lets a language model read files, change files and run commands on your computer. This page says what stops it
from doing damage, and, just as important, what does not. Read the last two sections before you run it on anything you
cannot afford to lose.

## Reporting a problem

Please do not open a public issue for a security problem. Use GitHub's private vulnerability reporting on this
repository (Security → Report a vulnerability). If that is not available, open an issue that says only that you have a
security report and no details, and a maintainer will arrange a private channel. This is an early-stage, volunteer
project: there is no response-time promise, but reports are read.

Supported: the latest release and `main`.

## What protects you today

**The model is not trusted; you are the control.** Every protection below is a check inside Harness, applied to what the
model asks for. None of it is enforced by the operating system (see "What is not protected").

### Files

- The file tools (`read_file`, `edit_file`, `write_file`, `move_file`, `delete_file`, `glob`, `grep`, `list_dir`) work
  inside the workspace folder. A path that leaves it, by `..`, a symbolic link or another drive, is refused
  (`tools::resolve`).
- A path outside the workspace can be used only when you allow that one path in the approval prompt; the permission
  covers that path and what is under it, for that run only. Writes inside the workspace are recorded so that
  **Restore checkpoint** can undo them.
- **Protections** ask before the model touches a dotfile (`.env`, `.git`, settings), deletes a file, or calls an MCP tool
  that can change things. Each can be turned off in Settings → Agent; they are on by default.

### Commands (`run_shell`)

Commands are checked by pattern before they run. The rules are in `src-tauri/src/policy.rs`.

- **Deny list** (yours, Settings → Agent): a command containing a denied text is refused.
- **Dangerous commands always ask**, even with "Run everything": formatting or wiping disks, shutdown, registry edits,
  `rm`/`Remove-Item` aimed at a drive root or the user profile, downloading a script straight into a shell, running
  `Invoke-Expression`, force-pushing or hard-resetting git, and similar.
- **Anything that reaches outside the workspace still asks** in Auto mode: global installs (`pip install`,
  `npm i -g`, `winget`, `cargo install` …), changes to system settings, and a command that names an absolute path or
  `..` outside the workspace.
- **Allow list** (Settings → Agent): a command runs unasked only when it starts with an entry you added. A command that
  chains others (`;`, `&&`, `||`, `|`, backticks, `$(`, redirects) never matches an allow-list entry.
- **Resource limits (Windows only so far):** each command and everything it starts share a Job Object that caps how
  many processes can be alive at once (default 512) and, if you set it, how much memory they can commit together
  (default: no limit). A fork storm or a runaway allocation hits the cap instead of freezing the computer. Both are
  in Settings → Permissions; `0` turns a limit off. If limits are set and Windows cannot apply them, the command is
  not run. These limits are about resources, not access: they do not stop a command reading or writing files. On
  other systems the settings say that they are not enforced yet. See `src-tauri/src/sandbox.rs`.
- **Ask mode** is read-only; **Plan mode** offers the model read-only tools only.
- A command that runs longer than its timeout is stopped together with the programs it started. Background commands
  (`background=true`) can be stopped from the UI and end when the app closes.

### Network

- The model server listens on `127.0.0.1` only, unless you turn on "serve on network" (Settings → Server); then it
  listens on all interfaces, protected only by the API key you set. Turn it on only on a network you trust.
- The API key is passed to the engine in an environment variable, not on the command line, so it is not visible in the
  process list.
- `web_fetch` refuses this computer and the local network, including after a redirect and for a public name that
  resolves to a private address. Fetched pages are handed to the model marked as untrusted web content, never as
  instructions.
- API keys (the server key, Hugging Face token, Brave Search key and provider keys) are saved in the operating
  system's credential store, not in `settings.json`: Windows Credential Manager today. If the credential store cannot
  be used, Harness logs that and keeps the keys in `settings.json` in plain text. Keys are also removed from the logs.
- The only other outbound traffic is what you ask for: model downloads (Hugging Face), runtime updates (GitHub
  releases, checked against the published SHA-256), PolyStrata updates, and the theme catalog (Open VSX, only while it
  is open). There is no telemetry.

### Content from files and tools

Project instructions (`AGENTS.md`, `CLAUDE.md`, `.cursorrules` …), skills and MCP servers come from the workspace or
from you. Treat a repository you did not write as untrusted: its instruction files and any skill it carries can steer
the model. Review them before opening an unknown project in Auto mode.

## What is not protected

Be clear-eyed about these.

1. **`run_shell` is not sandboxed.** The checks above are patterns on the command text. A command that is not
   recognised as risky runs with **your full user permissions**: it can read any file you can read, write any file you
   can write, and use the network. Patterns can be evaded (a script the model writes and then runs, an unusual
   spelling, another interpreter); they lower the chance of an accident, they do not stop a determined or confused
   model.
2. **"Outside the workspace" is judged from the command text.** `policy::outside_reason` recognises Windows-style
   paths and a few environment variables. Linux paths (`/etc`, `/home/…`) are not yet recognised, so on Linux the
   outside-the-workspace check is weaker than on Windows. See [docs/LINUX_PORT.md](docs/LINUX_PORT.md), Stage 5.
3. **Approving is trusting.** When you approve a command, or switch to Run everything, you accept what it does.
4. **MCP servers are programs you run.** A stdio MCP server starts with your permissions; its tools are only as safe as
   the server. Harness asks before calling tools that can change things, but it cannot see inside them.
5. **Engines and downloads.** llama.cpp and PolyStrata are separate programs. Harness verifies a llama.cpp download
   against the checksum GitHub publishes with the release, and PolyStrata verifies its model files; neither is a
   signature check of the publisher.
6. **No app signing or auto-update yet.** Download Harness only from the official repository's releases.

## Planned: an operating-system sandbox for `run_shell`

The goal is to make the workspace boundary a property of the operating system, not of a pattern list.

- **Done:** one interface for every platform (`sandbox.rs`: a policy, a statement of what the platform really
  enforces, and a call that applies the policy to a started command), and the Windows resource limits described above.
- **Windows, not done:** writes limited to the workspace. A Job Object cannot do that; it needs a restricted token or an
  AppContainer, with write access to the workspace only. Harness also puts engines and MCP servers in a Job Object so
  that they end with the app; that is cleanup, not confinement.
- **Linux, not done:** `bubblewrap` (`bwrap`) or Landlock, with the workspace mounted writable and the rest of the
  filesystem read-only or hidden, network optional, plus cgroup or rlimit resource limits.
- A setting to turn the sandbox off for commands that need the whole machine (builds that install system packages).

One known gap in the limits: a command is limited just after it starts, because its process id is only known then, so
a program it launches in the first few milliseconds could escape them. A shell takes far longer than that to begin
running the command it was given.

Until it exists, run Harness on an account, a virtual machine or a container that holds nothing you cannot replace if
you are working with models or repositories you do not trust, and keep **Ask every time** for commands.
