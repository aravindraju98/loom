// Builds ONE html file that shows every thinking animation, using the app's own code (src/asciiAnim.ts), so you can
// look at them and pick without starting the app:
//
//     node scripts/build-ascii-preview.mjs            (writes "Image for thinking/ascii-preview.html")
//
// Open the file in a browser. Light/dark and the speed can be changed on the page.
import { build } from "esbuild";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const out = process.argv[2] ?? join(here, "..", "Image for thinking", "ascii-preview.html");

const bundle = await build({
  entryPoints: [join(here, "..", "src", "asciiAnim.ts")],
  bundle: true, format: "iife", globalName: "Anim", write: false, minify: true, target: "es2020",
});
const code = bundle.outputFiles[0].text;

const html = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Thinking animations</title>
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  :root { --bg:#14161a; --panel:#1b1e24; --text:#dde1e8; --dim:#8a919d; --accent:#4fd1c5; --border:#2a2e36; }
  body.light { --bg:#f3f4f6; --panel:#fff; --text:#1d2128; --dim:#6a717d; --accent:#0e7c86; --border:#d8dbe1; }
  * { box-sizing: border-box; }
  body { margin:0; padding:28px; background:var(--bg); color:var(--text); font:15px/1.5 "Segoe UI", system-ui, sans-serif; }
  h1 { font-size:20px; margin:0 0 4px; } p.sub { margin:0 0 18px; color:var(--dim); }
  .bar { display:flex; gap:14px; align-items:center; margin-bottom:20px; color:var(--dim); font-size:13px; }
  .bar button { background:var(--panel); color:var(--text); border:1px solid var(--border); border-radius:6px; padding:5px 12px; cursor:pointer; }
  .grid { display:grid; grid-template-columns:repeat(auto-fill,minmax(300px,1fr)); gap:16px; }
  .card { background:var(--panel); border:1px solid var(--border); border-radius:12px; padding:16px 18px 14px; }
  .card h2 { margin:0 0 2px; font-size:15px; } .card .id { color:var(--dim); font-size:12px; margin-bottom:12px; }
  .row { display:flex; align-items:center; flex-wrap:wrap; gap:18px; min-height:80px; }
  .glyph { margin:0; color:var(--accent); white-space:pre; line-height:1; letter-spacing:0;
    font-family:"Cascadia Mono","DejaVu Sans Mono","Segoe UI Symbol","Noto Sans Symbols 2",monospace; }
  .a { font-size:9px; } .b { font-size:26px; } .ripple { font-weight:600; }
  .as-in-app { display:flex; align-items:center; gap:10px; color:var(--dim); font-size:14px; margin-top:12px; padding-top:10px; border-top:1px solid var(--border); }
  .as-in-app .glyph { font-size:9px; }
  small { color:var(--dim); }
</style></head><body>
<h1>Thinking animations</h1>
<p class="sub">Maths drawn with characters. Each one is shown at the size it has in the app, and larger.</p>
<div class="bar"><button id="theme">Light / dark</button><label>speed <input id="speed" type="range" min="0.25" max="3" step="0.05" value="1"></label><span id="fps"></span></div>
<div class="grid" id="grid"></div>
<script>${code}</script>
<script>
  const NAMES = { orbit:["Orbiting comet","a head with a tail circling a small blinking sun"], spiral:["Spiral galaxy","three arms of dots winding out"], rings:["Water rings","rings spreading out and thinning"],
    radar:["Radar sweep","a sweeping line with a tail, blips light up as it passes"], helix:["Double helix","two strands twisting round each other, with rungs"], knot:["Lissajous knot","x turns three times while y turns twice, with a tail"],
    lorenz:["Lorenz attractor","the butterfly of chaos: three equations, one path"], cube:["Turning cube","a wireframe cube on two axes, with perspective"], plasma:["Plasma","four sine waves added; a dot where the sum is high"],
    life:["Game of Life","Conway's cells on a wrapped board, restarted every few seconds"], rain:["Digital rain","a short trail falling down every column"], bars:["Equaliser","a bar per character, out of step"], ripple:["ASCII wave","plain letters: a wave with a bright head"] };
  const grid = document.getElementById("grid"), cards = [];
  for (const id of Anim.SCENES) {
    const n = Anim.NATURAL_SIZE[id];
    const c = document.createElement("div"); c.className = "card";
    c.innerHTML = '<h2>' + NAMES[id][0] + '</h2><div class="id">' + id + ' &middot; ' + n.cols + ' &times; ' + n.rows + ' characters &middot; ' + NAMES[id][1] + '</div>' +
      '<div class="row"><pre class="glyph a ' + id + '"></pre><pre class="glyph b ' + id + '"></pre></div>' +
      '<div class="as-in-app"><pre class="glyph ' + id + '"></pre><span>Thinking&hellip;</span></div>';
    grid.appendChild(c); cards.push({ id, cols: n.cols, els: c.querySelectorAll("pre") });
  }
  // square dots, as in the app: set the line height from the real width of a character (twice it), so a 6 x 3 box is a square
  function fit(c) { for (const el of c.els) { el.textContent = Anim.frame(c.id, 0); const w = el.getBoundingClientRect().width, fs = parseFloat(getComputedStyle(el).fontSize); if (w > 0) el.style.lineHeight = String(+((2 * (w / c.cols)) / fs).toFixed(4)); } }
  cards.forEach(fit); if (document.fonts) document.fonts.ready.then(() => cards.forEach(fit));
  let speed = 1, t0 = performance.now(), last = 0, frames = 0, fpsAt = t0;
  document.getElementById("speed").oninput = (e) => { const now = (performance.now() - t0) / 1000 * speed; speed = +e.target.value; t0 = performance.now() - now / speed * 1000; };
  document.getElementById("theme").onclick = () => document.body.classList.toggle("light");
  function tick(now) {
    if (now - last >= 50) { last = now; const t = (now - t0) / 1000 * speed;
      for (const c of cards) for (const el of c.els) el.textContent = Anim.frame(c.id, t);
      frames++; if (now - fpsAt > 1000) { document.getElementById("fps").textContent = frames + " pictures a second"; frames = 0; fpsAt = now; } }
    requestAnimationFrame(tick);
  }
  requestAnimationFrame(tick);
</script></body></html>`;
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, html);
console.log(`wrote ${out} (${Math.round(html.length / 1024)} KB)`);
