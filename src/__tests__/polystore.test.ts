import { describe, expect, it } from "vitest";
import { defaultInstall, jobPercent, stoppedWithoutEngine, visibleSizes } from "../PolyStorePanel";
import { polyRamWanted, polyRamWarning } from "../memfit";
import type { PolyFamily } from "../api";

const GiB = 2 ** 30;

describe("PolyStrata models", () => {
  it("uses the newest git release by default, else the first folder", () => {
    const a = { dir: "A", version: null, git: false, profiles: 3 };
    const b = { dir: "B", version: "v0.2.9-poly.3", git: true, profiles: 1 };
    const c = { dir: "C", version: "v0.2.20-poly.10", git: true, profiles: 0 };
    expect(defaultInstall([a, b, c])).toBe("C");
    expect(defaultInstall([a])).toBe("A");
    expect(defaultInstall([])).toBe("");
  });

  it("reports progress over all the install's files", () => {
    expect(jobPercent(null)).toBeNull();
    expect(jobPercent({ running: true, result: "running" })).toBeNull();
    expect(jobPercent({ running: true, result: "running", download: { file: "x", done_gb: 1, total_gb: 4, percent: 25 } })).toBe(25);
    const parts = [
      { kind: "model", name: "Model files", done_gb: 10, total_gb: 20, state: "downloading" },
      { kind: "vision", name: "Picture reader", done_gb: 0, total_gb: 0, state: "waiting" },
      { kind: "engine", name: "Engine", done_gb: 5, total_gb: 5, state: "done" },
    ];
    expect(jobPercent({ running: true, result: "running", parts })).toBe(60);
  });

  it("hides only the sizes PolyStrata says would run slower", () => {
    const s = (model: string, on_this_pc: string | null) =>
      ({ model, about: "", download_gb: 1, ram_needed_gb: 1, experimental: false, images: false, on_this_pc, installed: false, id: model, engine_min: null });
    const f: PolyFamily = { family: "f", title: "F", about: "", experimental: false, images: false, sizes: [s("a", "fits"), s("b", "may run slower"), s("c", null)] };
    expect(visibleSizes(f, false).map((x) => x.model)).toEqual(["a", "b", "c"]);
    expect(visibleSizes(f, true).map((x) => x.model)).toEqual(["a", "c"]);
  });

  it("compares the RAM a model wants with what this PC has free", () => {
    const mem = { gpu: "x", vram_total: 16 * GiB, vram_free: 14 * GiB, ram_total: 32 * GiB, ram_free: 20 * GiB, cpu_cores: 8, cpu_threads: 16 };
    // 22 GB of weights + 2 GB working memory, 14 GB of it on the GPU: 10 GB in RAM
    expect(polyRamWanted(22 * GiB, null, mem)).toBe(10 * GiB);
    expect(polyRamWarning(22 * GiB, null, mem)).toBeNull();
    expect(polyRamWarning(22 * GiB, null, { ...mem, ram_free: 6 * GiB })).toMatch(/about 10\.0 GB of RAM.*only 6\.0 GB/);
    // a small model that fits in VRAM wants no RAM
    expect(polyRamWanted(8 * GiB, null, mem)).toBe(0);
    // unknown memory: no guess
    expect(polyRamWanted(22 * GiB, null, null)).toBeNull();
    expect(polyRamWanted(22 * GiB, null, { ...mem, vram_total: 0 })).toBeNull();
  });

  it("offers the engine fix only when setup stopped for want of an engine", () => {
    const failed = { running: false, result: "failed" };
    expect(stoppedWithoutEngine({ ...failed, error: "no ready-made AMD engine for this PolyStrata version" })).toBe(true);
    expect(stoppedWithoutEngine({ ...failed, error: "setup stopped", last_lines: ["[!] no engine from the update feed: {"] })).toBe(true);
    expect(stoppedWithoutEngine({ ...failed, error: "not enough disk space" })).toBe(false);
    expect(stoppedWithoutEngine({ running: true, result: "running", last_lines: ["no engine from the update feed"] })).toBe(false);
    expect(stoppedWithoutEngine(null)).toBe(false);
  });
});
