// The command palette's content: what you can do, built from the app's own state each time the palette opens.
// Nothing here has logic of its own: every command calls the same function the buttons and menus call.
import { signal } from "@preact/signals";
import { fmtBytes } from "./api";
import { SCENES } from "./asciiAnim";
import { fuzzyMatch } from "./fuzzy";
import type { Match } from "./fuzzy";
import type { RunMode } from "./api";
import {
  agentMode, attachments, autoRun, busy, chat, engine, loadModel, models, openSettings, restoreReq, setAgentMode, setAutoRun,
  settings, settingsOpen, startNewChat, stop, stripAttachments, thinking, touched, unloadModel,
} from "./state";
import type { AgentMode, SettingsSection } from "./state";
import type { Thinking } from "./reasoningEffort";
import { openLoadDialog } from "./loadDialogState";
import { openSetup } from "./onboarding";
import {
  COLOR_LABELS, COLORS, SCENE_LABELS, SIZE_LABELS, SIZES, SPEED_LABELS, SPEEDS, setThinkingColor, setThinkingScene, setThinkingSize, setThinkingSpeed, thinkingColor,
  thinkingScene, thinkingSize, thinkingSpeed,
} from "./thinkingScene";
import { layout, openFile, openWorkspace, setLayout, tabs } from "./workbench/state";

/** What the palette is showing, from how the query starts: files (nothing), commands (">"), attach a file ("@"). */
export type PaletteMode = "files" | "commands" | "attach";

export function parseQuery(q: string): { mode: PaletteMode; text: string } {
  if (q.startsWith(">")) return { mode: "commands", text: q.slice(1).trimStart() };
  if (q.startsWith("@")) return { mode: "attach", text: q.slice(1).trimStart() };
  return { mode: "files", text: q.trimStart() };
}

/** The palette, when open. `id` is new at every opening, so the palette starts fresh even when it is opened again at once. */
export const palette = signal<{ query: string; id: number } | null>(null);
let opened = 0;
export const openPalette = (query = "") => (palette.value = { query, id: ++opened });
export const closePalette = () => (palette.value = null);
/** Ctrl+P / Ctrl+Shift+P: open it for files (or, with Shift, for commands), or close it when it is open. */
export function togglePalette(commands: boolean) {
  if (palette.value) closePalette();
  else openPalette(commands ? ">" : "");
}

/** One thing the palette can do. */
export interface Command {
  id: string;
  title: string;
  group: string;
  /** shortcut shown on the right */
  keys?: string;
  /** small grey text after the title */
  detail?: string;
  /** the choice that is in force now: shown with a check */
  current?: boolean;
  /** awaited when it returns a promise; any other result is ignored */
  run: () => unknown;
  /** what Alt+Enter does instead, with its label */
  alt?: { label: string; run: () => unknown };
}

const SETTINGS_PAGES: [SettingsSection, string][] = [
  ["models", "Models"], ["download", "Download models"], ["runtimes", "Runtimes (llama.cpp, PolyStrata)"], ["server", "Server"],
  ["mcp", "MCP servers"], ["skills", "Skills"], ["appearance", "Appearance and themes"], ["agent", "Agent"],
  ["permissions", "Permissions and shell"], ["logs", "Logs and evals"],
];

export const MODES: [AgentMode, string, string][] = [
  ["agent", "Agent mode", "edits files; commands follow auto-run"],
  ["ask", "Ask mode", "read-only: answers questions"],
  ["plan", "Plan mode", "read-only, then saves a plan to approve"],
];

export const RUN_MODES: [RunMode, string, string][] = [
  ["ask", "Ask before every command", ""],
  ["allowlist", "Run only allow-listed commands", "the rest ask"],
  ["auto", "Run every command without asking", "protections still ask"],
];

const THINKING: [Thinking, string][] = [
  ["auto", "Thinking: model default"],
  ["off", "Thinking: off"],
  ["low", "Thinking: low effort"],
  ["medium", "Thinking: medium effort"],
  ["high", "Thinking: high effort"],
  ["on", "Thinking: on, no limit"],
];

