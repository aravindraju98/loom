import { signal, computed, effect } from "@preact/signals";
import { api, onAgentEvent, onBgTask, onEvent, onHfProgress, onLogBatch } from "./api";
import type { BgTask, HfProgress, LoadConfig, Chat, ChatSummary, EngineStatus, FileChange, LogEntry, McpServer, ModelEntry, Msg, PermPreview, PermScope, RunMode, Settings, ShellPreview, AgentEvent, Usage } from "./api";
import { sumChanges, type FileSum } from "./activity";
import { contextTooBig, loadChoices, polyRamWarning } from "./memfit";
import { isImageFile, MAX_FILE_BYTES, MAX_IMAGES, readImageFile } from "./images";
import { skillIn, withoutCommand } from "./skillCommand";
import { approvesPlan, asksForChanges, wantsPlan } from "./planIntent";
import { confirmDialog } from "./ui/Confirm";
import { loadThinking, saveThinking, type Thinking, thinkingExtra } from "./reasoningEffort";
import { customVars, zoomOf } from "./themeCustom";
import { ensureLens } from "./liquidLens";

/* ---------- logs ---------- */

const LOG_CAP = 4000;
export const logs = signal<LogEntry[]>([]);
/** errors logged while the Logs tab was not open */
export const unseenErrors = signal(0);
/** the newest of them, for the bottom bar */
export const lastError = signal<LogEntry | null>(null);
/** run to show in the Logs panel's run inspector */
export const inspectRun = signal<string | null>(null);

function addLogs(batch: LogEntry[]) {
  if (batch.length === 0) return;
  const last = logs.value.length ? logs.value[logs.value.length - 1].seq : 0;
  const fresh = batch.filter((e) => e.seq > last);
  if (fresh.length === 0) return;
  const next = logs.value.concat(fresh);
  logs.value = next.length > LOG_CAP ? next.slice(next.length - LOG_CAP) : next;
  const errors = fresh.filter((e) => e.level === "error");
  if (errors.length && !(settingsOpen.value && settingsSection.value === "logs")) {
    unseenErrors.value += errors.length;
    lastError.value = errors[errors.length - 1];
  }
}

/* ---------- notifications ---------- */

export type ToastKind = "info" | "success" | "error";
export interface ToastAction { label: string; run: () => void | Promise<void> }
export interface Toast { id: number; kind: ToastKind; text: string; action?: ToastAction }
export const toasts = signal<Toast[]>([]);
let toastSeq = 0;

export function dismissToast(id: number) {
  toasts.value = toasts.value.filter((t) => t.id !== id);
}

/** Show a short message. Errors and toasts with an action stay longer; others fade after 4 s. */
export function toast(text: string, kind: ToastKind = "info", action?: ToastAction) {
  const id = ++toastSeq;
  toasts.value = [...toasts.value.slice(-4), { id, kind, text, action }];
  if (kind !== "error") setTimeout(() => dismissToast(id), action ? 12000 : 4000);
}

export function errText(e: unknown): string {
  if (e instanceof Error) return e.message;
  return typeof e === "string" ? e : JSON.stringify(e);
}

export const settings = signal<Settings | null>(null);
export const models = signal<ModelEntry[]>([]);
export const modelsLoading = signal(true);
export const scanError = signal("");
export const engine = signal<EngineStatus>({
  state: "idle", engine: "", model_id: "", model_name: "", port: 0, base_url: "", error: "", uptime_secs: 0,
});
export const chats = signal<ChatSummary[]>([]);
export const chat = signal<Chat>(newChat());
export const mcp = signal<McpServer[]>([]);
export const loadError = signal("");

export const runId = signal<string | null>(null);
export const live = signal({ content: "", reasoning: "" });
export const pending = signal<{ call_id: string; name: string; args: unknown; preview?: PermPreview | null } | null>(null);
/** a question the model asked with ask_user: the run waits for the answer */
export const asking = signal<{ call_id: string; question: string; options: string[] } | null>(null);
/** checkpoint id -> number of files the agent changed while answering that message */
export const touched = signal<Record<string, number>>({});
/** the restore dialog: which user message (index) to go back to */
export const restoreReq = signal<{ index: number; edit?: boolean } | null>(null);
/** text placed in the composer (e.g. when editing an earlier message) */
export const draft = signal("");
export const runError = signal("");
/** a run that paused instead of finishing: at the step limit, or after several failed steps in a row */
export const paused = signal<{ chatId: string; reason: "max_turns" | "stuck"; steps: number } | null>(null);

/** Carry on from a pause: the model picks up where it stopped (its context is still cached, so this is cheap). */
export async function continueRun() {
  const p = paused.value;
  paused.value = null;
  if (!p) return;
  await send(p.reason === "stuck" ? "Continue, but try a different approach: the last steps kept failing." : "Continue where you stopped.");
}
/** a tool call the model is currently generating (can take minutes for big files) */
export const toolProgress = signal<{ name: string; chars: number; since: number } | null>(null);
export const lastUsage = signal<Usage | null>(null);
/** a short status line for the running turn ("Retrying in 2s…", "Reading prompt…") */
export const runStatus = signal("");
/** call id of the tool being executed right now */
export const runningTool = signal<{ call_id: string; name: string; since: number } | null>(null);
export const useTools = signal(true);
export const attachments = signal<string[]>([]);
export const settingsOpen = signal(false);
export type SettingsSection = "models" | "download" | "runtimes" | "server" | "mcp" | "skills" | "appearance" | "agent" | "permissions" | "logs";
/** which page of the Settings view is shown */
export const settingsSection = signal<SettingsSection>("models");

export function openSettings(section?: SettingsSection) {
  if (section) settingsSection.value = section;
  settingsOpen.value = true;
}
/** active/finished Hugging Face downloads by job id */
export const downloads = signal<Record<string, HfProgress>>({});

export const busy = computed(() => runId.value !== null);

/** reasoning models (Qwen3, DeepSeek-R1 distills…): "auto" leaves the model's default; low/medium/high are effort levels (reasoningEffort.ts). Remembered. */
export const thinking = signal<Thinking>(loadThinking());
thinking.subscribe(saveThinking);

