import { describe, expect, it } from "vitest";
import { buildMenus } from "../MenuBar";

describe("menu bar", () => {
  const menus = buildMenus();

  it("has the menus of an editor, then the app's own, in order", () => {
    expect(menus.map((m) => m.label)).toEqual(["File", "Edit", "Selection", "View", "Go", "Run", "Terminal", "Model", "Agent", "Help"]);
  });

  it("Edit and Selection items wait for an editor", () => {
    for (const id of ["edit", "selection"]) {
      const items = menus.find((m) => m.id === id)!.items.filter((it) => typeof it === "object" && "label" in it);
      expect(items.length).toBeGreaterThan(0);
      // no code editor is showing in this test, so every one is disabled
      for (const it of items) expect(typeof it === "object" && "disabled" in it && it.disabled, `${id}: ${typeof it === "object" && "label" in it ? it.label : ""}`).toBe(true);
    }
  });

  it("Terminal menu opens the agent's runs first", () => {
    const term = menus.find((m) => m.id === "terminal")!;
    const first = term.items[0];
    expect(typeof first === "object" && "label" in first && first.label).toBe("Agent runs");
  });

  it("View lists the terminal toggle", () => {
    const view = menus.find((m) => m.id === "view")!;
    expect(view.items.some((it) => typeof it === "object" && "label" in it && it.label === "Terminal")).toBe(true);
  });

  it("every item does something and has a label", () => {
    for (const m of menus) {
      for (const it of m.items) {
        if (it === "sep" || "heading" in it) continue;
        expect(it.label.length, `${m.label} item`).toBeGreaterThan(0);
        expect(typeof it.run, `${m.label} > ${it.label}`).toBe("function");
      }
    }
  });

  it("never starts or ends a menu with a separator, or doubles one", () => {
    for (const m of menus) {
      expect(m.items[0], m.label).not.toBe("sep");
      expect(m.items[m.items.length - 1], m.label).not.toBe("sep");
      m.items.forEach((it, i) => it === "sep" && expect(m.items[i - 1], `${m.label} #${i}`).not.toBe("sep"));
    }
  });

  it("shows exactly one agent mode as checked", () => {
    const agent = menus.find((m) => m.id === "agent")!;
    const modes = agent.items.filter((it) => typeof it === "object" && "label" in it && /mode$/i.test(it.label));
    expect(modes.filter((it) => typeof it === "object" && "checked" in it && it.checked)).toHaveLength(1);
  });
});
