// Settings → Appearance: community themes. Browse the colour themes on Open VSX and apply one with a click,
// or import a theme file. Either way the theme becomes your customization of a built-in theme of the same kind.
import { useEffect, useRef, useState } from "preact/hooks";
import { api } from "./api";
import type { CatalogEntry, Theme } from "./api";
import { saveSettings, settings, toast } from "./state";
import { importThemeFile } from "./themeImport";
import type { ImportedTheme } from "./themeImport";
import { confirmDialog } from "./ui/Confirm";

const LIGHT_THEMES = new Set(["light", "mist", "paper"]);
const LABELS: Record<string, string> = { graphite: "Graphite", light: "Light", mist: "Mist", paper: "Paper", dusk: "Dusk", hearth: "Hearth", classic: "Classic dark" };

/**
 * Apply an imported theme on top of a built-in one of the same kind: the current theme if it matches (dark or
 * light), otherwise Graphite or Light. Asks before replacing changes you made yourself.
 */
export async function applyImportedTheme(t: ImportedTheme, from = ""): Promise<boolean> {
  const current = document.documentElement.dataset.theme ?? "graphite";
  const fits = current !== "glass" && current !== "liquid" && LIGHT_THEMES.has(current) === (t.kind === "light");
  const base = fits ? current : t.kind === "light" ? "light" : "graphite";
  const all = settings.value?.theme_custom ?? {};
  const label = LABELS[base] ?? base;
  const mine = all[base] ?? {};
  const had = Object.keys(mine).filter((k) => !k.startsWith("_")).length;
  // replacing one imported theme with another needs no question; replacing your own edits does
  if (had && !mine._name && !(await confirmDialog({ title: `Replace your changes to ${label}?`, body: `"${t.name}" replaces your ${had} change${had === 1 ? "" : "s"} to this theme. Copy them first (Copy theme) if you want to keep them.`, confirm: "Replace", danger: true }))) return false;
  const ok = await saveSettings({ theme: base as Theme, theme_custom: { ...all, [base]: { ...t.colors, _name: t.name, ...(from ? { _from: from } : {}) } } });
  if (ok) toast(`"${t.name}" applied, on top of ${label}. Adjust any colour under Customize.`, "success");
  return !!ok;
}

/** The themes in a package that has several (dark, light, variants): pick one. */
function ThemeChoices({ list, onPick, onCancel }: { list: ImportedTheme[]; onPick: (t: ImportedTheme) => void; onCancel: () => void }) {
  return (
    <div class="import-choices" role="group" aria-label="Themes in this package">
      <div class="hint small">This package has {list.length} themes. Pick one:</div>
      <div class="import-list">
        {list.map((t) => (
          <button key={t.name} class="import-choice" onClick={() => onPick(t)}>
            <span class="import-dots" aria-hidden="true">
              {["bg", "text", "accent", "syn-kw", "syn-str"].map((k) => <i key={k} style={{ background: t.colors[k] ?? "transparent" }} />)}
            </span>
            <span class="grow">{t.name}</span>
            <span class="hint small">{t.kind}</span>
          </button>
        ))}
      </div>
      <button class="chip-btn" onClick={onCancel}>Cancel</button>
    </div>
  );
}

/** Import a VS Code theme (.json or .vsix) or a Base16 scheme (.yaml) from a file. */
export function ThemeImport() {
  const input = useRef<HTMLInputElement>(null);
  const [choices, setChoices] = useState<ImportedTheme[]>([]);
  const [busyReading, setBusyReading] = useState(false);

  const onFile = async (f: File) => {
    setBusyReading(true);
    try {
      const list = await importThemeFile(f.name, await f.arrayBuffer());
      if (list.length === 1) await applyImportedTheme(list[0]);
      else setChoices(list);
    } catch (e) {
      toast(`Could not import ${f.name}: ${e instanceof Error ? e.message : String(e)}`, "error");
    } finally {
      setBusyReading(false);
    }
  };

  return (
    <div class="theme-import">
      <div class="row">
        <button onClick={() => input.current?.click()} disabled={busyReading}>{busyReading ? "Reading…" : "Import theme file…"}</button>
        <span class="hint small">
          A VS Code colour theme (<code>.json</code> or a whole <code>.vsix</code> package), or a Base16 scheme (<code>.yaml</code>).
        </span>
      </div>
      <input ref={input} type="file" hidden accept=".json,.jsonc,.vsix,.zip,.yaml,.yml"
        onChange={(e) => {
          const el = e.currentTarget as HTMLInputElement;
          const f = el.files?.[0];
          el.value = "";
          if (f) void onFile(f);
        }} />
      {choices.length > 0 && <ThemeChoices list={choices} onPick={(t) => { setChoices([]); void applyImportedTheme(t); }} onCancel={() => setChoices([])} />}
    </div>
  );
}

