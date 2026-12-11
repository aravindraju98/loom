// "@" in the message box: type part of a file's name, pick it, and the file is attached to the message.
import { useEffect, useState } from "preact/hooks";
import { api } from "./api";
import { attachments, settings } from "./state";

/** The "@word" being typed just before the caret, or null. */
export function mentionAt(text: string, caret: number): { start: number; query: string } | null {
  const m = /(^|\s)@([^\s@]*)$/.exec(text.slice(0, caret));
  return m ? { start: caret - m[2].length - 1, query: m[2] } : null;
}

/** Put the picked file in place of "@word" and attach it. Returns the new text and caret. */
export function applyMention(text: string, at: { start: number; query: string }, rel: string): { text: string; caret: number } {
  const end = at.start + 1 + at.query.length;
  const ins = `@${rel} `;
  return { text: text.slice(0, at.start) + ins + text.slice(end), caret: at.start + ins.length };
}

export interface MentionState {
  open: boolean;
  items: { path: string; rel: string }[];
  sel: number;
}

/** Finds files for the "@word" at the caret (debounced). */
export function useMention(text: string, caret: number) {
  const at = settings.value?.workspace ? mentionAt(text, caret) : null;
  const [items, setItems] = useState<{ path: string; rel: string }[]>([]);
  const [sel, setSel] = useState(0);
  const [closedFor, setClosedFor] = useState<number | null>(null);
  const q = at?.query ?? null;
  useEffect(() => {
    if (q === null) {
      setItems([]);
      return;
    }
    let alive = true;
    const t = setTimeout(() => {
      void api.fsFind(q, 8).then((r) => {
        if (alive) {
          setItems(r);
          setSel(0);
        }
      }).catch(() => alive && setItems([]));
    }, 90);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [q]);
  const open = !!at && items.length > 0 && closedFor !== at.start;
  return {
    at, items, sel, open,
    move: (d: number) => setSel((s) => (s + d + items.length) % items.length),
    close: () => at && setClosedFor(at.start),
    pick: (i: number) => {
      const f = items[i];
      if (!f || !at) return null;
      if (!attachments.value.includes(f.path)) attachments.value = [...attachments.value, f.path];
      setItems([]);
      return applyMention(text, at, f.rel);
    },
  };
}

export function MentionMenu({ items, sel, onPick }: { items: { path: string; rel: string }[]; sel: number; onPick: (i: number) => void }) {
  return (
    <div class="mention-menu" role="listbox" aria-label="Attach a file">
      {items.map((f, i) => {
        const cut = f.rel.lastIndexOf("/");
        return (
          <button
            key={f.path}
            role="option"
            aria-selected={i === sel}
            class={`mention-item ${i === sel ? "on" : ""}`}
            // mousedown, so the message box keeps its focus and caret
            onMouseDown={(e) => {
              e.preventDefault();
              onPick(i);
            }}
          >
            <span class="mention-name">{f.rel.slice(cut + 1)}</span>
            <span class="mention-dir ellipsis">{cut > 0 ? f.rel.slice(0, cut) : ""}</span>
          </button>
        );
      })}
      <div class="mention-hint hint small">↑↓ to choose · Enter or Tab attaches the file · Esc closes</div>
    </div>
  );
}
