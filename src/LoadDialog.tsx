import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { api, fmtBytes } from "./api";
import type { LoadConfig, MemInfo, ModelEntry, Settings } from "./api";
import { estimateFit, estimateLlama, kvBytes, polyRamWarning } from "./memfit";
import { loadDialogFor } from "./loadDialogState";
import { engine, loadModel, models, saveSettings, settings } from "./state";
import { Modal } from "./ui/Modal";

export { estimateFit, kvBytes } from "./memfit";
export { loadDialogFor, openLoadDialog } from "./loadDialogState";

/** The KV cache type when none is chosen (also the Rust side's DEFAULT_KV) */
export const DEFAULT_KV = "q8_0";
const LLAMA_KV = ["f16", "q8_0", "q5_1", "q5_0", "q4_1", "q4_0", "iq4_nl", "bf16", "f32"];
/** strata-poly --kv formats; which ones a model takes depends on its family */
const POLY_KV: [string, string][] = [
  ["fp16", "full size"],
  ["q8_0", "half size, answers barely change"],
  ["q4_0", "quarter size, answers change more"],
  ["int8", "Gemma 4"],
  ["int8k", "Gemma 4, keys only"],
  ["fp8", "Inkling 2"],
];
const CTX_PRESETS = [4096, 8192, 16384, 32768, 65536, 131072, 262144];
/** -ngl at or above the layer count: everything on the GPU, the output layer too */
const ALL_LAYERS = 999;

/** Drop empty fields so unset options keep following the global settings. */
export function cleanConfig(c: LoadConfig): LoadConfig {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(c)) if (v !== undefined && v !== "" && !(typeof v === "number" && Number.isNaN(v))) out[k] = v;
  return out as LoadConfig;
}

/** A value kept inside [min, max] (whole numbers unless `step` is fractional). */
export function clamp(v: number, min: number, max: number, step = 1): number {
  const r = step < 1 ? v : Math.round(v);
  return Math.min(max, Math.max(min, r));
}

/** The limits a model and this PC put on the load options; 0 where the file or the PC doesn't say. */
export function limitsFor(m: ModelEntry, mem: MemInfo | null) {
  return {
    ctx: m.ctx_train || 262144,
    layers: m.kv?.layers ?? 0,
    experts: m.experts ?? 0,
    expertsUsed: m.experts_used ?? 0,
    threads: mem?.cpu_threads || 0,
    cores: mem?.cpu_cores || 0,
  };
}

const fmtCtx = (n: number) => (n >= 1024 ? `${Math.round(n / 1024)}k` : String(n));

/**
 * One LM Studio-style option: a slider with its limit, a number box (kept inside the limits) and, while unset,
 * the default it falls back to.
 */
function Slider(p: {
  label: string;
  value: number | undefined;
  min: number;
  max: number;
  step?: number;
  /** where the slider sits and what is shown while unset */
  def: number;
  defLabel: string;
  fmt?: (n: number) => string;
  onChange: (v: number | undefined) => void;
  hint?: ComponentChildren;
}) {
  const step = p.step ?? 1;
  const fmt = p.fmt ?? String;
  const unset = p.value === undefined;
  const v = unset ? p.def : p.value!;
  const [text, setText] = useState<string | null>(null);
  const disabled = p.max <= p.min;
  return (
    <div class={`ld-opt ${unset ? "unset" : ""}`}>
      <div class="ld-opt-head">
        <span class="ld-label">{p.label}</span>
        <span class="grow" />
        {unset ? <span class="hint">{p.defLabel}</span> : (
          <button class="chip-btn" title="Back to the default" onClick={() => p.onChange(undefined)}>default</button>
        )}
        <input
          class="ld-num" type="number" min={p.min} max={p.max} step={step} aria-label={p.label} disabled={disabled}
          value={text ?? (unset ? "" : String(v))} placeholder={unset ? fmt(p.def) : ""}
          onInput={(e) => setText((e.target as HTMLInputElement).value)}
          onBlur={() => {
            if (text !== null) {
              const n = Number(text);
              p.onChange(text.trim() === "" || Number.isNaN(n) ? undefined : clamp(n, p.min, p.max, step));
            }
            setText(null);
          }}
          onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
        />
        <span class="ld-max hint" title="The most this model / PC allows">/ {fmt(p.max)}</span>
      </div>
      <input type="range" min={p.min} max={p.max} step={step} value={v} disabled={disabled} aria-label={`${p.label} slider`}
        onInput={(e) => p.onChange(Number((e.target as HTMLInputElement).value))} />
      {p.hint && <div class="hint small">{p.hint}</div>}
    </div>
  );
}

