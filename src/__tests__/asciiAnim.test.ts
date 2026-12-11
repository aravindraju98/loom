import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Braille, frame, NATURAL_SIZE, ripple, SCENES } from "../asciiAnim";

const NL = String.fromCharCode(10);
import {
  COLORS, DEFAULT_COLOR, DEFAULT_SCENE, DEFAULT_SIZE, DEFAULT_SPEED, parseColor, parseScene, parseSize, parseSpeed, SCENE_LABELS, setThinkingColor, setThinkingScene, setThinkingSize,
  setThinkingSpeed, SIZES, SPEED_FACTOR, SPEEDS, thinkingColor, thinkingScene, thinkingSize, thinkingSpeed,
} from "../thinkingScene";

const isBraille = (ch: string) => ch.charCodeAt(0) >= 0x2800 && ch.charCodeAt(0) <= 0x28ff;
const dots = (s: string) => [...s].reduce((n, ch) => (isBraille(ch) ? n + popcount(ch.charCodeAt(0) - 0x2800) : n), 0);
const popcount = (v: number) => v.toString(2).replace(/0/g, "").length;
const dotsOf = (f: string) => {
  const rows = f.split(String.fromCharCode(10));
  const pts: [number, number][] = [];
  rows.forEach((row, cy) => [...row].forEach((ch, cx) => {
    const bits = ch.charCodeAt(0) - 0x2800;
    const map = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
    for (let dy = 0; dy < 4; dy++) for (let dx = 0; dx < 2; dx++) if (bits & map[dy][dx]) pts.push([cx * 2 + dx, cy * 4 + dy]);
  }));
  return pts;
};

// This Node has no usable localStorage in the test window: use a small one of our own (the app guards against its absence)
const store = new Map<string, string>();
beforeEach(() => {
  store.clear();
  vi.stubGlobal("localStorage", { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v), removeItem: (k: string) => void store.delete(k) });
});
afterEach(() => {
  setThinkingScene(DEFAULT_SCENE);
  setThinkingSize(DEFAULT_SIZE);
  setThinkingSpeed(DEFAULT_SPEED);
  setThinkingColor(DEFAULT_COLOR);
  vi.unstubAllGlobals();
});

describe("Braille", () => {
  it("is blank when nothing is drawn, with a blank Braille cell (the same width as the others)", () => {
    expect(new Braille(3, 2).toString()).toBe("⠀⠀⠀\n⠀⠀⠀");
  });

  it("puts each dot where the Braille standard puts it", () => {
    // dot 1 is top left, 2 below it, 3 below that, 4 top right, 5, 6, then 7 and 8 on the bottom row
    const cases: [number, number, number][] = [[0, 0, 0x01], [0, 1, 0x02], [0, 2, 0x04], [1, 0, 0x08], [1, 1, 0x10], [1, 2, 0x20], [0, 3, 0x40], [1, 3, 0x80]];
    for (const [x, y, bit] of cases) {
      const b = new Braille(1, 1);
      b.set(x, y);
      expect(b.toString().charCodeAt(0)).toBe(0x2800 + bit);
    }
  });

  it("has 2 x 4 dots to a character, and addresses the right character", () => {
    const b = new Braille(4, 3);
    expect([b.w, b.h]).toEqual([8, 12]);
    b.set(7, 11); // the last dot: bottom right of the last character
    const rows = b.toString().split("\n");
    expect(rows[2][3].charCodeAt(0)).toBe(0x2800 + 0x80);
    expect(rows[0][0].charCodeAt(0)).toBe(0x2800);
    b.set(2, 4); // the first dot of the character one over and one down
    expect(b.toString().split("\n")[1][1].charCodeAt(0)).toBe(0x2800 + 0x01);
  });

  it("ignores anything outside, NaN included, and rounds to the nearest dot", () => {
    const b = new Braille(2, 2);
    for (const [x, y] of [[-1, 0], [0, -1], [4, 0], [0, 8], [NaN, 1], [1, Infinity]]) b.set(x, y);
    expect(dots(b.toString())).toBe(0);
    b.set(0.4, 0.4);
    expect(b.get(0, 0)).toBe(true);
    b.set(2.6, 0.2);
    expect(b.get(3, 0)).toBe(true);
    expect(b.get(-3, 0)).toBe(false);
  });

  it("draws a line from end to end, in every direction", () => {
    const b = new Braille(5, 3);
    b.line(0, 0, 9, 11);
    expect(b.get(0, 0) && b.get(9, 11)).toBe(true);
    const c = new Braille(5, 3);
    c.line(9, 11, 0, 0); // the other way
    expect(c.toString()).toBe(b.toString());
    const h = new Braille(5, 1);
    h.line(0, 2, 9, 2);
    for (let x = 0; x < 10; x++) expect(h.get(x, 2), `x ${x}`).toBe(true);
    const v = new Braille(1, 3);
    v.line(1, 0, 1, 11);
    for (let y = 0; y < 12; y++) expect(v.get(1, y), `y ${y}`).toBe(true);
    const bad = new Braille(1, 1);
    bad.line(NaN, 0, 1, 1); // a line with no end does nothing, and does not hang
    expect(dots(bad.toString())).toBe(0);
  });
});

