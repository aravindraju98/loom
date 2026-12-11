// The Liquid glass theme's lens: an SVG filter that bends what is under a glass piece near its edges, as light bends
// through the rounded edge of thick glass. CSS uses it as `backdrop-filter: url(#liquid-lens) …` (Chromium, which
// the app's webview is). The middle of the piece shows the content straight through.
//
// How: feDisplacementMap moves each pixel by (R - 0.5, G - 0.5) × scale, read from a map. The map is mid-grey (no
// move) in the middle and ramps up near the edges: on the left edge pixels are taken from further right, on the
// right edge from further left, and the same top and bottom, so the content looks pulled in around the rim.

/** A displacement map for one direction: a gradient ramping from `from` to 128 over `edge` percent at each end. */
function ramp(horizontal: boolean, edge: number): string {
  const ch = (v: number) => (horizontal ? `rgb(${v},0,0)` : `rgb(0,${v},0)`);
  const [x2, y2] = horizontal ? ["1", "0"] : ["0", "1"];
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" preserveAspectRatio="none">` +
    `<defs><linearGradient id="g" x1="0" y1="0" x2="${x2}" y2="${y2}">` +
    `<stop offset="0" stop-color="${ch(255)}"/><stop offset="${edge / 100}" stop-color="${ch(128)}"/>` +
    `<stop offset="${1 - edge / 100}" stop-color="${ch(128)}"/><stop offset="1" stop-color="${ch(0)}"/>` +
    `</linearGradient></defs><rect width="100" height="100" fill="url(#g)"/></svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

/** The filter's markup: the two ramps added together become the map. */
export function lensSvg(scale = 56, edge = 18): string {
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0" style="position:absolute" aria-hidden="true" focusable="false">` +
    `<filter id="liquid-lens" x="0" y="0" width="100%" height="100%" color-interpolation-filters="sRGB">` +
    `<feImage href="${ramp(true, edge)}" x="0" y="0" width="100%" height="100%" preserveAspectRatio="none" result="mx"/>` +
    `<feImage href="${ramp(false, edge)}" x="0" y="0" width="100%" height="100%" preserveAspectRatio="none" result="my"/>` +
    `<feComposite in="mx" in2="my" operator="arithmetic" k1="0" k2="1" k3="1" k4="0" result="map"/>` +
    `<feDisplacementMap in="SourceGraphic" in2="map" scale="${scale}" xChannelSelector="R" yChannelSelector="G"/>` +
    `</filter></svg>`
  );
}

/** Put the filter in the page once (it costs nothing until a theme uses it). */
export function ensureLens(doc: Document = document) {
  if (doc.getElementById("liquid-lens")) return;
  const host = doc.createElement("div");
  host.id = "liquid-lens-host";
  host.innerHTML = lensSvg();
  doc.body.appendChild(host);
}
