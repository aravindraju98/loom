import { describe, expect, it } from "vitest";
import { estimateLoad, fitVerdict, loadChoices } from "../memfit";
import type { MemInfo, ModelEntry, Settings } from "../api";

const GiB = 2 ** 30;
const mem = { vram_total: 16 * GiB, vram_free: 15 * GiB, ram_total: 32 * GiB, ram_free: 14 * GiB } as MemInfo;
const s = { ctx: 16384, gpu_layers: -1, flash_attn: "auto", cache_type_k: "", cache_type_v: "" } as Settings;
const model = (gb: number, more: Partial<ModelEntry> = {}) => ({
  id: "m", name: "m", size_bytes: gb * GiB, moe: false, engine: "llama",
  kv: { layers: 48, heads: 32, kv_heads: 4, embd: 2048, key_len: 128, value_len: 128, full_attn_every: 0 }, ...more,
}) as ModelEntry;

describe("the Models page's fit column", () => {
  it("tells apart VRAM, part in RAM and too big for llama.cpp", () => {
    expect(fitVerdict(model(5), "llama", {}, s, mem)).toMatchObject({ tone: "ok", label: "Fits in VRAM" });
    expect(fitVerdict(model(18), "llama", {}, s, mem)).toMatchObject({ tone: "warn", label: "Partly in RAM" });
    expect(fitVerdict(model(60), "llama", {}, s, mem)).toMatchObject({ tone: "bad", label: "Won't fit" });
    expect(fitVerdict(model(5), "llama", {}, s, null).tone).toBe("none");
  });

  it("names the context that would fit when only the context is too big", () => {
    const v = fitVerdict(model(18), "llama", { ctx: 1_048_576 }, s, mem);
    expect(v.tone).toBe("bad");
    expect(v.detail).toMatch(/^Would fit with \d+k context$/);
  });

  it("says when too many layers were put on the GPU", () => {
    expect(fitVerdict(model(18), "llama", { gpu_layers: 999 }, s, mem)).toMatchObject({ tone: "bad", detail: expect.stringMatching(/of VRAM$/) });
  });

  it("counts RAM and disk for PolyStrata, and its KV cache against VRAM", () => {
    expect(fitVerdict(model(20), "polystrata", { ctx: 32768 }, s, mem)).toMatchObject({ tone: "ok", label: "Fits in VRAM + RAM" });
    expect(fitVerdict(model(60), "polystrata", { ctx: 32768 }, s, mem)).toMatchObject({ tone: "warn", label: "Partly on disk" });
    expect(fitVerdict(model(20), "polystrata", { ctx: 1_048_576 }, s, mem).label).toBe("Won't fit");
  });

  it("says 'at least' when the file doesn't give the cache's shape", () => {
    expect(fitVerdict(model(5, { kv: undefined }), "llama", {}, s, mem).detail).toMatch(/^At least/);
    // PolyStrata on its profile's own context, which the page doesn't know
    expect(fitVerdict(model(20), "polystrata", {}, s, mem).detail).toMatch(/^At least/);
  });
});

describe("the settings a load uses", () => {
  it("keeps V at f16 without flash attention, as the engine does", () => {
    expect(loadChoices(model(5), "llama", {}, s).typeV).toBe("q8_0");
    expect(loadChoices(model(5), "llama", { flash_attn: "off" }, s).typeV).toBe("f16");
    expect(estimateLoad(model(5), "llama", { flash_attn: "off" }, s, mem).kv!).toBeGreaterThan(estimateLoad(model(5), "llama", {}, s, mem).kv!);
  });
});
