// Memory estimates for loading a model, from the GGUF's shape and the memory this PC reports (no fixed sizes).
import type { KvShape, LoadConfig, MemInfo, ModelEntry, Settings } from "./api";

const GiB = 2 ** 30;

/** The KV cache type when none is chosen (also the Rust side's DEFAULT_KV) */
export const DEFAULT_KV = "q8_0";

export const fmtCtx = (n: number) => (n >= 1024 ? `${Math.round(n / 1024)}k` : String(n));

/** Bytes per cached element for each KV cache type (block formats include their scales). */
const KV_BYTES: Record<string, number> = {
  f32: 4, f16: 2, bf16: 2, fp16: 2, q8_0: 34 / 32, q5_1: 24 / 32, q5_0: 22 / 32, q4_1: 20 / 32, q4_0: 18 / 32, iq4_nl: 18 / 32,
  int8: 1.03, fp8: 1,
};

/** KV cache bytes for `ctx` tokens; null when the GGUF header didn't say enough. */
export function kvBytes(kv: KvShape | undefined, ctx: number, typeK: string, typeV: string): number | null {
  if (!kv || !kv.layers || !(kv.heads || kv.kv_heads)) return null;
  const headDim = kv.heads ? kv.embd / kv.heads : 0;
  const k = kv.key_len || headDim;
  const v = kv.value_len || headDim;
  if (!k || !v) return null;
  const heads = kv.kv_heads || kv.heads;
  // int8k: int8 keys, fp16 values
  const bk = typeK === "int8k" ? 1.03 : KV_BYTES[typeK] ?? 2;
  const bv = typeV === "int8k" ? 2 : KV_BYTES[typeV] ?? 2;
  const full = kv.full_apps ?? 0;
  const swa = kv.swa_apps ?? 0;
  if (full + swa > 0) {
    // sliding-window layers keep only the last swa_window tokens; looped layers are counted once per run
    const sk = kv.swa_key_len || k;
    const sv = kv.swa_value_len || v;
    const win = Math.min(ctx, kv.swa_window || ctx);
    return heads * (full * (k * bk + v * bv) * ctx + swa * (sk * bk + sv * bv) * win);
  }
  const layers = kv.full_attn_every > 1 ? Math.floor(kv.layers / kv.full_attn_every) : kv.layers;
  return layers * heads * (k * bk + v * bv) * ctx;
}

/**
 * The KV cache a load allocates. PolyStrata's hybrid models also keep compressed attention and its index for each
 * token, which the header's full-attention layers don't count and a smaller KV format doesn't shrink: a Qwen4 35B's
 * saved caches take about 0.35 of the fp16 size more.
 */
export function engineKvBytes(engine: string, shape: KvShape | undefined, ctx: number, typeK: string, typeV: string): number | null {
  const b = kvBytes(shape, ctx, typeK, typeV);
  return b != null && engine === "polystrata" && shape!.full_attn_every > 1 ? b + 0.35 * kvBytes(shape, ctx, "fp16", "fp16")! : b;
}

export type Fit = "vram" | "ram" | "no" | "unknown";

/** PolyStrata's working memory on the GPU beside the KV cache (buffers, the attention weights). */
const POLY_WORK = 2 * GiB;

/**
 * Where a load ends up. llama.cpp: weights + KV + ~5% and 600 MB of buffers against free VRAM, then VRAM + RAM.
 * PolyStrata streams experts from RAM/SSD, so only the KV cache and some working memory need VRAM.
 */
export function estimateFit(engine: string, weights: number, kv: number | null, mem: MemInfo | null): { fit: Fit; need: number } {
  const kvb = kv ?? 0;
  if (engine === "polystrata") {
    const need = kvb + POLY_WORK;
    if (!mem?.vram_total) return { fit: "unknown", need };
    return { fit: need <= mem.vram_free ? "vram" : "no", need };
  }
  const need = weights * 1.05 + kvb + 600 * 2 ** 20;
  if (!mem?.vram_total) return { fit: "unknown", need };
  if (need <= mem.vram_free) return { fit: "vram", need };
  if (need <= mem.vram_free + mem.ram_free) return { fit: "ram", need };
  return { fit: "no", need };
}

/** Share of an MoE model's weights that are expert weights (the rest: attention, embeddings, shared parts). */
const EXPERT_SHARE = 0.9;
const BUFFERS = 600 * 2 ** 20;

