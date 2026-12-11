import { useEffect, useRef, useState } from "preact/hooks";
import { signal } from "@preact/signals";
import { Compartment, EditorState } from "@codemirror/state";
import {
  EditorView, crosshairCursor, drawSelection, dropCursor, highlightActiveLine, highlightActiveLineGutter, highlightSpecialChars,
  keymap, lineNumbers, rectangularSelection,
} from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { highlightSelectionMatches, search, searchKeymap } from "@codemirror/search";
import { bracketMatching, foldGutter, foldKeymap, indentOnInput, syntaxHighlighting } from "@codemirror/language";
import { closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { getChunks, unifiedMergeView } from "@codemirror/merge";
import { Icon } from "../icons";
import { approvePlanDoc, attachments, busy, pendingPlan, planSaveHook, toast } from "../state";
import { FileIcon, fileKind } from "./fileIcons";
import {
  active, closeFile, dirty, files, keepAgentChange, reloadFile, revertAgentChange, saveFile, setDirty, tabs,
} from "./state";
import { baseName, tabLabels } from "./tabs";
import { pinTab } from "./tabs";
import { highlight, language, theme } from "./cm";
import { NotebookView } from "./Notebook";
import { MarkdownView } from "./MarkdownView";
import { isMarkdown } from "../mdblocks";


/* ---------- one editor view, one state per open file ---------- */

const states = new Map<string, { state: EditorState; rev: number; agentBase?: string }>();
/** the editor view currently showing a file (its text is newer than `states` while it is open) */
let liveView: { path: string; view: EditorView } | null = null;

/** a language slot per file, so a state made by the Markdown view can be shown by the code view later */
const langs = new Map<string, Compartment>();
const langOf = (path: string) => langs.get(path) ?? (langs.set(path, new Compartment()), langs.get(path)!);

/** The buffer's text (with unsaved edits), or undefined when the file was never shown. */
export function currentText(path: string): string | undefined {
  return liveView?.path === path ? liveView.view.state.doc.toString() : states.get(path)?.state.doc.toString();
}

const saveCurrent = (path: string) => {
  const t = currentText(path);
  if (t != null) void saveFile(path, t);
};

/** Replace the buffer's text from outside the code view (the Markdown view): undo history and unsaved state follow. */
export function setText(path: string, text: string) {
  const meta = files.value[path];
  if (!meta || meta.readonly) return;
  let entry = states.get(path);
  if (!entry || entry.rev !== meta.rev) {
    entry = { state: makeState(path, meta.saved, meta.readonly, meta.agent?.base, langOf(path), () => saveCurrent(path)), rev: meta.rev, agentBase: meta.agent?.base };
  }
  const old = entry.state.doc.toString();
  if (old === text) return;
  states.set(path, { ...entry, state: entry.state.update({ changes: { from: 0, to: old.length, insert: text } }).state });
  setDirty(path, text !== meta.saved);
}

/** Save the open buffer when it has unsaved edits: the plan bar approves the saved file, so the model reads your edits. */
async function saveIfDirty(path: string): Promise<boolean> {
  if (!dirty.value.has(path)) return true;
  const text = currentText(path);
  return text == null ? true : saveFile(path, text);
}
planSaveHook.fn = saveIfDirty;

/**
 * Keep / Revert on each block the agent changed. Keep folds the block into the "before" text, so it is no longer
 * shown as a change; Revert puts the old lines back and saves the file (unless it has other unsaved edits, which
 * are left for you to save). When no block is left, the file goes back to a plain view.
 */
function changeControls(path: string) {
  return (type: "accept" | "reject", action: (e: MouseEvent) => void): HTMLElement => {
    const b = document.createElement("button");
    b.className = `cm-change-btn ${type === "accept" ? "keep" : "revert"}`;
    b.textContent = type === "accept" ? "Keep" : "Revert";
    b.title = type === "accept" ? "Keep this change" : "Put these lines back as they were";
    b.addEventListener("mousedown", (e) => {
      e.preventDefault();
      // before acting: the button is removed with its block
      const host = b.closest(".cm-editor");
      const view = host instanceof HTMLElement ? EditorView.findFromDOM(host) : null;
      const hadEdits = dirty.value.has(path);
      action(e);
      if (!view) return;
      if (type === "reject" && !hadEdits) void saveFile(path, view.state.doc.toString());
      if (!getChunks(view.state)?.chunks.length) {
        // nothing left to review: keep any unsaved text, drop the diff
        states.set(path, { ...states.get(path)!, state: view.state });
        keepAgentChange(path);
      }
    });
    return b;
  };
}

function makeState(path: string, text: string, readonly: boolean, agentBase: string | undefined, lang: Compartment, onSave: () => void): EditorState {
  return EditorState.create({
    doc: text,
    extensions: [
      lineNumbers(),
      highlightActiveLineGutter(),
      highlightSpecialChars(),
      history(),
      foldGutter(),
      drawSelection(),
      dropCursor(),
      EditorState.allowMultipleSelections.of(true),
      indentOnInput(),
      syntaxHighlighting(highlight),
      bracketMatching(),
      closeBrackets(),
      rectangularSelection(),
      crosshairCursor(),
      highlightActiveLine(),
      highlightSelectionMatches(),
      search({ top: true }),
      keymap.of([
        { key: "Mod-s", preventDefault: true, run: () => (onSave(), true) },
        ...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, indentWithTab,
      ]),
      lang.of([]),
      theme,
      EditorState.readOnly.of(readonly),
      EditorView.editable.of(!readonly),
      EditorView.updateListener.of((u) => {
        if (!u.docChanged) return;
        const saved = files.value[path]?.saved ?? "";
        setDirty(path, u.state.doc.toString() !== saved);
      }),
      agentBase !== undefined
        ? unifiedMergeView({ original: agentBase, mergeControls: changeControls(path), highlightChanges: true, gutter: true, syntaxHighlightDeletions: true })
        : [],
    ],
  });
}

function CodeView({ path }: { path: string }) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const lang = { current: langOf(path) };
  const meta = files.value[path];

  const save = () => saveCurrent(path);

  // (re)build the document when the file, its on-disk content or the agent diff changes
  useEffect(() => {
    if (!host.current || !meta || meta.error) return;
    const agentBase = meta.agent?.base;
    let entry = states.get(path);
    if (!entry || entry.rev !== meta.rev || entry.agentBase !== agentBase) {
      // keep unsaved text when only the diff overlay changes
      const text = entry && entry.rev === meta.rev ? entry.state.doc.toString() : meta.saved;
      entry = { state: makeState(path, text, meta.readonly, agentBase, lang.current, save), rev: meta.rev, agentBase };
      states.set(path, entry);
    }
    // the container is re-created while a file loads ("Opening…"): a view left in the old one is invisible
    if (view.current && view.current.dom.parentElement !== host.current) {
      view.current.destroy();
      view.current = null;
    }
    if (!view.current) view.current = new EditorView({ state: entry.state, parent: host.current });
    else view.current.setState(entry.state);
    liveView = { path, view: view.current };
    const kind = fileKind(baseName(path));
    let alive = true;
    void language(kind.lang).then((ext) => {
      if (alive && view.current) view.current.dispatch({ effects: lang.current.reconfigure(ext) });
    });
    return () => {
      alive = false;
      if (view.current) states.set(path, { ...states.get(path)!, state: view.current.state });
    };
  }, [path, meta?.rev, meta?.agent?.base, meta?.error]);

  useEffect(() => () => {
    if (view.current && liveView?.view === view.current) liveView = null;
    view.current?.destroy();
    view.current = null;
  }, []);

  if (!meta) return <div class="editor-msg hint">Opening…</div>;
  if (meta.error) {
    return (
      <div class="editor-msg">
        <div class="hint">{baseName(path)}: {meta.error}</div>
      </div>
    );
  }
  return (
    <div class="code-wrap">
      {meta.conflict && (
        <div class="editor-bar warn" role="alert">
          <span class="grow">This file changed on disk while you were editing it.</span>
          <button onClick={() => void reloadFile(path)}>Reload from disk</button>
          <button onClick={() => { const v = view.current; if (v) void saveFile(path, v.state.doc.toString(), true); }}>Keep mine (overwrite)</button>
        </div>
      )}
      {meta.agent && (
        <div class="editor-bar agent">
          <Icon name="wrench" size={13} />
          <span class="grow">Changes made by the agent are highlighted. Keep or revert each one, or the whole file.</span>
          <button onClick={() => keepAgentChange(path)}>Keep all</button>
          <button class="danger" onClick={() => void revertAgentChange(path)}>Revert file</button>
        </div>
      )}
      {meta.readonly && <div class="editor-bar"><span class="grow hint">Read-only{meta.encoding !== "utf8" ? ` (${meta.encoding})` : ""}</span></div>}
      <div class="code-host" ref={host} />
    </div>
  );
}

