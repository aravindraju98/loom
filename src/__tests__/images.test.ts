import { describe, expect, it } from "vitest";
import { fitSize, isImageFile, MAX_EDGE } from "../images";
import { chatMarkdown } from "../state";
import type { Chat } from "../api";

describe("picture input", () => {
  it("shrinks big pictures to the longest side and never enlarges", () => {
    expect(fitSize(4000, 2000)).toEqual({ w: MAX_EDGE, h: MAX_EDGE / 2 });
    expect(fitSize(1000, 3000, 1500)).toEqual({ w: 500, h: 1500 });
    expect(fitSize(300, 200)).toEqual({ w: 300, h: 200 });
    expect(fitSize(0, 0)).toEqual({ w: 1, h: 1 });
  });

  it("accepts raster pictures only", () => {
    for (const t of ["image/png", "image/jpeg", "image/webp", "image/gif"]) expect(isImageFile({ type: t })).toBe(true);
    for (const t of ["image/svg+xml", "text/plain", "application/pdf", ""]) expect(isImageFile({ type: t })).toBe(false);
  });

  it("mentions attached pictures in the Markdown export, without embedding them", () => {
    const c: Chat = { id: "c", title: "t", updated: 0, messages: [{ role: "user", content: "look", ui: { images: ["data:image/png;base64,AAAA", "data:image/png;base64,BBBB"] } }] };
    const md = chatMarkdown(c);
    expect(md).toContain("_(2 pictures attached)_");
    expect(md).not.toContain("base64");
  });
});
