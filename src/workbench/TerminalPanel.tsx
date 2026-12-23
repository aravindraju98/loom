import { useEffect, useRef, useState } from "preact/hooks";
import { Icon } from "../icons";
import {
  AGENT_TAB, activeTerm, agentRuns, clearTerminal, closeTerminal, newTerminal, sendLine, setTermHeight, stopTerminal, termHeight, termOpen, terms,
} from "../terminal";
import { AgentRunsView } from "./AgentRunsView";
import { promptFor, walkHistory } from "../terminalUtil";

/** Drag handle on the panel's top edge. */
function HeightHandle() {
  const start = useRef<{ y: number; h: number } | null>(null);
  return (
    <div
      class="term-handle"
      role="separator"
      aria-orientation="horizontal"
      aria-label="Resize terminal"
      aria-valuenow={termHeight.value}
      tabIndex={0}
      onPointerDown={(e) => {
        (e.target as HTMLElement).setPointerCapture(e.pointerId);
        start.current = { y: e.clientY, h: termHeight.value };
        document.body.classList.add("resizing-row");
      }}
      onPointerMove={(e) => start.current && setTermHeight(start.current.h - (e.clientY - start.current.y))}
      onPointerUp={() => {
        start.current = null;
        document.body.classList.remove("resizing-row");
      }}
      onDblClick={() => setTermHeight(240)}
      onKeyDown={(e) => {
        const d = e.key === "ArrowUp" ? 1 : e.key === "ArrowDown" ? -1 : 0;
        if (!d) return;
        e.preventDefault();
        setTermHeight(termHeight.value + d * (e.shiftKey ? 60 : 20));
      }}
    />
  );
}

/** The terminal under the editor: tabs, the shell's output, and a line to type commands in. */
export function TerminalPanel() {
  const list = terms.value;
  const agentTab = activeTerm.value === AGENT_TAB;
  const t = agentTab ? undefined : (list.find((x) => x.id === activeTerm.value) ?? list[list.length - 1]);
  const agentRunning = agentRuns.value.filter((r) => r.running).length;
  const log = useRef<HTMLPreElement>(null);
  const [text, setText] = useState("");
  const [walk, setWalk] = useState(-1);
  /** what was typed before Up was pressed: Down comes back to it */
  const typed = useRef("");
  const stick = useRef(true);

  // follow the output unless the user scrolled up to read
  useEffect(() => {
    const el = log.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [t?.out, t?.id]);
  useEffect(() => {
    setText("");
    setWalk(-1);
  }, [t?.id]);

  if (!termOpen.value || (!t && !agentTab)) return null;

  const submit = () => {
    if (!t || !t.running) return;
    const line = text;
    setText("");
    setWalk(-1);
    stick.current = true;
    void sendLine(t.id, line);
  };
  const onKey = (e: KeyboardEvent) => {
    if (!t) return;
    if (e.key === "Enter") {
      e.preventDefault();
      submit();
    } else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      e.preventDefault();
      const next = walkHistory(walk, e.key === "ArrowUp" ? -1 : 1, t.history.length);
      if (next === walk) return;
      if (walk < 0) typed.current = text;
      setWalk(next);
      setText(next < 0 ? typed.current : t.history[next]);
    } else if (e.key.toLowerCase() === "c" && e.ctrlKey && !e.shiftKey && !window.getSelection()?.toString()) {
      // a pipe has no Ctrl+C for the program: this ends the shell, and the next command starts a new one
      e.preventDefault();
      if (t.running) stopTerminal(t.id);
    } else if (e.key.toLowerCase() === "l" && e.ctrlKey) {
      e.preventDefault();
      e.stopPropagation(); // Ctrl+L elsewhere focuses the chat
      clearTerminal(t.id);
    }
  };

  return (
    <section class="terminal" style={{ height: `${termHeight.value}px` }} aria-label="Terminal">
      <HeightHandle />
      <div class="term-head">
        <div class="term-tabs" role="tablist">
          <div class={`term-tab agent ${agentTab ? "on" : ""}`}>
            <button role="tab" aria-selected={agentTab} class="term-tab-btn" onClick={() => (activeTerm.value = AGENT_TAB)} title="Commands the agent is running">
              <Icon name="activity" size={12} />
              <span class="ellipsis">Agent runs</span>
              {agentRunning > 0 && <span class="term-count">{agentRunning}</span>}
            </button>
          </div>
          {list.map((x) => (
            <div key={x.id} class={`term-tab ${x.id === t?.id ? "on" : ""} ${x.running ? "" : "ended"}`}>
              <button role="tab" aria-selected={x.id === t?.id} class="term-tab-btn" onClick={() => (activeTerm.value = x.id)} title={x.cwd}>
                <Icon name="terminal" size={12} />
                <span class="ellipsis">{x.title}</span>
              </button>
              <button class="term-x" aria-label={`Close ${x.title}`} title="Close this terminal" onClick={() => closeTerminal(x.id)}><Icon name="x" size={11} /></button>
            </div>
          ))}
        </div>
        <button class="icon-btn sm" title="New terminal (Ctrl+Shift+`)" aria-label="New terminal" onClick={() => void newTerminal()}><Icon name="plus" size={14} /></button>
        <button class="icon-btn sm" title="Clear (Ctrl+L)" aria-label="Clear" disabled={!t} onClick={() => t && clearTerminal(t.id)}><Icon name="trash" size={13} /></button>
        <button class="icon-btn sm danger" title="Stop: ends this shell and everything it started" aria-label="Stop" disabled={!t?.running} onClick={() => t && stopTerminal(t.id)}><Icon name="stop" size={13} /></button>
        <button class="icon-btn sm" title="Hide the terminal (Ctrl+`)" aria-label="Hide the terminal" onClick={() => (termOpen.value = false)}><Icon name="chevron" size={14} /></button>
      </div>
      {agentTab || !t ? <AgentRunsView /> : (
        <>
      <pre
        class="term-out"
        ref={log}
        tabIndex={0}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
        onClick={() => !window.getSelection()?.toString() && document.querySelector<HTMLInputElement>(".term-input input")?.focus()}
      >
        {t.out || (t.running ? `${t.shell} in ${t.cwd}\nCommands run here one line at a time. Programs that draw on the screen (vim, a Python prompt) don't work.\n` : "")}
      </pre>
      {t.running ? (
        <label class="term-input">
          <span class="term-prompt ellipsis" title={t.cwd}>{promptFor(t.shell, t.cwd)}</span>
          <input
            value={text}
            spellcheck={false}
            autocomplete="off"
            aria-label="Command"
            placeholder="type a command, Enter to run"
            onInput={(e) => {
              setText((e.target as HTMLInputElement).value);
              setWalk(-1);
            }}
            onKeyDown={onKey}
          />
        </label>
      ) : (
        <div class="term-input ended">
          This shell ended. <button class="link-btn" onClick={() => void newTerminal()}>Start a new terminal</button>
        </div>
      )}
        </>
      )}
    </section>
  );
}
