import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { api } from "./api";
import type { PolyCatalog, PolyFamily, PolyInstall, PolyInstallArgs, PolyJob, PolyPlan, PolySize, PolyVision } from "./api";
import { Icon } from "./icons";
import { errText, openSettings, refreshModels, toast } from "./state";
import { Modal } from "./ui/Modal";

/*
 * PolyStrata runs only the model families its own setup knows. The catalog, whether each size fits this PC, and the
 * install itself all come from the PolyStrata install (its MCP server), so they follow whatever PC this runs on.
 */

/* kept outside the component so an install keeps being followed while the page is closed */
const installs = signal<PolyInstall[] | null>(null);
const chosenDir = signal("");
const catalogs = signal<Record<string, PolyCatalog | undefined>>({});
const catalogErr = signal<Record<string, string | undefined>>({});
const jobs = signal<Record<string, PolyJob | null | undefined>>({});
const lastArgs = signal<Record<string, PolyInstallArgs | undefined>>({});
const onlyFits = signal(false);
const polling = new Set<string>();
const announced = new Set<string>();
/** installs whose engine was already fixed once: a second failure is shown, not retried */
const fixed = new Set<string>();

/** The install to use by default: a git clone on the newest release, else the first one listed. */
export function defaultInstall(list: PolyInstall[]): string {
  const ver = (v: string | null) => (v ?? "").replace(/^v/, "").split(/[.-]/).map((x) => Number(x) || 0);
  const newer = (a: PolyInstall, b: PolyInstall) => {
    const [x, y] = [ver(a.version), ver(b.version)];
    for (let i = 0; i < Math.max(x.length, y.length); i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0);
    return false;
  };
  let best: PolyInstall | undefined;
  for (const i of list) if (i.version && (!best || newer(i, best))) best = i;
  return (best ?? list[0])?.dir ?? "";
}

/** 0-100 for the whole install (all its files) when PolyStrata reports that, else the current file's; null if unknown. */
export function jobPercent(j: PolyJob | null | undefined): number | null {
  if (!j) return null;
  const parts = (j.parts ?? []).filter((p) => p.total_gb > 0);
  if (parts.length) {
    const done = parts.reduce((a, p) => a + Math.min(p.done_gb, p.total_gb), 0);
    const total = parts.reduce((a, p) => a + p.total_gb, 0);
    return Math.round((done / total) * 100);
  }
  return j.download ? j.download.percent : null;
}

/** Sizes to show: all, or only those PolyStrata says fit this PC (sizes it couldn't judge stay visible). */
export function visibleSizes(f: PolyFamily, fitsOnly: boolean): PolySize[] {
  return fitsOnly ? f.sizes.filter((s) => s.on_this_pc !== "may run slower") : f.sizes;
}

async function loadInstalls() {
  try {
    const list = await api.polystrataInstalls();
    installs.value = list;
    if (!list.some((i) => i.dir === chosenDir.value)) chosenDir.value = defaultInstall(list);
  } catch (e) {
    installs.value = [];
    toast(`Couldn't list the PolyStrata folders: ${errText(e)}`, "error");
  }
}

async function loadCatalog(dir: string, force = false) {
  if (!dir || (!force && catalogs.value[dir])) return;
  catalogErr.value = { ...catalogErr.value, [dir]: undefined };
  if (force) catalogs.value = { ...catalogs.value, [dir]: undefined };
  try {
    const c = await api.polyCatalog(dir, force);
    catalogs.value = { ...catalogs.value, [dir]: c };
  } catch (e) {
    catalogErr.value = { ...catalogErr.value, [dir]: errText(e) };
  }
}

/** Setup stopped because it found no engine to install (its test of a new engine may have used the wrong model). */
export function stoppedWithoutEngine(j: PolyJob | null): boolean {
  return !!j && !j.running && j.result === "failed" && /no ready-made .*engine|no engine from the update feed/i.test([j.error, ...(j.last_lines ?? [])].join("\n"));
}

