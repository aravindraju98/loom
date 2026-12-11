import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { answerAsk, asking, onAgent, runId } from "../state";

const replies: { callId: string; answer: string }[] = [];

beforeEach(() => {
  replies.length = 0;
  asking.value = null;
  runId.value = "run1";
  mockIPC((cmd, args) => {
    if (cmd === "ask_reply") replies.push(args as { callId: string; answer: string });
    return null;
  });
});
afterEach(() => {
  clearMocks();
  runId.value = null;
  asking.value = null;
});

describe("the model asking you a question (ask_user)", () => {
  it("shows the question with its options, and answering sends it once and clears the card", async () => {
    onAgent({ run_id: "run1", type: "ask", call_id: "c1", question: "Which database?", options: ["SQLite", "Postgres"] });
    expect(asking.value).toEqual({ call_id: "c1", question: "Which database?", options: ["SQLite", "Postgres"] });
    await answerAsk("  SQLite ");
    expect(replies).toEqual([{ callId: "c1", answer: "SQLite" }]);
    expect(asking.value).toBeNull();
    // answering again (a double click) sends nothing
    await answerAsk("SQLite");
    expect(replies).toHaveLength(1);
  });

  it("ignores an empty answer and another run's question", async () => {
    onAgent({ run_id: "other", type: "ask", call_id: "x", question: "?", options: [] });
    expect(asking.value).toBeNull();
    onAgent({ run_id: "run1", type: "ask", call_id: "c2", question: "Name?", options: [] });
    await answerAsk("   ");
    expect(replies).toHaveLength(0);
    expect(asking.value?.call_id).toBe("c2");
  });

  it("is cleared when the call's result arrives or the run ends", () => {
    onAgent({ run_id: "run1", type: "ask", call_id: "c3", question: "Go?", options: [] });
    onAgent({ run_id: "run1", type: "tool_result", call_id: "c3", ok: true, output: "The user answered: yes" });
    expect(asking.value).toBeNull();
    onAgent({ run_id: "run1", type: "ask", call_id: "c4", question: "Again?", options: [] });
    onAgent({ run_id: "run1", type: "done", reason: "cancelled" });
    expect(asking.value).toBeNull();
  });
});
