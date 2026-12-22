import { useEffect, useState } from "preact/hooks";
import { confirmDialog } from "./ui/Confirm";
import { api } from "./api";
import type { RunMode, SandboxCapabilities, Settings, Theme } from "./api";
import { changedFields, refreshModels, saveSettings, settings, toast } from "./state";
import { ThemeEditor } from "./ThemeEditor";
import { ThinkingSettings } from "./ThinkingSettings";
import { ThemeCatalog, ThemeImport } from "./ThemeCatalog";

const lines = (v: string) => v.split("\n").map((x) => x.trim()).filter(Boolean);

/**
 * Edit a group of settings inline with a Save bar. List fields are edited as raw text (so you can
 * type newlines) and split into lines on save. Only fields changed here are saved.
 */
function useForm() {
  const [orig, setOrig] = useState<Settings>(() => ({ ...(settings.value as Settings) }));
  const [s, setS] = useState<Settings>(() => ({ ...orig }));
  const [raw, setRaw] = useState<Record<string, string>>({});
  const [saving, setSaving] = useState(false);
  const set = <K extends keyof Settings>(k: K, v: Settings[K]) => setS({ ...s, [k]: v });
  const listField = (k: "model_dirs" | "shell_allow" | "shell_deny") => ({
    value: raw[k] ?? (s[k] ?? []).join("\n"),
    onInput: (e: Event) => setRaw({ ...raw, [k]: (e.target as HTMLTextAreaElement).value }),
  });
  const current = (): Settings => {
    const n = { ...s };
    for (const [k, v] of Object.entries(raw)) (n as unknown as Record<string, string[]>)[k] = lines(v);
    return n;
  };
  const patch = changedFields(orig, current());
  const dirty = Object.keys(patch).length > 0;
  const save = async () => {
    setSaving(true);
    const ok = await saveSettings(patch);
    setSaving(false);
    if (!ok) return;
    if ("model_dirs" in patch) await refreshModels();
    const n = current();
    setOrig(n);
    setS(n);
    setRaw({});
  };
  const reset = () => {
    setS({ ...orig });
    setRaw({});
  };
  return { s, set, listField, dirty, save, saving, reset };
}

function SaveBar({ dirty, saving, invalid, onSave, onReset }: { dirty: boolean; saving: boolean; invalid?: string; onSave: () => void; onReset: () => void }) {
  if (!dirty && !invalid) return null;
  return (
    <div class="save-bar">
      {invalid ? <span class="hint" role="alert">{invalid}</span> : <span class="hint">Unsaved changes</span>}
      <span class="spacer" />
      <button disabled={saving} onClick={onReset}>Discard</button>
      <button class="primary" disabled={!dirty || !!invalid || saving} onClick={onSave}>{saving ? "Saving…" : "Save"}</button>
    </div>
  );
}

const GLASS_COLORS: [string, string][] = [
  ["#0a0b0e", "Smoke"],
  ["#0d1726", "Midnight"],
  ["#10201d", "Deep teal"],
  ["#1c1426", "Plum"],
  ["#241612", "Ember"],
  ["#2a2c31", "Slate"],
];

/**
 * A tint slider that shows the change while you drag and saves when you let go (saving on every step would ask
 * Windows to redraw the glass dozens of times a second).
 */
function TintSlider({ label, value, onSave, left, right, hint }: { label: string; value: number; onSave: (v: number) => void; left?: string; right?: string; hint: string }) {
  const [drag, setDrag] = useState<number | null>(null);
  const v = drag ?? value;
  return (
    <label>{label}: {v}%
      <span class="tint-slider">
        {left && <span class="hint small">{left}</span>}
        <input type="range" min={0} max={90} step={5} value={v}
          onInput={(e) => {
            const n = Number((e.target as HTMLInputElement).value);
            setDrag(n);
            document.documentElement.style.setProperty("--glass-tint", String(n / 100));
          }}
          onChange={(e) => { setDrag(null); onSave(Number((e.target as HTMLInputElement).value)); }} />
        {right && <span class="hint small">{right}</span>}
      </span>
      <span class="hint small">{hint}</span>
    </label>
  );
}

