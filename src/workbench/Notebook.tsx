import { useEffect, useRef, useState } from "preact/hooks";
import { Compartment, EditorState } from "@codemirror/state";
import { EditorView, drawSelection, keymap } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { bracketMatching, indentOnInput, syntaxHighlighting } from "@codemirror/language";
import { closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { Icon } from "../icons";
import { md, sanitizeHtml } from "../markdown";
import { highlight, language, theme } from "./cm";
import {
  changeType, clearOutputs, joinText, moveCell, newCell, notebookLanguage, parseNotebook, serializeNotebook, setSource, stripAnsi,
} from "./nbformat";
import type { Cell, CellType, Format, NotebookDoc, Output } from "./nbformat";
import { dirty, files, saveFile, setDirty } from "./state";

interface Doc {
  nb: NotebookDoc;
  format: Format;
  /** a stable key per cell, for the editors */
  keys: string[];
  /** the file text this was parsed from */
  saved: string;
}

type CellCmd = "up" | "down" | "delete" | "clear" | "addCode" | "addMd" | CellType;

/** Notebooks being edited, kept across tab switches. */
const docs = new Map<string, Doc>();
let keySeq = 0;
const key = () => `c${++keySeq}`;

const cellTheme = EditorView.theme({ "&": { height: "auto", backgroundColor: "transparent" }, ".cm-content": { padding: "8px 0" } });

/** A small CodeMirror for one cell. Its text is owned by the editor; changes are reported up. */
function CellEditor({ text, lang, autofocus, onChange, keys }: {
  text: string;
  lang: string;
  autofocus?: boolean;
  onChange: (t: string) => void;
  keys: { save: () => void; leave?: () => void; move: (by: number) => void };
}) {
  const host = useRef<HTMLDivElement>(null);
  const cb = useRef({ onChange, keys });
  cb.current = { onChange, keys };
  useEffect(() => {
    const comp = new Compartment();
    const view = new EditorView({
      parent: host.current!,
      state: EditorState.create({
        doc: text,
        extensions: [
          history(),
          drawSelection(),
          indentOnInput(),
          bracketMatching(),
          closeBrackets(),
          syntaxHighlighting(highlight),
          keymap.of([
            { key: "Mod-s", preventDefault: true, run: () => (cb.current.keys.save(), true) },
            { key: "Shift-Enter", run: () => (cb.current.keys.leave ? (cb.current.keys.leave(), true) : false) },
            { key: "Escape", run: () => (cb.current.keys.leave ? (cb.current.keys.leave(), true) : false) },
            { key: "Alt-ArrowUp", preventDefault: true, run: () => (cb.current.keys.move(-1), true) },
            { key: "Alt-ArrowDown", preventDefault: true, run: () => (cb.current.keys.move(1), true) },
            ...closeBracketsKeymap, ...defaultKeymap, ...historyKeymap, indentWithTab,
          ]),
          comp.of([]),
          theme,
          cellTheme,
          EditorView.lineWrapping,
          EditorView.updateListener.of((u) => u.docChanged && cb.current.onChange(u.state.doc.toString())),
        ],
      }),
    });
    if (autofocus) view.focus();
    let alive = true;
    void language(lang).then((ext) => alive && view.dispatch({ effects: comp.reconfigure(ext) }));
    return () => {
      alive = false;
      view.destroy();
    };
  }, []);
  return <div class="nb-cm" ref={host} />;
}

function OutputView({ o }: { o: Output }) {
  const [all, setAll] = useState(false);
  let body;
  if (o.output_type === "stream") {
    body = <pre class={`nb-stream ${o.name === "stderr" ? "err" : ""}`}>{joinText(o.text)}</pre>;
  } else if (o.output_type === "error") {
    body = <pre class="nb-stream err">{stripAnsi((o.traceback ?? []).join("\n")) || `${o.ename}: ${o.evalue}`}</pre>;
  } else {
    const d = o.data ?? {};
    const img = (["image/png", "image/jpeg", "image/gif"] as const).find((t) => typeof joinText(d[t]) === "string" && joinText(d[t]));
    if (img) body = <img class="nb-img" alt="output" src={`data:${img};base64,${joinText(d[img]).replace(/\s/g, "")}`} />;
    else if (d["image/svg+xml"]) body = <img class="nb-img" alt="output" src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(joinText(d["image/svg+xml"]))}`} />;
    else if (d["text/html"]) body = <div class="nb-html md" dangerouslySetInnerHTML={{ __html: sanitizeHtml(joinText(d["text/html"])) }} />;
    else if (d["text/markdown"]) body = <div class="md" dangerouslySetInnerHTML={{ __html: md(joinText(d["text/markdown"])) }} />;
    else if (d["text/plain"]) body = <pre class="nb-stream">{joinText(d["text/plain"])}</pre>;
    else body = <div class="hint">({Object.keys(d).join(", ") || o.output_type} output not shown)</div>;
  }
  return (
    <div class={`nb-out ${all ? "all" : ""}`}>
      {body}
      {!all && <button class="nb-more chip-btn" onClick={() => setAll(true)}>Show all</button>}
    </div>
  );
}

function CellView({ cell, i, n, lang, active, editing, onFocus, onEdit, onChange, onCmd, save }: {
  cell: Cell;
  i: number;
  n: number;
  lang: string;
  active: boolean;
  editing: boolean;
  onFocus: () => void;
  onEdit: (on: boolean) => void;
  onChange: (text: string) => void;
  onCmd: (cmd: CellCmd) => void;
  save: () => void;
}) {
  const text = joinText(cell.source);
  const isCode = cell.cell_type === "code";
  const keys = { save, move: (by: number) => onCmd(by < 0 ? "up" : "down"), leave: isCode ? undefined : () => onEdit(false) };
  return (
    <div class={`nb-cell ${active ? "active" : ""} ${cell.cell_type}`} onMouseDown={onFocus} onFocusCapture={onFocus}>
      <div class="nb-gutter" aria-hidden="true">{isCode ? `[${cell.execution_count ?? " "}]` : ""}</div>
      <div class="nb-main">
        <div class="nb-tools" role="toolbar" aria-label={`Cell ${i + 1}`}>
          <select class="mini" value={cell.cell_type} aria-label="Cell type" onChange={(e) => onCmd((e.target as HTMLSelectElement).value as CellType)}>
            <option value="code">Code</option>
            <option value="markdown">Markdown</option>
            <option value="raw">Raw</option>
          </select>
          <button class="icon-btn sm" title="Move up (Alt+↑)" aria-label="Move up" disabled={i === 0} onClick={() => onCmd("up")}><span class="rot180"><Icon name="chevron" size={13} /></span></button>
          <button class="icon-btn sm" title="Move down (Alt+↓)" aria-label="Move down" disabled={i === n - 1} onClick={() => onCmd("down")}><Icon name="chevron" size={13} /></button>
          {isCode && (cell.outputs?.length ?? 0) > 0 && <button class="chip-btn" onClick={() => onCmd("clear")}>Clear output</button>}
          <button class="chip-btn" onClick={() => onCmd("addCode")}>+ Code</button>
          <button class="chip-btn" onClick={() => onCmd("addMd")}>+ Markdown</button>
          <button class="icon-btn sm" title="Delete cell" aria-label="Delete cell" onClick={() => onCmd("delete")}><Icon name="trash" size={13} /></button>
        </div>
        {isCode || cell.cell_type === "raw" || editing ? (
          <CellEditor text={text} lang={isCode ? lang : cell.cell_type === "markdown" ? "markdown" : ""} autofocus={editing && !isCode} onChange={onChange} keys={keys} />
        ) : (
          <div
            class="nb-md md"
            title="Double-click to edit"
            onDblClick={() => onEdit(true)}
            dangerouslySetInnerHTML={{ __html: text.trim() ? md(text) : '<p class="hint">Empty markdown cell. Double-click to edit.</p>' }}
          />
        )}
        {isCode && (cell.outputs ?? []).map((o, j) => <OutputView key={j} o={o} />)}
      </div>
    </div>
  );
}

/** Cell view of a .ipynb: edit code and markdown cells, see saved outputs. Cells are not run. */
export function NotebookView({ path, onRaw }: { path: string; onRaw: () => void }) {
  const meta = files.value[path];
  const [, rerender] = useState(0);
  const [activeCell, setActive] = useState(0);
  const [editing, setEditing] = useState<string | null>(null);
  const [error, setError] = useState("");

  // (re)parse when the file on disk changed and there are no unsaved edits here
  let doc = docs.get(path);
  if (meta && !meta.error && (!doc || doc.saved !== meta.saved)) {
    if (!doc || !isDirtyDoc(path)) {
      try {
        const { nb, format } = parseNotebook(meta.saved);
        doc = { nb, format, keys: nb.cells.map(key), saved: meta.saved };
        docs.set(path, doc);
        if (error) setError("");
      } catch (e) {
        if (!error) setError((e as Error).message);
      }
    }
  }
  useEffect(() => () => {
    // closed tab: forget
    if (!files.value[path]) docs.delete(path);
  }, [path]);

  if (!meta) return <div class="editor-msg hint">Opening…</div>;
  if (meta.error) return <div class="editor-msg"><div class="hint">{meta.error}</div></div>;
  if (error || !doc) {
    return (
      <div class="editor-msg">
        <div class="hint">Can't show this notebook as cells: {error}</div>
        <button onClick={onRaw}>Open as JSON</button>
      </div>
    );
  }
  const d = doc;
  const lang = notebookLanguage(d.nb);
  const update = (cells: Cell[], keys: string[] = d.keys) => {
    d.nb = { ...d.nb, cells };
    d.keys = keys;
    setDirty(path, true);
    rerender((x) => x + 1);
  };
  const save = async () => {
    const text = serializeNotebook(d.nb, d.format);
    // after a change on disk the bar above says saving overwrites it: so it does
    if (await saveFile(path, text, !!files.value[path]?.conflict)) d.saved = text;
  };
  const cmd = (i: number) => (c: CellCmd) => {
    const cells = d.nb.cells;
    const ks = d.keys;
    const insert = (type: CellType) => {
      update([...cells.slice(0, i + 1), newCell(d.nb, type), ...cells.slice(i + 1)], [...ks.slice(0, i + 1), key(), ...ks.slice(i + 1)]);
      setActive(i + 1);
      if (type === "markdown") setEditing(d.keys[i + 1]);
    };
    switch (c) {
      case "up":
      case "down": {
        const by = c === "up" ? -1 : 1;
        update(moveCell(cells, i, by), moveCell(ks, i, by));
        setActive(Math.max(0, Math.min(cells.length - 1, i + by)));
        break;
      }
      case "delete":
        update(cells.filter((_, j) => j !== i), ks.filter((_, j) => j !== i));
        setActive(Math.max(0, Math.min(i, cells.length - 2)));
        break;
      case "clear": update(cells.map((x, j) => (j === i ? clearOutputs(x) : x))); break;
      case "addCode": insert("code"); break;
      case "addMd": insert("markdown"); break;
      default: update(cells.map((x, j) => (j === i ? changeType(d.nb, x, c) : x)));
    }
  };

  return (
    <div
      class="nb"
      onKeyDown={(e) => {
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
          e.preventDefault();
          void save();
        }
      }}
    >
      <div class="editor-bar nb-bar">
        <span class="grow hint">
          Notebook · {d.nb.cells.length} cell{d.nb.cells.length === 1 ? "" : "s"} · {lang} · outputs are the saved ones (cells aren't run here)
        </span>
        <button onClick={() => cmd(d.nb.cells.length - 1)("addCode")}>+ Code</button>
        <button onClick={() => cmd(d.nb.cells.length - 1)("addMd")}>+ Markdown</button>
        <button title={isDirtyDoc(path) ? "Save first" : "Show the notebook's JSON"} disabled={isDirtyDoc(path)} onClick={onRaw}>Raw JSON</button>
      </div>
      {meta.conflict && <div class="editor-bar warn" role="alert"><span class="grow">This notebook changed on disk while you were editing it. Saving will overwrite it.</span></div>}
      <div class="nb-cells">
        {d.nb.cells.map((c, i) => (
          <CellView
            key={d.keys[i]}
            cell={c}
            i={i}
            n={d.nb.cells.length}
            lang={lang}
            active={i === activeCell}
            editing={editing === d.keys[i]}
            onFocus={() => i !== activeCell && setActive(i)}
            onEdit={(on) => setEditing(on ? d.keys[i] : null)}
            onChange={(text) => {
              // the editor owns the text: update the model without re-rendering the cell
              d.nb.cells = d.nb.cells.map((x, j) => (j === i ? setSource(x, text) : x));
              setDirty(path, true);
            }}
            onCmd={cmd(i)}
            save={() => void save()}
          />
        ))}
        {d.nb.cells.length === 0 && <div class="hint nb-empty">Empty notebook. Add a cell above.</div>}
      </div>
    </div>
  );
}

function isDirtyDoc(path: string): boolean {
  return dirty.value.has(path);
}
