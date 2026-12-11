import { SCENES } from "./asciiAnim";
import {
  COLOR_LABELS, COLORS, SCENE_LABELS, SIZE_LABELS, SIZES, SPEED_LABELS, SPEEDS, parseColor, parseSize, parseSpeed, setThinkingColor, setThinkingScene,
  setThinkingSize, setThinkingSpeed, thinkingColor, thinkingScene, thinkingSize, thinkingSpeed,
} from "./thinkingScene";
import { ThinkingGlyph } from "./ui/ThinkingGlyph";

/**
 * Settings -> Appearance: choose the animation shown while the model works, and adjust it. Every tile is the animation
 * itself, running, in the speed and colour that are chosen (at the middle size, so they sit in a grid); the size
 * applies to the real indicator in the chat. The same choices are in the command palette.
 */
export function ThinkingSettings() {
  const cur = thinkingScene.value;
  return (
    <section class="think-settings">
      <div class="section-title">Thinking animation</div>
      <p class="hint">Shown while the model is working, next to what it is doing. Pick one, then adjust it.</p>
      <div class="think-grid" role="radiogroup" aria-label="Animation">
        {SCENES.map((s) => (
          <button key={s} type="button" role="radio" aria-checked={s === cur} class={`think-tile ${s === cur ? "on" : ""}`} onClick={() => setThinkingScene(s)}>
            <ThinkingGlyph scene={s} size="m" />
            <span class="think-name">{SCENE_LABELS[s]}</span>
          </button>
        ))}
      </div>
      <div class="think-controls">
        <label>Size
          <select value={thinkingSize.value} onChange={(e) => setThinkingSize(parseSize((e.target as HTMLSelectElement).value))}>
            {SIZES.map((v) => <option key={v} value={v}>{SIZE_LABELS[v]}</option>)}
          </select>
        </label>
        <label>Speed
          <select value={thinkingSpeed.value} onChange={(e) => setThinkingSpeed(parseSpeed((e.target as HTMLSelectElement).value))}>
            {SPEEDS.map((v) => <option key={v} value={v}>{SPEED_LABELS[v]}</option>)}
          </select>
        </label>
        <label>Colour
          <select value={thinkingColor.value} onChange={(e) => setThinkingColor(parseColor((e.target as HTMLSelectElement).value))}>
            {COLORS.map((v) => <option key={v} value={v}>{COLOR_LABELS[v]}</option>)}
          </select>
        </label>
      </div>
    </section>
  );
}