/**
 * How the agent works on a message.
 * agent: edits files in the workspace; commands and deletes wait for your approval, unless the
 *        "run without asking" setting is on (the default mode).
 * ask:   read-only: answers questions and explains, changes nothing.
 * plan:  read-only tools; the answer is a plan, and Build carries it out in agent mode.
 * Asking for a plan in agent mode makes a plan first (see planIntent.ts).
 */
export type AgentMode = "agent" | "ask" | "plan";
const modeChoice = signal<AgentMode | null>(null);
export const agentMode = computed<AgentMode>(() => modeChoice.value ?? "agent");
export const setAgentMode = (m: AgentMode) => (modeChoice.value = m);
const runModeChoice = signal<RunMode | null>(null);
/** Auto-run for commands: what you picked under the message box, else the setting. */
export const autoRun = computed<RunMode>(() => {
  const s = settings.value;
  return runModeChoice.value ?? (s?.run_mode || (s?.auto_approve ? "auto" : "allowlist"));
});
export const setAutoRun = (m: RunMode) => (runModeChoice.value = m);
/** Pictures attached to the message being written (data URLs). */
export const imageAttachments = signal<string[]>([]);

/** Add pictures from a file picker or the clipboard: shrunk, at most MAX_IMAGES per message. */
export async function addImages(files: File[]) {
  const imgs = files.filter(isImageFile);
  if (files.length && !imgs.length) {
    toast("Only pictures can be attached here", "info");
    return;
  }
  for (const f of imgs) {
    if (imageAttachments.value.length >= MAX_IMAGES) {
      toast(`At most ${MAX_IMAGES} pictures per message`, "info");
      break;
    }
    if (f.size > MAX_FILE_BYTES) {
      toast(`${f.name || "That picture"} is over 25 MB`, "error");
      continue;
    }
    try {
      const url = await readImageFile(f);
      imageAttachments.value = [...imageAttachments.value, url];
    } catch (e) {
      toast(`Could not read ${f.name || "the picture"}: ${errText(e)}`, "error");
    }
  }
}

export const removeImage = (i: number) => (imageAttachments.value = imageAttachments.value.filter((_, j) => j !== i));

export const NO_VISION = "The loaded model can't read pictures. Load one with an image projector, or turn Vision on in its load options.";

/** The chat whose last answer is a plan waiting for approval. */
export const planReady = signal<string | null>(null);
/** Ask the editor to open this file (the plan document the model just saved). */
export const planOpenRequest = signal<string | null>(null);
/** Set by the editor: save the open plan file if it has unsaved edits (so the model reads the edited version). */
export const planSaveHook: { fn: ((path: string) => Promise<boolean>) | null } = { fn: null };
let runMode: AgentMode = "agent";

export interface PendingPlan { callId: string; title: string; path: string; rel: string }

/**
 * The plan waiting for approval: the latest submitted plan, until it is approved. In Plan mode it stays while you talk
 * about it (questions, edits to the document), so Build remains; elsewhere any message from you moves on from it.
 */
export const pendingPlan = computed<PendingPlan | null>(() => {
  const ms = chat.value.messages;
  const planning = agentMode.value === "plan";
  for (let i = ms.length - 1; i >= 0; i--) {
    const m = ms[i];
    if (m.role === "user") {
      if (!planning || m.ui?.approval) return null;
      continue;
    }
    const d = m.role === "tool" ? m.ui?.plan_doc : undefined;
    if (d) return d.state ? null : { callId: m.tool_call_id ?? "", title: d.title, path: d.path, rel: d.rel };
  }
  return null;
});
/** sidebar search */
export const chatFilter = signal("");

/** latest checklist from update_plan in this chat */
export const currentPlan = computed(() => {
  const ms = chat.value.messages;
  for (let i = ms.length - 1; i >= 0; i--) {
    const p = ms[i].ui?.plan;
    if (p) return p;
    if (ms[i].role === "user" && !ms[i].ui?.nudge) return null; // plans belong to the latest request only
  }
  return null;
});

/** prompt tokens of the latest turn vs the context window, for the meter */
export const contextUse = computed(() => {
  let used = lastUsage.value?.prompt_tokens ?? 0;
  let ctx = lastUsage.value?.ctx || 0;
  if (!used) {
    const ms = chat.value.messages;
    for (let i = ms.length - 1; i >= 0; i--) {
      const u = ms[i].ui;
      if (u?.prompt_tokens) {
        used = u.prompt_tokens + (u.tokens ?? 0);
        ctx = u.ctx || 0; // the window that turn ran in (saved with it)
        break;
      }
    }
  }
  // not said by the turn: the window of the model loaded now. With no model loaded the size is unknown, and the meter
  // shows nothing rather than compare with a setting the chat may not have run with (a per-model context, PolyStrata)
  if (!ctx && engine.value.state === "ready") ctx = engine.value.ctx || (engine.value.engine !== "openai" ? settings.value?.ctx || 0 : 0);
  return ctx > 0 && used > 0 ? { used, ctx, pct: Math.min(100, Math.round((used / ctx) * 100)) } : null;
});

export async function renameChat(id: string, title: string, folder?: string) {
  const t = title.trim() || "Untitled";
  try {
    if (chat.value.id === id) {
      chat.value = { ...chat.value, title: t };
      await persist();
    } else {
      await api.chatRename(id, t, folder);
      await refreshChats();
    }
  } catch (e) {
    toast(`Rename failed: ${errText(e)}`, "error");
  }
}

/** The argument that says what a tool call did (its command, file, pattern…), on one short line. */
export function mainArg(argsJson: string): string {
  let a: Record<string, unknown>;
  try {
    a = JSON.parse(argsJson || "{}");
  } catch {
    return "";
  }
  if (!a || typeof a !== "object") return "";
  const v = ["command", "path", "pattern", "query", "url", "name", "id", "from", "action"].map((k) => a[k]).find((x) => typeof x === "string" && x.trim());
  if (typeof v !== "string") return "";
  const one = v.replace(/\s+/g, " ").trim();
  const bg = a.background === true ? " (background)" : "";
  return (one.length > 120 ? one.slice(0, 117) + "…" : one) + bg;
}

