import { useEffect, useRef, useState } from "preact/hooks";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, fmtBytes } from "./api";
import { MODES, RUN_MODES, focusComposer, openFileList, togglePalette } from "./commands";
import { Icon } from "./icons";
import { openSetup } from "./onboarding";
import {
  agentMode, autoRun, busy, engine, loadModel, models, openSettings, setAgentMode, setAutoRun, settings, startNewChat, stop, toast, unloadModel,
} from "./state";
import {
  agentRuns, clearTerminal, closeTerminal, activeTerm, lastRun, showAgentRuns, loadTasks, newTerminal, runAgain, runFile, runInTerminal, stopTerminal, tasks, termOpen, terms,
  toggleTerminal,
} from "./terminal";
import { clipboardDo, editorCommands, editorDo, hasEditor, revealAt, saveActiveFile, selectedText } from "./workbench/Editor";
import { findReferences, goToDefinition } from "./workbench/editorActions";
import { active, closeFile, layout, openFile, openWorkspace, setLayout, tabs } from "./workbench/state";

type IconName = Parameters<typeof Icon>[0]["name"];

type Entry =
  | "sep"
  | { heading: string }
  | { label: string; icon?: IconName; keys?: string; run: () => unknown; checked?: boolean; disabled?: boolean; detail?: string };

const folderName = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;

const clip = (what: "copy" | "cut" | "paste") => () => void clipboardDo(what).catch(() => toast("The clipboard is not available here.", "error"));
const ed = (cmd: Parameters<typeof editorDo>[0]) => () => editorDo(cmd);

/** Go to the next or previous open file. */
function stepTab(d: number) {
  const ts = tabs.value;
  if (ts.length < 2) return;
  const i = ts.findIndex((t) => t.path === active.value);
  void openFile(ts[(i + d + ts.length) % ts.length].path, true);
}

