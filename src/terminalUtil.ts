// Pure helpers for the terminal panel and the Run menu: no state, no window, so they can be tested.

/** The longest output a terminal keeps: the end of it. */
export const MAX_OUT = 200_000;

/** Cut ANSI colour and cursor codes (a pipe has no screen to draw on) and bare carriage returns. */
export function cleanOutput(s: string): string {
  return s
    // eslint-disable-next-line no-control-regex
    .replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, "")
    // eslint-disable-next-line no-control-regex
    .replace(/\u001b\][^\u0007\u001b]*(\u0007|\u001b\\)/g, "")
    .replace(/\r\n/g, "\n")
    .replace(/\r/g, "");
}

/** Add output, keeping the end when it grows past `max` (cut at a line start so no half line is shown first). */
export function appendOut(out: string, data: string, max = MAX_OUT): string {
  const all = out + cleanOutput(data);
  if (all.length <= max) return all;
  const cut = all.length - max;
  const nl = all.indexOf("\n", cut);
  return "…earlier output cut…\n" + all.slice(nl >= 0 ? nl + 1 : cut);
}

/** The prompt shown before a typed command: PowerShell's own style, or a `$` for other shells. */
export function promptFor(shell: string, cwd: string): string {
  return shell === "PowerShell" ? `PS ${cwd}> ` : `${cwd.replace(/^.*[\\/]/, "") || "/"} $ `;
}

/** Quote one argument for the shell: PowerShell's single quotes double a quote; a POSIX shell closes and reopens. */
export function quoteArg(arg: string, powershell: boolean): string {
  return powershell ? `'${arg.replace(/'/g, "''")}'` : `'${arg.replace(/'/g, `'\\''`)}'`;
}

const RUNNERS: Record<string, string> = {
  py: "python", js: "node", mjs: "node", cjs: "node", ts: "npx tsx", rb: "ruby", php: "php", go: "go run", pl: "perl", lua: "lua", r: "Rscript", jl: "julia",
};

/** The command that runs a file, from its extension; null when there is no obvious way. */
export function runCommand(path: string, powershell: boolean): string | null {
  const ext = /\.([a-z0-9]+)$/i.exec(path)?.[1]?.toLowerCase() ?? "";
  const q = quoteArg(path, powershell);
  if (RUNNERS[ext]) return `${RUNNERS[ext]} ${q}`;
  if (ext === "ps1") return powershell ? `& ${q}` : `pwsh -File ${q}`;
  if (ext === "bat" || ext === "cmd") return powershell ? `& ${q}` : null;
  if (ext === "sh") return `bash ${q}`;
  return null;
}

/** Scripts of a package.json, in the order written; none when the text is not one. */
export function npmScripts(text: string): string[] {
  try {
    const s = (JSON.parse(text) as { scripts?: unknown }).scripts;
    return s && typeof s === "object" ? Object.keys(s as object).filter((k) => typeof (s as Record<string, unknown>)[k] === "string") : [];
  } catch {
    return [];
  }
}

/** Commands remembered for Up and Down. */
export const MAX_HISTORY = 200;

/** Add a command to a history (oldest first); blank lines and a repeat of the last one are left out. */
export function addCommand(history: string[], line: string): string[] {
  return line.trim() && history[history.length - 1] !== line ? [...history, line].slice(-MAX_HISTORY) : history;
}

/** Commands that seem to hold a password or key are not written to disk (PowerShell's own history leaves them out too). */
export const looksSecret = (line: string) => /password|passwd|asplaintext|token|api[-_]?key|secret|bearer/i.test(line);

/** A saved history, or an empty one when the text is not that. */
export function parseHistory(text: string | null): string[] {
  try {
    const v: unknown = JSON.parse(text ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string").slice(-MAX_HISTORY) : [];
  } catch {
    return [];
  }
}

/** Where Up (-1) or Down (1) goes from `at` in a history of `n`; -1 is the line being typed, below the newest command. */
export function walkHistory(at: number, dir: -1 | 1, n: number): number {
  if (n === 0) return -1;
  if (dir < 0) return at < 0 ? n - 1 : Math.max(0, at - 1);
  return at < 0 || at + 1 >= n ? -1 : at + 1;
}

/** Is this the PowerShell the Windows build starts? (the shell name the backend reports) */
export const isPowerShell = (shell: string) => shell === "PowerShell";
