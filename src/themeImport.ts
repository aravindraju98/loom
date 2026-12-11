// Import a community theme as your customization of a built-in one: VS Code colour themes (.json, or a .vsix
// package) and Base16 schemes (.yaml). Their colours are mapped onto the app's tokens (see themeCustom.ts);
// what a theme does not set keeps the base theme's value.

export interface ImportedTheme {
  name: string;
  kind: "dark" | "light";
  /** token → #rrggbb, ready for settings.theme_custom */
  colors: Record<string, string>;
}

/* ---------- colours ---------- */

const hex2 = (n: number) => Math.round(Math.max(0, Math.min(255, n))).toString(16).padStart(2, "0");
function rgbOf(h: string): [number, number, number] {
  return [parseInt(h.slice(1, 3), 16), parseInt(h.slice(3, 5), 16), parseInt(h.slice(5, 7), 16)];
}

/** "#rgb", "#rgba", "#rrggbb", "#rrggbbaa" → "#rrggbb"; colours with transparency are blended over `under`. */
export function normColor(v: unknown, under = "#000000"): string | null {
  if (typeof v !== "string") return null;
  let s = v.trim().toLowerCase();
  if (!/^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/.test(s)) return null;
  if (s.length <= 5) s = "#" + [...s.slice(1)].map((c) => c + c).join("");
  if (s.length === 7) return s;
  const a = parseInt(s.slice(7, 9), 16) / 255;
  const [r, g, b] = rgbOf(s.slice(0, 7));
  const [R, G, B] = rgbOf(under);
  return `#${hex2(r * a + R * (1 - a))}${hex2(g * a + G * (1 - a))}${hex2(b * a + B * (1 - a))}`;
}

/** relative brightness 0..1 */
export function lightness(h: string): number {
  const [r, g, b] = rgbOf(h);
  return (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255;
}

function mix(a: string, b: string, t: number): string {
  const [r1, g1, b1] = rgbOf(a);
  const [r2, g2, b2] = rgbOf(b);
  return `#${hex2(r1 + (r2 - r1) * t)}${hex2(g1 + (g2 - g1) * t)}${hex2(b1 + (b2 - b1) * t)}`;
}

/* ---------- JSON with comments (VS Code theme files) ---------- */

/** Parse JSON that may have // and /* *\/ comments and trailing commas. */
export function parseJsonc(text: string): unknown {
  let out = "";
  let i = 0;
  const n = text.length;
  while (i < n) {
    const c = text[i];
    if (c === '"') {
      let j = i + 1;
      while (j < n && text[j] !== '"') j += text[j] === "\\" ? 2 : 1;
      out += text.slice(i, j + 1);
      i = j + 1;
    } else if (c === "/" && text[i + 1] === "/") {
      while (i < n && text[i] !== "\n") i++;
    } else if (c === "/" && text[i + 1] === "*") {
      const end = text.indexOf("*/", i + 2);
      i = end < 0 ? n : end + 2;
    } else {
      out += c;
      i++;
    }
  }
  return JSON.parse(out.replace(/,(\s*[}\]])/g, "$1"));
}

/* ---------- VS Code themes ---------- */

interface TokenRule { scope?: string | string[]; settings?: { foreground?: string } }
export interface VsTheme { name?: string; type?: string; colors?: Record<string, string>; tokenColors?: TokenRule[] | string; include?: string }

/** The foreground for the first scope in `wanted` that the theme colours (a rule for "keyword" covers "keyword.control"). */
function scopeColor(rules: TokenRule[], wanted: string[], bg: string): string | null {
  for (const want of wanted) {
    let best: { len: number; color: string } | null = null;
    for (const r of rules) {
      const fg = normColor(r.settings?.foreground, bg);
      if (!fg) continue;
      const scopes = Array.isArray(r.scope) ? r.scope : (r.scope ?? "").split(",");
      for (const raw of scopes) {
        const s = raw.trim();
        if (!s || s.includes(" ")) continue; // descendant selectors are too specific to use here
        if ((want === s || want.startsWith(s + ".")) && (!best || s.length > best.len)) best = { len: s.length, color: fg };
      }
    }
    if (best) return best.color;
  }
  return null;
}

const SCOPES: Record<string, string[]> = {
  "syn-kw": ["keyword.control", "keyword", "storage.type", "storage"],
  "syn-str": ["string.quoted", "string"],
  "syn-num": ["constant.numeric", "constant.language", "constant"],
  "syn-fn": ["entity.name.function", "support.function", "meta.function-call"],
  "syn-type": ["entity.name.type", "entity.name.class", "support.type", "support.class"],
  "syn-attr": ["variable.other.property", "support.type.property-name", "entity.other.attribute-name", "meta.object-literal.key"],
  "syn-var": ["variable.other.readwrite", "variable.other", "variable"],
  "syn-com": ["comment.line", "comment"],
};