/* ---------- tabs + welcome ---------- */

function TabBar() {
  const list = tabs.value;
  const labels = tabLabels(list.map((x) => x.path));
  const close = (p: string) => {
    if (dirty.value.has(p) && !confirm(`${baseName(p)} has unsaved changes. Close without saving?`)) return;
    states.delete(p);
    closeFile(p);
  };
  return (
    <div class="tabbar" role="tablist" aria-label="Open files">
      {list.map((tb) => {
        const on = tb.path === active.value;
        const isDirty = dirty.value.has(tb.path);
        const m = files.value[tb.path];
        return (
          <div
            key={tb.path}
            role="tab"
            aria-selected={on}
            tabIndex={on ? 0 : -1}
            class={`ftab ${on ? "on" : ""} ${tb.preview ? "preview" : ""}`}
            title={tb.path}
            onClick={() => (active.value = tb.path)}
            onDblClick={() => (tabs.value = pinTab(tabs.value, tb.path))}
            onAuxClick={(e) => e.button === 1 && close(tb.path)}
          >
            <FileIcon name={baseName(tb.path)} size={14} />
            <span class="ftab-name">{labels.get(tb.path)}</span>
            {m?.agent && <span class="ftab-agent" title="Agent changes to review" aria-label="Agent changes to review" />}
            <button class={`ftab-x ${isDirty ? "dirty" : ""}`} aria-label={`Close ${baseName(tb.path)}`} onClick={(e) => { e.stopPropagation(); close(tb.path); }}>
              <span class="dot" aria-hidden="true" />
              <span class="x" aria-hidden="true"><Icon name="x" size={12} /></span>
            </button>
          </div>
        );
      })}
    </div>
  );
}