const DETAIL = "\u0000";

/** What the palette searches in a command: its title and group (fuzzy) and its detail (exact), kept apart. */
export const commandText = (c: Command) => `${c.title} ${c.group}${DETAIL}${c.detail ?? ""}`;

/**
 * Each word you type must be found in the title or group (letters in order) or be part of the detail as typed, so
 * "polystrata" finds the PolyStrata models by their detail but "load" does not match every command whose
 * description happens to contain an l, an o, an a and a d. Positions are in the title and group.
 */
export function commandMatch(query: string, text: string): Match | null {
  const [head, detail = ""] = text.split(DETAIL);
  const words = query.split(/\s+/).filter(Boolean);
  if (words.length === 0) return { score: 0, positions: [] };
  const exact = detail.toLowerCase();
  let score = 0;
  const at = new Set<number>();
  for (const w of words) {
    const m = fuzzyMatch(w, head);
    if (m) {
      score += m.score;
      m.positions.forEach((p) => at.add(p));
    } else if (exact.includes(w.toLowerCase())) score -= 5;
    else return null;
  }
  return { score, positions: [...at].sort((a, b) => a - b) };
}

/** A line of a message, short enough to recognise it by. */
export function snippet(text: string, max = 60): string {
  const line = stripAttachments(text).split("\n").map((l) => l.trim()).find(Boolean) ?? "";
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
}

export function focusComposer() {
  setLayout({ chatOpen: true });
  requestAnimationFrame(() => document.querySelector<HTMLTextAreaElement>(".composer textarea")?.focus());
}

/** The folder's name, for a recent-folders list. */
const folderName = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;

/** Open a file from the palette: in the editor, with the settings page out of the way. */
export async function openFromPalette(path: string) {
  settingsOpen.value = false;
  await openFile(path, true);
}

/** Add a file to the message being written, as typing `@name` in the message box does. */
export function attachFromPalette(path: string) {
  if (!attachments.value.includes(path)) attachments.value = [...attachments.value, path];
  focusComposer();
}

