/**
 * How much a reasoning model thinks before it answers, chosen in the chat's Thinking menu.
 *
 * "auto" leaves the model alone, "off" and "on" are the plain switch (`enable_thinking` in the chat template), and
 * low / medium / high are effort levels. An effort level is sent in every form the engines read: the OpenAI field
 * `reasoning_effort` (remote endpoints, PolyStrata, templates that take it), the same inside `chat_template_kwargs` for
 * templates that read it from there, and, for local engines, a cap on the thinking tokens. Qwen-style templates have no
 * effort setting of their own, so the cap is what makes "low" cost less there. Fields an engine does not know are ignored.
 */
export type Thinking = "auto" | "off" | "on" | "low" | "medium" | "high";

export const THINKING_LEVELS: { id: Thinking; label: string; hint: string }[] = [
  { id: "auto", label: "Model default", hint: "Reasoning models think as they normally do." },
  { id: "off", label: "Don't think", hint: "Answer straight away: fastest, saves context." },
  { id: "low", label: "Low effort", hint: "A short think, capped at about 1,000 tokens. For simple edits and questions." },
  { id: "medium", label: "Medium effort", hint: "A moderate think, capped at about 4,000 tokens. A good default for coding." },
  { id: "high", label: "High effort", hint: "Think as long as the model wants: best on hard problems, slowest." },
  { id: "on", label: "Think (no limit)", hint: "Turn thinking on without an effort level." },
];

/** Most tokens a local engine may spend thinking at each level; high has no cap. */
export const THINKING_BUDGET = { low: 1024, medium: 4096 } as const;

const KEY = "harness.thinking";
const ALL = new Set<string>(THINKING_LEVELS.map((l) => l.id));

export function parseThinking(v: unknown): Thinking {
  return typeof v === "string" && ALL.has(v) ? (v as Thinking) : "auto";
}

export function loadThinking(): Thinking {
  try {
    return parseThinking(localStorage.getItem(KEY));
  } catch {
    return "auto";
  }
}

export function saveThinking(v: Thinking) {
  try {
    localStorage.setItem(KEY, v);
  } catch {
    /* storage unavailable: the choice lasts until the app closes */
  }
}

/** The extra request fields for a choice, for the engine in use ("polystrata", "llama" or "openai" for a remote endpoint). */
export function thinkingExtra(level: Thinking, engine: string): Record<string, unknown> | undefined {
  if (level === "auto") return undefined;
  const remote = engine === "openai";
  if (level === "off" || level === "on") {
    // a remote endpoint is left alone, as before: it has no template switch to flip
    return remote ? undefined : { chat_template_kwargs: { enable_thinking: level === "on" } };
  }
  if (remote) return { reasoning_effort: level };
  const extra: Record<string, unknown> = {
    chat_template_kwargs: { enable_thinking: true, reasoning_effort: level },
    reasoning_effort: level,
  };
  if (level !== "high") {
    // PolyStrata names its own cap; llama.cpp's name is the one PolyStrata also accepts
    extra[engine === "polystrata" ? "reasoning_budget_tokens" : "thinking_budget_tokens"] = THINKING_BUDGET[level];
  }
  return extra;
}
