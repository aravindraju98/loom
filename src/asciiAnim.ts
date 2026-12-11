// Text-mode animations for the "thinking" indicator: maths drawn with characters. Nothing here touches the page: a
// scene is a function from a time to a string, so it is easy to test, and the component only writes the string.
//
// Most scenes draw on a Braille canvas. A Braille character is a 2 x 4 grid of dots, so a text box of 8 x 4
// characters is a 16 x 16 dot canvas: much finer than letters can be, and in any monospace font that has Braille.
// The ripple is plain ASCII, with letters of different weight for different height.

/** Which dot of a Braille cell each (row, column) is: dots 1-8 of U+2800, in the order the standard numbers them. */
const DOT = [
  [0x01, 0x08],
  [0x02, 0x10],
  [0x04, 0x20],
  [0x40, 0x80],
];

/** A canvas of dots, shown as Braille characters. `cols` x `rows` characters are `2 * cols` x `4 * rows` dots. */
export class Braille {
  readonly w: number;
  readonly h: number;
  private bits: Uint8Array;

  constructor(readonly cols: number, readonly rows: number) {
    this.w = cols * 2;
    this.h = rows * 4;
    this.bits = new Uint8Array(cols * rows);
  }

  /** Switch a dot on. Anything outside the canvas is ignored, so a scene may draw past the edge. */
  set(x: number, y: number) {
    const px = Math.round(x);
    const py = Math.round(y);
    if (!(px >= 0 && py >= 0 && px < this.w && py < this.h)) return; // also false for NaN
    this.bits[(py >> 2) * this.cols + (px >> 1)] |= DOT[py & 3][px & 1];
  }

  /** Whether a dot is on. */
  get(x: number, y: number): boolean {
    if (!(x >= 0 && y >= 0 && x < this.w && y < this.h)) return false;
    return (this.bits[(y >> 2) * this.cols + (x >> 1)] & DOT[y & 3][x & 1]) !== 0;
  }

  /** A straight line of dots between two points (Bresenham). */
  line(x0: number, y0: number, x1: number, y1: number) {
    let x = Math.round(x0);
    let y = Math.round(y0);
    const ex = Math.round(x1);
    const ey = Math.round(y1);
    if (![x, y, ex, ey].every(Number.isFinite)) return;
    const dx = Math.abs(ex - x);
    const dy = -Math.abs(ey - y);
    const sx = x < ex ? 1 : -1;
    const sy = y < ey ? 1 : -1;
    let err = dx + dy;
    for (let guard = 0; guard < 4096; guard++) {
      this.set(x, y);
      if (x === ex && y === ey) break;
      const e2 = 2 * err;
      if (e2 >= dy) {
        err += dy;
        x += sx;
      }
      if (e2 <= dx) {
        err += dx;
        y += sy;
      }
    }
  }

  /** The rows of characters, joined by newlines. An empty cell is U+2800 (a blank Braille), which has the width of the others. */
  toString(): string {
    const lines: string[] = [];
    for (let r = 0; r < this.rows; r++) {
      let s = "";
      for (let c = 0; c < this.cols; c++) s += String.fromCharCode(0x2800 + this.bits[r * this.cols + c]);
      lines.push(s);
    }
    return lines.join("\n");
  }
}

export type SceneName =
  | "orbit" | "spiral" | "rings" | "radar" | "helix" | "knot" | "lorenz" | "cube" | "plasma" | "life" | "rain" | "bars" | "ripple";
export const SCENES: SceneName[] = ["orbit", "spiral", "rings", "radar", "helix", "knot", "lorenz", "cube", "plasma", "life", "rain", "bars", "ripple"];

/**
 * The size, in characters, every scene is drawn for: 6 x 3. On screen the mark makes the dots evenly spaced (the
 * component sets the line height from the real width of a character), so 6 x 3 characters are a SQUARE of 12 x 12
 * dots (Braille) or 6 x 3 letters (a letter is about twice as tall as it is wide). Every scene is drawn for that
 * square, with true circles, so nothing is stretched. Other sizes work, but a box that is not twice as wide as it is
 * tall in characters is not square.
 */
export const NATURAL_SIZE: Record<SceneName, { cols: number; rows: number }> = Object.fromEntries(
  SCENES.map((s) => [s, { cols: 6, rows: 3 }]),
) as Record<SceneName, { cols: number; rows: number }>;

