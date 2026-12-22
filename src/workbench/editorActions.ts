// What the editor's right-click menu and its keys do beyond plain editing: jump to a definition, list uses,
// rename, format, and ask the agent about the code. Definitions and uses come from the code map (the index the
// agent uses too, so both see the same code); a file type the map does not parse falls back to reading the text.
import { indentSelection } from "@codemirror/commands";
import { selectSelectionMatches } from "@codemirror/search";
import type { EditorView } from "@codemirror/view";
import { api } from "../api";
import type { CodeLoc } from "../api";
import { askPrompt, findDefinition, formatJson, occurrences, quoteCode, wordAt } from "../codeNav";
import type { AskKind } from "../codeNav";
import { focusComposer } from "../commands";
import { attachments, busy, draft, guardAskMode, send, settings, toast } from "../state";
import { promptDialog } from "../ui/Prompt";
import { showLocations } from "../ui/Locations";
import { setLayout } from "./state";

/** Jump to a line of a file (opening it), and select `word` on that line when it is there. */
export type Reveal = (path: string, line: number, word?: string) => unknown;

const SMALL_FILE = 12_000;

const ext = (path: string) => /\.([a-z0-9]+)$/i.exec(path)?.[1]?.toLowerCase() ?? "";

/** The path from the open folder, with `/` (the whole path when it is outside the folder). */
export function relPath(path: string): string {
  const ws = (settings.value?.workspace ?? "").replace(/[\\/]+$/, "");
  const rel = ws && path.toLowerCase().startsWith(ws.toLowerCase()) ? path.slice(ws.length) : path;
  return rel.replace(/^[\\/]/, "").replace(/\\/g, "/");
}

/** The name at the cursor, or the selection when it is one name. */
export function nameAtCursor(view: EditorView): string | null {
  const { main } = view.state.selection;
  const line = view.state.doc.lineAt(main.head);
  if (!main.empty) {
    const t = view.state.sliceDoc(main.from, main.to);
    return /^[A-Za-z_$][\w$]*$/.test(t) ? t : null;
  }
  return wordAt(line.text, main.head - line.from)?.word ?? null;
}

/** Select a stretch of the open file and bring it into view. */
function selectRange(view: EditorView, from: number, to: number) {
  view.dispatch({ selection: { anchor: from, head: to }, scrollIntoView: true });
  view.focus();
}

const needName = () => toast("Put the cursor on a name first.", "info");

/** Go to the definition of the name at the cursor. */
export async function goToDefinition(view: EditorView, path: string, reveal: Reveal) {
  const word = nameAtCursor(view);
  if (!word) return needName();
  const here = view.state.doc.lineAt(view.state.selection.main.head).number;
  let found: CodeLoc[] = [];
  try {
    found = (await api.codeDefs(word)) ?? [];
  } catch {
    /* no folder open, or the map is not available: read the file instead */
  }
  // the declaration the cursor is already on is not an answer, unless it is the only one
  const others = found.filter((d) => !(d.path.toLowerCase() === path.toLowerCase() && d.line === here));
  const list = others.length ? others : found;
  if (list.length === 1) return void reveal(list[0].path, list[0].line, word);
  if (list.length > 1) {
    return showLocations({ title: `Definitions of ${word}`, items: list, pick: (l) => void reveal(l.path, l.line, l.name) });
  }
  const text = view.state.doc.toString();
  const head = view.state.selection.main.head;
  const at = findDefinition(text, word, ext(path), wordAt(text, head)?.from ?? -1);
  if (at === null) return toast(`No definition of “${word}” found. The code map covers Python, JS/TS, Rust, Go, Java, C, C++ and C# files in the open folder.`, "info");
  selectRange(view, at, at + word.length);
}

/** List where the name at the cursor is defined and used. */
export async function findReferences(view: EditorView, path: string, reveal: Reveal) {
  const word = nameAtCursor(view);
  if (!word) return needName();
  let defs: CodeLoc[] = [];
  let refs: CodeLoc[] = [];
  try {
    const [d, r] = await Promise.all([api.codeDefs(word), api.codeRefs(word)]);
    defs = d ?? [];
    refs = r ?? [];
  } catch {
    /* fall through to this file */
  }
  const items = [...defs, ...refs];
  if (items.length) {
    return showLocations({
      title: `References to ${word}: ${defs.length} definition${defs.length === 1 ? "" : "s"}, ${refs.length} use${refs.length === 1 ? "" : "s"}`,
      note: "Calls and type uses found by the code map. Use Find in the editor for other mentions (strings, comments).",
      items,
      pick: (l) => void reveal(l.path, l.line, word),
    });
  }
  // not a file type the map parses: every whole-word match in this file, selected
  const n = occurrences(view.state.doc.toString(), word).length;
  if (!n) return toast(`No uses of “${word}” found.`, "info");
  selectAllOf(view);
  toast(`${n} match${n === 1 ? "" : "es"} for “${word}” in ${relPath(path)} (the code map doesn't parse this file type).`, "info");
}

