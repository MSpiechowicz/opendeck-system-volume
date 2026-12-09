// System Volume key renderer: pure functions -> 144x144 SVG frames.
//
// Every key is a round badge in the key's colour. Volume / mute keys show the level as
// a ring around the badge and the percentage below; muted turns them the muted colour
// and slashes the glyph. Device keys show the device's icon, its name and one dot per
// device in the key's list. Press = squish + a spark lapping the border.
//
// m = { action, ok, color, mutedColor, level 0..1.5 (shown, tweened), muted 0..1 (tweened),
//       percent, missing, device: { icon, label }, from: { icon } | null, slide 0..1,
//       dots: { n, i } }
// a = { k: 0..1 press animation progress (1 = idle), failed }

const BG = "#0d1117", TEXT = "#e8eaed", MUTED_TXT = "#9aa0a6", FAIL = "#ff5252";
const f1 = (n) => Math.round(n * 10) / 10;
const esc = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const hex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
function mix(c, k, bg = BG) {
  const a = hex(c), b = hex(bg);
  return "#" + a.map((v, i) => Math.round(v * k + b[i] * (1 - k)).toString(16).padStart(2, "0")).join("");
}
const darker = (c, f = 0.78) => "#" + hex(c).map((v) => Math.round(v * f).toString(16).padStart(2, "0")).join("");
function lerpColor(a, b, t) {
  const x = hex(a), y = hex(b);
  return "#" + x.map((v, i) => Math.round(v + (y[i] - v) * t).toString(16).padStart(2, "0")).join("");
}
const ok = (c, d) => (/^#[0-9a-f]{6}$/i.test(c || "") ? c.toLowerCase() : d);

const TILE = `x="9" y="9" width="126" height="126" rx="14"`;
const open = () => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144"><rect width="144" height="144" rx="10" fill="${BG}"/>`;

function fitLabel(text, maxW, maxSize) {
  let txt = text, size = Math.min(maxSize, Math.floor(maxW / (txt.length * 0.6)));
  while (size < 9 && txt.length > 1) { txt = txt.slice(0, -1); size = Math.min(maxSize, Math.floor(maxW / ((txt.length + 1) * 0.6))); }
  return { txt: txt === text ? txt : txt.trimEnd() + "…", size: Math.max(9, size) };
}
function label(text, y, color = MUTED_TXT, max = 13, weight = 700) {
  if (!text) return "";
  const { txt, size } = fitLabel(text, 112, max);
  return `<text x="72" y="${y}" text-anchor="middle" font-family="sans-serif" font-weight="${weight}" font-size="${size}" fill="${color}">${esc(txt)}</text>`;
}

// ---- border spark, squish, fail flash (same family pieces as the other plugins) ----
const RR = { x: 9, y: 9, w: 126, h: 126, r: 14 };
const PERIM = 2 * (RR.w + RR.h - 4 * RR.r) + 2 * Math.PI * RR.r;
function rrPath() { const { x, y, w, h, r } = RR; return `M${x + w / 2},${y} L${x + w - r},${y} A${r},${r} 0 0 1 ${x + w},${y + r} L${x + w},${y + h - r} A${r},${r} 0 0 1 ${x + w - r},${y + h} L${x + r},${y + h} A${r},${r} 0 0 1 ${x},${y + h - r} L${x},${y + r} A${r},${r} 0 0 1 ${x + r},${y} Z`; }
function runner(c, k) {
  const head = (k * 2 * PERIM) % PERIM, seg = 46, fade = Math.min(1, k * 6, (1 - k) * 5);
  const dash = `stroke-dasharray="${seg} ${f1(PERIM - seg)}" stroke-dashoffset="${f1(seg - head)}"`;
  return `<path d="${rrPath()}" fill="none" stroke="${c}" stroke-opacity="${f1(0.3 * fade)}" stroke-width="10" stroke-linecap="round" ${dash}/>` +
    `<path d="${rrPath()}" fill="none" stroke="#ffffff" stroke-opacity="${f1(fade)}" stroke-width="3.5" stroke-linecap="round" ${dash}/>`;
}
const PRESS_MS = 700;
function squish(k) {
  const t = (k * PRESS_MS) / 1000;
  if (t < 0.07) return 1 - (t / 0.07) * 0.08;
  if (t < 0.32) return 0.92 + 0.08 * (1 - Math.cos(((t - 0.07) / 0.25) * Math.PI)) / 2;
  return 1;
}
const scaled = (s, inner) => (s >= 0.999 ? inner : `<g transform="translate(72 72) scale(${Math.round(s * 1000) / 1000}) translate(-72 -72)">${inner}</g>`);
function failFlash(a) {
  if (!a.failed || a.k >= 1) return "";
  const o = Math.max(0, 1 - a.k * 1.6);
  return `<rect ${TILE} fill="${FAIL}" fill-opacity="${f1(o * 0.18)}" stroke="${FAIL}" stroke-opacity="${f1(o)}" stroke-width="4"/>`;
}

// ---- glyphs, drawn on a 48 grid and centred on their own bounding box ----
// G(inner, cx, cy, size): place 48-grid content centred on (cx, cy)
const G = (inner, cx, cy, size) => { const k = size / 48; return `<g transform="translate(${f1(cx - 24 * k)} ${f1(cy - 24 * k)}) scale(${Math.round(k * 1000) / 1000})">${inner}</g>`; };
const move = (dx, dy, inner) => `<g transform="translate(${dx} ${dy})">${inner}</g>`;
const SPK = (c) => `<path d="M6 18 h7 l11 -9 v30 l-11 -9 h-7 z" fill="${c}" stroke="${c}" stroke-width="3" stroke-linejoin="round"/>`;
function waves(c, level, mute) {
  // all three waves always drawn (the ones above the level faint, like the desktop's
  // icon), so the glyph keeps one outline at every level
  const w = [0, 1, 2].map((i) => Math.max(0, Math.min(1, level * 3 - i)));
  // concentric arcs round (24, 24), ±48° from the horizontal
  const arc = (r, o) => { const dx = f1(r * Math.cos(0.84)), dy = f1(r * Math.sin(0.84));
    return `<path d="M${f1(24 + dx)} ${f1(24 - dy)} A${r} ${r} 0 0 1 ${f1(24 + dx)} ${f1(24 + dy)}" fill="none" stroke="${c}" stroke-width="3.6" stroke-linecap="round" opacity="${f1(o)}"/>`; };
  const dim = 1 - 0.55 * mute, on = (v) => 0.28 + 0.72 * v;
  return arc(9, on(Math.max(w[0], mute)) * dim) + arc(15, on(Math.max(w[1], mute)) * dim) + arc(21, on(Math.max(w[2], mute)) * dim);
}
// the muted slash, drawn in from top-left, with a gap cut round it in the badge colour
function slash(c, cut, t, x0 = 7, y0 = 7, len = 34) {
  if (t <= 0.01) return "";
  const x1 = x0 + len * t, y1 = y0 + len * t;
  return `<path d="M${x0} ${y0} L${f1(x1)} ${f1(y1)}" stroke="${cut}" stroke-width="9" stroke-linecap="round"/>` +
    `<path d="M${x0} ${y0} L${f1(x1)} ${f1(y1)}" stroke="${c}" stroke-width="4" stroke-linecap="round"/>`;
}
const PLUS = (c, plus) => `<path d="M30 24 h14" stroke="${c}" stroke-width="4.5" stroke-linecap="round"/>` + (plus ? `<path d="M37 17 v14" stroke="${c}" stroke-width="4.5" stroke-linecap="round"/>` : "");
const MIC = (c) => `<rect x="18" y="5" width="12" height="23" rx="6" fill="${c}"/><path d="M12 21 a12 12 0 0 0 24 0" fill="none" stroke="${c}" stroke-width="3.6" stroke-linecap="round"/><path d="M24 33 v8 M17 42 h14" stroke="${c}" stroke-width="3.6" stroke-linecap="round"/>`;

// [measured] offsets so each glyph's bounding box sits on the centre
const GLYPHS = {
  speaker: (c, l, m, cut) => move(-1.65, 0, SPK(c) + waves(c, l, m) + slash(c, cut, m)),
  up: (c) => move(-1.4, 0, SPK(c) + PLUS(c, true)),
  down: (c) => move(-1.4, 0, SPK(c) + PLUS(c, false)),
  mic: (c, l, m, cut) => move(0, -0.15, MIC(c) + slash(c, cut, m, 9, 6, 30)),
  micUp: (c) => move(-0.3, -0.9, move(-9, 0.5, MIC(c)) + move(1, 0, PLUS(c, true))),
  micDown: (c) => move(-0.3, -0.9, move(-9, 0.5, MIC(c)) + move(1, 0, PLUS(c, false))),
};
const DEVICES = {
  speaker: (c) => move(0, -1, `<rect x="7" y="13" width="34" height="24" rx="10" fill="none" stroke="${c}" stroke-width="4"/><circle cx="17" cy="25" r="5" fill="${c}"/><circle cx="31" cy="25" r="5" fill="${c}"/>`),
  headphones: (c) => move(0, 0, `<path d="M9 30 v-6 a15 15 0 0 1 30 0 v6" fill="none" stroke="${c}" stroke-width="4" stroke-linecap="round"/><rect x="6" y="27" width="9" height="14" rx="4" fill="${c}"/><rect x="33" y="27" width="9" height="14" rx="4" fill="${c}"/>`),
  headset: (c) => move(0, -2.7, `<path d="M9 28 v-4 a15 15 0 0 1 30 0 v4" fill="none" stroke="${c}" stroke-width="4" stroke-linecap="round"/><rect x="6" y="26" width="9" height="14" rx="4" fill="${c}"/><rect x="33" y="26" width="9" height="14" rx="4" fill="${c}"/><path d="M12 40 q0 5 9 5" fill="none" stroke="${c}" stroke-width="2.5" stroke-linecap="round"/>`),
  monitor: (c) => move(0, -1.5, `<rect x="5" y="9" width="38" height="25" rx="4" fill="none" stroke="${c}" stroke-width="4"/><path d="M18 42 h12 M24 34 v8" stroke="${c}" stroke-width="4" stroke-linecap="round"/>`),
  mic: (c) => move(0, -0.4, MIC(c)),
  webcam: (c) => move(0, -0.5, `<circle cx="24" cy="20" r="13" fill="none" stroke="${c}" stroke-width="4"/><circle cx="24" cy="20" r="5" fill="${c}"/><path d="M14 42 h20 M24 33 v9" stroke="${c}" stroke-width="4" stroke-linecap="round"/>`),
};
const ICONS = Object.keys(DEVICES);

function disc(cx, cy, r, color, id) {
  return `<defs><linearGradient id="${id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${color}"/><stop offset="1" stop-color="${darker(color)}"/></linearGradient></defs>` +
    `<circle cx="${cx}" cy="${cy}" r="${r}" fill="url(#${id})"/>`;
}
function ring(cx, cy, r, v, color) {
  const C = 2 * Math.PI * r, frac = Math.max(0, Math.min(1, v));
  return `<circle cx="${cx}" cy="${cy}" r="${r}" fill="none" stroke="#ffffff" stroke-opacity="0.12" stroke-width="5"/>` +
    (frac > 0.01 ? `<circle cx="${cx}" cy="${cy}" r="${r}" fill="none" stroke="${color}" stroke-width="5" stroke-linecap="round" stroke-dasharray="${f1(C * frac)} ${f1(C)}" transform="rotate(-90 ${cx} ${cy})"/>` : "") +
    // above 100 %: a second, brighter lap
    (v > 1.005 ? `<circle cx="${cx}" cy="${cy}" r="${r}" fill="none" stroke="#ffffff" stroke-opacity="0.85" stroke-width="2" stroke-linecap="round" stroke-dasharray="${f1(C * Math.min(1, v - 1))} ${f1(C)}" transform="rotate(-90 ${cx} ${cy})"/>` : "");
}

const LEVEL_KEYS = { up: ["output", "up"], down: ["output", "down"], mute: ["output", "speaker"], micup: ["input", "micUp"], micdown: ["input", "micDown"], micmute: ["input", "mic"] };

function unavailable(text, a) {
  return open() + `<rect ${TILE} fill="#ffffff" fill-opacity="0.03" stroke="${MUTED_TXT}" stroke-opacity="0.5" stroke-width="2" stroke-dasharray="7 6"/>` +
    G(DEVICES.speaker(MUTED_TXT), 72, 58, 46) + label(text, 112, MUTED_TXT, 12) + failFlash(a) + `</svg>`;
}

function renderKey(m, a = { k: 1 }) {
  if (!m.ok) return unavailable("No audio server", a);
  const color = ok(m.color, "#20c9b5"), mutedColor = ok(m.mutedColor, "#ff4b5c");
  const s = a.k < 1 ? squish(a.k) : 1;
  const lv = LEVEL_KEYS[m.action];
  if (lv) {
    if (m.missing) return unavailable("Device not found", a);
    const mu = Math.max(0, Math.min(1, m.muted || 0));
    const col = lerpColor(color, mutedColor, mu);
    const isMute = lv[1] === "speaker" || lv[1] === "mic";
    // Mute keys show on / off only (no level: that's what the +/- keys are for): a bigger
    // badge, "Mute" while the sound is on, the muted colour + slash + "Muted" when off.
    const body = isMute
      ? disc(72, 58, 38, col, "d" + m.action) + G(GLYPHS[lv[1]]("#ffffff", 1, mu, col), 72, 58, 52)
      : ring(72, 60, 41, m.level || 0, col) + disc(72, 60, 33, col, "d" + m.action) + G(GLYPHS[lv[1]]("#ffffff", m.level || 0, 0, col), 72, 60, 46);
    const what = lv[1] === "mic" ? "Mic" : "Sound";
    const text = isMute ? `${what} ${mu > 0.5 ? "off" : "on"}` : mu > 0.5 ? "Muted" : m.percent == null ? "" : `${m.percent}%`;
    return open() + `<rect ${TILE} fill="${col}" fill-opacity="0.07" stroke="${col}" stroke-opacity="0.45" stroke-width="2"/>` +
      scaled(s, body) + label(text, 122, mu > 0.5 ? col : TEXT, 14) +
      (a.k < 1 ? runner(col, a.k) : "") + failFlash(a) + `</svg>`;
  }
  // device switch keys (output / input)
  if (!m.device) return unavailable(m.action === "input" ? "No microphone" : "No output", a);
  const p = Math.max(0, Math.min(1, m.slide == null ? 1 : m.slide)), e = 1 - Math.pow(1 - p, 3);
  const icon = (k) => DEVICES[k] || DEVICES[m.action === "input" ? "mic" : "speaker"];
  let inner = disc(72, 56, 33, color, "d" + m.action);
  if (m.from && e < 1) inner += `<g opacity="${f1(1 - e)}" transform="translate(${f1(-30 * e)} 0)">${G(icon(m.from.icon)("#ffffff"), 72, 56, 38)}</g>`;
  inner += `<g opacity="${f1(m.from ? e : 1)}" transform="translate(${f1(m.from ? 30 * (1 - e) : 0)} 0)">${G(icon(m.device.icon)("#ffffff"), 72, 56, 38)}</g>`;
  let dots = "";
  if (m.dots && m.dots.n > 1) {
    const n = Math.min(m.dots.n, 9), x0 = 72 - (n - 1) * 6;
    for (let i = 0; i < n; i++) dots += `<circle cx="${x0 + i * 12}" cy="124" r="${i === m.dots.i ? 3 : 2.2}" fill="${i === m.dots.i ? color : "#ffffff"}" fill-opacity="${i === m.dots.i ? 1 : 0.25}"/>`;
  }
  return open() + `<rect ${TILE} fill="${color}" fill-opacity="0.07" stroke="${color}" stroke-opacity="0.45" stroke-width="2"/>` +
    scaled(s, inner) + label(m.device.label, m.dots && m.dots.n > 1 ? 111 : 118, TEXT, 13) + dots +
    (a.k < 1 ? runner(color, a.k) : "") + failFlash(a) + `</svg>`;
}

const api = { renderKey, PRESS_MS, ICONS, DEVICES, GLYPHS, G, darker };
if (typeof module !== "undefined" && module.exports) module.exports = api;
else globalThis.VolRender = api;