type Draw = (b: Braille, t: number) => void;

/** A number between 0 and 1 that depends only on `n`: the same every time, with no state to keep. */
const rand = (n: number) => {
  const x = Math.sin(n * 127.1 + 311.7) * 43758.5453;
  return x - Math.floor(x);
};
/** The middle of the canvas and the radius of the largest circle that fits, kept off the edge. */
const geo = (b: Braille) => ({ cx: (b.w - 1) / 2, cy: (b.h - 1) / 2, r: Math.min(b.w, b.h) / 2 - 0.6 });
/** Dots of a circle of radius `rad`, one every dot or so; `skip` leaves out all but every `skip`th. */
const circle = (b: Braille, cx: number, cy: number, rad: number, skip = 1) => {
  const n = Math.max(6, Math.round(2 * Math.PI * rad * 1.1));
  for (let k = 0; k < n; k += skip) b.set(cx + rad * Math.cos((2 * Math.PI * k) / n), cy + rad * Math.sin((2 * Math.PI * k) / n));
};

/**
 * A comet going round a small sun: a head with a tail of dots along a circle, and a dot in the middle that blinks.
 * The classic loader shape: few dots, one clear direction of travel, and it still reads when it is tiny.
 */
const orbit: Draw = (b, t) => {
  const { cx, cy, r } = geo(b);
  const head = t * 4.4;
  for (let i = 0; i < 20; i++) {
    const a = head - i * 0.2;
    b.set(cx + r * Math.cos(a), cy + r * Math.sin(a));
  }
  if (Math.sin(t * 6) > -0.25) b.set(cx, cy);
};

/** A galaxy: three arms of dots that wind out from the middle and turn. */
const spiral: Draw = (b, t) => {
  const { cx, cy, r } = geo(b);
  const steps = Math.max(10, Math.round(r * 2.6));
  for (let a = 0; a < 3; a++) {
    for (let k = 0; k <= steps; k++) {
      const s = k / steps;
      const ang = (a * 2 * Math.PI) / 3 + s * 3.4 + t * 2.1;
      b.set(cx + r * s * Math.cos(ang), cy + r * s * Math.sin(ang));
    }
  }
  b.set(cx, cy);
};

/** Rings spreading out from the middle like rain on water, thinning out as they go. */
const rings: Draw = (b, t) => {
  const { cx, cy, r } = geo(b);
  for (let i = 0; i < 3; i++) {
    const ph = (t * 0.8 + i / 3) % 1;
    circle(b, cx, cy, ph * r, 1 + Math.floor(ph * 2.2)); // dotted more and more: it fades as it spreads
  }
  b.set(cx, cy);
};

/** A radar: a dotted dial, a sweeping line with a short tail, and blips that light up as the line passes them. */
const radar: Draw = (b, t) => {
  const { cx, cy, r } = geo(b);
  circle(b, cx, cy, r, 2);
  const a = t * 3.4;
  for (let tr = 0; tr < 3; tr++) {
    const ang = a - tr * 0.17;
    const steps = Math.round(r * 1.6);
    for (let s = 1; s <= steps; s++) {
      if (tr > 0 && s % (tr + 1)) continue; // the tail is fainter: fewer dots
      b.set(cx + ((r * s) / steps) * Math.cos(ang), cy + ((r * s) / steps) * Math.sin(ang));
    }
  }
  const blips: [number, number][] = [[0.55, 0.9], [0.72, 3.4], [0.4, 5.2]]; // radius (of r), bearing
  for (const [rad, bearing] of blips) {
    const since = (((a - bearing) % (2 * Math.PI)) + 2 * Math.PI) % (2 * Math.PI);
    if (since < 1.7) {
      b.set(cx + r * rad * Math.cos(bearing), cy + r * rad * Math.sin(bearing));
      if (since < 0.6) b.set(cx + r * rad * Math.cos(bearing) + 1, cy + r * rad * Math.sin(bearing));
    }
  }
};

