import { useEffect, useLayoutEffect, useRef } from "preact/hooks";
import { frame, NATURAL_SIZE } from "../asciiAnim";
import type { SceneName } from "../asciiAnim";
import { SPEED_FACTOR, thinkingColor, thinkingSize, thinkingSpeed } from "../thinkingScene";
import type { ThinkColor, ThinkSize, ThinkSpeed } from "../thinkingScene";

/** How many pictures a second. Enough for smooth movement, and little work: one short string a time. */
const FPS = 20;

/**
 * The "thinking" mark drawn with characters (see asciiAnim.ts). It writes the text straight into the element, so the
 * page is not re-rendered 20 times a second, and it stops while the window is hidden. With the system's reduced
 * motion setting it shows one still picture. Size, speed and colour come from the user's choices (thinkingScene.ts)
 * unless given. Decorative: put the words next to it (or a `.sr-only` text).
 *
 * Round, not stretched: a Braille dot is spaced by half a character across but by a quarter of the line height down,
 * and fonts differ in how wide a character is. So once the text is on screen its real character width is measured
 * and the line height set to twice that, which makes the dots evenly spaced in whatever font drew them; 6 x 3
 * characters are then a square. (Plain letters are about twice as tall as wide, so the same line height squares them.)
 */
export function ThinkingGlyph({ scene = "orbit", cols, rows, size, speed, color }: { scene?: SceneName; cols?: number; rows?: number; size?: ThinkSize; speed?: ThinkSpeed; color?: ThinkColor }) {
  const ref = useRef<HTMLPreElement>(null);
  const c = cols ?? NATURAL_SIZE[scene].cols;
  const r = rows ?? NATURAL_SIZE[scene].rows;
  const sz = size ?? thinkingSize.value;
  const sp = speed ?? thinkingSpeed.value;
  const col = color ?? thinkingColor.value;
  const factor = SPEED_FACTOR[sp];

  // square dots: measured, once the first picture is on screen
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const fit = () => {
      const w = el.getBoundingClientRect().width;
      const fs = parseFloat(getComputedStyle(el).fontSize);
      if (w > 0 && fs > 0) el.style.lineHeight = String(+((2 * (w / c)) / fs).toFixed(4));
    };
    fit();
    void document.fonts?.ready.then(fit); // the font that has the dots may arrive late
  }, [scene, c, r]);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const t0 = performance.now();
    const draw = () => {
      el.textContent = frame(scene, ((performance.now() - t0) / 1000) * factor, c, r);
    };
    draw();
    if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
    const id = window.setInterval(() => {
      if (!document.hidden) draw();
    }, 1000 / FPS);
    return () => window.clearInterval(id);
  }, [scene, c, r, factor]);

  // first paint: a picture at time 0, so there is never a blank box before the first tick. The box has one size for
  // every scene (styles.css), so nothing around it moves when the scene is changed.
  return (
    <span class="glyph-box" data-size={sz} data-color={col} aria-hidden="true">
      <pre class={`glyph ${scene}`} ref={ref}>{frame(scene, 0, c, r)}</pre>
    </span>
  );
}