/** The conversation as Markdown: prompts, answers, and one line per tool call (what it did, and why it failed). */
export function chatMarkdown(c: Chat): string {
  const out: string[] = [`# ${c.title}`, ""];
  for (const m of c.messages) {
    if (m.role === "user" && m.ui?.notice) {
      const first = (m.content ?? "").split("\n").filter((l) => l.trim())[m.ui.notice === "bg" ? 1 : 0] ?? "";
      out.push(`> _App note: ${first.replace(/^\[|\]$/g, "")}_`, "");
    } else if (m.role === "user") {
      out.push("## You", "", stripAttachments(m.content ?? ""), "");
      const n = m.ui?.images?.length ?? 0;
      if (n) out.push(`_(${n} picture${n > 1 ? "s" : ""} attached)_`, "");
    }
    else if (m.role === "assistant") {
      if (m.content) out.push("## Assistant", "", m.content, "");
      for (const tc of m.tool_calls ?? []) {
        const res = c.messages.find((x) => x.role === "tool" && x.tool_call_id === tc.id);
        const ch = res?.ui?.change;
        const arg = ch ? "" : mainArg(tc.function.arguments);
        const why = res?.ui?.ok === false ? (res.content ?? "").split("\n")[0].slice(0, 140) : "";
        out.push(`> \`${tc.function.name}\`${ch ? ` ${ch.path} (+${ch.added ?? 0} −${ch.removed ?? 0})` : arg ? ` ${arg.replace(/`/g, "'")}` : ""}${res?.ui?.ok === false ? ` — failed${why ? `: ${why}` : ""}` : ""}`, "");
      }
    }
  }
  return out.join("\n");
}

/** Ask the model again for the last request (conversation only; files are left as they are). */
export async function regenerate() {
  if (busy.value) return;
  const ms = chat.value.messages;
  let idx = -1;
  // the last request: not a note the app added (instructions changed, a background command ended)
  for (let i = ms.length - 1; i >= 0; i--) if (ms[i].role === "user" && !ms[i].ui?.notice) { idx = i; break; }
  if (idx < 0) return;
  const text = stripAttachments(ms[idx].content ?? "");
  const atts = ms[idx].ui?.attachments ?? [];
  const imgs = ms[idx].ui?.images ?? [];
  if (imgs.length && engine.value.vision === false) {
    toast(NO_VISION, "error");
    return;
  }
  chat.value = {
    ...chat.value,
    messages: ms.slice(0, idx),
    branches: [...(chat.value.branches ?? []), { at: idx, created: Date.now(), messages: ms.slice(idx) }],
  };
  attachments.value = atts;
  imageAttachments.value = imgs;
  await send(text);
}

function uid(): string {
  return crypto.randomUUID().replace(/-/g, "");
}

export function newChat(): Chat {
  return { id: uid(), title: "New chat", updated: Date.now(), messages: [] };
}

export async function refreshSettings() {
  settings.value = await api.settingsGet();
}

/** Fields of `next` that differ from `base` (shallow; arrays/objects compared by JSON). */
export function changedFields(base: Settings, next: Settings): Partial<Settings> {
  const out: Partial<Settings> = {};
  for (const k of Object.keys(next) as (keyof Settings)[]) {
    if (JSON.stringify(base[k]) !== JSON.stringify(next[k])) (out as Record<string, unknown>)[k] = next[k];
  }
  return out;
}

/**
 * Save only the given fields. The backend merges them into what is on disk, so two panels
 * saving different fields never overwrite each other. Returns false (and shows why) on failure.
 */
export async function saveSettings(patch: Partial<Settings>): Promise<boolean> {
  if (Object.keys(patch).length === 0) return true;
  try {
    settings.value = await api.settingsPatch(patch);
    return true;
  } catch (e) {
    toast(`Could not save settings: ${errText(e)}`, "error");
    return false;
  }
}

export async function refreshModels() {
  modelsLoading.value = true;
  scanError.value = "";
  try {
    models.value = await api.modelsScan();
  } catch (e) {
    scanError.value = String(e);
  } finally {
    modelsLoading.value = false;
  }
}

export async function refreshEngine() {
  engine.value = await api.engineStatus();
}

/**
 * This chat's prompt cache on disk: "follow" (what Settings → Server says), "on" or "off". It is kept with the chat.
 * Turning it off deletes what was saved of this chat, so nothing of it stays on disk.
 */
export async function setChatKvCache(mode: "follow" | "on" | "off") {
  const next = mode === "follow" ? undefined : mode;
  chat.value = { ...chat.value, kv_cache: next };
  if (chat.value.messages.length) await persist();
  if (mode === "off") {
    try {
      await api.kvChatClear(chat.value.id);
    } catch {
      /* nothing was saved */
    }
  }
}

/** Show the chats of every folder in the chat list, not only the open folder's. */
export const showAllChats = signal(false);

export async function refreshChats() {
  chats.value = await api.chatList(showAllChats.value);
}

/** Same folder, whatever the case and trailing separator (Windows paths). */
export function sameFolder(a: string, b: string): boolean {
  const n = (s: string) => s.trim().replace(/[\\/]+$/, "").replace(/\//g, "\\").toLowerCase();
  return n(a) === n(b);
}

/**
 * The folder the open chat belongs to, when it is not the open folder: the agent would work on the wrong files, so the
 * chat can be read here but not continued. Null for a chat of this folder, or of none yet.
 */
export const chatElsewhere = computed(() => {
  const w = chat.value.workspace ?? "";
  return w && !sameFolder(w, settings.value?.workspace ?? "") ? w : null;
});

export async function refreshMcp() {
  mcp.value = await api.mcpStatus();
}

/** Load a model. Without `cfg`, the options remembered for it (or the global settings) are used. */
export async function loadModel(id: string, eng?: string, cfg?: LoadConfig) {
  loadError.value = "";
  const m = models.value.find((x) => x.id === id);
  if (m) {
    const engineName = eng ?? m.engine;
    const poly = engineName === "polystrata";
    const s = settings.value;
    const used = cfg ?? s?.model_configs?.[id];
    const mem = await api.memInfo().catch(() => null);
    // a context that doesn't fit can take the whole PC down with it: ask first (every way of loading comes here)
    const { ctx, typeK, typeV } = s ? loadChoices(m, engineName, used ?? {}, s) : { ctx: 0, typeK: "", typeV: "" };
    const big = contextTooBig(engineName, m.size_bytes, m.kv, ctx, typeK, typeV, mem);
    if (big) {
      const gb = (n: number) => `${(n / 2 ** 30).toFixed(1)} GB`;
      const ok = await confirmDialog({
        title: "This context won't fit in memory",
        body: `${m.name} with a context of ${ctx.toLocaleString()} tokens needs about ${gb(big.need)} of ${poly ? "VRAM" : "memory"}, but ${gb(big.free)} is free. `
          + (big.maxCtx ? `The largest context that should fit is about ${big.maxCtx.toLocaleString()}. ` : "No context size fits: close other apps or pick a smaller model. ")
          + "Loading it anyway can freeze or crash the PC.",
        confirm: "Load anyway",
        danger: true,
      });
      if (!ok) return;
    }
    // PolyStrata keeps the experts that don't fit in VRAM in RAM; short of RAM, it reads them from the disk
    const warn = poly ? polyRamWarning(m.size_bytes, null, mem) : null;
    if (warn) toast(warn, "info");
  }
  try {
    await api.engineLoad(id, eng, cfg);
  } catch (e) {
    loadError.value = String(e);
    // the Models panel shows it too, but a load can start from the chat, a menu or the command list
    if (loadError.value !== "load cancelled") toast(`The model was not loaded: ${loadError.value}`, "error");
  } finally {
    await refreshEngine();
  }
}

export async function unloadModel() {
  try {
    await api.engineUnload();
  } catch (e) {
    toast(`Could not unload the model: ${errText(e)}`, "error");
  }
  await refreshEngine();
}

export async function openChat(id: string, folder?: string) {
  if (busy.value) return;
  try {
    chat.value = await api.chatLoad(id, folder);
    runError.value = "";
    void refreshTouched();
  } catch (e) {
    toast(errText(e), "error");
  }
}

function checkpointIds(from = 0): string[] {
  return chat.value.messages
    .slice(from)
    .filter((m) => m.role === "user" && m.ui?.checkpoint_id)
    .map((m) => m.ui!.checkpoint_id!);
}

export async function refreshTouched() {
  const ids = checkpointIds();
  if (ids.length === 0) {
    touched.value = {};
    return;
  }
  try {
    touched.value = await api.checkpointTouched(chat.value.id, ids);
  } catch {
    touched.value = {};
  }
}

/** Files the agent changed from user message `index` onward, and what restoring them would do. */
export async function restorePlan(index: number) {
  const ids = checkpointIds(index);
  return ids.length ? api.checkpointPlan(chat.value.id, ids) : [];
}

/**
 * Go back to just before user message `index`: put files back (optional), and/or drop that
 * message and everything after it from the conversation (kept as a branch, not deleted).
 */
export async function restoreTo(index: number, opts: { files: boolean; conversation: boolean; force: boolean }) {
  if (busy.value) return;
  const c = chat.value;
  const target = c.messages[index];
  if (!target || target.role !== "user") return;
  const ids = checkpointIds(index);
  let undoId = "";
  if (opts.files && ids.length) {
    try {
      const r = await api.checkpointRestore(c.id, ids, opts.force);
      undoId = r.undo_id;
    } catch (e) {
      toast(`Restore failed: ${errText(e)}`, "error");
      return;
    }
  }
  const prevMessages = c.messages;
  if (opts.conversation) {
    const tail = c.messages.slice(index);
    chat.value = {
      ...c,
      messages: c.messages.slice(0, index),
      branches: [...(c.branches ?? []), { at: index, created: Date.now(), messages: tail }],
      updated: Date.now(),
    };
    draft.value = stripAttachments(target.content ?? "");
    imageAttachments.value = target.ui?.images ?? [];
    runError.value = "";
    await persist();
  }
  await refreshTouched();
  const what = opts.files && opts.conversation ? "Files and conversation restored" : opts.files ? "Files restored" : "Conversation restored";
  toast(what, "success", {
    label: "Undo",
    run: async () => {
      try {
        if (undoId) await api.checkpointUndo(c.id, undoId);
        if (opts.conversation) {
          const branches = (chat.value.branches ?? []).slice(0, -1);
          chat.value = { ...chat.value, messages: prevMessages, branches, updated: Date.now() };
          draft.value = "";
          await persist();
        }
        await refreshTouched();
        toast("Restore undone", "info");
      } catch (e) {
        toast(`Undo failed: ${errText(e)}`, "error");
      }
    },
  });
}

/** attached files are inlined before the user's text; keep only what they typed */
export function stripAttachments(s: string): string {
  const i = s.lastIndexOf("\n```\n\n");
  return s.startsWith("File: ") && i >= 0 ? s.slice(i + 6) : s;
}

/** user message indices → checkpoint ids from `index` on (for diffs and reverts of agent changes) */
export function checkpointIdsFrom(index = 0): string[] {
  return chat.value.messages
    .slice(index)
    .filter((m) => m.role === "user" && m.ui?.checkpoint_id)
    .map((m) => m.ui!.checkpoint_id!);
}

/** Files the agent changed in this chat: absolute path → last change kind. */
export const agentTouched = computed(() => {
  const ws = (settings.value?.workspace ?? "").replace(/[\\/]+$/, "");
  const out = new Map<string, FileChange["kind"]>();
  for (const m of chat.value.messages) {
    const c = m.role === "tool" ? m.ui?.change : undefined;
    if (!c || m.ui?.ok === false) continue;
    for (const rel of c.kind === "move" ? c.path.split(" → ") : [c.path]) {
      const abs = /^[a-zA-Z]:[\\/]/.test(rel) ? rel : `${ws}\\${rel.replace(/\//g, "\\")}`;
      out.set(abs.toLowerCase(), c.kind);
    }
  }
  return out;
});

export function startNewChat() {
  if (busy.value) return;
  chat.value = newChat();
  attachments.value = [];
  runError.value = "";
  touched.value = {};
}

export async function removeChat(id: string, folder?: string) {
  try {
    await api.chatDelete(id, folder);
  } catch (e) {
    toast(errText(e), "error");
    return;
  }
  if (chat.value.id === id) chat.value = newChat();
  await refreshChats();
}

async function persist() {
  let c = chat.value;
  if (c.messages.length === 0) return;
  // a chat belongs to the folder it was started in: its store, and the only place it can be continued
  if (!c.workspace && settings.value?.workspace) {
    c = { ...c, workspace: settings.value.workspace.replace(/[\\/]+$/, "") };
    chat.value = c;
  }
  try {
    await api.chatSave(c.id, c);
    await refreshChats();
  } catch (e) {
    toast(`Chat not saved: ${errText(e)}`, "error");
  }
}

function pushMsg(m: Msg) {
  chat.value = { ...chat.value, messages: [...chat.value.messages, m], updated: Date.now() };
}

/** The skill picked with "/name" at the start of the message, when it can be used here. */
async function pickedSkill(text: string): Promise<string | null> {
  const ws = settings.value?.workspace;
  if (!text.trimStart().startsWith("/") || !ws || !useTools.value) return null;
  try {
    return skillIn(text, (await api.skillsList(ws)).filter((s) => s.enabled).map((s) => s.name));
  } catch {
    return null;
  }
}

/**
 * A message that starts with a skill needs tools and an open folder: the model loads the skill with a tool.
 * Says what is missing and returns false when the message should stay unsent.
 */
export async function guardSkill(text: string): Promise<boolean> {
  const ws = settings.value?.workspace;
  if (!text.trimStart().startsWith("/") || (ws && useTools.value)) return true;
  const all = await api.skillsList(ws ?? "").catch(() => []);
  const name = skillIn(text, all.filter((s) => s.enabled).map((s) => s.name));
  if (!name) return true;
  toast(ws ? `Turn on Tools (the wrench) to use the skill ${name}.` : `Open a folder in the Files tab to use the skill ${name}.`, "error");
  return false;
}

/** `ui` adds display hints to the message (e.g. that it approves a plan); the model sees only the text. */
export async function send(text: string, ui?: Msg["ui"]) {
  const s = settings.value;
  const imgs = imageAttachments.value;
  if (!s || busy.value || (!text.trim() && !imgs.length)) return;
  if (chatElsewhere.value) {
    toast(`This chat belongs to ${chatElsewhere.value}: open that folder to continue it.`, "info");
    return;
  }
  if (imgs.length && engine.value.vision === false) {
    toast(NO_VISION, "error");
    return;
  }
  const skill = await pickedSkill(text);
  let body = text.trim();
  const atts = attachments.value;
  if (atts.length) {
    const parts: string[] = [];
    for (const p of atts) {
      try {
        const pv = await api.fsRead(p);
        if (pv.binary) toast(`Skipped ${p}: binary file`, "info");
        else parts.push(`File: ${p}\n\`\`\`\n${pv.text}${pv.truncated ? "\n...[truncated]" : ""}\n\`\`\``);
      } catch (e) {
        toast(`Could not attach ${p}: ${errText(e)}`, "error");
      }
    }
    if (parts.length) body = parts.join("\n\n") + "\n\n" + body;
  }
  // a plan is waiting: "build it" is the Build button; anything else is about the plan (see startRun)
  const waiting = pendingPlan.value;
  if (waiting && !ui?.approval && !ui?.nudge && !skill && !atts.length && !imgs.length && approvesPlan(text)) {
    await approvePlanDoc();
    return;
  }
  const first = chat.value.messages.length === 0;
  const checkpoint_id = uid();
  paused.value = null;
  pushMsg({ role: "user", content: body, ui: { ...ui, checkpoint_id, ...(skill ? { skill } : {}), ...(atts.length ? { attachments: atts } : {}), ...(imgs.length ? { images: imgs } : {}) } });
  if (first) chat.value = { ...chat.value, title: text.trim().slice(0, 48) || "Picture" };
  attachments.value = [];
  imageAttachments.value = [];
  await persist();
  await startRun(text, checkpoint_id, true, !!waiting && !ui?.approval && !ui?.nudge);
}

/**
 * Ask mode cannot change files. When the message asks for a change (or to build the plan), ask the user to switch.
 * Returns false when the message should stay unsent (the user kept Ask mode); the caller keeps the text in the box.
 */
export async function guardAskMode(text: string): Promise<boolean> {
  if (agentMode.value !== "ask" || !asksForChanges(withoutCommand(text))) return true;
  const ok = await confirmDialog({
    title: "Switch to Agent mode?",
    body: "Ask mode only reads and explains; it can't change files or run commands. Switch to Agent mode to make this change?",
    confirm: "Switch to Agent",
  });
  if (ok) setAgentMode("agent");
  return ok;
}

/**
 * Start a run on the chat as it is (its last message is the one to answer).
 * A plan request, or any message sent while a plan waits for approval (`revise`), runs in Plan mode; the
 * mode switch shows it. Build (approvePlanDoc) is what returns to Agent mode with auto-run.
 */
async function startRun(text: string, checkpoint_id: string, detectPlan = true, revise = false) {
  const s = settings.value;
  if (!s) return;
  const id = uid();
  runId.value = id;
  live.value = { content: "", reasoning: "" };
  runError.value = "";
  pending.value = null;
  asking.value = null;
  planReady.value = null;
  // asking for a plan makes a plan, whichever mode is selected (Ask included); Build leaves Plan mode
  if (revise || (detectPlan && wantsPlan(withoutCommand(text)))) setAgentMode("plan");
  runMode = agentMode.value;
  runStatus.value = runMode === "plan" ? "Planning…" : "Reading prompt…";
  const commands = autoRun.value;
  try {
    await api.agentRun({
      run_id: id,
      chat_id: chat.value.id,
      messages: chat.value.messages,
      workspace: s.workspace,
      system_prompt: s.system_prompt,
      temperature: s.temperature,
      max_turns: s.max_turns,
      auto_approve: runMode === "agent" && commands === "auto",
      run_mode: commands,
      kv_cache: chat.value.kv_cache,
      mode: runMode === "agent" ? undefined : runMode,
      use_tools: useTools.value,
      checkpoint_id,
      // the template switch and effort fields the engine in use reads (reasoningEffort.ts)
      extra: thinkingExtra(thinking.value, engine.value.engine),
    });
  } catch (e) {
    runError.value = errText(e);
    runId.value = null;
    runStatus.value = "";
  }
}

/* ---------- background commands ---------- */

/** The current chat's background commands (run_shell with background=true). */
export const bgTasks = signal<BgTask[]>([]);

export async function refreshBg() {
  const id = chat.value.id;
  try {
    bgTasks.value = id ? await api.bgList(id) : [];
  } catch {
    bgTasks.value = [];
  }
}

/**
 * Results of background commands that ended while nothing ran in this chat (a run going on reads them itself): they
 * go into the chat, and the model gets a turn to act on them when that is on (Settings → Agent) and a model is ready.
 */
export async function takeBgNotes() {
  const c = chat.value;
  if (!c.id || busy.value) return;
  let notes: Msg[] = [];
  try {
    notes = await api.bgTake(c.id);
  } catch {
    return;
  }
  if (!notes.length || chat.value.id !== c.id) return;
  const auto = settings.value?.bg_autorun !== false && engine.value.state === "ready" && !busy.value;
  const last = notes[notes.length - 1];
  for (const n of auto ? notes.slice(0, -1) : notes) pushMsg(n);
  if (!auto) {
    await persist();
    toast("A background command finished. Its result is in the chat.", "info");
    return;
  }
  const checkpoint_id = uid();
  pushMsg({ ...last, ui: { ...last.ui, checkpoint_id } });
  await persist();
  await startRun(last.content ?? "", checkpoint_id, false);
}

export async function stopBg(id: string) {
  try {
    await api.bgStop(id);
  } catch (e) {
    toast(errText(e), "error");
  }
  await refreshBg();
}

// another chat: its own background commands
const chatIdNow = computed(() => chat.value.id);
effect(() => {
  void chatIdNow.value;
  void refreshBg().then(takeBgNotes);
});

/**
 * Steer the running model: the note is read before its next step, without stopping the run. If the run has
 * just ended, the note is sent as a normal message instead.
 */
export async function nudge(text: string): Promise<boolean> {
  const t = text.trim();
  const id = runId.value;
  if (!t) return false;
  if (!id) {
    await send(t);
    return true;
  }
  try {
    await api.agentNudge(id, t, await pickedSkill(t));
    toast("Noted. The model reads it before its next step.", "info");
    return true;
  } catch (e) {
    toast(`Could not send the note: ${errText(e)}`, "error");
    return false;
  }
}

/** Files the agent changed while answering the latest request (nudges belong to it), newest change last. */
export type RunChange = FileSum;
export const lastRunChanges = computed((): { index: number; files: RunChange[] } => {
  const ms = chat.value.messages;
  let index = -1;
  for (let i = ms.length - 1; i >= 0; i--) if (ms[i].role === "user" && !ms[i].ui?.nudge) { index = i; break; }
  return { index, files: sumChanges(ms.slice(index + 1)) };
});

/* ---------- telling you when a run needs you ---------- */

/** A Windows notification and a taskbar flash, only when you are not looking at the app. */
export async function notifyUser(title: string, body: string) {
  if (document.hasFocus() && document.visibilityState === "visible") return;
  if (settings.value?.notify === false) return;
  try {
    const { getCurrentWindow, UserAttentionType } = await import("@tauri-apps/api/window");
    await getCurrentWindow().requestUserAttention(UserAttentionType.Informational);
  } catch {
    /* browser preview */
  }
  try {
    const n = await import("@tauri-apps/plugin-notification");
    let ok = await n.isPermissionGranted();
    if (!ok) ok = (await n.requestPermission()) === "granted";
    if (ok) n.sendNotification({ title, body });
  } catch {
    /* browser preview, or notifications are off in Windows */
  }
}

/** Build: carry the plan out in agent mode with everything inside the workspace running without prompts. */
function buildMode() {
  setAgentMode("agent");
  setAutoRun("auto");
}

export async function approvePlan() {
  planReady.value = null;
  buildMode();
  await send("The plan is approved. Build it.", { approval: { mode: "build" } });
}

/** Build the plan in the editor. The plan file is saved first (the model reads it, edits included), and the message names it. */
export async function approvePlanDoc() {
  const d = pendingPlan.value;
  if (!d || busy.value) return;
  if (engine.value.state !== "ready") {
    toast("Load a model first.", "error");
    return;
  }
  if (planSaveHook.fn && !(await planSaveHook.fn(d.path))) {
    toast("The plan has unsaved changes that could not be saved. Save it (Ctrl+S) and try again.", "error");
    return;
  }
  chat.value = {
    ...chat.value,
    messages: chat.value.messages.map((m) =>
      m.role === "tool" && m.tool_call_id === d.callId && m.ui?.plan_doc ? { ...m, ui: { ...m.ui, plan_doc: { ...m.ui.plan_doc, state: "build" } } } : m,
    ),
  };
  planReady.value = null;
  buildMode();
  await send(`The plan is approved: ${d.rel}. Read the plan file first (I may have edited it), then build it.`, {
    approval: { mode: "build", title: d.title, path: d.path, rel: d.rel },
  });
}

export async function stop() {
  if (runId.value) await api.agentCancel(runId.value);
}

/** Answer the model's question (an option, or your own words). */
export async function answerAsk(text: string) {
  const a = asking.value;
  const answer = text.trim();
  if (!a || !answer) return;
  asking.value = null;
  try {
    await api.askReply(a.call_id, answer);
  } catch (e) {
    toast(errText(e), "error");
  }
}

export async function answerPermission(allow: boolean, scope: PermScope = "once") {
  const p = pending.value;
  if (!p) return;
  pending.value = null;
  const prefix = p.preview && p.preview.kind === "shell" ? p.preview.prefix : undefined;
  try {
    await api.permissionReply(p.call_id, chat.value.id, p.name, allow, scope, settings.value?.workspace ?? "", prefix);
    if (allow && (scope === "workspace" || scope === "prefix")) {
      await refreshSettings();
      toast(scope === "prefix" ? `"${prefix?.split("\n").join(", ")}" commands will run without asking. Change this in Settings.` : `${p.name} is now trusted in this workspace. Change this in Settings.`, "info");
    }
  } catch (e) {
    toast(errText(e), "error");
  }
}

/** Turn backend error strings into something a person can act on. */
export function friendlyError(msg: string): string {
  if (msg.startsWith("context_overflow:")) return msg.slice("context_overflow:".length).trim();
  if (/could not reach the engine/i.test(msg)) return "The model server is not responding. Check the Models tab; it may have crashed or still be loading.";
  return msg;
}

let usageForTurn: Usage | null = null;

/** One event of a running agent (exported for the tests). */
export function onAgent(e: AgentEvent) {
  if (e.run_id !== runId.value) return;
  switch (e.type) {
    case "delta":
      runStatus.value = "";
      live.value =
        e.kind === "content"
          ? { ...live.value, content: live.value.content + e.text }
          : { ...live.value, reasoning: live.value.reasoning + e.text };
      break;
    case "first_token":
      runStatus.value = "";
      break;
    case "tool_progress": {
      runStatus.value = "";
      const prev = toolProgress.value;
      toolProgress.value = { name: e.name, chars: e.chars, since: prev && prev.name === e.name ? prev.since : Date.now() };
      break;
    }
    case "retry":
      runStatus.value = `Engine busy or unreachable. Retrying in ${Math.round(e.wait_ms / 1000)}s (${e.attempt}/${e.max})…`;
      break;
    case "notice":
      toast(e.text, "info");
      break;
    case "message": {
      toolProgress.value = null;
      const m = e.message;
      if (m.role === "tool" && m.ui?.plan_doc?.path) planOpenRequest.value = m.ui.plan_doc.path;
      if (m.role === "assistant" && usageForTurn) {
        const u = usageForTurn;
        m.ui = {
          ...(m.ui ?? {}),
          tok_s: u.tok_s,
          tokens: u.tokens,
          prompt_tokens: u.prompt_tokens ?? undefined,
          cache_n: u.cache_n ?? undefined,
          prompt_ms: u.prompt_ms ?? undefined,
          ctx: u.ctx || undefined,
        };
        usageForTurn = null;
      }
      if (m.role === "tool") runningTool.value = null;
      pushMsg(m);
      live.value = { content: "", reasoning: "" };
      if (m.role === "tool") runStatus.value = "Reading tool result…";
      break;
    }
    case "usage": {
      const u: Usage = { tokens: e.tokens, tok_s: e.tok_s, prompt_tokens: e.prompt_tokens, prompt_n: e.prompt_n, prompt_ms: e.prompt_ms, cache_n: e.cache_n, ctx: e.ctx };
      lastUsage.value = u;
      usageForTurn = u;
      break;
    }
    case "tool_start":
      runStatus.value = "";
      runningTool.value = { call_id: e.call_id, name: e.name, since: Date.now() };
      break;
    case "permission":
      pending.value = { call_id: e.call_id, name: e.name, args: e.args, preview: e.preview };
      void notifyUser("Harness needs your approval", `${e.name}: ${chat.value.title || "chat"}`);
      break;
    case "ask":
      asking.value = { call_id: e.call_id, question: e.question, options: e.options ?? [] };
      void notifyUser("Harness has a question", `${chat.value.title || "chat"}: ${e.question.slice(0, 100)}`);
      break;
    case "pruned": {
      const ids = new Set(e.call_ids);
      chat.value = {
        ...chat.value,
        messages: chat.value.messages.map((m) =>
          m.role === "tool" && m.tool_call_id && ids.has(m.tool_call_id) ? { ...m, ui: { ...(m.ui ?? {}), elided: true } } : m,
        ),
      };
      break;
    }
    case "summarized": {
      // the backend inserted the summary before its last `keep_tail` messages; mirror that
      const ms = chat.value.messages;
      const at = Math.max(0, ms.length - e.keep_tail);
      chat.value = { ...chat.value, messages: [...ms.slice(0, at), e.message, ...ms.slice(at)] };
      break;
    }
    case "tool_result":
      if (pending.value?.call_id === e.call_id) pending.value = null;
      if (asking.value?.call_id === e.call_id) asking.value = null;
      break;
    case "error":
      runError.value = friendlyError(e.message);
      void notifyUser("Harness: the run failed", runError.value.slice(0, 160));
      finish();
      break;
    case "done":
      if (e.reason !== "cancelled") {
        const n = lastRunChanges.value.files.length;
        void notifyUser(
          e.reason === "plan" ? "Harness: plan ready" : "Harness: done",
          `${chat.value.title || "Chat"}${n ? ` · ${n} file${n === 1 ? "" : "s"} changed` : ""}`,
        );
      }
      // answered in text instead of submitting a plan
      if (runMode === "plan" && e.reason === "done") planReady.value = chat.value.id;
      if (e.reason === "max_turns" || e.reason === "stuck") paused.value = { chatId: chat.value.id, reason: e.reason, steps: settings.value?.max_turns ?? 0 };
      else if (e.reason === "length") runError.value = "The reply hit the output length limit and was cut off.";
      finish();
      break;
  }
}

function finish() {
  runId.value = null;
  toolProgress.value = null;
  runningTool.value = null;
  runStatus.value = "";
  pending.value = null;
  asking.value = null;
  usageForTurn = null;
  live.value = { content: "", reasoning: "" };
  // a background command may have ended while this run was finishing
  void persist().then(refreshTouched).then(refreshBg).then(takeBgNotes);
}

/* ---------- theme ---------- */

/** The palette to show: "system" follows the OS light/dark preference. Unknown values fall back to graphite. */
const THEMES = ["glass", "liquid", "graphite", "classic", "light", "dusk", "mist", "hearth", "paper"] as const;
export type ResolvedTheme = (typeof THEMES)[number];

export function resolveTheme(theme: string | undefined, prefersLight: boolean): ResolvedTheme {
  // follow Windows' light/dark setting, switching between a pair
  if (theme === "system") return prefersLight ? "light" : "graphite";
  if (theme === "system-soft-cool") return prefersLight ? "mist" : "dusk";
  if (theme === "system-soft-warm") return prefersLight ? "paper" : "hearth";
  return (THEMES as readonly string[]).includes(theme ?? "") ? (theme as ResolvedTheme) : "graphite";
}

/** The tint opacity (0 to 0.9) from the setting; 55 percent when unset. */
export function glassTint(percent: number | undefined): number {
  const p = typeof percent === "number" && Number.isFinite(percent) ? percent : 55;
  return Math.min(90, Math.max(0, Math.round(p))) / 100;
}

/** "#rrggbb" as "r, g, b" for CSS rgba(); dark grey when it doesn't parse. */
export function hexRgb(hex: string | undefined): string {
  const m = /^#?([0-9a-f]{6})$/i.exec((hex ?? "").trim());
  const n = m ? parseInt(m[1], 16) : 0x0a0b0e;
  return `${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}`;
}

/** what was last asked of Windows ("" = glass off) */
let windowGlassKey = "";

/**
 * The Dark glass theme needs a see-through window: ask Windows for the blur-behind effect, and tell the stylesheet
 * (<html data-os-glass>) whether it is really on, so it can paint its own backdrop when it is not (browser preview,
 * an older Windows).
 */
async function syncWindowGlass(root: HTMLElement, want: boolean, opts: { ownTint: boolean; color: string; strength: number }) {
  const key = want ? JSON.stringify(opts) : "";
  if (key === windowGlassKey) return;
  const wasOn = windowGlassKey !== "";
  windowGlassKey = key;
  if (!want && !wasOn) return;
  // while Windows is asked, show a plain tint rather than the stand-in wallpaper, so the look doesn't flip twice
  if (want && !wasOn && root.dataset.osGlass !== "on") root.dataset.osGlass = "pending";
  let mode: "own" | "system" | "none" = "none";
  try {
    mode = await api.windowGlass(want, opts);
  } catch (e) {
    if (want) console.warn("blur-behind effect not available:", e);
  }
  if (windowGlassKey !== key) return; // changed again meanwhile
  if (want) {
    root.dataset.osGlass = mode === "none" ? "off" : "on";
    // with its own tint the compositor already colours the glass; the page adds none on top
    root.dataset.glassTint = mode;
  } else {
    delete root.dataset.osGlass;
    delete root.dataset.glassTint;
  }
}

/** Keep <html data-theme> in step with the setting (and with the OS, for "system"). */
/** Variables set from your theme changes last time, so a removed change goes back to the theme's value. */
const customApplied = new WeakMap<HTMLElement, string[]>();

/** Put your changes to the current theme on <html> (and take off the ones you removed). Also used for live preview. */
export function applyCustomTheme(root: HTMLElement, custom: Record<string, string> | undefined) {
  const vars = customVars(custom);
  for (const k of customApplied.get(root) ?? []) if (!(k in vars)) root.style.removeProperty(k);
  for (const [k, v] of Object.entries(vars)) root.style.setProperty(k, v);
  customApplied.set(root, Object.keys(vars));
  const z = zoomOf(custom);
  if (z === 1) root.style.removeProperty("zoom");
  else root.style.setProperty("zoom", String(z));
}

/** Liquid glass's own tint: a neutral blue-grey that keeps the glass clear; only its strength is yours. */
export const LIQUID_TINT_COLOR = "#14161c";

/**
 * The glass for a theme: Windows always draws the blur (its own backdrop: on Windows 11 it ignores any tint asked of
 * it), and the page lays the tint over it, so the colour and strength always take effect. Frosted glass: your tint
 * colour and strength. Liquid glass: its own neutral tint at its own strength (liquid_tint), so a value set for
 * Frosted glass doesn't carry over.
 */
export function glassOf(theme: string, s: Partial<Settings> | null | undefined): { ownTint: boolean; color: string; strength: number } {
  if (theme === "liquid") return { ownTint: false, color: LIQUID_TINT_COLOR, strength: Math.round(glassTint(s?.liquid_tint ?? 30) * 100) };
  return { ownTint: false, color: s?.glass_color || "#0a0b0e", strength: Math.round(glassTint(s?.glass_tint) * 100) };
}

/** Background colours of the Customize list that the glass themes leave out: solid ones would end the see-through look. */
export const GLASS_SKIPS = new Set(["bg", "surface", "surface-2", "surface-3", "bar", "user-bubble", "code-bg"]);

/** Your changes for a theme, without the ones the theme doesn't take. */
export function customFor(theme: string, custom: Record<string, string> | undefined): Record<string, string> | undefined {
  if (!custom || (theme !== "glass" && theme !== "liquid")) return custom;
  return Object.fromEntries(Object.entries(custom).filter(([k]) => !GLASS_SKIPS.has(k)));
}

export function watchTheme(root: HTMLElement = document.documentElement) {
  const mq = typeof matchMedia === "function" ? matchMedia("(prefers-color-scheme: light)") : null;
  const apply = () => {
    const theme = resolveTheme(settings.value?.theme, mq?.matches ?? false);
    root.dataset.theme = theme;
    const s = settings.value;
    applyCustomTheme(root, customFor(theme, s?.theme_custom?.[theme]));
    const g = glassOf(theme, s);
    root.style.setProperty("--glass-tint", String(g.strength / 100));
    root.style.setProperty("--glass-rgb", hexRgb(g.color));
    // Liquid glass bends what is under its floating pieces near their edges (Settings → Appearance can turn it off)
    root.dataset.refract = s?.glass_refract === false ? "off" : "on";
    if (theme === "liquid" && typeof document !== "undefined" && document.body) ensureLens();
    void syncWindowGlass(root, theme === "glass" || theme === "liquid", g);
  };
  mq?.addEventListener?.("change", apply);
  return effect(apply);
}

export async function initState() {
  watchTheme();
  try {
    await refreshSettings();
  } catch (e) {
    toast(`Could not read settings: ${errText(e)}`, "error");
  }
  const results = await Promise.allSettled([refreshModels(), refreshEngine(), refreshChats(), refreshMcp()]);
  for (const r of results) if (r.status === "rejected") toast(errText(r.reason), "error");
  await onAgentEvent(onAgent);
  await onLogBatch(addLogs);
  try {
    addLogs(await api.logsTail(1500));
  } catch {
    /* older backend: no logs */
  }
  await onHfProgress((p) => {
    downloads.value = { ...downloads.value, [p.id]: p };
    if (p.state === "done") void refreshModels();
  });
  await onEvent("engine-changed", () => void refreshEngine());
  await onEvent("mcp-changed", () => void refreshMcp());
  await onBgTask((e) => {
    if (e.chat_id !== chat.value.id) return;
    void refreshBg();
    if (e.state === "done") void takeBgNotes();
  });
  // engine state changes while loading are pushed; poll as a safety net
  setInterval(() => void refreshEngine(), 5000);
}
