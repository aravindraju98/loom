import { describe, expect, it } from "vitest";
import { applyMention, mentionAt } from "../Mention";

describe("@ to attach a file", () => {
  it("finds the @word being typed before the caret", () => {
    expect(mentionAt("look at @eng", 12)).toEqual({ start: 8, query: "eng" });
    expect(mentionAt("@", 1)).toEqual({ start: 0, query: "" });
    // not an email address, and not after the caret moved past a space
    expect(mentionAt("mail me@host", 12)).toBeNull();
    expect(mentionAt("look at @eng now", 16)).toBeNull();
  });

  it("puts the file's path in place of the @word, keeping the rest", () => {
    const at = mentionAt("fix @eng please", 8)!;
    expect(applyMention("fix @eng please", at, "app/engine.py")).toEqual({ text: "fix @app/engine.py  please", caret: 19 });
  });
});
