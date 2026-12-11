// First-run setup: a short checklist (this PC, an engine, models, a project folder) shown on the empty editor screen
// until a model can run, and from the command palette ("Set up Harness") whenever you want it again.
import { open as pick } from "@tauri-apps/plugin-dialog";
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { api, onRuntimeProgress } from "./api";
import type { LlamaBuild, MemInfo, RuntimeProgress } from "./api";
import { Icon } from "./icons";
import { modelFolders, needsOnboarding, pcSummary, ready, setupRequested, setupStatus, withFolder } from "./onboarding";
import { errText, models, openSettings, refreshModels, refreshSettings, saveSettings, settings, toast } from "./state";
import { Modal } from "./ui/Modal";
import { openWorkspace } from "./workbench/state";

function Step({ n, done, title, children }: { n: number; done: boolean; title: string; children: ComponentChildren }) {
  return (
    <li class={`setup-step ${done ? "done" : ""}`}>
      <span class="setup-mark" aria-hidden="true">{done ? <Icon name="check" size={14} /> : n}</span>
      <div class="setup-body">
        <h3>
          {title}
          <span class="sr-only">{done ? " — done" : " — still to do"}</span>
        </h3>
        {children}
      </div>
    </li>
  );
}

/** The checklist itself. `onFinish` is called when the guide is finished or dismissed. */
export function SetupSteps({ onFinish }: { onFinish: () => void }) {
  const s = settings.value;
  const [mem, setMem] = useState<MemInfo | null>(null);
  const [build, setBuild] = useState<LlamaBuild | null>(null);
  const [job, setJob] = useState<RuntimeProgress | null>(null);
  const [busy, setBusy] = useState(false);
  const st = setupStatus(s, mem, models.value.length);

  const refreshBuild = () => void api.llamaBuilds().then((b) => setBuild(b.find((x) => x.active) ?? null)).catch(() => setBuild(null));
  useEffect(() => {
    void api.memInfo().then(setMem).catch(() => setMem(null));
    refreshBuild();
    // progress of the llama.cpp download, from the same events the Runtimes page listens to
    const un = onRuntimeProgress((p) => {
      if (p.job !== "llama") return;
      setJob(p);
      if (p.state === "done" || p.state === "error") {
        setBusy(false);
        if (p.state === "error") toast(p.msg ?? "The download failed", "error");
        void refreshSettings();
        refreshBuild();
      }
    });
    return () => void un.then((f) => f());
  }, []);

  const downloadEngine = async () => {
    setBusy(true);
    setJob(null);
    try {
      const rel = await api.llamaLatest();
      await api.llamaInstall(rel.tag, rel.recommended, true);
    } catch (e) {
      setBusy(false);
      toast(errText(e), "error");
    }
  };

  const chooseServer = async () => {
    const f = await pick({ multiple: false, directory: false, title: "Choose llama-server" }).catch(() => null);
    if (typeof f !== "string") return;
    if (await saveSettings({ llama_server: f })) refreshBuild();
  };

  const addFolder = async () => {
    const f = await pick({ directory: true, multiple: false, title: "Choose a folder that holds your models" }).catch(() => null);
    if (typeof f !== "string") return;
    const next = withFolder(modelFolders(s), f);
    if (await saveSettings({ model_dirs: next })) await refreshModels();
  };

  const finish = async () => {
    await saveSettings({ onboarding_done: true });
    onFinish();
  };
  const goSettings = (section: "runtimes" | "download") => {
    onFinish();
    openSettings(section);
  };

  const pct = job?.total ? Math.round(((job.done ?? 0) / job.total) * 100) : null;
  const folders = modelFolders(s);
  return (
    <>
      <ol class="setup">
        <Step n={1} done={st.gpu} title="This PC">
          <p class="hint">{pcSummary(mem)}</p>
        </Step>

        <Step n={2} done={st.engine} title="An engine to run models">
          {st.engine ? (
            <p class="hint">{build ? `llama.cpp ${build.tag}${build.variant ? ` (${build.variant})` : ""} is ready.` : s?.polystrata_dir ? "PolyStrata is set up." : "An engine is set."}</p>
          ) : (
            <p class="hint">Harness runs models with llama.cpp. It can download the build that fits this PC from llama.cpp's official releases on GitHub (checked against its published checksum).</p>
          )}
          {busy && (
            <div class="setup-progress" role="status">
              {pct !== null && <div class="bar" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}><i style={{ width: `${pct}%` }} /></div>}
              <span class="hint">{job?.msg ?? "Looking for the latest build…"}{pct !== null ? ` · ${pct}%` : ""}</span>
            </div>
          )}
          <div class="setup-actions">
            {!st.engine && <button class="primary" disabled={busy} onClick={() => void downloadEngine()}>{busy ? "Downloading…" : "Download llama.cpp for this PC"}</button>}
            <button disabled={busy} onClick={() => void chooseServer()}>{st.engine ? "Use a different llama-server…" : "I already have llama-server…"}</button>
            <button class="link" onClick={() => goSettings("runtimes")}>More engines and builds</button>
          </div>
        </Step>

        <Step n={3} done={st.models > 0} title="Models">
          {st.models > 0 ? (
            <p class="hint">{st.models} model{st.models === 1 ? "" : "s"} found.</p>
          ) : (
            <p class="hint">No models yet. Put GGUF files in a folder and add it here, or download one.</p>
          )}
          {folders.length > 0 && <ul class="setup-folders">{folders.map((d) => <li key={d} class="ellipsis" title={d}>{d}</li>)}</ul>}
          <div class="setup-actions">
            <button onClick={() => void addFolder()}>Add a models folder…</button>
            <button class="link" onClick={() => goSettings("download")}>Download a model</button>
          </div>
        </Step>

        <Step n={4} done={st.workspace} title="A project folder">
          <p class="hint">{st.workspace ? s?.workspace : "The folder the agent works in: it can read and change files only inside it."}</p>
          <div class="setup-actions">
            <button onClick={() => void openWorkspace()}>{st.workspace ? "Open a different folder…" : "Open a folder…"}</button>
          </div>
        </Step>
      </ol>
      <div class="setup-foot">
        <span class="hint grow">{ready(st) ? "Pick a model from the box under the chat, and you are set." : "You can come back to this from the command palette (Ctrl+Shift+P → Set up Harness)."}</span>
        <button class={ready(st) ? "primary" : ""} onClick={() => void finish()}>{ready(st) ? "Done" : "Skip for now"}</button>
      </div>
    </>
  );
}

/** On the empty editor screen, by itself, while a model cannot run yet and the guide was not dismissed. */
export function SetupCard() {
  const need = needsOnboarding(settings.value, models.value.length);
  // once it is showing it stays until Done or Skip: it must not vanish the moment the last step is met
  const [open, setOpen] = useState(need);
  useEffect(() => {
    if (need) setOpen(true);
  }, [need]);
  if (!open) return null;
  return (
    <section class="setup-card" aria-label="Set up Harness">
      <h2>Welcome to Harness</h2>
      <p class="hint">Four things and a model can run on this PC. Nothing is sent anywhere until you ask for a download.</p>
      <SetupSteps onFinish={() => setOpen(false)} />
    </section>
  );
}

/** The same checklist as a dialog, opened from the command palette. */
export function SetupDialog() {
  if (!setupRequested.value) return null;
  const close = () => (setupRequested.value = false);
  return (
    <Modal title="Set up Harness" wide onClose={close}>
      <SetupSteps onFinish={close} />
    </Modal>
  );
}
