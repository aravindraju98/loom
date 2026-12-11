/** The Playwright browser entry of mcp.json, read and written by the Settings → MCP card. Other servers are left as they are. */
export const PLAYWRIGHT = "playwright";

type Entry = Record<string, unknown>;
type Config = { mcpServers: Record<string, Entry> } & Record<string, unknown>;

function parse(text: string): Config | null {
  try {
    const v = JSON.parse(text.replace(/^\uFEFF/, "")) as Config;
    return v && typeof v.mcpServers === "object" && v.mcpServers !== null ? v : null;
  } catch {
    return null;
  }
}

export interface PlaywrightState {
  on: boolean;
  headless: boolean;
  isolated: boolean;
}

/** Is the entry there and switched on, and which options its arguments carry. */
export function playwrightState(text: string): PlaywrightState {
  const e = parse(text)?.mcpServers[PLAYWRIGHT];
  if (!e) return { on: false, headless: true, isolated: true };
  const args = Array.isArray(e.args) ? (e.args as unknown[]).map(String) : [];
  return { on: e.disabled !== true, headless: args.includes("--headless"), isolated: args.includes("--isolated") };
}

/** The config with the entry set (the preset's fields win, a hand-added field such as idleMinutes stays) or removed (null). */
export function withPlaywright(text: string, preset: Entry | null): string {
  const cfg = parse(text) ?? { mcpServers: {} };
  const rest = { ...cfg.mcpServers };
  if (preset === null) {
    delete rest[PLAYWRIGHT];
  } else {
    const { detected: _detected, ...entry } = preset;
    const old = rest[PLAYWRIGHT] ?? {};
    // the options are the preset's; a hand-set idle time and other fields survive a switch of headless or isolated
    const merged: Entry = { ...old, ...entry };
    delete merged.disabled;
    if (typeof old.idleMinutes === "number") merged.idleMinutes = old.idleMinutes;
    rest[PLAYWRIGHT] = merged;
  }
  return JSON.stringify({ ...cfg, mcpServers: rest }, null, 2) + "\n";
}
