import { afterEach, describe, expect, it } from "vitest";
import type { MemInfo, Settings } from "../api";
import { modelFolders, needsOnboarding, openSetup, pcSummary, ready, setupRequested, setupStatus, withFolder } from "../onboarding";
import { settingsOpen } from "../state";

const GB = 2 ** 30;
const cfg = (over: Partial<Settings> = {}): Settings => ({ llama_server: "", polystrata_dir: "", workspace: "", model_dirs: [], onboarding_done: false, ...over }) as Settings;
const mem = (over: Partial<MemInfo> = {}): MemInfo => ({ gpu: "RTX 4070", vram_total: 12 * GB, vram_free: 11 * GB, ram_total: 32 * GB, ram_free: 20 * GB, cpu_cores: 8, cpu_threads: 16, ...over }) as MemInfo;

afterEach(() => {
  setupRequested.value = false;
  settingsOpen.value = false;
});

describe("setupStatus", () => {
  it("reads each step from the settings, the PC and the model list", () => {
    expect(setupStatus(cfg(), null, 0)).toEqual({ gpu: false, engine: false, models: 0, workspace: false });
    expect(setupStatus(cfg({ llama_server: "C:\\x\\llama-server.exe", workspace: "D:\\p" }), mem(), 3)).toEqual({ gpu: true, engine: true, models: 3, workspace: true });
  });

  it("counts either engine, and ignores blanks", () => {
    expect(setupStatus(cfg({ polystrata_dir: "D:\\poly" }), null, 0).engine).toBe(true);
    expect(setupStatus(cfg({ llama_server: "   " }), null, 0).engine).toBe(false);
    expect(setupStatus(cfg({ workspace: "  " }), null, 0).workspace).toBe(false);
  });

  it("finds no graphics card when the PC reports none", () => {
    expect(setupStatus(cfg(), mem({ gpu: "" }), 0).gpu).toBe(false);
    expect(setupStatus(cfg(), mem({ vram_total: 0 }), 0).gpu).toBe(false);
    expect(setupStatus(null, null, 0)).toEqual({ gpu: false, engine: false, models: 0, workspace: false });
  });

  it("is ready to run a model with an engine and a model, whatever else is missing", () => {
    expect(ready(setupStatus(cfg({ llama_server: "x" }), null, 1))).toBe(true);
    expect(ready(setupStatus(cfg({ llama_server: "x" }), null, 0))).toBe(false);
    expect(ready(setupStatus(cfg(), null, 5))).toBe(false);
  });
});

describe("needsOnboarding", () => {
  it("is offered when a model cannot run yet", () => {
    expect(needsOnboarding(cfg(), 0)).toBe(true);
    expect(needsOnboarding(cfg({ llama_server: "x" }), 0)).toBe(true); // an engine but no models
    expect(needsOnboarding(cfg(), 4)).toBe(true); // models but no engine
  });

  it("is not offered to a setup that already works, with or without a project folder", () => {
    expect(needsOnboarding(cfg({ llama_server: "x" }), 2)).toBe(false);
    expect(needsOnboarding(cfg({ polystrata_dir: "d", workspace: "w" }), 2)).toBe(false);
  });

  it("is not offered again once dismissed, nor before the settings have loaded", () => {
    expect(needsOnboarding(cfg({ onboarding_done: true }), 0)).toBe(false);
    expect(needsOnboarding(null, 0)).toBe(false);
  });
});

describe("model folders", () => {
  it("lists them trimmed, without blanks", () => {
    expect(modelFolders(null)).toEqual([]);
    expect(modelFolders(cfg({ model_dirs: [" E:\\Models ", "", "  ", "D:\\gguf"] }))).toEqual(["E:\\Models", "D:\\gguf"]);
  });

  it("adds a folder once: case, trailing slashes and spaces do not make a new one", () => {
    const l = ["E:\\Models"];
    expect(withFolder(l, "D:\\more")).toEqual(["E:\\Models", "D:\\more"]);
    expect(withFolder(l, "e:\\models\\")).toBe(l);
    expect(withFolder(l, " E:\\Models ")).toBe(l);
    expect(withFolder(l, "/home/me/models")).toEqual(["E:\\Models", "/home/me/models"]);
    expect(withFolder(l, "   ")).toBe(l);
    expect(withFolder([], "/a/b/")).toEqual(["/a/b"]);
  });
});

describe("pcSummary", () => {
  it("says what it found", () => {
    expect(pcSummary(null)).toBe("Checking this PC…");
    expect(pcSummary(mem())).toBe("RTX 4070 · 12 GB video memory · 32 GB memory");
    expect(pcSummary(mem({ vram_total: 7.8 * GB, ram_total: 8 * GB }))).toBe("RTX 4070 · 7.8 GB video memory · 8.0 GB memory");
  });

  it("explains a PC without a graphics card", () => {
    const s = pcSummary(mem({ gpu: "", vram_total: 0 }));
    expect(s).toContain("No graphics card found");
    expect(s).toContain("CPU");
  });
});

describe("openSetup", () => {
  it("opens the guide and closes the settings page that was in the way", () => {
    settingsOpen.value = true;
    openSetup();
    expect(setupRequested.value).toBe(true);
    expect(settingsOpen.value).toBe(false);
  });
});
