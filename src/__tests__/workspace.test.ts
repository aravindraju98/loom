import { afterEach, describe, expect, it } from "vitest";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { Settings } from "../api";
import { glassTint, resolveTheme, settings, watchTheme } from "../state";
import { active, dirty, files, openWorkspace, pushRecent, tabs } from "../workbench/state";
import { clamp, cleanConfig, estimateFit, kvBytes, limitsFor } from "../LoadDialog";
import { estimateLlama } from "../memfit";

afterEach(() => clearMocks());

describe("theme", () => {
  it("resolves the setting to a palette", () => {
    expect(resolveTheme("classic", false)).toBe("classic");
    expect(resolveTheme("light", false)).toBe("light");
    expect(resolveTheme("hearth", false)).toBe("hearth");
    expect(resolveTheme("paper", true)).toBe("paper");
    expect(resolveTheme("system-soft-cool", false)).toBe("dusk");
    expect(resolveTheme("system-soft-cool", true)).toBe("mist");
    expect(resolveTheme("system-soft-warm", false)).toBe("hearth");
    expect(resolveTheme("system-soft-warm", true)).toBe("paper");
    expect(resolveTheme("nonsense", true)).toBe("graphite");
    expect(resolveTheme("system", true)).toBe("light");
    expect(resolveTheme("system", false)).toBe("graphite");
    expect(resolveTheme(undefined, true)).toBe("graphite");
    expect(resolveTheme("neon", false)).toBe("graphite");
    expect(resolveTheme("glass", true)).toBe("glass");
  });

  it("follows the setting live", () => {
    const el = document.createElement("div");
    const stop = watchTheme(el);
    settings.value = { theme: "classic" } as Settings;
    expect(el.dataset.theme).toBe("classic");
    settings.value = { theme: "light" } as Settings;
    expect(el.dataset.theme).toBe("light");
    stop();
  });

  it("asks Windows for the blur effect only for Dark glass, and says whether it took", async () => {
    const calls: boolean[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "window_glass") {
        calls.push((args as { on: boolean }).on);
        // the tint is always the page's: Windows is never asked to tint (Windows 11 ignores it)
        if ((args as { on: boolean }).on) expect((args as { ownTint?: boolean }).ownTint).toBe(false);
        return (args as { on: boolean }).on ? "system" : "none";
      }
    });
    const el = document.createElement("div");
    const stop = watchTheme(el);
    settings.value = { theme: "glass" } as Settings;
    await new Promise((r) => setTimeout(r, 20));
    expect(calls).toEqual([true]);
    expect(el.dataset.osGlass).toBe("on");
    expect(el.dataset.glassTint).toBe("system");
    // a new tint colour is sent again; the same settings are not
    settings.value = { theme: "glass", glass_color: "#203040" } as Settings;
    await new Promise((r) => setTimeout(r, 20));
    expect(calls).toEqual([true, true]);
    expect(el.style.getPropertyValue("--glass-rgb")).toBe("32, 48, 64");
    settings.value = { theme: "glass", glass_color: "#203040" } as Settings;
    await new Promise((r) => setTimeout(r, 20));
    expect(calls).toEqual([true, true]);
    settings.value = { theme: "graphite" } as Settings;
    await new Promise((r) => setTimeout(r, 20));
    expect(calls).toEqual([true, true, false]);
    expect(el.dataset.osGlass).toBeUndefined();
    stop();
  });
});

describe("glass tint", () => {
  it("turns the percent setting into an opacity, kept between 0 and 0.9", () => {
    expect(glassTint(undefined)).toBe(0.55);
    expect(glassTint(0)).toBe(0);
    expect(glassTint(70)).toBe(0.7);
    expect(glassTint(250)).toBe(0.9);
    expect(glassTint(-5)).toBe(0);
    expect(glassTint(Number.NaN)).toBe(0.55);
  });
});

