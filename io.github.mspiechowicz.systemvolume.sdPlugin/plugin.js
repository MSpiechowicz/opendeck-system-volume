// System Volume for OpenDeck: volume up / down / mute and output-device switching for
// the speakers, and the same four keys for the microphone. Volume and mute keys always
// act on the current (default) device, so after a device switch they follow it.
//
// Stream Deck SDK v2 protocol over the local WebSocket; zero dependencies (Node >= 22).

const A = require("./audio.js");
const { renderKey, PRESS_MS } = require("./render.js");

const args = {};
for (let i = 2; i < process.argv.length; i += 2) args[process.argv[i].replace(/^-+/, "")] = process.argv[i + 1];
const log = (...m) => console.error("[systemvolume]", ...m);

const PREFIX = "io.github.mspiechowicz.systemvolume.";
const SIDE = { up: "output", down: "output", mute: "output", output: "output", micup: "input", micdown: "input", micmute: "input", input: "input" };
const DEFAULTS = { step: 5, max: 100, color: "#20c9b5", mutedColor: "#ff4b5c", devices: [] };
const TICK_MS = 33;
const REFRESH_MS = 5000;       // fallback; `pactl subscribe` reports changes at once
const REPEAT_DELAY = 400, REPEAT_MS = 110;
const SLIDE_MS = 320;

// ---------- shared audio state ----------
let snap = { ok: true, output: { default: "", devices: [] }, input: { default: "", devices: [] } };
let loading = null;
function refresh() {
  if (!loading) loading = A.snapshot().catch(() => null).then((s) => { if (s) snap = s; loading = null; });
  return loading;
}
const current = (side) => snap[side].devices.find((d) => d.name === snap[side].default) || null;

// A short name for a device: the part in [brackets] (HDMI monitors), else the
// description without the usual "Analog Stereo"-style suffix.
function shortName(label) {
  const br = /\[([^\]]+)\]\s*$/.exec(label);
  if (br) return br[1];
  return label.replace(/\s+(analog(owe|ique|ico)?|digital|cyfrowe|num[ée]rique)?\s*(stereo|st[ée]r[ée]o|mono|surround[\s\d.]*)(\s*\(.*\))?$/i, "").trim() || label;
}

