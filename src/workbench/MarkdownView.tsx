import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { md } from "../markdown";
import { insertBlock, parseBlocks, replaceBlock, toggleTask } from "../mdblocks";
import type { MdDoc } from "../mdblocks";
import { files } from "./state";

/**
 * A Markdown file shown rendered, and edited where it is shown: click a block (heading, paragraph, list, table…)
 * to change its Markdown in place, tick task boxes directly, add a block at the end. Only the block you change is
 * rewritten; the rest of the file keeps its exact text. Edits go to the same buffer as the code view (undo, unsaved
 * dot, Ctrl+S).
 */
export function MarkdownView({ path, read, write, save }: {
  path: string;
  /** the buffer's text */
  read: () => string;
  write: (text: string) => void;
  save: () => void;
}) {
  const meta = files.value[path];
  const readonly = !!meta?.readonly;
  const [text, setLocal] = useState(read);
  useEffect(() => setLocal(read()), [path, meta?.rev]);
  const doc = useMemo(() => parseBlocks(text), [text]);
  const html = useMemo(() => doc.blocks.map((b) => (b.tasks ? "" : md(doc.defs ? `${b.raw}\n\n${doc.defs}` : b.raw))), [doc]);
  /** block being edited: its index, or "end" for a new block */
  const [editing, setEditing] = useState<number | "end" | null>(null);

  const put = (t: string) => {
    write(t);
    setLocal(t);
  };

  const startEdit = (e: MouseEvent, i: number) => {
    if (readonly) return;
    const t = e.target as HTMLElement;
    if (t.closest("a, input, button, .copy")) {
      if (t.closest("a") && !/^https?:/i.test((t.closest("a") as HTMLAnchorElement).getAttribute("href") ?? "")) e.preventDefault();
      return;
    }
    if (window.getSelection()?.toString()) return; // selecting text to copy
    setEditing(i);
  };

  return (
    <div
      class="md-view"
      onKeyDown={(e) => {
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
          e.preventDefault();
          (document.activeElement as HTMLElement | null)?.blur(); // commits the block being edited first
          save();
        }
      }}
      tabIndex={-1}
    >
      <div class="md-page">
        {doc.blocks.length === 0 && editing !== "end" && <div class="hint">Empty document. Click below to start writing.</div>}
        {doc.blocks.map((b, i) =>
          editing === i ? (
            <BlockEditor key={`e${i}`} initial={b.raw} onDone={(v) => {
              setEditing(null);
              if (v !== null && v !== b.raw) put(replaceBlock(doc, i, v));
            }} />
          ) : (
            <div key={`${i}:${b.start}`} class={`md-block md-${b.type} ${readonly ? "" : "editable"}`} title={readonly ? undefined : "Click to edit"}
              onClick={(e) => startEdit(e, i)}>
              {b.tasks ? <TaskList doc={doc} tasks={b.tasks} readonly={readonly} onToggle={(at) => put(toggleTask(doc, at))} />
                : <div class="md md-body" dangerouslySetInnerHTML={{ __html: html[i] }} />}
            </div>
          ),
        )}
        {editing === "end" ? (
          <BlockEditor initial="" onDone={(v) => {
            setEditing(null);
            if (v) put(insertBlock(doc, doc.blocks.length, v));
          }} />
        ) : !readonly && (
          <button class="md-add" onClick={() => setEditing("end")}>+ Add text</button>
        )}
      </div>
    </div>
  );
}

function TaskList({ doc, tasks, readonly, onToggle }: { doc: MdDoc; tasks: NonNullable<MdDoc["blocks"][number]["tasks"]>; readonly: boolean; onToggle: (at: number) => void }) {
  const items = useMemo(() => tasks.map((t) => md(doc.defs ? `${t.text}\n\n${doc.defs}` : t.text)), [tasks, doc.defs]);
  return (
    <ul class="md-tasks">
      {tasks.map((t, i) => (
        <li key={t.at} class={t.checked ? "done" : ""}>
          <input type="checkbox" checked={t.checked} disabled={readonly} aria-label={t.checked ? "Mark as not done" : "Mark as done"}
            onClick={(e) => { e.stopPropagation(); onToggle(t.at); }} />
          <div class="md md-body" dangerouslySetInnerHTML={{ __html: items[i] }} />
        </li>
      ))}
    </ul>
  );
}

/** One block's Markdown in a growing text box. Esc cancels; Ctrl+Enter or clicking away keeps it. */
function BlockEditor({ initial, onDone }: { initial: string; onDone: (value: string | null) => void }) {
  const ref = useRef<HTMLTextAreaElement>(null);
  const done = useRef(false);
  const fit = () => {
    const el = ref.current;
    if (el) {
      el.style.height = "auto";
      el.style.height = `${el.scrollHeight + 2}px`;
    }
  };
  useEffect(() => {
    fit();
    ref.current?.focus();
  }, []);
  const finish = (v: string | null) => {
    if (done.current) return;
    done.current = true;
    onDone(v);
  };
  return (
    <textarea
      ref={ref}
      class="md-edit"
      spellcheck
      value={initial}
      placeholder="Markdown: # heading, - list, - [ ] task, **bold**…"
      onInput={fit}
      onBlur={(e) => finish((e.target as HTMLTextAreaElement).value)}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          finish(null);
        } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
          e.preventDefault();
          finish((e.target as HTMLTextAreaElement).value);
        }
      }}
    />
  );
}