export interface LlamaLoad {
  weights: number;
  /** transformer layers in the file (0 = unknown) */
  layers: number;
  /** layers on the GPU; null = automatic (llama.cpp fits as many as free VRAM holds) */
  gpuLayers: number | null;
  /** MoE: layers whose expert weights stay on the CPU (--n-cpu-moe) */
  cpuMoe: number;
  moe: boolean;
  kv: number | null;
  /** false: the KV cache lives in system RAM */
  kvOffload: boolean;
  /** draft model for speculative decoding, fully on the GPU */
  draft: number;
}

/**
 * Where a llama.cpp load puts its memory: weights per layer split between GPU and CPU the way llama-server does
 * (-ngl offloads the last layers, --n-cpu-moe keeps the experts of the first layers on the CPU), the KV cache with
 * its layers unless offload is off, plus ~5% and 600 MB of buffers on the GPU.
 */
export function estimateLlama(p: LlamaLoad, mem: MemInfo | null): { fit: Fit; vram: number; ram: number } {
  const kv = p.kv ?? 0;
  const total = p.weights * 1.05 + kv + BUFFERS + p.draft;
  if (p.gpuLayers == null || !p.layers) {
    // automatic: as much on the GPU as fits
    if (!mem?.vram_total) return { fit: "unknown", vram: total, ram: 0 };
    const vram = Math.min(total, mem.vram_free);
    const ram = total - vram;
    return { fit: ram <= 0 ? "vram" : ram <= mem.ram_free ? "ram" : "no", vram, ram };
  }
  const L = p.layers;
  const onGpu = Math.min(Math.max(p.gpuLayers, 0), L);
  const perLayer = (p.weights * 1.05) / L;
  const firstGpu = L - onGpu; // layers [firstGpu, L) are on the GPU
  const cpuMoe = p.moe ? Math.min(Math.max(p.cpuMoe, 0), L) : 0;
  const expertsBack = Math.max(0, cpuMoe - firstGpu) * perLayer * EXPERT_SHARE; // GPU layers whose experts stay on the CPU
  let vram = onGpu * perLayer - expertsBack + (onGpu > 0 ? BUFFERS : 0) + p.draft;
  const kvGpu = p.kvOffload ? (kv * onGpu) / L : 0;
  vram += kvGpu;
  const ram = p.weights * 1.05 - (onGpu * perLayer - expertsBack) + (kv - kvGpu);
  if (!mem?.vram_total) return { fit: "unknown", vram, ram };
  if (vram > mem.vram_free || ram > mem.ram_free) return { fit: "no", vram, ram };
  return { fit: ram < 2 ** 28 ? "vram" : "ram", vram, ram };
}

/**
 * PolyStrata keeps the experts that don't fit in free VRAM in RAM; what doesn't fit there either is read from the
 * SSD on every token, which is much slower. Returns the RAM this model wants beside the free VRAM, or null when this
 * PC's memory or the model's size is unknown.
 */
export function polyRamWanted(weights: number, kv: number | null, mem: MemInfo | null): number | null {
  if (!weights || !mem?.ram_total || !mem.vram_total) return null;
  return Math.max(0, weights + (kv ?? 0) + POLY_WORK - mem.vram_free);
}

/** A warning when free RAM can't hold what PolyStrata wants there; null when it can (or we can't tell). */
export function polyRamWarning(weights: number, kv: number | null, mem: MemInfo | null): string | null {
  const want = polyRamWanted(weights, kv, mem);
  if (want == null || !mem || mem.ram_free >= want) return null;
  const gb = (n: number) => (n / GiB).toFixed(1);
  return `This model wants about ${gb(want)} GB of RAM beside the free VRAM, but only ${gb(mem.ram_free)} GB is free. `
    + "The rest is read from the disk, which is slower; close other apps for full speed.";
}

/**
 * Does a context fit this PC? null when it does, or when we can't tell. Otherwise what the load needs, what is free
 * (VRAM for PolyStrata, whose weights can be read from disk; VRAM and RAM for llama.cpp) and the largest context that
 * fits (0 when none does).
 */
export function contextTooBig(
  engine: string, weights: number, shape: KvShape | undefined, ctx: number, typeK: string, typeV: string, mem: MemInfo | null,
): { need: number; free: number; maxCtx: number } | null {
  const at = (n: number) => {
    const kv = engineKvBytes(engine, shape, n, typeK, typeV);
    return kv == null ? null : estimateFit(engine, weights, kv, mem);
  };
  const now = ctx ? at(ctx) : null;
  if (!now || now.fit !== "no" || !mem) return null;
  // the largest fitting multiple of 1024 below the one asked for
  let lo = 0;
  let hi = Math.floor((ctx - 1) / 1024);
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (at(mid * 1024)!.fit === "no") hi = mid - 1;
    else lo = mid;
  }
  return { need: now.need, free: engine === "polystrata" ? mem.vram_free : mem.vram_free + mem.ram_free, maxCtx: lo * 1024 };
}

