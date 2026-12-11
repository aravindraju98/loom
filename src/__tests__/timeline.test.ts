import { describe, expect, it } from "vitest";
import type { Msg } from "../api";
import { exploreSummary, onlyLooked, timeline } from "../timeline";

const call = (id: string, name: string, args: object = {}) => ({ id, type: "function" as const, function: { name, arguments: JSON.stringify(args) } });
const step = (...calls: ReturnType<typeof call>[]): Msg => ({ role: "assistant", content: "", tool_calls: calls });
const res = (id: string): Msg => ({ role: "tool", content: "ok", tool_call_id: id });

describe("chat timeline", () => {
  const msgs: Msg[] = [
    { role: "user", content: "improve it" },
    step(call("a", "list_dir"), call("b", "read_file", { path: "README.md" })), res("a"), res("b"),
    step(call("c", "read_file", { path: "app\\engine.py" })), res("c"),
    step(call("d", "read_file", { path: "app/engine.py" }), call("e", "grep", { pattern: "x" })), res("d"), res("e"),
    { role: "assistant", content: "Here is what I found.", tool_calls: [call("f", "edit_file", { path: "a.py" })] }, res("f"),
    step(call("g", "read_file", { path: "a.py" })), res("g"),
    { role: "assistant", content: "Done." },
  ];

  it("folds runs of look-only steps and keeps the rest", () => {
    expect(timeline(msgs)).toEqual([
      { kind: "msg", index: 0 },
      { kind: "explore", indexes: [1, 4, 6] },
      { kind: "msg", index: 9 },
      // a single quiet call stays as it is
      { kind: "msg", index: 11 },
      { kind: "msg", index: 13 },
    ]);
  });

  it("says what was explored, counting each file once", () => {
    expect(exploreSummary(msgs, [1, 4, 6])).toBe("Read 2 files, searched 1 time, listed 1 folder");
  });

  it("folds edits and commands too, and says what was done", () => {
    const mixed: Msg[] = [
      step(call("a", "read_file", { path: "x" }), call("b", "run_shell", { command: "ls" })),
      step(call("c", "edit_file", { path: "y" }), call("d", "write_file", { path: "y" })),
    ];
    expect(timeline(mixed)).toEqual([{ kind: "explore", indexes: [0, 1] }]);
    expect(exploreSummary(mixed, [0, 1])).toBe("Read 1 file, changed 1 file, ran 1 command");
    const web: Msg[] = [step(call("w", "web_search", { query: "tauri" }), call("x", "web_fetch", { url: "https://v2.tauri.app/" }), call("y", "web_fetch", { url: "https://docs.rs/" }))];
    expect(exploreSummary(web, [0])).toBe("Searched the web once, read 2 web pages");
    expect(onlyLooked(mixed, [0, 1])).toBe(false);
  });

  it("folds plan updates in with the work (progress is pinned above the message box)", () => {
    const m: Msg[] = [
      step(call("a", "read_file"), call("b", "grep")),
      step(call("c", "update_plan")),
      step(call("d", "edit_file"), call("e", "run_shell")),
    ];
    expect(timeline(m)).toEqual([{ kind: "explore", indexes: [0, 1, 2] }]);
    expect(exploreSummary(m, [0, 1, 2])).toBe("Read 1 file, changed 1 file, ran 1 command, searched 1 time, updated the plan");
    expect(timeline([step(call("x", "submit_plan")), step(call("y", "read_file"), call("z", "grep"))])[0]).toEqual({ kind: "msg", index: 0 });
  });
});