// ---------- per-key state ----------
class Key {
  constructor(context, action, settings = {}) {
    this.context = context;
    this.action = action.startsWith(PREFIX) ? action.slice(PREFIX.length) : action;
    this.side = SIDE[this.action] || "output";
    this.settings = { ...DEFAULTS, ...settings };
    this.pressAt = 0;
    this.failed = false;
    this.lastSvg = "";
    this.level = null;   // shown (tweened) level and mute
    this.mute = null;
    this.slide = null;   // { from: device, at }
    this.shownDevice = null;
    this.repeat = null;
  }
  // The devices this switch key cycles through: the user's list (in its order, only
  // the ones present now), or every device when the list is empty.
  cycle() {
    const all = snap[this.side].devices;
    const list = (this.settings.devices || []).map((m) => {
      const d = all.find((x) => x.name === m.name);
      return d ? { ...d, label: m.label || shortName(d.label), icon: m.icon || d.icon } : null;
    }).filter(Boolean);
    return list.length ? list : all.map((d) => ({ ...d, label: shortName(d.label) }));
  }
  model(now) {
    const s = this.settings, m = { action: this.action, ok: snap.ok, color: s.color, mutedColor: s.mutedColor };
    const dev = current(this.side);
    if (this.action === "output" || this.action === "input") {
      const list = this.cycle();
      const i = list.findIndex((d) => d.name === snap[this.side].default);
      const shown = i >= 0 ? list[i] : dev ? { ...dev, label: shortName(dev.label) } : null;
      // start the slide whenever the device changes, whoever changed it
      if (shown && this.shownDevice && this.shownDevice.name !== shown.name) this.slide = { from: this.shownDevice, at: now };
      if (shown) this.shownDevice = shown;
      m.device = shown;
      m.dots = { n: list.length, i };
      if (this.slide) {
        const p = (now - this.slide.at) / SLIDE_MS;
        if (p >= 1) this.slide = null; else { m.from = this.slide.from; m.slide = p; }
      }
      return m;
    }
    if (!dev) { m.missing = true; return m; }
    m.percent = Math.round(dev.volume * 100);
    m.level = this.level == null ? dev.volume : this.level;
    m.muted = this.mute == null ? (dev.muted ? 1 : 0) : this.mute;
    return m;
  }
  animating() {
    if (this.pressAt || this.slide || this.repeat) return true;
    const dev = current(this.side);
    if (!dev) return false;
    return (this.level != null && Math.abs(this.level - dev.volume) > 0.002) || (this.mute != null && Math.abs(this.mute - (dev.muted ? 1 : 0)) > 0.01);
  }
  step(dt) {
    // ease the shown level / mute towards the real ones
    const dev = current(this.side);
    if (!dev) return;
    const tv = dev.volume, tm = dev.muted ? 1 : 0;
    this.level = this.level == null ? tv : this.level + (tv - this.level) * Math.min(1, dt * 16);
    this.mute = this.mute == null ? tm : this.mute + (tm - this.mute) * Math.min(1, dt * 12);
    if (Math.abs(this.level - tv) < 0.002) this.level = tv;
    if (Math.abs(this.mute - tm) < 0.01) this.mute = tm;
  }
  anim(now) {
    if (!this.pressAt) return { k: 1 };
    const k = (now - this.pressAt) / PRESS_MS;
    if (k >= 1) { this.pressAt = 0; this.failed = false; return { k: 1 }; }
    return { k, failed: this.failed };
  }
  render(force = false, now = Date.now()) {
    const svg = renderKey(this.model(now), this.anim(now));
    if (!force && svg === this.lastSvg) return;
    this.lastSvg = svg;
    send({ event: "setImage", context: this.context, payload: { image: "data:image/svg+xml;base64," + Buffer.from(svg).toString("base64"), target: 0, state: 0 } });
  }
  async press(repeat = false) {
    if (!repeat || !this.pressAt) { this.pressAt = Date.now(); this.failed = false; }
    let ok = false;
    try { ok = await act(this); } catch (e) { log(this.action, e.message); }
    if (!ok) { this.failed = true; this.pressAt = Date.now(); this.stopRepeat(); }
    renderAll();
  }
  startRepeat() {
    this.stopRepeat();
    this.repeat = setTimeout(function again() { this.press(true); this.repeat = setTimeout(again.bind(this), REPEAT_MS); }.bind(this), REPEAT_DELAY);
  }
  stopRepeat() { clearTimeout(this.repeat); this.repeat = null; }
}

// What a press does. The local state is updated at once (the keys move straight
// away); `pactl subscribe` then confirms it.
async function act(k) {
  const side = k.side, s = k.settings, dev = current(side);
  switch (k.action) {
    case "up": case "down": case "micup": case "micdown": {
      if (!dev) return false;
      const step = Math.max(1, Math.min(25, Number(s.step) || 5)) / 100;
      const d = /down$/.test(k.action) ? -step : step;
      const max = Math.max(100, Math.min(150, Number(s.max) || 100)) / 100;
      const next = Math.max(0, Math.min(max, Math.round((dev.volume + d) * 100) / 100));
      if (next === dev.volume && !(d > 0 && dev.muted)) return true; // already at the end: nothing to do
      const before = dev.volume;
      dev.volume = next; if (d > 0) dev.muted = false;
      return A.changeVolume(side, dev.name, d, max, before);
    }
    case "mute": case "micmute": {
      if (!dev) return false;
      dev.muted = !dev.muted;
      return A.toggleMute(side, dev.name);
    }
    case "output": case "input": {
      const list = k.cycle();
      if (!list.length) return false;
      const i = list.findIndex((d) => d.name === snap[side].default);
      const next = list[(i + 1) % list.length];
      if (next.name === snap[side].default) return true;
      snap[side].default = next.name;
      return A.setDefault(side, next.name);
    }
    default:
      return false;
  }
}

// ---------- Stream Deck SDK v2 protocol ----------
let ws = null;
const keys = new Map();
function send(obj) { if (ws && ws.readyState === 1) ws.send(JSON.stringify(obj)); }
function renderAll(force = false) { const now = Date.now(); for (const k of keys.values()) { try { k.render(force, now); } catch (e) { log("render", e.message); } } }
function toPI(msg, context, payload) { send({ event: "sendToPropertyInspector", action: msg.action, context, payload }); }

