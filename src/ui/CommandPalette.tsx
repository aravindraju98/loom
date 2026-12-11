import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { api } from "../api";
import { attachFromPalette, buildCommands, closePalette, commandMatch, commandText, openFileList, openFromPalette, palette, parseQuery } from "../commands";
import type { Command } from "../commands";
import { fuzzyMatchPath, highlight, rank } from "../fuzzy";
import type { Match } from "../fuzzy";
import { Icon } from "../icons";
import type { IconName } from "../icons";
import { errText, settings, toast } from "../state";
import { FileIcon } from "../workbench/fileIcons";

interface Row {
  id: string;
  title: string;
  detail?: string;
  keys?: string;
  group?: string;
  current?: boolean;
  /** file rows: the name drives the icon */
  file?: string;
  match: Match;
  run: () => unknown;
  alt?: Command["alt"];
}

const GROUP_ICON: Record<string, IconName> = {
  Chat: "chat", View: "sidebar", Mode: "infinity", "Auto-run": "shield", Thinking: "bulb", Model: "cube",
  Folder: "folder", Message: "paperclip", Checkpoint: "restore", Settings: "settings", Help: "book",
};

const baseName = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;

/** Text with the matched letters picked out. */
function Hit({ text, positions }: { text: string; positions: number[] }) {
  if (positions.length === 0) return <>{text}</>;
  return (
    <>
      {highlight(text, positions).map((s, i) => (s.hit ? <mark key={i} class="pal-hit">{s.text}</mark> : <span key={i}>{s.text}</span>))}
    </>
  );
}

/** The command palette: files (Ctrl+P), commands (Ctrl+Shift+P, or ">" in the box), files to attach ("@"). */
export function CommandPalette() {
  const open = palette.value;
  // a new key at every opening: it starts with an empty selection and the query it was opened with
  return open ? <Palette key={open.id} initial={open.query} /> : null;
}

