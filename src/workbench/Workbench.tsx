import { useEffect, useRef, useState } from "preact/hooks";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, onFsChanged } from "../api";
import { Icon } from "../icons";
import { LoadDialogHost } from "../LoadDialog";
import { confirmDialog } from "../ui/Confirm";
import {
  busy, chat, chatElsewhere, contextUse, engine, lastError, lastUsage, openSettings, runStatus, settings, settingsOpen, unseenErrors,
} from "../state";
import { ChatPanel } from "./ChatPanel";
import { EditorArea } from "./Editor";
import { Explorer } from "./Explorer";
import { SettingsPage } from "./SettingsPage";
import { active, dirty, layout, onDiskChange, openFile, openWorkspace, setLayout, watchAgentChanges } from "./state";
import { planOpenRequest } from "../state";
import { errorLine } from "../activity";
import { WorkPanel } from "./WorkPanel";
import { togglePalette } from "../commands";
import { CommandPalette } from "../ui/CommandPalette";
import { SetupCard, SetupDialog } from "../SetupGuide";
import { MenuBar } from "../MenuBar";
import { activeTerm, AGENT_TAB, initTerminal, newTerminal, runFile, runningAgentRuns, showAgentRuns, termOpen, toggleTerminal } from "../terminal";
import { TerminalPanel } from "./TerminalPanel";

/** Drag handle between two columns. `side` = which column it resizes. */
function Splitter({ side }: { side: "explorer" | "chat" }) {
  const start = useRef<{ x: number; w: number } | null>(null);
  const min = side === "explorer" ? 180 : 320;
  const max = side === "explorer" ? 520 : 760;
  const onDown = (e: PointerEvent) => {
    (e.target as HTMLElement).setPointerCapture(e.pointerId);
    start.current = { x: e.clientX, w: layout.value[side] };
    document.body.classList.add("resizing");
  };
  const onMove = (e: PointerEvent) => {
    if (!start.current) return;
    const dx = e.clientX - start.current.x;
    const w = side === "explorer" ? start.current.w + dx : start.current.w - dx;
    setLayout({ [side]: Math.max(min, Math.min(max, w)) });
  };
  const onUp = () => {
    start.current = null;
    document.body.classList.remove("resizing");
  };
  const onKey = (e: KeyboardEvent) => {
    const step = e.shiftKey ? 40 : 10;
    const dir = e.key === "ArrowLeft" ? -1 : e.key === "ArrowRight" ? 1 : 0;
    if (!dir) return;
    e.preventDefault();
    const w = layout.value[side] + (side === "explorer" ? dir : -dir) * step;
    setLayout({ [side]: Math.max(min, Math.min(max, w)) });
  };
  return (
    <div
      class="splitter"
      role="separator"
      aria-orientation="vertical"
      aria-label={side === "explorer" ? "Resize explorer" : "Resize chat"}
      aria-valuenow={layout.value[side]}
      tabIndex={0}
      onPointerDown={onDown}
      onPointerMove={onMove}
      onPointerUp={onUp}
      onDblClick={() => setLayout({ [side]: side === "explorer" ? 260 : 440 })}
      onKeyDown={onKey}
    />
  );
}

function Shortcuts() {
  return (
    <dl class="keys">
      <dt><kbd>Ctrl</kbd>+<kbd>P</kbd></dt><dd>Go to file</dd>
      <dt><kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd></dt><dd>Commands</dd>
      <dt><kbd>Ctrl</kbd>+<kbd>O</kbd></dt><dd>Open folder</dd>
      <dt><kbd>Ctrl</kbd>+<kbd>S</kbd></dt><dd>Save</dd>
      <dt><kbd>Ctrl</kbd>+<kbd>F</kbd></dt><dd>Find in file</dd>
      <dt><kbd>Ctrl</kbd>+<kbd>B</kbd></dt><dd>Toggle explorer</dd>
      <dt><kbd>Ctrl</kbd>+<kbd>J</kbd></dt><dd>Toggle chat</dd>
      <dt><kbd>Ctrl</kbd>+<kbd>L</kbd></dt><dd>Focus chat input</dd>
      <dt><kbd>Ctrl</kbd>+<kbd>,</kbd></dt><dd>Settings</dd>
    </dl>
  );
}