export function buildCommands(): Command[] {
  const s = settings.value;
  const eng = engine.value;
  const running = busy.value;
  const out: Command[] = [];
  const add = (c: Command) => out.push(c);

  // chat
  add({ id: "chat.new", group: "Chat", title: "New chat", run: () => startNewChat() });
  if (running) add({ id: "chat.stop", group: "Chat", title: "Stop the run", run: () => void stop() });
  add({ id: "chat.focus", group: "Chat", title: "Focus the message box", keys: "Ctrl+L", run: focusComposer });
  add({ id: "view.chat", group: "View", title: layout.value.chatOpen ? "Hide the chat panel" : "Show the chat panel", keys: "Ctrl+J", run: () => setLayout({ chatOpen: !layout.value.chatOpen }) });
  add({ id: "view.explorer", group: "View", title: layout.value.explorerOpen ? "Hide the explorer" : "Show the explorer", keys: "Ctrl+B", run: () => setLayout({ explorerOpen: !layout.value.explorerOpen }) });

  // mode, auto-run, thinking
  for (const [m, title, detail] of MODES) {
    add({ id: `mode.${m}`, group: "Mode", title, detail, current: agentMode.value === m, run: () => setAgentMode(m) });
  }
  for (const [m, title, detail] of RUN_MODES) {
    add({ id: `autorun.${m}`, group: "Auto-run", title, detail: detail || undefined, current: autoRun.value === m, run: () => setAutoRun(m) });
  }
  for (const [m, title] of THINKING) {
    add({ id: `thinking.${m}`, group: "Thinking", title, current: thinking.value === m, run: () => (thinking.value = m) });
  }
  // the animation shown while the model works: try them from here
  for (const sc of SCENES) {
    add({ id: `scene.${sc}`, group: "Thinking", title: `Thinking animation: ${SCENE_LABELS[sc]}`, current: thinkingScene.value === sc, run: () => setThinkingScene(sc) });
  }
  // and how it looks
  for (const v of SIZES) add({ id: `think.size.${v}`, group: "Thinking", title: `Thinking size: ${SIZE_LABELS[v]}`, current: thinkingSize.value === v, run: () => setThinkingSize(v) });
  for (const v of SPEEDS) add({ id: `think.speed.${v}`, group: "Thinking", title: `Thinking speed: ${SPEED_LABELS[v]}`, current: thinkingSpeed.value === v, run: () => setThinkingSpeed(v) });
  for (const v of COLORS) add({ id: `think.color.${v}`, group: "Thinking", title: `Thinking colour: ${COLOR_LABELS[v]}`, current: thinkingColor.value === v, run: () => setThinkingColor(v) });

  // models
  const loaded = eng.state === "ready" || eng.state === "loading" ? eng.model_id : "";
  for (const m of models.value) {
    if (m.id === loaded) continue;
    add({
      id: `model.load.${m.id}`, group: "Model", title: `Load ${m.name}`, detail: [m.quant, fmtBytes(m.size_bytes), m.engine === "polystrata" ? "PolyStrata" : "llama.cpp"].filter(Boolean).join(" · "),
      run: () => void loadModel(m.id),
      alt: { label: "Load with options…", run: () => openLoadDialog(m) },
    });
  }
  if (eng.state === "ready" || eng.state === "loading") add({ id: "model.unload", group: "Model", title: `Unload ${eng.model_name || "the model"}`, run: () => void unloadModel() });

  // workspace
  add({ id: "ws.open", group: "Folder", title: "Open a folder…", keys: "Ctrl+O", run: () => void openWorkspace() });
  for (const dir of (s?.recent_workspaces ?? []).filter((d) => d.toLowerCase() !== (s?.workspace ?? "").toLowerCase())) {
    add({ id: `ws.recent.${dir}`, group: "Folder", title: `Open ${folderName(dir)}`, detail: dir, run: () => void openWorkspace(dir) });
  }

  // attach
  add({ id: "attach", group: "Message", title: "Attach a file to the message…", detail: "or type @ in the message box", run: () => openPalette("@") });

  // checkpoints: every request of this chat that has one, newest first
  if (!running) {
    const msgs = chat.value.messages;
    for (let i = msgs.length - 1; i >= 0; i--) {
      const m = msgs[i];
      const cp = m.role === "user" ? m.ui?.checkpoint_id : undefined;
      if (!cp || m.ui?.nudge || m.ui?.approval) continue;
      const files = touched.value[cp];
      add({
        id: `restore.${i}`, group: "Checkpoint", title: `Go back to before: ${snippet(m.content ?? "") || "(a message)"}`,
        detail: files ? `${files} file${files === 1 ? "" : "s"} changed` : undefined,
        run: () => (restoreReq.value = { index: i }),
      });
    }
  }

  add({ id: "help.setup", group: "Help", title: "Set up Harness (engine, models, folder)", run: () => openSetup() });

  // settings
  for (const [sec, label] of SETTINGS_PAGES) {
    add({ id: `settings.${sec}`, group: "Settings", title: label, keys: sec === "models" ? "Ctrl+," : undefined, run: () => openSettings(sec) });
  }
  return out;
}

/** The files open in the editor, most recent last in `tabs`: shown first when nothing has been typed yet. */
export function openFileList(): { path: string; rel: string }[] {
  const ws = (settings.value?.workspace ?? "").replace(/[\\/]+$/, "");
  return [...tabs.value].reverse().map((t) => ({ path: t.path, rel: (ws && t.path.toLowerCase().startsWith(ws.toLowerCase()) ? t.path.slice(ws.length) : t.path).replace(/^[\\/]/, "").replace(/\\/g, "/") }));
}
