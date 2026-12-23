import type { ComponentChildren } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { Icon } from "./icons";
import type { IconName } from "./icons";
import { ModelPicker } from "./ModelPicker";
import { api } from "./api";
import type { FileChange, Msg, PlanStep, SavedCache } from "./api";
import { md } from "./markdown";
import { isImageFile } from "./images";
import { exploreSummary, onlyLooked, timeline } from "./timeline";
import {
  addImages, agentMode, guardAskMode, answerAsk, asking, autoRun, setAutoRun, answerPermission, approvePlan, approvePlanDoc, attachments, busy, chat, imageAttachments, NO_VISION, pendingPlan,
  planOpenRequest, removeImage, contextUse, currentPlan, draft, engine, live, pending, planReady,
  regenerate, restoreReq, runError, runStatus, runningTool, send, setAgentMode, settings, stop, stripAttachments, thinking, toast,
  toolProgress, touched, useTools, nudge, guardSkill, lastRunChanges, paused, continueRun, bgTasks, stopBg, chatElsewhere, startNewChat, loadModel,
} from "./state";
import { openWorkspace } from "./workbench/state";
import type { AgentMode } from "./state";
import type { RunMode } from "./api";
import { MentionMenu, useMention } from "./Mention";
import { SkillMenu, useSkillMenu } from "./SkillMenu";

const MODES: { id: AgentMode; label: string; icon: IconName; hint: string }[] = [
  { id: "agent", label: "Agent", icon: "infinity", hint: "Agent: edits files in the workspace (each change can be restored); commands follow auto-run." },
  { id: "ask", label: "Ask", icon: "chat", hint: "Ask: read-only. Answers questions and explains the code; nothing is changed." },
  { id: "plan", label: "Plan", icon: "checklist", hint: "Plan: read-only. Looks at the code and writes a plan you can edit, then Build." },
];

/** Agent / Ask / Plan: icons, with the name of the one in use. */
function ModeSwitch() {
  return (
    <div class="segmented mode-switch" role="radiogroup" aria-label="Agent mode">
      {MODES.map((m) => {
        const on = agentMode.value === m.id;
        return (
          <button key={m.id} role="radio" aria-checked={on} aria-label={m.label} class={on ? "on" : ""} title={m.hint} onClick={() => setAgentMode(m.id)}>
            <Icon name={m.icon} size={14} />
            <span>{m.label}</span>
          </button>
        );
      })}
    </div>
  );
}

const AUTO_RUN: { id: RunMode; label: string; short: string; icon: IconName; hint: string }[] = [
  { id: "ask", label: "Ask every time", short: "Ask first", icon: "shield", hint: "Every command waits for you." },
  { id: "allowlist", label: "Use allowlist", short: "Allowlist", icon: "shield-check", hint: "Commands on your allow list run; others wait for you." },
  { id: "auto", label: "Run everything", short: "Run all", icon: "zap", hint: "Everything inside the workspace runs. Outside it, deletes, dotfiles and dangerous commands still ask." },
];