describe("workspace switching", () => {
  it("keeps recent folders unique, newest first, at most 8", () => {
    expect(pushRecent(["D:\\a", "D:\\B\\", "D:\\c"], "d:\\b")).toEqual(["d:\\b", "D:\\a", "D:\\c"]);
    const many = Array.from({ length: 10 }, (_, i) => `D:\\p${i}`);
    expect(pushRecent(many, "D:\\new")).toHaveLength(8);
  });

  it("saves the folder and closes the old folder's tabs", async () => {
    const saved: Partial<Settings>[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "settings_patch") {
        const patch = (args as { patch: Partial<Settings> }).patch;
        saved.push(patch);
        return { ...settings.value, ...patch };
      }
      return null;
    });
    settings.value = { workspace: "D:\\old", recent_workspaces: ["D:\\old"] } as Settings;
    tabs.value = [{ path: "D:\\old\\a.ts", preview: false }];
    active.value = "D:\\old\\a.ts";
    files.value = { "D:\\old\\a.ts": { saved: "", version: "1", readonly: false, crlf: false, encoding: "utf-8", rev: 1 } };
    dirty.value = new Set();

    expect(await openWorkspace("D:\\old\\")).toBe(false); // same folder: nothing to do
    expect(await openWorkspace("D:\\new")).toBe(true);
    expect(saved).toEqual([{ workspace: "D:\\new", recent_workspaces: ["D:\\new", "D:\\old"] }]);
    expect(settings.value?.workspace).toBe("D:\\new");
    expect(tabs.value).toEqual([]);
    expect(active.value).toBeNull();
    expect(files.value).toEqual({});
  });
});

describe("load dialog estimate", () => {
  const llama8b = { layers: 32, heads: 32, kv_heads: 8, embd: 4096, key_len: 0, value_len: 0, full_attn_every: 0 };
  const GiB = 2 ** 30;

  it("sizes the KV cache from the GGUF shape and cache type", () => {
    expect(kvBytes(llama8b, 8192, "f16", "f16")).toBe(1 * GiB); // 128 KiB per token
    expect(kvBytes(llama8b, 8192, "q8_0", "q8_0")).toBeCloseTo(GiB * (34 / 32) / 2);
    // Qwen3.6 MoE: a KV cache on 10 of its 41 layers
    const qwen36 = { layers: 41, heads: 16, kv_heads: 2, embd: 2048, key_len: 256, value_len: 256, full_attn_every: 4 };
    expect(kvBytes(qwen36, 1, "f16", "f16")).toBe(20480);
    expect(kvBytes(undefined, 8192, "f16", "f16")).toBeNull();
  });

  it("grows only the full-attention part with the context (sliding windows, looped layers)", () => {
    // Inkling 2 Mini as read from its GGUF: 8 full-attention runs, 40 runs with a 1024-token window
    const inkling = { layers: 24, heads: 24, kv_heads: 8, embd: 2304, key_len: 128, value_len: 128, full_attn_every: 0, full_apps: 8, swa_apps: 40, swa_window: 1024 };
    const per = 8 * 256 * 2; // one run, one token, f16
    expect(kvBytes(inkling, 512, "f16", "f16")).toBe(per * 48 * 512);
    expect(kvBytes(inkling, 32768, "f16", "f16")).toBe(per * (8 * 32768 + 40 * 1024));
    // the slider moves the estimate
    expect(kvBytes(inkling, 65536, "q8_0", "q8_0")!).toBeGreaterThan(kvBytes(inkling, 32768, "q8_0", "q8_0")!);
  });

  it("says where a model will run", () => {
    const mem = { gpu: "x", vram_total: 16 * GiB, vram_free: 15 * GiB, ram_total: 32 * GiB, ram_free: 12 * GiB, cpu_cores: 8, cpu_threads: 16 };
    expect(estimateFit("llama", 5 * GiB, 1 * GiB, mem).fit).toBe("vram");
    expect(estimateFit("llama", 20 * GiB, 1 * GiB, mem).fit).toBe("ram");
    expect(estimateFit("llama", 40 * GiB, 1 * GiB, mem).fit).toBe("no");
    expect(estimateFit("polystrata", 40 * GiB, 1 * GiB, mem).fit).toBe("vram"); // experts stream from RAM
    expect(estimateFit("llama", 5 * GiB, 1 * GiB, null).fit).toBe("unknown");
  });

  it("takes the limits from the model file and this PC", () => {
    const m = { id: "x", name: "x", arch: "qwen3moe", quant: "Q4", size_bytes: 1, ctx_train: 262144, moe: true, parts: [], mmproj: null,
      engine: "llama" as const, auto_engine: "llama" as const, profile: null, kv: { ...llama8b, layers: 48 }, experts: 128, experts_used: 8 };
    const mem = { gpu: "x", vram_total: 16 * GiB, vram_free: 15 * GiB, ram_total: 32 * GiB, ram_free: 12 * GiB, cpu_cores: 6, cpu_threads: 12 };
    expect(limitsFor(m, mem)).toEqual({ ctx: 262144, layers: 48, experts: 128, expertsUsed: 8, threads: 12, cores: 6 });
    expect(clamp(999, 0, 48)).toBe(48);
    expect(clamp(-3, 1, 12)).toBe(1);
    expect(clamp(7.6, 1, 12)).toBe(8);
  });

  it("splits a llama.cpp load between GPU and RAM by layers", () => {
    const mem = { gpu: "x", vram_total: 16 * GiB, vram_free: 15 * GiB, ram_total: 32 * GiB, ram_free: 20 * GiB, cpu_cores: 8, cpu_threads: 16 };
    const base = { weights: 20 * GiB, layers: 40, cpuMoe: 0, moe: true, kv: 2 * GiB, kvOffload: true, draft: 0 };
    const all = estimateLlama({ ...base, gpuLayers: 40 }, mem);
    expect(all.fit).toBe("no"); // 21 GB of weights > 15 GB free
    const half = estimateLlama({ ...base, gpuLayers: 20 }, mem);
    expect(half.vram).toBeCloseTo(10.5 * GiB + GiB + 600 * 2 ** 20, -6);
    expect(half.ram).toBeCloseTo(10.5 * GiB + GiB, -6);
    expect(half.fit).toBe("ram");
    // experts of every layer on the CPU: only ~10% of the weights stay on the GPU
    const cpuMoe = estimateLlama({ ...base, gpuLayers: 40, cpuMoe: 40 }, mem);
    expect(cpuMoe.vram).toBeLessThan(5 * GiB);
    expect(cpuMoe.fit).toBe("ram");
    // KV cache kept in RAM
    expect(estimateLlama({ ...base, gpuLayers: 20, kvOffload: false }, mem).ram).toBeCloseTo(half.ram + GiB, -6);
    // automatic offload fills free VRAM first
    expect(estimateLlama({ ...base, gpuLayers: null }, mem).vram).toBe(15 * GiB);
  });

  it("drops unset options so they follow the global settings", () => {
    expect(cleanConfig({ ctx: 8192, kv: "", threads: undefined, vram_pool: false })).toEqual({ ctx: 8192, vram_pool: false });
  });
});

