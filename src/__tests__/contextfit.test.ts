import { describe, expect, it } from "vitest";
import { contextTooBig, kvBytes } from "../memfit";
import type { KvShape, MemInfo } from "../api";

const GiB = 2 ** 30;
const shape = { layers: 48, heads: 16, kv_heads: 16, embd: 2048, key_len: 128, value_len: 128, full_attn_every: 0 } as KvShape;
const mem = { vram_total: 16 * GiB, vram_free: 15 * GiB, ram_total: 32 * GiB, ram_free: 20 * GiB } as MemInfo;

describe("a context too big for this PC", () => {
  it("is reported with the largest one that fits", () => {
    const big = contextTooBig("polystrata", 20 * GiB, shape, 1_000_000, "q8_0", "q8_0", mem)!;
    expect(big.need).toBeGreaterThan(big.free);
    expect(big.maxCtx).toBeGreaterThan(0);
    expect(kvBytes(shape, big.maxCtx, "q8_0", "q8_0")! + 2 * GiB).toBeLessThanOrEqual(mem.vram_free);
    expect(contextTooBig("polystrata", 20 * GiB, shape, big.maxCtx, "q8_0", "q8_0", mem)).toBeNull();
  });

  it("is not reported when it fits or when memory is unknown", () => {
    expect(contextTooBig("llama", 8 * GiB, shape, 8192, "q8_0", "q8_0", mem)).toBeNull();
    expect(contextTooBig("llama", 8 * GiB, shape, 1_000_000, "q8_0", "q8_0", null)).toBeNull();
    expect(contextTooBig("llama", 80 * GiB, shape, 8192, "q8_0", "q8_0", mem)!.maxCtx).toBe(0);
  });
});
