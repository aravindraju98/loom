import { describe, expect, it } from "vitest";
import { fuzzyMatch, fuzzyMatchPath, highlight, rank } from "../fuzzy";

const score = (q: string, t: string) => fuzzyMatch(q, t)?.score ?? -Infinity;

describe("fuzzyMatch", () => {
  it("needs every letter, in order", () => {
    expect(fuzzyMatch("abc", "a_b_c")).not.toBeNull();
    expect(fuzzyMatch("abc", "acb")).toBeNull();
    expect(fuzzyMatch("xyz", "abc")).toBeNull();
    expect(fuzzyMatch("aa", "a")).toBeNull();
    expect(fuzzyMatch("toolong", "short")).toBeNull();
  });

  it("ignores case, and says where the letters are", () => {
    const m = fuzzyMatch("sw", "State Workbench")!;
    expect(m.positions).toEqual([0, 6]);
    expect("State Workbench"[m.positions[0]] + "State Workbench"[m.positions[1]]).toBe("SW");
    expect(fuzzyMatch("ABC", "xaxbxc")!.positions).toEqual([1, 3, 5]);
  });

  it("matches everything when nothing is typed", () => {
    expect(fuzzyMatch("", "anything")).toEqual({ score: 0, positions: [] });
    expect(fuzzyMatch("   ", "anything")!.positions).toEqual([]);
  });

  it("prefers letters that follow each other, then ones that start words", () => {
    expect(score("set", "settings")).toBeGreaterThan(score("set", "s_e_t"));
    expect(score("ws", "workbench state")).toBeGreaterThan(score("ws", "twisted"));
    expect(score("nc", "new chat")).toBeGreaterThan(score("nc", "synchronize"));
    expect(score("cl", "chatList")).toBeGreaterThan(score("cl", "mcluster")); // a camelCase hump counts as a word start
  });

  it("prefers a match near the start, and the shorter of two equal ones", () => {
    expect(score("log", "logs panel")).toBeGreaterThan(score("log", "open the logs panel"));
    expect(score("log", "logs")).toBeGreaterThan(score("log", "logs panel"));
  });

  it("takes the best placement, not the first one it finds", () => {
    // "ab" could be the a of "a" and the b of "big", but the run "ab" later is better
    const m = fuzzyMatch("ab", "a x ab")!;
    expect(m.positions).toEqual([4, 5]);
  });

  it("treats each word of the query separately", () => {
    expect(fuzzyMatch("load qwen", "Load model Qwen4 35B")).not.toBeNull();
    expect(fuzzyMatch("qwen load", "Load model Qwen4 35B")).not.toBeNull(); // any order
    expect(fuzzyMatch("load llama", "Load model Qwen4 35B")).toBeNull();
    expect(fuzzyMatch("load qwen", "Load model Qwen4 35B")!.positions).toEqual([0, 1, 2, 3, 11, 12, 13, 14]);
  });

  it("copes with long text and long queries", () => {
    const text = "src/".repeat(100) + "workbench/Explorer.tsx";
    const t0 = Date.now();
    for (let i = 0; i < 300; i++) expect(fuzzyMatch("workbexpl", text)).not.toBeNull();
    expect(Date.now() - t0).toBeLessThan(1500);
  });
});

describe("fuzzyMatchPath", () => {
  it("counts the file name for more than the folders", () => {
    const a = fuzzyMatchPath("state", "src/workbench/state.ts")!;
    const b = fuzzyMatchPath("state", "src/statements/other.ts")!;
    expect(a.score).toBeGreaterThan(b.score);
  });

  it("reports positions in the whole path", () => {
    const m = fuzzyMatchPath("expl", "src/workbench/Explorer.tsx")!;
    expect(m.positions.map((p) => "src/workbench/Explorer.tsx"[p]).join("")).toBe("Expl");
    expect(m.positions[0]).toBe(14);
  });

  it("still finds a file by its folder", () => {
    const m = fuzzyMatchPath("bench exp", "src/workbench/Explorer.tsx");
    expect(m).not.toBeNull();
  });

  it("works with Windows separators", () => {
    const m = fuzzyMatchPath("expl", "src\\workbench\\Explorer.tsx")!;
    expect(m.positions[0]).toBe(14);
  });
});

describe("rank", () => {
  const items = ["Toggle chat", "New chat", "Open folder", "Chat settings", "Stop the run"];

  it("puts the best match first and drops what does not match", () => {
    const r = rank(items, "chat", (s) => s).map((x) => x.item);
    expect(r.slice(0, 2).sort()).toEqual(["Chat settings", "New chat"].sort());
    expect(r).not.toContain("Open folder");
  });

  it("keeps the order of equal matches", () => {
    const r = rank(["b one", "a one", "c one"], "one", (s) => s).map((x) => x.item);
    expect(r).toEqual(["b one", "a one", "c one"]);
  });

  it("shows the first few when nothing is typed, and respects the limit", () => {
    expect(rank(items, "", (s) => s, 3).map((x) => x.item)).toEqual(items.slice(0, 3));
    expect(rank(Array.from({ length: 100 }, (_, i) => `item ${i}`), "item", (s) => s, 10)).toHaveLength(10);
  });

  it("can rank file paths with the path matcher", () => {
    const files = ["src/statements/other.ts", "src/workbench/state.ts", "README.md"];
    const r = rank(files, "state", (s) => s, 5, fuzzyMatchPath).map((x) => x.item);
    expect(r[0]).toBe("src/workbench/state.ts");
    expect(r).not.toContain("README.md");
  });
});

describe("highlight", () => {
  it("splits the text into matched and plain runs", () => {
    expect(highlight("Open folder", [0, 1, 5])).toEqual([
      { text: "Op", hit: true },
      { text: "en ", hit: false },
      { text: "f", hit: true },
      { text: "older", hit: false },
    ]);
    expect(highlight("abc", [])).toEqual([{ text: "abc", hit: false }]);
    expect(highlight("", [])).toEqual([]);
  });

  it("joins back into the original text", () => {
    const m = fuzzyMatch("rst", "restore checkpoint")!;
    expect(highlight("restore checkpoint", m.positions).map((s) => s.text).join("")).toBe("restore checkpoint");
  });
});