describe("agent mode", () => {
  it("starts in agent mode whatever the auto-approve setting, until you pick one", async () => {
    const st = await import("../state");
    settings.value = { auto_approve: false } as Settings;
    expect(st.agentMode.value).toBe("agent");
    settings.value = { auto_approve: true } as Settings;
    expect(st.agentMode.value).toBe("agent"); // the setting only lets commands run without asking
    st.setAgentMode("ask");
    expect(st.agentMode.value).toBe("ask");
    st.setAgentMode("plan");
    expect(st.agentMode.value).toBe("plan");
    st.setAgentMode("agent");
  });

  it("auto-run follows the setting until you pick one under the message box", async () => {
    const st = await import("../state");
    settings.value = { auto_approve: false } as Settings;
    expect(st.autoRun.value).toBe("allowlist");
    settings.value = { auto_approve: true } as Settings;
    expect(st.autoRun.value).toBe("auto"); // the older switch
    settings.value = { auto_approve: true, run_mode: "ask" } as Settings;
    expect(st.autoRun.value).toBe("ask");
    st.setAutoRun("auto"); // what Build does
    expect(st.autoRun.value).toBe("auto");
  });
});

describe("plan document", () => {
  const planMsg = (state?: "auto" | "step") => ({
    role: "tool" as const, content: "ok", tool_call_id: "c1", name: "submit_plan",
    ui: { ok: true, plan_doc: { title: "Add login", path: "D:/ws/.harness/plans/01-add-login.md", rel: ".harness/plans/01-add-login.md", ...(state ? { state } : {}) } },
  });

  it("is pending until it is approved or the user answers in some other way", async () => {
    const st = await import("../state");
    st.chat.value = { id: "c", title: "t", updated: 0, messages: [{ role: "user", content: "plan a login" }, { role: "assistant", content: "" }, planMsg()] };
    expect(st.pendingPlan.value).toEqual({ callId: "c1", title: "Add login", path: "D:/ws/.harness/plans/01-add-login.md", rel: ".harness/plans/01-add-login.md" });
    // approved: nothing is waiting
    st.chat.value = { ...st.chat.value, messages: [{ role: "user", content: "plan a login" }, planMsg("auto")] };
    expect(st.pendingPlan.value).toBeNull();
    // the user wrote again after the plan: it no longer waits
    st.chat.value = { ...st.chat.value, messages: [{ role: "user", content: "plan" }, planMsg(), { role: "user", content: "also add logout" }] };
    expect(st.pendingPlan.value).toBeNull();
    // no plan at all
    st.chat.value = { ...st.chat.value, messages: [{ role: "user", content: "hi" }, { role: "assistant", content: "hello" }] };
    expect(st.pendingPlan.value).toBeNull();
  });
});
