import { useEffect, useRef, useState } from "preact/hooks";
import { api } from "../api";
import type { AgentRun } from "../api";
import { Icon } from "../icons";
import { chat, chats, errText, toast } from "../state";
import { agentRuns, refreshAgentRuns } from "../terminal";
import { cleanOutput } from "../terminalUtil";

function fmtElapsed(s: number) {
  s = Math.max(0, Math.round(s));
  return s >= 3600 ? `${Math.floor(s / 3600)}h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}m` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

const elapsed = (r: AgentRun) => fmtElapsed(r.running ? (Date.now() - r.started_ms) / 1000 : r.secs);

/** The chat a command belongs to, by its title. */
function chatLabel(id: string): string {
  if (id === chat.value.id) return chat.value.title || "this chat";
  return chats.value.find((c) => c.id === id)?.title || `chat ${id.slice(0, 6)}`;
}

function State({ r }: { r: AgentRun }) {
  if (r.running) return <span class="spinning ar-state" title="Running"><Icon name="refresh" size={12} /></span>;
  if (r.stopped) return <span class="badge ar-state" title="Stopped">stopped</span>;
  if (r.exit_code === 0) return <span class="ar-state ok" title="Finished, exit code 0"><Icon name="check" size={12} /></span>;
  return <span class="badge bad ar-state" title="Ended with an error">{r.exit_code != null ? `exit ${r.exit_code}` : "ended"}</span>;
}

/**
 * What the agent is running in a shell, in every chat: foreground commands it waits for and background ones it
 * started. Pick one to read its output as it arrives. The only control is Stop.
 */
export function AgentRunsView() {
  const runs = agentRuns.value;
  const [sel, setSel] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [, tick] = useState(0);
  const log = useRef<HTMLPreElement>(null);
  const stick = useRef(true);
  const cur = runs.find((r) => r.id === sel) ?? runs[0];
  const anyRunning = runs.some((r) => r.running);

  // the clock on each row, and a fresh list in case an event was missed
  useEffect(() => {
    void refreshAgentRuns();
    if (!anyRunning) return;
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, [anyRunning]);

  // the chosen command's output: once when it has ended, every second while it runs
  useEffect(() => {
    if (!cur) {
      setText("");
      return;
    }
    let live = true;
    const load = () =>
      api
        .agentRunOutput(cur.id)
        .then((o) => live && setText(cleanOutput(o)))
        .catch(() => live && setText("(this command is no longer listed)"));
    stick.current = true;
    void load();
    if (!cur.running) return () => { live = false; };
    const t = setInterval(() => void load(), 1000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [cur?.id, cur?.running]);

  useEffect(() => {
    const el = log.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [text]);

  const stop = async (r: AgentRun) => {
    try {
      await api.agentRunStop(r.id);
    } catch (e) {
      toast(errText(e), "error");
    }
    void refreshAgentRuns();
  };

  if (runs.length === 0) {
    return (
      <div class="ar-empty hint">
        The agent isn't running any commands. When it runs one in a shell, it shows up here with its output as it arrives, from any chat.
      </div>
    );
  }
  return (
    <div class="agent-runs">
      <ul class="ar-list" aria-label="Commands run by the agent">
        {runs.map((r) => (
          <li key={r.id} class={`ar-row ${cur?.id === r.id ? "on" : ""}`}>
            <button class="ar-pick" onClick={() => setSel(r.id)} title={`${r.command}\n${chatLabel(r.chat_id)}`}>
              <State r={r} />
              <span class="ar-main">
                <code class="ellipsis">{r.command}</code>
                <span class="ar-sub ellipsis">
                  {r.kind === "background" ? "background" : "agent is waiting"} · {chatLabel(r.chat_id)} · {elapsed(r)}
                </span>
              </span>
            </button>
            {r.running && <button class="chip-btn" onClick={() => void stop(r)} title="Stop it and everything it started">Stop</button>}
          </li>
        ))}
      </ul>
      <pre
        class="term-out ar-out"
        ref={log}
        tabIndex={0}
        aria-label="Output"
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
      >
        {cur ? (text || (cur.running ? "(no output yet)" : "(no output)")) : ""}
      </pre>
    </div>
  );
}