type Globals = Pick<Settings, "ctx" | "gpu_layers" | "flash_attn" | "cache_type_k" | "cache_type_v">;

/** The memory settings a load would use: the model's own options, then the global ones, then the defaults. */
export function loadChoices(m: ModelEntry, engine: string, c: LoadConfig, s: Globals) {
  const poly = engine === "polystrata";
  // unchosen: PolyStrata takes the profile's --kv, else its family's 8-bit format, else fp16; llama.cpp takes 8-bit; V stays f16 without flash attention
  const typeK = poly ? c.kv || m.poly_kv || "fp16" : c.cache_type_k || s.cache_type_k || DEFAULT_KV;
  const typeV = poly ? typeK : c.cache_type_v || s.cache_type_v || ((c.flash_attn ?? s.flash_attn) === "off" ? "f16" : DEFAULT_KV);
  // 0 for PolyStrata: its profile's own context
  return { ctx: c.ctx ?? (poly ? 0 : s.ctx), typeK, typeV, gpuLayers: c.gpu_layers ?? s.gpu_layers };
}

/** What loading a model with these options needs and where it goes. `need` is VRAM only for PolyStrata. */
export function estimateLoad(m: ModelEntry, engine: string, c: LoadConfig, s: Globals, mem: MemInfo | null, draft = 0) {
  const ch = loadChoices(m, engine, c, s);
  // llama.cpp splits one context between parallel slots, so the KV size depends on the context only
  const kv = ch.ctx ? engineKvBytes(engine, m.kv, ch.ctx, ch.typeK, ch.typeV) : null;
  if (engine === "polystrata") return { ...ch, kv, vram: 0, ram: 0, ...estimateFit(engine, m.size_bytes, kv, mem) };
  const e = estimateLlama({
    weights: m.size_bytes, layers: m.kv?.layers ?? 0, gpuLayers: ch.gpuLayers < 0 ? null : ch.gpuLayers, cpuMoe: c.cpu_moe ?? 0, moe: m.moe,
    kv, kvOffload: c.kv_offload ?? true, draft,
  }, mem);
  return { ...ch, kv, ...e, need: e.vram + e.ram };
}

/** The Models page's answer to "will it run here?": a short verdict, what it means, and how good that is. */
export function fitVerdict(
  m: ModelEntry, engine: string, c: LoadConfig, s: Globals, mem: MemInfo | null, draft = 0,
): { tone: "ok" | "warn" | "bad" | "none"; label: string; detail: string } {
  const e = estimateLoad(m, engine, c, s, mem, draft);
  const gb = (n: number) => `${(n / GiB).toFixed(1)} GB`;
  const poly = engine === "polystrata";
  if (e.fit === "unknown" || !mem) return { tone: "none", label: "Can't tell", detail: "Free memory unknown" };
  if (e.fit === "no") {
    const big = contextTooBig(engine, m.size_bytes, m.kv, e.ctx, e.typeK, e.typeV, mem);
    const detail = big?.maxCtx ? `Would fit with ${fmtCtx(big.maxCtx)} context`
      : poly || e.vram > mem.vram_free ? `Needs ${gb(poly ? e.need : e.vram)} of VRAM`
      : `Needs ${gb(e.need)} in all`;
    return { tone: "bad", label: "Won't fit", detail };
  }
  // with no KV figure (attention shape or the profile's context unknown) the context's share is missing
  const about = (n: number) => `${e.kv == null ? "At least" : "About"} ${gb(n)}`;
  if (poly) {
    const want = polyRamWanted(m.size_bytes, e.kv, mem);
    if (want != null && want > mem.ram_free) return { tone: "warn", label: "Partly on disk", detail: `Slower: ${gb(want - mem.ram_free)} short of RAM` };
    if (want) return { tone: "ok", label: "Fits in VRAM + RAM", detail: `${about(want)} in RAM` };
    return { tone: "ok", label: "Fits in VRAM", detail: want == null ? "" : about(m.size_bytes + e.need) };
  }
  if (e.fit === "ram") return { tone: "warn", label: "Partly in RAM", detail: `Slower: ${gb(e.ram)} of ${gb(e.need)}` };
  return { tone: "ok", label: "Fits in VRAM", detail: about(e.need) };
}