describe("scenes", () => {
  const sizeOf = (s: string) => ({ rows: s.split("\n").length, cols: Math.max(...s.split("\n").map((l) => l.length)) });

  it.each(SCENES)("%s draws a picture of the size asked, and moves", (scene) => {
    const { cols, rows } = NATURAL_SIZE[scene];
    const seen = new Set<string>();
    for (let i = 0; i < 40; i++) {
      const f = frame(scene, i * 0.07);
      expect(sizeOf(f), `${scene} at ${i}`).toEqual({ rows, cols });
      expect(f.split("\n").every((l) => l.length === cols)).toBe(true);
      seen.add(f);
    }
    expect(seen.size, `${scene} has many different pictures`).toBeGreaterThan(15);
  });

  it.each(SCENES.filter((s) => s !== "ripple"))("%s uses only Braille characters, and always draws something", (scene) => {
    for (let i = 0; i < 40; i++) {
      const f = frame(scene, i * 0.11);
      expect([...f.replace(/\n/g, "")].every(isBraille), `${scene} at ${i}`).toBe(true);
      expect(dots(f), `${scene} at ${i} is not blank`).toBeGreaterThan(2);
    }
  });

  it("the ripple is plain ASCII, always draws a wave across the whole width, and has a bright head", () => {
    const seenHead = new Set<number>();
    for (const [c, r] of [[8, 3], [12, 3], [10, 5]]) {
      for (let i = 0; i < 70; i++) {
        const lines = ripple(i * 0.09, c, r).split(NL);
        expect(lines).toHaveLength(r);
        for (const l of lines) {
          expect(l, `${c}x${r}`).toHaveLength(c);
          expect(/^[ .*oO@]*$/.test(l), `only plain ASCII from the set: ${l}`).toBe(true);
        }
        // a wave: every column has at least one letter (it is a curve, not scattered marks)
        for (let x = 0; x < c; x++) expect(lines.some((l) => l[x] !== " "), `column ${x} of ${c}x${r} at ${i}`).toBe(true);
        if (c === 8) lines.join("").includes("@") && seenHead.add(i);
      }
    }
    expect(seenHead.size, "the bright head is on screen for a good part of the time").toBeGreaterThan(15);
  });

  it("the same time always gives the same picture (they are functions of time only)", () => {
    for (const s of SCENES) expect(frame(s, 1.234)).toBe(frame(s, 1.234));
  });

  it("scenes can be drawn at other sizes", () => {
    expect(frame("spiral", 0.3, 4, 2).split("\n")).toHaveLength(2);
    expect(frame("cube", 0.3, 10, 5).split("\n")[0]).toHaveLength(10);
    expect(frame("bars", 0.3, 8, 2).split("\n")[0]).toHaveLength(8);
    expect(frame("knot", 0.3, 3, 1)).toHaveLength(3);
  });

  it("the cube keeps turning: not the same picture a second later, and a full turn comes back round", () => {
    expect(frame("cube", 0)).not.toBe(frame("cube", 1));
    // it turns about y at 1.15 rad/s and about x at 0.72 rad/s: a cube looks the same every quarter turn, so the
    // pictures repeat only approximately; what must hold is that no two pictures at nearby times are identical for long
    let same = 0;
    for (let i = 0; i < 100; i++) if (frame("cube", i * 0.05) === frame("cube", i * 0.05 + 0.05)) same++;
    expect(same).toBeLessThan(20);
  });
});

