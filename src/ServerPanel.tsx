import { useEffect, useState } from "preact/hooks";
import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { api } from "./api";
import type { KvDiskInfo, Provider, Settings } from "./api";
import { fmtBytes } from "./api";
import { changedFields, engine, errText, loadError, loadModel, saveSettings, settings, toast, unloadModel } from "./state";

const copy = (t: string) => void navigator.clipboard.writeText(t);

/* ---------------- Server tab: hosting options ---------------- */

export function ServerPanel() {
  const cur = settings.value;
  const [orig, setOrig] = useState<Settings | null>(cur ? { ...cur } : null);
  const [s, setS] = useState<Settings | null>(cur ? { ...cur } : null);
  const [saved, setSaved] = useState(false);
  if (!s || !cur || !orig) return <div class="panel-body hint">Loading…</div>;
  const save = async () => {
    if (await saveSettings(changedFields(orig, s))) {
      setOrig({ ...s });
      setSaved(true);
    }
  };
  const set = <K extends keyof Settings>(k: K, v: Settings[K]) => {
    setS({ ...s, [k]: v });
    setSaved(false);
  };
  const num = (e: Event) => Number((e.target as HTMLInputElement).value);
  const txt = (e: Event) => (e.target as HTMLInputElement | HTMLSelectElement).value;

  const st = engine.value;
  const local = st.state === "ready" && st.engine !== "openai";
  const host = cur.serve_on_network ? "<this-pc-ip>" : "127.0.0.1";
  const url = local ? `http://${host}:${st.port}/v1` : "";
  const curl = local
    ? `curl ${url}/chat/completions${cur.api_key ? ` -H "Authorization: Bearer ${cur.api_key}"` : ""} -H "Content-Type: application/json" -d "{\\"model\\":\\"${st.engine === "polystrata" ? "strata" : st.model_name}\\",\\"messages\\":[{\\"role\\":\\"user\\",\\"content\\":\\"hi\\"}]}"`
    : "";

  return (
    <div class="panel-body">
      <div class="section-title">OpenAI-compatible server</div>
      {local ? (
        <div class="endpoint">
          <div class="row">
            <code class="grow ellipsis" title={url}>{url}</code>
            <button onClick={() => copy(url)}>Copy</button>
          </div>
          <div class="hint">Running {st.model_name} on {st.engine === "polystrata" ? "PolyStrata" : "llama.cpp"}. Use any OpenAI client with this base URL{cur.api_key ? " and your API key" : ""}.</div>
          <div class="row"><button onClick={() => copy(curl)}>Copy curl example</button></div>
        </div>
      ) : st.state === "ready" ? (
        <div class="hint">A remote endpoint is active, so nothing is being hosted. Load a local model to host it.</div>
      ) : (
        <div class="hint">Load a model (Models tab) and its OpenAI-compatible server starts on the port below.</div>
      )}

      <label class="toggle">
        <input type="checkbox" checked={s.serve_on_network} onChange={(e) => set("serve_on_network", (e.target as HTMLInputElement).checked)} />
        Serve on the local network (0.0.0.0)
      </label>
      {s.serve_on_network && s.api_key.trim().length < 8 && (
        <div class="error small">Serving on the network requires an API key of at least 8 characters; the model won't start without one.</div>
      )}
      <label>API key {s.serve_on_network ? "(required)" : "(optional)"}
        <input type="password" autoComplete="off" placeholder="none" value={s.api_key} onInput={(e) => set("api_key", txt(e))} />
      </label>
      <div class="grid2">
        <label>PolyStrata port
          <input type="number" min={1} max={65535} value={s.poly_port} onInput={(e) => set("poly_port", num(e))} />
        </label>
        <label>llama.cpp port
          <input type="number" min={1} max={65535} value={s.llama_port} onInput={(e) => set("llama_port", num(e))} />
        </label>
      </div>

      <div class="section-title">llama.cpp options</div>
      <div class="grid2">
        <label>Context length
          <input type="number" min={1024} step={1024} value={s.ctx} onInput={(e) => set("ctx", num(e))} />
        </label>
        <label>GPU layers (-1 = auto fit)
          <input type="number" min={-1} value={s.gpu_layers} onInput={(e) => set("gpu_layers", num(e))} />
        </label>
        <label>Flash attention
          <select value={s.flash_attn} onChange={(e) => set("flash_attn", txt(e) as Settings["flash_attn"])}>
            <option value="auto">auto</option><option value="on">on</option><option value="off">off</option>
          </select>
        </label>
        <label>Parallel slots (0 = default)
          <input type="number" min={0} value={s.parallel} onInput={(e) => set("parallel", num(e))} />
        </label>
        <label>KV cache K
          <select value={s.cache_type_k} onChange={(e) => set("cache_type_k", txt(e))}>
            {["", "f16", "bf16", "q8_0", "q5_0", "q4_0"].map((t) => <option value={t}>{t || "default (q8_0)"}</option>)}
          </select>
        </label>
        <label>KV cache V
          <select value={s.cache_type_v} onChange={(e) => set("cache_type_v", txt(e))}>
            {["", "f16", "bf16", "q8_0", "q5_0", "q4_0"].map((t) => <option value={t}>{t || (s.flash_attn === "off" ? "default (f16, flash attention is off)" : "default (q8_0)")}</option>)}
          </select>
        </label>
      </div>
      <label>Extra llama-server arguments
        <input placeholder="--n-cpu-moe 20 --threads 8" value={s.llama_extra_args} onInput={(e) => set("llama_extra_args", txt(e))} />
      </label>
      <div class="hint">PolyStrata models use their own profile for context and offload; only host, port and API key apply to them.</div>

      <KvDiskSection s={s} set={set} savedKey={JSON.stringify([orig.kv_disk, orig.kv_disk_dir, orig.kv_disk_max_gb])} />

      <div class="row">
        <button class="primary" onClick={() => void save()}>Save</button>
        {saved && <span class="hint">Saved. Applies the next time a model is loaded.</span>}
      </div>
    </div>
  );
}

