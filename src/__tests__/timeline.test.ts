import { describe, expect, it } from "vitest";
import type { Msg } from "../api";
import { bgLine } from "../ChatView";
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

  it("folds runs of steps, with their one-line captions, and keeps the answer", () => {
    expect(timeline(msgs)).toEqual([
      { kind: "msg", index: 0 },
      // "Here is what I found." is a caption of the edit after it: folded in with the steps
      { kind: "explore", indexes: [1, 4, 6, 9, 11] },
      { kind: "msg", index: 13 },
    ]);
  });

  it("keeps what the model says as an answer in the conversation", () => {
    const steps = (content: string): Msg[] => [
      step(call("a", "read_file", { path: "x" })),
      { role: "assistant", content, tool_calls: [call("b", "write_file", { path: "y" })] },
      step(call("c", "write_file", { path: "z" })),
    ];
    // a caption folds: the three steps are one group
    expect(timeline(steps("Now the CSS with the glassmorphism look:"))).toEqual([{ kind: "explore", indexes: [0, 1, 2] }]);
    // one paragraph about what it is going to fix is a caption too
    const para = "While Chromium downloads, let me review calculator.js for a bug I want to fix: the dead justEvaluated branch in inputValue, where an operator after = keeps the old expression instead of starting from the result:";
    expect(timeline(steps(para))).toEqual([{ kind: "explore", indexes: [0, 1, 2] }]);
    // paragraphs, lists, code and long text are an answer: shown, and they split the group
    for (const said of ["I found two bugs.\n\nFirst, the parser...", "Changes:\n- the grid\n- the parser", "Like this:\n```js\nx()\n```", "x".repeat(601)]) {
      expect(timeline(steps(said)), said.slice(0, 20)).toEqual([{ kind: "msg", index: 0 }, { kind: "msg", index: 1 }, { kind: "msg", index: 2 }]);
    }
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

describe("background command rows", () => {
  it("reads the status line of a background command", () => {
    expect(bgLine("bg-2 finished after 27s with exit code 0: `npx --yes playwright@latest install chromium 2>&1 | Select-Object -Last 5`")).toEqual({
      command: "npx --yes playwright@latest install chromium 2>&1 | Select-Object -Last 5", code: 0, stopped: false, took: "27s",
    });
    expect(bgLine("bg-3 finished after 1m 05s with exit code 1: `npm test`")).toMatchObject({ code: 1, took: "1m 05s", command: "npm test" });
    expect(bgLine("bg-4 was stopped after 12s: `npm run dev`")).toMatchObject({ stopped: true, code: null, took: "12s", command: "npm run dev" });
    expect(bgLine("something else")).toMatchObject({ command: "", code: null });
  });
});
