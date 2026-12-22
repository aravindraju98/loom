// Right-click menu for text: Cut, Copy, Paste, Select all where they make sense, in place of the WebView's own
// menu (Back, Print, Inspect…), which is never shown. Menus of our own (the file explorer's) call preventDefault
// first and are left alone. In `npm run tauri dev`, Shift+right-click still opens the WebView's menu, for Inspect.
import { EditorView } from "@codemirror/view";
import { useEffect, useRef, useState } from "preact/hooks";

/** Where the right-click landed: a text field, a code editor, or plain text with a selection. */
export type TextTarget =
  | { kind: "field"; el: HTMLInputElement | HTMLTextAreaElement }
  | { kind: "code"; view: EditorView }
  | { kind: "editable"; el: HTMLElement }
  | { kind: "text" };

const TEXT_INPUTS = new Set(["text", "search", "url", "email", "tel", "password", "number", ""]);

/** The text target under `node`, or null when there is nothing to edit or copy there. */
export function textTargetOf(node: EventTarget | null, selection: string): TextTarget | null {
  const el = node instanceof Element ? node : node instanceof Node ? node.parentElement : null;
  if (!el) return selection ? { kind: "text" } : null;
  const cm = el.closest(".cm-editor");
  if (cm) {
    const view = EditorView.findFromDOM(cm as HTMLElement);
    if (view) return { kind: "code", view };
  }
  if (el instanceof HTMLTextAreaElement) return { kind: "field", el };
  if (el instanceof HTMLInputElement && TEXT_INPUTS.has(el.type)) return { kind: "field", el };
  const editable = el.closest<HTMLElement>("[contenteditable]:not([contenteditable='false'])");
  if (editable) return { kind: "editable", el: editable };
  return selection ? { kind: "text" } : null;
}

interface Menu {
  x: number;
  y: number;
  t: TextTarget;
}

export function selectedText(t: TextTarget): string {
  if (t.kind === "code") return t.view.state.selection.ranges.map((r) => t.view.state.sliceDoc(r.from, r.to)).join("\n");
  if (t.kind === "field") return t.el.value.slice(t.el.selectionStart ?? 0, t.el.selectionEnd ?? 0);
  return window.getSelection()?.toString() ?? "";
}

export function readOnly(t: TextTarget): boolean {
  if (t.kind === "code") return t.view.state.readOnly;
  if (t.kind === "field") return t.el.readOnly || t.el.disabled;
  return t.kind === "text";
}

/** Put text where the selection is, the way typing would (undo and the app's input handlers see it). */
export function insert(t: TextTarget, text: string) {
  if (t.kind === "code") {
    t.view.dispatch(t.view.state.replaceSelection(text), { userEvent: "input.paste", scrollIntoView: true });
    t.view.focus();
    return;
  }
  if (t.kind === "field" || t.kind === "editable") {
    t.el.focus();
    // insertText keeps the field's undo history and fires its input event
    if (!document.execCommand("insertText", false, text) && t.kind === "field") {
      const s = t.el.selectionStart ?? t.el.value.length;
      t.el.setRangeText(text, s, t.el.selectionEnd ?? s, "end");
      t.el.dispatchEvent(new Event("input", { bubbles: true }));
    }
  }
}

export async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    document.execCommand("copy");
  }
}

function TextMenu({ m, onClose }: { m: Menu; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const t = m.t;
  const sel = selectedText(t);
  const ro = readOnly(t);
  useEffect(() => {
    const off = (ev: MouseEvent) => !ref.current?.contains(ev.target as Node) && onClose();
    const esc = (ev: KeyboardEvent) => ev.key === "Escape" && onClose();
    window.addEventListener("mousedown", off, true);
    window.addEventListener("keydown", esc, true);
    window.addEventListener("blur", onClose);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("mousedown", off, true);
      window.removeEventListener("keydown", esc, true);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("resize", onClose);
    };
  }, []);
  const run = (f: () => void | Promise<void>) => () => {
    onClose();
    void f();
  };
  const items: { label: string; keys: string; on: () => void | Promise<void>; off?: boolean }[] = [];
  if (!ro) items.push({ label: "Cut", keys: "Ctrl+X", off: !sel, on: async () => { await copy(sel); insert(t, ""); } });
  items.push({ label: "Copy", keys: "Ctrl+C", off: !sel, on: () => copy(sel) });
  if (!ro) items.push({ label: "Paste", keys: "Ctrl+V", on: async () => { try { insert(t, await navigator.clipboard.readText()); } catch { /* no clipboard access */ } } });
  if (t.kind !== "text") {
    items.push({
      label: "Select all", keys: "Ctrl+A", on: () => {
        if (t.kind === "code") { t.view.dispatch({ selection: { anchor: 0, head: t.view.state.doc.length } }); t.view.focus(); }
        else if (t.kind === "field") { t.el.focus(); t.el.select(); }
        else { t.el.focus(); document.execCommand("selectAll"); }
      },
    });
  }
  const left = Math.min(m.x, window.innerWidth - 210);
  const top = Math.min(m.y, window.innerHeight - (items.length * 30 + 12));
  return (
    // mousedown is kept from moving the focus, so the field keeps its selection while you pick an item
    <div class="ctx-menu text-menu" role="menu" ref={ref} style={{ left, top }} onMouseDown={(e) => e.preventDefault()}>
      {items.map((i) => (
        <button key={i.label} role="menuitem" class="menu-item" disabled={i.off} onClick={run(i.on)}>
          {i.label} <kbd>{i.keys}</kbd>
        </button>
      ))}
    </div>
  );
}

/** Mount once: replaces the WebView's right-click menu everywhere in the app. */
export function TextMenuHost() {
  const [m, setM] = useState<Menu | null>(null);
  useEffect(() => {
    const on = (ev: MouseEvent) => {
      // a menu of our own already handled it
      if (ev.defaultPrevented) return;
      if (import.meta.env.DEV && ev.shiftKey) return;
      ev.preventDefault();
      const t = textTargetOf(ev.target, window.getSelection()?.toString() ?? "");
      setM(t ? { x: ev.clientX, y: ev.clientY, t } : null);
    };
    // bubble phase: the explorer's own handlers run first
    window.addEventListener("contextmenu", on);
    return () => window.removeEventListener("contextmenu", on);
  }, []);
  return m ? <TextMenu m={m} onClose={() => setM(null)} /> : null;
}
