import { signal } from "@preact/signals";
import { useState } from "preact/hooks";
import { Modal } from "./Modal";

interface Req {
  title: string;
  label: string;
  value: string;
  confirm: string;
  /** an error to show for a value, or null when it is fine */
  check?: (v: string) => string | null;
  resolve: (v: string | null) => void;
}

const req = signal<Req | null>(null);

/** Ask for one line of text in an accessible dialog. Resolves with the text, or null when cancelled. */
export function promptDialog(o: { title: string; label: string; value?: string; confirm?: string; check?: (v: string) => string | null }): Promise<string | null> {
  return new Promise((resolve) => {
    req.value = { title: o.title, label: o.label, value: o.value ?? "", confirm: o.confirm ?? "OK", check: o.check, resolve };
  });
}

function PromptBody({ r }: { r: Req }) {
  const [v, setV] = useState(r.value);
  const err = r.check?.(v) ?? null;
  const done = (val: string | null) => {
    req.value = null;
    r.resolve(val);
  };
  const submit = () => !err && done(v);
  return (
    <Modal
      title={r.title}
      onClose={() => done(null)}
      footer={
        <>
          <span class="spacer" />
          <button onClick={() => done(null)}>Cancel</button>
          <button class="primary" disabled={!!err} onClick={submit}>{r.confirm}</button>
        </>
      }
    >
      <label class="field">
        {r.label}
        <input
          data-autofocus
          value={v}
          spellcheck={false}
          onInput={(e) => setV((e.target as HTMLInputElement).value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              submit();
            }
          }}
          onFocus={(e) => (e.target as HTMLInputElement).select()}
        />
        {err && v !== r.value && <span class="hint small" role="alert">{err}</span>}
      </label>
    </Modal>
  );
}

export function PromptHost() {
  const r = req.value;
  return r ? <PromptBody r={r} /> : null;
}
