// Fuzzy matching for the command palette: the letters you type must appear in order (not next to each other), and the
// best-looking placement wins: letters at the start of a word or file name, one after another, near the start.

export interface Match {
  /** higher is better; only comparable between matches of the same query */
  score: number;
  /** index in the text of each matched letter, for highlighting */
  positions: number[];
}

const NONE = -1e9;
const GAP = 1; // each skipped letter between two matched ones
const RUN = 10; // a matched letter right after the previous one: a solid run beats letters that each start a word
const START = 8; // first letter of the text, or of a word (after / \ _ - . : or a space)
const HUMP = 6; // an upper-case letter after a lower-case one (camelCase)
const CASE = 1; // typed in the same case as the text

const isSep = (c: string) => c === " " || c === "/" || c === "\\" || c === "_" || c === "-" || c === "." || c === ":";

/** How good a place `i` of `text` is for a match to begin or continue at. */
function boundary(text: string, i: number): number {
  if (i === 0) return START;
  const p = text[i - 1];
  if (isSep(p)) return START;
  if (p === p.toLowerCase() && p !== p.toUpperCase() && text[i] !== text[i].toLowerCase()) return HUMP;
  return 0;
}

/** One word of the query against the text: the best placement of its letters, or null. */
function matchWord(word: string, text: string): Match | null {
  const n = text.length;
  const m = word.length;
  if (m === 0) return { score: 0, positions: [] };
  if (m > n) return null;
  const lt = text.toLowerCase();
  const lw = word.toLowerCase();
  // f[j][i]: best score with word[0..=j] placed and word[j] at text[i]; from[j][i]: where word[j-1] went
  const f: Float64Array[] = [];
  const from: Int32Array[] = [];
  for (let j = 0; j < m; j++) {
    f.push(new Float64Array(n).fill(NONE));
    from.push(new Int32Array(n).fill(-1));
  }
  // g: best f[j-1][k] - GAP*(i-1-k) over k <= i-1, kept with the k it came from
  for (let j = 0; j < m; j++) {
    let bestPrev = NONE;
    let bestPrevAt = -1;
    for (let i = 0; i < n; i++) {
      // the best earlier place for letter j-1 that leaves at least one letter between (k <= i-2), decayed to i
      if (j > 0 && i >= 2) {
        const k = i - 2;
        const cand = f[j - 1][k];
        if (bestPrev > NONE) bestPrev -= GAP;
        if (cand > bestPrev) {
          bestPrev = cand;
          bestPrevAt = k;
        }
      }
      if (lt[i] !== lw[j]) continue;
      const here = boundary(text, i) + (text[i] === word[j] ? CASE : 0);
      if (j === 0) {
        f[0][i] = here - i * 0.5; // a match that starts earlier is better
        continue;
      }
      let best = NONE;
      let at = -1;
      if (i >= 1 && f[j - 1][i - 1] > NONE) {
        best = f[j - 1][i - 1] + RUN;
        at = i - 1;
      }
      // earlier than the letter before this one: at least one letter was skipped between them
      if (bestPrev > NONE && bestPrev - GAP > best) {
        best = bestPrev - GAP;
        at = bestPrevAt;
      }
      if (at >= 0) {
        f[j][i] = best + here;
        from[j][i] = at;
      }
    }
  }
  let end = -1;
  let top = NONE;
  for (let i = 0; i < n; i++) {
    if (f[m - 1][i] > top) {
      top = f[m - 1][i];
      end = i;
    }
  }
  if (end < 0) return null;
  const positions = new Array<number>(m);
  for (let j = m - 1, i = end; j >= 0; j--) {
    positions[j] = i;
    i = from[j][i];
  }
  return { score: top, positions };
}

/**
 * Match what you typed against `text`. Words in the query (split at spaces) must each match; case is ignored.
 * Null when some letter cannot be placed in order. An empty query matches everything with score 0.
 */
export function fuzzyMatch(query: string, text: string): Match | null {
  const words = query.split(/\s+/).filter(Boolean);
  if (words.length === 0) return { score: 0, positions: [] };
  let score = 0;
  const all = new Set<number>();
  for (const w of words) {
    const r = matchWord(w, text);
    if (!r) return null;
    score += r.score;
    r.positions.forEach((p) => all.add(p));
  }
  // between equally good matches, the shorter text is the closer one
  return { score: score - text.length * 0.02, positions: [...all].sort((a, b) => a - b) };
}

/**
 * A file path: the file's name counts for more than the folders before it (typing "state" finds state.ts before
 * src/statements/other.ts). Positions are in the whole path.
 */
export function fuzzyMatchPath(query: string, path: string): Match | null {
  const cut = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1;
  const whole = fuzzyMatch(query, path);
  if (cut === 0) return whole;
  const name = fuzzyMatch(query, path.slice(cut));
  if (name && (!whole || name.score + 12 > whole.score)) {
    return { score: name.score + 12, positions: name.positions.map((p) => p + cut) };
  }
  return whole;
}

/** The items that match, best first (ties keep their order), at most `limit`. With an empty query: the first `limit`. */
export function rank<T>(items: T[], query: string, text: (t: T) => string, limit = 50, match: (q: string, s: string) => Match | null = fuzzyMatch): { item: T; match: Match }[] {
  if (!query.trim()) return items.slice(0, limit).map((item) => ({ item, match: { score: 0, positions: [] } }));
  const out: { item: T; match: Match; i: number }[] = [];
  items.forEach((item, i) => {
    const m = match(query, text(item));
    if (m) out.push({ item, match: m, i });
  });
  out.sort((a, b) => b.match.score - a.match.score || a.i - b.i);
  return out.slice(0, limit).map(({ item, match }) => ({ item, match }));
}

/** Split `text` into runs that are matched or not, for highlighting. */
export function highlight(text: string, positions: number[]): { text: string; hit: boolean }[] {
  const hit = new Set(positions);
  const out: { text: string; hit: boolean }[] = [];
  for (let i = 0; i < text.length; i++) {
    const h = hit.has(i);
    const last = out[out.length - 1];
    if (last && last.hit === h) last.text += text[i];
    else out.push({ text: text[i], hit: h });
  }
  return out;
}