describe("the chosen scene", () => {
  it("accepts only scenes, and falls back to the default", () => {
    expect(parseScene("cube")).toBe("cube");
    expect(parseScene("nonsense")).toBe(DEFAULT_SCENE);
    expect(parseScene(null)).toBe(DEFAULT_SCENE);
    expect(parseScene("")).toBe(DEFAULT_SCENE);
  });

  it("has a name for every scene", () => {
    for (const s of SCENES) expect(SCENE_LABELS[s].length).toBeGreaterThan(3);
  });

  it("is remembered", () => {
    setThinkingScene("knot");
    expect(thinkingScene.value).toBe("knot");
    expect(store.get("harness.thinkingScene")).toBe("knot");
  });

  it("still works for this window when nothing can be saved", () => {
    vi.stubGlobal("localStorage", { getItem: () => { throw new Error("no storage"); }, setItem: () => { throw new Error("no storage"); } });
    expect(() => setThinkingScene("cube")).not.toThrow();
    expect(thinkingScene.value).toBe("cube");
  });
});

describe("round, not stretched", () => {
  it("every scene is drawn on a square of dots: as many across as down", () => {
    for (const s of SCENES.filter((x) => x !== "ripple")) {
      const { cols, rows } = NATURAL_SIZE[s];
      expect([cols * 2, rows * 4], s).toEqual([12, 12]);
    }
    expect(NATURAL_SIZE.ripple).toEqual({ cols: 6, rows: 3 }); // letters are twice as tall as wide: 6 x 3 is square too
  });

  it("the orbit is a circle: every dot of the tail is the same distance from the middle", () => {
    for (let i = 0; i < 40; i++) {
      const pts = dotsOf(frame("orbit", i * 0.13)).filter(([x, y]) => Math.hypot(x - 5.5, y - 5.5) > 1.6); // not the centre dot
      expect(pts.length).toBeGreaterThan(8);
      for (const [x, y] of pts) expect(Math.abs(Math.hypot(x - 5.5, y - 5.5) - 5.4), `dot ${x},${y} at ${i}`).toBeLessThan(0.75);
    }
  });

  it("the rings, the radar and the spiral spread the same way across as down", () => {
    for (const s of ["rings", "radar", "spiral", "knot"] as const) {
      let across = 0;
      let down = 0;
      for (let i = 0; i < 80; i++) {
        const pts = dotsOf(frame(s, i * 0.1));
        across += Math.max(...pts.map((p) => p[0])) - Math.min(...pts.map((p) => p[0]));
        down += Math.max(...pts.map((p) => p[1])) - Math.min(...pts.map((p) => p[1]));
      }
      expect(Math.abs(across - down) / ((across + down) / 2), `${s}: width ${across / 80} height ${down / 80}`).toBeLessThan(0.14);
    }
  });

  it("the cube is as wide as it is tall, on average", () => {
    let across = 0;
    let down = 0;
    for (let i = 0; i < 120; i++) {
      const pts = dotsOf(frame("cube", i * 0.09));
      across += Math.max(...pts.map((p) => p[0])) - Math.min(...pts.map((p) => p[0]));
      down += Math.max(...pts.map((p) => p[1])) - Math.min(...pts.map((p) => p[1]));
    }
    expect(Math.abs(across - down) / ((across + down) / 2)).toBeLessThan(0.15);
  });
});