/** With no file shown: the agent's work once the chat has some, else how to start. */
function Center() {
  const work = chat.value.messages.length > 0 && !chatElsewhere.value && !!settings.value?.workspace;
  return work ? <WorkPanel shortcuts={<Shortcuts />} /> : <Welcome />;
}

function Welcome() {
  const ws = settings.value?.workspace;
  return (
    <div class="welcome">
      <div class="welcome-inner">
        <SetupCard />
        <h2>{ws ? ws.split("\\").filter(Boolean).pop() : "No folder open"}</h2>
        <p class="hint">
          {ws ? "Pick a file in the explorer, or ask the agent in the chat. Its edits open here as diffs you can keep or revert." : "Open a folder (Ctrl+O) to start."}
        </p>
        <div class="section-title">Shortcuts</div>
        <Shortcuts />
      </div>
    </div>
  );
}

function StatusBar() {
  const st = engine.value;
  const c = contextUse.value;
  const u = lastUsage.value;
  const cache = u?.prompt_tokens && u.cache_n != null ? Math.round((u.cache_n / u.prompt_tokens) * 100) : null;
  const dirtyCount = dirty.value.size;
  // the message box shows the model and the context: say them here only when it is out of sight
  const boxShown = layout.value.chatOpen && !settingsOpen.value && !chatElsewhere.value;
  // running commands: named here only when neither the chat they belong to nor the terminal's Agent runs tab shows them
  const runs = runningAgentRuns();
  const chatShows = layout.value.chatOpen && runs.every((r) => r.chat_id === chat.value.id);
  const runsShown = !settingsOpen.value && (chatShows || (termOpen.value && activeTerm.value === AGENT_TAB));
  return (
    <footer class="statusbar">
      {(!boxShown || st.state === "loading" || st.state === "error") && (
        <button class="sb-item" onClick={() => openSettings("models")} title="Models">
          <span class={`dot ${st.state}`} />
          {st.state === "ready" ? st.model_name || "model ready" : st.state === "loading" ? "loading model…" : st.state === "error" ? "engine error" : "no model loaded"}
        </button>
      )}
      {busy.value && <span class="sb-item">{runStatus.value || "working…"}</span>}
      {runs.length > 0 && !runsShown && (
        <button class="sb-item" onClick={() => showAgentRuns()} title="Commands the agent is running: click to watch them">
          <span class="spinning"><Icon name="refresh" size={11} /></span>
          {runs.length} agent command{runs.length === 1 ? "" : "s"}
        </button>
      )}
      <span class="spacer" />
      {dirtyCount > 0 && <span class="sb-item">{dirtyCount} unsaved</span>}
      {c && !boxShown && <span class="sb-item" title="Prompt tokens of the last turn / context window">ctx {Math.round(c.used / 100) / 10}k / {Math.round(c.ctx / 1000)}k</span>}
      {cache != null && <span class="sb-item" title="Prompt reused from the KV cache on the last turn">cache {cache}%</span>}
      {u?.tok_s ? <span class="sb-item">{u.tok_s.toFixed(1)} tok/s</span> : null}
      {unseenErrors.value > 0 && (
        <button class="sb-item sb-error" onClick={() => openSettings("logs")} title={`${lastError.value?.msg ?? ""}\nOpen the logs`}>
          ⚠ <span class="ellipsis">{lastError.value ? errorLine(lastError.value) : "Error"}</span>
          {unseenErrors.value > 1 && <span class="sb-more">+{unseenErrors.value - 1} more</span>}
        </button>
      )}
    </footer>
  );
}

const folderName = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;