/** A double helix along the vertical: two strands twisting round each other, with a rung now and then. */
const helix: Draw = (b, t) => {
  const { cx, r } = geo(b);
  const amp = r * 0.85;
  let px1 = NaN;
  let px2 = NaN;
  for (let y = 0; y < b.h; y++) {
    const ph = y * 0.62 - t * 4.2;
    const x1 = cx + amp * Math.sin(ph);
    const x2 = cx - amp * Math.sin(ph);
    if (y > 0) {
      b.line(px1, y - 1, x1, y);
      b.line(px2, y - 1, x2, y);
    }
    if (Math.abs(Math.sin(ph)) < 0.3 || y % 4 === 0) b.line(x1, y, x2, y); // a rung where the strands are far apart
    px1 = x1;
    px2 = x2;
  }
};

/** A Lissajous knot (x turns three times while y turns twice) drawn with a long tail that the head pulls along. */
const knot: Draw = (b, t) => {
  const { cx, cy, r } = geo(b);
  const head = t * 2.6;
  let px = NaN;
  let py = NaN;
  for (let i = 0; i < 90; i++) {
    const s = head - i * 0.048;
    const x = cx + r * Math.sin(3 * s + Math.PI / 2);
    const y = cy + r * Math.sin(2 * s);
    if (i > 0) b.line(px, py, x, y);
    else b.set(x, y);
    px = x;
    py = y;
  }
};

/** The Lorenz attractor, the butterfly of chaos: the path of one point under three simple equations, drawn as it goes. */
const lorenz: Draw = (b, t) => {
  const { cx, r } = geo(b);
  const EPOCH = 18; // seconds before it starts again from a slightly different place
  const n = Math.floor(((t % EPOCH) + 1.5) * 90); // it starts 1.5 s in, so there is a path to show from the first picture
  const dt = 0.012;
  let x = 1 + Math.floor(t / EPOCH) * 0.013;
  let y = 1;
  let z = 1;
  const pts: [number, number][] = [];
  for (let i = 0; i < n; i++) {
    const dx = 10 * (y - x);
    const dy = x * (28 - z) - y;
    const dz = x * y - (8 / 3) * z;
    x += dx * dt;
    y += dy * dt;
    z += dz * dt;
    if (i > n - 160) pts.push([cx + x * (r / 21), b.h - 1.5 - z * ((b.h - 3) / 50)]); // x across, z up
  }
  if (pts.length === 0) b.set(cx, b.h / 2);
  for (let i = 1; i < pts.length; i++) b.line(pts[i - 1][0], pts[i - 1][1], pts[i][0], pts[i][1]);
};

/** A wireframe cube turning on two axes, drawn with a little perspective. */
const cube: Draw = (b, t) => {
  const { cx, cy, r } = geo(b);
  const S = r * 0.56;
  const ay = t * 1.3;
  const ax = t * 0.8 + 0.5;
  const pts: [number, number][] = [];
  for (let i = 0; i < 8; i++) {
    let x = i & 1 ? 1 : -1;
    let y = i & 2 ? 1 : -1;
    let z = i & 4 ? 1 : -1;
    const x1 = x * Math.cos(ay) + z * Math.sin(ay); // turn about the vertical axis
    const z1 = -x * Math.sin(ay) + z * Math.cos(ay);
    const y2 = y * Math.cos(ax) - z1 * Math.sin(ax); // then tip it
    const z2 = y * Math.sin(ax) + z1 * Math.cos(ax);
    x = x1;
    y = y2;
    z = z2;
    const k = 1 / (1 - z * 0.16); // nearer is larger
    pts.push([cx + x * S * k, cy + y * S * k]);
  }
  for (let i = 0; i < 8; i++) {
    for (const bit of [1, 2, 4]) {
      const j = i ^ bit;
      if (j > i) b.line(pts[i][0], pts[i][1], pts[j][0], pts[j][1]);
    }
  }
};

/** Plasma: four sine waves added together, and a dot wherever the sum is high. It never repeats exactly. */
const plasma: Draw = (b, t) => {
  const { cx, cy } = geo(b);
  for (let y = 0; y < b.h; y++) {
    for (let x = 0; x < b.w; x++) {
      const v =
        Math.sin(x * 0.85 + t * 2.1) + Math.sin(y * 0.75 - t * 1.7) + Math.sin((x + y) * 0.5 + t * 1.3) + Math.sin(Math.hypot(x - cx, y - cy) * 0.9 - t * 2.6);
      if (v > 0.95) b.set(x, y);
    }
  }
};

