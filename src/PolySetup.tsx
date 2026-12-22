import { useEffect, useState } from "preact/hooks";
import { api, onRuntimeProgress } from "./api";
import type { PolyInspect } from "./api";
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
      await api.polyCustomSetup(dir, model);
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