/** Workspace name in the title bar: Open folder…, recent folders, reveal. */
function WorkspaceMenu() {
  const [open, setOpen] = useState(false);
  const btn = useRef<HTMLButtonElement>(null);
  const ws = (settings.value?.workspace ?? "").replace(/[\\/]+$/, "");
  const recent = (settings.value?.recent_workspaces ?? []).filter((p) => p.toLowerCase().replace(/[\\/]+$/, "") !== ws.toLowerCase());
  useEffect(() => {
    if (!open) return;
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent && e.key !== "Escape") return;
      if (e instanceof MouseEvent && (e.target as HTMLElement).closest(".ws-menu, .ws-btn")) return;
      setOpen(false);
    };
    window.addEventListener("mousedown", close);
    window.addEventListener("keydown", close);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("keydown", close);
    };
  }, [open]);
  const r = btn.current?.getBoundingClientRect();
  const run = (f: () => unknown) => () => {
    setOpen(false);
    void f();
  };
  return (
    <>
      <button ref={btn} class="ws-btn" title={ws || "Open a folder"} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name="folder" size={14} />
        <span class="ellipsis">{ws ? folderName(ws) : "Open folder"}</span>
        <Icon name="chevron" size={12} />
      </button>
      {open && (
        <div class="ctx-menu ws-menu" role="menu" style={{ left: `${r?.left ?? 0}px`, top: `${(r?.bottom ?? 34) + 4}px` }}>
          <button role="menuitem" class="menu-item" onClick={run(() => openWorkspace())}>
            <Icon name="folderOpen" size={14} /><span class="ellipsis">Open folder…</span><kbd>Ctrl+O</kbd>
          </button>
          {ws && (
            <button role="menuitem" class="menu-item" onClick={run(() => api.fsReveal(ws))}>
              <Icon name="eye" size={14} /><span class="ellipsis">Show in File Explorer</span>
            </button>
          )}
          {recent.length > 0 && <div class="menu-sep" />}
          {recent.map((p) => (
            <button key={p} role="menuitem" class="menu-item" title={p} onClick={run(() => openWorkspace(p))}>
              <Icon name="folder" size={14} />
              <span class="ellipsis">{folderName(p)} <span class="menu-path">{p}</span></span>
            </button>
          ))}
        </div>
      )}
    </>
  );
}

/** Minimize / maximize / close (the native title bar is off). */
function WindowControls() {
  const [max, setMax] = useState(false);
  useEffect(() => {
    let un: (() => void) | undefined;
    try {
      const w = getCurrentWindow();
      const sync = () => void w.isMaximized().then((m) => setMax(!!m)).catch(() => {});
      sync();
      void w.onResized(sync).then((f) => (un = f)).catch(() => {});
    } catch {
      /* not running in Tauri */
    }
    return () => un?.();
  }, []);
  const call = (f: (w: ReturnType<typeof getCurrentWindow>) => Promise<unknown>) => () => {
    try {
      void f(getCurrentWindow()).catch(() => {});
    } catch {
      /* not running in Tauri */
    }
  };
  const close = async () => {
    const n = dirty.value.size;
    if (n && !(await confirmDialog({ title: "Unsaved changes", body: `${n} file${n === 1 ? " has" : "s have"} unsaved changes. Close Harness anyway?`, confirm: "Close without saving", danger: true }))) return;
    call((w) => w.close())();
  };
  return (
    <div class="win-ctrls">
      <button class="win-btn" title="Minimize" aria-label="Minimize" onClick={call((w) => w.minimize())}><Icon name="minimize" size={14} /></button>
      <button class="win-btn" title={max ? "Restore" : "Maximize"} aria-label={max ? "Restore" : "Maximize"} onClick={call((w) => w.toggleMaximize())}>
        <Icon name={max ? "restore" : "maximize"} size={13} />
      </button>
      <button class="win-btn close" title="Close" aria-label="Close" onClick={() => void close()}><Icon name="x" size={15} /></button>
    </div>
  );
}

