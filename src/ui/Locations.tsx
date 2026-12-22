import { signal } from "@preact/signals";
import type { CodeLoc } from "../api";
import { Modal } from "./Modal";

interface Show {
  title: string;
  note?: string;
  items: CodeLoc[];
  pick: (l: CodeLoc) => void;
}

const shown = signal<Show | null>(null);

/** List places in the code (definitions, uses) and call `pick` with the one the user chooses. */
export function showLocations(s: Show) {
  shown.value = s;
}

export function LocationsHost() {
  const s = shown.value;
  if (!s) return null;
  const close = () => (shown.value = null);
  return (
    <Modal title={s.title} onClose={close} wide footer={<><span class="spacer" /><button onClick={close}>Close</button></>}>
      {s.note && <p class="hint small">{s.note}</p>}
      <ul class="loc-list" aria-label={s.title}>
        {s.items.map((l, i) => (
          <li key={`${l.path}:${l.line}:${i}`}>
            <button
              class="loc-row"
              data-autofocus={i === 0 ? true : undefined}
              onClick={() => {
                close();
                s.pick(l);
              }}
              title={`${l.rel}:${l.line}`}
            >
              <span class="loc-where ellipsis">{l.rel}<span class="loc-line">:{l.line}</span></span>
              <code class="loc-text ellipsis">{l.text}</code>
              {l.kind !== "reference" && <span class="badge">{l.parent ? `${l.kind} in ${l.parent}` : l.kind}</span>}
            </button>
          </li>
        ))}
      </ul>
    </Modal>
  );
}
