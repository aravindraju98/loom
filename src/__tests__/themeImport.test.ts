// @vitest-environment node
import { describe, expect, it } from "vitest";
import { fromBase16, fromVsCode, importThemeFile, joinPath, normColor, parseJsonc } from "../themeImport";

/** A zip archive in memory: files stored as they are, or deflated. */
async function zip(files: Record<string, string>, deflate: string[] = []): Promise<ArrayBuffer> {
  const enc = new TextEncoder();
  const locals: Uint8Array[] = [];
  const centrals: Uint8Array[] = [];
  let offset = 0;
  for (const [name, text] of Object.entries(files)) {
    const raw = enc.encode(text);
    const packed = deflate.includes(name)
      ? new Uint8Array(await new Response(new Blob([raw]).stream().pipeThrough(new CompressionStream("deflate-raw"))).arrayBuffer())
      : raw;
    const method = deflate.includes(name) ? 8 : 0;
    const n = enc.encode(name);
    const lh = new DataView(new ArrayBuffer(30));
    lh.setUint32(0, 0x04034b50, true); lh.setUint16(8, method, true);
    lh.setUint32(18, packed.length, true); lh.setUint32(22, raw.length, true); lh.setUint16(26, n.length, true);
    locals.push(new Uint8Array(lh.buffer), n, packed);
    const ch = new DataView(new ArrayBuffer(46));
    ch.setUint32(0, 0x02014b50, true); ch.setUint16(10, method, true);
    ch.setUint32(20, packed.length, true); ch.setUint32(24, raw.length, true); ch.setUint16(28, n.length, true);
    ch.setUint32(42, offset, true);
    centrals.push(new Uint8Array(ch.buffer), n);
    offset += 30 + n.length + packed.length;
  }
  const cdSize = centrals.reduce((s, a) => s + a.length, 0);
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true); end.setUint16(8, Object.keys(files).length, true); end.setUint16(10, Object.keys(files).length, true);
  end.setUint32(12, cdSize, true); end.setUint32(16, offset, true);
  const parts = [...locals, ...centrals, new Uint8Array(end.buffer)];
  const out = new Uint8Array(parts.reduce((s, a) => s + a.length, 0));
  let p = 0;
  for (const a of parts) { out.set(a, p); p += a.length; }
  return out.buffer;
}

const sample = {
  name: "Sample Night",
  type: "dark",
  colors: {
    "editor.background": "#101218", "editor.foreground": "#c8ccd4", "sideBar.background": "#0c0e13",
    "button.background": "#7aa2f7", "button.foreground": "#0c0e13", "editorError.foreground": "#f7768e",
    "list.hoverBackground": "#ffffff10",
  },
  tokenColors: [
    { scope: "comment", settings: { foreground: "#565f89" } },
    { scope: ["keyword", "storage.type"], settings: { foreground: "#bb9af7" } },
    { scope: "string", settings: { foreground: "#9ece6a" } },
    { scope: "keyword.control", settings: { foreground: "#ff00ff" } },
    { scope: "source.js keyword", settings: { foreground: "#000000" } },
  ],
};

describe("importing community themes", () => {
  it("reads theme files with comments and trailing commas", () => {
    expect(parseJsonc('{ // note\n "a": "x // not a comment", /* b */ "c": [1, 2,], }')).toEqual({ a: "x // not a comment", c: [1, 2] });
  });

  it("normalizes colours, blending transparent ones over the background", () => {
    expect(normColor("#ABC")).toBe("#aabbcc");
    expect(normColor("#ffffff80", "#000000")).toBe("#808080");
    expect(normColor("red")).toBeNull();
  });

  it("maps a VS Code theme onto the app's colours", () => {
    const t = fromVsCode(sample);
    expect(t.kind).toBe("dark");
    expect(t.colors.bg).toBe("#101218");
    expect(t.colors.surface).toBe("#0c0e13");
    expect(t.colors.accent).toBe("#7aa2f7");
    expect(t.colors.bad).toBe("#f7768e");
    expect(t.colors["surface-3"]).toBe("#1f2126"); // #ffffff10 over the background
    expect(t.colors["syn-com"]).toBe("#565f89");
    expect(t.colors["syn-str"]).toBe("#9ece6a");
    // the most specific rule wins, and descendant selectors are skipped
    expect(t.colors["syn-kw"]).toBe("#ff00ff");
    expect(t.colors["text-3"]).toMatch(/^#[0-9a-f]{6}$/);
  });

  it("maps a Base16 scheme", () => {
    const y = `scheme: "Sample Light"\nauthor: "me"\n` + "0123456789ABCDEF".split("").map((c, i) => `base0${c}: "${i < 8 ? ["f8f8f8", "e8e8e8", "d8d8d8", "b8b8b8", "585858", "383838", "282828", "181818"][i] : "a1b2c" + c.toLowerCase()}"`).join("\n");
    const t = fromBase16(y);
    expect(t.name).toBe("Sample Light");
    expect(t.kind).toBe("light");
    expect(t.colors.bg).toBe("#f8f8f8");
    expect(t.colors.accent).toBe("#a1b2cd");
    expect(() => fromBase16("base00: 000000")).toThrow();
  });

  it("opens a .vsix package: several themes, includes and compressed files", async () => {
    const base = { colors: { "editor.background": "#202020", "sideBar.background": "#181818" }, tokenColors: [{ scope: "string", settings: { foreground: "#00aa00" } }] };
    const dark = { name: "Pack Dark", include: "./base.json", colors: { "editor.background": "#111111" } };
    const light = { name: "Pack Light", type: "light", colors: { "editor.background": "#fafafa" } };
    const pkg = { contributes: { themes: [{ label: "Pack Dark", uiTheme: "vs-dark", path: "./themes/dark.json" }, { label: "Pack Light", uiTheme: "vs", path: "./themes/light.json" }] } };
    const buf = await zip({
      "extension/package.json": JSON.stringify(pkg),
      "extension/themes/dark.json": JSON.stringify(dark),
      "extension/themes/base.json": JSON.stringify(base),
      "extension/themes/light.json": JSON.stringify(light),
    }, ["extension/themes/dark.json"]);
    const list = await importThemeFile("pack.vsix", buf);
    expect(list.map((t) => [t.name, t.kind])).toEqual([["Pack Dark", "dark"], ["Pack Light", "light"]]);
    // its own background wins over the included one; the rest comes from the include
    expect(list[0].colors.bg).toBe("#111111");
    expect(list[0].colors.surface).toBe("#181818");
    expect(list[0].colors["syn-str"]).toBe("#00aa00");
  });

  it("explains files it cannot use", async () => {
    await expect(importThemeFile("x.json", new TextEncoder().encode('{"hello":1}').buffer as ArrayBuffer)).rejects.toThrow(/no colours/);
    await expect(importThemeFile("x.vsix", new TextEncoder().encode("nope").buffer as ArrayBuffer)).rejects.toThrow(/zip/);
    expect(joinPath("extension/themes/a.json", "../b.json")).toBe("extension/b.json");
  });
});