function TitleBar() {
  const L = layout.value;
  const p = active.value;
  const ws = settings.value?.workspace ?? "";
  const rel = p && ws && p.toLowerCase().startsWith(ws.toLowerCase()) ? p.slice(ws.length).replace(/^[\\/]/, "") : p;
  // data-tauri-drag-region only works on the element clicked, so it is set on the bar and its non-button parts;
  // double-clicking them maximizes, as on a native title bar
  return (
    <header class="titlebar" data-tauri-drag-region>
      <div class="brand" data-tauri-drag-region>Harness</div>
      <MenuBar />
      <WorkspaceMenu />
      <span class="title-path ellipsis" data-tauri-drag-region>{rel ? rel.replace(/\\/g, " › ") : ""}</span>
      <span class="spacer" data-tauri-drag-region />
      <button class={`icon-btn sm ${L.explorerOpen ? "on" : ""}`} title="Toggle explorer (Ctrl+B)" aria-label="Toggle explorer" aria-pressed={L.explorerOpen} onClick={() => setLayout({ explorerOpen: !L.explorerOpen })}>
        <Icon name="sidebar" size={15} />
      </button>
      <button class={`icon-btn sm ${L.chatOpen ? "on" : ""}`} title="Toggle chat (Ctrl+J)" aria-label="Toggle chat" aria-pressed={L.chatOpen} onClick={() => setLayout({ chatOpen: !L.chatOpen })}>
        <Icon name="chat" size={15} />
      </button>
      <button class={`icon-btn sm ${settingsOpen.value ? "on" : ""}`} title="Settings (Ctrl+,)" aria-label="Settings" onClick={() => (settingsOpen.value ? (settingsOpen.value = false) : openSettings())}>
        <Icon name="settings" size={15} />
      </button>
      <WindowControls />
    </header>
  );
}

export function Workbench() {
  const L = layout.value;
  // the model saved a plan: show it in the editor
  const planPath = planOpenRequest.value;
  useEffect(() => {
    if (!planPath) return;
    planOpenRequest.value = null;
    void openFile(planPath, true);
  }, [planPath]);
  useEffect(() => {
    initTerminal();
    const stop = watchAgentChanges();
    const un = onFsChanged((paths) => void onDiskChange(paths));
    let chordK = 0; // time of a Ctrl+K, for Ctrl+K Ctrl+O
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "F5" && !e.ctrlKey && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        runFile(active.value);
        return;
      }
      if (!(e.ctrlKey || e.metaKey)) return;
      if (e.code === "Backquote") {
        e.preventDefault();
        void (e.shiftKey ? newTerminal() : toggleTerminal());
        return;
      }
      // pressing Ctrl again fires a keydown for Ctrl itself: it must not end a Ctrl+K chord that is waiting for its key
      if (e.key === "Control" || e.key === "Meta" || e.key === "Shift" || e.key === "Alt") return;
      const key = e.key.toLowerCase();
      if (key === "k" && !e.shiftKey) {
        chordK = Date.now();
        e.preventDefault();
        return;
      }
      const chord = Date.now() - chordK < 1500;
      chordK = 0;
      if (key === "o" && !e.shiftKey) void openWorkspace();
      else if (chord) return;
      else if (key === "p" && !e.altKey) togglePalette(e.shiftKey);
      else if (key === "b") setLayout({ explorerOpen: !layout.value.explorerOpen });
      else if (key === "j") setLayout({ chatOpen: !layout.value.chatOpen });
      else if (key === ",") settingsOpen.value ? (settingsOpen.value = false) : openSettings();
      else if (key === "l") {
        setLayout({ chatOpen: true });
        requestAnimationFrame(() => document.querySelector<HTMLTextAreaElement>(".composer textarea")?.focus());
      } else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    // warn before closing the window with unsaved files
    const onUnload = (e: BeforeUnloadEvent) => {
      if (dirty.value.size > 0) e.preventDefault();
    };
    window.addEventListener("beforeunload", onUnload);
    return () => {
      stop();
      void un.then((f) => f());
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("beforeunload", onUnload);
    };
  }, []);

  const cols = [
    L.explorerOpen ? `${L.explorer}px` : "",
    L.explorerOpen ? "4px" : "",
    "minmax(280px, 1fr)",
    L.chatOpen ? "4px" : "",
    L.chatOpen ? `${L.chat}px` : "",
  ].filter(Boolean).join(" ");

  return (
    <div class="workbench">
      <TitleBar />
      <div class="wb-main">
        {settingsOpen.value ? (
          <SettingsPage />
        ) : (
          <div class="wb-grid" style={{ gridTemplateColumns: cols }}>
            {L.explorerOpen && <Explorer />}
            {L.explorerOpen && <Splitter side="explorer" />}
            <div class="wb-center">
              <EditorArea welcome={<Center />} />
              <TerminalPanel />
            </div>
            {L.chatOpen && <Splitter side="chat" />}
            {L.chatOpen && <ChatPanel />}
          </div>
        )}
      </div>
      <StatusBar />
      <LoadDialogHost />
      <CommandPalette />
      <SetupDialog />
    </div>
  );
}
