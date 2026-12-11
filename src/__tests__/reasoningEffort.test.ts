import { beforeEach, describe, expect, it, vi } from "vitest";
import { loadThinking, parseThinking, saveThinking, THINKING_BUDGET, THINKING_LEVELS, thinkingExtra } from "../reasoningEffort";

describe("what each thinking choice sends", () => {
  it("leaves the model alone on auto", () => {
    for (const e of ["polystrata", "llama", "openai"]) expect(thinkingExtra("auto", e)).toBeUndefined();
  });

  it("keeps the plain on/off switch as it was: a template flag for local engines, nothing for a remote one", () => {
    expect(thinkingExtra("off", "llama")).toEqual({ chat_template_kwargs: { enable_thinking: false } });
    expect(thinkingExtra("on", "polystrata")).toEqual({ chat_template_kwargs: { enable_thinking: true } });
    expect(thinkingExtra("off", "openai")).toBeUndefined();
    expect(thinkingExtra("on", "openai")).toBeUndefined();
  });

  it("sends an effort level in the OpenAI field and the template, and caps local thinking", () => {
    const poly = thinkingExtra("low", "polystrata")!;
    expect(poly.reasoning_effort).toBe("low");
    expect(poly.chat_template_kwargs).toEqual({ enable_thinking: true, reasoning_effort: "low" });
    expect(poly.reasoning_budget_tokens).toBe(THINKING_BUDGET.low);
    expect(poly.thinking_budget_tokens).toBeUndefined();
    const llama = thinkingExtra("medium", "llama")!;
    expect(llama.thinking_budget_tokens).toBe(THINKING_BUDGET.medium);
    expect(llama.reasoning_budget_tokens).toBeUndefined();
  });

  it("caps nothing at high, and sends a remote endpoint only the OpenAI field", () => {
    const high = thinkingExtra("high", "polystrata")!;
    expect(high.reasoning_effort).toBe("high");
    expect(Object.keys(high).some((k) => k.endsWith("budget_tokens"))).toBe(false);
    expect(thinkingExtra("medium", "openai")).toEqual({ reasoning_effort: "medium" });
  });

  it("is capped lower for lower effort", () => {
    expect(THINKING_BUDGET.low).toBeLessThan(THINKING_BUDGET.medium);
  });
});

describe("the remembered choice", () => {
  beforeEach(() => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v) });
  });

  it("is stored, read back, and falls back to auto for anything unknown", () => {
    expect(loadThinking()).toBe("auto");
    saveThinking("medium");
    expect(loadThinking()).toBe("medium");
    expect(parseThinking("sideways")).toBe("auto");
    expect(parseThinking(undefined)).toBe("auto");
  });

  it("lists every level once, auto first", () => {
    const ids = THINKING_LEVELS.map((l) => l.id);
    expect(ids[0]).toBe("auto");
    expect(new Set(ids).size).toBe(ids.length);
    for (const id of ids) expect(parseThinking(id)).toBe(id);
  });
});
