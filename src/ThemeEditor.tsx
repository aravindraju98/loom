// Settings → Appearance → Customize: change any colour of the current theme, its corners, size and fonts.
// Changes show at once while you drag; they are saved when you let go.
import { useState } from "preact/hooks";
import { GLASS_SKIPS, applyCustomTheme, customFor, saveSettings, settings, toast } from "./state";
import { FONTS, MONO_FONTS, TOKEN_GROUPS, parseCustom, toHex } from "./themeCustom";
import { confirmDialog } from "./ui/Confirm";

const THEME_NAMES: Record<string, string> = {
  graphite: "Graphite", dusk: "Dusk", hearth: "Hearth", classic: "Classic dark", glass: "Frosted glass", liquid: "Liquid glass", mist: "Mist", paper: "Paper", light: "Light",
};

/**
 * A small mock of the app drawn with the theme's variables, so every change shows here as you drag.
 * Pinned at the top of the panel while you scroll through the colours.
 */
function ThemePreview() {
  return (
    <div class="tp" aria-label="Preview of the theme" role="img">
      <div class="tp-bar">
        <span class="tp-dot" /> Harness <span class="tp-dim">demo-app</span>
        <span class="tp-grow" />
        <span class="tp-btn">Settings</span>
      </div>
      <div class="tp-body">
        <div class="tp-side">
          <div class="tp-side-title">FILES</div>
          <div class="tp-file">main.ts</div>
          <div class="tp-file on">format.ts</div>
          <div class="tp-file tp-dim">README.md</div>
        </div>
        <div class="tp-main">
          <div class="tp-tabs">
            <span class="tp-tab on">format.ts</span>
            <span class="tp-tab">main.ts</span>
          </div>
          <pre class="tp-code">
            <span class="tp-ln">1</span><span class="k">export function</span> <span class="f">formatBytes</span>(n: <span class="t">number</span>) {"{"}{"\n"}
            <span class="tp-ln">2</span>  <span class="c">// pick the unit</span>{"\n"}
            <span class="tp-del"><span class="tp-ln">3</span>  <span class="k">let</span> i = <span class="n">-1</span>;{"\n"}</span>
            <span class="tp-add"><span class="tp-ln">3</span>  <span class="k">let</span> i = <span class="n">0</span>, unit = <span class="s">"KB"</span>;{"\n"}</span>
            <span class="tp-ln">4</span>  <span class="k">return</span> n.<span class="a">size</span> + unit;{"\n"}
            <span class="tp-ln">5</span>{"}"}
          </pre>
        </div>
        <div class="tp-chat">
          <div class="tp-user">Fix the rounding</div>
          <div class="tp-text">Changed <span class="tp-link">format.ts</span>. Tests pass.</div>
          <div class="tp-status">
            <span class="tp-ok">+4</span> <span class="tp-bad">−3</span> <span class="tp-warn">1 warning</span>
          </div>
          <div class="tp-card"><span class="tp-dim">Plan · 2/4</span></div>
          <div class="tp-actions">
            <span class="tp-btn">Keep</span>
            <span class="tp-btn primary">Send</span>
          </div>
        </div>
      </div>
    </div>
  );
}