/** Frosted glass: the tint's colour and strength. Windows draws the blur; the app lays the tint over it. */
function FrostedGlassSettings() {
  const s = settings.value!;
  const color = s.glass_color || "#0a0b0e";
  return (
    <>
      <TintSlider label="Glass tint" value={s.glass_tint ?? 55} onSave={(n) => void saveSettings({ glass_tint: n })}
        hint="More: the colour is stronger and the window darker. Less: more of the desktop shows through." />
      <div class="glass-colors" role="group" aria-label="Tint colour">
        <span class="ld-label">Tint colour</span>
        {GLASS_COLORS.map(([c, name]) => (
          <button key={c} class={`swatch ${c === color.toLowerCase() ? "on" : ""}`} title={name} aria-label={name} aria-pressed={c === color.toLowerCase()}
            style={{ background: c }} onClick={() => void saveSettings({ glass_color: c })} />
        ))}
        <label class="swatch-custom" title="Any colour">
          <input type="color" value={color} onChange={(e) => void saveSettings({ glass_color: (e.target as HTMLInputElement).value })} />
          Custom
        </label>
      </div>

    </>
  );
}

/** Liquid glass: just how clear it is, and whether its edges bend light. Its tint colour is fixed so the look holds. */
/**
 * Liquid glass's roundness: panes, the message box, menus, dialogs and pills, from square (0%) through the default
 * (100%) to extra round (200%). Kept with the theme's other changes (theme_custom.liquid.radius); live while dragging.
 */
function RoundnessSlider() {
  const all = settings.value?.theme_custom ?? {};
  const mine = all.liquid ?? {};
  const saved = Number(mine.radius ?? 1);
  const [drag, setDrag] = useState<number | null>(null);
  const v = drag ?? saved;
  const show = (r: number) => document.documentElement.style.setProperty("--round", String(r));
  const save = (r: number) => {
    setDrag(null);
    const { radius: _, ...rest } = mine;
    const next = r === 1 ? rest : { ...rest, radius: String(r) };
    const t = { ...all };
    if (Object.keys(next).length) t.liquid = next;
    else delete t.liquid;
    if (r === 1) document.documentElement.style.removeProperty("--round");
    void saveSettings({ theme_custom: t });
  };
  return (
    <label>Roundness: {Math.round(v * 100)}%
      <span class="tint-slider">
        <span class="hint small">Square</span>
        <input type="range" min={0} max={2} step={0.1} value={v}
          onInput={(e) => { const r = Number((e.target as HTMLInputElement).value); setDrag(r); show(r); }}
          onChange={(e) => save(Number((e.target as HTMLInputElement).value))} />
        <span class="hint small">Round</span>
        {v !== 1 && <button class="chip-btn" type="button" onClick={(e) => { e.preventDefault(); show(1); save(1); }}>Reset</button>}
      </span>
      <span class="hint small">Corners of the panes, the message box, menus and dialogs, and how pill-like the buttons and tabs are.</span>
    </label>
  );
}