/** Map a VS Code colour theme (already merged with anything it includes) onto the app's tokens. */
export function fromVsCode(t: VsTheme, fallbackName = "Imported theme"): ImportedTheme {
  const c = t.colors ?? {};
  const bg = normColor(c["editor.background"]) ?? (t.type === "light" ? "#ffffff" : "#1e1e1e");
  const kind: "dark" | "light" = t.type === "light" || t.type === "hc-light" ? "light" : t.type === "dark" || t.type === "hc-black" ? "dark" : lightness(bg) > 0.5 ? "light" : "dark";
  const pick = (...keys: string[]) => {
    for (const k of keys) {
      const v = normColor(c[k], bg);
      if (v) return v;
    }
    return null;
  };
  const text = pick("editor.foreground", "foreground") ?? (kind === "light" ? "#1f2328" : "#d4d4d4");
  const out: Record<string, string | null> = {
    bg,
    surface: pick("sideBar.background", "activityBar.background", "panel.background"),
    "surface-2": pick("editorWidget.background", "dropdown.background", "menu.background", "quickInput.background"),
    "surface-3": pick("list.hoverBackground", "list.inactiveSelectionBackground", "editor.lineHighlightBackground"),
    bar: pick("titleBar.activeBackground", "editorGroupHeader.tabsBackground", "tab.inactiveBackground", "statusBar.background"),
    "user-bubble": pick("input.background", "editorWidget.background"),
    "code-bg": pick("textCodeBlock.background", "editor.background"),
    text,
    "text-2": pick("sideBar.foreground", "foreground"),
    "text-3": pick("descriptionForeground", "editorLineNumber.foreground", "tab.inactiveForeground"),
    border: pick("panel.border", "sideBar.border", "editorGroup.border", "contrastBorder"),
    "border-strong": pick("editorWidget.border", "input.border", "dropdown.border"),
    btn: pick("button.secondaryBackground", "dropdown.background"),
    "btn-hover": pick("button.secondaryHoverBackground", "list.hoverBackground"),
    accent: pick("button.background", "textLink.foreground", "focusBorder", "activityBarBadge.background"),
    "accent-fg": pick("button.foreground"),
    ok: pick("gitDecoration.addedResourceForeground", "terminal.ansiGreen", "editorGutter.addedBackground"),
    warn: pick("editorWarning.foreground", "list.warningForeground", "terminal.ansiYellow"),
    bad: pick("editorError.foreground", "errorForeground", "terminal.ansiRed"),
  };
  // secondary text and hints: halfway shades when the theme has no separate colour for them
  if (!out["text-2"] || out["text-2"] === text) out["text-2"] = mix(text, bg, 0.25);
  if (!out["text-3"]) out["text-3"] = mix(text, bg, 0.45);
  const rules = Array.isArray(t.tokenColors) ? t.tokenColors : [];
  for (const [k, scopes] of Object.entries(SCOPES)) out[k] = scopeColor(rules, scopes, bg);
  const colors: Record<string, string> = {};
  for (const [k, v] of Object.entries(out)) if (v) colors[k] = v;
  return { name: t.name || fallbackName, kind, colors };
}

/**
 * Read a VS Code theme file, following its "include" (another theme file it builds on) with `load`.
 * The included file's colours come first, so the theme's own override them.
 */
export async function loadVsTheme(text: string, load: (rel: string) => Promise<string | null>, depth = 0): Promise<VsTheme> {
  const t = parseJsonc(text) as VsTheme;
  if (!t || typeof t !== "object") throw new Error("not a theme file");
  if (typeof t.tokenColors === "string") {
    // a TextMate theme file next to it: only its JSON form can be read here
    const tm = await load(t.tokenColors);
    t.tokenColors = [];
    if (tm && tm.trim().startsWith("{")) {
      const j = parseJsonc(tm) as { settings?: TokenRule[]; tokenColors?: TokenRule[] };
      t.tokenColors = j.tokenColors ?? j.settings ?? [];
    }
  }
  if (t.include && depth < 4) {
    const inc = await load(t.include);
    if (inc) {
      const base = await loadVsTheme(inc, load, depth + 1);
      return {
        ...base,
        ...t,
        colors: { ...(base.colors ?? {}), ...(t.colors ?? {}) },
        tokenColors: [...((base.tokenColors as TokenRule[]) ?? []), ...((t.tokenColors as TokenRule[]) ?? [])],
      };
    }
  }
  return t;
}

/* ---------- Base16 ---------- */

