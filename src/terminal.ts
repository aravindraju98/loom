// The terminal panel's state: shells the user opened, what they printed, and the commands the menus send them.
// The shells live in the backend (src-tauri/src/term.rs); this keeps their text and which one is showing.
import { signal } from "@preact/signals";
import { listen } from "@tauri-apps/api/event";
import { api, onAgentRun, onBgTask } from "./api";
import type { AgentRun } from "./api";
import { errText, settings, settingsOpen, toast } from "./state";
import { addCommand, appendOut, isPowerShell, looksSecret, parseHistory, promptFor, runCommand } from "./terminalUtil";
import { npmScripts } from "./terminalUtil";

export interface Term {
  id: string;
  title: string;
  shell: string;
  cwd: string;
  out: string;
  running: boolean;
  code?: number | null;
  /** commands of earlier terminals and those typed here, oldest first: Up and Down walk them */
  history: string[];
  /** a line was sent and the shell has not come back yet: what is typed now may be an answer to a program */
  waiting?: boolean;
}

/** The pseudo-tab that lists what the agent is running, beside the shells the user opened. */
export const AGENT_TAB = "agent-runs";

export const terms = signal<Term[]>([]);
export const activeTerm = signal<string | null>(null);
export const termOpen = signal(false);
/** the last command a menu sent, for "Run again" */
export const lastRun = signal<string | null>(null);

const HEIGHT_KEY = "harness.termHeight";
const loadHeight = () => {
  try {
    const n = Number(localStorage.getItem(HEIGHT_KEY));
    return n >= 120 && n <= 700 ? n : 240;
  } catch {
    return 240;
  }
};
export const termHeight = signal(loadHeight());
export function setTermHeight(h: number) {
  termHeight.value = Math.max(120, Math.min(700, Math.round(h)));
  try {
    localStorage.setItem(HEIGHT_KEY, String(termHeight.value));
  } catch {
    /* private mode */
  }
}

const HISTORY_KEY = "harness.termHistory";
const loadHistory = () => {
  try {
    return parseHistory(localStorage.getItem(HISTORY_KEY));
  } catch {
    return [];
  }
};
/** Keep a command for the next terminals, also after the app was closed. */
function remember(line: string) {
  if (looksSecret(line)) return;
  try {
    localStorage.setItem(HISTORY_KEY, JSON.stringify(addCommand(loadHistory(), line)));
  } catch {
    /* private mode */
  }
}

const patch = (id: string, f: (t: Term) => Partial<Term>) => {
  terms.value = terms.value.map((t) => (t.id === id ? { ...t, ...f(t) } : t));
};

/** Commands the agent is running or ran lately, in every chat. */
export const agentRuns = signal<AgentRun[]>([]);
export const runningAgentRuns = () => agentRuns.value.filter((r) => r.running);

export async function refreshAgentRuns() {
  try {
    agentRuns.value = await api.agentRuns();
  } catch {
    /* not in the app */
  }
}

/** Show the panel on the Agent runs tab. */
export function showAgentRuns() {
  settingsOpen.value = false;
  termOpen.value = true;
  activeTerm.value = AGENT_TAB;
  void refreshAgentRuns();
}

let listening = false;
/** Start listening to the shells' output (once, when the workbench opens). */
export function initTerminal() {
  if (listening) return;
  listening = true;
  void onAgentRun(() => void refreshAgentRuns());
  void onBgTask(() => void refreshAgentRuns());
  void refreshAgentRuns();
  void listen<{ id: string; data: string }>("term-out", (e) => patch(e.payload.id, (t) => ({ out: appendOut(t.out, e.payload.data) })));
  void listen<{ id: string; cwd: string }>("term-cwd", (e) => patch(e.payload.id, () => ({ cwd: e.payload.cwd, waiting: false })));
  void listen<{ id: string; code: number | null }>("term-exit", (e) =>
    patch(e.payload.id, (t) => ({ running: false, code: e.payload.code, out: appendOut(t.out, `\n[the shell ended${e.payload.code != null ? ` with code ${e.payload.code}` : ""}]\n`) })),
  );
}

