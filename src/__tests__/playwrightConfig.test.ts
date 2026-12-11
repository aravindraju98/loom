import { describe, expect, it } from "vitest";
import { playwrightState, withPlaywright } from "../playwrightConfig";

const preset = { command: "npx", args: ["-y", "@playwright/mcp@latest", "--headless", "--isolated", "--browser", "msedge"], cwd: "D:/d", lazy: true, idleMinutes: 10, summary: "s", detected: "msedge" };

describe("the Playwright card's config edits", () => {
  it("adds the entry without touching other servers, and drops the detected-browser hint", () => {
    const before = JSON.stringify({ mcpServers: { fs: { command: "npx", args: ["x"] } } });
    const out = JSON.parse(withPlaywright(before, preset));
    expect(out.mcpServers.fs).toEqual({ command: "npx", args: ["x"] });
    expect(out.mcpServers.playwright.lazy).toBe(true);
    expect(out.mcpServers.playwright.detected).toBeUndefined();
  });

  it("reads the options back from the arguments", () => {
    const on = withPlaywright("", preset);
    expect(playwrightState(on)).toEqual({ on: true, headless: true, isolated: true });
    const headed = withPlaywright(on, { ...preset, args: ["-y", "@playwright/mcp@latest"] });
    expect(playwrightState(headed)).toEqual({ on: true, headless: false, isolated: false });
  });

  it("removes the entry and keeps a hand-set idle time across a switch", () => {
    const tuned = JSON.parse(withPlaywright("", preset));
    tuned.mcpServers.playwright.idleMinutes = 3;
    const switched = JSON.parse(withPlaywright(JSON.stringify(tuned), { ...preset, args: ["-y", "@playwright/mcp@latest"] }));
    expect(switched.mcpServers.playwright.idleMinutes).toBe(3);
    const off = withPlaywright(JSON.stringify(tuned), null);
    expect(playwrightState(off).on).toBe(false);
    expect(JSON.parse(off).mcpServers).toEqual({});
  });

  it("treats a disabled or missing entry as off and survives a broken file", () => {
    expect(playwrightState('{"mcpServers":{"playwright":{"command":"npx","disabled":true}}}').on).toBe(false);
    expect(playwrightState("not json").on).toBe(false);
    expect(JSON.parse(withPlaywright("not json", preset)).mcpServers.playwright.command).toBe("npx");
  });
});
