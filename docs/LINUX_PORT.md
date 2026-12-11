# Linux port plan (target: Bazzite)

Goal: Harness builds, runs and passes its tests on Linux, starting with Bazzite (Fedora Atomic, immutable),
without changing how it behaves on Windows. One codebase: OS differences are gated with `cfg` and live in one
module, not a fork.

Status (2026-12-05): Stage 1 code changes done and passing on Windows (clippy clean, 127 tests); **not yet
compiled on Linux** (needs the distrobox).

## Constraints that shape it

- **Bazzite is immutable.** Nothing gets installed on the host with `rpm-ostree`. Builds run in a **distrobox**
  (Fedora image); the app ships as an **AppImage**, which runs without installing and can start host processes
  (the shell tool, llama-server, PolyStrata). Flatpak is not a target for now: its sandbox would need
  `--filesystem=host` and `flatpak-spawn --host` for everything the agent runs.
- **PolyStrata has Linux support**, so PolyStrata models are in scope, not just llama.cpp.
- **GPU:** Vulkan llama.cpp builds run on both NVIDIA and AMD on Bazzite, so Vulkan is the default on Linux.

## Stage 0: set up

- [ ] Back up `src-tauri/` (the project is not in git) or, better, `git init` and commit the current state first.
- [ ] Create the build box:
      `distrobox create -n harness-dev -i registry.fedoraproject.org/fedora:latest` and inside it
      `sudo dnf install webkit2gtk4.1-devel gtk3-devel libappindicator-gtk3-devel librsvg2-devel openssl-devel
      gcc nodejs npm git`, then `rustup`.
- [x] Add `src-tauri/src/platform.rs`: `background` (no window on Windows, own process group on Linux),
      `shell_command` (PowerShell / bash), `kill_tree` (taskkill / signal the group). Binary names and the
      Python path go here in Stage 3.

## Stage 1: it compiles on Linux

Windows-only code that is not gated today:

| Where | What | Fix |
|---|---|---|
| `bgtasks.rs:156-159` `kill_tree` | `os::windows::CommandExt`, `taskkill` | `platform::kill_tree` |
| `bgtasks.rs:184`, `tools.rs:1090`, `mcp.rs:190`, `engine.rs:793` | `.creation_flags(0x0800_0000)` | `platform::hide_window(&mut cmd)` (no-op on Linux) |
| `engine.rs:14, 125-142` | `CREATE_NO_WINDOW`, `HiddenExt`, `taskkill` | delete, use `platform` |
| `procjob.rs` (whole file) | Win32 job objects, `GetExtendedTcpTable` | `#[cfg(windows)]` + Linux version (Stage 2) |
| `procjob.rs:121` test | `cmd /c ping -n 3` | `sleep 2` on Linux |
| `runtimes.rs:20` | `CREATE_NO_WINDOW` const unused on Linux | gate it |
| `winfx.rs` | already gated; check `main.rs:81` still registers `window_glass` (its `not(windows)` branch returns a no-op) | none expected |
| `Cargo.toml:42-44` | `windows`, `window-vibrancy` | already under `cfg(windows)`: keep |

Done: every row above goes through `platform` (`runtimes.rs` too, so no `CREATE_NO_WINDOW` is left outside it);
`procjob` keeps its Windows code in `mod win` with Linux stubs; `mcp::resolve_command` skips the PATHEXT search
off Windows; `libc` added for Unix; `run_shell` now also ends what a timed-out command started (on Windows too).
The shell is bash on Linux already, but the model is still told PowerShell (Stage 2).

- [x] `cargo clippy --all-targets -- -D warnings` and `cargo test` pass on Windows.
- [ ] `cargo check`, `clippy` and `cargo test` pass in the distrobox.

## Stage 1b: app data and secrets (found while doing Stage 1)