/** Open a new shell in the open folder and show it. */
export async function newTerminal(): Promise<string | null> {
  try {
    const o = await api.termOpen(settings.value?.workspace || undefined);
    const n = terms.value.length + 1;
    terms.value = [...terms.value, { id: o.id, title: `${o.shell} ${n}`, shell: o.shell, cwd: o.cwd, out: "", running: true, history: loadHistory() }];
    activeTerm.value = o.id;
    showTerminal();
    return o.id;
  } catch (e) {
    toast(`Terminal: ${errText(e)}`, "error");
    return null;
  }
}

export function showTerminal() {
  settingsOpen.value = false;
  termOpen.value = true;
  requestAnimationFrame(() => document.querySelector<HTMLInputElement>(".term-input input")?.focus());
}

/** Show the panel, opening a shell when there is none; hide it when it is showing. */
export async function toggleTerminal() {
  if (termOpen.value && !settingsOpen.value) {
    termOpen.value = false;
    return;
  }
  if (terms.value.some((t) => t.running)) showTerminal();
  else await newTerminal();
}

/** The shell showing now, started if needed. */
async function currentShell(): Promise<Term | null> {
  let t = terms.value.find((x) => x.id === activeTerm.value && x.running);
  if (!t) {
    const id = await newTerminal();
    t = terms.value.find((x) => x.id === id);
  }
  return t ?? null;
}

/** Type a command into a shell as if the user had: it is echoed after the prompt, then run. */
export async function sendLine(id: string, line: string) {
  const t = terms.value.find((x) => x.id === id);
  if (!t || !t.running) return;
  // an answer to a program that is still running (it may be a password) stays in this tab only
  if (!t.waiting) remember(line);
  patch(id, (x) => ({ out: appendOut(x.out, `${promptFor(x.shell, x.cwd)}${line}\n`), history: addCommand(x.history, line), waiting: true }));
  try {
    await api.termWrite(id, line);
  } catch (e) {
    patch(id, (x) => ({ out: appendOut(x.out, `[${errText(e)}]\n`) }));
  }
}

/** Run one or more lines in the current shell (a menu item, a script, a selection), opening the panel. */
export async function runInTerminal(lines: string | string[]) {
  const list = (Array.isArray(lines) ? lines : [lines]).map((l) => l.replace(/\s+$/, "")).filter((l) => l.trim() !== "");
  if (list.length === 0) return;
  const t = await currentShell();
  if (!t) return;
  showTerminal();
  lastRun.value = list.join("\n");
  for (const l of list) await sendLine(t.id, l);
}

export function runAgain() {
  if (lastRun.value) void runInTerminal(lastRun.value.split("\n"));
}

/** Run a file by its type (python for .py, node for .js, ...), or say there is no way. */
export function runFile(path: string | null) {
  if (!path) return;
  const t = terms.value.find((x) => x.id === activeTerm.value);
  const cmd = runCommand(path, t ? isPowerShell(t.shell) : navigator.userAgent.includes("Windows"));
  if (!cmd) toast("Harness does not know how to run this kind of file. Run it from the terminal.", "info");
  else void runInTerminal(cmd);
}

export function stopTerminal(id: string | null = activeTerm.value) {
  if (!id) return;
  void api.termKill(id);
}

export function closeTerminal(id: string) {
  void api.termKill(id);
  const rest = terms.value.filter((t) => t.id !== id);
  terms.value = rest;
  if (activeTerm.value === id) activeTerm.value = rest[rest.length - 1]?.id ?? null;
  if (rest.length === 0) termOpen.value = false;
}

export function clearTerminal(id: string | null = activeTerm.value) {
  if (id) patch(id, () => ({ out: "" }));
}

/* ---------- what the open folder can run (the Run menu) ---------- */

export interface Tasks {
  scripts: string[];
  cargo: boolean;
}
export const tasks = signal<Tasks>({ scripts: [], cargo: false });

/** Read the open folder's package.json scripts and look for a Cargo.toml. Quiet when there is neither. */
export async function loadTasks(ws: string | undefined) {
  if (!ws) {
    tasks.value = { scripts: [], cargo: false };
    return;
  }
  try {
    const entries = await api.fsList(ws);
    const has = (n: string) => entries.find((e) => !e.is_dir && e.name.toLowerCase() === n);
    const pkg = has("package.json");
    const scripts = pkg ? npmScripts((await api.fsOpen(pkg.path)).text) : [];
    tasks.value = { scripts, cargo: !!has("cargo.toml") };
  } catch {
    tasks.value = { scripts: [], cargo: false };
  }
}
