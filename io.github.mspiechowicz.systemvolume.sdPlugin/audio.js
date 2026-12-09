// Audio backend: PulseAudio's `pactl`, which also drives PipeWire (pipewire-pulse) on
// every current desktop. Outputs are "sinks", microphones are "sources".
//
//   snapshot()                    -> { ok, output: Side, input: Side }
//     Side = { default: name, devices: [{ name, label, volume 0..1.5, muted, icon }] }
//   changeVolume(side, name, d, max), toggleMute(side, name), setDefault(side, name)
//   subscribe(onChange)           -> runs `pactl subscribe`, calls onChange on any change

const { execFile, spawn } = require("node:child_process");

const SIDES = { output: "sink", input: "source" };

function run(args, timeout = 3000) {
  return new Promise((resolve) => {
    execFile("pactl", args, { timeout, maxBuffer: 8 << 20 }, (err, stdout) => resolve(err ? null : stdout));
  });
}

// An icon for a device, guessed from what the system says about it. The user can
// pick another one for each device in the settings panel.
function guessIcon(side, d) {
  const p = d.properties || {}, text = `${d.name} ${d.description} ${p["device.form_factor"] || ""} ${p["device.icon_name"] || ""}`.toLowerCase();
  if (side === "input") {
    if (/webcam|camera/.test(text)) return "webcam";
    if (/headset|headphone/.test(text)) return "headset";
    return "mic";
  }
  if (/hdmi|displayport|monitor|\btv\b/.test(text)) return "monitor";
  if (/headset/.test(text)) return "headset";
  if (/headphone/.test(text)) return "headphones";
  return "speaker";
}

function avgVolume(vol) {
  const ch = Object.values(vol || {});
  if (!ch.length) return 0;
  return ch.reduce((a, c) => a + (Number(c.value) || 0), 0) / ch.length / 65536;
}

async function side(side) {
  const kind = SIDES[side];
  const [list, def] = await Promise.all([run(["-f", "json", "list", kind + "s"]), run([`get-default-${kind}`])]);
  if (list == null) return null;
  let items;
  try { items = JSON.parse(list); } catch { return null; }
  const devices = items
    // a microphone list without the "Monitor of <output>" pseudo sources
    .filter((d) => !(side === "input" && ((d.properties || {})["device.class"] === "monitor" || d.monitor_of_sink != null && d.monitor_of_sink !== "n/a" || /\.monitor$/.test(d.name))))
    .map((d) => ({ name: d.name, label: d.description || d.name, volume: avgVolume(d.volume), muted: !!d.mute, icon: guessIcon(side, d) }));
  return { default: (def || "").trim(), devices };
}

async function snapshot() {
  const [output, input] = await Promise.all([side("output"), side("input")]);
  if (!output && !input) return { ok: false, output: { default: "", devices: [] }, input: { default: "", devices: [] } };
  return { ok: true, output: output || { default: "", devices: [] }, input: input || { default: "", devices: [] } };
}

const target = (name, side) => name || `@DEFAULT_${SIDES[side].toUpperCase()}@`;

// Change by d (0.05 = 5 points), never below 0 or above max (1 = 100 %). Set as an
// absolute value so every channel ends up level and the cap is exact.
async function changeVolume(sideName, name, d, max = 1, current = null) {
  let v = current;
  if (v == null) {
    const s = await side(sideName);
    const dev = s && s.devices.find((x) => x.name === (name || s.default));
    if (!dev) return false;
    v = dev.volume;
  }
  const next = Math.max(0, Math.min(max, Math.round((v + d) * 100) / 100));
  const ok = (await run([`set-${SIDES[sideName]}-volume`, target(name, sideName), `${Math.round(next * 100)}%`])) != null;
  // turning the volume up unmutes, like the desktop's own volume keys
  if (ok && d > 0) await run([`set-${SIDES[sideName]}-mute`, target(name, sideName), "0"]);
  return ok;
}

async function toggleMute(sideName, name) {
  return (await run([`set-${SIDES[sideName]}-mute`, target(name, sideName), "toggle"])) != null;
}

// Make a device the default and move what is playing (or recording) over to it.
async function setDefault(sideName, name) {
  const kind = SIDES[sideName];
  if ((await run([`set-default-${kind}`, name])) == null) return false;
  const streams = await run(["-f", "json", "list", sideName === "output" ? "sink-inputs" : "source-outputs"]);
  let list = [];
  try { list = JSON.parse(streams || "[]"); } catch {}
  await Promise.all(list
    .filter((s) => !(s.properties || {})["application.id"]?.startsWith("org.PulseAudio.pavucontrol") && !/peak detect/i.test((s.properties || {})["media.name"] || ""))
    .map((s) => run([sideName === "output" ? "move-sink-input" : "move-source-output", String(s.index), name])));
  return true;
}

// `pactl subscribe` prints a line for every change anywhere (volume, mute, devices,
// default). Restarts itself if it dies (audio server restart, suspend).
function subscribe(onChange) {
  let child = null, stopped = false, timer = null;
  const start = () => {
    if (stopped) return;
    child = spawn("pactl", ["subscribe"], { stdio: ["ignore", "pipe", "ignore"] });
    child.stdout.on("data", (buf) => {
      if (/'(change|new|remove)' on (sink|source|server|card)/.test(String(buf))) onChange();
    });
    child.on("error", () => {});
    child.on("exit", () => { child = null; if (!stopped) timer = setTimeout(start, 2000); });
  };
  start();
  return () => { stopped = true; clearTimeout(timer); if (child) child.kill(); };
}

module.exports = { snapshot, changeVolume, toggleMute, setDefault, subscribe, guessIcon, SIDES };
