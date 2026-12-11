import { describe, expect, it } from "vitest";
import { textTargetOf } from "../ui/TextMenu";

describe("right-click menu", () => {
  it("offers editing in text fields and copying of selected text, nothing elsewhere", () => {
    const input = document.createElement("input");
    expect(textTargetOf(input, "")?.kind).toBe("field");
    const box = document.createElement("textarea");
    expect(textTargetOf(box, "")?.kind).toBe("field");
    // checkboxes and buttons are not text
    const check = document.createElement("input");
    check.type = "checkbox";
    expect(textTargetOf(check, "")).toBeNull();
    const plain = document.createElement("div");
    expect(textTargetOf(plain, "")).toBeNull();
    expect(textTargetOf(plain, "some words")?.kind).toBe("text");
    const ed = document.createElement("div");
    ed.setAttribute("contenteditable", "true");
    const inner = document.createElement("span");
    ed.append(inner);
    expect(textTargetOf(inner, "")?.kind).toBe("editable");
    // a text node inside a field's parent counts by its element
    const p = document.createElement("p");
    const txt = document.createTextNode("hi");
    p.append(txt);
    expect(textTargetOf(txt, "hi")?.kind).toBe("text");
  });
});
