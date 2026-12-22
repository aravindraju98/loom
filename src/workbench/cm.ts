/** CodeMirror look and languages, shared by the file editor and notebook cells. */
import type { Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { HighlightStyle } from "@codemirror/language";
import { tags as t } from "@lezer/highlight";

/* ---------- look ---------- */

export const theme = EditorView.theme({
  "&": { height: "100%", fontSize: "13px", backgroundColor: "var(--bg)", color: "var(--text)" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.55", fontVariantLigatures: "none" },
  ".cm-content": { caretColor: "var(--accent)", padding: "6px 0" },
  ".cm-cursor": { borderLeftColor: "var(--accent)", borderLeftWidth: "2px" },
  ".cm-gutters": { backgroundColor: "var(--bg)", color: "var(--text-3)", border: "none", paddingLeft: "6px" },
  ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--text)" },
  ".cm-activeLine": { backgroundColor: "color-mix(in srgb, var(--surface-3) 45%, transparent)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": { backgroundColor: "color-mix(in srgb, var(--accent) 28%, transparent) !important" },
  ".cm-selectionMatch": { backgroundColor: "color-mix(in srgb, var(--accent) 14%, transparent)" },
  ".cm-matchingBracket": { backgroundColor: "color-mix(in srgb, var(--accent) 22%, transparent)", outline: "none" },
  ".cm-foldGutter span": { color: "var(--text-3)" },
  ".cm-panels": { backgroundColor: "var(--surface)", color: "var(--text)", borderColor: "var(--border)" },
  ".cm-panels input, .cm-panels button": { fontSize: "12px" },
  ".cm-searchMatch": { backgroundColor: "color-mix(in srgb, var(--warn) 30%, transparent)" },
  ".cm-searchMatch-selected": { backgroundColor: "color-mix(in srgb, var(--warn) 55%, transparent)" },
  ".cm-tooltip": { backgroundColor: "var(--surface-2)", border: "1px solid var(--border)", color: "var(--text)" },
  // merge (agent diff) view
  // soft: a faint wash on changed lines, a little more on the exact words that changed, no underlines
  ".cm-changedLine": { backgroundColor: "color-mix(in srgb, var(--ok) 7%, transparent) !important" },
  ".cm-deletedChunk": { backgroundColor: "color-mix(in srgb, var(--bad) 7%, transparent)", paddingLeft: "4px", opacity: "0.8" },
  ".cm-deletedChunk del, .cm-deletedText": { textDecoration: "none", background: "color-mix(in srgb, var(--bad) 12%, transparent)" },
  ".cm-changedText, ins.cm-insertedLine": { background: "color-mix(in srgb, var(--ok) 11%, transparent) !important", textDecoration: "none" },
  ".cm-changeGutter": { width: "2px", paddingLeft: "0" },
  // !important: the merge view's own gutter colours (#8f8 / #fa9) are more specific
  ".cm-changedLineGutter": { background: "color-mix(in srgb, var(--ok) 40%, transparent) !important" },
  ".cm-deletedLineGutter": { background: "color-mix(in srgb, var(--bad) 40%, transparent) !important" },
  // Keep / Revert on each changed block, at its right edge
  ".cm-deletedChunk .cm-chunkButtons": { display: "flex", gap: "4px", zIndex: "3", opacity: "1" },
  ".cm-deletedChunk .cm-change-btn": {
    font: "500 11px var(--sans, inherit)", lineHeight: "16px", padding: "1px 8px", borderRadius: "4px", cursor: "pointer",
    border: "1px solid var(--border)", background: "var(--surface-2)", color: "var(--text-2)", boxShadow: "none",
  },
  ".cm-deletedChunk .cm-change-btn.keep:hover": { borderColor: "color-mix(in srgb, var(--ok) 60%, transparent)", color: "var(--text)", background: "color-mix(in srgb, var(--ok) 16%, var(--surface-2))" },
  ".cm-deletedChunk .cm-change-btn.revert:hover": { borderColor: "color-mix(in srgb, var(--bad) 60%, transparent)", color: "var(--text)", background: "color-mix(in srgb, var(--bad) 16%, var(--surface-2))" },
});

export const highlight = HighlightStyle.define([
  { tag: [t.keyword, t.modifier, t.controlKeyword, t.operatorKeyword], color: "var(--syn-kw)" },
  { tag: [t.string, t.special(t.string), t.regexp, t.inserted], color: "var(--syn-str)" },
  { tag: [t.number, t.bool, t.null, t.atom], color: "var(--syn-num)" },
  { tag: [t.function(t.variableName), t.function(t.propertyName), t.macroName], color: "var(--syn-fn)" },
  { tag: [t.typeName, t.className, t.namespace, t.tagName], color: "var(--syn-type)" },
  { tag: [t.comment, t.lineComment, t.blockComment, t.docComment], color: "var(--syn-com)", fontStyle: "italic" },
  { tag: [t.propertyName, t.attributeName, t.labelName], color: "var(--syn-attr)" },
  { tag: [t.heading], color: "var(--syn-fn)" },
  { tag: [t.link, t.url], color: "var(--accent)", textDecoration: "underline" },
  { tag: [t.emphasis], fontStyle: "italic" },
  { tag: [t.strong], fontWeight: "500" },
  { tag: [t.invalid, t.deleted], color: "var(--bad)" },
  // variables and the rest, so code reads in more than keywords and strings (the theme's "Variables" colour was never used)
  // --syn-ident is the editor's own variable colour (the stock dark themes set one); other themes use their "Variables" colour
  { tag: [t.variableName, t.definition(t.variableName), t.local(t.variableName)], color: "var(--syn-ident, var(--syn-var))" },
  { tag: [t.standard(t.variableName), t.special(t.variableName), t.self], color: "var(--syn-type)" },
  { tag: [t.constant(t.variableName), t.constant(t.propertyName), t.escape, t.character, t.unit, t.color], color: "var(--syn-num)" },
  { tag: [t.operator, t.derefOperator, t.punctuation, t.bracket, t.separator], color: "var(--text-2)" },
  { tag: [t.angleBracket], color: "var(--text-3)" },
  { tag: [t.documentMeta, t.meta, t.processingInstruction], color: "var(--syn-com)" },
]);

/* ---------- languages (loaded on demand) ---------- */

export async function language(lang: string | undefined): Promise<Extension> {
  switch (lang) {
    case "ts": return (await import("@codemirror/lang-javascript")).javascript({ typescript: true });
    case "tsx": return (await import("@codemirror/lang-javascript")).javascript({ typescript: true, jsx: true });
    case "js": return (await import("@codemirror/lang-javascript")).javascript();
    case "jsx": return (await import("@codemirror/lang-javascript")).javascript({ jsx: true });
    case "json": return (await import("@codemirror/lang-json")).json();
    case "rust": return (await import("@codemirror/lang-rust")).rust();
    case "python": return (await import("@codemirror/lang-python")).python();
    case "markdown": return (await import("@codemirror/lang-markdown")).markdown();
    case "html": return (await import("@codemirror/lang-html")).html();
    case "css": return (await import("@codemirror/lang-css")).css();
    case "yaml": return (await import("@codemirror/lang-yaml")).yaml();
    default: return [];
  }
}