/** An icon button that opens a small menu of choices, each with an icon and one line of help. */
function IconMenu<T extends string>({ label, items, value, onPick, hot }: {
  label: string;
  /** `short`: shown beside the icon */
  items: { id: T; label: string; short?: string; icon: IconName; hint: string }[];
  value: T;
  onPick: (v: T) => void;
  /** the choice(s) to show highlighted (the one that does the most without asking) */
  hot?: T | T[];
}) {
  const [open, setOpen] = useState(false);
  const cur = items.find((r) => r.id === value) ?? items[0];
  return (
    <div
      class="icon-menu"
      onFocusOut={(e) => {
        if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) setOpen(false);
      }}
      onKeyDown={(e) => e.key === "Escape" && setOpen(false)}
    >
      <button
        class={`icon-btn ${cur.short ? "named" : ""} ${(Array.isArray(hot) ? hot : [hot]).includes(cur.id) ? "hot" : ""}`}
        aria-label={`${label}: ${cur.label}`}
        aria-haspopup="menu"
        aria-expanded={open}
        title={`${label}: ${cur.label}. ${cur.hint}`}
        onClick={() => setOpen(!open)}
      >
        <Icon name={cur.icon} />
        {cur.short && <span class="icon-label">{cur.short}</span>}
      </button>
      {open && (
        <div class="menu-pop icon-menu-pop" role="menu" aria-label={label}>
          <div class="menu-title">{label}</div>
          {items.map((r) => (
            <button
              key={r.id}
              role="menuitemradio"
              aria-checked={r.id === cur.id}
              class={`menu-item ${r.id === cur.id ? "on" : ""}`}
              onClick={() => {
                onPick(r.id);
                setOpen(false);
              }}
            >
              <Icon name={r.icon} size={14} />
              <span class="grow">
                <b>{r.label}</b>
                <span class="hint small">{r.hint}</span>
              </span>
              {r.id === cur.id && <Icon name="check" size={13} />}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

/** Auto-run for commands in Agent mode, as in Cursor. Build switches it to Run everything. */
function AutoRunPicker() {
  return <IconMenu label="Auto-run commands" items={AUTO_RUN} value={autoRun.value} onPick={setAutoRun} hot="auto" />;
}

const THINK: { id: Thinking; label: string; icon: IconName; hint: string }[] = THINKING_LEVELS.map((l) => ({ ...l, icon: l.id === "off" ? "bulb-off" : "bulb" }));

/** Thinking for reasoning models (Qwen3 and similar): off, a low / medium / high effort, or the model's own way. */
function ThinkPicker() {
  return <IconMenu label="Thinking" items={THINK} value={thinking.value} onPick={(v) => (thinking.value = v)} hot={["low", "medium", "high", "on"]} />;
}

/** "+": what a message can take along or change now and then, so the row keeps to what matters most. */
function PlusMenu({ canSee, onPicture }: { canSee: boolean; onPicture: () => void }) {
  const [open, setOpen] = useState(false);
  const noFolder = useTools.value && !settings.value?.workspace;
  const pick = (f: () => void) => () => {
    f();
    setOpen(false);
  };
  return (
    <div
      class="icon-menu"
      onFocusOut={(e) => {
        if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) setOpen(false);
      }}
      onKeyDown={(e) => e.key === "Escape" && setOpen(false)}
    >
      <button class="icon-btn" aria-label="More" aria-haspopup="menu" aria-expanded={open} title="Pictures, tools and thinking" onClick={() => setOpen(!open)}>
        <Icon name="plus" />
        {noFolder && <i class="warn-dot" />}
      </button>
      {open && (
        <div class="menu-pop icon-menu-pop" role="menu" aria-label="More">
          <button role="menuitem" class="menu-item" disabled={!canSee} onClick={pick(onPicture)}>
            <Icon name="image" size={14} />
            <span class="grow">
              <b>Attach a picture</b>
              <span class="hint small">{canSee ? "Or paste one into the message box." : NO_VISION}</span>
            </span>
          </button>
          <button role="menuitemcheckbox" aria-checked={useTools.value} class="menu-item" onClick={pick(() => (useTools.value = !useTools.value))}>
            <Icon name="wrench" size={14} />
            <span class="grow">
              <b>Tools</b>
              <span class="hint small">{!useTools.value ? "Off: the model can only answer in text." : noFolder ? "On, for MCP only. Open a folder to work on files." : "On: files, commands and MCP."}</span>
            </span>
            {useTools.value && <Icon name="check" size={13} />}
          </button>
          {engine.value.engine !== "openai" && (
            <>
              <div class="menu-title">Thinking</div>
              {THINK.map((t) => (
                <button key={t.id} role="menuitemradio" aria-checked={thinking.value === t.id} class={`menu-item ${thinking.value === t.id ? "on" : ""}`} title={t.hint} onClick={pick(() => (thinking.value = t.id))}>
                  <Icon name={t.icon} size={14} />
                  <span class="grow">{t.label}</span>
                  {thinking.value === t.id && <Icon name="check" size={13} />}
                </button>
              ))}
            </>
          )}
        </div>
      )}
    </div>
  );
}

/** The plan the model saved: a card in the chat that opens it in the editor, where it can be edited and approved. */
function PlanDocCard({ d, callId, reasoning }: { d: NonNullable<NonNullable<Msg["ui"]>["plan_doc"]>; callId: string; reasoning?: string }) {
  const pending = pendingPlan.value?.callId === callId && !busy.value;
  const latest = [...chat.value.messages].reverse().find((m) => m.ui?.plan_doc)?.tool_call_id === callId;
  // one card per plan: the newest version of a plan file is the card; an earlier one is a line that says so
  const versions = chat.value.messages.filter((m) => m.role === "tool" && m.ui?.plan_doc?.path === d.path);
  const version = versions.findIndex((m) => m.tool_call_id === callId) + 1;
  if (version > 0 && version < versions.length) {
    return (
      <div class="plan-doc-old hint small" title={d.path}>
        <Icon name="layers" size={12} /> Plan {d.rel} · version {version}, revised below
      </div>
    );
  }
  const label =
    d.state === "build" ? (busy.value && latest ? "building…" : "built")
    : d.state === "auto" ? "approved · automatic"
    : d.state === "step" ? "approved · step by step"
    : pending ? "waiting for you" : "plan";
  return (
    <div class={`plan-doc ${pending ? "pending" : ""}`}>
      <div class="plan-doc-head">
        <Icon name="layers" size={15} />
        <span class="plan-doc-title ellipsis">{d.title}</span>
        {versions.length > 1 && <span class="hint small">version {versions.length}</span>}
        <span class={`badge ${pending ? "warn" : ""}`}>{label}</span>
      </div>
      <div class="hint small ellipsis" title={d.path}>{d.rel}</div>
      <div class="row">
        <button class="open-plan" onClick={() => (planOpenRequest.value = d.path)}>Open plan</button>
        {pending && (
          <button class="primary" onClick={() => void approvePlanDoc()} title="Carry out the plan">Build</button>
        )}
      </div>
      {pending && <div class="hint small">Edit the plan in the editor if you like (Ctrl+S saves). The model reads your version.</div>}
      {reasoning && <Reasoning text={reasoning} />}
    </div>
  );
}

/** Shown under a finished plan: approve it, or keep talking about it. */
function PlanBar() {
  if (planReady.value !== chat.value.id || busy.value) return null;
  return (
    <div class="plan-approve" role="status">
      <span class="grow">Plan ready. Nothing has been changed.</span>
      <button class="primary" onClick={() => void approvePlan()} title="Carry out the plan">Build</button>
      <button class="x" aria-label="Dismiss" title="Keep planning: send a message with changes" onClick={() => (planReady.value = null)}>×</button>
    </div>
  );
}

/** The chat has a prompt cache on disk that the loaded model cannot use: offer the settings that made it. */
function CacheBar() {
  const [saved, setSaved] = useState<SavedCache | null>(null);
  const [dismissed, setDismissed] = useState("");
  const id = chat.value.id;
  const state = engine.value.state;
  const ctx = engine.value.ctx;
  const model = engine.value.model_id;
  useEffect(() => {
    let live = true;
    setSaved(null);
    if (state === "loading") return;
    api.kvChatSaved(id).then((s) => live && setSaved(s)).catch(() => {});
    return () => {
      live = false;
    };
  }, [id, state, ctx, model]);
  if (!saved || saved.reusable || dismissed === id || busy.value) return null;
  const kv = saved.config.kv ?? saved.config.cache_type_k;
  return (
    <div class="plan-approve" role="status">
      <span class="grow">
        This chat's saved cache ({Math.round(saved.tokens / 1000)}k tokens) was made with {saved.model_name}, context {Math.round(saved.ctx / 1000)}k
        {kv ? `, KV ${kv}` : ""}. With those settings it is not read again.
      </span>
      <button class="primary" onClick={() => void loadModel(saved.model_id, saved.engine, saved.config)}>Load those settings</button>
      <button class="x" aria-label="Dismiss" title="Keep the current settings: the chat is read again" onClick={() => setDismissed(id)}>×</button>
    </div>
  );
}

export function PlanList({ steps }: { steps: PlanStep[] }) {
  return (
    <ol class="plan">
      {steps.map((s, i) => (
        <li key={i} class={`plan-${s.status}`}>
          <span class="plan-box" aria-hidden="true">{s.status === "done" ? "✓" : ""}</span>
          <span>{s.step}</span>
          <span class="sr-only">{s.status === "done" ? " (done)" : s.status === "in_progress" ? " (in progress)" : ""}</span>
        </li>
      ))}
    </ol>
  );
}

const PLAN_OPEN_KEY = "harness.planCardOpen";

/** The files the latest request changed that you have not decided on yet; null while it runs or when there are none. */
function openChanges() {
  const { index, files } = lastRunChanges.value;
  if (busy.value || index < 0) return null;
  const decided = runDecisions.value;
  const left = files.filter((f) => !decided[decisionKey(index, f.path)]);
  return left.length ? { index, left } : null;
}

function ChangeButtons({ index, left }: { index: number; left: RunChange[] }) {
  const revertAll = async () => {
    const ok = await confirmDialog({
      title: "Revert all changes from this run?",
      body: `${left.length} file${left.length === 1 ? "" : "s"} go back to how they were before your last message. Files the agent created are removed.`,
      confirm: "Revert all",
      danger: true,
    });
    if (ok) for (const f of left) await revertRunFile(index, f.path);
  };
  return (
    <>
      <button class="chip-btn" title="Keep every change and clear this list" onClick={() => left.forEach((f) => keepRunFile(index, f.path))}>Keep all</button>
      <button class="chip-btn danger-text" title="Put every file back to before your last message" onClick={() => void revertAll()}>Revert all</button>
    </>
  );
}

/** Each changed file: review it as a diff, keep it, or put it back. */
function ChangedFiles({ index, left }: { index: number; left: RunChange[] }) {
  return (
    <ul class="run-files">
      {left.map((f) => {
        const cut = Math.max(f.path.lastIndexOf("/"), f.path.lastIndexOf("\\"));
        return (
          <li key={f.path}>
            <button class="run-file link" title={`Review ${f.path} as a diff`} onClick={() => void reviewAgentChange(f.path)} disabled={f.kind === "delete"}>
              <span class="run-file-name">{f.path.slice(cut + 1)}</span>
              <span class="run-file-dir ellipsis">{cut > 0 ? f.path.slice(0, cut) : ""}</span>
            </button>
            {f.kind === "create" ? <span class="badge">new</span> : f.kind === "delete" ? <span class="badge">deleted</span> : null}
            <DiffStat added={f.added} removed={f.removed} />
            <button class="chip-btn" onClick={() => keepRunFile(index, f.path)}>Keep</button>
            <button class="chip-btn danger-text" onClick={() => void revertRunFile(index, f.path)}>Revert</button>
          </li>
        );
      })}
    </ul>
  );
}

/**
 * One line above the message box: the model's plan (the step in progress) and, once the run has finished, the files it
 * changed. Click it for every step and every file. Whether it is open is remembered.
 */
function WorkStrip() {
  const p = currentPlan.value;
  const plan = p && (busy.value || !p.every((s) => s.status === "done")) ? p : null;
  const changes = openChanges();
  const [open, setOpenState] = useState(() => localStorage.getItem(PLAN_OPEN_KEY) === "1");
  const setOpen = (v: boolean) => {
    setOpenState(v);
    localStorage.setItem(PLAN_OPEN_KEY, v ? "1" : "0");
  };
  if (!plan && !changes) return null;
  const done = plan?.filter((s) => s.status === "done").length ?? 0;
  const step = plan?.find((s) => s.status === "in_progress") ?? plan?.find((s) => s.status !== "done");
  const n = changes?.left.length ?? 0;
  return (
    <div class={`plan-card run-changes ${open ? "open" : "folded"}`}>
      <div class="run-changes-head">
        <button class="plan-head" aria-expanded={open} title={open ? "Hide the details" : plan && changes ? "Show the steps and the changed files" : plan ? "Show every step" : "Show each file"} onClick={() => setOpen(!open)}>
          <span class="plan-chev" aria-hidden="true"><Icon name="chevron" size={12} /></span>
          {plan && <span class="plan-count">Plan {done}/{plan.length}</span>}
          {plan && <span class="grow ellipsis plan-now">{!open && step ? step.step : ""}</span>}
          {changes && (
            <span class="strip-files">
              {n} file{n === 1 ? "" : "s"} changed
              <DiffStat added={changes.left.reduce((a, f) => a + f.added, 0)} removed={changes.left.reduce((a, f) => a + f.removed, 0)} />
            </span>
          )}
          {plan && !changes && <span class="plan-bar" aria-hidden="true"><i style={{ width: `${(done / plan.length) * 100}%` }} /></span>}
        </button>
        {/* with a plan beside them there is no room for these until the strip is open */}
        {changes && (open || !plan) && <ChangeButtons {...changes} />}
      </div>
      {open && plan && <PlanList steps={plan} />}
      {open && changes && <ChangedFiles {...changes} />}
    </div>
  );
}

function k(n: number) {
  return n >= 1000 ? `${(n / 1000).toFixed(n >= 10_000 ? 0 : 1)}k` : String(n);
}

function ContextMeter() {
  const c = contextUse.value;
  if (!c) return null;
  const level = c.pct >= 85 ? "bad" : c.pct >= 70 ? "warn" : "";
  return (
    <span class={`ctx-meter ${level}`} title={`Context: ${c.used.toLocaleString()} of ${c.ctx.toLocaleString()} tokens. Old tool output is trimmed automatically near the limit.`}>
      <span class="ctx-bar" aria-hidden="true"><i style={{ width: `${c.pct}%` }} /></span>
      <span class="ctx-txt">{k(c.used)} / {k(c.ctx)}</span>
    </span>
  );
}
import { Diff, DiffStat } from "./ui/Diff";
import { decisionKey, keepRunFile, reviewAgentChange, revertRunFile, runDecisions } from "./workbench/state";
import type { RunChange } from "./state";
import { confirmDialog } from "./ui/Confirm";
import { IdleOrb } from "./ui/IdleOrb";
import { ThinkingGlyph } from "./ui/ThinkingGlyph";
import { thinkingScene } from "./thinkingScene";
import { THINKING_LEVELS } from "./reasoningEffort";
import type { Thinking } from "./reasoningEffort";

function fmtMs(ms: number): string {
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
}

/** "31.2 tok/s · 412 tokens · prompt 6.1k (92% cached) in 0.4 s" */
function turnMeta(u: NonNullable<Msg["ui"]>): string {
  const parts: string[] = [];
  if (u.tok_s) parts.push(`${u.tok_s.toFixed(1)} tok/s`);
  if (u.tokens) parts.push(`${u.tokens} tokens`);
  if (u.prompt_tokens) {
    const k = u.prompt_tokens >= 1000 ? `${(u.prompt_tokens / 1000).toFixed(1)}k` : String(u.prompt_tokens);
    let p = `prompt ${k}`;
    if (u.cache_n != null && u.prompt_tokens > 0) p += ` (${Math.round((u.cache_n / u.prompt_tokens) * 100)}% cached)`;
    if (u.prompt_ms) p += ` in ${fmtMs(Math.round(u.prompt_ms))}`;
    parts.push(p);
  }
  return parts.join(" · ");
}

function pretty(args: unknown): string {
  if (typeof args === "string") {
    try {
      return JSON.stringify(JSON.parse(args), null, 2);
    } catch {
      return args;
    }
  }
  return JSON.stringify(args, null, 2);
}

/** Markdown is parsed once per distinct text, not on every render. */
function Markdown({ text }: { text: string }) {
  const html = useMemo(() => md(text), [text]);
  return <div class="md" dangerouslySetInnerHTML={{ __html: html }} />;
}

/** Throttled markdown for the streaming message: at most one parse per animation frame. */
function LiveMarkdown({ text }: { text: string }) {
  const [shown, setShown] = useState(text);
  const frame = useRef(0);
  useEffect(() => {
    if (frame.current) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = 0;
      setShown(text);
    });
  }, [text]);
  useEffect(() => () => cancelAnimationFrame(frame.current), []);
  return <Markdown text={shown} />;
}

/**
 * The model's reasoning of a finished message, folded: it is shown only when you click it.
 */
function Reasoning({ text }: { text: string }) {
  if (!text) return null;
  return (
    <details class="reasoning">
      <summary>Thinking</summary>
      <div class="reasoning-body">{text}</div>
    </details>
  );
}

/**
 * Everything the chat shows for the answer that is being written right now, as ONE block, so there is only ever one
 * status mark: the same animation at the same size, with the words for this moment ("Reading prompt…", "Thinking…",
 * "Reading tool result…", or the name of a tool call being written). When the model has reasoned, that row is also the
 * button that opens the reasoning: nothing is shown of it unless you click. The `<details>` stays the same element from
 * the first word of reasoning to the last of the answer, so a click that opened it stays open as text arrives.
 */
function LiveBlock() {
  const l = live.value;
  const tp = toolProgress.value;
  if (!busy.value) return null;
  let phase: ComponentChildren = null;
  if (tp) {
    phase = (
      <>
        <span class="tool-name">{tp.name || "tool call"}</span>
        {" "}
        <span class="run-status">writing… {tp.chars.toLocaleString()} chars</span>
      </>
    );
  } else if (!l.content && l.reasoning) phase = <span class="run-status">Thinking…</span>;
  else if (!l.content && !pending.value) phase = runStatus.value ? <span class="run-status">{runStatus.value}</span> : <span class="sr-only">Thinking</span>;
  if (!phase && !l.content && !l.reasoning) return null;
  const row = phase ? (
    <>
      <ThinkingGlyph scene={thinkingScene.value} />
      {phase}
    </>
  ) : null;
  return (
    <div class="msg assistant" aria-live={l.content ? "polite" : undefined} aria-busy="true">
      {l.reasoning ? (
        <details class="reasoning">
          <summary class={row ? "status-row" : undefined}>
            {row ?? "Thinking"}
            {row && (
              <span class="reason-chev" aria-hidden="true">
                <Icon name="chevron" size={14} />
              </span>
            )}
          </summary>
          <div class="reasoning-body">{l.reasoning}</div>
        </details>
      ) : (
        row && (
          <div class="status-row" role="status">
            {row}
          </div>
        )
      )}
      {l.content && <LiveMarkdown text={l.content} />}
    </div>
  );
}

const FILE_TOOLS = new Set(["edit_file", "edit_lines", "write_file", "move_file", "delete_file"]);

function argPath(args: string): string {
  try {
    const a = JSON.parse(args) as Record<string, unknown>;
    return String(a.path ?? a.from ?? a.command ?? a.pattern ?? "");
  } catch {
    return "";
  }
}

function ChangeView({ c }: { c: FileChange }) {
  return c.diff ? <Diff diff={c.diff} /> : <div class="hint">{c.kind === "delete" ? "File deleted." : c.kind === "move" ? `Moved ${c.path}` : "No diff."}</div>;
}

function ToolCard({ name, args, result, callId, reasoning }: { name: string; args: string; result?: Msg; callId: string; reasoning?: string }) {
  const waiting = pending.value?.call_id === callId;
  const running = busy.value && !result && !waiting;
  const cancelled = result?.ui?.cancelled;
  const change = result?.ui?.change;
  const status = waiting
    ? "awaiting approval"
    : running
      ? runningTool.value?.call_id === callId ? "running…" : "queued"
      : !result
        ? "not run"
        : cancelled
          ? "cancelled"
          : `${result.ui?.ok === false ? "failed" : "done"}${result.ui?.ms != null ? ` · ${fmtMs(result.ui.ms)}` : ""}`;
  const cls = waiting ? "wait" : running ? "run" : cancelled || !result ? "skip" : result.ui?.ok === false ? "bad" : "ok";
  const target = change?.path ?? argPath(args);
  if (result?.ui?.plan_doc) return <PlanDocCard d={result.ui.plan_doc} callId={callId} reasoning={reasoning} />;
  if (result?.ui?.plan) {
    const p = result.ui.plan;
    return (
      <details class="tool ok">
        <summary>
          <span class="tool-name">plan</span>
          <span class="tool-target">{p.filter((s) => s.status === "done").length}/{p.length} done</span>
        </summary>
        <div class="tool-plan"><PlanList steps={p} /></div>
      </details>
    );
  }
  return (
    <details class={`tool ${cls}`} open={waiting}>
      <summary>
        <span class="tool-name">{name}</span>
        {target && change && change.kind !== "delete" ? (
          <button
            class="tool-target ellipsis link"
            title={`Open ${target} in the editor`}
            onClick={(e) => {
              e.preventDefault();
              e.stopPropagation();
              void reviewAgentChange(change.kind === "move" ? change.path.split(" → ").pop()! : change.path);
            }}
          >
            {target}
          </button>
        ) : (
          target && <span class="tool-target ellipsis" title={target}>{target}</span>
        )}
        {change && <DiffStat added={change.added} removed={change.removed} />}
        <span class="tool-status">{status}</span>
      </summary>
      {waiting ? (
        <PermissionBar name={name} args={args} />
      ) : (
        <>
          {change ? <ChangeView c={change} /> : <pre class="tool-args">{pretty(args)}</pre>}
          {result && !change && (
            <pre class="tool-out">{result.content}</pre>
          )}
          {result && change && result.ui?.ok === false && <pre class="tool-out">{result.content}</pre>}
          {result?.ui?.elided && <div class="hint small">This output was removed from the model's context to save space.</div>}
        </>
      )}
    </details>
  );
}

/** The model stopped to ask you something (ask_user): pick one of its options, or answer in your own words. */
function AskCard() {
  const [text, setText] = useState("");
  const a = asking.value;
  if (!a) return null;
  const send = (answer: string) => {
    setText("");
    void answerAsk(answer);
  };
  return (
    <div class="msg assistant ask-card" role="group" aria-label="The agent asks you a question">
      <div class="perm-head"><span>The agent is asking</span></div>
      <div class="ask-q">{a.question}</div>
      {a.options.length > 0 && (
        <div class="ask-options">
          {a.options.map((o, i) => (
            <button key={o} class={i === 0 ? "primary" : ""} data-autofocus={i === 0 ? true : undefined} onClick={() => send(o)}>{o}</button>
          ))}
        </div>
      )}
      <form class="ask-own" onSubmit={(e) => { e.preventDefault(); send(text); }}>
        <input
          type="text"
          value={text}
          placeholder={a.options.length ? "Or type your own answer" : "Type your answer"}
          aria-label="Your answer"
          data-autofocus={a.options.length === 0 ? true : undefined}
          onInput={(e) => setText((e.target as HTMLInputElement).value)}
        />
        <button type="submit" disabled={!text.trim()}>Send</button>
        <button type="button" class="link" title="Let the agent choose" onClick={() => send("Decide yourself: choose the most reasonable option and say which one you chose.")}>You decide</button>
      </form>
    </div>
  );
}

function PermissionBar({ name, args }: { name: string; args: string }) {
  const p = pending.value;
  const preview = p?.preview;
  const shell = preview && preview.kind === "shell" ? preview : null;
  const outside = preview && preview.kind === "outside" ? preview : null;
  const file = preview && preview.kind !== "shell" && preview.kind !== "outside" && preview.kind !== "mcp" ? preview : null;
  const noScope = !!(shell?.dangerous || preview?.noscope);
  const [more, setMore] = useState(false);
  const what = FILE_TOOLS.has(name) ? "file changes" : name === "run_shell" ? "commands" : name;
  return (
    <div class="perm">
      {preview?.warn && !shell?.dangerous && (
        <div class="perm-warn" role="alert">{preview.warn}</div>
      )}
      {outside ? (
        <>
          <div class="perm-head">
            <span>Use <code>{outside.path}</code></span>
          </div>
          <pre class="tool-args">{pretty(args)}</pre>
        </>
      ) : file ? (
        <>
          <div class="perm-head">
            <span>{file.kind === "create" ? "Create" : file.kind === "delete" ? "Delete" : file.kind === "move" ? "Move" : "Change"} <code>{file.path}</code></span>
            <DiffStat added={file.added} removed={file.removed} />
          </div>
          <ChangeView c={file} />
        </>
      ) : shell ? (
        <>
          {shell.dangerous && (
            <div class="perm-warn" role="alert">This command can change things outside the workspace or can't be undone. Read it carefully.</div>
          )}
          <pre class="tool-args shell-cmd">{shell.command}</pre>
        </>
      ) : (
        <pre class="tool-args">{pretty(args)}</pre>
      )}
      <div class="perm-actions">
        <button class="primary" data-autofocus onClick={() => void answerPermission(true, "once")}>Allow once</button>
        {!noScope && (
          <div class="split">
            <button onClick={() => void answerPermission(true, "chat")}>Allow {what} in this chat</button>
            <button class="split-more" aria-label="More options" aria-expanded={more} onClick={() => setMore(!more)}><Icon name="chevron" size={12} /></button>
            {more && (
              <div class="menu-pop" role="menu">
                {shell ? (
                  shell.prefix ? (
                    <button role="menuitem" class="menu-item" onClick={() => void answerPermission(true, "prefix")}>
                      Always allow <code>{shell.prefix.split("\n").join(", ")}</code> commands
                    </button>
                  ) : (
                    <button role="menuitem" class="menu-item" disabled>Nothing to add to the allow list for this command</button>
                  )
                ) : (
                  <button role="menuitem" class="menu-item" onClick={() => void answerPermission(true, "workspace")}>
                    Always allow {what} in this workspace
                  </button>
                )}
              </div>
            )}
          </div>
        )}
        <span class="spacer" />
        <button class="danger" onClick={() => void answerPermission(false)}>Deny</button>
      </div>
    </div>
  );
}

function UserActions({ index, m }: { index: number; m: Msg }) {
  const files = m.ui?.checkpoint_id ? touched.value[m.ui.checkpoint_id] : undefined;
  const dis = busy.value;
  return (
    <div class="msg-actions">
      {files ? (
        <button class="chip-btn" disabled={dis} title="Put files and the conversation back to how they were before this message" onClick={() => (restoreReq.value = { index })}>
          <Icon name="refresh" size={12} /> Restore checkpoint · {files} file{files === 1 ? "" : "s"}
        </button>
      ) : (
        <button class="chip-btn" disabled={dis} title="Go back to before this message" onClick={() => (restoreReq.value = { index })}>
          <Icon name="refresh" size={12} /> Restore
        </button>
      )}
      <button class="chip-btn" disabled={dis} title="Edit this message and resend" onClick={() => (restoreReq.value = { index, edit: true })}>Edit</button>
      <button
        class="chip-btn"
        title="Copy text"
        onClick={() => void navigator.clipboard.writeText(stripAttachments(m.content ?? "")).then(() => toast("Copied", "info"))}
      >
        Copy
      </button>
    </div>
  );
}

/** A plan approval sent by a button: its marker, or one read from the text of chats saved before the marker existed. */
function approvalOf(m: Msg): NonNullable<NonNullable<Msg["ui"]>["approval"]> | null {
  if (m.ui?.approval) return m.ui.approval;
  const t = /^The plan is approved(?:: (\S+?))?\. (?:Read the plan file first .*?, then )?(?:[Cc]arry it out(, step by step)?|[Bb]uild it)/.exec(m.content ?? "");
  return t ? { mode: /[Bb]uild it/.test(t[0]) ? "build" : t[2] ? "step" : "auto", rel: t[1] } : null;
}

function ApprovalMarker({ a, index, m }: { a: NonNullable<NonNullable<Msg["ui"]>["approval"]>; index: number; m: Msg }) {
  const path = a.path;
  // the plan's card above already opens it: only a plan with no card gets the button here
  const hasCard = !!path && chat.value.messages.some((x) => x.ui?.plan_doc?.path === path);
  return (
    <div class="msg approval">
      <div class="approval-line" title={a.rel ?? a.title}>
        <Icon name="check" size={13} />
        <b>You approved the plan</b>
        <span class="hint">· {a.mode === "build" ? "build it" : a.mode === "step" ? "step by step" : "automatic"}</span>
        {path && !hasCard && <button class="chip-btn open-plan" onClick={() => (planOpenRequest.value = path)}>Open plan</button>}
      </div>
      <UserActions index={index} m={m} />
    </div>
  );
}

/** Steps that only looked at the code (reading, listing, searching), folded into one line. */
function ExploreGroup({ indexes, all }: { indexes: number[]; all: Msg[] }) {
  const calls = indexes.flatMap((i) => (all[i].tool_calls ?? []).map((tc) => ({ tc, result: all.find((x) => x.role === "tool" && x.tool_call_id === tc.id) })));
  const waiting = calls.find((c) => !c.result);
  const running = busy.value && !!waiting;
  const failed = calls.filter((c) => c.result?.ui?.ok === false).length;
  const ms = calls.reduce((n, c) => n + (c.result?.ui?.ms ?? 0), 0);
  const stopped = indexes.some((i) => all[i].ui?.cancelled);
  const now = running && waiting ? argPath(waiting.tc.function.arguments) || waiting.tc.function.name : "";
  // A step waiting for your approval must not be hidden, but it needs only its own card: that is drawn on its own,
  // below the group, and the group stays folded (its steps are one click away, as always). So the approval shows the
  // command and the buttons, not everything the run did before it.
  const askingFor = pending.value ? calls.find((c) => c.tc.id === pending.value?.call_id) : undefined;
  const asking = !!askingFor;
  const looked = onlyLooked(all, indexes);
  const changes = calls.map((c) => c.result?.ui?.change).filter((c): c is FileChange => !!c);
  const added = changes.reduce((n, c) => n + (c.added ?? 0), 0);
  const removed = changes.reduce((n, c) => n + (c.removed ?? 0), 0);
  // The model's reasoning is not a tool call: it is not listed among the steps (where it used to sit between them), but
  // folded into one "Thinking" line at the top of the group, all the steps' reasoning in order: open the group, then it.
  const thoughts = indexes.map((i) => (all[i].reasoning_content ?? "").trim()).filter(Boolean);
  const group = (
    <details class={`tool explore ${asking ? "run" : running ? "run" : failed ? "bad" : "ok"}`}>
      <summary>
        <Icon name={looked ? "search" : "terminal"} size={12} />
        <span class="tool-name">{looked ? (running ? "Exploring" : "Explored") : running ? "Working" : "Worked"}</span>
        <span class="tool-target ellipsis">{exploreSummary(all, indexes)}</span>
        {changes.length > 0 && <DiffStat added={added} removed={removed} />}
        <span class="tool-status">
          {asking ? "awaiting approval" : running ? `${now}…` : stopped ? "stopped" : `${failed ? `${failed} failed · ` : ""}${fmtMs(ms)}`}
        </span>
      </summary>
      <div class="explore-body">
        {thoughts.length > 0 && <Reasoning text={thoughts.join("\n\n")} />}
        {indexes.map((i) => <MessageView key={i} m={all[i]} all={all} index={i} compact noReasoning skipCall={askingFor?.tc.id} />)}
      </div>
    </details>
  );
  const ask = askingFor && (
    <div class="msg assistant ask">
      <ToolCard callId={askingFor.tc.id} name={askingFor.tc.function.name} args={askingFor.tc.function.arguments} />
    </div>
  );
  if (!isLastAnswer(all, indexes[indexes.length - 1]) || busy.value) {
    return (
      <>
        {group}
        {ask}
      </>
    );
  }
  // the run ended on these steps (stopped or cut off): keep Retry in reach
  return (
    <>
      {group}
      {ask}
      <div class="msg assistant">
        <div class="meta">
          {stopped && <span class="badge">Stopped</span>}
          <span class="meta-actions">
            <button class="chip-btn" title="Ask again (files are left as they are)" onClick={() => void regenerate()}>
              <Icon name="refresh" size={12} /> Retry
            </button>
          </span>
        </div>
      </div>
    </>
  );
}

/** "bg-2 finished after 27s with exit code 0: `npm test`" (bgtasks.rs status_line) -> its parts. */
export function bgLine(line: string): { command: string; code: number | null; stopped: boolean; took: string } {
  const command = /: `([\s\S]*)`\s*$/.exec(line)?.[1] ?? "";
  const code = /with exit code (-?\d+)/.exec(line);
  const took = /after ([^:]+?)(?: with exit code| \(no exit code\)|:)/.exec(line)?.[1] ?? "";
  return { command, code: code ? Number(code[1]) : null, stopped: / was stopped after /.test(line), took };
}

function MessageView({ m, all, index, compact, skipCall, noReasoning }: { m: Msg; all: Msg[]; index: number; compact?: boolean; skipCall?: string; noReasoning?: boolean }) {
  if (m.role === "tool") return null;
  if (m.role === "user") {
    const a = approvalOf(m);
    if (a) return <ApprovalMarker a={a} index={index} m={m} />;
  }
  if (m.role === "summary") {
    return (
      <details class="msg summary">
        <summary class="hint small">Earlier conversation compacted ({m.ui?.covered ?? "?"} messages) — click to see what the model remembers</summary>
        <Markdown text={m.content ?? ""} />
      </details>
    );
  }
  if (m.role === "user" && m.ui?.notice === "bg") {
    // "[Background task bg-1]", "bg-1 finished after 2m 13s with exit code 0: `npm run build`", "", "Last output:", …
    const lines = (m.content ?? "").split("\n");
    const out = lines.slice(3).join("\n").replace(/^Last output:\n?/, "");
    const b = bgLine(lines[1] ?? "");
    // drawn like the other step rows: what ran, how it ended, the output one click away
    return (
      <details class={`msg tool explore bgnote ${b.code === 0 ? "ok" : b.stopped ? "skip" : "bad"}`}>
        <summary title={lines[1]}>
          <Icon name="terminal" size={12} />
          <span class="tool-name">Background command</span>
          <span class="tool-target ellipsis">{b.command || lines[1] || "ended"}</span>
          <span class="tool-status">{b.stopped ? "stopped" : b.code != null ? `exit ${b.code}` : "ended"}{b.took ? ` · ${b.took}` : ""}</span>
        </summary>
        <pre class="bg-out">{out || "(no output)"}</pre>
      </details>
    );
  }
  if (m.role === "user" && m.ui?.notice === "wrapup") {
    return (
      <details class="msg notice-line">
        <summary class="hint small"><Icon name="layers" size={11} /> Asked the model to tidy up before finishing</summary>
        <Markdown text={m.content ?? ""} />
      </details>
    );
  }
  if (m.role === "user" && m.ui?.notice === "instructions") {
    return (
      <details class="msg notice-line">
        <summary class="hint small"><Icon name="book" size={11} /> Project instructions updated ({m.ui.file ?? "AGENTS.md"}): the model was given the new version</summary>
        <Markdown text={m.content ?? ""} />
      </details>
    );
  }
  if (m.role === "user" && m.ui?.nudge) {
    // a note sent while the model was working: no restore point of its own
    return (
      <div class="msg user nudge">
        <div class="nudge-label hint small"><Icon name="send" size={11} /> Note while working</div>
        <div class="bubble"><Markdown text={m.content ?? ""} /></div>
      </div>
    );
  }
  if (m.role === "user") {
    return (
      <div class="msg user">
        {m.ui?.attachments?.length ? (
          <div class="chips">{m.ui.attachments.map((p) => <span class="chip" key={p}>{p.split("\\").pop()}</span>)}</div>
        ) : null}
        {m.ui?.images?.length ? (
          <div class="msg-images">
            {m.ui.images.map((u, i) => (
              <img key={i} src={u} alt={`Attached picture ${i + 1}`} title="Click to enlarge" onClick={(e) => (e.currentTarget as HTMLElement).classList.toggle("big")} />
            ))}
          </div>
        ) : null}
        {stripAttachments(m.content ?? "").trim() ? <div class="bubble"><Markdown text={stripAttachments(m.content ?? "")} /></div> : null}
        <UserActions index={index} m={m} />
      </div>
    );
  }
  // a step that only saved a plan: its reasoning goes in the plan's card, not on a line of its own
  const planOnly = !m.content?.trim() && !!m.tool_calls?.length && m.tool_calls.every((tc) => tc.function.name === "submit_plan");
  return (
    <div class="msg assistant">
      {!noReasoning && !planOnly && <Reasoning text={m.reasoning_content ?? ""} />}
      {m.content ? <Markdown text={m.content} /> : null}
      {m.tool_calls?.filter((tc) => tc.id !== skipCall).map((tc) => (
        <ToolCard
          key={tc.id}
          callId={tc.id}
          name={tc.function.name}
          args={tc.function.arguments}
          result={all.find((x) => x.role === "tool" && x.tool_call_id === tc.id)}
          reasoning={planOnly && !noReasoning ? m.reasoning_content ?? "" : undefined}
        />
      ))}
      {/* speed lines only under what the model said; steps that only call tools stay quiet (Logs has the timings) */}
      {!compact && (m.ui?.cancelled || m.content || isLastAnswer(all, index)) && (
        <div class="meta">
          {m.ui?.cancelled && <span class="badge">Stopped</span>}
          {m.ui?.tok_s ? <span class={`turn-meta ${isLastAnswer(all, index) ? "" : "on-hover"}`}>{turnMeta(m.ui)}</span> : null}
          {isLastAnswer(all, index) && (
            <span class="meta-actions">
              {m.content && (
                <button class="chip-btn" onClick={() => void navigator.clipboard.writeText(m.content ?? "").then(() => toast("Copied", "info"))}>Copy</button>
              )}
              <button class="chip-btn" disabled={busy.value} title="Ask again (files are left as they are)" onClick={() => void regenerate()}>
                <Icon name="refresh" size={12} /> Retry
              </button>
            </span>
          )}
        </div>
      )}
    </div>
  );
}

/** the final assistant message of the latest request (where Retry makes sense) */
function isLastAnswer(all: Msg[], index: number): boolean {
  for (let i = all.length - 1; i >= 0; i--) {
    if (all[i].role === "assistant") return i === index;
    if (all[i].role === "user") return false;
  }
  return false;
}

function fmtElapsed(s: number) {
  s = Math.max(0, Math.round(s));
  return s >= 3600 ? `${Math.floor(s / 3600)}h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}m` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** Background commands still running in this chat, with how long and a Stop button. */
function BgChips() {
  const running = bgTasks.value.filter((t) => t.running);
  const [, tick] = useState(0);
  useEffect(() => {
    if (!running.length) return;
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, [running.length]);
  if (!running.length) return null;
  return (
    <div class="bg-chips" role="status" aria-label="Background commands">
      {running.map((t) => (
        <span class="bg-chip" key={t.id} title={`${t.id}: ${t.command}\nThe model gets the result when it ends.`}>
          <span class="spinning"><Icon name="refresh" size={11} /></span>
          <code class="ellipsis">{t.command}</code>
          <span class="hint">{fmtElapsed((Date.now() - t.started_ms) / 1000)}</span>
          <button class="chip-btn" onClick={() => void stopBg(t.id)}>Stop</button>
        </span>
      ))}
    </div>
  );
}

/** A run that stopped at the step limit or got stuck: carry on with one click instead of typing "continue". */
function PausedCard() {
  const p = paused.value;
  if (!p || p.chatId !== chat.value.id || busy.value) return null;
  return (
    <div class="paused-card" role="status">
      <Icon name="pause" size={14} />
      <span class="grow">
        {p.reason === "stuck"
          ? "Paused: the last few steps all failed, so the model may be going in circles. Continue, or tell it what to do differently."
          : `Paused after ${p.steps} steps (the limit in Settings → Agent).`}
      </span>
      <button class="primary sm" onClick={() => void continueRun()}>Continue</button>
      <button class="icon-btn sm" title="Dismiss" aria-label="Dismiss" onClick={() => (paused.value = null)}><Icon name="x" size={13} /></button>
    </div>
  );
}

function Composer() {
  const text = draft.value;
  const setText = (v: string) => (draft.value = v);
  const ready = engine.value.state === "ready";
  const ta = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const imgs = imageAttachments.value;
  const canSee = engine.value.vision !== false;
  const onPaste = (e: ClipboardEvent) => {
    const files = Array.from(e.clipboardData?.files ?? []).filter(isImageFile);
    if (files.length) {
      e.preventDefault();
      if (!canSee) toast(NO_VISION, "error");
      else void addImages(files);
    }
  };
  // focus the composer when a message is put back for editing
  useEffect(() => {
    if (text && document.activeElement !== ta.current) ta.current?.focus();
  }, [text === ""]);
  const [caret, setCaret] = useState(0);
  const mention = useMention(text, caret);
  const skills = useSkillMenu(text, caret);
  // the list that is open: files for "@", skills for "/"
  const menu = mention.open ? mention : skills.open ? skills : null;
  const pickFrom = (i: number) => {
    const r = menu?.pick(i);
    if (!r) return;
    setText(r.text);
    setCaret(r.caret);
    requestAnimationFrame(() => ta.current?.setSelectionRange(r.caret, r.caret));
  };
  const trackCaret = (e: Event) => setCaret((e.target as HTMLTextAreaElement).selectionStart ?? 0);
  const submit = () => {
    if (busy.value) {
      // steering: the note goes to the running model
      if (!text.trim()) return;
      const t = text;
      setText("");
      void guardSkill(t).then((ok) => ok && nudge(t)).then((ok) => !ok && setText(t));
      return;
    }
    if (!ready || (!text.trim() && !imgs.length)) return;
    if (imgs.length && !canSee) {
      toast(NO_VISION, "error");
      return;
    }
    const t = text;
    void guardSkill(t).then((ok) => ok && guardAskMode(t)).then((ok) => {
      if (!ok) return;
      setText("");
      void send(t);
    });
  };
  return (
    <div class="composer">
      <PlanBar />
      <CacheBar />
      {attachments.value.length > 0 && (
        <div class="chips">
          {attachments.value.map((p) => (
            <span class="chip" key={p}>
              {p.split("\\").pop()}
              <button class="x" aria-label="Remove attachment" onClick={() => (attachments.value = attachments.value.filter((x) => x !== p))}>×</button>
            </span>
          ))}
        </div>
      )}
      {imgs.length > 0 && (
        <div class="img-chips" aria-label="Attached pictures">
          {imgs.map((u, i) => (
            <span class="img-chip" key={i}>
              <img src={u} alt={`Picture ${i + 1}`} />
              <button class="x" aria-label={`Remove picture ${i + 1}`} onClick={() => removeImage(i)}>×</button>
            </span>
          ))}
        </div>
      )}
      {mention.open && <MentionMenu items={mention.items} sel={mention.sel} onPick={pickFrom} />}
      {!mention.open && skills.open && <SkillMenu items={skills.items} sel={skills.sel} onPick={pickFrom} />}
      <textarea
        ref={ta}
        onPaste={onPaste}
        value={text}
        aria-label="Message"
        aria-autocomplete="list"
        aria-expanded={!!menu}
        placeholder={
          busy.value ? "Add a note. The model reads it before its next step"
          : !ready ? "Load a model from the Models tab to start"
          : agentMode.value === "plan" ? "Describe what you want, and the model plans it first. Type / for skills, @ for files"
          : agentMode.value === "ask" ? "Ask about the code. Nothing will be changed. Type / for skills, @ for files"
          : "Ask for a change. Type / for skills, @ for files"
        }
        onInput={(e) => {
          setText((e.target as HTMLTextAreaElement).value);
          trackCaret(e);
        }}
        onClick={trackCaret}
        onKeyUp={(e) => !["ArrowUp", "ArrowDown", "Enter", "Tab", "Escape"].includes(e.key) && trackCaret(e)}
        onKeyDown={(e) => {
          if (menu) {
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              menu.move(e.key === "ArrowDown" ? 1 : -1);
              return;
            }
            if (e.key === "Enter" || e.key === "Tab") {
              e.preventDefault();
              pickFrom(menu.sel);
              return;
            }
            if (e.key === "Escape") {
              e.preventDefault();
              menu.close();
              return;
            }
          }
          if (e.key === "Enter" && !e.shiftKey) {
            e.preventDefault();
            submit();
          }
        }}
        rows={2}
      />
      <div class={`composer-row ${busy.value ? "busy" : ""}`}>
        <div class="composer-left">
        {useTools.value && <ModeSwitch />}
        {useTools.value && agentMode.value === "agent" && <AutoRunPicker />}
        {!useTools.value && (
          <button class="icon-btn named" title="The model can only answer in text. Click to turn tools on" onClick={() => (useTools.value = true)}>
            <Icon name="wrench" />
            <span class="icon-label">Tools off</span>
          </button>
        )}
        <PlusMenu canSee={canSee} onPicture={() => picker.current?.click()} />
        <input
          ref={picker}
          type="file"
          accept="image/*"
          multiple
          hidden
          onChange={(e) => {
            const el = e.currentTarget as HTMLInputElement;
            void addImages(Array.from(el.files ?? []));
            el.value = "";
          }}
        />
        {/* a thinking level you chose stays in sight; the model's own way needs no icon */}
        {engine.value.engine !== "openai" && thinking.value !== "auto" && <ThinkPicker />}
        </div>
        <div class="composer-right">
        {busy.value ? (
          <>
            {text.trim() && <button class="steer" title="The model reads this before its next step; the run keeps going" onClick={submit}>Send note</button>}
            <button class="danger" onClick={() => void stop()}>Stop</button>
          </>
        ) : (
          <button class="primary send" aria-label="Send" title="Send (Enter). Shift+Enter starts a new line" disabled={!ready || (!text.trim() && !imgs.length)} onClick={submit}>
            <span class="send-label">Send</span>
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12h14M13 6l6 6-6 6" /></svg>
          </button>
        )}
        </div>
      </div>
      <div class="composer-foot">
        <ModelPicker up />
        <span class="spacer" />
        <ContextMeter />
      </div>
    </div>
  );
}

/** In place of the message box, for a chat of another folder: the agent works on the open folder's files. */
function ElsewhereBar({ folder }: { folder: string }) {
  return (
    <div class="elsewhere-bar" role="status">
      <Icon name="folder" size={14} />
      <span class="grow">
        This chat belongs to <b title={folder}>{folder.replace(/[\\/]+$/, "").split(/[\\/]/).pop()}</b>. Open that folder to
        continue it: here the agent would work on this folder's files.
      </span>
      <button class="primary sm" disabled={busy.value} onClick={() => void openWorkspace(folder)}>Open that folder</button>
      <button class="sm" disabled={busy.value} onClick={() => startNewChat()}>New chat here</button>
    </div>
  );
}

export function ChatView() {
  const scroller = useRef<HTMLDivElement>(null);
  const msgs = chat.value.messages;
  const l = live.value;
  useEffect(() => {
    const el = scroller.current;
    if (el && el.scrollHeight - el.scrollTop - el.clientHeight < 200) el.scrollTop = el.scrollHeight;
  }, [msgs.length, l.content, l.reasoning, pending.value]);
  // a question to you must be seen, wherever you had scrolled to
  const askId = asking.value?.call_id;
  useEffect(() => {
    const el = scroller.current;
    if (el && askId) el.scrollTop = el.scrollHeight;
  }, [askId]);
  return (
    <div class="chatview">
      <div class="messages" ref={scroller}>
        {msgs.length === 0 && !busy.value && (
          <div class="empty">
            <IdleOrb size={64} />
            <h2>What are we building?</h2>
            <p>
              {engine.value.state === "ready"
                ? "Your model is ready. Ask anything, or let it work on files in your workspace."
                : "Load a local model or connect an endpoint from the Models tab to begin."}
            </p>
            <div class="suggest">
              {["Explain this project's structure", "Find and fix bugs in my workspace", "Write a README for this folder", "Summarize the largest files here"].map((t) => (
                <button key={t} class="suggestion" disabled={engine.value.state !== "ready"} onClick={() => (draft.value = t)}>{t}</button>
              ))}
            </div>
          </div>
        )}
        {timeline(msgs).map((it) =>
          it.kind === "msg"
            ? <MessageView key={`${chat.value.id}:${it.index}`} m={msgs[it.index]} all={msgs} index={it.index} />
            : <ExploreGroup key={`${chat.value.id}:g${it.indexes[0]}`} indexes={it.indexes} all={msgs} />,
        )}
        <LiveBlock />
        <AskCard />
        {runError.value && <div class="error" role="alert">{runError.value}</div>}
        <PausedCard />
        <BgChips />
      </div>
      <WorkStrip />
      {chatElsewhere.value ? <ElsewhereBar folder={chatElsewhere.value} /> : <Composer />}
    </div>
  );
}