function LiquidGlassSettings() {
  const s = settings.value!;
  return (
    <>
      <TintSlider label="Tint" value={s.liquid_tint ?? 30} left="Clear" right="Tinted" onSave={(n) => void saveSettings({ liquid_tint: n })}
        hint="Clear shows more of your desktop; Tinted makes text easier to read over a busy background." />
      <RoundnessSlider />
      <label class="toggle">
        <input type="checkbox" checked={s.glass_refract !== false} onChange={(e) => void saveSettings({ glass_refract: (e.target as HTMLInputElement).checked })} />
        Bend light at the edges
      </label>
      <div class="hint small">When text or code scrolls under the message box, a menu or a dialog, their rims bend it like thick glass. Off: plain frosted pieces (a little lighter on the graphics card). The sample below shows the difference.</div>
      <div class="lens-demo" aria-hidden="true">
        <div class="lens-demo-text">
          {Array.from({ length: 9 }, (_, i) => <div key={i}>{["const units = [\"KB\", \"MB\", \"GB\", \"TB\", \"PB\"]; let size = bytes / 1024;", "while (size >= 1024 && unit < units.length - 1) { size /= 1024; unit++; }", "return `${size.toFixed(size >= 10 ? 0 : 1)} ${units[unit]}`; // 1.5 MB, 20 GB"][i % 3]}</div>)}
        </div>
        <div class="lens-demo-glass">Glass</div>
      </div>
    </>
  );
}
/** How each theme looks, for its card: background, panel, text, accent, and two code colours. */
const THEME_LOOKS: Record<string, { bg: string; panel: string; text: string; accent: string; kw: string; str: string }> = {
  graphite: { bg: "#121418", panel: "#171a1f", text: "#d3d7dd", accent: "#2ec5d3", kw: "#c79bff", str: "#9fd89a" },
  dusk: { bg: "#1b1f27", panel: "#20252e", text: "#c9cfd8", accent: "#7fb4c9", kw: "#b9a3d6", str: "#a9c79a" },
  hearth: { bg: "#1f1b18", panel: "#24201c", text: "#d8cfc2", accent: "#d9a55b", kw: "#d3a0b8", str: "#b3c68a" },
  classic: { bg: "#0e1116", panel: "#13171d", text: "#d0d4da", accent: "#36b3c4", kw: "#c792ea", str: "#a5d6a7" },
  glass: { bg: "#2a3340", panel: "#3a4352", text: "#e0e0e4", accent: "#b9e4f2", kw: "#c79bff", str: "#9fd89a" },
  liquid: { bg: "linear-gradient(135deg, #3d5fd6 0%, #8a3fb0 55%, #d9762c 100%)", panel: "rgba(255, 255, 255, 0.18)", text: "#f2f3f7", accent: "#f4f6fa", kw: "#ff9ac4", str: "#ffb0a3" },
  mist: { bg: "#eef1f4", panel: "#e6eaef", text: "#2c333d", accent: "#3f7f93", kw: "#7a4fa8", str: "#4b7a3a" },
  paper: { bg: "#f4efe6", panel: "#ece6db", text: "#3a332a", accent: "#9a6a1f", kw: "#8a4a7a", str: "#55782f" },
  light: { bg: "#ffffff", panel: "#f6f7f9", text: "#1a1e24", accent: "#0f7a89", kw: "#8839c4", str: "#1f7a3a" },
};

const THEME_CHOICES: { title: string; items: { id: Theme; name: string; note: string; look: string[] }[] }[] = [
  {
    title: "Dark",
    items: [
      { id: "graphite", name: "Graphite", note: "Charcoal, cyan accent", look: ["graphite"] },
      { id: "dusk", name: "Dusk", note: "Soft, cool slate", look: ["dusk"] },
      { id: "hearth", name: "Hearth", note: "Soft, warm; easy at night", look: ["hearth"] },
      { id: "classic", name: "Classic dark", note: "Deep and flat", look: ["classic"] },
      { id: "glass", name: "Frosted glass", note: "See-through window", look: ["glass"] },
      { id: "liquid", name: "Liquid glass", note: "Clear, floating, bends light", look: ["liquid"] },
    ],
  },
  {
    title: "Light",
    items: [
      { id: "mist", name: "Mist", note: "Soft, cool; pairs with Dusk", look: ["mist"] },
      { id: "paper", name: "Paper", note: "Soft, warm; pairs with Hearth", look: ["paper"] },
      { id: "light", name: "Light", note: "Bright and crisp", look: ["light"] },
    ],
  },
  {
    title: "Follow Windows (light by day, dark by night)",
    items: [
      { id: "system", name: "Light / Graphite", note: "Switches with Windows", look: ["light", "graphite"] },
      { id: "system-soft-cool", name: "Mist / Dusk", note: "Switches with Windows", look: ["mist", "dusk"] },
      { id: "system-soft-warm", name: "Paper / Hearth", note: "Switches with Windows", look: ["paper", "hearth"] },
    ],
  },
];

/** A tiny drawing of a theme: a side panel, a few lines of text and code, an accent button. Two halves for pairs. */
function ThemeSwatch({ looks }: { looks: string[] }) {
  return (
    <div class="ts-swatch" aria-hidden="true">
      {looks.map((name) => {
        const l = THEME_LOOKS[name];
        return (
          <div class="ts-half" key={name} style={{ background: l.bg }}>
            <div class="ts-panel" style={{ background: l.panel }} />
            <div class="ts-lines">
              <i style={{ background: l.kw, width: "38%" }} />
              <i style={{ background: l.text, width: "70%", opacity: 0.55 }} />
              <i style={{ background: l.str, width: "52%" }} />
              <i style={{ background: l.text, width: "44%", opacity: 0.55 }} />
              <b style={{ background: l.accent }} />
            </div>
          </div>
        );
      })}
    </div>
  );
}