function status(k) {
  const side = k.side;
  return { type: "status", ok: snap.ok, side, settings: k.settings, default: snap[side].default,
    devices: snap[side].devices.map((d) => ({ name: d.name, label: d.label, short: shortName(d.label), icon: d.icon, volume: Math.round(d.volume * 100), muted: d.muted })) };
}

function handle(msg) {
  const { event, context, payload = {} } = msg;
  const k = keys.get(context);
  switch (event) {
    case "willAppear": {
      const key = new Key(context, msg.action || "", payload.settings || {});
      keys.set(context, key);
      send({ event: "setTitle", context, payload: { title: "", target: 0, state: 0 } });
      key.render(true);
      // OpenDeck may put the action's default image up just after this (a freshly dragged
      // key), so send the live image again once the state is read, and once more later
      refresh().then(() => key.render(true));
      for (const ms of [400, 1200]) setTimeout(() => { if (keys.get(context) === key) key.render(true); }, ms);
      break;
    }
    case "didReceiveSettings":
      if (k && payload.settings) { k.settings = { ...DEFAULTS, ...payload.settings }; k.render(true); }
      break;
    case "willDisappear":
      if (k) k.stopRepeat();
      keys.delete(context);
      break;
    case "keyDown":
      if (!k) break;
      k.press().catch((e) => log("press", e.message));
      if (/^(mic)?(up|down)$/.test(k.action)) k.startRepeat(); // hold to keep changing
      break;
    case "keyUp":
      if (k) k.stopRepeat();
      break;
    case "sendToPlugin":
      if (!k) break;
      if (payload.type === "status") refresh().then(() => toPI(msg, context, status(k)));
      else if (payload.type === "settings" && payload.settings) {
        k.settings = { ...DEFAULTS, ...payload.settings };
        send({ event: "setSettings", context, payload: k.settings });
        k.render(true);
      }
      else if (payload.type === "colorsAll") {
        // the same colours on every key of this plugin
        for (const other of keys.values()) {
          other.settings = { ...other.settings, color: payload.color, mutedColor: payload.mutedColor };
          send({ event: "setSettings", context: other.context, payload: other.settings });
          other.render(true);
        }
      }
      break;
    default:
      break;
  }
}

let lastRefresh = 0, lastTick = Date.now();
function tick(now = Date.now()) {
  const dt = (now - lastTick) / 1000; lastTick = now;
  if (!keys.size) return;
  if (now - lastRefresh >= REFRESH_MS) { lastRefresh = now; refresh().then(() => renderAll()); }
  for (const k of keys.values()) {
    if (!k.animating()) continue;
    k.step(dt);
    try { k.render(false, now); } catch (e) { log("render", e.message); }
  }
}

let changeTimer = null;
function onAudioChange() {
  // a burst of events (one per channel / stream) -> one refresh
  clearTimeout(changeTimer);
  changeTimer = setTimeout(() => refresh().then(() => renderAll()), 40);
}

function connect() {
  if (!args.port || !args.pluginUUID || !args.registerEvent) {
    console.error("systemvolume: missing -port / -pluginUUID / -registerEvent");
    process.exit(1);
  }
  ws = new WebSocket(`ws://127.0.0.1:${args.port}`);
  ws.addEventListener("open", () => {
    ws.send(JSON.stringify({ event: args.registerEvent, uuid: args.pluginUUID }));
    log("registered", args.pluginUUID);
    A.subscribe(onAudioChange);
    setInterval(tick, TICK_MS);
  });
  ws.addEventListener("message", (e) => {
    let msg;
    try { msg = JSON.parse(e.data); } catch { return; }
    try { handle(msg); } catch (err) { log(err); }
  });
  ws.addEventListener("close", () => process.exit(0));
  ws.addEventListener("error", () => {});
}

if (require.main === module) connect();

module.exports = { Key, handle, tick, keys, act, shortName, refresh, _setSocket: (s) => { ws = s; }, _setSnap: (s) => { snap = s; } };
