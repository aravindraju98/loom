import { describe, expect, it } from "vitest";
import { customVars, parseCustom, toHex, zoomOf } from "../themeCustom";

describe("custom themes", () => {
  it("turns your colours into CSS variables, and tints follow them", () => {
    const v = customVars({ bg: "#101010", accent: "#ff8800", ok: "#00aa00", nope: "#123456", text: "red" });
    expect(v["--bg"]).toBe("#101010");
    expect(v["--accent"]).toBe("#ff8800");
    expect(v["--accent-soft"]).toContain("#ff8800");
    expect(v["--btn-primary"]).toBe("#ff8800");
    expect(v["--ok-soft"]).toContain("#00aa00");
    expect(v["--diff-add"]).toContain("#00aa00");
    // unknown tokens and non-hex values are ignored
    expect(v["--nope"]).toBeUndefined();
    expect(v["--text"]).toBeUndefined();
    expect(customVars(undefined)).toEqual({});
  });

  it("scales corners and the interface within limits", () => {
    expect(customVars({ radius: "2" })["--r-md"]).toBe("12px");
    expect(customVars({ radius: "9" })["--r-lg"]).toBe("16px");
    expect(customVars({ radius: "0" })["--r-sm"]).toBe("0px");
    // themes with their own corner sizes (Liquid glass) scale them by --round
    expect(customVars({ radius: "1.5" })["--round"]).toBe("1.5");
    expect(customVars({})["--round"]).toBeUndefined();
    expect(zoomOf({ zoom: "1.1" })).toBe(1.1);
    expect(zoomOf({ zoom: "5" })).toBe(1.3);
    expect(zoomOf({})).toBe(1);
  });

  it("reads colours for the picker", () => {
    expect(toHex("rgb(18, 20, 24)")).toBe("#121418");
    expect(toHex(" #ABC")).toBe("#aabbcc");
    expect(toHex("rgba(255, 255, 255, 0.11)")).toBe("#ffffff");
  });

  it("accepts pasted themes but only known, valid settings", () => {
    expect(parseCustom('{"bg":"#ABCDEF","radius":"1.5","evil":"x","text":"url(x)","font":"Comic Sans"}')).toEqual({ bg: "#abcdef", radius: "1.5" });
    expect(parseCustom("not json")).toBeNull();
    expect(parseCustom("{}")).toBeNull();
  });
});