/** Settings → Appearance: pick a theme, tint the glass, and customize any theme with a live preview. */
export function AppearanceSettings() {
  const theme = settings.value?.theme ?? "graphite";
  const custom = settings.value?.theme_custom ?? {};
  return (
    <div class="settings-form appearance">
      {/* built-in themes on the left, community themes beside them when the window is wide enough */}
      <div class="appearance-top">
      <div class="appearance-builtin">
      {THEME_CHOICES.map((g) => (
        <section key={g.title}>
          <div class="section-title">{g.title}</div>
          <div class="theme-cards" role="radiogroup" aria-label={g.title}>
            {g.items.map((t) => {
              const changed = t.look.some((x) => custom[x] && Object.keys(custom[x]).length);
              return (
                <button
                  key={t.id}
                  role="radio"
                  aria-checked={theme === t.id}
                  class={`theme-card ${theme === t.id ? "on" : ""}`}
                  onClick={() => void saveSettings({ theme: t.id })}
                >
                  <ThemeSwatch looks={t.look} />
                  <span class="theme-card-name">{t.name}{changed && <span class="theme-card-mod" title="You customized this theme"> • customized</span>}</span>
                  <span class="theme-card-note">{t.note}</span>
                </button>
              );
            })}
          </div>
        </section>
      ))}
      {theme === "glass" && (
        <section>
          <div class="section-title">Frosted glass</div>
          <FrostedGlassSettings />
        </section>
      )}
      {theme === "liquid" && (
        <section>
          <div class="section-title">Liquid glass</div>
          <LiquidGlassSettings />
        </section>
      )}
      </div>
      <aside class="appearance-community" aria-label="Community themes">
        <div class="appearance-community-inner">
          <div class="section-title">Community themes</div>
          <ThemeCatalog />
          <ThemeImport />
        </div>
      </aside>
      </div>
      <ThinkingSettings />
      <div class="section-title">Customize</div>
      <ThemeEditor key={theme} />
    </div>
  );
}