function Toggle({ label, checked, onChange, hint }: { label: string; checked: boolean; onChange: (v: boolean) => void; hint?: string }) {
  return (
    <label class="toggle ld-toggle" title={hint}>
      <input type="checkbox" checked={checked} onChange={(e) => onChange((e.target as HTMLInputElement).checked)} />
      <span>{label}{hint && <span class="hint small"> · {hint}</span>}</span>
    </label>
  );
}

function Section({ title, children, open = true }: { title: string; children: ComponentChildren; open?: boolean }) {
  return (
    <details class="ld-section" open={open}>
      <summary>{title}</summary>
      <div class="ld-section-body">{children}</div>
    </details>
  );
}

export function LoadDialogHost() {
  const m = loadDialogFor.value;
  return m ? <LoadDialog m={m} onClose={() => (loadDialogFor.value = null)} /> : null;
}

function LoadDialog({ m, onClose }: { m: ModelEntry; onClose: () => void }) {
  const s = settings.value as Settings;
  const saved = s.model_configs?.[m.id];
  const [c, setC] = useState<LoadConfig>({ ...(saved ?? {}) });
  const [remember, setRemember] = useState(true);
  const [mem, setMem] = useState<MemInfo | null>(null);
  useEffect(() => void api.memInfo().then(setMem).catch(() => setMem(null)), []);
  const set = <K extends keyof LoadConfig>(k: K, v: LoadConfig[K]) => setC((old) => ({ ...old, [k]: v }));

  const poly = m.engine === "polystrata";
  const lim = limitsFor(m, mem);
  const ctx = c.ctx ?? (poly ? 0 : s.ctx);
  const fa = c.flash_attn ?? s.flash_attn;
  // unchosen = 8-bit (the profile's own --kv for PolyStrata, else its family's 8-bit format); V stays f16 without flash attention
  const typeK = poly ? c.kv || "q8_0" : c.cache_type_k || s.cache_type_k || DEFAULT_KV;
  const typeV = poly ? c.kv || "q8_0" : c.cache_type_v || s.cache_type_v || (fa === "off" ? "f16" : DEFAULT_KV);
  // llama.cpp splits one context between parallel slots, so the KV size depends on the context only
  const kv = ctx ? kvBytes(m.kv, ctx, typeK, typeV) : null;
  const quantV = !poly && typeV !== "f16" && typeV !== "bf16" && typeV !== "f32";

  // GPU layers: unset = the global setting; -1 = automatic (fit); ≥ layers = all
  const gl = c.gpu_layers ?? s.gpu_layers;
  const autoLayers = gl < 0;
  const glShown = lim.layers ? Math.min(gl, lim.layers) : gl;
  const drafts = models.value.filter((x) => x.engine === "llama" && x.id !== m.id && x.size_bytes < m.size_bytes)
    .sort((a, b) => Number(b.arch === m.arch) - Number(a.arch === m.arch) || a.size_bytes - b.size_bytes);
  const draft = drafts.find((x) => x.id === c.draft_model);

  const est = poly
    ? { ...estimateFit(m.engine, m.size_bytes, kv, mem), vram: 0, ram: 0 }
    : (() => {
        const e = estimateLlama({
          weights: m.size_bytes, layers: lim.layers, gpuLayers: autoLayers ? null : gl, cpuMoe: c.cpu_moe ?? 0, moe: m.moe,
          kv, kvOffload: c.kv_offload ?? true, draft: draft?.size_bytes ?? 0,
        }, mem);
        return { ...e, need: e.vram + e.ram };
      })();
  const fit = est.fit;
  const ramWarn = poly ? polyRamWarning(m.size_bytes, kv, mem) : null;

  const load = async () => {
    const cfg = cleanConfig(c);
    if (remember) {
      await saveSettings({ model_configs: { ...s.model_configs, [m.id]: cfg } });
    } else if (saved) {
      const { [m.id]: _gone, ...rest } = s.model_configs;
      await saveSettings({ model_configs: rest });
    }
    onClose();
    await loadModel(m.id, m.engine, cfg);
  };

  const verdict =
    fit === "vram" ? (poly ? "KV cache fits in VRAM" : "Fits in VRAM") :
    fit === "ram" ? "Fits, part of it in system RAM (slower)" :
    fit === "no" ? (poly ? "KV cache won't fit in free VRAM" : est.vram > (mem?.vram_free ?? 0) ? "Too much for the free VRAM: lower GPU offload or context" : "Won't fit in free RAM") :
    "Free memory unknown";

  // loading stops the running model first, so its memory is counted as free; say so, since Task Manager shows less
  const held = (mem?.engine_vram ?? 0) + (mem?.engine_ram ?? 0);
  const running = engine.value.model_name;
  const heldNote = held >= 2 ** 28
    ? `Free memory includes ${fmtBytes(held)} held by ${running ? running : "the loaded model"}, which is unloaded first${running && engine.value.model_id === m.id ? " (this model, loaded again)" : ""}.`
    : null;

  const threadsHint =lim.cores ? `This PC: ${lim.cores} cores, ${lim.threads} threads. The core count is usually fastest.` : undefined;
  // strata-poly's own default: 70% of the usable threads
  const polyThreads = Math.max(1, Math.round((lim.threads || 8) * 0.7));

  return (
    <Modal
      title={`Load ${m.name}`}
      onClose={onClose}
      wide
      footer={
        <>
          <label class="toggle grow">
            <input type="checkbox" checked={remember} onChange={(e) => setRemember((e.target as HTMLInputElement).checked)} />
            Remember for this model
          </label>
          <button onClick={() => setC({})} title="Use the global settings">Reset</button>
          <button onClick={onClose}>Cancel</button>
          <button class="primary" data-autofocus onClick={() => void load()}>Load</button>
        </>
      }
    >
      <div class="settings-form load-form">
        <div class="hint">
          {m.arch} · {m.quant} · {fmtBytes(m.size_bytes)}
          {lim.layers ? ` · ${lim.layers} layers` : ""}
          {m.moe && lim.experts ? ` · MoE ${lim.experts} experts, ${lim.expertsUsed || "?"} per token` : ""}
          {" · "}{poly ? "PolyStrata" : "llama.cpp"}. Unset options use the {poly ? "profile's" : "global"} setting.
        </div>

        <div class={`mem-est fit-${fit}`} role="status">
          <div class="mem-verdict">{verdict}</div>
          <div class="mem-rows">
            {!poly && <span>GPU ≈ {fmtBytes(est.vram)}{mem?.vram_total ? ` of ${fmtBytes(mem.vram_free)} free` : ""}</span>}
            {!poly && <span>RAM ≈ {fmtBytes(est.ram)}{mem?.ram_total ? ` of ${fmtBytes(mem.ram_free)} free` : ""}</span>}
            {poly && <span>VRAM needs ≈ {fmtBytes(est.need)}{mem?.vram_total ? ` of ${fmtBytes(mem.vram_free)} free` : ""}</span>}
            <span>KV cache {kv == null ? "unknown" : fmtBytes(kv)}{ctx ? ` (${typeK}${typeK !== typeV ? `/${typeV}` : ""})` : ""}</span>
            {mem?.gpu && <span class="hint">{mem.gpu}</span>}
          </div>
          {heldNote && <div class="hint small">{heldNote}</div>}
          {poly && ramWarn && <div class="hint warn-text">{ramWarn}</div>}
        </div>

        <Section title="Context">
          <Slider label="Context length" value={c.ctx} min={512} max={lim.ctx} step={512} def={poly ? Math.min(32768, lim.ctx) : Math.min(s.ctx, lim.ctx)}
            defLabel={poly ? "profile's" : `global (${fmtCtx(s.ctx)})`} fmt={fmtCtx} onChange={(v) => set("ctx", v)}
            hint={<>The model was trained for up to {fmtCtx(lim.ctx)} tokens. More context needs more memory for the KV cache.</>} />
          <div class="chiplist">
            {CTX_PRESETS.filter((p) => p <= lim.ctx).map((p) => (
              <button key={p} class={`chip ${ctx === p ? "on" : ""}`} onClick={() => set("ctx", p)}>{fmtCtx(p)}</button>
            ))}
          </div>
        </Section>

        {poly ? (
          <>
          <Section title="PolyStrata">
            <label>KV cache type
              <select value={c.kv ?? ""} onChange={(e) => set("kv", (e.target as HTMLSelectElement).value || undefined)}>
                <option value="">Profile's (8-bit when it sets none)</option>
                {POLY_KV.map(([t, what]) => <option key={t} value={t}>{t} · {what}</option>)}
              </select>
            </label>
            <Slider label="CPU threads" value={c.threads} min={1} max={lim.threads || 64} def={polyThreads} defLabel="auto (70%)" onChange={(v) => set("threads", v)}
              hint={<>For the experts that are not on the GPU. {threadsHint}</>} />
            <Slider label="Tail skip" value={c.tail_skip} min={0} max={Math.max(1, (lim.expertsUsed || 8) - 1)} def={0} defLabel="profile's"
              onChange={(v) => set("tail_skip", v)}
              hint={`Of the ${lim.expertsUsed || 8} experts each word uses, an expert that is not on the GPU and ranks after place N is left out: faster, answers change a little. 0 = never. PolyStrata's setup uses 6 for Qwen3.6.`} />
            <Toggle label="AMD: split attention values" hint="STRATA_HIP_VALUE_SPLIT, faster at long context" checked={!!c.hip_value_split} onChange={(v) => set("hip_value_split", v || undefined)} />
            <Toggle label="Claim VRAM once at load" hint="--vram-pool: more experts stay on the GPU; other apps get less VRAM" checked={!!c.vram_pool} onChange={(v) => set("vram_pool", v || undefined)} />
            <label>Guess ahead
              <select value={c.poly_drafting ?? (c.poly_draft === false ? "off" : "")}
                onChange={(e) => setC((old) => ({ ...old, poly_draft: undefined, poly_drafting: (e.target as HTMLSelectElement).value || undefined }))}>
                <option value="">Profile's (Auto unless it says otherwise)</option>
                <option value="auto">Auto: DFlash2 where the model has it, else MTP</option>
                <option value="mtp">MTP: the model's own draft layer</option>
                <option value="dflash2">DFlash2: Qwen3.8-Flash-Next, Gyro and Unsloth models</option>
                <option value="off">Off</option>
              </select>
              <span class="hint small">The model writes several words per step when its guesses are right: usually faster, same answers. A drafter that is not on this PC is skipped and the log says why.</span>
            </label>
          </Section>
          <Section title="PolyStrata: memory and speed" open={false}>
            <Slider label="Prompt batch" value={c.prompt_batch} min={128} max={4096} step={128} def={1024} defLabel="1024 (default)" onChange={(v) => set("prompt_batch", v)}
              hint="Prompt tokens read at a time. Larger reads long prompts faster and takes about 1.4 MiB of VRAM per token." />
            <Slider label="Expert swaps" value={c.expert_swaps} min={0} max={256} step={8} def={64} defLabel="64 (default)" onChange={(v) => set("expert_swaps", v)}
              hint="Experts that may move into VRAM while it writes, replacing ones used less. 0 = the GPU keeps the experts it loaded." />
            <Slider label="RAM for experts (GiB)" value={c.ram_experts_mib === undefined ? undefined : Math.round(c.ram_experts_mib / 1024)} min={1}
              max={Math.max(2, Math.floor((mem?.ram_total ?? 0) / 2 ** 30) || 64)} def={Math.max(1, Math.floor(m.size_bytes / 2 ** 30))} defLabel="auto"
              onChange={(v) => set("ram_experts_mib", v === undefined ? undefined : v * 1024)}
              hint="RAM held for the experts that are not on the GPU. Less leaves more for other programs, but those experts are read from disk again. Auto: all of them when they fit in free RAM." />
            <Toggle label="Lock experts in RAM" hint="--lock-experts: steadier speed; Windows can't give that RAM to other programs" checked={!!c.lock_experts} onChange={(v) => set("lock_experts", v || undefined)} />
            <label>Extra PolyStrata arguments
              <input class="code-edit-sm" placeholder="e.g. --kv-whole --cache-bias 0.5" value={c.poly_extra_args ?? ""}
                onInput={(e) => set("poly_extra_args", (e.target as HTMLInputElement).value || undefined)} />
            </label>
            <div class="hint small">Any strata-poly option; each one replaces the same option in the profile. The full list is in its <code>--help</code>.</div>
          </Section>
          </>
        ) : (
          <>
            <Section title="GPU and CPU">
              <Toggle label="GPU offload: automatic" hint="llama.cpp puts as many layers on the GPU as free VRAM holds" checked={autoLayers}
                onChange={(v) => set("gpu_layers", v ? -1 : lim.layers ? ALL_LAYERS : 99)} />
              {!autoLayers && (
                <Slider label="GPU offload (layers)" value={lim.layers && gl >= lim.layers ? lim.layers : gl} min={0} max={lim.layers || 200} def={glShown}
                  defLabel="" onChange={(v) => set("gpu_layers", v === undefined ? undefined : lim.layers && v >= lim.layers ? ALL_LAYERS : v)}
                  hint={lim.layers ? `${Math.min(glShown, lim.layers)} of ${lim.layers} layers on the GPU, the rest on the CPU.` : "The file doesn't say how many layers it has."} />
              )}
              <Slider label="CPU threads" value={c.threads} min={1} max={lim.threads || 64} def={lim.cores || 8} defLabel="auto" onChange={(v) => set("threads", v)} hint={threadsHint} />
              {m.moe && lim.layers > 0 && (
                <Slider label="Expert weights on the CPU (layers)" value={c.cpu_moe} min={0} max={lim.layers} def={0} defLabel="none"
                  fmt={(n) => String(n)} onChange={(v) => set("cpu_moe", v || undefined)}
                  hint={(c.cpu_moe ?? 0) > 0 && (c.mmap ?? true)
                    ? "Keeps the MoE experts of this many layers in RAM while attention stays on the GPU. llama.cpp loads faster this way with mmap off (More options → Try mmap())."
                    : "Keeps the MoE experts of this many layers in RAM while attention stays on the GPU: big models fit with little VRAM. All layers = --cpu-moe."} />
              )}
              {m.moe && lim.experts > 1 && (
                <Slider label="Experts per token" value={c.experts_used} min={1} max={lim.experts} def={lim.expertsUsed || 1}
                  defLabel={`model's (${lim.expertsUsed || "?"})`} onChange={(v) => set("experts_used", v)}
                  hint="Fewer is faster but lowers quality; the model was trained with its own number." />
              )}
            </Section>

            <Section title="KV cache and attention">
              <div class="grid2">
                <label>Flash attention
                  <select value={c.flash_attn ?? ""} onChange={(e) => set("flash_attn", ((e.target as HTMLSelectElement).value || undefined) as LoadConfig["flash_attn"])}>
                    <option value="">Global ({s.flash_attn})</option>
                    <option value="auto">auto</option>
                    <option value="on">on</option>
                    <option value="off">off</option>
                  </select>
                </label>
                <span />
                <label>K cache type
                  <select value={c.cache_type_k ?? ""} onChange={(e) => set("cache_type_k", (e.target as HTMLSelectElement).value || undefined)}>
                    <option value="">Global ({s.cache_type_k || DEFAULT_KV})</option>
                    {LLAMA_KV.map((t) => <option key={t} value={t}>{t}</option>)}
                  </select>
                </label>
                <label>V cache type
                  <select value={c.cache_type_v ?? ""} onChange={(e) => set("cache_type_v", (e.target as HTMLSelectElement).value || undefined)}>
                    <option value="">Global ({s.cache_type_v || (fa === "off" ? "f16" : DEFAULT_KV)})</option>
                    {LLAMA_KV.map((t) => <option key={t} value={t}>{t}</option>)}
                  </select>
                </label>
              </div>
              {quantV && fa === "off" && <div class="hint warn-text">A quantized V cache needs flash attention on.</div>}
              <Toggle label="Offload KV cache to GPU memory" hint="off: the cache stays in RAM (slower, frees VRAM)" checked={c.kv_offload ?? true} onChange={(v) => set("kv_offload", v ? undefined : false)} />
            </Section>

            <Section title="More options" open={false}>
              <Slider label="Evaluation batch size" value={c.batch} min={32} max={Math.max(64, Math.min(8192, ctx || 8192))} step={32} def={2048} defLabel="2048 (default)"
                onChange={(v) => set("batch", v)} hint="Prompt tokens processed per step. Larger prefills faster and uses more memory." />
              <Slider label="Physical batch size" value={c.ubatch} min={32} max={c.batch ?? 2048} step={32} def={Math.min(512, c.batch ?? 2048)} defLabel="512 (default)"
                onChange={(v) => set("ubatch", v)} hint="At most the evaluation batch size." />
              <Slider label="Max concurrent predictions" value={c.parallel} min={1} max={16} def={s.parallel || 1} defLabel={`global (${s.parallel || "auto"})`}
                onChange={(v) => set("parallel", v)} hint={ctx && (c.parallel ?? 1) > 1 && !c.kv_unified ? `Each request gets ${fmtCtx(Math.floor(ctx / (c.parallel ?? 1)))} of the context.` : "Requests served at the same time."} />
              <Toggle label="Unified KV cache" hint="parallel requests share the whole context" checked={!!c.kv_unified} onChange={(v) => set("kv_unified", v || undefined)} />
              <Toggle label="Keep model in memory (mlock)" hint="Windows won't page it out" checked={!!c.mlock} onChange={(v) => set("mlock", v || undefined)} />
              <Toggle label="Try mmap()" hint="off: read the whole file into RAM at load" checked={c.mmap ?? true} onChange={(v) => set("mmap", v ? undefined : false)} />
              <div class="grid2">
                <label>RoPE frequency base
                  <input type="number" min={0} step="any" placeholder="model's" value={c.rope_freq_base ?? ""}
                    onInput={(e) => { const v = (e.target as HTMLInputElement).value; set("rope_freq_base", v === "" ? undefined : Math.max(0, Number(v))); }} />
                </label>
                <label>RoPE frequency scale
                  <input type="number" min={0} max={1} step="any" placeholder="model's" value={c.rope_freq_scale ?? ""}
                    onInput={(e) => { const v = (e.target as HTMLInputElement).value; set("rope_freq_scale", v === "" ? undefined : clamp(Number(v), 0, 1, 0.01)); }} />
                </label>
              </div>
            </Section>

            <Section title="Speculative decoding" open={!!c.draft_model}>
              <label>Draft model
                <select value={c.draft_model ?? ""} onChange={(e) => set("draft_model", (e.target as HTMLSelectElement).value || undefined)}>
                  <option value="">None</option>
                  {drafts.map((d) => <option key={d.id} value={d.id}>{d.name} · {d.quant} · {fmtBytes(d.size_bytes)}{d.arch === m.arch ? "" : ` · ${d.arch}`}</option>)}
                </select>
              </label>
              <div class="hint small">A smaller model with the same tokenizer (usually the same family) guesses tokens that this one checks: faster output, same quality.{drafts.length ? "" : " No smaller model found in your model folders."}</div>
              {c.draft_model && (
                <Slider label="Tokens per draft" value={c.draft_max} min={1} max={32} def={16} defLabel="16 (default)" onChange={(v) => set("draft_max", v)} />
              )}
            </Section>

            <label>Extra llama-server arguments
              <input class="code-edit-sm" placeholder={s.llama_extra_args || "e.g. -ot exps=CPU"} value={c.extra_args ?? ""} onInput={(e) => set("extra_args", (e.target as HTMLInputElement).value || undefined)} />
            </label>
          </>
        )}
        {m.mmproj && (
          <Toggle label="Vision" hint="load the image projector" checked={c.vision ?? true} onChange={(v) => set("vision", v ? undefined : false)} />
        )}
      </div>
    </Modal>
  );
}
