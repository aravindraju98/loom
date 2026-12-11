import { describe, expect, it } from "vitest";
import { ensureLens, lensSvg } from "../liquidLens";
import { LIQUID_TINT_COLOR, customFor, glassOf, resolveTheme } from "../state";

describe("liquid glass", () => {
  it("is a theme of its own", () => {
    expect(resolveTheme("liquid", false)).toBe("liquid");
  });

  it("builds a lens filter that moves pixels by a map ramping at the edges", () => {
    const svg = lensSvg(30, 10);
    expect(svg).toContain('id="liquid-lens"');
    expect(svg).toContain('scale="30"');
    expect(svg).toContain('xChannelSelector="R" yChannelSelector="G"');
    // the map: mid-grey (no move) between 10% and 90%, full at the edges
    const map = decodeURIComponent(svg.split('href="data:image/svg+xml,')[1].split('"')[0]);
    expect(map).toContain('offset="0.1" stop-color="rgb(128,0,0)"');
    expect(map).toContain('offset="0" stop-color="rgb(255,0,0)"');
  });

  it("has its own clear tint, apart from Frosted glass's", () => {
    const s = { glass_tint: 90, glass_color: "#000000", glass_own_tint: false, liquid_tint: 25 };
    expect(glassOf("liquid", s)).toEqual({ ownTint: false, color: LIQUID_TINT_COLOR, strength: 25 });
    expect(glassOf("glass", s)).toEqual({ ownTint: false, color: "#000000", strength: 90 });
    expect(glassOf("liquid", {}).strength).toBe(30);
  });

  it("leaves out background colours in glass themes only", () => {
    const mine = { bg: "#000000", surface: "#111111", accent: "#ff0000", radius: "0.5" };
    expect(customFor("liquid", mine)).toEqual({ accent: "#ff0000", radius: "0.5" });
    expect(customFor("glass", mine)).toEqual({ accent: "#ff0000", radius: "0.5" });
    expect(customFor("graphite", mine)).toEqual(mine);
  });

  it("adds the filter to the page once", () => {
    ensureLens();
    ensureLens();
    expect(document.querySelectorAll("#liquid-lens").length).toBe(1);
  });
});
