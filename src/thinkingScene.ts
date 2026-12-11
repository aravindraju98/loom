// How the "thinking" indicator looks: which text-mode animation, and its size, speed and colour. Preferences of this
// window, kept in localStorage like the layout; changed from Settings -> Appearance or the command palette
// ("Thinking animation: ...", "Thinking size: ...", "Thinking speed: ...", "Thinking colour: ...").
import { signal } from "@preact/signals";
import { SCENES } from "./asciiAnim";
import type { SceneName } from "./asciiAnim";

export const DEFAULT_SCENE: SceneName = "orbit";

/** What each scene is called. */
export const SCENE_LABELS: Record<SceneName, string> = {
  orbit: "Orbiting comet",
  spiral: "Spiral galaxy",
  rings: "Water rings",
  radar: "Radar sweep",
  helix: "Double helix",
  knot: "Lissajous knot",
  lorenz: "Lorenz attractor",
  cube: "Turning cube",
  plasma: "Plasma",
  life: "Game of Life",
  rain: "Digital rain",
  bars: "Equaliser",
  ripple: "ASCII wave",
};

/** The size of the mark: the font size of its dots, in px (styles.css maps each to a box: 3.6 times that, square). */
export type ThinkSize = "s" | "m" | "l" | "xl";
export const SIZES: ThinkSize[] = ["s", "m", "l", "xl"];
export const SIZE_LABELS: Record<ThinkSize, string> = { s: "Small", m: "Medium", l: "Large", xl: "Huge" };
export const DEFAULT_SIZE: ThinkSize = "m";

/** How fast time runs in the animation. */
export type ThinkSpeed = "slow" | "normal" | "fast" | "frantic";
export const SPEEDS: ThinkSpeed[] = ["slow", "normal", "fast", "frantic"];
export const SPEED_LABELS: Record<ThinkSpeed, string> = { slow: "Slow", normal: "Normal", fast: "Fast", frantic: "Frantic" };
export const SPEED_FACTOR: Record<ThinkSpeed, number> = { slow: 0.5, normal: 1, fast: 1.8, frantic: 3 };
export const DEFAULT_SPEED: ThinkSpeed = "normal";

/** accent: the theme's accent colour; text: the plain text colour, quiet; rainbow: the hue goes round every 6 s. */
export type ThinkColor = "accent" | "text" | "rainbow";
export const COLORS: ThinkColor[] = ["accent", "text", "rainbow"];
export const COLOR_LABELS: Record<ThinkColor, string> = { accent: "Accent", text: "Plain", rainbow: "Rainbow" };
export const DEFAULT_COLOR: ThinkColor = "accent";

const pick = <T extends string>(list: readonly T[], v: string | null | undefined, fallback: T): T => (list.includes(v as T) ? (v as T) : fallback);
/** A saved value, if it is one of the scenes (and so on for the others): anything else is the default. */
export const parseScene = (v: string | null | undefined): SceneName => pick(SCENES, v, DEFAULT_SCENE);
export const parseSize = (v: string | null | undefined): ThinkSize => pick(SIZES, v, DEFAULT_SIZE);
export const parseSpeed = (v: string | null | undefined): ThinkSpeed => pick(SPEEDS, v, DEFAULT_SPEED);
export const parseColor = (v: string | null | undefined): ThinkColor => pick(COLORS, v, DEFAULT_COLOR);

const KEYS = { scene: "harness.thinkingScene", size: "harness.thinkingSize", speed: "harness.thinkingSpeed", color: "harness.thinkingColor" };

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null; // private mode or no storage: the default
  }
}
function write(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* it lasts until the window closes */
  }
}

export const thinkingScene = signal<SceneName>(parseScene(read(KEYS.scene)));
export const thinkingSize = signal<ThinkSize>(parseSize(read(KEYS.size)));
export const thinkingSpeed = signal<ThinkSpeed>(parseSpeed(read(KEYS.speed)));
export const thinkingColor = signal<ThinkColor>(parseColor(read(KEYS.color)));

export function setThinkingScene(s: SceneName) {
  thinkingScene.value = s;
  write(KEYS.scene, s);
}
export function setThinkingSize(s: ThinkSize) {
  thinkingSize.value = s;
  write(KEYS.size, s);
}
export function setThinkingSpeed(s: ThinkSpeed) {
  thinkingSpeed.value = s;
  write(KEYS.speed, s);
}
export function setThinkingColor(c: ThinkColor) {
  thinkingColor.value = c;
  write(KEYS.color, c);
}