const count = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1).replace(/\.0$/, "")}M` : n >= 1e3 ? `${Math.round(n / 1e3)}k` : String(n));

/** The colour themes on Open VSX, most downloaded first, with search. One click downloads and applies. */
export function ThemeCatalog() {
  const [query, setQuery] = useState("");
  const [entries, setEntries] = useState<CatalogEntry[]>([]);
  const [total, setTotal] = useState(0);
  // the registry's own position: some results (icon themes) are left out, so it runs ahead of entries.length
  const [offset, setOffset] = useState(0);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [installing, setInstalling] = useState("");
  // a package with several themes: its entry, and the themes to pick from
  const [choices, setChoices] = useState<{ id: string; list: ImportedTheme[] } | null>(null);
  const seq = useRef(0);
  // the catalog package the current theme came from
  const inUse = settings.value?.theme_custom?.[document.documentElement.dataset.theme ?? ""]?._from;

  const load = async (q: string, from: number) => {
    const my = ++seq.current;
    setLoading(true);
    setError("");
    try {
      const page = await api.themeCatalog(q, from);
      if (my !== seq.current) return;
      setTotal(page.total);
      setOffset(from + 24);
      setEntries((old) => (from === 0 ? page.entries : [...old, ...page.entries.filter((e) => !old.some((o) => o.id === e.id))]));
    } catch (e) {
      if (my === seq.current) setError(e instanceof Error ? e.message : String(e));
    } finally {
      if (my === seq.current) setLoading(false);
    }
  };

  // search as you type, after a short pause
  useEffect(() => {
    const t = setTimeout(() => void load(query, 0), query ? 350 : 0);
    return () => clearTimeout(t);
  }, [query]);

  const install = async (e: CatalogEntry) => {
    setInstalling(e.id);
    setChoices(null);
    try {
      const buf = await api.themeDownload(e.download);
      const list = await importThemeFile(`${e.id}.vsix`, buf);
      if (list.length === 1) await applyImportedTheme(list[0], e.id);
      else setChoices({ id: e.id, list });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      toast(/no colour themes|no colours/i.test(msg) ? `"${e.name}" has no colour theme (it may be an icon theme).` : `Could not install "${e.name}": ${msg}`, "error");
    } finally {
      setInstalling("");
    }
  };

  return (
    <div class="theme-catalog">
      <div class="row catalog-search">
        <input type="search" placeholder="Search themes: dracula, nord, catppuccin, light…" value={query} aria-label="Search themes"
          onInput={(ev) => setQuery((ev.target as HTMLInputElement).value)} />
        <span class="hint small">From Open VSX (open-vsx.org), the open registry of VS Code extensions</span>
      </div>
      {error && (
        <div class="catalog-error">
          <span>{error}</span>
          <button class="chip-btn" onClick={() => void load(query, 0)}>Try again</button>
        </div>
      )}
      <div class="catalog-grid" aria-busy={loading}>
        {entries.map((e) => (
          <div class={`catalog-card ${choices?.id === e.id ? "open" : ""}`} key={e.id}>
            <div class="catalog-head">
              {e.icon ? <img class="catalog-icon" src={e.icon} alt="" /> : <span class="catalog-icon none" aria-hidden="true">{e.name.slice(0, 1)}</span>}
              <div class="catalog-title">
                <span class="catalog-name" title={e.name}>{e.name}</span>
                <span class="hint small">{e.publisher} · {count(e.downloads)} downloads</span>
              </div>
            </div>
            <div class="catalog-desc" title={e.description}>{e.description || " "}</div>
            <div class="row">
              {inUse === e.id && <span class="badge">in use</span>}
              <span class="spacer" />
              <button class="primary small" disabled={!!installing} onClick={() => void install(e)}>
                {installing === e.id ? "Installing…" : "Use"}
              </button>
            </div>
            {choices?.id === e.id && (
              <ThemeChoices list={choices.list} onPick={(t) => { setChoices(null); void applyImportedTheme(t, e.id); }} onCancel={() => setChoices(null)} />
            )}
          </div>
        ))}
        {loading && !entries.length && Array.from({ length: 6 }, (_, i) => <div class="catalog-card skeleton" key={`s${i}`} />)}
      </div>
      {!loading && !error && !entries.length && <div class="hint">No colour themes match “{query}”.</div>}
      {offset < total && entries.length > 0 && (
        <div class="row catalog-more">
          <button onClick={() => void load(query, offset)} disabled={loading}>{loading ? "Loading…" : "Show more"}</button>
        </div>
      )}
    </div>
  );
}