/** The Brave Search key, hidden unless shown, with a test that searches once with what is typed (not saved yet). */
function WebKey({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const [show, setShow] = useState(false);
  const [test, setTest] = useState<{ ok: boolean; text: string } | null>(null);
  const [testing, setTesting] = useState(false);
  const run = async () => {
    setTesting(true);
    setTest(null);
    try {
      setTest({ ok: true, text: await api.webTest(value.trim()) });
    } catch (e) {
      setTest({ ok: false, text: String(e) });
    } finally {
      setTesting(false);
    }
  };
  return (
    <>
      <label>Brave Search API key (optional)
        <div class="row">
          <input class="grow" type={show ? "text" : "password"} value={value} autoComplete="off" spellcheck={false}
            placeholder="Without a key, searches use DuckDuckGo"
            onInput={(e) => { onChange((e.target as HTMLInputElement).value.trim()); setTest(null); }} />
          <button type="button" onClick={() => setShow(!show)}>{show ? "Hide" : "Show"}</button>
          <button type="button" disabled={testing} onClick={() => void run()}>{testing ? "Testing…" : "Test"}</button>
        </div>
      </label>
      {test && <div class={`hint small ${test.ok ? "ok-text" : "warn-text"}`} role="status">{test.text}</div>}
      <div class="hint small">
        A key from brave.com/search/api gives steadier results (the free plan has a monthly limit). It is kept in Windows
        Credential Manager. Without one, searches use DuckDuckGo's results page, which can refuse many searches in a row.
      </div>
    </>
  );
}

export function AgentSettings() {
  const { s, set, listField, dirty, save, saving, reset } = useForm();
  const invalid =
    !Number.isFinite(s.temperature) || s.temperature < 0 || s.temperature > 2 ? "Temperature must be between 0 and 2." :
    !Number.isInteger(s.max_turns) || s.max_turns < 1 || s.max_turns > 500 ? "Max tool turns must be a whole number from 1 to 500." :
    "";
  return (
    <div class="settings-form">
      <div class="section-title">Notifications</div>
      <label class="toggle">
        {/* applied at once, outside the Save bar */}
        <input type="checkbox" checked={settings.value?.notify !== false} onChange={(e) => void saveSettings({ notify: (e.target as HTMLInputElement).checked })} />
        Notify me when a run finishes or needs my approval
      </label>
      <div class="hint small">Only while the app is in the background: a Windows notification and a flash on the taskbar.</div>
      <label class="toggle">
        <input type="checkbox" checked={settings.value?.bg_autorun !== false} onChange={(e) => void saveSettings({ bg_autorun: (e.target as HTMLInputElement).checked })} />
        When a background command ends, let the model continue on its own
      </label>
      <div class="hint small">
        The model can start long commands (builds, tests, servers) in the background. When one ends, its result goes into the chat and
        the model picks it up, if the chat is open and nothing else is running. Off: the result waits in the chat for your next message.
      </div>

      <div class="section-title">Engines</div>
      <label>Model folders (one per line)
        <textarea rows={3} placeholder={"D:\\models"} {...listField("model_dirs")} />
      </label>
      <label>llama-server (the program; the Runtimes tab can download one)
        <input value={s.llama_server} placeholder="Full path to llama-server"onInput={(e) => set("llama_server", (e.target as HTMLInputElement).value)} />
      </label>
      <label>PolyStrata folders (optional; several separated by ;)
        <input value={s.polystrata_dir} placeholder="Folder of your PolyStrata install (several: separate with ;)" onInput={(e) => set("polystrata_dir", (e.target as HTMLInputElement).value)} />
      </label>

      <div class="section-title">Agent</div>
      <div class="grid2">
        <label>Temperature
          <input type="number" step={0.1} min={0} max={2} value={s.temperature} onInput={(e) => set("temperature", Number((e.target as HTMLInputElement).value))} />
        </label>
        <label>Max tool turns
          <input type="number" min={1} max={500} value={s.max_turns} onInput={(e) => set("max_turns", Number((e.target as HTMLInputElement).value))} />
        </label>
      </div>
      <label>System prompt
        <textarea rows={5} value={s.system_prompt} onInput={(e) => set("system_prompt", (e.target as HTMLTextAreaElement).value)} />
      </label>
      <div class="hint">Project instructions (AGENTS.md, CLAUDE.md, .cursorrules…) in the workspace are added automatically.</div>
      <label class="toggle">
        <input type="checkbox" checked={s.code_map} onChange={(e) => set("code_map", (e.target as HTMLInputElement).checked)} />
        Code map: index the workspace's functions and classes
      </label>
      <div class="hint">
        The model gets a short overview of the most-used files and a code_map tool to look up where things are defined and used,
        instead of reading files to search. Python, JavaScript/TypeScript, Rust, Go, Java, C/C++ and C#.
      </div>

      <label class="toggle">
        <input type="checkbox" checked={s.verify_work} onChange={(e) => set("verify_work", (e.target as HTMLInputElement).checked)} />
        Check its own work: run the project's tests or type-check before finishing
      </label>
      <div class="hint">
        After the agent changes files and says it is done, Harness runs the project's own check (the type-check or tests of a
        JavaScript or TypeScript, Python, Rust or Go project, whichever is fast) as a step you can see, and the model reads the
        result and fixes what fails: at most twice a run. It asks the same permission as any command. A folder can name its own
        check on the first line of <code>.harness\check</code> (or <code>off</code>).
      </div>

      <div class="section-title">Web</div>
      <label class="toggle">
        <input type="checkbox" checked={s.web_tools !== false} onChange={(e) => set("web_tools", (e.target as HTMLInputElement).checked)} />
        Let the model search the web and read pages
      </label>
      <div class="hint">
        Adds web_search and web_fetch while tools are on, for documentation, error messages and anything newer than the model.
        They only read, so they don't ask first. Pages on this computer or your local network are never read.
      </div>
      <WebKey value={s.brave_key ?? ""} onChange={(v) => set("brave_key", v)} />
      <SaveBar dirty={dirty} saving={saving} invalid={invalid} onSave={() => void save()} onReset={reset} />
    </div>
  );
}