describe("the other scenes", () => {
  const countDots = (f: string) => dots(f);

  it("each draws a sensible amount: neither empty nor full", () => {
    for (const s of SCENES.filter((x) => x !== "ripple")) {
      let blank = 0;
      let full = 0;
      for (let i = 0; i < 200; i++) {
        const d = countDots(frame(s, i * 0.1));
        if (d < 3) blank++;
        if (d > 110) full++;
      }
      expect(blank, `${s} is blank`).toBeLessThan(8);
      expect(full, `${s} is nearly full`).toBe(0);
    }
  });

  it("life has live cells that change, and starts over with a different pattern", () => {
    expect(frame("life", 0.2)).not.toBe(frame("life", 0.9));
    expect(frame("life", 0.2)).not.toBe(frame("life", 8.2)); // the next pattern
    expect(frame("life", 3.3)).toBe(frame("life", 3.3));
  });

  it("the Lorenz butterfly is drawn from the first picture, and wanders over the whole canvas", () => {
    expect(countDots(frame("lorenz", 0))).toBeGreaterThan(10);
    const xs = new Set<number>();
    for (let i = 0; i < 100; i++) dotsOf(frame("lorenz", i * 0.17)).forEach(([x]) => xs.add(x));
    expect(xs.size, "it reaches both wings").toBeGreaterThan(9);
  });

  it("the radar sweep goes round: the bright line is somewhere else a moment later", () => {
    expect(frame("radar", 0.1)).not.toBe(frame("radar", 0.5));
    expect(frame("radar", 0.1)).not.toBe(frame("radar", 0.9));
  });

  it("the rain falls and every column has something falling now and then", () => {
    const cols = new Set<number>();
    for (let i = 0; i < 80; i++) dotsOf(frame("rain", i * 0.11)).forEach(([x]) => cols.add(x));
    expect(cols.size).toBe(12);
  });
});

describe("the adjustable look", () => {
  it("accepts only the choices that exist, and falls back to the defaults", () => {
    expect(parseSize("xl")).toBe("xl");
    expect(parseSize("huge")).toBe(DEFAULT_SIZE);
    expect(parseSpeed("fast")).toBe("fast");
    expect(parseSpeed("1.5")).toBe(DEFAULT_SPEED);
    expect(parseColor("rainbow")).toBe("rainbow");
    expect(parseColor("#ff0000")).toBe(DEFAULT_COLOR);
    expect(parseColor(null)).toBe(DEFAULT_COLOR);
  });

  it("remembers each choice on its own", () => {
    setThinkingSize("l");
    setThinkingSpeed("fast");
    setThinkingColor("rainbow");
    expect([thinkingSize.value, thinkingSpeed.value, thinkingColor.value]).toEqual(["l", "fast", "rainbow"]);
    expect(store.get("harness.thinkingSize")).toBe("l");
    expect(store.get("harness.thinkingSpeed")).toBe("fast");
    expect(store.get("harness.thinkingColor")).toBe("rainbow");
  });

  it("faster speeds run time faster, slower ones slower, and normal is real time", () => {
    expect(SPEED_FACTOR.normal).toBe(1);
    expect(SPEED_FACTOR.slow).toBeLessThan(1);
    expect(SPEED_FACTOR.fast).toBeGreaterThan(1);
    expect(SPEED_FACTOR.frantic).toBeGreaterThan(SPEED_FACTOR.fast);
    expect(SPEEDS.map((s) => SPEED_FACTOR[s])).toEqual([...SPEEDS.map((s) => SPEED_FACTOR[s])].sort((a, b) => a - b));
  });

  it("has a few sizes in order, and colours", () => {
    expect(SIZES).toEqual(["s", "m", "l", "xl"]);
    expect(COLORS).toContain("accent");
    expect(COLORS).toContain("rainbow");
  });
});