function Palette({ initial }: { initial: string }) {
  const [query, setQuery] = useState(initial);
  const [sel, setSel] = useState(0);
  const [found, setFound] = useState<{ path: string; rel: string }[] | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const { mode, text } = parseQuery(query);
  const hasWorkspace = !!settings.value?.workspace;
  // what can be done is worked out once per opening: it does not change while you type
  const commands = useMemo(() => buildCommands(), []);
  const openFiles = useMemo(() => openFileList(), []);

  // put the cursor in the box, and give focus back when closing, unless a command already moved it (to the message box)
  useEffect(() => {
    const prev = document.activeElement as HTMLElement | null;
    input.current?.focus();
    input.current?.setSelectionRange(initial.length, initial.length);
    // Escape closes it wherever the focus is (a click on the footer or the scrollbar can take it out of the box)
    const onEsc = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      closePalette();
    };
    document.addEventListener("keydown", onEsc, true);
    return () => {
      document.removeEventListener("keydown", onEsc, true);
      const a = document.activeElement;
      if (!a || a === document.body || root.current?.contains(a)) prev?.focus?.();
    };
  }, []);

  // files come from the backend as you type
  useEffect(() => {
    if (mode === "commands" || !hasWorkspace || (mode === "files" && !text)) {
      setFound(null);
      return;
    }
    let alive = true;
    const t = setTimeout(() => {
      void api.fsFind(text, 40).then((r) => alive && setFound(r)).catch(() => alive && setFound([]));
    }, text ? 70 : 0);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [mode, text, hasWorkspace]);

  const rows = useMemo((): Row[] => {
    if (mode === "commands") {
      return rank(commands, text, commandText, 60, commandMatch).map(({ item: c, match }) => ({
        id: c.id, title: c.title, detail: c.detail, keys: c.keys, group: c.group, current: c.current, run: c.run, alt: c.alt,
        // only the title is drawn with highlights: letters matched in the group or the detail are not shown
        match: { score: match.score, positions: match.positions.filter((p) => p < c.title.length) },
      }));
    }
    const pick = (path: string) => (mode === "attach" ? () => attachFromPalette(path) : () => openFromPalette(path));
    const list = mode === "files" && !text ? openFiles : found ?? [];
    return rank(list, text, (f) => f.rel, 40, fuzzyMatchPath).map(({ item: f, match }) => ({
      id: f.path, title: baseName(f.rel), detail: f.rel.slice(0, Math.max(0, f.rel.length - baseName(f.rel).length)).replace(/\/$/, ""), file: baseName(f.rel),
      group: mode === "files" && !text ? "Open files" : undefined,
      // matched letters in the path are shown on the title when they fall in the name, else on the folder
      match: { score: match.score, positions: match.positions.map((p) => p - (f.rel.length - baseName(f.rel).length)).filter((p) => p >= 0) },
      run: pick(f.path),
    }));
  }, [mode, text, commands, found, openFiles]);

  useEffect(() => setSel(0), [query, rows.length === 0]);
  useEffect(() => {
    document.getElementById(`pal-opt-${sel}`)?.scrollIntoView({ block: "nearest" });
  }, [sel, rows]);

  const go = async (r: Row | undefined, alt: boolean) => {
    if (!r) return;
    closePalette();
    try {
      await (alt && r.alt ? r.alt.run() : r.run());
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  const onKey = (e: KeyboardEvent) => {
    const n = rows.length;
    const move = (d: number) => {
      e.preventDefault();
      if (n) setSel((s) => (s + d + n) % n);
    };
    if (e.key === "ArrowDown") move(1);
    else if (e.key === "ArrowUp") move(-1);
    else if (e.key === "PageDown") (e.preventDefault(), n && setSel((s) => Math.min(n - 1, s + 8)));
    else if (e.key === "PageUp") (e.preventDefault(), n && setSel((s) => Math.max(0, s - 8)));
    else if (e.key === "Home" && (e.ctrlKey || !query)) (e.preventDefault(), setSel(0));
    else if (e.key === "End" && (e.ctrlKey || !query)) (e.preventDefault(), setSel(Math.max(0, n - 1)));
    else if (e.key === "Enter") {
      e.preventDefault();
      void go(rows[sel], e.altKey);
    } else if (e.key === "Tab") e.preventDefault(); // the box keeps focus: the arrows move
  };

  const placeholder = mode === "commands" ? "Run a command…" : mode === "attach" ? "Pick a file to attach to your message…" : "Find a file by name…";
  const current = rows[sel];
  const empty = rows.length === 0;
  let emptyText = "";
  if (empty) {
    if (mode !== "commands" && !hasWorkspace) emptyText = "No folder is open. Open one with Ctrl+O, or type > for commands.";
    else if (mode !== "commands" && !text) emptyText = mode === "attach" ? "Type part of a file's name." : "Type part of a file's name, or > for commands.";
    else if (mode !== "commands" && found === null) emptyText = "Searching…";
    else emptyText = `Nothing matches “${text}”.`;
  }

  return (
    <div class="pal-bg" onMouseDown={(e) => e.target === e.currentTarget && closePalette()}>
      <div
        class="palette"
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        ref={root}
        // a click anywhere in it leaves the focus in the box, so typing and the arrows keep working
        onMouseDown={(e) => e.target !== input.current && e.preventDefault()}
      >
        <div class="pal-input">
          <Icon name={mode === "commands" ? "terminal" : mode === "attach" ? "paperclip" : "search"} size={16} />
          <input
            ref={input}
            value={query}
            placeholder={placeholder}
            spellcheck={false}
            autocomplete="off"
            role="combobox"
            aria-label={placeholder}
            aria-expanded={!empty}
            aria-controls="pal-list"
            aria-autocomplete="list"
            aria-activedescendant={empty ? undefined : `pal-opt-${sel}`}
            onInput={(e) => setQuery((e.target as HTMLInputElement).value)}
            onKeyDown={onKey}
          />
        </div>
        <div class="pal-list" id="pal-list" role="listbox" aria-label="Results">
          {rows.map((r, i) => (
            <div key={r.id}>
              {r.group && (i === 0 || rows[i - 1].group !== r.group) && mode === "commands" && !text && <div class="pal-group" aria-hidden="true">{r.group}</div>}
              {r.group === "Open files" && i === 0 && <div class="pal-group" aria-hidden="true">Open files</div>}
              <div
                id={`pal-opt-${i}`}
                role="option"
                aria-selected={i === sel}
                class={`pal-row ${i === sel ? "on" : ""}`}
                onMouseMove={() => i !== sel && setSel(i)}
                onMouseDown={(e) => e.preventDefault()}
                onClick={(e) => void go(r, e.altKey)}
              >
                <span class="pal-ico">
                  {r.file ? <FileIcon name={r.file} size={15} /> : <Icon name={GROUP_ICON[r.group ?? ""] ?? "zap"} size={15} />}
                </span>
                <span class="pal-title"><Hit text={r.title} positions={r.match.positions} /></span>
                {r.detail && <span class="pal-detail ellipsis">{r.detail}</span>}
                <span class="spacer" />
                {r.current && <span class="pal-cur" title="In force now"><Icon name="check" size={13} /></span>}
                {r.group && mode === "commands" && text && <span class="pal-tag">{r.group}</span>}
                {r.keys && <kbd>{r.keys}</kbd>}
              </div>
            </div>
          ))}
          {empty && <div class="pal-empty">{emptyText}</div>}
        </div>
        <div class="pal-foot" aria-hidden="true">
          <span><kbd>↑</kbd><kbd>↓</kbd> move</span>
          <span><kbd>Enter</kbd> {mode === "commands" ? "run" : mode === "attach" ? "attach" : "open"}</span>
          {current?.alt && <span><kbd>Alt</kbd>+<kbd>Enter</kbd> {current.alt.label}</span>}
          <span class="spacer" />
          {mode === "files" ? <span>Type <kbd>&gt;</kbd> for commands, <kbd>@</kbd> to attach</span> : <span><kbd>Esc</kbd> close</span>}
        </div>
        <div class="sr-only" role="status">{empty ? emptyText : `${rows.length} result${rows.length === 1 ? "" : "s"}`}</div>
      </div>
    </div>
  );
}