export function PermissionSettings() {
  const { s, set, listField, dirty, save, saving, reset } = useForm();
  const [caps, setCaps] = useState<SandboxCapabilities | null>(null);
  useEffect(() => { void api.sandboxCapabilities().then(setCaps).catch(() => setCaps(null)); }, []);
  const invalid =
    !Number.isInteger(s.shell_max_processes) || s.shell_max_processes < 0 || s.shell_max_processes > 100000 ? "Most processes must be a whole number from 0 to 100000 (0 = no limit)." :
    !Number.isInteger(s.shell_max_memory_mib) || s.shell_max_memory_mib < 0 || s.shell_max_memory_mib > 4194304 ? "Most memory must be a whole number of MiB from 0 to 4194304 (0 = no limit)." :
    "";
  return (
    <div class="settings-form">
      <label>Auto-run (commands in Agent mode; the switch under the message box changes it for this session, and Build sets Run everything)
        <select value={s.run_mode || (s.auto_approve ? "auto" : "allowlist")} onChange={(e) => set("run_mode", (e.target as HTMLSelectElement).value as RunMode)}>
          <option value="ask">Ask every time</option>
          <option value="allowlist">Use allowlist</option>
          <option value="auto">Run everything</option>
        </select>
      </label>
      <div class="hint">File edits inside the workspace never ask (Restore checkpoint undoes them). Dangerous commands always ask.</div>

      <div class="section-title">Protections</div>
      <label class="toggle">
        <input type="checkbox" checked={s.protect_external !== false} onChange={(e) => set("protect_external", (e.target as HTMLInputElement).checked)} />
        External-file protection: ask before anything outside the workspace (other folders, global installs, system settings)
      </label>
      <label class="toggle">
        <input type="checkbox" checked={s.protect_delete !== false} onChange={(e) => set("protect_delete", (e.target as HTMLInputElement).checked)} />
        File-deletion protection: ask before deleting files
      </label>
      <label class="toggle">
        <input type="checkbox" checked={s.protect_dotfiles !== false} onChange={(e) => set("protect_dotfiles", (e.target as HTMLInputElement).checked)} />
        Dotfile protection: ask before changing .env, .git, .vscode and other dotfiles
      </label>
      <label class="toggle">
        <input type="checkbox" checked={s.protect_mcp !== false} onChange={(e) => set("protect_mcp", (e.target as HTMLInputElement).checked)} />
        MCP tools protection: ask before MCP tools that can change things, even with Run everything
      </label>
      <label class="toggle">
        <input type="checkbox" checked={!!s.ask_file_edits} onChange={(e) => set("ask_file_edits", (e.target as HTMLInputElement).checked)} />
        Also ask before each file edit inside the workspace
      </label>

      <div class="section-title">Shell commands</div>
      <label>Run without asking (one prefix per line)
        <textarea rows={4} class="code-edit-sm" placeholder={"git status\nnpm test"} {...listField("shell_allow")} />
      </label>
      <label>Always refuse (one per line, matched anywhere in the command)
        <textarea rows={3} class="code-edit-sm" placeholder={"git push\nInvoke-WebRequest"} {...listField("shell_deny")} />
      </label>
      <div class="hint">Commands that chain others (<code>;</code> <code>&&</code> <code>|</code> <code>&gt;</code>) always ask, even when their start is on the list.</div>
      <label>Most processes a command may run at once (0 = no limit)
        <input type="number" min={0} max={100000} value={s.shell_max_processes} onInput={(e) => set("shell_max_processes", Number((e.target as HTMLInputElement).value))} />
      </label>
      <label>Most memory a command may use, MiB (0 = no limit)
        <input type="number" min={0} max={4194304} value={s.shell_max_memory_mib} onInput={(e) => set("shell_max_memory_mib", Number((e.target as HTMLInputElement).value))} />
      </label>
      <div class={`hint ${caps && !caps.process_limit ? "warn-text" : ""}`}>
        {caps === null ? "These limits stop a runaway command from using up the computer. " : caps.process_limit && caps.memory_limit
          ? "These limits stop a runaway command, and the programs it starts, from using up the computer. A value below 8 processes or 256 MiB is raised to that. "
          : "The limits are not enforced on this system yet, so changing them has no effect here. "}
        {caps?.confines_writes ? "Writes outside the workspace are blocked by the operating system." : "They are not a sandbox: a command can still read and write anything your account can. Keep commands on Ask every time for code you do not trust."}
      </div>

      <div class="section-title">Trusted tools</div>
      {(s.trusted ?? []).length === 0 ? (
        <div class="hint">None. Choose "Always allow … in this workspace" on an approval prompt to add one.</div>
      ) : (
        <div class="chiplist">
          {s.trusted.map((t) => (
            <span class="chip" key={t}>
              {t.replace("@", " in ")}
              <button class="x" aria-label={`Stop trusting ${t}`} onClick={() => set("trusted", s.trusted.filter((x) => x !== t))}>×</button>
            </span>
          ))}
        </div>
      )}
      <SaveBar dirty={dirty} saving={saving} invalid={invalid} onSave={() => void save()} onReset={reset} />
    </div>
  );
}