function Breadcrumb({ path }: { path: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div class="crumbs">
      <span class="ellipsis">{path}</span>
      <button class="chip-btn" title="Add this file to the chat as context" onClick={() => { if (!attachments.value.includes(path)) attachments.value = [...attachments.value, path]; toast("Added to chat", "info"); }}>
        Add to chat
      </button>
      <button class="chip-btn" onClick={() => void navigator.clipboard.writeText(path).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1000); })}>
        {copied ? "Copied" : "Copy path"}
      </button>
    </div>
  );
}

/** notebooks shown as JSON instead of cells */
const rawJson = signal<Set<string>>(new Set());
/** Markdown files shown as source instead of rendered */
const mdSource = signal<Set<string>>(new Set());

function MdModeBar({ path, source }: { path: string; source: boolean }) {
  const flip = (toSource: boolean) => {
    const s = new Set(mdSource.value);
    if (toSource) s.add(path);
    else s.delete(path);
    mdSource.value = s;
  };
  return (
    <div class="editor-bar md-mode-bar">
      <span class="grow hint">{source ? "Markdown source" : "Click any part to edit it · Ctrl+S saves"}</span>
      <div class="segmented" role="group" aria-label="Markdown view">
        <button class={source ? "" : "on"} aria-pressed={!source} onClick={() => flip(false)}>Preview</button>
        <button class={source ? "on" : ""} aria-pressed={source} onClick={() => flip(true)}>Source</button>
      </div>
    </div>
  );
}

function MdFile({ path }: { path: string }) {
  const meta = files.value[path];
  if (!meta) return <div class="editor-msg hint">Opening…</div>;
  // agent changes are reviewed as a diff, and errors shown, by the code view
  const canPreview = !meta.error && !meta.agent;
  const source = !canPreview || mdSource.value.has(path);
  return (
    <>
      {canPreview && <MdModeBar path={path} source={source} />}
      {source ? <CodeView key="code" path={path} /> : (
        <MarkdownView key={`md:${path}`} path={path} read={() => currentText(path) ?? files.value[path]?.saved ?? ""}
          write={(t) => setText(path, t)} save={() => {
            const t = currentText(path);
            if (t != null) void saveFile(path, t);
          }} />
      )}
    </>
  );
}

/** Above the plan document the model saved: approve it (automatic or step by step) once you have read and edited it. */
function PlanFileBar({ path }: { path: string }) {
  const d = pendingPlan.value;
  if (!d || d.path.toLowerCase() !== path.toLowerCase()) return null;
  return (
    <div class="editor-bar plan-file-bar" role="region" aria-label="Plan approval">
      <Icon name="layers" size={14} />
      <span class="grow"><b>Plan.</b> Click any part to change it, tick steps, Ctrl+S saves; then Build. The model reads your version.</span>
      <button class="primary" disabled={busy.value} onClick={() => void approvePlanDoc()} title="Carry out the plan">Build</button>
    </div>
  );
}

export function EditorArea({ welcome }: { welcome: preact.ComponentChildren }) {
  const p = active.value;
  return (
    <section class="editor" aria-label="Editor">
      {tabs.value.length > 0 && <TabBar />}
      {p ? (
        <>
          <Breadcrumb path={p} />
          <PlanFileBar path={p} />
          {isMarkdown(p) ? <MdFile path={p} /> : /\.ipynb$/i.test(p) && !rawJson.value.has(p) && !files.value[p]?.agent ? (
            <NotebookView key={`nb:${p}`} path={p} onRaw={() => { states.delete(p); rawJson.value = new Set(rawJson.value).add(p); }} />
          ) : (
            <>
              {/\.ipynb$/i.test(p) && rawJson.value.has(p) && (
                <div class="editor-bar">
                  <span class="grow hint">Notebook JSON</span>
                  <button disabled={dirty.value.has(p)} title={dirty.value.has(p) ? "Save first" : ""} onClick={() => { const s = new Set(rawJson.value); s.delete(p); rawJson.value = s; }}>Cell view</button>
                </div>
              )}
              <CodeView key="code" path={p} />
            </>
          )}
        </>
      ) : (
        welcome
      )}
    </section>
  );
}
