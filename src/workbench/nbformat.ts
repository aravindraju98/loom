/**
 * Jupyter notebooks (nbformat 4): parse, edit cells, and write back the way Jupyter does, keeping every field
 * the editor doesn't know about. An unedited notebook is written back byte for byte.
 */

export type CellType = "code" | "markdown" | "raw";

export interface Output {
  output_type: "stream" | "execute_result" | "display_data" | "error" | string;
  name?: string;
  text?: string | string[];
  data?: Record<string, string | string[] | unknown>;
  ename?: string;
  evalue?: string;
  traceback?: string[];
  execution_count?: number | null;
  [k: string]: unknown;
}

export interface Cell {
  cell_type: CellType;
  source: string | string[];
  metadata?: Record<string, unknown>;
  outputs?: Output[];
  execution_count?: number | null;
  id?: string;
  [k: string]: unknown;
}

export interface NotebookDoc {
  cells: Cell[];
  metadata: Record<string, unknown>;
  nbformat: number;
  nbformat_minor: number;
  [k: string]: unknown;
}

export interface Format {
  indent: number;
  trailingNewline: boolean;
}

/** Parse a .ipynb. Throws on anything that isn't an nbformat 4 notebook. */
export function parseNotebook(text: string): { nb: NotebookDoc; format: Format } {
  const nb = JSON.parse(text) as NotebookDoc;
  if (!nb || typeof nb !== "object" || !Array.isArray(nb.cells)) throw new Error("not a Jupyter notebook (no cells)");
  if (nb.nbformat !== 4) throw new Error(`nbformat ${nb.nbformat} is not supported (only 4)`);
  const m = /^\{\r?\n( +)"/.exec(text);
  return { nb, format: { indent: m ? m[1].length : 1, trailingNewline: /\n$/.test(text) } };
}

export function serializeNotebook(nb: NotebookDoc, f: Format = { indent: 1, trailingNewline: true }): string {
  return JSON.stringify(nb, null, f.indent) + (f.trailingNewline ? "\n" : "");
}

/** A cell's or output's text: nbformat stores it as one string or as a list of lines. */
export const joinText = (s: string | string[] | undefined | unknown): string => (Array.isArray(s) ? s.join("") : typeof s === "string" ? s : "");

/** The list-of-lines form Jupyter writes: every line keeps its "\n" except the last. */
export function splitLines(text: string): string[] {
  if (text === "") return [];
  const out = text.split("\n").map((l, i, a) => (i < a.length - 1 ? l + "\n" : l));
  if (out[out.length - 1] === "") out.pop();
  return out;
}

/** Set a cell's source, in the same form (string or lines) it had before. */
export function setSource(c: Cell, text: string): Cell {
  return { ...c, source: typeof c.source === "string" ? text : splitLines(text) };
}

export function notebookLanguage(nb: NotebookDoc): string {
  const md = nb.metadata as { language_info?: { name?: string }; kernelspec?: { language?: string; name?: string } };
  return (md.language_info?.name ?? md.kernelspec?.language ?? "python").toLowerCase();
}

const newId = () => (globalThis.crypto?.randomUUID?.() ?? Math.random().toString(16).slice(2)).replace(/-/g, "").slice(0, 8);

/** A new empty cell, with an id when the notebook's format (4.5+) has them. Keys in Jupyter's order. */
export function newCell(nb: NotebookDoc, type: CellType): Cell {
  const withId = nb.nbformat_minor >= 5;
  if (type === "code") {
    return withId
      ? { cell_type: "code", execution_count: null, id: newId(), metadata: {}, outputs: [], source: [] }
      : { cell_type: "code", execution_count: null, metadata: {}, outputs: [], source: [] };
  }
  return withId ? { cell_type: type, id: newId(), metadata: {}, source: [] } : { cell_type: type, metadata: {}, source: [] };
}

/** Change a cell's type: code cells gain empty outputs, other cells lose them. */
export function changeType(nb: NotebookDoc, c: Cell, type: CellType): Cell {
  if (c.cell_type === type) return c;
  const fresh = newCell(nb, type);
  const { outputs: _o, execution_count: _e, cell_type: _t, ...rest } = c;
  return type === "code" ? { ...fresh, ...rest, cell_type: "code", outputs: [], execution_count: null } : { ...fresh, ...rest, cell_type: type };
}

export function clearOutputs(c: Cell): Cell {
  return c.cell_type === "code" ? { ...c, outputs: [], execution_count: null } : c;
}

export function moveCell<T>(cells: T[], i: number, by: number): T[] {
  const j = i + by;
  if (j < 0 || j >= cells.length) return cells;
  const out = cells.slice();
  [out[i], out[j]] = [out[j], out[i]];
  return out;
}

/** Remove terminal colour codes from tracebacks. */
// eslint-disable-next-line no-control-regex
export const stripAnsi = (s: string) => s.replace(/\u001b\[[0-9;]*[A-Za-z]/g, "");
