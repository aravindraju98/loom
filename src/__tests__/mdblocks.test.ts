import { describe, expect, it } from "vitest";
import { insertBlock, parseBlocks, replaceBlock, toggleTask } from "../mdblocks";

const PLAN = "# Plan\r\n\r\nFix it, see [docs][d].\r\n\r\n## Steps\r\n\r\n- [ ] read the code\r\n- [x] write a test\r\n  - nested\r\n\r\n[d]: https://example.com\r\n";

describe("markdown blocks", () => {
  it("splits into blocks that point at the original text", () => {
    const doc = parseBlocks(PLAN);
    expect(doc.crlf).toBe(true);
    expect(doc.blocks.map((b) => b.type)).toEqual(["heading", "paragraph", "heading", "list"]);
    for (const b of doc.blocks) expect(doc.text.slice(b.start, b.end)).toBe(b.raw);
    expect(doc.defs).toBe("[d]: https://example.com");
  });

  it("replaces one block and keeps everything else byte for byte", () => {
    const doc = parseBlocks(PLAN);
    const out = replaceBlock(doc, 1, "Fix it properly.");
    expect(out).toBe(PLAN.replace("Fix it, see [docs][d].", "Fix it properly."));
    // nothing changed: same file
    expect(replaceBlock(doc, 2, doc.blocks[2].raw)).toBe(PLAN);
  });

  it("removes a block when its text is cleared", () => {
    const doc = parseBlocks("a\n\nb\n\nc\n");
    expect(replaceBlock(doc, 1, "  ")).toBe("a\n\nc\n");
  });

  it("adds blocks at the start, between and at the end", () => {
    const doc = parseBlocks("a\n\nb\n");
    expect(insertBlock(doc, -1, "new")).toBe("new\n\na\n\nb\n");
    expect(insertBlock(doc, 0, "new")).toBe("a\n\nnew\n\nb\n");
    expect(insertBlock(doc, 9, "new")).toBe("a\n\nb\n\nnew\n");
    expect(insertBlock(parseBlocks(""), 9, "first")).toBe("first\n");
  });

  it("ticks and unticks task list items", () => {
    const doc = parseBlocks(PLAN);
    const tasks = doc.blocks[3].tasks!;
    expect(tasks.map((t) => [t.checked, t.text.split("\n")[0]])).toEqual([[false, "read the code"], [true, "write a test"]]);
    const once = toggleTask(doc, tasks[0].at);
    expect(once).toBe(PLAN.replace("- [ ] read", "- [x] read"));
    const twice = parseBlocks(once);
    expect(toggleTask(twice, twice.blocks[3].tasks![1].at)).toBe(once.replace("- [x] write", "- [ ] write"));
  });

  it("leaves lists without checkboxes alone", () => {
    expect(parseBlocks("- a\n- b\n").blocks[0].tasks).toBeUndefined();
  });
});
