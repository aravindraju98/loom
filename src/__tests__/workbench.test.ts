import { describe, expect, it } from "vitest";
import { fileKind } from "../workbench/fileIcons";
import { closeTab, openTab, pinTab, renameTabs, tabLabels } from "../workbench/tabs";
import type { Tab } from "../workbench/tabs";

const clean = () => false;

describe("editor tabs", () => {
  it("reuses the preview slot for single clicks", () => {
    let t: Tab[] = [];
    t = openTab(t, "a", true, clean);
    t = openTab(t, "b", true, clean);
    expect(t).toEqual([{ path: "b", preview: true }]);
  });

  it("keeps pinned tabs and pins a preview on double-click", () => {
    let t: Tab[] = openTab([], "a", false, clean);
    t = openTab(t, "b", true, clean);
    t = openTab(t, "b", false, clean);
    t = openTab(t, "c", true, clean);
    expect(t).toEqual([
      { path: "a", preview: false },
      { path: "b", preview: false },
      { path: "c", preview: true },
    ]);
  });

  it("never replaces a preview tab with unsaved edits", () => {
    const t = openTab([{ path: "a", preview: true }], "b", true, (p) => p === "a");
    expect(t.map((x) => x.path)).toEqual(["a", "b"]);
    expect(pinTab(t, "a")[0].preview).toBe(false);
  });

  it("activates the right neighbour on close, else the left", () => {
    const t: Tab[] = ["a", "b", "c"].map((path) => ({ path, preview: false }));
    expect(closeTab(t, "b", "b").active).toBe("c");
    expect(closeTab(t, "c", "c").active).toBe("b");
    expect(closeTab(t, "a", "c").active).toBe("c");
    expect(closeTab([{ path: "a", preview: false }], "a", "a").active).toBeNull();
  });

  it("follows renames of files and folders", () => {
    const t: Tab[] = [{ path: "D:\\p\\src\\a.ts", preview: false }, { path: "D:\\p\\b.ts", preview: false }];
    expect(renameTabs(t, "D:\\p\\src", "D:\\p\\lib").map((x) => x.path)).toEqual(["D:\\p\\lib\\a.ts", "D:\\p\\b.ts"]);
  });

  it("labels same-named files with their folder", () => {
    const l = tabLabels(["D:\\p\\a\\index.ts", "D:\\p\\b\\index.ts", "D:\\p\\main.rs"]);
    expect(l.get("D:\\p\\main.rs")).toBe("main.rs");
    expect(l.get("D:\\p\\a\\index.ts")).toBe("index.ts · p/a");
  });
});

describe("file kinds", () => {
  it("maps names and extensions to icons and languages", () => {
    expect(fileKind("main.rs")).toMatchObject({ label: "RS", lang: "rust" });
    expect(fileKind("App.TSX").lang).toBe("tsx");
    expect(fileKind("package.json").label).toBe("npm");
    expect(fileKind(".env.local").label).toBe("ENV");
    expect(fileKind("README.md").lang).toBe("markdown");
    expect(fileKind("photo.png").label).toBe("");
    expect(fileKind("Makefile").lang).toBeUndefined();
  });
});