/** Install the engine when the cause is one Harness can fix, then start the same install again. */
async function fixEngine(dir: string, j: PolyJob): Promise<boolean> {
  const args = lastArgs.value[dir]; // without the choices made in this session, Continue is left to the user
  if (!args || !stoppedWithoutEngine(j)) return false;
  const key = `${dir}|${args.family}|${args.model}`;
  if (fixed.has(key)) return false;
  fixed.add(key);
  jobs.value = { ...jobs.value, [dir]: { ...j, running: true, fixing: true, error: undefined, download: undefined, parts: undefined, label: "Installing PolyStrata's engine: its own setup tested it with the wrong model" } };
  try {
    if ((await api.polyEngineRepair(dir)) && (await startInstall(dir, args))) return true;
  } catch (e) {
    toast(`Couldn't install PolyStrata's engine: ${errText(e)}`, "error");
  }
  jobs.value = { ...jobs.value, [dir]: j };
  return false;
}

async function follow(dir: string) {
  if (polling.has(dir)) return;
  polling.add(dir);
  try {
    for (;;) {
      let j: PolyJob | null = null;
      try {
        j = (await api.polyInstallStatus(dir)).install;
      } catch (e) {
        // the store may be restarting; keep the last known state and try again
        console.warn(e);
      }
      jobs.value = { ...jobs.value, [dir]: j };
      if (!j?.running) {
        if (j && (await fixEngine(dir, j))) continue;
        const key = j ? jobKey(dir, j) : "";
        if (j && !announced.has(key) && (j.result === "installed" || j.result === "failed")) {
          announced.add(key);
          if (j.result === "installed") {
            toast(`${j.model} is installed for PolyStrata. Load it from Models.`, "success", { label: "Models", run: () => openSettings("models") });
            void refreshModels();
            void loadCatalog(dir, true);
          }
        }
        break;
      }
      await new Promise((r) => setTimeout(r, 3000));
    }
  } finally {
    polling.delete(dir);
  }
}

const jobKey = (dir: string, j: PolyJob) => `${dir}|${j.started}|${j.model}`;

async function startInstall(dir: string, args: PolyInstallArgs) {
  try {
    await api.polyInstallStart(dir, args);
    lastArgs.value = { ...lastArgs.value, [dir]: args };
    // an earlier result for the same model must not count as this one's
    jobs.value = { ...jobs.value, [dir]: { running: true, result: "running", model: args.model, family: args.family, label: "Starting PolyStrata's setup" } };
    void follow(dir);
    return true;
  } catch (e) {
    toast(`Couldn't start the install: ${errText(e)}`, "error");
    return false;
  }
}

function JobCard({ dir, job }: { dir: string; job: PolyJob }) {
  const pct = jobPercent(job);
  const [stopping, setStopping] = useState(false);
  const cancel = async () => {
    setStopping(true);
    try {
      await api.polyInstallCancel(dir);
      toast("Install stopped. Starting it again continues the download where it stopped.", "info");
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      setStopping(false);
      void follow(dir);
    }
  };
  const retry = () => {
    const a = lastArgs.value[dir] ?? (job.family && job.model ? { family: job.family, model: job.model } : null);
    if (a) void startInstall(dir, a);
  };
  const failed = !job.running && job.result !== "installed";
  return (
    <section class={`rt-card ps-job ${failed ? "failed" : ""}`} aria-live="polite">
      <div class="rt-head">
        <h3>{job.running ? "Installing" : job.result === "installed" ? "Installed" : "Install stopped"} {job.model}</h3>
        <span class="hint grow">{job.family}</span>
        {job.running && !job.fixing && <button class="sm" disabled={stopping} onClick={() => void cancel()}>{stopping ? "Stopping…" : "Stop"}</button>}
        {failed && <button class="sm primary" onClick={retry}>Continue</button>}
      </div>
      {job.running && pct !== null && (
        <div class="bar" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}><i style={{ width: `${pct}%` }} /></div>
      )}
      <div class="hint">
        {job.label || job.step || job.result}
        {job.running && job.download ? ` · ${job.download.file}: ${job.download.done_gb.toFixed(1)} of ${job.download.total_gb.toFixed(1)} GB` : ""}
        {job.running && pct !== null ? ` · ${pct}%` : ""}
      </div>
      {job.error && <div class="error small">{job.error}</div>}
      {failed && job.last_lines?.length ? (
        <details class="fold">
          <summary>Setup's last lines</summary>
          <pre class="rt-log">{job.last_lines.join("\n")}</pre>
        </details>
      ) : null}
      {job.running && !job.fixing && <div class="hint small">Runs in the background, also if you close the app. Stopping keeps what's downloaded.</div>}
    </section>
  );
}