/** Everything a menu offers, built from the app's own state each time one opens. Each item calls what the buttons and the palette call. */
export function buildMenus(): { id: string; label: string; items: Entry[] }[] {
  const s = settings.value;
  const ws = (s?.workspace ?? "").replace(/[\\/]+$/, "");
  const recent = (s?.recent_workspaces ?? []).filter((p) => p.toLowerCase().replace(/[\\/]+$/, "") !== ws.toLowerCase()).slice(0, 6);
  const L = layout.value;
  const eng = engine.value;
  const loaded = eng.state === "ready" || eng.state === "loading" ? eng.model_id : "";
  const others = models.value.filter((m) => m.id !== loaded).slice(0, 8);
  const file = active.value;
  const editing = hasEditor();
  const noEditor = !editing;
  const T = terms.value;
  const shell = T.find((t) => t.id === activeTerm.value);
  const running = !!shell?.running;
  const tk = tasks.value;
  const agentCount = agentRuns.value.filter((r) => r.running).length;
  const open = openFileList().slice(0, 8);

  const fileMenu: Entry[] = [
    { label: "New chat", icon: "plus", run: () => startNewChat() },
    "sep",
    { label: "Open folder…", icon: "folderOpen", keys: "Ctrl+O", run: () => void openWorkspace() },
    ...(ws ? [{ label: "Show folder in File Explorer", icon: "eye" as IconName, run: () => api.fsReveal(ws) }] : []),
    ...(recent.length ? [{ heading: "Recent folders" } as Entry, ...recent.map((p): Entry => ({ label: folderName(p), icon: "folder", detail: p, run: () => void openWorkspace(p) }))] : []),
    "sep",
    { label: "Save", icon: "save", keys: "Ctrl+S", disabled: !file, run: saveActiveFile },
    { label: "Close file", icon: "x", disabled: !file, run: () => file && closeFile(file) },
    "sep",
    { label: "Settings", icon: "settings", keys: "Ctrl+,", run: () => openSettings() },
    { label: "Exit", icon: "x", run: () => void getCurrentWindow().close().catch(() => {}) },
  ];

  const editMenu: Entry[] = [
    { label: "Undo", icon: "back", keys: "Ctrl+Z", disabled: noEditor, run: ed(editorCommands.undo) },
    { label: "Redo", keys: "Ctrl+Y", disabled: noEditor, run: ed(editorCommands.redo) },
    "sep",
    { label: "Cut", keys: "Ctrl+X", disabled: noEditor, run: clip("cut") },
    { label: "Copy", keys: "Ctrl+C", disabled: noEditor, run: clip("copy") },
    { label: "Paste", keys: "Ctrl+V", disabled: noEditor, run: clip("paste") },
    "sep",
    { label: "Find…", icon: "search", keys: "Ctrl+F", disabled: noEditor, run: ed(editorCommands.find) },
    { label: "Replace…", detail: "in the find bar", disabled: noEditor, run: ed(editorCommands.find) },
    "sep",
    { label: "Toggle line comment", keys: "Ctrl+/", disabled: noEditor, run: ed(editorCommands.toggleComment) },
    { label: "Re-indent selection", detail: "format", keys: "Ctrl+Alt+\\", disabled: noEditor, run: ed(editorCommands.indentSelection) },
  ];

  const selectionMenu: Entry[] = [
    { label: "Select all", keys: "Ctrl+A", disabled: noEditor, run: ed(editorCommands.selectAll) },
    { label: "Select line", keys: "Alt+L", disabled: noEditor, run: ed(editorCommands.selectLine) },
    { label: "Expand selection", keys: "Alt+Shift+→", disabled: noEditor, run: ed(editorCommands.expandSelection) },
    { label: "Shrink selection", disabled: noEditor, run: ed(editorCommands.shrinkSelection) },
    "sep",
    { label: "Add next occurrence", keys: "Ctrl+D", disabled: noEditor, run: ed(editorCommands.nextOccurrence) },
    { label: "Select all occurrences", keys: "Ctrl+Shift+L", disabled: noEditor, run: ed(editorCommands.allOccurrences) },
    "sep",
    { label: "Copy line up", keys: "Shift+Alt+↑", disabled: noEditor, run: ed(editorCommands.copyLineUp) },
    { label: "Copy line down", keys: "Shift+Alt+↓", disabled: noEditor, run: ed(editorCommands.copyLineDown) },
    { label: "Move line up", keys: "Alt+↑", disabled: noEditor, run: ed(editorCommands.moveLineUp) },
    { label: "Move line down", keys: "Alt+↓", disabled: noEditor, run: ed(editorCommands.moveLineDown) },
  ];

  const viewMenu: Entry[] = [
    { label: "Command palette…", icon: "terminal", keys: "Ctrl+Shift+P", run: () => togglePalette(true) },
    { label: "Go to file…", icon: "search", keys: "Ctrl+P", run: () => togglePalette(false) },
    "sep",
    { label: "Explorer", icon: "sidebar", keys: "Ctrl+B", checked: L.explorerOpen, run: () => setLayout({ explorerOpen: !L.explorerOpen }) },
    { label: "Chat", icon: "chat", keys: "Ctrl+J", checked: L.chatOpen, run: () => setLayout({ chatOpen: !L.chatOpen }) },
    { label: "Terminal", icon: "terminal", keys: "Ctrl+`", checked: termOpen.value, run: () => void toggleTerminal() },
    "sep",
    { label: "Appearance and themes", icon: "palette", run: () => openSettings("appearance") },
    { label: "Logs", icon: "activity", run: () => openSettings("logs") },
  ];

  const goMenu: Entry[] = [
    { label: "Go to file…", icon: "search", keys: "Ctrl+P", run: () => togglePalette(false) },
    { label: "Go to definition", keys: "F12", disabled: noEditor, run: () => file && editorDo((v) => (void goToDefinition(v, file, revealAt), true)) },
    { label: "Find all references", keys: "Shift+Alt+F12", disabled: noEditor, run: () => file && editorDo((v) => (void findReferences(v, file, revealAt), true)) },
    { label: "Go to line…", keys: "Ctrl+Alt+G", disabled: noEditor, run: ed(editorCommands.gotoLine) },
    { label: "Go to command…", keys: "Ctrl+Shift+P", run: () => togglePalette(true) },
    "sep",
    { label: "Next file", keys: "Ctrl+PageDown", disabled: tabs.value.length < 2, run: () => stepTab(1) },
    { label: "Previous file", keys: "Ctrl+PageUp", disabled: tabs.value.length < 2, run: () => stepTab(-1) },
    ...(open.length ? [{ heading: "Open files" } as Entry, ...open.map((f): Entry => ({ label: f.rel.split("/").pop() ?? f.rel, icon: "pencil", detail: f.rel, checked: f.path === file, run: () => void openFile(f.path, true) }))] : []),
    "sep",
    { label: "Message box", icon: "chat", keys: "Ctrl+L", run: focusComposer },
  ];

  const runMenu: Entry[] = [
    { label: "Run active file", icon: "play", keys: "F5", disabled: !file, run: () => runFile(file) },
    { label: "Run selection in terminal", disabled: noEditor, run: () => { const t = selectedText(); if (t) void runInTerminal(t.split("\n")); else toast("Select some text in the editor first.", "info"); } },
    { label: "Run last command again", disabled: !lastRun.value, detail: lastRun.value?.split("\n")[0], run: runAgain },
    ...(tk.scripts.length ? [{ heading: "npm scripts" } as Entry, ...tk.scripts.slice(0, 12).map((n): Entry => ({ label: n, icon: "play", detail: `npm run ${n}`, run: () => void runInTerminal(`npm run ${n}`) }))] : []),
    ...(tk.cargo ? [{ heading: "Cargo" } as Entry, ...["build", "test", "run", "clippy"].map((c): Entry => ({ label: `cargo ${c}`, icon: "play", run: () => void runInTerminal(`cargo ${c}`) }))] : []),
    "sep",
    { label: "Stop the running terminal", icon: "stop", disabled: !running, run: () => stopTerminal() },
  ];

  const terminalMenu: Entry[] = [
    { label: "Agent runs", icon: "activity", detail: agentCount ? `${agentCount} running` : "what the agent is running", run: () => showAgentRuns() },
    "sep",
    { label: "New terminal", icon: "plus", keys: "Ctrl+Shift+`", run: () => void newTerminal() },
    { label: termOpen.value ? "Hide terminal" : "Show terminal", icon: "terminal", keys: "Ctrl+`", run: () => void toggleTerminal() },
    "sep",
    { label: "Clear", disabled: !shell, run: () => clearTerminal() },
    { label: "Stop this terminal", icon: "stop", disabled: !running, run: () => stopTerminal() },
    { label: "Close this terminal", icon: "x", disabled: !shell, run: () => shell && closeTerminal(shell.id) },
  ];

  const modelMenu: Entry[] = [
    ...(loaded
      ? [{ heading: "Loaded" } as Entry, { label: `Unload ${eng.model_name || "the model"}`, icon: "stop" as IconName, run: () => void unloadModel() } as Entry]
      : [{ heading: "No model loaded" } as Entry]),
    ...(others.length ? [{ heading: "Load" } as Entry, ...others.map((m): Entry => ({
      label: m.name, icon: "play", detail: [m.quant, fmtBytes(m.size_bytes), m.engine === "polystrata" ? "PolyStrata" : "llama.cpp"].join(" · "), run: () => void loadModel(m.id),
    }))] : []),
    "sep",
    { label: "Manage models", icon: "cube", run: () => openSettings("models") },
    { label: "Download models", icon: "download", run: () => openSettings("download") },
    { label: "Runtimes (llama.cpp, PolyStrata)", icon: "layers", run: () => openSettings("runtimes") },
  ];

  const agentMenu: Entry[] = [
    ...(busy.value ? [{ label: "Stop the run", icon: "stop" as IconName, run: () => void stop() } as Entry, "sep" as Entry] : []),
    { heading: "Mode" },
    ...MODES.map(([m, label, detail]): Entry => ({ label, detail, checked: agentMode.value === m, run: () => setAgentMode(m) })),
    { heading: "Commands" },
    ...RUN_MODES.map(([m, label]): Entry => ({ label, checked: autoRun.value === m, run: () => setAutoRun(m) })),
    "sep",
    { label: "MCP servers", icon: "plug", run: () => openSettings("mcp") },
    { label: "Skills", icon: "bulb", run: () => openSettings("skills") },
    { label: "Permissions and shell", icon: "shield", run: () => openSettings("permissions") },
  ];

  const helpMenu: Entry[] = [
    { label: "Set up Harness", icon: "checklist", detail: "engine, models, folder", run: () => openSetup() },
    { label: "Keyboard shortcuts and commands", icon: "terminal", keys: "Ctrl+Shift+P", run: () => togglePalette(true) },
    "sep",
    { label: "Logs and evals", icon: "activity", run: () => openSettings("logs") },
  ];

  return [
    { id: "file", label: "File", items: fileMenu },
    { id: "edit", label: "Edit", items: editMenu },
    { id: "selection", label: "Selection", items: selectionMenu },
    { id: "view", label: "View", items: viewMenu },
    { id: "go", label: "Go", items: goMenu },
    { id: "run", label: "Run", items: runMenu },
    { id: "terminal", label: "Terminal", items: terminalMenu },
    { id: "model", label: "Model", items: modelMenu },
    { id: "agent", label: "Agent", items: agentMenu },
    { id: "help", label: "Help", items: helpMenu },
  ];
}