/* ---------------- Prompt cache on disk ---------------- */

/**
 * Keep the engine's prompt cache on disk, in the open folder's .harness\kvcache, so a long chat isn't read again after a
 * reload. Auto keeps it off on an SSD (write wear) and on for a hard disk when that is faster than reading the prompt
 * again. It adds nothing to the context.
 */
function KvDiskSection({ s, set, savedKey }: { s: Settings; set: <K extends keyof Settings>(k: K, v: Settings[K]) => void; savedKey: string }) {
  const [info, setInfo] = useState<KvDiskInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const load = () => void api.kvDiskInfo().then(setInfo).catch(() => setInfo(null));
  // the info describes the saved settings (and the open folder): fetched again after a save
  useEffect(load, [savedKey, s.workspace]);
  const unsaved = savedKey !== JSON.stringify([s.kv_disk, s.kv_disk_dir, s.kv_disk_max_gb]);
  const choose = async () => {
    const picked = await pickFolder({ directory: true, multiple: false, title: "Folder for the prompt cache" }).catch(() => null);
    if (typeof picked === "string") set("kv_disk_dir", picked);
  };
  const clear = async () => {
    setBusy(true);
    try {
      const freed = await api.kvDiskClear();
      toast(freed ? `Deleted the saved prompt cache (${fmtBytes(freed)}).` : "There was no saved prompt cache.", "info");
      load();
    } catch (e) {
      toast(errText(e), "error");
    }
    setBusy(false);
  };
  const driveText = info ? (info.drive === "ssd" ? "an SSD" : info.drive === "hdd" ? "a hard disk" : "a drive of unknown kind") : "";
  return (
    <>
      <div class="section-title">Prompt cache on disk</div>
      <div class="hint">
        Saves each long chat's prompt cache in the open folder (.harness\kvcache\slots), so when you open the chat again,
        even after closing the app, the model goes on from it instead of reading the whole chat again. A chat is saved
        after a reply once it has grown by about 4,000 tokens, and when the model is unloaded or the app closes. Deleting
        a chat deletes its saved cache. This is the default: each chat can choose for itself (the lightning icon in its
        header: save, never save, or follow this). It adds nothing to the model's context: it only uses disk space and
        disk writes.
      </div>
      <div class="grid2">
        <label>Default for chats
          <select value={s.kv_disk || "auto"} onChange={(e) => set("kv_disk", (e.target as HTMLSelectElement).value)}>
            <option value="auto">Auto: off on an SSD, on for a hard disk when faster</option>
            <option value="on">On{info?.drive === "ssd" ? " (not recommended on an SSD: write wear)" : ""}</option>
            <option value="off">Off</option>
          </select>
        </label>
        <label>Most it may use (GB)
          <input type="number" min={1} max={2000} value={s.kv_disk_max_gb} onInput={(e) => set("kv_disk_max_gb", Math.max(1, Number((e.target as HTMLInputElement).value) || 1))} />
        </label>
      </div>
      <label>Folder
        <div class="row">
          <input class="grow" placeholder="the open folder's .harness\kvcache (default)" value={s.kv_disk_dir} onInput={(e) => set("kv_disk_dir", (e.target as HTMLInputElement).value)} />
          <button onClick={() => void choose()}>Choose…</button>
          {s.kv_disk_dir && <button onClick={() => set("kv_disk_dir", "")}>Default</button>}
        </div>
      </label>
      {info && (
        <div class={`kv-status ${info.decision.on ? "on" : ""}`} role="status">
          <div>
            <b>{info.decision.on ? "On" : "Off"}</b>
            {unsaved ? " (for the saved settings: save to apply your changes)" : ""} · {info.dir} is on {driveText}
            {info.drive_name ? ` (${info.drive_name})` : ""}.
          </div>
          <div class="hint small">{info.decision.reason}</div>
          <div class="hint small">
            It follows the folder open when a model loads; open another folder and reload the model to use that folder's cache.
            Each file is for one chat and one model with its settings. It is kept out of git and out of the agent's file searches.
          </div>
          <div class="row small">
            <span class="hint grow">
              Using {fmtBytes(info.used_bytes)} of {info.max_gb} GB · written so far: at least {fmtBytes(info.written_bytes)}
              {info.prefill_tok_s ? ` · this model reads prompts at about ${Math.round(info.prefill_tok_s)} tokens/s` : ""}
            </span>
            <button class="sm" disabled={busy || !info.used_bytes} onClick={() => void clear()} title="Delete the saved cache (unload the model first)">Clear cache</button>
          </div>
        </div>
      )}
    </>
  );
}