/** Select the name at the cursor, then every other whole-word match of it: typing changes them all. */
function selectAllOf(view: EditorView) {
  const { main } = view.state.selection;
  if (main.empty) {
    const line = view.state.doc.lineAt(main.head);
    const w = wordAt(line.text, main.head - line.from);
    if (w) view.dispatch({ selection: { anchor: line.from + w.from, head: line.from + w.to } });
  }
  view.focus();
  selectSelectionMatches(view);
}

export function changeAllOccurrences(view: EditorView) {
  const word = nameAtCursor(view);
  if (!word) return needName();
  selectAllOf(view);
}

/** Rename the name at the cursor everywhere in this file, as one undoable change. */
export async function renameSymbol(view: EditorView, path: string) {
  if (view.state.readOnly) return toast("This file is read-only.", "info");
  const word = nameAtCursor(view);
  if (!word) return needName();
  const next = await promptDialog({
    title: `Rename “${word}”`,
    label: "New name (in this file)",
    value: word,
    confirm: "Rename",
    check: (v) => (/^[A-Za-z_$][\w$]*$/.test(v) ? null : "A name is letters, digits, _ and $, and does not start with a digit."),
  });
  if (next === null || next === word) return;
  const at = occurrences(view.state.doc.toString(), word);
  if (!at.length) return;
  view.dispatch({ changes: at.map((from) => ({ from, to: from + word.length, insert: next })), userEvent: "input.rename" });
  view.focus();
  toast(
    `Renamed ${at.length} “${word}” to “${next}” in ${relPath(path)}. Only this file: other files, and the same word in strings or comments, are treated alike.`,
    "info",
  );
}

/** Format the whole file: JSON is pretty-printed, anything else is re-indented by its language's rules. */
export function formatDocument(view: EditorView, path: string) {
  if (view.state.readOnly) return toast("This file is read-only.", "info");
  const text = view.state.doc.toString();
  if (ext(path) === "json") {
    const out = formatJson(text);
    if (out === null) return toast(/^\s*[{[]/.test(text) ? "Already formatted, or not valid JSON." : "Not valid JSON.", "info");
    view.dispatch({ changes: { from: 0, to: text.length, insert: out }, userEvent: "input.format" });
    return void view.focus();
  }
  const keep = view.state.selection.main.head;
  view.dispatch({ selection: { anchor: 0, head: text.length } });
  indentSelection(view);
  const len = view.state.doc.length;
  view.dispatch({ selection: { anchor: Math.min(keep, len) }, scrollIntoView: true });
  view.focus();
  toast(view.state.doc.toString() === text ? "Already indented." : "Re-indented. There is no code formatter for this file type; spacing and line breaks are unchanged.", "info");
}

function openChat() {
  setLayout({ chatOpen: true });
}

/** Add the file to the next message. */
export function addFileToChat(path: string) {
  if (!attachments.value.includes(path)) attachments.value = [...attachments.value, path];
  openChat();
  toast("Added to chat", "info");
}

/** The selected lines, or null when nothing is selected. */
function selection(view: EditorView): { code: string; lines: [number, number] } | null {
  const { main } = view.state.selection;
  if (main.empty) return null;
  const doc = view.state.doc;
  return { code: view.state.sliceDoc(main.from, main.to), lines: [doc.lineAt(main.from).number, doc.lineAt(main.to).number] };
}

/** Put the selected code in the message box, with where it is from, and focus it. */
export function addSelectionToChat(view: EditorView, path: string) {
  const s = selection(view);
  if (!s) return addFileToChat(path);
  const quoted = quoteCode(relPath(path), s.code, s.lines);
  draft.value = `${draft.value ? draft.value + "\n\n" : ""}${quoted}\n\n`;
  openChat();
  focusComposer();
}

/** Ask the agent about the selected code, or the whole file when nothing is selected: explain it, fix it, review it. */
export async function askAbout(kind: AskKind, view: EditorView, path: string) {
  const rel = relPath(path);
  const s = selection(view);
  const doc = view.state.doc;
  let quoted: string;
  if (s) quoted = quoteCode(rel, s.code, s.lines);
  else if (doc.length <= SMALL_FILE) quoted = quoteCode(rel, doc.toString());
  else {
    // too long to paste into the message: attach the file, which the agent reads in full
    if (!attachments.value.includes(path)) attachments.value = [...attachments.value, path];
    quoted = `(the file ${rel} is attached)`;
  }
  const text = askPrompt(kind, quoted);
  openChat();
  if (busy.value) {
    draft.value = text;
    focusComposer();
    return toast("The agent is working. Your request is in the message box: send it when it has finished.", "info");
  }
  if (!(await guardAskMode(text))) return;
  await send(text);
}