export function ThemeEditor() {
  const root = document.documentElement;
  const theme = root.dataset.theme ?? "graphite";
  const all = settings.value?.theme_custom ?? {};
  const saved = all[theme] ?? {};
  // what you are dragging right now, not saved yet
  const [draft, setDraft] = useState<Record<string, string>>({});
  const cur = { ...saved, ...draft };
  // "_name": the community theme these changes were imported from
  const glassy = theme === "glass" || theme === "liquid";
  // glass themes take no background colours (solid ones would end the see-through look), so those aren't offered or counted
  const n = Object.keys(customFor(theme, saved) ?? {}).filter((k) => !k.startsWith("_")).length;
  const groups = glassy ? TOKEN_GROUPS.filter((g) => !g.tokens.every((t) => GLASS_SKIPS.has(t.key))) : TOKEN_GROUPS;
  const from = saved._name;

  const preview = (k: string, v: string) => {
    const d = { ...draft, [k]: v };
    setDraft(d);
    applyCustomTheme(root, customFor(theme, { ...saved, ...d }));
  };
  const save = async (next: Record<string, string>) => {
    const t = { ...all };
    if (Object.keys(next).length) t[theme] = next;
    else delete t[theme];
    setDraft({});
    await saveSettings({ theme_custom: t });
  };
  const set = (k: string, v: string) => void save({ ...saved, [k]: v });
  const unset = (k: string) => {
    const { [k]: _, ...rest } = saved;
    void save(rest);
  };
  // the theme's own value, or yours, as #rrggbb for the picker
  const valueOf = (k: string) => cur[k] ?? toHex(getComputedStyle(root).getPropertyValue(`--${k}`));

  const resetAll = async () => {
    if (await confirmDialog({ title: `Reset ${THEME_NAMES[theme] ?? theme}?`, body: `Your ${n} change${n === 1 ? "" : "s"} to this theme are removed.`, confirm: "Reset", danger: true })) void save({});
  };
  const copy = () => void navigator.clipboard.writeText(JSON.stringify(saved, null, 2)).then(() => toast("Theme copied. Paste it into another theme or share it.", "info"));
  const paste = async () => {
    let text = "";
    try {
      text = await navigator.clipboard.readText();
    } catch {
      /* no clipboard access */
    }
    const p = parseCustom(text);
    if (!p) {
      toast("The clipboard has no theme. Copy one with \"Copy theme\" first.", "error");
      return;
    }
    await save(p);
    toast(`Applied ${Object.keys(p).length} settings to ${THEME_NAMES[theme] ?? theme}.`, "success");
  };

  return (
    <details class="theme-editor" open>
      <summary>
        Customize {THEME_NAMES[theme] ?? theme}
        {from && <span class="hint small">from “{from}”</span>}
        {n > 0 && <span class="badge">{n} change{n === 1 ? "" : "s"}</span>}
      </summary>
      {/* the preview sits beside the colours when the window is wide enough, above them otherwise */}
      <div class="te-layout">
      <aside class="te-side"><ThemePreview /></aside>
      <div class="te-controls">
      <div class="hint small">
        Changes apply to this theme only; each theme keeps its own.
        {glassy && " Glass themes keep their see-through backgrounds, so there are no background colours to pick here."}
      </div>

      <div class="te-group">
        <div class="te-title">Shape, size and fonts</div>
        {/* Liquid glass has its own Roundness slider in its section above */}
        {theme !== "liquid" && <label class="te-row">
          <span>Corner roundness</span>
          <input type="range" min={0} max={2} step={0.25} value={cur.radius ?? "1"}
            onInput={(e) => preview("radius", (e.target as HTMLInputElement).value)}
            onChange={(e) => set("radius", (e.target as HTMLInputElement).value)} />
          <span class="te-val">{Math.round(Number(cur.radius ?? 1) * 100)}%</span>
          {saved.radius != null ? <button class="te-reset" title="Back to the theme's value" onClick={() => unset("radius")}>↺</button> : <span />}
        </label>}
        <label class="te-row">
          <span>Interface size</span>
          <input type="range" min={0.8} max={1.3} step={0.05} value={cur.zoom ?? "1"}
            onInput={(e) => setDraft({ ...draft, zoom: (e.target as HTMLInputElement).value })}
            onChange={(e) => set("zoom", (e.target as HTMLInputElement).value)} />
          <span class="te-val">{Math.round(Number(cur.zoom ?? 1) * 100)}%</span>
          {saved.zoom != null ? <button class="te-reset" title="Back to 100%" onClick={() => unset("zoom")}>↺</button> : <span />}
        </label>
        <label class="te-row">
          <span>Interface font</span>
          <select value={cur.font ?? ""} onChange={(e) => { const v = (e.target as HTMLSelectElement).value; if (v) set("font", v); else unset("font"); }}>
            {FONTS.map(([v, l]) => <option key={l} value={v}>{l}</option>)}
          </select>
          <span />
          <span />
        </label>
        <label class="te-row">
          <span>Code font</span>
          <select value={cur.mono ?? ""} onChange={(e) => { const v = (e.target as HTMLSelectElement).value; if (v) set("mono", v); else unset("mono"); }}>
            {MONO_FONTS.map(([v, l]) => <option key={l} value={v}>{l}</option>)}
          </select>
          <span />
          <span />
        </label>
      </div>

      {groups.map((g) => (
        <div class="te-group" key={g.title}>
          <div class="te-title">{g.title}</div>
          {g.tokens.map((t) => {
            const v = valueOf(t.key);
            const mine = saved[t.key] != null;
            return (
              <label class={`te-row ${mine ? "mine" : ""}`} key={t.key}>
                <span>{t.label}</span>
                <input type="color" value={v}
                  onInput={(e) => preview(t.key, (e.target as HTMLInputElement).value)}
                  onChange={(e) => set(t.key, (e.target as HTMLInputElement).value)} />
                <input class="te-hex" value={v} spellcheck={false} aria-label={`${t.label} colour`}
                  onChange={(e) => {
                    const x = (e.target as HTMLInputElement).value.trim().toLowerCase();
                    if (/^#[0-9a-f]{6}$/.test(x)) set(t.key, x);
                    else toast("Use a colour like #1e2230.", "error");
                  }} />
                {mine ? <button class="te-reset" title="Back to the theme's colour" onClick={(e) => { e.preventDefault(); unset(t.key); }}>↺</button> : <span />}
              </label>
            );
          })}
        </div>
      ))}

      <div class="row te-actions">
        <button onClick={copy} disabled={!n}>Copy theme</button>
        <button onClick={() => void paste()}>Paste theme</button>
        <span class="spacer" />
        <button class="danger" onClick={() => void resetAll()} disabled={!n}>Reset this theme</button>
      </div>
      </div>
      </div>
    </details>
  );
}
