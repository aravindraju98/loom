import { useEffect, useState } from "preact/hooks";
import { api, onRuntimeProgress } from "./api";
import type { PolyInspect, PolyVision, VisionPlan } from "./api";
import { errText, openSettings, refreshModels, toast } from "./state";
import { Modal } from "./ui/Modal";

/**
 * Set up a GGUF you already have for PolyStrata. PolyStrata itself decides: its inspector reads the file's header
 * and says whether its engine runs that model; its `--custom-gguf` then builds the launch config. Nothing here
 * knows which families PolyStrata supports, so a newer PolyStrata supports more with no change in the harness.
 */
export function PolySetupDialog({ model, name, onClose }: { model: string; name: string; onClose: () => void }) {
  const [dir, setDir] = useState<string | null | undefined>(undefined);
  const [info, setInfo] = useState<PolyInspect | null>(null);
  const [vis, setVis] = useState<PolyVision | null>(null);
  const [pictures, setPictures] = useState<"yes" | "no">("yes");
  const [err, setErr] = useState("");
  const [running, setRunning] = useState(false);
  const [log, setLog] = useState<string[]>([]);

  useEffect(() => {
    let live = true;
    api
      .polystrataInstalls()
      .then(async (list) => {
        if (!live) return;
        const d = list[0]?.dir ?? null;
        setDir(d);
        if (!d) return;
        void api.polyVisionSupport(d).then((v) => live && setVis(v)).catch(() => {});
        try {
          const r = await api.polyInspect(d, model);
          if (live) setInfo(r);
        } catch (e) {
          if (live) setErr(errText(e));
        }
      })
      .catch((e) => live && setErr(errText(e)));
    return () => {
      live = false;
    };
  }, [model]);

  useEffect(() => {
    if (!running) return;
    let un: (() => void) | undefined;
    void onRuntimeProgress((p) => {
      if (p.job !== "polystrata") return;
      if (p.msg) setLog((l) => [...l.slice(-120), p.msg as string]);
    }).then((f) => (un = f));
    return () => un?.();
  }, [running]);

  const setup = async () => {
    if (!dir) return;
    setRunning(true);
    setErr("");
    setLog([]);
    try {
      // pictures: the CPU reader where the engine has one; nothing is sent where it has none
      await api.polyCustomSetup(dir, model, vis?.available ? pictures : undefined);
      await refreshModels();
      toast(`${name} is set up for PolyStrata. Choose PolyStrata as its engine to load it.`, "success");
      onClose();
    } catch (e) {
      setErr(errText(e));
      setRunning(false);
    }
  };

  const looking = dir === undefined || (!!dir && !info && !err);
  return (
    <Modal
      title={`Set up ${name} for PolyStrata`}
      onClose={running ? () => {} : onClose}
      wide
      footer={
        <>
          <button onClick={onClose} disabled={running}>Close</button>
          {dir === null ? (
            <button class="primary" onClick={() => { onClose(); openSettings("runtimes"); }}>Install PolyStrata</button>
          ) : (
            <button class="primary" disabled={looking || running || !info?.supported} onClick={() => void setup()}>
              {running ? "Setting up…" : "Set up for PolyStrata"}
            </button>
          )}
        </>
      }
    >
      <div class="ps-plan">
        {looking && <div class="hint">Asking PolyStrata about this file…</div>}
        {dir === null && <div class="hint">PolyStrata isn't installed yet. Install it in Settings → Runtimes first; it decides which models it can run.</div>}
        {info && (
          <div class={info.supported ? "hint" : "error"}>
            <b>{info.supported ? "PolyStrata can run this model." : "PolyStrata can't run this model."}</b> {info.verdict}
          </div>
        )}
        {info && !info.supported && (
          <div class="hint small">
            It keeps running on llama.cpp. A newer PolyStrata may add it: Settings → Runtimes → Update.
          </div>
        )}
        {info?.supported && !running && (
          <div class="hint small">
            PolyStrata matches the file to its closest family and size, builds the expert profile and launch config for it, and
            fetches only the small extras it needs (a drafter, a tokenizer). Your GGUF isn't copied or changed. The model isn't started.
          </div>
        )}
        {info?.supported && !running && (
          <label class="field">
            Pictures
            <select disabled={!vis?.available} value={vis?.available ? pictures : "no"} onChange={(e) => setPictures((e.target as HTMLSelectElement).value as "yes" | "no")}>
              <option value="yes">Yes: the model can read pictures (the CPU reads them: no VRAM, a little slower)</option>
              <option value="no">No: text only</option>
            </select>
            {vis && <span class="hint small">{vis.reason}</span>}
          </label>
        )}
        {err && <div class="error">{err}</div>}
        {info && (
          <details class="fold">
            <summary>What PolyStrata read from the file</summary>
            <pre class="log">{info.details}</pre>
          </details>
        )}
        {running && <pre class="log rt-log">{log.slice(-40).join("\n") || "Starting…"}</pre>}
      </div>
    </Modal>
  );
}

/**
 * Add image input to a model PolyStrata already runs: downloads the model's image-encoder file, builds the small picture
 * reader on this PC if it isn't there, and adds it to the model's profile. The CPU reads the pictures (no VRAM).
 */
export function PolyVisionDialog({ model, name, onClose }: { model: string; name: string; onClose: () => void }) {
  const [dir, setDir] = useState<string | null | undefined>(undefined);
  const [plan, setPlan] = useState<VisionPlan | null>(null);
  const [err, setErr] = useState("");
  const [running, setRunning] = useState(false);
  const [log, setLog] = useState<string[]>([]);
  const [pct, setPct] = useState<number | null>(null);

  useEffect(() => {
    let live = true;
    api
      .polystrataInstalls()
      .then(async (list) => {
        const d = list.find((i) => i.profiles > 0)?.dir ?? list[0]?.dir ?? null;
        if (!live) return;
        setDir(d);
        if (!d) return;
        try {
          const p = await api.polyVisionPlan(d, model);
          if (live) setPlan(p);
        } catch (e) {
          if (live) setErr(errText(e));
        }
      })
      .catch((e) => live && setErr(errText(e)));
    return () => {
      live = false;
    };
  }, [model]);

  useEffect(() => {
    if (!running) return;
    let un: (() => void) | undefined;
    void onRuntimeProgress((p) => {
      if (p.job !== "polystrata") return;
      if (p.state === "downloading" && p.total) setPct(Math.round(((p.done ?? 0) / p.total) * 100));
      else if (p.msg) setLog((l) => [...l.slice(-160), p.msg as string]);
    }).then((f) => (un = f));
    return () => un?.();
  }, [running]);

  const add = async () => {
    if (!dir) return;
    setRunning(true);
    setErr("");
    setLog([]);
    setPct(null);
    try {
      await api.polyAddVision(dir, model);
      await refreshModels();
      toast(`${name} can read pictures now. Reload it if it is loaded.`, "success");
      onClose();
    } catch (e) {
      setErr(errText(e));
      setRunning(false);
    }
  };

  const looking = dir === undefined || (!!dir && !plan && !err);
  return (
    <Modal
      title={`Add image input to ${name}`}
      onClose={running ? () => {} : onClose}
      wide
      footer={
        <>
          <button onClick={onClose} disabled={running}>Close</button>
          <button class="primary" disabled={looking || running || !plan?.can_add} onClick={() => void add()}>
            {running ? "Setting up…" : "Add image input"}
          </button>
        </>
      }
    >
      <div class="ps-plan">
        {looking && <div class="hint">Checking what this model needs…</div>}
        {dir === null && <div class="hint">PolyStrata isn't installed yet.</div>}
        {plan && <div class={plan.can_add || plan.has_vision ? "hint" : "error"}>{plan.reason}</div>}
        {plan?.can_add && !running && (
          <div class="hint small">
            Nothing is copied into your model files. If it goes wrong, the old profile is kept next to the new one as <i>.before-vision</i>.
            Reload the model afterwards: pictures are read on the CPU while the model stays on the GPU.
          </div>
        )}
        {running && pct !== null && <div class="hint small" role="status">Downloading… {pct}%</div>}
        {err && <div class="error">{err}</div>}
        {running && <pre class="log rt-log">{log.slice(-40).join("\n") || "Starting…"}</pre>}
      </div>
    </Modal>
  );
}