/* ---------------- Remote OpenAI-compatible endpoints (shown in the Models tab) ---------------- */

interface Preset {
  name: string;
  base_url: string;
  /** where to create an API key, for hosted services */
  key_url?: string;
  /** a good default model to start with */
  model?: string;
}

const PRESETS: Preset[] = [
  { name: "Groq", base_url: "https://api.groq.com/openai/v1", key_url: "https://console.groq.com/keys", model: "llama-3.3-70b-versatile" },
  { name: "OpenAI", base_url: "https://api.openai.com/v1", key_url: "https://platform.openai.com/api-keys", model: "gpt-4o-mini" },
  { name: "OpenRouter", base_url: "https://openrouter.ai/api/v1", key_url: "https://openrouter.ai/keys" },
  { name: "LM Studio (another PC)", base_url: "http://192.168.1.10:1234/v1" },
  { name: "Ollama", base_url: "http://127.0.0.1:11434/v1" },
];

export function RemoteEndpoints() {
  const list = settings.value?.providers ?? [];
  const [edit, setEdit] = useState<Provider | null>(null);
  const [ids, setIds] = useState<string[]>([]);
  /** typing a model name instead of picking from the fetched list */
  const [custom, setCustom] = useState(false);
  const [msg, setMsg] = useState("");
  const st = engine.value;
  const host = (u: string) => u.trim().replace(/^https?:\/\//, "").split("/")[0].toLowerCase();
  const preset = edit ? PRESETS.find((p) => p.key_url && host(p.base_url) === host(edit.base_url)) : undefined;

  const persist = async (providers: Provider[]) => {
    await saveSettings({ providers });
  };
  const save = async () => {
    if (!edit) return;
    const p = { ...edit, name: edit.name.trim() || "Endpoint", base_url: edit.base_url.trim() };
    if (!p.base_url) return setMsg("Enter a base URL.");
    if (!p.model.trim()) return setMsg("Choose a model (press Test / fetch models to list them).");
    await persist(list.some((x) => x.id === p.id) ? list.map((x) => (x.id === p.id ? p : x)) : [...list, p]);
    setEdit(null);
    setMsg("");
  };
  const fetchModels = async () => {
    if (!edit) return;
    setMsg("Connecting…");
    try {
      const m = await api.providerModels(edit.base_url, edit.api_key);
      setIds(m);
      setCustom(false);
      if (m.length === 0) {
        setMsg("Connected, but the server listed no chat models. Type a model name instead.");
        setCustom(true);
      } else if (edit.model && !m.includes(edit.model)) {
        // e.g. a preset's default model the provider has since retired
        setMsg(`Connected. ${m.length} models available; "${edit.model}" isn't one of them, so choose one from the Model list.`);
        setEdit({ ...edit, model: "" });
      } else {
        setMsg(`Connected. ${m.length} model${m.length === 1 ? "" : "s"} available.`);
        if (!edit.model) setEdit({ ...edit, model: m[0] });
      }
    } catch (e) {
      setIds([]);
      setMsg(String(e));
    }
  };

  return (
    <div>
      {list.length === 0 && !edit && <div class="hint">Use OpenAI, OpenRouter, Ollama, or another LM Studio / llama.cpp server instead of a local model.</div>}
      {list.map((p) => {
        const active = st.model_id === `remote:${p.id}` && st.state === "ready";
        return (
          <div class={`model ${active ? "active" : ""}`} key={p.id}>
            <div class="model-title">{p.name}</div>
            <div class="model-meta ellipsis" title={p.base_url}>{p.base_url} · {p.model || "no model chosen"}</div>
            <div class="row">
              <button onClick={() => { setEdit({ ...p }); setIds([]); setCustom(false); setMsg(""); }}>Edit</button>
              <button class="danger" onClick={() => void persist(list.filter((x) => x.id !== p.id))}>Delete</button>
              <span class="spacer" />
              {active ? (
                <button class="danger" onClick={() => void unloadModel()}>Disconnect</button>
              ) : (
                <button class="primary" disabled={st.state === "loading"} onClick={() => void loadModel(`remote:${p.id}`)}>Use</button>
              )}
            </div>
          </div>
        );
      })}
      {loadError.value && loadError.value.includes("endpoint") && <div class="error">{loadError.value}</div>}
      {edit ? (
        <div class="model">
          <div class="row">
            {PRESETS.map((p) => (
              <button
                key={p.name}
                class={`chip ${edit.base_url === p.base_url ? "on" : ""}`}
                onClick={() => {
                  // a different provider: its models are unknown until fetched again
                  const switching = edit.base_url !== p.base_url;
                  setEdit({ ...edit, name: switching ? p.name : edit.name || p.name, base_url: p.base_url, model: switching ? p.model ?? "" : edit.model || p.model || "" });
                  if (switching) { setIds([]); setCustom(false); setMsg(""); }
                }}
              >
                {p.name}
              </button>
            ))}
          </div>
          <label>Name
            <input value={edit.name} onInput={(e) => setEdit({ ...edit, name: (e.target as HTMLInputElement).value })} />
          </label>
          <label>Base URL
            <input placeholder="https://api.openai.com/v1" value={edit.base_url} onInput={(e) => { setEdit({ ...edit, base_url: (e.target as HTMLInputElement).value }); setIds([]); setCustom(false); }} />
          </label>
          <label>API key
            <input type="password" placeholder={preset?.key_url ? "required" : "sk-…  (blank for none)"} value={edit.api_key} onInput={(e) => setEdit({ ...edit, api_key: (e.target as HTMLInputElement).value })} />
          </label>
          {preset?.key_url && (
            <div class="hint">
              {preset.name} needs an API key: <a href={preset.key_url}>get one here</a>, paste it above, then press "Test / fetch models".
            </div>
          )}
          <label>Model
            {ids.length > 0 && !custom ? (
              <select
                value={ids.includes(edit.model) ? edit.model : ""}
                onChange={(e) => {
                  const v = (e.target as HTMLSelectElement).value;
                  if (v === "\u0000other") setCustom(true);
                  else setEdit({ ...edit, model: v });
                }}
              >
                {!ids.includes(edit.model) && <option value="" disabled>Choose a model…</option>}
                {ids.map((i) => <option key={i} value={i}>{i}</option>)}
                <option value={"\u0000other"}>Other (type a name)…</option>
              </select>
            ) : (
              <input placeholder="gpt-4o-mini" value={edit.model} onInput={(e) => setEdit({ ...edit, model: (e.target as HTMLInputElement).value })} />
            )}
          </label>
          {ids.length > 0 && custom && <button class="chip-btn" onClick={() => setCustom(false)}>Pick from the {ids.length} available models</button>}
          {msg && <div class={msg.startsWith("Connected") ? "hint" : "error small"}>{msg}</div>}
          <div class="row">
            <button onClick={() => void fetchModels()}>Test / fetch models</button>
            <span class="spacer" />
            <button onClick={() => { setEdit(null); setMsg(""); }}>Cancel</button>
            <button class="primary" onClick={() => void save()}>Save</button>
          </div>
          <div class="hint">The key is stored in Windows Credential Manager on this PC.</div>
        </div>
      ) : (
        <button class="wide" onClick={() => { setEdit({ id: crypto.randomUUID().replace(/-/g, "").slice(0, 12), name: "", base_url: "", api_key: "", model: "" }); setIds([]); setCustom(false); setMsg(""); }}>
          + Add endpoint
        </button>
      )}
    </div>
  );
}
