import { describe, expect, it } from "vitest";
import { describeCall, errorLine, finishedSteps, sumChanges } from "../activity";
import type { Msg } from "../api";

const call = (id: string, name: string, args: object): Msg => ({
  role: "assistant", content: "", tool_calls: [{ id, type: "function", function: { name, arguments: JSON.stringify(args) } }],
}) as Msg;
const result = (id: string, ui: object): Msg => ({ role: "tool", tool_call_id: id, content: "", ui }) as Msg;

describe("what the agent does, in words", () => {
  it("names the step and what it acts on, also for unknown tools and half-written arguments", () => {
    expect(describeCall("run_shell", '{"command":"npm test\\nmore"}', false)).toEqual({ verb: "Running", target: "npm test" });
    expect(describeCall("edit_file", '{"path":"src/a.ts"}', true)).toEqual({ verb: "Changed", target: "src/a.ts" });
    expect(describeCall("edit_file", '{"path":"src/', false)).toEqual({ verb: "Changing", target: "" });
    expect(describeCall("browser_click", "{}", true)).toEqual({ verb: "Used", target: "browser_click" });
  });

  it("lists finished steps with how they ended, without plan ticks or a step still running", () => {
    const msgs = [
      call("a", "read_file", { path: "a.ts" }), result("a", { ok: true }),
      call("b", "update_plan", {}), result("b", { ok: true }),
      call("c", "run_shell", { command: "npm test" }), result("c", { ok: false }),
      call("d", "read_file", { path: "b.ts" }),
    ];
    expect(finishedSteps(msgs, 0).map((s) => [s.id, s.state])).toEqual([["a", "ok"], ["c", "failed"]]);
    expect(finishedSteps(msgs, 1).map((s) => s.id)).toEqual(["c"]);
  });

  it("adds up the changes of one file and leaves out failed ones", () => {
    const ch = (kind: string, added: number, path = "a.ts") => ({ ok: true, change: { path, kind, added, removed: 1, diff: "" } });
    const files = sumChanges([result("1", ch("create", 5)), result("2", ch("edit", 2, "b.ts")), result("3", ch("edit", 3, "A.ts")), result("4", { ...ch("edit", 9), ok: false })]);
    expect(files).toEqual([{ path: "b.ts", kind: "edit", added: 2, removed: 1 }, { path: "A.ts", kind: "create", added: 8, removed: 2 }]);
  });

  it("puts an error on one line and names the MCP server", () => {
    expect(errorLine({ source: "mcp:sqlite", msg: "failed to connect: no uvx\nat x" })).toBe("sqlite: failed to connect: no uvx");
    expect(errorLine({ source: "models", msg: "could not read E:" })).toBe("Could not read E:");
  });
});