- [ ] **`store::data_dir()`** uses `%APPDATA%` and falls back to `.`: on Linux settings and chats would land in
      whatever folder the app was started from. Use `$XDG_DATA_HOME/harness`, else `~/.local/share/harness`
      (or Tauri's `app_data_dir`, but that would move the Windows folder too: keep Windows as it is).
- [ ] **`keyring`** has only `windows-native` enabled; on Linux it falls back to a mock store and API keys are lost
      at restart. Add, for Linux only, `features = ["sync-secret-service", "crypto-rust"]` (KWallet and GNOME
      Keyring both speak Secret Service). Needs `dbus-devel` in the build box; changes `Cargo.lock`.

## Stage 2: processes

- [ ] **Shell** (`platform::shell_command(cmd)`): Windows `powershell -NoProfile -NonInteractive -Command`,
      Linux `bash -c` (`sh -c` if bash is missing). Used by `tools.rs:1084` (`run_shell`) and `bgtasks.rs:178`.
- [ ] **Kill tree:** on Linux, start every child in its own process group (`process_group(0)`), then
      `kill(-pgid, SIGTERM)`, wait about 2 s, `SIGKILL`.
- [ ] **`procjob::adopt`** (children end with the app): Linux uses `prctl(PR_SET_PDEATHSIG, SIGTERM)` in
      `pre_exec`, plus killing tracked process groups on app exit. PDEATHSIG fires when the spawning *thread*
      exits, so spawn from a long-lived thread or rely on the exit hook too.
- [ ] **`procjob::port_owner`/`port_busy`:** `port_busy` = try to bind the port. `port_owner` = parse
      `/proc/net/tcp` + `/proc/net/tcp6` for the listening inode, then match `/proc/*/fd` links, name from
      `/proc/<pid>/comm`. Returning `None` when not permitted is fine.
- [x] Shell text the model sees: the system prompt and the `run_shell` description now use
      `platform::SHELL_LABEL` ("PowerShell on Windows" / "bash on Linux").
- [ ] Done when: run_shell, background tasks, task_stop and MCP servers start and stop cleanly, and closing the
      app leaves no llama-server / strata-poly / MCP processes (`pgrep` check).

- [ ] **`run_shell` sandbox, Linux backend** (`sandbox.rs`): the interface and the Windows backend exist (a policy,
      `capabilities()`, `confine(pid, policy)`). Linux fills in `confine` / adds a `wrap` step before the spawn:
      `bwrap` (workspace writable, rest read-only, `--unshare-pid`, `--die-with-parent`) or Landlock, and cgroup v2 /
      `RLIMIT_*` for the process and memory limits; then `capabilities()` reports `confines_writes: true`. On Bazzite,
      `bwrap` is probably already there (Flatpak depends on bubblewrap); check with `which bwrap` before relying on
      it. Inside a distrobox it may be missing, and bwrap inside a container needs user namespaces to be allowed.

## Stage 3: engines

- [ ] `platform::exe(name)` adds `.exe` on Windows only. Replace the hardcoded names: `runtimes.rs:213, 217,
      352, 364` (`llama-server.exe`), `engine.rs` (`strata.exe`, `strata-poly.exe`).
- [ ] `platform::venv_python(dir)`: `Scripts\python.exe` on Windows, `bin/python3` then `bin/python` on Linux.
      Used by `engine.rs:735` and `polystore.rs:27` (which already half-handles it).
- [ ] **llama.cpp downloads** (`runtimes.rs:101-130`): the asset parser only knows
      `llama-<tag>-bin-win-<variant>-x64.zip`. Add the Linux names (`llama-<tag>-bin-ubuntu-<variant>-x64`,
      `.tar.gz` or `.zip`: check the current release before writing the parser). Recommend Vulkan on Linux.
      No `cudart` extra on Linux.
- [ ] **Unpacking** (`runtimes.rs:277-290`): use `tar` from PATH on Linux (handles `.tar.gz`); for `.zip`
      use `unzip` or the `zip` crate. After unpacking, `chmod +x` the server, and when launching it put its
      folder on `LD_LIBRARY_PATH` so it finds the `.so` files shipped next to it.
- [ ] **"Your own llama-server" setting:** keep it; on Bazzite this is the easy path for a CUDA or ROCm build.
- [ ] **PolyStrata updater** (`runtimes.rs:468-473`): runs `cmd /c START-HERE.bat --update --yes`. On Linux:
      `bash setup.sh --update --yes` in the same folder (same options; checked in PolyStrata v0.2.20-poly.10,
      `docs/DETAILS.md#linux`). Its venv is `terminal/.venv/bin/python`.
- [ ] **Executable bit:** `chmod +x` any engine binary before spawning if it lacks it; give a clear error
      otherwise ("strata-poly is not executable").
- [ ] Done when: a GGUF model loads and chats on llama.cpp Vulkan, and a PolyStrata model loads and chats.

## Stage 4: memory and GPU readout (`sysmem.rs:209-238`)

The Linux stubs return zeros, so the load dialog cannot say what fits.

- [ ] `ram()`: `/proc/meminfo` (`MemTotal`, `MemAvailable`).
- [ ] `physical_cores()`: unique `(physical id, core id)` pairs in `/proc/cpuinfo`.
- [ ] `gpu()` / `vram_used()`: NVIDIA via `nvidia-smi --query-gpu=name,memory.total,memory.used
      --format=csv,noheader,nounits`; AMD via `/sys/class/drm/card*/device/mem_info_vram_{total,used}`.
- [ ] `process_tree` / `ram_of`: `/proc/<pid>/task/*/children`, `VmRSS` from `/proc/<pid>/status`.
- [ ] `vram_of`: NVIDIA `nvidia-smi --query-compute-apps=pid,used_memory`; AMD: `0` (no per-process readout).

## Stage 5: safety policy (`policy.rs`)

The rules are PowerShell and Windows patterns (`Remove-Item`, `reg`, `setx`, `hklm:`).

- [ ] Add a Linux rule set chosen at runtime: `rm -rf` on `/`, `~`, `$HOME`, `/*`; `sudo`/`pkexec`/`su`;
      `mkfs`, `dd of=/dev/`, `> /dev/sd*`; `chmod -R`/`chown -R` on `/` or `~`; `curl|wget ... | sh|bash`;
      writes to `/etc`, `/usr`; `systemctl`; fork bomb.
- [ ] Bazzite-specific: `rpm-ostree`, `ujust`, `flatpak uninstall`, `bootc`, `distrobox rm`.
- [ ] "Outside the workspace" path checks (`agent.rs`, `fsx.rs`): treat `/…` and `~/…` as absolute, not only
      drive letters. Add Linux test cases next to the existing `C:\` ones (`agent.rs:1289`, `fsx.rs:395`).

## Stage 6: frontend paths

The UI builds and compares paths the Windows way. On Linux this breaks the Explorer and the title bar.

- [ ] Path joins with `\\`: `Explorer.tsx:124, 129, 150`, `state.ts:499`. Use the separator the backend
      reports (`api.platform()` or a `sep` in settings), or a small `joinPath` helper.
- [ ] Drive-letter check `state.ts:499` (`/^[a-zA-Z]:[\\/]/`): also treat `/…` as absolute.
- [ ] Splitting on `\\` only: `Workbench.tsx:70, 235`. Split on `[\\/]`.
- [ ] Case-insensitive path comparisons (`toLowerCase()` in `Workbench.tsx:136, 228`, `Explorer.tsx:150`):
      Linux paths are case-sensitive; compare as-is on Linux.
- [x] `SettingsForms.tsx`: the llama-server label and placeholder no longer say `.exe` / `C:\llama.cpp\…`, and the
      PolyStrata folder placeholder no longer names a drive.
- [ ] Done when: open a workspace, create, rename and delete files and folders, open tabs, and the title path reads
      correctly; the frontend tests pass with Linux path cases added (`__tests__/workspace.test.ts`).

## Stage 7: window

- [ ] `decorations: false` + `transparent: true` (`tauri.conf.json`): transparent windows on WebKitGTK are
      unreliable. Make transparency Windows-only (platform config, below); keep the custom title bar.
- [ ] Check the title bar on KDE (Bazzite default) and GNOME: dragging (`data-tauri-drag-region`), double-click
      to maximize, the min/max/close buttons, resizing from the edges (undecorated windows on Linux may need
      `startResizeDragging` handles).
- [ ] `additionalBrowserArgs` is WebView2-only; ignored on Linux, nothing to do.
- [ ] If the window is blank on NVIDIA: `WEBKIT_DISABLE_DMABUF_RENDERER=1` (known WebKitGTK issue). Set it at
      startup on Linux if testing confirms it.

## Stage 8: packaging and CI

- [ ] `src-tauri/tauri.linux.conf.json` (Tauri merges per-platform config): `bundle.targets: ["appimage"]`,
      `transparent: false`, `.png` icons. Windows keeps `["nsis"]`.
- [ ] Add a Linux CI job (`ubuntu-latest` or a `fedora` container) running the same steps as `check`:
      typecheck, frontend tests, `cargo fmt --check`, `clippy -D warnings`, `cargo test`, then `tauri build`
      with the AppImage as an artifact.
- [ ] README: a Linux section (distrobox build steps, AppImage, Vulkan default, own-llama-server for CUDA/ROCm).

## Order and size

Stages 0-2 first: after them the app runs on Linux with llama.cpp from a path you set. Stage 3 adds downloads and
PolyStrata, 4 the memory readout, 5 the safety rules (must land before using the agent on a real system:
until then, keep auto-run on "Ask every time"), 6-7 make the UI right, 8 ships it.

Rough size: Stages 1-3 are most of the Rust work; 4 and 5 are self-contained; 6 is small but touches many files.

## PolyStrata on Bazzite (checked 2026-12-05 against v0.2.20-poly.10)

Bazzite is not named in PolyStrata's docs. Linux is supported through `./setup.sh`; Ubuntu and Debian are "fully
automatic", Fedora and others are "install the compiler and CUDA Toolkit 13 first". What that means on Bazzite:

- **NVIDIA:** setup downloads a ready-made Linux engine (CUDA 13) and takes NVIDIA's CUDA libraries from pip into
  its venv: nothing installed on the host. It needs glibc 2.34+ and GCC 12's libstdc++, which current Fedora (and so
  Bazzite) exceeds, and driver 580+ (check `nvidia-smi`). Python: the host's `python3` with venv is enough; setup only
  falls back to `dnf` if Python is missing, and that would fail on Atomic.
- **When it must compile** (no ready-made engine for the checkout or card, `--build`, or after an update with no
  release yet): needs a compiler and the CUDA Toolkit, which cannot go on the host. Run setup in a Fedora distrobox
  matching the host's Fedora version, with the toolkit installed there. Unverified: whether an engine built in the
  box then runs from the host; if not, run it (and Harness) inside the box too.
- **AMD:** no ready-made Linux engine; it always compiles with HIP/ROCm, so distrobox (or `Dockerfile.rocm` under
  podman). Qwen3.8-Flash-Next and several models support AMD on Linux, several as beta.
- **Pinned memory:** on AMD, or without pinned copies, the engine locks model pages up to `ulimit -l`; its start line
  says the limit and how to raise it.

## Open questions

1. GPU in the Bazzite machine: NVIDIA or AMD? (Decides what Stage 4 tests first, and whether PolyStrata needs a build box.)
2. ~~PolyStrata on Linux: what replaces `START-HERE.bat`?~~ `setup.sh`, same options (see above).
3. ~~PolyStrata's GPU backend on Linux?~~ CUDA (ready-made) on NVIDIA; HIP/ROCm, compiled, on AMD.
4. Do Windows paths saved in existing configs (`D:\P\...` in engine profiles) need to work on Linux, or do Linux
   installs start fresh? (Recommend fresh.)