function Verdict({ v }: { v: string | null }) {
  if (!v) return null;
  const ok = v === "fits";
  return <span class={`badge ${ok ? "ok" : "warn"}`} title={ok ? "PolyStrata's check: fits this PC's RAM and VRAM" : "PolyStrata's check: part of it would be read from the disk"}>{ok ? "fits this PC" : "may run slower here"}</span>;
}

function Family({ f, busy, onPick }: { f: PolyFamily; busy: boolean; onPick: (f: PolyFamily, s: PolySize) => void }) {
  const sizes = visibleSizes(f, onlyFits.value);
  if (!sizes.length) return null;
  return (
    <section class="ps-family">
      <div class="ps-fam-head">
        <span class="ps-fam-title">{f.title}</span>
        {f.experimental && <span class="badge warn">experimental</span>}
        {f.images && <span class="badge" title="Can read pictures">images</span>}
        <span class="hint grow ellipsis">{f.about}</span>
      </div>
      {sizes.map((s) => (
        <div class="ps-size" key={s.id}>
          <span class="ps-model">{s.model}</span>
          <span class="hint grow ellipsis" title={s.about}>{s.about}</span>
          <span class="ps-num" title="Download size">{s.download_gb.toFixed(1)} GB</span>
          <span class="ps-num hint" title="RAM + VRAM it needs to run well">needs {s.ram_needed_gb} GB</span>
          <Verdict v={s.on_this_pc} />
          {s.installed ? (
            <span class="badge ok">installed</span>
          ) : (
            <button class="sm" disabled={busy} onClick={() => onPick(f, s)}>Install…</button>
          )}
        </div>
      ))}
    </section>
  );
}

/** the families PolyStrata offers a choice of drafter for (strata_control/drafting.py SUPPORTED_FAMILIES and the Coder) */
const DFLASH2_FAMILIES = ["qwen", "gyro", "unsloth", "coder"];

