// First-run setup: what has to be in place before Harness is useful, and when to offer help with it.
import { signal } from "@preact/signals";
import type { MemInfo, Settings } from "./api";
import { settingsOpen } from "./state";

/** Opened on purpose (the command palette): shown as a dialog even when everything is set up. */
export const setupRequested = signal(false);

/** What the palette command does: the dialog, with the settings page out of its way. */
export function openSetup() {
  settingsOpen.value = false;
  setupRequested.value = true;
}

export interface SetupStatus {
  /** a graphics card was found (without one models still run, on the CPU, slowly) */
  gpu: boolean;
  /** an engine that can run models is set: llama-server, or a PolyStrata install */
  engine: boolean;
  /** models found in the folders Harness looks in */
  models: number;
  /** a project folder is open */
  workspace: boolean;
}

export function setupStatus(s: Settings | null, mem: MemInfo | null, modelCount: number): SetupStatus {
  return {
    gpu: !!mem && !!mem.gpu && mem.vram_total > 0,
    engine: !!s && (s.llama_server.trim() !== "" || s.polystrata_dir.trim() !== ""),
    models: modelCount,
    workspace: !!s && s.workspace.trim() !== "",
  };
}

/** Everything that a model needs to run: an engine and a model. The folder and the card do not stop it. */
export const ready = (st: SetupStatus) => st.engine && st.models > 0;

/**
 * Should the guide appear by itself? Only for a setup that cannot run a model yet, and only until it has been
 * finished or dismissed once. Someone who already set things up (an engine and models) never sees it unasked.
 */
export function needsOnboarding(s: Settings | null, modelCount: number): boolean {
  if (!s || s.onboarding_done) return false;
  return !ready(setupStatus(s, null, modelCount));
}

/** The folders models are looked for in, as shown to the user: one per line, none when empty. */
export function modelFolders(s: Settings | null): string[] {
  return (s?.model_dirs ?? []).map((d) => d.trim()).filter(Boolean);
}

/** The folder list after adding `dir`: no duplicates (a drive letter's case or a trailing slash does not make a new one). */
export function withFolder(list: string[], dir: string): string[] {
  const key = (p: string) => p.trim().replace(/[\\/]+$/, "").toLowerCase();
  const d = dir.trim().replace(/[\\/]+$/, "");
  if (!d || list.some((x) => key(x) === key(d))) return list;
  return [...list, d];
}

/** "15.1 of 16 GB" style line for the PC step. */
export function pcSummary(mem: MemInfo | null): string {
  if (!mem) return "Checking this PC…";
  const gb = (n: number) => (n / 2 ** 30).toFixed(n >= 10 * 2 ** 30 ? 0 : 1);
  const ram = `${gb(mem.ram_total)} GB memory`;
  if (!mem.gpu || mem.vram_total <= 0) return `No graphics card found · ${ram}. Models will run on the CPU, slowly.`;
  return `${mem.gpu} · ${gb(mem.vram_total)} GB video memory · ${ram}`;
}
