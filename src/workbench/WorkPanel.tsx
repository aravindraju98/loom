import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { describeCall, finishedSteps, sumChanges } from "../activity";
import { PlanList } from "../ChatView";
import { Icon } from "../icons";
import { asking, busy, chat, currentPlan, lastRunChanges, live, paused, pending, runError, runningTool, runStatus, toolProgress } from "../state";
import { agentRuns, showAgentRuns } from "../terminal";
import { DiffStat } from "../ui/Diff";
import { FileIcon } from "./fileIcons";
import { reviewAgentChange } from "./state";
import { baseName } from "./tabs";

const STEPS = 8;
const FILES = 10;

function clock(s: number): string {
  s = Math.max(0, Math.round(s));
  return s >= 3600 ? `${Math.floor(s / 3600)}h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}m` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** What is going on this moment, and since when (0 = not timed). */
function now(): { tone: "run" | "wait" | "bad" | "idle"; text: string; target?: string; since: number } {
  if (asking.value) return { tone: "wait", text: "Waiting for your answer in the chat", since: 0 };
  if (pending.value) return { tone: "wait", text: "Waiting for your approval in the chat", since: 0 };
  if (busy.value) {
    const tool = runningTool.value;
    if (tool) {
      const call = chat.value.messages.flatMap((m) => m.tool_calls ?? []).find((t) => t.id === tool.call_id);
      const d = describeCall(tool.name, call?.function.arguments ?? "", false);
      return { tone: "run", text: d.verb, target: d.target, since: tool.since };
    }
    const tp = toolProgress.value;
    if (tp) return { tone: "run", text: "Preparing the next step", since: tp.since };
    if (live.value.content) return { tone: "run", text: "Writing", since: 0 };
    if (live.value.reasoning) return { tone: "run", text: "Thinking", since: 0 };
    return { tone: "run", text: runStatus.value || "Working", since: 0 };
  }
  if (runError.value) return { tone: "bad", text: "Stopped with an error. See the chat", since: 0 };
  if (paused.value?.chatId === chat.value.id) return { tone: "wait", text: "Paused. Continue it from the chat", since: 0 };
  return { tone: "idle", text: "Idle", since: 0 };
}

function Section({ title, children }: { title: string; children: ComponentChildren }) {
  return (
    <section class="work-sec">
      <h3 class="section-title">{title}</h3>
      {children}
    </section>
  );
}

/** The middle of the window while no file is shown: what the agent is doing, its plan, its latest steps and the files it changed. */
export function WorkPanel({ shortcuts }: { shortcuts: ComponentChildren }) {
  const n = now();
  const msgs = chat.value.messages;
  const plan = currentPlan.value;
  const steps = finishedSteps(msgs, lastRunChanges.value.index + 1);
  const files = sumChanges(msgs).reverse();
  const cmds = agentRuns.value.filter((r) => r.running && r.chat_id === chat.value.id);
  const timed = n.since > 0 || cmds.length > 0;
  const [, tick] = useState(0);
  useEffect(() => {
    if (!timed) return;
    const t = setInterval(() => tick((x) => x + 1), 1000);
    return () => clearInterval(t);
  }, [timed]);
  return (
    <div class="welcome work">
      <div class="work-inner">
        <h2 class="ellipsis" title={chat.value.title}>{chat.value.title || "This chat"}</h2>
        <div class={`work-now ${n.tone}`} role="status">
          <span class={`work-dot ${n.tone}`} aria-hidden="true" />
          <span class="ellipsis" title={n.target}>{n.text}{n.target && <> <code>{n.target}</code></>}</span>
          {n.since > 0 && <span class="work-time" aria-hidden="true">{clock((Date.now() - n.since) / 1000)}</span>}
        </div>
        <div class="work-cols">
          {plan && (
            <Section title={`Plan · ${plan.filter((s) => s.status === "done").length} of ${plan.length} done`}>
              <PlanList steps={plan} />
            </Section>
          )}
          {steps.length > 0 && (
            <Section title="Latest steps">
              <ul class="work-list">
                {steps.slice(-STEPS).reverse().map((s) => (
                  <li key={s.id} class={s.state}>
                    <span class="work-verb">{s.verb}</span>
                    <span class="ellipsis grow" title={s.target}>{s.target}</span>
                    {s.state !== "ok" && <span class={`badge ${s.state === "failed" ? "bad" : ""}`}>{s.state}</span>}
                  </li>
                ))}
              </ul>
              {steps.length > STEPS && <div class="hint small">and {steps.length - STEPS} earlier, in the chat</div>}
            </Section>
          )}
          {files.length > 0 && (
            <Section title="Changed in this chat">
              <ul class="work-list">
                {files.slice(0, FILES).map((f) => (
                  <li key={f.path}>
                    <button class="welcome-file" disabled={f.kind === "delete"} title={f.kind === "delete" ? `${f.path} was deleted` : `Review ${f.path}`} onClick={() => void reviewAgentChange(f.path)}>
                      <FileIcon name={baseName(f.path)} size={14} />
                      <span class="ellipsis grow">{f.path}</span>
                      {f.kind === "create" ? <span class="badge">new</span> : f.kind === "delete" ? <span class="badge">deleted</span> : null}
                      <DiffStat added={f.added} removed={f.removed} />
                    </button>
                  </li>
                ))}
              </ul>
              {files.length > FILES && <div class="hint small">and {files.length - FILES} more</div>}
            </Section>
          )}
          {cmds.length > 0 && (
            <Section title="Running commands">
              <ul class="work-list">
                {cmds.map((r) => (
                  <li key={r.id}>
                    <button class="welcome-file" title={`${r.command}\nShow its output`} onClick={() => showAgentRuns()}>
                      <Icon name="terminal" size={13} />
                      <code class="ellipsis grow">{r.command}</code>
                      <span class="work-time">{clock((Date.now() - r.started_ms) / 1000)}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </Section>
          )}
        </div>
        <details class="fold">
          <summary>Shortcuts</summary>
          {shortcuts}
        </details>
      </div>
    </div>
  );
}