/** Conway's Game of Life on a small wrapped-round board, started again from a new random pattern every few seconds. */
const life: Draw = (b, t) => {
  const w = b.w;
  const h = b.h;
  const EPOCH = 8;
  const STEP = 0.14;
  const epoch = Math.floor(t / EPOCH);
  const gens = Math.floor((t - epoch * EPOCH) / STEP);
  const seeded = (seed: number) => {
    const g = new Uint8Array(w * h);
    for (let i = 0; i < g.length; i++) g[i] = rand(seed * 977 + i) < 0.38 ? 1 : 0;
    return g;
  };
  let seed = epoch;
  let g = seeded(seed);
  for (let step = 0; step < gens; step++) {
    const n = new Uint8Array(w * h);
    let pop = 0;
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < w; x++) {
        let c = 0;
        for (let dy = -1; dy <= 1; dy++) for (let dx = -1; dx <= 1; dx++) if (dx || dy) c += g[((y + dy + h) % h) * w + ((x + dx + w) % w)];
        const alive = g[y * w + x] ? c === 2 || c === 3 : c === 3;
        n[y * w + x] = alive ? 1 : 0;
        pop += alive ? 1 : 0;
      }
    }
    g = pop < 6 ? seeded((seed += 131)) : n; // a board that has all but died out is started again
  }
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) if (g[y * w + x]) b.set(x, y);
};

/** Digital rain: a short trail falling down every column, each at its own speed. */
const rain: Draw = (b, t) => {
  for (let x = 0; x < b.w; x++) {
    const speed = 5 + rand(x * 3.1) * 5;
    const offset = rand(x * 7.7) * 20;
    const len = 2 + Math.floor(rand(x * 1.9) * 4);
    const head = Math.floor((t * speed + offset) % (b.h + len));
    for (let k = 0; k < len; k++) b.set(x, head - k);
  }
};

/** An equaliser: a bar for every character column, rising and falling out of step. */
const bars: Draw = (b, t) => {
  for (let i = 0; i < b.cols; i++) {
    const level = 0.5 + 0.5 * Math.sin(t * 5.2 + i * 1.25) * Math.sin(t * 1.7 + i * 0.6 + 1);
    const hgt = Math.max(1, Math.round(level * b.h));
    // each bar is the two dots of its character cell, side by side
    for (const dx of [0, 1]) for (let y = 0; y < hgt; y++) b.set(i * 2 + dx, b.h - 1 - y);
  }
};

const DRAW: Record<Exclude<SceneName, "ripple">, Draw> = { orbit, spiral, rings, radar, helix, knot, lorenz, cube, plasma, life, rain, bars };

/** A travelling wave in plain ASCII: a bright head and a fading tail of letters along a sine curve. */
export function ripple(t: number, cols: number, rows: number): string {
  const grid: string[][] = Array.from({ length: rows }, () => new Array<string>(cols).fill(" "));
  const mid = (rows - 1) / 2;
  const amp = Math.max(0.5, (rows - 1) / 2);
  const speed = 6;
  const wave = (x: number) => mid + amp * Math.sin(x * 0.95 - t * speed);
  const head = ((t * 9) % (cols + 6)) - 3; // the bright spot runs along the wave and starts again
  for (let x = 0; x < cols; x++) {
    const y = wave(x);
    const row = Math.round(y);
    const age = head - x; // how far behind the head this column is
    const ch = age >= 0 && age < 1.2 ? "@" : age >= 1.2 && age < 3 ? "O" : age >= 3 && age < 5 ? "o" : "*";
    grid[Math.min(rows - 1, Math.max(0, row))][x] = ch;
    // a lighter dot on the neighbouring row when the curve lies between two rows: it looks smoother
    const frac = y - Math.floor(y);
    const other = frac > 0.5 ? Math.floor(y) : Math.ceil(y);
    if (other !== row && other >= 0 && other < rows && Math.abs(y - row) > 0.3) grid[other][x] = ".";
  }
  return grid.map((r) => r.join("")).join("\n");
}

/** One picture of a scene at time `t` (seconds): `rows` lines of `cols` characters each. */
export function frame(scene: SceneName, t: number, cols = NATURAL_SIZE[scene].cols, rows = NATURAL_SIZE[scene].rows): string {
  if (scene === "ripple") return ripple(t, cols, rows);
  const b = new Braille(cols, rows);
  DRAW[scene](b, t);
  return b.toString();
}