function PlanDialog({ dir, fam, size, cat, onClose }: { dir: string; fam: PolyFamily; size: PolySize; cat: PolyCatalog; onClose: () => void }) {
  const [args, setArgs] = useState<PolyInstallArgs>({ family: fam.family, model: size.model, context: undefined });
  const [plan, setPlan] = useState<PolyPlan | null>(null);
  const [vis, setVis] = useState<PolyVision | null>(null);
  const [err, setErr] = useState("");
  const [loading, setLoading] = useState(true);
  const [starting, setStarting] = useState(false);
  useEffect(() => {
    void api.polyVisionSupport(dir).then(setVis).catch(() => {});
  }, [dir]);
  useEffect(() => {
    let live = true;
    setLoading(true);
    setErr("");
    api
      .polyInstallPlan(dir, args)
      .then((r) => live && setPlan(r.plan))
      .catch((e) => live && setErr(errText(e)))
      .finally(() => live && setLoading(false));
    return () => {
      live = false;
    };
  }, [dir, args]);
  const set = <K extends keyof PolyInstallArgs>(k: K, v: PolyInstallArgs[K]) => setArgs({ ...args, [k]: v });
  const browse = async (k: "gguf_dir") => {
    const picked = await pickFolder({ directory: true, multiple: false }).catch(() => null);
    if (typeof picked === "string") set(k, picked);
  };
  const install = async () => {
    setStarting(true);
    if (await startInstall(dir, args)) onClose();
    setStarting(false);
  };
  const ctx = args.context ?? plan?.context;
  const contexts = Array.from(new Set([...(cat.contexts ?? []), ...(ctx ? [ctx] : [])])).sort((a, b) => a - b);
  const left = plan?.download_left_gb ?? plan?.download_gb;
  return (
    <Modal
      title={`Install ${fam.title} ${size.model}`}
      onClose={onClose}
      footer={
        <>
          <button onClick={onClose}>Cancel</button>
          <button class="primary" disabled={loading || starting || !!err || !plan || !!plan.disk_short} onClick={() => void install()}>
            {starting ? "Starting…" : plan?.already_installed ? "Install again" : "Install"}
          </button>
        </>
      }
    >
      <div class="ps-plan">
        <label class="field">
          Context length
          <select value={ctx ?? ""} onChange={(e) => set("context", Number((e.target as HTMLSelectElement).value))}>
            {contexts.map((c) => <option key={c} value={c}>{c >= 1024 ? `${Math.round(c / 1024)}k` : c} tokens</option>)}
          </select>
          {cat.context_note && <span class="hint small">{cat.context_note}</span>}
        </label>
        {fam.images && size.images && (
          <label class="field">
            Pictures
            <select
              disabled={vis !== null && !vis.available}
              value={vis && !vis.available ? "no" : args.vision ?? (plan?.images === "no" ? "no" : "cpu")}
              onChange={(e) => set("vision", (e.target as HTMLSelectElement).value)}
            >
              <option value="cpu">Yes: the model can read images (the CPU reads them; a little more to download)</option>
              <option value="no">No: text only</option>
            </select>
            {vis && <span class="hint small">{vis.reason}</span>}
          </label>
        )}
        <label class="field">
          Guess ahead
          <select value={args.mtp === "off" ? "off" : args.drafter ?? ""} onChange={(e) => {
            const v = (e.target as HTMLSelectElement).value;
            setArgs({ ...args, drafter: v === "mtp" || v === "dflash2" ? v : undefined, mtp: v === "off" ? "off" : undefined });
          }}>
            <option value="">Auto (recommended): PolyStrata picks the drafter for this model</option>
            {DFLASH2_FAMILIES.includes(fam.family) && <option value="mtp">MTP draft layer (about 5 GB more to download)</option>}
            {DFLASH2_FAMILIES.includes(fam.family) && <option value="dflash2">DFlash2 drafter (a smaller download, instead of the MTP layer)</option>}
            <option value="off">Off: nothing extra to download, writes a little slower</option>
          </select>
          <span class="hint small">A drafter lets the model write several words per step: usually faster, same answers. You can change it later in the model's load options.</span>
        </label>
        <div class="field">
          Saved in
          <div class="row">
            <span class="grow ellipsis" title={plan?.data_folder}>{plan?.data_folder || "…"}</span>
            <button class="sm" onClick={() => { onClose(); openSettings("runtimes"); }}>Change for all models…</button>
          </div>
          <span class="hint small">One folder for every PolyStrata model, set in Settings → Runtimes.</span>
        </div>
        <div class="field">
          Already downloaded these files?
          <div class="row">
            <span class="grow ellipsis hint" title={args.gguf_dir}>{args.gguf_dir || "No: download them"}</span>
            <button class="sm" onClick={() => void browse("gguf_dir")}>Use a folder…</button>
            {args.gguf_dir && <button class="sm" onClick={() => set("gguf_dir", undefined)}>Download instead</button>}
          </div>
          <span class="hint small">A folder with this model's GGUF files under their original names. PolyStrata checks their size and SHA-256 and skips the download.</span>
        </div>

        <div class="ps-summary" role="status">
          {loading && <div class="hint">Asking PolyStrata…</div>}
          {err && <div class="error small">{err}</div>}
          {plan && !loading && !err && (
            <>
              <div><b>{args.gguf_dir ? "Uses your files" : `Downloads ${left?.toFixed(1)} GB`}</b>{plan.partly_downloaded ? " (continues an earlier download)" : ""}</div>
              <div class="hint">
                Disk: needs about {plan.disk_needed_gb} GB{plan.disk_free_gb != null ? `, ${plan.disk_free_gb.toFixed(0)} GB free` : ""} · {plan.takes}
              </div>
              {plan.ram && <div class="hint">This PC: <Verdict v={plan.ram} /></div>}
              <div class="hint small ellipsis" title={plan.model_folder}>Into {plan.model_folder}</div>
              {plan.disk_short && <div class="error small">{plan.disk_short}</div>}
              {plan.experimental && <div class="hint warn-text">Experimental in PolyStrata: it may not run well on every PC yet.</div>}
              {plan.license && <div class="hint small">License: {plan.license}</div>}
              {plan.note && <div class="hint small">{plan.note}</div>}
            </>
          )}
        </div>
      </div>
    </Modal>
  );
}

