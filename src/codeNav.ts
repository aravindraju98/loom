// Code navigation without a language server: what the editor's right-click menu can do from the text alone.
// These are best-effort and work inside one file. The menu says "in this file" so nobody expects more.

const escapeRe = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** A word that can be renamed or looked up: letters, digits, `_` and `$`, not starting with a digit. */
export const isIdentifier = (s: string) => /^[A-Za-z_$][\w$]*$/.test(s);

/** The identifier around `pos` in `text`, with where it starts and ends; null when `pos` is not in one. */
export function wordAt(text: string, pos: number): { word: string; from: number; to: number } | null {
  const isW = (c: string | undefined) => !!c && /[\w$]/.test(c);
  let from = pos;
  let to = pos;
  while (from > 0 && isW(text[from - 1])) from--;
  while (to < text.length && isW(text[to])) to++;
  const word = text.slice(from, to);
  return word && isIdentifier(word) ? { word, from, to } : null;
}

/** Where `word` occurs as a whole word, as start offsets. */
export function occurrences(text: string, word: string): number[] {
  if (!isIdentifier(word)) return [];
  const re = new RegExp(`(?<![\\w$])${escapeRe(word)}(?![\\w$])`, "g");
  return [...text.matchAll(re)].map((m) => m.index ?? 0);
}

/** `text` with every whole-word `from` changed to `to`, and how many were changed. */
export function renameWord(text: string, from: string, to: string): { text: string; count: number } {
  const at = occurrences(text, from);
  if (at.length === 0 || !isIdentifier(to)) return { text, count: 0 };
  let out = "";
  let last = 0;
  for (const i of at) {
    out += text.slice(last, i) + to;
    last = i + from.length;
  }
  return { text: out + text.slice(last), count: at.length };
}

/** Declaration patterns by file type, written with WORD where the name goes. */
const DECLS: Record<string, string[]> = {
  js: ["(?:function\\*?|class|interface|type|enum|namespace|const|let|var)\\s+WORD\\b", "\\bWORD\\s*=\\s*(?:async\\s*)?(?:function\\b|\\([^)]*\\)\\s*=>|[A-Za-z_$][\\w$]*\\s*=>)", "^\\s*(?:(?:public|private|protected|static|async|get|set|readonly)\\s+)*WORD\\s*\\([^)]*\\)\\s*(?::\\s*[^={]+)?\\{", "^\\s*WORD\\s*:\\s*(?:async\\s*)?(?:function\\b|\\()"],
  py: ["\\b(?:def|class)\\s+WORD\\b", "^\\s*WORD\\s*(?::[^=\\n]+)?=(?!=)"],
  rust: ["\\b(?:fn|struct|enum|trait|type|const|static|mod|union|macro_rules!)\\s+WORD\\b", "\\blet\\s+(?:mut\\s+)?WORD\\b", "\\bimpl(?:<[^>]*>)?\\s+(?:[\\w:<>, ]+\\s+for\\s+)?WORD\\b"],
  css: ["[.#]WORD\\b\\s*[{,:\\s]", "--WORD\\s*:"],
  html: ["\\bid\\s*=\\s*[\"']WORD[\"']", "\\bclass\\s*=\\s*[\"'][^\"']*\\bWORD\\b"],
  go: ["\\b(?:func|type|var|const)\\s+WORD\\b", "\\bWORD\\s*:=", "\\bfunc\\s*\\([^)]*\\)\\s*WORD\\b"],
  java: ["\\b(?:class|interface|enum|record)\\s+WORD\\b", "\\b[\\w<>\\[\\]]+\\s+WORD\\s*[(=;]"],
};
DECLS.ts = DECLS.js;
DECLS.tsx = DECLS.js;
DECLS.jsx = DECLS.js;
DECLS.mjs = DECLS.js;
DECLS.vue = [...DECLS.js, ...DECLS.html];
DECLS.htm = DECLS.html;
DECLS.scss = DECLS.css;
DECLS.cs = DECLS.java;
DECLS.kt = DECLS.java;

/**
 * Where `word` is declared in `text`, as the offset of the name; null when no declaration is found.
 * `ext` is the file's extension. A declaration at `skip` (the one the cursor is already on) is passed over, so
 * pressing it on a name that is itself the declaration finds the next one, or nothing.
 */
export function findDefinition(text: string, word: string, ext: string, skip = -1): number | null {
  if (!isIdentifier(word)) return null;
  const pats = DECLS[ext.toLowerCase()] ?? [...DECLS.js, ...DECLS.py, ...DECLS.rust];
  let best: number | null = null;
  for (const p of pats) {
    // the name is a capture group, so its own offset is known (a word inside `def` or `function` is not it)
    const re = new RegExp(p.replace(/WORD/g, `(${escapeRe(word)})`), "gmd");
    for (const m of text.matchAll(re)) {
      const at = m.indices?.[1]?.[0];
      if (at === undefined || at === skip) continue;
      if (best === null || at < best) best = at;
      break; // the first usable match of each pattern is its earliest
    }
  }
  return best;
}

/** A JSON document pretty-printed with two spaces; null when it is not valid JSON or is already formatted. */
export function formatJson(text: string): string | null {
  try {
    const out = JSON.stringify(JSON.parse(text), null, 2) + "\n";
    return out === text ? null : out;
  } catch {
    return null;
  }
}

const LANG: Record<string, string> = { ts: "ts", tsx: "tsx", js: "js", jsx: "jsx", py: "python", rs: "rust", html: "html", css: "css", json: "json", md: "markdown", go: "go", java: "java", cs: "csharp", sh: "bash", ps1: "powershell", yml: "yaml", yaml: "yaml", toml: "toml", sql: "sql" };

/** Code from a file as a message to the model: where it is from, then the code in a fence. */
export function quoteCode(rel: string, code: string, lines?: [number, number]): string {
  const ext = /\.([a-z0-9]+)$/i.exec(rel)?.[1]?.toLowerCase() ?? "";
  const where = lines ? (lines[0] === lines[1] ? `${rel} (line ${lines[0]})` : `${rel} (lines ${lines[0]}-${lines[1]})`) : rel;
  const fence = code.includes("```") ? "~~~~" : "```";
  return `${where}\n${fence}${LANG[ext] ?? ""}\n${code}\n${fence}`;
}

export type AskKind = "explain" | "fix" | "review";

/** What each "ask the agent about this code" menu item says. */
export function askPrompt(kind: AskKind, quoted: string): string {
  const lead = {
    explain: "Explain this code. Say what it does, how it works and anything surprising in it.",
    fix: "Find and fix the problems in this code: bugs, mistakes and anything that would fail. Make the changes in the file and say what you changed.",
    review: "Review this code as a careful reviewer. List bugs, security problems, edge cases and unclear parts, most serious first. Do not change any files.",
  }[kind];
  return `${lead}\n\n${quoted}`;
}