/** Read a Base16 (or Base24) scheme: base00…base0F, flat or under "palette:". */
export function fromBase16(text: string, fallbackName = "Imported scheme"): ImportedTheme {
  const b: Record<string, string> = {};
  for (const m of text.matchAll(/\bbase0([0-9a-f])\s*:\s*["']?#?([0-9a-f]{6})\b/gi)) b[m[1].toUpperCase()] = `#${m[2].toLowerCase()}`;
  const need = ["0", "1", "2", "3", "4", "5", "8", "9", "A", "B", "D", "E"];
  if (need.some((k) => !b[k])) throw new Error("not a Base16 scheme (base00 to base0F are needed)");
  const name = /^\s*(?:scheme|name)\s*:\s*["']?([^"'\n]+)/m.exec(text)?.[1]?.trim() || fallbackName;
  const kind = lightness(b["0"]) > 0.5 ? "light" : "dark";
  return {
    name,
    kind,
    colors: {
      bg: b["0"], surface: b["1"], "surface-2": b["1"], "surface-3": b["2"], bar: b["1"], "user-bubble": b["2"], "code-bg": b["0"],
      text: b["5"], "text-2": b["4"], "text-3": b["3"],
      border: b["2"], "border-strong": b["3"], btn: b["1"], "btn-hover": b["2"],
      accent: b["D"], "accent-fg": b["0"], ok: b["B"], warn: b["A"] ?? b["9"], bad: b["8"],
      "syn-kw": b["E"], "syn-str": b["B"], "syn-num": b["9"], "syn-fn": b["D"], "syn-type": b["A"] ?? b["9"],
      "syn-attr": b["C"] ?? b["D"], "syn-var": b["5"], "syn-com": b["3"],
    },
  };
}

/* ---------- .vsix packages (zip files) ---------- */

/** The files in a zip archive, by path. Stored and deflated entries are supported. */
export async function readZip(buf: ArrayBuffer): Promise<Map<string, Uint8Array>> {
  const d = new DataView(buf);
  const u8 = new Uint8Array(buf);
  let eocd = -1;
  for (let i = buf.byteLength - 22; i >= Math.max(0, buf.byteLength - 66_000); i--) {
    if (d.getUint32(i, true) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw new Error("not a zip file");
  const count = d.getUint16(eocd + 10, true);
  let p = d.getUint32(eocd + 16, true);
  const out = new Map<string, Uint8Array>();
  for (let k = 0; k < count; k++) {
    if (d.getUint32(p, true) !== 0x02014b50) break;
    const method = d.getUint16(p + 10, true);
    const csize = d.getUint32(p + 20, true);
    const nlen = d.getUint16(p + 28, true), xlen = d.getUint16(p + 30, true), clen = d.getUint16(p + 32, true);
    const local = d.getUint32(p + 42, true);
    const name = new TextDecoder().decode(u8.subarray(p + 46, p + 46 + nlen));
    p += 46 + nlen + xlen + clen;
    if (name.endsWith("/")) continue;
    const start = local + 30 + d.getUint16(local + 26, true) + d.getUint16(local + 28, true);
    const data = u8.subarray(start, start + csize);
    if (method === 0) out.set(name, data);
    else if (method === 8) out.set(name, new Uint8Array(await new Response(new Blob([data]).stream().pipeThrough(new DecompressionStream("deflate-raw"))).arrayBuffer()));
  }
  return out;
}

/** Resolve "./themes/x.json" against the folder of `from` inside a package. */
export function joinPath(from: string, rel: string): string {
  const parts = from.split("/").slice(0, -1);
  for (const seg of rel.replace(/\\/g, "/").split("/")) {
    if (seg === "..") parts.pop();
    else if (seg && seg !== ".") parts.push(seg);
  }
  return parts.join("/");
}

/** The colour themes a .vsix package offers. */
export async function themesInVsix(buf: ArrayBuffer): Promise<ImportedTheme[]> {
  const files = await readZip(buf);
  const text = (p: string) => {
    const f = files.get(p);
    return f ? new TextDecoder().decode(f) : null;
  };
  const pkg = text("extension/package.json");
  if (!pkg) throw new Error("this package has no extension/package.json");
  const list = ((parseJsonc(pkg) as { contributes?: { themes?: { label?: string; uiTheme?: string; path: string }[] } }).contributes?.themes ?? []);
  if (!list.length) throw new Error("this package has no colour themes");
  const out: ImportedTheme[] = [];
  for (const t of list) {
    const path = joinPath("extension/package.json", t.path);
    const body = text(path);
    if (!body) continue;
    const vs = await loadVsTheme(body, async (rel) => text(joinPath(path, rel)));
    const it = fromVsCode({ ...vs, type: vs.type ?? (t.uiTheme === "vs" || t.uiTheme === "hc-light" ? "light" : "dark") }, t.label);
    out.push({ ...it, name: t.label || it.name });
  }
  if (!out.length) throw new Error("the themes in this package could not be read");
  return out;
}

/** Any supported file → its themes (a .vsix can hold several). */
export async function importThemeFile(name: string, data: ArrayBuffer): Promise<ImportedTheme[]> {
  const lower = name.toLowerCase();
  const stem = name.replace(/\.[^.]+$/, "");
  if (lower.endsWith(".vsix") || lower.endsWith(".zip")) return themesInVsix(data);
  const text = new TextDecoder().decode(data);
  if (lower.endsWith(".yaml") || lower.endsWith(".yml") || /\bbase00\s*:/.test(text)) return [fromBase16(text, stem)];
  const vs = await loadVsTheme(text, async () => null);
  if (!vs.colors && !Array.isArray(vs.tokenColors)) throw new Error("no colours found: pick a VS Code theme .json, a .vsix or a Base16 .yaml");
  return [fromVsCode(vs, stem)];
}
