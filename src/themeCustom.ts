// Your changes to a theme: colours per token, plus corner roundness, size and fonts. Each theme keeps its own set
// (settings.theme_custom[theme]); they are applied as CSS variables on <html> over the theme's own values.

export interface TokenDef { key: string; label: string }
export interface TokenGroup { title: string; tokens: TokenDef[] }

export const TOKEN_GROUPS: TokenGroup[] = [
  {
    title: "Background",
    tokens: [
      { key: "bg", label: "Editor and chat" },
      { key: "surface", label: "Side panels" },
      { key: "surface-2", label: "Cards and menus" },
      { key: "surface-3", label: "Hover and selection" },
      { key: "bar", label: "Title, tab and status bars" },
      { key: "user-bubble", label: "Your messages" },
      { key: "code-bg", label: "Code blocks" },
    ],
  },
  {
    title: "Text",
    tokens: [
      { key: "text", label: "Main text" },
      { key: "text-2", label: "Secondary text" },
      { key: "text-3", label: "Hints and line numbers" },
    ],
  },
  {
    title: "Lines and buttons",
    tokens: [
      { key: "border", label: "Borders" },
      { key: "border-strong", label: "Strong borders" },
      { key: "btn", label: "Buttons" },
      { key: "btn-hover", label: "Buttons on hover" },
    ],
  },
  {
    title: "Accent and status",
    tokens: [
      { key: "accent", label: "Accent (links, focus, main buttons)" },
      { key: "accent-fg", label: "Text on main buttons" },
      { key: "ok", label: "Success and added lines" },
      { key: "warn", label: "Warnings" },
      { key: "bad", label: "Errors and removed lines" },
    ],
  },
  {
    title: "Code",
    tokens: [
      { key: "syn-kw", label: "Keywords" },
      { key: "syn-str", label: "Strings" },
      { key: "syn-num", label: "Numbers" },
      { key: "syn-fn", label: "Functions" },
      { key: "syn-type", label: "Types and classes" },
      { key: "syn-attr", label: "Properties" },
      { key: "syn-var", label: "Variables" },
      { key: "syn-com", label: "Comments" },
    ],
  },
];

export const COLOR_KEYS = new Set(TOKEN_GROUPS.flatMap((g) => g.tokens.map((t) => t.key)));

export const FONTS: [string, string][] = [
  ["", "Theme default"],
  ['"Segoe UI", system-ui, sans-serif', "Segoe UI"],
  ['"IBM Plex Sans", "Segoe UI", sans-serif', "IBM Plex Sans"],
  ['Inter, "Segoe UI", sans-serif', "Inter (if installed)"],
  ['system-ui, sans-serif', "System"],
];
export const MONO_FONTS: [string, string][] = [
  ["", "Theme default"],
  ['"Cascadia Code", "Cascadia Mono", Consolas, monospace', "Cascadia Code"],
  ['"JetBrains Mono", Consolas, monospace', "JetBrains Mono (if installed)"],
  ['Consolas, monospace', "Consolas"],
  ['"Fira Code", Consolas, monospace', "Fira Code (if installed)"],
];

const HEX = /^#[0-9a-f]{6}$/i;
const num = (v: string | undefined, lo: number, hi: number) => {
  const n = Number(v);
  return v != null && v !== "" && Number.isFinite(n) ? Math.min(hi, Math.max(lo, n)) : null;
};

/**
 * The CSS variables for a theme's changes. Colours only as #rrggbb. Tints that come from a colour (the accent's
 * soft fill, the focus ring, the main button; the soft fills of the status colours and the diff lines) follow it.
 * `radius` scales corner roundness (0–2), `zoom` the whole interface (0.8–1.3).
 */
export function customVars(c: Record<string, string> | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  if (!c) return out;
  for (const [k, v] of Object.entries(c)) if (COLOR_KEYS.has(k) && HEX.test(v)) out[`--${k}`] = v;
  const has = (k: string) => `--${k}` in out;
  if (has("accent")) {
    const a = out["--accent"];
    out["--accent-soft"] = `color-mix(in srgb, ${a} 15%, transparent)`;
    out["--accent-hover"] = `color-mix(in srgb, ${a} 82%, white)`;
    out["--focus"] = `color-mix(in srgb, ${a} 85%, white)`;
    out["--btn-primary"] = a;
    out["--btn-primary-hover"] = `color-mix(in srgb, ${a} 85%, white)`;
  }
  for (const s of ["ok", "bad", "warn"]) if (has(s)) out[`--${s}-soft`] = `color-mix(in srgb, ${out[`--${s}`]} 14%, transparent)`;
  if (has("ok")) out["--diff-add"] = `color-mix(in srgb, ${out["--ok"]} 15%, transparent)`;
  if (has("bad")) out["--diff-del"] = `color-mix(in srgb, ${out["--bad"]} 14%, transparent)`;
  if (has("text") && !has("syn-var")) out["--syn-var"] = out["--text"];
  const r = num(c.radius, 0, 2);
  if (r != null) {
    // themes with their own corner sizes (Liquid glass) scale them by this
    out["--round"] = String(r);
    out["--r-sm"] = `${Math.round(4 * r)}px`;
    out["--r-md"] = `${Math.round(6 * r)}px`;
    out["--r-lg"] = `${Math.round(8 * r)}px`;
  }
  if (c.font) out["--font"] = c.font;
  if (c.mono) out["--mono"] = c.mono;
  return out;
}

/** Interface size, 1 = normal. */
export const zoomOf = (c: Record<string, string> | undefined) => num(c?.zoom, 0.8, 1.3) ?? 1;

/** A computed CSS colour ("rgb(…)", "rgba(…)", "#abc") as #rrggbb for a colour picker; transparency is dropped. */
export function toHex(css: string): string {
  const s = css.trim();
  if (HEX.test(s)) return s.toLowerCase();
  const short = /^#([0-9a-f])([0-9a-f])([0-9a-f])$/i.exec(s);
  if (short) return `#${short[1]}${short[1]}${short[2]}${short[2]}${short[3]}${short[3]}`.toLowerCase();
  const m = /rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)/i.exec(s);
  if (!m) return "#000000";
  return `#${[m[1], m[2], m[3]].map((x) => Math.round(Number(x)).toString(16).padStart(2, "0")).join("")}`;
}

/** Read pasted theme JSON: keeps only known keys with valid values. */
export function parseCustom(text: string): Record<string, string> | null {
  let j: unknown;
  try {
    j = JSON.parse(text);
  } catch {
    return null;
  }
  if (!j || typeof j !== "object" || Array.isArray(j)) return null;
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(j as Record<string, unknown>)) {
    if (typeof v !== "string") continue;
    if (COLOR_KEYS.has(k) && HEX.test(v)) out[k] = v.toLowerCase();
    else if ((k === "radius" && num(v, 0, 2) != null) || (k === "zoom" && num(v, 0.8, 1.3) != null)) out[k] = v;
    else if ((k === "font" && FONTS.some(([f]) => f === v)) || (k === "mono" && MONO_FONTS.some(([f]) => f === v))) out[k] = v;
  }
  return Object.keys(out).length ? out : null;
}
