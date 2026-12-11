// Which model's load options are open. Kept apart from LoadDialog.tsx so that a hot update of the dialog (npm run
// tauri dev) doesn't make a second copy of this signal: the model picker would then open one the dialog doesn't read.
import { signal } from "@preact/signals";
import type { ModelEntry } from "./api";

/** The model whose load options are being edited (null = closed). */
export const loadDialogFor = signal<ModelEntry | null>(null);
export const openLoadDialog = (m: ModelEntry) => (loadDialogFor.value = m);
