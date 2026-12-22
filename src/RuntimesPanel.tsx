import { signal } from "@preact/signals";
import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "preact/hooks";
import { api, fmtBytes, onRuntimeProgress } from "./api";
import type { LlamaBuild, LlamaRelease, PolyInstall, PolyRelease, RuntimeProgress } from "./api";
import { Icon } from "./icons";
import { errText, refreshModels, refreshSettings, saveSettings, settings, toast } from "./state";
import { confirmDialog } from "./ui/Confirm";

/* kept outside the component so a download keeps reporting while the panel is closed */
const latest = signal<LlamaRelease | null>(null);
const polyLatest = signal<PolyRelease | null>(null);
const builds = signal<LlamaBuild[]>([]);
const installs = signal<PolyInstall[]>([]);
const job = signal<Record<string, RuntimeProgress | undefined>>({});
const polyLog = signal<string[]>([]);
const checkError = signal("");
let listening = false;

async function refreshLocal() {
  const [b, p] = await Promise.all([api.llamaBuilds(), api.polystrataInstalls()]);
  builds.value = b;
  installs.value = p;
}

async function checkOnline() {
  checkError.value = "";
  const [l, p] = await Promise.allSettled([api.llamaLatest(), api.polystrataLatest()]);
  if (l.status === "fulfilled") latest.value = l.value;
  if (p.status === "fulfilled") polyLatest.value = p.value;
  const bad = [l, p].find((r) => r.status === "rejected") as PromiseRejectedResult | undefined;
  if (bad) checkError.value = errText(bad.reason);
}

function listen() {
  if (listening) return;
  listening = true;
  void onRuntimeProgress((p) => {
    job.value = { ...job.value, [p.job]: p };
    if (p.job === "polystrata" && p.msg) polyLog.value = [...polyLog.value.slice(-200), p.msg];
    if (p.state === "done" || p.state === "error") {
      toast(p.msg ?? (p.state === "done" ? "Done" : "Failed"), p.state === "done" ? "success" : "error");
      void refreshLocal();
      void refreshSettings();
      if (p.job === "polystrata") void refreshModels();
    }
  });
}

const buildNo = (tag: string) => Number(tag.replace(/^b/, "")) || 0;
const busy = (p?: RuntimeProgress) => !!p && p.state !== "done" && p.state !== "error";

function Progress({ p }: { p?: RuntimeProgress }) {
  if (!busy(p)) return null;
  const pct = p!.total ? Math.round(((p!.done ?? 0) / p!.total) * 100) : null;
  return (
    <div class="rt-progress">
      {pct !== null && <div class="bar" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}><i style={{ width: `${pct}%` }} /></div>}
      <div class="row">
        <span class="hint grow ellipsis">{p!.msg}{pct !== null ? ` · ${pct}%` : ""}</span>
        <button class="sm" onClick={() => void api.runtimeCancel()}>Cancel</button>
      </div>
    </div>
  );
}

