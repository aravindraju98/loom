// A Markdown document as blocks (heading, paragraph, list, table, code...) with their place in the text, so the
// rendered view can edit one block's source and put it back without touching the rest of the file (line endings,
// link definitions and spacing stay as they were).
import { marked } from "marked";
import type { Tokens } from "marked";

export interface MdBlock {
  type: string;
  /** offsets in the LF text */
  start: number;
  end: number;
  raw: string;
  /** task list items: offset of each item's "[ ]" / "[x]" mark in the LF text, and whether it is ticked */
  tasks?: { at: number; checked: boolean; text: string }[];
}

export interface MdDoc {
  /** the text with \n line endings: block offsets refer to it */
  text: string;
  crlf: boolean;
  blocks: MdBlock[];
  /** reference-link definitions, added when a block is rendered on its own */
  defs: string;
}

const TASK_MARK = /^(\s*(?:[-*+]|\d+[.)])\s+)\[([ xX])\]/;

export function parseBlocks(src: string): MdDoc {
  const crlf = /\r\n/.test(src);
  const text = src.replace(/\r\n?/g, "\n");
  const blocks: MdBlock[] = [];
  let cursor = 0;
  for (const tok of marked.lexer(text)) {
    if (tok.type === "space" || !tok.raw) continue;
    // marked can trim or merge; find the block's own text, and give up on splitting if it isn't there
    const raw = tok.raw.replace(/\n+$/, "");
    const at = text.indexOf(raw, cursor);
    if (at < 0) return { text, crlf, blocks: [{ type: "paragraph", start: 0, end: text.length, raw: text }], defs: "" };
    const b: MdBlock = { type: tok.type, start: at, end: at + raw.length, raw };
    if (tok.type === "list") {
      const tasks: NonNullable<MdBlock["tasks"]> = [];
      let from = at;
      for (const it of (tok as Tokens.List).items) {
        const itRaw = it.raw.replace(/\n+$/, "");
        const ia = text.indexOf(itRaw, from);
        if (ia < 0) break;
        from = ia + itRaw.length;
        const m = it.task ? TASK_MARK.exec(itRaw) : null;
        if (m) tasks.push({ at: ia + m[1].length, checked: m[2] !== " ", text: it.text });
      }
      if (tasks.length && tasks.length === (tok as Tokens.List).items.length) b.tasks = tasks;
    }
    blocks.push(b);
    cursor = b.end;
  }
  const defs = text.split("\n").filter((l) => /^ {0,3}\[[^\]]+\]:\s*\S/.test(l)).join("\n");
  return { text, crlf, blocks, defs };
}

const withEndings = (doc: MdDoc, t: string) => (doc.crlf ? t.replace(/\n/g, "\r\n") : t);

/** The whole file with one block's source replaced ("" removes the block and the blank line after it). */
export function replaceBlock(doc: MdDoc, i: number, raw: string): string {
  const b = doc.blocks[i];
  const next = raw.replace(/\r\n?/g, "\n").replace(/\n+$/, "");
  let end = b.end;
  if (!next.trim()) {
    while (doc.text[end] === "\n") end++;
    return withEndings(doc, doc.text.slice(0, b.start) + doc.text.slice(end));
  }
  return withEndings(doc, doc.text.slice(0, b.start) + next + doc.text.slice(end));
}

/** The whole file with a new block added after block i (-1 = at the start; past the end = at the end). */
export function insertBlock(doc: MdDoc, i: number, raw: string): string {
  const add = raw.replace(/\r\n?/g, "\n").replace(/\n+$/, "");
  if (!add.trim()) return withEndings(doc, doc.text);
  if (i < 0) return withEndings(doc, `${add}\n\n${doc.text}`);
  const at = i >= doc.blocks.length ? doc.text.length : doc.blocks[i].end;
  const before = doc.text.slice(0, at).replace(/\n*$/, "");
  const after = doc.text.slice(at).replace(/^\n*/, "");
  return withEndings(doc, `${before}${before ? "\n\n" : ""}${add}${after ? `\n\n${after}` : "\n"}`);
}

/** The whole file with one task list checkbox flipped. */
export function toggleTask(doc: MdDoc, at: number): string {
  const ticked = doc.text[at + 1] !== " ";
  return withEndings(doc, doc.text.slice(0, at) + (ticked ? "[ ]" : "[x]") + doc.text.slice(at + 3));
}

export const isMarkdown = (path: string) => /\.(md|markdown|mdx)$/i.test(path);
