// What the agent is doing and has done, in plain words, for the Agent view in the middle of the window.
import type { FileChange, LogEntry, Msg } from "./api";

const VERBS: Record<string, [now: string, past: string, keys: string[]]> = {
  read_file: ["Reading", "Read", ["path", "file", "file_path"]],
  edit_file: ["Changing", "Changed", ["path", "file", "file_path"]],
  edit_lines: ["Changing", "Changed", ["path", "file", "file_path"]],
  write_file: ["Writing", "Wrote", ["path", "file", "file_path"]],
  move_file: ["Moving", "Moved", ["from", "path"]],
  delete_file: ["Deleting", "Deleted", ["path", "file", "file_path"]],
  list_dir: ["Listing", "Listed", ["path"]],
  glob: ["Looking for", "Looked for", ["pattern"]],
  grep: ["Searching for", "Searched for", ["pattern", "query"]],
  code_map: ["Looking up", "Looked up", ["name", "symbol", "query", "path"]],
  run_shell: ["Running", "Ran", ["command"]],
  use_skill: ["Reading the skill", "Used the skill", ["name"]],
  web_search: ["Searching the web for", "Searched the web for", ["query"]],
  web_fetch: ["Reading", "Read", ["url"]],
  submit_plan: ["Writing the plan", "Wrote the plan", ["title"]],
  update_plan: ["Updating the plan", "Updated the plan", []],
  ask_user: ["Asking you", "Asked you", ["question"]],
  mcp_call: ["Using", "Used", ["tool", "name"]],
};

/** A tool call as a verb and what it acts on: "Changing", "src/a.ts". */
export function describeCall(name: string, args: string, past: boolean): { verb: string; target: string } {
  const v = VERBS[name];
  if (!v) return { verb: past ? "Used" : "Using", target: name };
  let target = "";
  try {
    const a = JSON.parse(args) as Record<string, unknown>;
    for (const key of v[2]) if (typeof a[key] === "string" && a[key]) { target = a[key] as string; break; }
  } catch {
    /* half-written arguments */
  }
  return { verb: v[past ? 1 : 0], target: target.split("\n")[0] };
}

export interface Step { id: string; verb: string; target: string; state: "ok" | "failed" | "cancelled"; ms?: number }

/** The finished tool calls from message `from` on, oldest first. Plan ticks are left out: the plan is shown itself. */
export function finishedSteps(msgs: Msg[], from: number): Step[] {
  const results = new Map<string, Msg>();
  for (const m of msgs) if (m.role === "tool" && m.tool_call_id) results.set(m.tool_call_id, m);
  const out: Step[] = [];
  for (const m of msgs.slice(Math.max(0, from))) {
    for (const tc of m.tool_calls ?? []) {
      const r = results.get(tc.id);
      if (!r || tc.function.name === "update_plan") continue;
      out.push({
        id: tc.id, ...describeCall(tc.function.name, tc.function.arguments, true),
        state: r.ui?.cancelled ? "cancelled" : r.ui?.ok === false ? "failed" : "ok", ms: r.ui?.ms,
      });
    }
  }
  return out;
}

export interface FileSum { path: string; kind: FileChange["kind"]; added: number; removed: number }

/** Files changed by these messages, one entry each with its lines added up, newest change last. */
export function sumChanges(msgs: Msg[]): FileSum[] {
  const by = new Map<string, FileSum>();
  for (const m of msgs) {
    const c = m.role === "tool" && m.ui?.ok !== false ? m.ui?.change : undefined;
    if (!c) continue;
    const path = c.kind === "move" ? c.path.split(" → ").pop()! : c.path;
    const prev = by.get(path.toLowerCase());
    by.delete(path.toLowerCase());
    by.set(path.toLowerCase(), { path, kind: prev?.kind === "create" ? "create" : c.kind, added: (prev?.added ?? 0) + (c.added ?? 0), removed: (prev?.removed ?? 0) + (c.removed ?? 0) });
  }
  return [...by.values()];
}

/** An error log entry as one short line for the bottom bar; an MCP server's is named. */
export function errorLine(e: Pick<LogEntry, "source" | "msg">): string {
  const line = e.msg.split("\n").map((s) => s.trim()).find(Boolean) ?? "Unknown error";
  return e.source.startsWith("mcp:") ? `${e.source.slice(4)}: ${line}` : line[0].toUpperCase() + line.slice(1);
}