function LlamaSection() {
  const rel = latest.value;
  const [variant, setVariant] = useState("");
  const [versions, setVersions] = useState<Record<string, string>>({});
  const p = job.value.llama;
  const active = builds.value.find((b) => b.active);
  const v = variant || rel?.recommended || "";
  const asset = rel?.assets.find((a) => a.variant === v);
  const installed = rel && builds.value.find((b) => b.tag === rel.tag && b.variant === v);
  const behind = rel && active ? buildNo(rel.tag) - buildNo(active.tag) : 0;

  // the version line of builds that are not ours (their folder name may not say)
  useEffect(() => {
    for (const b of builds.value) {
      if (!b.managed && !versions[b.server]) void api.llamaVersion(b.server).then((s) => setVersions((x) => ({ ...x, [b.server]: s }))).catch(() => {});
    }
  }, [builds.value]);

  const install = async () => {
    if (!rel) return;
    try {
      await api.llamaInstall(rel.tag, v, true);
    } catch {
      /* reported by the progress event */
    }
  };
  const use = async (b: LlamaBuild) => {
    try {
      await api.settingsPatch({ llama_server: b.server });
      await refreshSettings();
      await refreshLocal();
      toast(`Using llama.cpp ${b.tag} (${b.variant}) from the next model load`, "success");
    } catch (e) {
      toast(errText(e), "error");
    }
  };
  const remove = async (b: LlamaBuild) => {
    if (!(await confirmDialog({ title: "Remove build", body: `Delete llama.cpp ${b.tag} (${b.variant}) from this PC?`, confirm: "Remove", danger: true }))) return;
    try {
      await api.llamaRemove(b.dir);
      await refreshLocal();
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  return (
    <section class="rt-card">
      <div class="rt-head">
        <h3>llama.cpp</h3>
        <span class="hint grow">Runs .gguf models. New builds come out several times a day.</span>
      </div>
      <div class="rt-line">
        <span class="rt-label">In use</span>
        <span class="grow ellipsis" title={active?.server}>
          {active ? <>{active.tag || "unknown build"} <span class="badge">{active.variant}</span></> : <span class="hint">none: download one below</span>}
          {active && !active.managed && versions[active.server] && <span class="hint"> · {versions[active.server]}</span>}
        </span>
        {rel && active && (behind > 0 ? <span class="badge warn">{behind} builds behind</span> : <span class="badge ok">up to date</span>)}
      </div>
      {rel ? (
        <div class="rt-line">
          <span class="rt-label">Latest</span>
          <span class="ellipsis">{rel.tag}</span>
          <select class="mini" value={v} aria-label="Build type" onChange={(e) => setVariant((e.target as HTMLSelectElement).value)}>
            {rel.assets.map((a) => (
              <option key={a.variant} value={a.variant}>
                {a.variant}{a.variant === rel.recommended ? " (recommended)" : ""} · {fmtBytes(a.size + (a.extra?.size ?? 0))}
              </option>
            ))}
          </select>
          <span class="grow" />
          {installed ? (
            installed.active ? <span class="hint">in use</span> : <button onClick={() => void use(installed)}>Use</button>
          ) : (
            <button class="primary" disabled={busy(p) || !asset} onClick={() => void install()}>
              <Icon name="download" size={14} /> Download and use
            </button>
          )}
        </div>
      ) : (
        <div class="hint">{checkError.value ? `Couldn't check GitHub: ${checkError.value}` : "Checking GitHub…"}</div>
      )}
      {rel && v && (
        <div class="hint rt-note">
          {v.startsWith("vulkan") && "Vulkan works on AMD, NVIDIA and Intel cards; the dependable choice on AMD under Windows."}
          {v.startsWith("rocm") && "ROCm (HIP) for AMD cards; can be faster than Vulkan on long prompts, needs a recent AMD driver."}
          {v.startsWith("cuda") && "CUDA for NVIDIA cards; the CUDA runtime is downloaded with it."}
          {v.startsWith("cpu") && "CPU only, no graphics card."}
          {v.startsWith("sycl") && "SYCL for Intel Arc cards."}
          {" "}Checked against GitHub's SHA-256 before it is used.
        </div>
      )}
      <Progress p={p} />
      {builds.value.filter((b) => b.managed).length > 0 && (
        <details class="fold">
          <summary>Installed builds · {builds.value.filter((b) => b.managed).length}</summary>
          {builds.value.filter((b) => b.managed).map((b) => (
            <div class="rt-line" key={b.dir}>
              <span class="grow ellipsis" title={b.dir}>{b.tag} <span class="badge">{b.variant}</span></span>
              {b.active ? <span class="hint">in use</span> : <button class="sm" onClick={() => void use(b)}>Use</button>}
              <button class="icon-btn sm" title="Remove" aria-label={`Remove ${b.tag} ${b.variant}`} disabled={b.active} onClick={() => void remove(b)}><Icon name="trash" size={13} /></button>
            </div>
          ))}
        </details>
      )}
    </section>
  );
}

function PolySection() {
  const rel = polyLatest.value;
  const p = job.value.polystrata;
  const update = async (i: PolyInstall) => {
    if (!rel) return;
    const ok = await confirmDialog({
      title: `Update PolyStrata to ${rel.tag}`,
      body: `${i.dir} moves to ${rel.tag}, then PolyStrata's own updater refreshes its engine, Python packages and model configs. A PolyStrata model that is loaded is stopped first. This can take a few minutes.`,
      confirm: "Update",
    });
    if (!ok) return;
    polyLog.value = [];
    try {
      await api.polystrataUpdate(i.dir, rel.tag);
    } catch {
      /* reported by the progress event */
    }
  };
  const install = async () => {
    if (!rel) return;
    const picked = await pickFolder({ directory: true, multiple: false, title: "Folder to install PolyStrata into (a new PolyStrata folder is made inside it)" }).catch(() => null);
    if (typeof picked !== "string") return;
    const dir = `${picked.replace(/[\\/]+$/, "")}\\PolyStrata`;
    const ok = await confirmDialog({
      title: `Install PolyStrata ${rel.tag}`,
      body: `PolyStrata is cloned from GitHub into ${dir}, then its own setup builds the Python environment and downloads the engine (a few GB, several minutes). Needs git. No model is downloaded: add one afterwards from Settings → Download.`,
      confirm: "Install",
    });
    if (!ok) return;
    polyLog.value = [];
    try {
      await api.polystrataInstall(dir, rel.tag);
      await refreshSettings();
      await refreshLocal();
    } catch {
      /* reported by the progress event */
    }
  };
  const dataDir = settings.value?.polystrata_data_dir ?? "";
  const pickData = async () => {
    const picked = await pickFolder({ directory: true, multiple: false, title: "Folder for PolyStrata's model files (70-120 GB per model)" }).catch(() => null);
    if (typeof picked !== "string") return;
    // PolyStrata accepts a new data folder only when its name starts with "PolyStrata"
    const base = picked.replace(/[\\/]+$/, "");
    const leaf = base.split(/[\\/]/).pop() ?? "";
    const dir = /^polystrata/i.test(leaf) ? base : `${base}\\PolyStrata-data`;
    if (await saveSettings({ polystrata_data_dir: dir })) toast(`PolyStrata models will be saved in ${dir}`, "success");
  };
  return (
    <section class="rt-card">
      <div class="rt-head">
        <h3>PolyStrata</h3>
        <span class="hint grow">Runs big mixture-of-experts models with experts in RAM.</span>
        {rel && <a class="hint" href={rel.url} target="_blank" rel="noreferrer">latest: {rel.tag}</a>}
      </div>
      {installs.value.length === 0 && (
        <div class="rt-line">
          <span class="hint grow">No PolyStrata folder is set. Install it here, or add an existing folder in Settings → Agent.</span>
          <button class="primary sm" disabled={!rel || busy(p)} onClick={() => void install()}>Install PolyStrata</button>
        </div>
      )}
      {installs.value.map((i) => {
        const current = !!rel && i.version === rel.tag;
        return (
          <div class="rt-line" key={i.dir}>
            <span class="grow ellipsis" title={i.dir}>
              {i.dir} <span class="hint">· {i.profiles} model{i.profiles === 1 ? "" : "s"}</span>
            </span>
            {i.git ? (
              <>
                <span class="badge">{i.version ?? "unknown"}</span>
                {rel && (current ? <span class="badge ok">up to date</span> : <button class="primary sm" disabled={busy(p)} onClick={() => void update(i)}>Update</button>)}
              </>
            ) : (
              <span class="hint" title="Downloaded as a zip: it can't fetch new versions itself. Install a new copy with git clone and add its folder in Settings → Agent.">
                not updatable (zip copy)
              </span>
            )}
          </div>
        );
      })}
      <div class="rt-line">
        <span class="grow ellipsis" title={dataDir}>
          Models are saved in <b>{dataDir || "PolyStrata's default (next to its folder)"}</b>
        </span>
        <button class="sm" disabled={busy(p)} onClick={() => void pickData()}>Change…</button>
        {dataDir && <button class="sm" disabled={busy(p)} onClick={() => void saveSettings({ polystrata_data_dir: "" })}>Default</button>}
      </div>
      <Progress p={p} />
      {polyLog.value.length > 0 && <pre class="log rt-log">{polyLog.value.slice(-60).join("\n")}</pre>}
    </section>
  );
}

export function RuntimesPanel() {
  useEffect(() => {
    listen();
    void refreshLocal().catch((e) => toast(errText(e), "error"));
    if (!latest.value || !polyLatest.value) void checkOnline();
  }, []);
  return (
    <div class="panel-body">
      <div class="row">
        <span class="hint grow">Engines are downloaded from their official GitHub releases. Models keep working while you switch.</span>
        <button class="icon-btn" title="Check for updates" aria-label="Check for updates" onClick={() => void checkOnline()}><Icon name="refresh" /></button>
      </div>
      <LlamaSection />
      <PolySection />
    </div>
  );
}
