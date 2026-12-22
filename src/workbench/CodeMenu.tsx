import { EditorView } from "@codemirror/view";
import { gotoLine } from "@codemirror/search";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { togglePalette } from "../commands";
import { Icon } from "../icons";
import { copy, insert, selectedText } from "../ui/TextMenu";
import type { TextTarget } from "../ui/TextMenu";
import { active } from "./state";
import { isMainEditor, revealAt } from "./Editor";
import {
  addFileToChat, addSelectionToChat, askAbout, changeAllOccurrences, findReferences, formatDocument, goToDefinition, nameAtCursor, renameSymbol,
} from "./editorActions";

type IconName = Parameters<typeof Icon>[0]["name"];
type Item = "sep" | { label: string; keys?: string; icon?: IconName; off?: boolean; on: () => unknown; detail?: string };

interface Open {
  x: number;
  y: number;
  view: EditorView;
  path: string;
}

/** Put the cursor where the right-click landed, unless it landed inside the selection (then the selection stays). */
function placeCursor(view: EditorView, x: number, y: number) {
  const pos = view.posAtCoords({ x, y });
  if (pos == null) return;
  const sel = view.state.selection.main;
  if (sel.empty || pos < sel.from || pos > sel.to) view.dispatch({ selection: { anchor: pos } });
}

/**
 * Right-click menu of the main code editor: go to definition and references, ask the agent about the code, rename and
 * format, then cut, copy and paste. It replaces the plain text menu there; other text keeps that one.
 */
export function CodeMenuHost() {
  const [m, setM] = useState<Open | null>(null);
  useEffect(() => {
    const on = (ev: MouseEvent) => {
      const el = ev.target instanceof Element ? ev.target.closest(".cm-editor") : null;
      const view = el ? EditorView.findFromDOM(el as HTMLElement) : null;
      const path = active.value;
      if (!view || !path || !isMainEditor(view)) return;
      if (import.meta.env.DEV && ev.shiftKey) return; // Shift+right-click: the WebView's own menu, for Inspect
      ev.preventDefault(); // the plain text menu sees this and stays out
      placeCursor(view, ev.clientX, ev.clientY);
      setM({ x: ev.clientX, y: ev.clientY, view, path });
    };
    // capture: before the plain text menu, which listens on the way back up
    window.addEventListener("contextmenu", on, true);
    return () => window.removeEventListener("contextmenu", on, true);
  }, []);
  return m ? <CodeMenu m={m} onClose={() => setM(null)} /> : null;
}

function CodeMenu({ m, onClose }: { m: Open; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: m.x, top: m.y });
  const { view, path } = m;
  const target: TextTarget = { kind: "code", view };
  const sel = selectedText(target);
  const ro = view.state.readOnly;
  const word = nameAtCursor(view);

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
  // keep the whole menu on screen: it is tall
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    setPos({ left: Math.max(4, Math.min(m.x, window.innerWidth - w - 8)), top: Math.max(4, Math.min(m.y, window.innerHeight - h - 8)) });
  }, []);

  const items: Item[] = [
    { label: "Go to Definition", keys: "F12", icon: "search", off: !word, on: () => goToDefinition(view, path, revealAt) },
    { label: "Find All References", keys: "Shift+Alt+F12", off: !word, on: () => findReferences(view, path, revealAt) },
    { label: "Go to Line…", keys: "Ctrl+Alt+G", on: () => { view.focus(); gotoLine(view); } },
    "sep",
    { label: "Add File to Chat", icon: "paperclip", on: () => addFileToChat(path) },
    { label: "Add Selection to Chat", off: !sel, on: () => addSelectionToChat(view, path) },
    { label: "Explain", icon: "bulb", detail: sel ? "selection" : "file", on: () => askAbout("explain", view, path) },
    { label: "Fix", icon: "wrench", detail: sel ? "selection" : "file", off: ro, on: () => askAbout("fix", view, path) },
    { label: "Code Review", icon: "checklist", detail: sel ? "selection" : "file", on: () => askAbout("review", view, path) },
    "sep",
    { label: "Rename Symbol", keys: "F2", icon: "pencil", detail: "this file", off: !word || ro, on: () => renameSymbol(view, path) },
    { label: "Change All Occurrences", keys: "Ctrl+F2", off: !word, on: () => changeAllOccurrences(view) },
    { label: "Format Document", keys: "Shift+Alt+F", off: ro, on: () => formatDocument(view, path) },
    "sep",
    ...(ro ? [] : [{ label: "Cut", keys: "Ctrl+X", off: !sel, on: async () => { await copy(sel); insert(target, ""); } } as Item]),
    { label: "Copy", keys: "Ctrl+C", off: !sel, on: () => copy(sel) },
    ...(ro ? [] : [{ label: "Paste", keys: "Ctrl+V", on: async () => { try { insert(target, await navigator.clipboard.readText()); } catch { /* no clipboard access */ } } } as Item]),
    "sep",
    { label: "Command Palette…", keys: "Ctrl+Shift+P", icon: "terminal", on: () => togglePalette(true) },
  ];

  const run = (f: () => unknown) => () => {
    onClose();
    void f();
  };
  return (
    // mousedown is kept from moving the focus, so the editor keeps its selection while you pick an item
    <div class="ctx-menu mb-menu code-menu" role="menu" ref={ref} style={{ left: `${pos.left}px`, top: `${pos.top}px` }} onMouseDown={(e) => e.preventDefault()}>
      {items.map((it, n) =>
        it === "sep" ? (
          <div key={n} class="menu-sep" />
        ) : (
          <button key={n} role="menuitem" class="menu-item mb-item" disabled={it.off} onClick={run(it.on)}>
            <span class="mb-ico">{it.icon ? <Icon name={it.icon} size={13} /> : null}</span>
            <span class="mb-label ellipsis">
              {it.label}
              {it.detail && <span class="mb-detail"> {it.detail}</span>}
            </span>
            {it.keys && <kbd>{it.keys}</kbd>}
          </button>
        ),
      )}
    </div>
  );
}