export function PolyStorePanel() {
  const [pick, setPick] = useState<{ f: PolyFamily; s: PolySize } | null>(null);
  useEffect(() => {
    void loadInstalls();
  }, []);
  const dir = chosenDir.value;
  useEffect(() => {
    if (!dir) return;
    void loadCatalog(dir);
    void follow(dir); // picks up an install started earlier (it keeps running when the app is closed)
  }, [dir]);

  const list = installs.value;
  if (list === null) return <div class="hint">Looking for PolyStrata…</div>;
  if (!list.length) {
    return (
      <div class="ps-empty">
        <p>PolyStrata isn't set up here yet. It runs large mixture-of-experts models by keeping most of the model in RAM.</p>
        <p class="hint">
          <b>Install PolyStrata</b> downloads and sets it up for you (Settings → Runtimes). Already have it? Add its folder under
          Settings → Agent → PolyStrata folders. Source: <a href="https://github.com/simplexai-labs/PolyStrata" target="_blank" rel="noreferrer">github.com/simplexai-labs/PolyStrata</a>.
        </p>
        <div class="row">
          <button class="primary" onClick={() => openSettings("runtimes")}>Install PolyStrata</button>
          <button onClick={() => openSettings("agent")}>Open Agent settings</button>
        </div>
      </div>
    );
  }
  const cat = catalogs.value[dir];
  const cerr = catalogErr.value[dir];
  const job = jobs.value[dir];
  const busy = !!job?.running;
  const rec = cat?.recommendation;
  const recFam = rec?.family ? cat?.families.find((f) => f.family === rec.family) : undefined;
  const recSize = recFam?.sizes.find((s) => s.model === rec?.model);
  const pc = cat?.this_pc;

  return (
    <div class="panel-body ps-panel">
      {list.length > 1 && (
        <label class="inline" title="Which PolyStrata install models are added to">
          PolyStrata folder
          <select value={dir} onChange={(e) => (chosenDir.value = (e.target as HTMLSelectElement).value)}>
            {list.map((i) => <option key={i.dir} value={i.dir}>{i.dir}{i.version ? ` (${i.version})` : ""}</option>)}
          </select>
        </label>
      )}
      {/* a finished install is shown when it finished while the app was open; a stopped or failed one until it is continued */}
      {job && (job.running || job.result !== "installed" || announced.has(jobKey(dir, job))) && <JobCard dir={dir} job={job} />}
      {cerr && (
        <div class="error small">
          {cerr} <button class="chip-btn" onClick={() => void loadCatalog(dir, true)}>Retry</button>
        </div>
      )}
      {!cat && !cerr && (
        <>
          <div class="hint">Asking PolyStrata which models it supports and what fits this PC…</div>
          <div class="skeleton-list" aria-label="Loading">{Array.from({ length: 5 }, (_, i) => <div key={i} class="skeleton" />)}</div>
        </>
      )}
      {cat && (
        <>
          <div class="ps-pc hint">
            {pc?.ram_gb ? `This PC: ${pc.ram_gb.toFixed(0)} GB RAM` : "This PC"}
            {pc?.gpus?.length ? ` · ${pc.gpus.map((g) => `${g.name} (${g.vram_gb.toFixed(0)} GB)`).join(", ")}` : " · PolyStrata found no GPU it can use (press ↻ to check again)"}
            <button class="icon-btn sm" title="Check again" aria-label="Refresh the catalog" onClick={() => void loadCatalog(dir, true)}><Icon name="refresh" size={13} /></button>
          </div>
          {rec?.title && recFam && recSize && (
            <section class="rt-card ps-rec">
              <div class="rt-head">
                <h3>Recommended for this PC: {rec.title}</h3>
                <span class="grow" />
                {recSize.installed ? <span class="badge ok">installed</span> : <button class="primary sm" disabled={busy} onClick={() => setPick({ f: recFam, s: recSize })}>Install…</button>}
              </div>
              {rec.why && <div class="hint">{rec.why}</div>}
              {rec.notes?.map((n) => <div class="hint small" key={n}>{n}</div>)}
            </section>
          )}
          <label class="toggle">
            <input type="checkbox" checked={onlyFits.value} onChange={(e) => (onlyFits.value = (e.target as HTMLInputElement).checked)} />
            Only show sizes that fit this PC
          </label>
          {cat.families.map((f) => <Family key={f.family} f={f} busy={busy} onPick={(ff, s) => setPick({ f: ff, s })} />)}
          <div class="hint small">
            From PolyStrata's own catalog ({list.find((i) => i.dir === dir)?.version ?? dir}). Newer PolyStrata releases add models: update it in Runtimes.
          </div>
        </>
      )}
      {pick && cat && <PlanDialog dir={dir} fam={pick.f} size={pick.s} cat={cat} onClose={() => setPick(null)} />}
    </div>
  );
}