/**
 * The menu bar in the title bar: File, View, Model, Agent, Help. A pill of menus that open as cards. While one is
 * open, moving over another switches to it; Left/Right move between menus and Up/Down between items.
 */
export function MenuBar() {
  const [open, setOpen] = useState<string | null>(null);
  const bar = useRef<HTMLDivElement>(null);
  const menus = buildMenus();
  const ids = menus.map((m) => m.id);

  useEffect(() => {
    if (!open) return;
    const close = (e: Event) => {
      if (e instanceof MouseEvent && (e.target as HTMLElement).closest(".menubar, .mb-menu")) return;
      setOpen(null);
    };
    const esc = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      setOpen(null);
      bar.current?.querySelector<HTMLElement>(".mb-btn.open")?.focus();
    };
    window.addEventListener("mousedown", close);
    window.addEventListener("keydown", esc);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("keydown", esc);
      window.removeEventListener("blur", close);
    };
  }, [open]);

  const ws = settings.value?.workspace;
  useEffect(() => {
    if (open === "run") void loadTasks(ws);
  }, [open, ws]);

  const items = () => Array.from(document.querySelectorAll<HTMLElement>(".mb-menu [role^='menuitem']:not([disabled])"));
  const onKey = (e: KeyboardEvent) => {
    const i = open ? ids.indexOf(open) : -1;
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      if (i < 0) return;
      e.preventDefault();
      setOpen(ids[(i + (e.key === "ArrowRight" ? 1 : ids.length - 1)) % ids.length]);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const list = items();
      if (!list.length) return;
      const at = list.indexOf(document.activeElement as HTMLElement);
      list[e.key === "ArrowDown" ? (at + 1) % list.length : (at <= 0 ? list.length : at) - 1]?.focus();
    }
  };
  useEffect(() => {
    if (open) requestAnimationFrame(() => (document.querySelector(".mb-menu") as HTMLElement | null)?.focus());
  }, [open]);

  const current = menus.find((m) => m.id === open);
  const r = open ? bar.current?.querySelector<HTMLElement>(`[data-menu="${open}"]`)?.getBoundingClientRect() : undefined;
  const run = (f: () => unknown) => () => {
    setOpen(null);
    void f();
  };

  return (
    <>
      <div class="menubar" role="menubar" aria-label="Menu" ref={bar} onKeyDown={onKey}>
        {menus.map((m) => (
          <button
            key={m.id}
            data-menu={m.id}
            role="menuitem"
            aria-haspopup="menu"
            aria-expanded={open === m.id}
            class={`mb-btn ${open === m.id ? "open" : ""}`}
            onClick={() => setOpen(open === m.id ? null : m.id)}
            onMouseEnter={() => open && setOpen(m.id)}
          >
            {m.label}
          </button>
        ))}
      </div>
      {current && (
        <div class="ctx-menu mb-menu" role="menu" aria-label={current.label} tabIndex={-1} onKeyDown={onKey} style={{ left: `${r?.left ?? 0}px`, top: `${(r?.bottom ?? 34) + 6}px` }}>
          {current.items.map((it, n) => {
            if (it === "sep") return <div key={n} class="menu-sep" />;
            if ("heading" in it) return <div key={n} class="menu-title mb-heading">{it.heading}</div>;
            const radio = it.checked !== undefined;
            return (
              <button
                key={n}
                role={radio ? "menuitemcheckbox" : "menuitem"}
                aria-checked={radio ? it.checked : undefined}
                class={`menu-item mb-item ${it.checked ? "on" : ""}`}
                disabled={it.disabled}
                title={it.detail}
                onClick={run(it.run)}
              >
                <span class="mb-ico">{it.checked ? <Icon name="check" size={13} /> : it.icon ? <Icon name={it.icon} size={13} /> : null}</span>
                <span class="mb-label ellipsis">
                  {it.label}
                  {it.detail && <span class="mb-detail"> {it.detail}</span>}
                </span>
                {it.keys && <kbd>{it.keys}</kbd>}
              </button>
            );
          })}
        </div>
      )}
    </>
  );
}
