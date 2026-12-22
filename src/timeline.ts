// How the chat lays out a run: runs of tool steps the model took without saying anything more than a short caption
// (reading, searching, editing, running commands, ticking plan steps) are folded into one line, so the conversation shows what the
// model said. Plan progress is pinned above the message box instead; a saved plan document stays visible.
import type { Msg } from "./api";

/** tools that only look; a group of only these reads "Explored" */
export const QUIET_TOOLS = new Set(["read_file", "list_dir", "glob", "grep", "code_map", "use_skill", "web_search", "web_fetch"]);
/** tools that are shown on their own, never folded */
const MILESTONES = new Set(["submit_plan"]);
const EDIT_TOOLS = new Set(["edit_file", "edit_lines", "write_file", "move_file", "delete_file"]);

export type TimelineItem =
  | { kind: "msg"; index: number }
  | { kind: "explore"; indexes: number[] };

/**
 * What the model says while it works, before its next steps ("Now the CSS with the glassmorphism look:", or one paragraph
 * on what it is about to fix): folded in with those steps, where it reads as their caption. More than one paragraph,
 * a list, a heading, code or a long text is an answer and stays in the conversation (a final answer has no steps after
 * it, so it is never folded).
 */
export function isNarration(text: string): boolean {
  const t = text.trim();
  return t.length <= 600 && !t.includes("\n\n") && !t.includes("```") && !/^\s*([-*+>|#]|\d+\.)\s/m.test(t);
}

const foldable = (m: Msg) =>
  m.role === "assistant" &&
  !!m.tool_calls?.length &&
  m.tool_calls.every((t) => !MILESTONES.has(t.function.name)) &&
  (!(m.content ?? "").trim() || isNarration(m.content ?? ""));

/** Messages in order, with runs of silent tool steps (2 or more tool calls together) grouped. */
export function timeline(msgs: Msg[]): TimelineItem[] {
  const out: TimelineItem[] = [];
  let run: number[] = [];
  const flush = () => {
    const calls = run.reduce((n, i) => n + (msgs[i].tool_calls?.length ?? 0), 0);
    if (calls >= 2) out.push({ kind: "explore", indexes: run });
    else for (const i of run) out.push({ kind: "msg", index: i });
    run = [];
  };
  msgs.forEach((m, i) => {
    if (m.role === "tool") return; // shown with its call
    if (foldable(m)) run.push(i);
    else {
      flush();
      out.push({ kind: "msg", index: i });
    }
  });
  flush();
  return out;
}

/** true when every call in the group only looked at the code */
export function onlyLooked(msgs: Msg[], indexes: number[]): boolean {
  return indexes.every((i) => (msgs[i].tool_calls ?? []).every((t) => QUIET_TOOLS.has(t.function.name) || t.function.name === "update_plan"));
}

function argOf(args: string, keys: string[]): string {
  try {
    const a = JSON.parse(args) as Record<string, unknown>;
    for (const k of keys) if (typeof a[k] === "string" && a[k]) return a[k] as string;
  } catch {
    /* half-written arguments while streaming */
  }
  return "";
}

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** "Read 6 files, changed 2 files, ran 3 commands, searched 3 times" for the calls of a group. */
export function exploreSummary(msgs: Msg[], indexes: number[]): string {
  const read = new Set<string>(), changed = new Set<string>(), skills = new Set<string>();
  let reads = 0, edits = 0, lists = 0, searches = 0, lookups = 0, commands = 0, plans = 0, other = 0, webSearches = 0, pages = 0;
  const key = (p: string) => p.replace(/\\/g, "/").toLowerCase();
  for (const i of indexes) {
    for (const tc of msgs[i].tool_calls ?? []) {
      const n = tc.function.name;
      const p = argOf(tc.function.arguments, ["path", "file", "file_path", "from"]);
      if (n === "read_file") {
        reads++;
        if (p) read.add(key(p));
      } else if (EDIT_TOOLS.has(n)) {
        edits++;
        if (p) changed.add(key(p));
      } else if (n === "list_dir") lists++;
      else if (n === "glob" || n === "grep") searches++;
      else if (n === "code_map") lookups++;
      else if (n === "use_skill") skills.add(argOf(tc.function.arguments, ["name"]) || "a");
      else if (n === "run_shell") commands++;
      else if (n === "web_search") webSearches++;
      else if (n === "web_fetch") pages++;
      else if (n === "update_plan") plans++;
      else other++;
    }
  }
  const nr = read.size || reads, nc = changed.size || edits;
  const parts = [
    skills.size && `used the ${[...skills].join(", ")} skill${skills.size === 1 ? "" : "s"}`,
    nr && `read ${plural(nr, "file")}`,
    nc && `changed ${plural(nc, "file")}`,
    commands && `ran ${plural(commands, "command")}`,
    searches && `searched ${plural(searches, "time")}`,
    lists && `listed ${plural(lists, "folder")}`,
    lookups && `looked up ${plural(lookups, "symbol")}`,
    webSearches && `searched the web ${webSearches === 1 ? "once" : `${webSearches} times`}`,
    pages && `read ${plural(pages, "web page")}`,
    other && `used ${plural(other, "other tool")}`,
    plans && `updated the plan`,
  ].filter(Boolean) as string[];
  const s = parts.join(", ");
  return s ? s[0].toUpperCase() + s.slice(1) : "Worked";
}
