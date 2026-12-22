import { describe, expect, it } from "vitest";
import { askPrompt, findDefinition, formatJson, isIdentifier, occurrences, quoteCode, renameWord, wordAt } from "../codeNav";

describe("words", () => {
  it("finds the identifier around a position", () => {
    const t = "let total = sum(a, $b);";
    expect(wordAt(t, 6)).toEqual({ word: "total", from: 4, to: 9 });
    expect(wordAt(t, 4)?.word).toBe("total"); // at the start
    expect(wordAt(t, 9)?.word).toBe("total"); // at the end
    expect(wordAt(t, 19)?.word).toBe("$b");
    expect(wordAt("a  b", 2)).toBeNull();
    expect(wordAt("12", 1)).toBeNull(); // a number is not a name
  });

  it("accepts only identifiers", () => {
    expect(isIdentifier("foo_1")).toBe(true);
    expect(isIdentifier("1foo")).toBe(false);
    expect(isIdentifier("a b")).toBe(false);
    expect(isIdentifier("")).toBe(false);
  });

  it("counts whole words only", () => {
    expect(occurrences("a ab a_ a $a a.b", "a")).toEqual([0, 8, 13]);
    expect(occurrences("count counter count", "count")).toEqual([0, 14]);
    expect(occurrences("x.count + count", "count")).toEqual([2, 10]);
  });

  it("renames whole words and says how many", () => {
    expect(renameWord("count = count + counter", "count", "n")).toEqual({ text: "n = n + counter", count: 2 });
    expect(renameWord("a", "b", "c")).toEqual({ text: "a", count: 0 });
    expect(renameWord("a", "a", "not valid")).toEqual({ text: "a", count: 0 });
  });
});

describe("go to definition", () => {
  it("finds functions, classes and variables in TypeScript", () => {
    const t = "import x from 'y';\nexport async function load(a) {}\nconst items = [];\nclass Box {}\nconst go = (a) => a;\nload(1);";
    expect(findDefinition(t, "load", "ts")).toBe(t.indexOf("load(a)"));
    expect(findDefinition(t, "items", "ts")).toBe(t.indexOf("items"));
    expect(findDefinition(t, "Box", "tsx")).toBe(t.indexOf("Box"));
    expect(findDefinition(t, "go", "js")).toBe(t.indexOf("go ="));
    expect(findDefinition(t, "nothing", "ts")).toBeNull();
  });

  it("finds methods and object members", () => {
    const t = "class A {\n  private run(x: number): void {\n  }\n}\nconst o = {\n  tick: function () {},\n};";
    expect(findDefinition(t, "run", "ts")).toBe(t.indexOf("run"));
    expect(findDefinition(t, "tick", "ts")).toBe(t.indexOf("tick"));
  });

  it("finds Python and Rust declarations", () => {
    expect(findDefinition("x = 1\ndef f(a):\n  pass\nclass K:\n  pass", "f", "py")).toBe(10);
    expect(findDefinition("fn main() {}\nlet mut n = 1;\nstruct S;", "S", "rs")).toBe("fn main() {}\nlet mut n = 1;\nstruct ".length);
    expect(findDefinition("fn main() {}\nlet mut n = 1;", "n", "rs")).toBe("fn main() {}\nlet mut ".length);
  });

  it("finds CSS classes and HTML ids", () => {
    expect(findDefinition("a { }\n.key { color: red; }", "key", "css")).toBe(7);
    expect(findDefinition('<div id="result">0</div>', "result", "html")).toBe(9);
  });

  it("passes over the declaration the cursor is on", () => {
    const t = "const a = 1;\nfunction a2() {}\nconst a = 2;";
    const first = findDefinition(t, "a", "ts")!;
    expect(first).toBe(6);
    expect(findDefinition(t, "a", "ts", first)).toBe(t.lastIndexOf("a ="));
    expect(findDefinition("const only = 1;", "only", "ts", 6)).toBeNull();
  });
});

describe("formatting and asking", () => {
  it("pretty-prints JSON, and leaves invalid or formatted text alone", () => {
    expect(formatJson('{"a":[1,2],"b":{"c":null}}')).toBe('{\n  "a": [\n    1,\n    2\n  ],\n  "b": {\n    "c": null\n  }\n}\n');
    expect(formatJson("{not json")).toBeNull();
    expect(formatJson('{\n  "a": 1\n}\n')).toBeNull();
  });

  it("quotes code with where it is from", () => {
    expect(quoteCode("src/a.ts", "let x = 1;", [3, 3])).toBe("src/a.ts (line 3)\n```ts\nlet x = 1;\n```");
    expect(quoteCode("src/a.ts", "a\nb", [3, 4])).toContain("(lines 3-4)");
    expect(quoteCode("notes.txt", "x")).toBe("notes.txt\n```\nx\n```");
    expect(quoteCode("a.md", "```js\n1\n```")).toContain("~~~~"); // code that holds a fence is not cut short
  });

  it("builds the three asks, with the code after them", () => {
    const q = quoteCode("a.py", "x = 1");
    expect(askPrompt("explain", q)).toMatch(/^Explain this code/);
    expect(askPrompt("fix", q)).toMatch(/fix the problems/i);
    expect(askPrompt("review", q)).toMatch(/Do not change any files/);
    expect(askPrompt("review", q).endsWith(q)).toBe(true);
  });
});
