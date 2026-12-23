import { useEffect, useState } from "preact/hooks";
import { api, fmtBytes } from "./api";
import type { MemInfo } from "./api";
import { fitVerdict, fmtCtx, loadChoices } from "./memfit";
import { PLAYWRIGHT, playwrightState, withPlaywright, type PlaywrightState } from "./playwrightConfig";
import {
  engine, loadError, loadModel, mcp, models, modelsLoading, refreshMcp, refreshModels, saveSettings, scanError,
  settings, unloadModel,
} from "./state";

import { Icon } from "./icons";
import { openLoadDialog } from "./loadDialogState";
import { PolySetupDialog, PolyVisionDialog } from "./PolySetup";
import { RemoteEndpoints } from "./ServerPanel";

const ENGINE_LABEL: Record<string, string> = { polystrata: "PolyStrata", llama: "llama.cpp", openai: "remote" };

/* ---------------- Models ---------------- */

export function ModelsPanel() {
  const [log, setLog] = useState<string[] | null>(null);
  const [setupFor, setSetupFor] = useState<{ id: string; name: string } | null>(null);
  const [visionFor, setVisionFor] = useState<{ id: string; name: string } | null>(null);
  const [mem, setMem] = useState<MemInfo | null>(null);
  const st = engine.value;
  // free memory changes when a model loads or unloads, and while other apps are used
  useEffect(() => {
    const read = () => void api.memInfo().then(setMem).catch(() => setMem(null));
    read();
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, [st.state, st.model_id, models.value]);
  useEffect(() => {
    if (log === null) return;
    const t = setInterval(() => void api.engineLog().then(setLog), 1500);
    return () => clearInterval(t);
  }, [log === null]);

  const setOverride = async (id: string, eng: string) => {
    const s = settings.value;
    if (!s) return;
    if (await saveSettings({ engine_overrides: { ...s.engine_overrides, [id]: eng } })) await refreshModels();
  };

  return (
    <div class="panel-body">
      <div class="row">
        <span class="section-title grow" style={{ margin: 0 }}>Library · {models.value.length}</span>
        <button class="icon-btn" title="Rescan model folders" aria-label="Rescan model folders" onClick={() => void refreshModels()} disabled={modelsLoading.value}>
          <span class={modelsLoading.value ? "spinning" : ""}><Icon name="refresh" /></span>
        </button>
        <button class={`icon-btn ${log !== null ? "on" : ""}`} title="Engine log" aria-label="Engine log" aria-pressed={log !== null} onClick={() => setLog(log === null ? [] : null)}>
          <Icon name="terminal" />
        </button>
      </div>
      {st.state === "error" && <div class="error">{st.error}</div>}
      {loadError.value && st.state !== "error" && <div class="error">{loadError.value}</div>}
      {log !== null && <pre class="log">{log.join("\n") || "(no output yet)"}</pre>}
      {scanError.value && <div class="error">{scanError.value}</div>}
      {modelsLoading.value && models.value.length === 0 && <div class="hint">Scanning model folders…</div>}
      {models.value.length === 0 && !modelsLoading.value && !scanError.value && (
        <div class="hint">No .gguf models found in {(settings.value?.model_dirs ?? []).join(", ")}. Add folders in Settings or download from the Hub tab.</div>
      )}
      {mem && (mem.vram_total > 0 || mem.ram_total > 0) && (
        <div class="hint mfree" title={mem.engine_vram || mem.engine_ram ? "Counts the loaded model's memory as free, because loading another one unloads it first" : undefined}>
          {mem.gpu ? `${mem.gpu}: ` : ""}
          {mem.vram_total > 0 && `${fmtBytes(mem.vram_free)} of ${fmtBytes(mem.vram_total)} VRAM`}
          {mem.vram_total > 0 && mem.ram_total > 0 && " and "}
          {mem.ram_total > 0 && `${fmtBytes(mem.ram_free)} of ${fmtBytes(mem.ram_total)} RAM`}
          {" free for a model"}
        </div>
      )}
      {models.value.length > 0 && (
        <div class="mtable" role="table" aria-label="Models">
          <div class="mrow mhead" role="row">
            <span role="columnheader">Model</span>
            <span role="columnheader">Size</span>
            <span role="columnheader">Context</span>
            <span role="columnheader">On this PC</span>
            <span role="columnheader">Engine</span>
            <span role="columnheader" aria-label="Actions" />
          </div>
          {models.value.map((m) => {
            const active = st.model_id === m.id && st.state !== "idle";
            const running = active && (st.state === "ready" || st.state === "loading");
            const s = settings.value;
            const cfg = s?.model_configs?.[m.id] ?? {};
            const ctx = (running && st.ctx) || (s ? loadChoices(m, m.engine, cfg, s).ctx : 0);
            const draft = models.value.find((x) => x.id === cfg.draft_model)?.size_bytes ?? 0;
            const fit = running
              ? { tone: st.state === "ready" ? "ok" : "warn", label: st.state === "ready" ? "Loaded" : "Loading…", detail: "" }
              : s ? fitVerdict(m, m.engine, cfg, s, mem, draft) : null;
            return (
              <div class={`mrow ${active ? "active" : ""}`} role="row" key={m.id}>
                <div class="m-name" role="cell">
                  <div class="menu-name ellipsis" title={m.name}>{m.name}</div>
                  <div class="menu-sub">
                    {m.quant}{m.moe ? " · MoE" : ""}
                    {m.mmproj ? <> · <span title="Reads images"><Icon name="eye" size={11} /></span></> : null}
                  </div>
                </div>
                <span class="m-size" role="cell">{fmtBytes(m.size_bytes)}</span>
                <span class="m-ctx" role="cell" title={ctx ? `${ctx.toLocaleString()} tokens` : "The context set in this model's PolyStrata profile"}>{ctx ? fmtCtx(ctx) : "Profile's"}</span>
                <div class={`m-fit ${fit?.tone ?? "none"}`} role="cell">
                  {fit && <div class="m-verdict">{fit.label}</div>}
                  {fit?.detail && <div class="menu-sub">{fit.detail}</div>}
                </div>
                <div class="m-engine" role="cell">
                  <select
                    class="mini"
                    value={m.engine}
                    onChange={(e) => void setOverride(m.id, (e.target as HTMLSelectElement).value)}
                    title="Engine that runs this model"
                    aria-label={`Engine for ${m.name}`}
                  >
                    <option value="polystrata" disabled={!m.profile}>{m.profile ? "PolyStrata" : "PolyStrata (not set up)"}</option>
                    <option value="llama">llama.cpp</option>
                  </select>
                  {m.moe && !m.profile && (
                    <button class="link-btn m-link" title="Set this model up for PolyStrata. If you already have a PolyStrata folder with it, add that folder in Settings → Agent" onClick={() => setSetupFor({ id: m.id, name: m.name })}>Set up PolyStrata</button>
                  )}
                  {m.profile && m.poly_vision === "can" && (
                    <button class="link-btn m-link" title="PolyStrata reads only text for this model. Set it up to read images too" onClick={() => setVisionFor({ id: m.id, name: m.name })}>Add image input</button>
                  )}
                </div>
                <div class="m-act" role="cell">
                  <button class="icon-btn" title="Load options (context, KV cache, GPU layers…)" aria-label={`Load options for ${m.name}`} onClick={() => openLoadDialog(m)}>
                    <Icon name="settings" />
                  </button>
                  {active ? (
                    <button class="icon-btn danger" title="Unload" aria-label={`Unload ${m.name}`} onClick={() => void unloadModel()}><Icon name="stop" /></button>
                  ) : (
                    <button class="icon-btn primary" title="Load" aria-label={`Load ${m.name}`} disabled={st.state === "loading"} onClick={() => void loadModel(m.id, m.engine)}><Icon name="play" /></button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}
      {visionFor && <PolyVisionDialog model={visionFor.id} name={visionFor.name} onClose={() => setVisionFor(null)} />}
      {setupFor && <PolySetupDialog model={setupFor.id} name={setupFor.name} onClose={() => setSetupFor(null)} />}
      <details class="fold">
        <summary>Remote endpoints</summary>
        <RemoteEndpoints />
      </details>
    </div>
  );
}

/* ---------------- MCP ---------------- */

/** Settings → MCP: the browser (Playwright) switch. It edits mcp.json for you; the editor below stays for everything else. */
function BrowserCard({ onSaved }: { onSaved: (text: string) => void }) {
  const [st, setSt] = useState<PlaywrightState>({ on: false, headless: true, isolated: true });
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [seen, setSeen] = useState("");
  useEffect(() => { void api.mcpGetConfig().then((c) => setSt(playwrightState(c))).catch((e) => setErr(String(e))); }, []);
  const server = mcp.value.find((s) => s.name === PLAYWRIGHT);

  // the latest saved config is edited, not the editor's text: unsaved edits there are not overwritten
  const apply = async (next: PlaywrightState) => {
    setBusy(true);
    setErr("");
    try {
      const cur = await api.mcpGetConfig();
      const preset = next.on ? await api.playwrightPreset(next.headless, next.isolated) : null;
      if (preset && typeof preset.detected === "string") setSeen(preset.detected);
      const out = withPlaywright(cur, preset);
      await api.mcpSaveConfig(out);
      onSaved(out);
      setSt(next);
      await refreshMcp();
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  const status = !st.on ? "off" : !server ? "…" : server.state === "ready" ? `running${server.pid ? ` (process ${server.pid})` : ""}` : server.state === "connecting" ? "starting…" : server.state === "error" ? "error" : "idle: starts when the agent asks";
  return (
    <div class="model browser-card">
      <div class="row">
        <div class="model-title grow">Browser (Playwright)</div>
        <span class={`pill ${server?.state === "ready" ? "ready" : server?.state === "error" ? "error" : server?.state === "connecting" ? "loading" : ""}`} aria-live="polite">{status}</span>
      </div>
      <div class="model-meta">Lets the agent open a web page it built and look at it: accessibility snapshot, screenshots, console messages and network requests. Nothing runs until the agent asks for it, and it stops after {server?.idle_minutes || 10} idle minutes.</div>
      <label class="toggle">
        <input type="checkbox" checked={st.on} disabled={busy} onChange={(e) => void apply({ ...st, on: (e.target as HTMLInputElement).checked })} />
        Allow the agent to use a browser
      </label>
      {st.on && (
        <>
          <label class="toggle">
            <input type="checkbox" checked={st.headless} disabled={busy} onChange={(e) => void apply({ ...st, headless: (e.target as HTMLInputElement).checked })} />
            Headless (no window; works without a display)
          </label>
          <label class="toggle">
            <input type="checkbox" checked={st.isolated} disabled={busy} onChange={(e) => void apply({ ...st, isolated: (e.target as HTMLInputElement).checked })} />
            Isolated profile (a fresh in-memory profile: no cookies or logins carry over)
          </label>
          {server?.state === "ready" && <div class="row"><button disabled={busy} onClick={() => void api.mcpStop(PLAYWRIGHT).then(refreshMcp)}>Stop now</button></div>}
        </>
      )}
      <div class="hint small">
        Needs Node.js (<code>npx</code>). It uses the Edge or Chrome you have installed{seen ? ` (found: ${seen})` : ""}, so nothing is downloaded. No site limits are set: it can open localhost pages and any website. A tool that runs code inside the page always asks first.
      </div>
      {err && <div class="error small" role="alert">{err}</div>}
    </div>
  );
}

export function McpPanel() {
  const [text, setText] = useState("");
  const [msg, setMsg] = useState("");
  const [editing, setEditing] = useState(false);
  useEffect(() => { void api.mcpGetConfig().then(setText).catch((e) => setMsg(String(e))); }, []);
  const jsonErr = (() => {
    if (!editing || !text.trim()) return "";
    try {
      const v = JSON.parse(text) as { mcpServers?: unknown };
      return v && typeof v.mcpServers === "object" && v.mcpServers !== null ? "" : 'The config needs an "mcpServers" object.';
    } catch (e) {
      return `Invalid JSON: ${(e as Error).message}`;
    }
  })();

  const save = async () => {
    try {
      await api.mcpSaveConfig(text);
      setMsg("Saved. Reconnecting…");
      setEditing(false);
    } catch (e) {
      setMsg(String(e));
    }
  };
  const example = `{
  "mcpServers": {
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "D:\\\\some\\\\folder"]
    },
    "remote": { "url": "https://example.com/mcp", "headers": { "Authorization": "Bearer ..." } }
  }
}`;
  return (
    <div class="panel-body">
      <BrowserCard onSaved={(c) => { if (!editing) setText(c); }} />
      <div class="row">
        <button onClick={() => setEditing(!editing)}>{editing ? "Close editor" : "Edit config"}</button>
        <button onClick={() => void api.mcpReload().then(refreshMcp)}>Reconnect</button>
      </div>
      {editing && (
        <>
          <textarea class="code-edit" aria-label="MCP config (JSON)" aria-invalid={!!jsonErr} value={text} spellcheck={false} onInput={(e) => setText((e.target as HTMLTextAreaElement).value)} />
          {jsonErr && <div class="error small" role="alert">{jsonErr}</div>}
          <div class="row">
            <button class="primary" disabled={!!jsonErr} onClick={() => void save()}>Save</button>
            <button onClick={() => setText(example)}>Insert example</button>
          </div>
        </>
      )}
      {msg && <div class="hint">{msg}</div>}
      {mcp.value.length === 0 && <div class="hint">No MCP servers configured. Use the standard <code>mcpServers</code> format (same as Claude Desktop / Cursor).</div>}
      {mcp.value.map((s) => (
        <div class="model" key={s.name}>
          <div class="row">
            <div class="model-title grow">{s.name}</div>
            <span class={`pill ${s.state === "ready" ? "ready" : s.state === "error" ? "error" : s.state === "idle" || s.state === "disabled" ? "" : "loading"}`}>{s.state}</span>
          </div>
          <div class="model-meta">{s.transport}{s.lazy ? " · optional: starts when the agent asks" : ""}{s.tools.length ? ` · ${s.tools.length} tools` : ""}</div>
          {s.error && <div class="error small">{s.error}</div>}
          {s.tools.length > 0 && (
            <details>
              <summary>Tools</summary>
              <ul class="toollist">{s.tools.map((t) => <li key={t.name} title={t.description}><b>{t.name}</b> {t.description.slice(0, 80)}</li>)}</ul>
            </details>
          )}
        </div>
      ))}
    </div>
  );
}
