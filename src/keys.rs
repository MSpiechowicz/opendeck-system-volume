//! Per-key state and what a press does. Volume and mute keys always act on the current
//! (default) device, so after a device switch they follow it. Nothing here waits:
//! a press updates the local state at once and returns the `pactl` call to make.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::audio::{Device, Side, Snapshot};
use crate::render::{self, Anim, DevView, Model, PRESS_MS, js_round};

pub const PREFIX: &str = "io.github.mspiechowicz.systemvolume.";
const SLIDE_MS: f64 = 320.0;

pub fn defaults() -> Map<String, Value> {
	let Value::Object(m) = json!({ "step": 5, "max": 100, "color": "#20c9b5", "mutedColor": "#ff4b5c", "devices": [] }) else {
		unreachable!()
	};
	m
}

/// `{ ...DEFAULTS, ...settings }`
pub fn with_defaults(settings: &Value) -> Map<String, Value> {
	let mut m = defaults();
	if let Some(s) = settings.as_object() {
		m.extend(s.iter().map(|(k, v)| (k.clone(), v.clone())));
	}
	m
}

/// JavaScript's `Number(v)` for settings values (missing -> NaN).
fn to_number(v: Option<&Value>) -> f64 {
	match v {
		None => f64::NAN,
		Some(Value::Null) => 0.0,
		Some(Value::Bool(b)) => *b as u8 as f64,
		Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
		Some(Value::String(s)) => {
			let s = s.trim();
			if s.is_empty() { 0.0 } else { s.parse().unwrap_or(f64::NAN) }
		}
		Some(_) => f64::NAN,
	}
}

/// `Number(v) || fallback`
fn number_or(v: Option<&Value>, fallback: f64) -> f64 {
	let n = to_number(v);
	if n == 0.0 || n.is_nan() { fallback } else { n }
}

/// A short name for a device: the part in [brackets] (HDMI monitors), else the
/// description without the usual "Analog Stereo"-style suffix.
pub fn short_name(label: &str) -> String {
	static BRACKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\s*$").unwrap());
	static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
		Regex::new(r"(?i)\s+(analog(owe|ique|ico)?|digital|cyfrowe|num[ée]rique)?\s*(stereo|st[ée]r[ée]o|mono|surround[\s\d.]*)(\s*\(.*\))?$").unwrap()
	});
	if let Some(c) = BRACKET.captures(label) {
		return c[1].to_string();
	}
	let s = SUFFIX.replace(label, "");
	let s = s.trim();
	if s.is_empty() { label.into() } else { s.into() }
}

pub struct Key {
	/// Short action name: up, down, mute, output, micup, micdown, micmute, input
	pub action: String,
	pub side: Side,
	pub settings: Map<String, Value>,
	pub press_at: f64, // ms; 0 = no press animation running
	pub failed: bool,
	pub repeat: Option<tokio::task::AbortHandle>,
	last_svg: String,
	level: Option<f64>, // shown (tweened) level and mute
	mute: Option<f64>,
	slide: Option<(DevView, f64)>, // (from device, start ms)
	shown_device: Option<DevView>,
}

/// What a press asks the sound server to do, after the local state was updated.
#[derive(Debug, PartialEq)]
pub enum Act {
	/// Nothing to do; true = fine, false = failed
	Done(bool),
	Volume { side: Side, name: String, volume: f64, unmute: bool },
	Mute { side: Side, name: String },
	Default { side: Side, name: String },
}

pub fn current(snap: &Snapshot, side: Side) -> Option<&Device> {
	let s = snap.side(side);
	s.devices.iter().find(|d| d.name == s.default)
}

fn current_mut(snap: &mut Snapshot, side: Side) -> Option<&mut Device> {
	let s = snap.side_mut(side);
	s.devices.iter_mut().find(|d| d.name == s.default)
}

fn truthy_str(v: &Value) -> Option<&str> {
	v.as_str().filter(|s| !s.is_empty())
}

impl Key {
	pub fn new(action: &str, settings: &Value) -> Self {
		let action = action.strip_prefix(PREFIX).unwrap_or(action).to_string();
		let side = if matches!(action.as_str(), "micup" | "micdown" | "micmute" | "input") { Side::Input } else { Side::Output };
		Self {
			action,
			side,
			settings: with_defaults(settings),
			press_at: 0.0,
			failed: false,
			repeat: None,
			last_svg: String::new(),
			level: None,
			mute: None,
			slide: None,
			shown_device: None,
		}
	}

	pub fn is_switch(&self) -> bool {
		self.action == "output" || self.action == "input"
	}

	pub fn repeats(&self) -> bool {
		matches!(self.action.as_str(), "up" | "down" | "micup" | "micdown")
	}

	pub fn stop_repeat(&mut self) {
		if let Some(h) = self.repeat.take() {
			h.abort();
		}
	}

	/// The devices this switch key cycles through: the user's list (in its order, only
	/// the ones present and plugged in now), or every such device when the list is empty.
	/// The current device always stays in, so the key can show where it is.
	pub fn cycle(&self, snap: &Snapshot) -> Vec<DevView> {
		let def = &snap.side(self.side).default;
		let all: Vec<&Device> = snap.side(self.side).devices.iter().filter(|d| d.available || &d.name == def).collect();
		let empty = vec![];
		let list: Vec<DevView> = self
			.settings
			.get("devices")
			.and_then(Value::as_array)
			.unwrap_or(&empty)
			.iter()
			.filter_map(|m| {
				let d = all.iter().find(|x| Some(x.name.as_str()) == m["name"].as_str())?;
				Some(DevView {
					name: d.name.clone(),
					label: truthy_str(&m["label"]).map(String::from).unwrap_or_else(|| short_name(&d.label)),
					icon: truthy_str(&m["icon"]).map(String::from).unwrap_or_else(|| d.icon.clone()),
				})
			})
			.collect();
		if !list.is_empty() {
			return list;
		}
		all.iter().map(|d| DevView { name: d.name.clone(), label: short_name(&d.label), icon: d.icon.clone() }).collect()
	}

	fn model(&mut self, snap: &Snapshot, now: f64) -> Model {
		let mut m = Model {
			action: self.action.clone(),
			ok: snap.ok,
			color: self.settings.get("color").and_then(Value::as_str).map(String::from),
			muted_color: self.settings.get("mutedColor").and_then(Value::as_str).map(String::from),
			..Default::default()
		};
		let dev = current(snap, self.side);
		if self.is_switch() {
			let list = self.cycle(snap);
			let def = &snap.side(self.side).default;
			let i = list.iter().position(|d| &d.name == def);
			let shown = match i {
				Some(i) => Some(list[i].clone()),
				None => dev.map(|d| DevView { name: d.name.clone(), label: short_name(&d.label), icon: d.icon.clone() }),
			};
			// start the slide whenever the device changes, whoever changed it
			if let (Some(shown), Some(prev)) = (&shown, &self.shown_device)
				&& prev.name != shown.name
			{
				self.slide = Some((prev.clone(), now));
			}
			if let Some(s) = &shown {
				self.shown_device = Some(s.clone());
			}
			m.device = shown;
			m.dots = Some((list.len() as i64, i.map_or(-1, |i| i as i64)));
			if let Some((from, at)) = &self.slide {
				let p = (now - at) / SLIDE_MS;
				if p >= 1.0 {
					self.slide = None;
				} else {
					m.from = Some(from.clone());
					m.slide = Some(p);
				}
			}
			return m;
		}
		let Some(dev) = dev else {
			m.missing = true;
			return m;
		};
		m.percent = Some(js_round(dev.volume * 100.0) as i64);
		m.level = self.level.unwrap_or(dev.volume);
		m.muted = self.mute.unwrap_or(if dev.muted { 1.0 } else { 0.0 });
		m
	}

	/// Whether the key still needs frames: a press, a slide, a hold or a level easing in.
	pub fn animating(&self, snap: &Snapshot) -> bool {
		if self.press_at > 0.0 || self.slide.is_some() || self.repeat.is_some() {
			return true;
		}
		let Some(dev) = current(snap, self.side) else {
			return false;
		};
		self.level.is_some_and(|l| (l - dev.volume).abs() > 0.002)
			|| self.mute.is_some_and(|m| (m - if dev.muted { 1.0 } else { 0.0 }).abs() > 0.01)
	}

	/// Eases the shown level / mute towards the real ones.
	pub fn step(&mut self, snap: &Snapshot, dt: f64) {
		let Some(dev) = current(snap, self.side) else {
			return;
		};
		let (tv, tm) = (dev.volume, if dev.muted { 1.0 } else { 0.0 });
		let mut level = self.level.map_or(tv, |l| l + (tv - l) * (dt * 16.0).min(1.0));
		let mut mute = self.mute.map_or(tm, |m| m + (tm - m) * (dt * 12.0).min(1.0));
		if (level - tv).abs() < 0.002 {
			level = tv;
		}
		if (mute - tm).abs() < 0.01 {
			mute = tm;
		}
		(self.level, self.mute) = (Some(level), Some(mute));
	}

	fn anim(&mut self, now: f64) -> Anim {
		if self.press_at == 0.0 {
			return Anim::IDLE;
		}
		let k = (now - self.press_at) / PRESS_MS;
		if k >= 1.0 {
			self.press_at = 0.0;
			self.failed = false;
			return Anim::IDLE;
		}
		Anim { k, failed: self.failed }
	}

	/// The key's image as a data URL, if it changed (or `force`).
	pub fn render(&mut self, snap: &Snapshot, force: bool, now: f64) -> Option<String> {
		let m = self.model(snap, now);
		let a = self.anim(now);
		let svg = render::render_key(&m, a);
		if !force && svg == self.last_svg {
			return None;
		}
		let url = format!("data:image/svg+xml;base64,{}", base64(svg.as_bytes()));
		self.last_svg = svg;
		Some(url)
	}

	/// Starts the press animation (not again for each repeat of a hold).
	pub fn start_press(&mut self, repeat: bool, now: f64) {
		if !repeat || self.press_at == 0.0 {
			self.press_at = now;
			self.failed = false;
		}
	}

	/// The press could not be done: flash red and stop repeating.
	pub fn fail(&mut self, now: f64) {
		self.failed = true;
		self.press_at = now;
		self.stop_repeat();
	}

	/// What a press does. The local state is updated at once (the keys move straight
	/// away); `pactl subscribe` then confirms it.
	pub fn act(&self, snap: &mut Snapshot) -> Act {
		let side = self.side;
		match self.action.as_str() {
			"up" | "down" | "micup" | "micdown" => {
				let step = number_or(self.settings.get("step"), 5.0).clamp(1.0, 25.0) / 100.0;
				let d = if self.action.ends_with("down") { -step } else { step };
				let max = number_or(self.settings.get("max"), 100.0).clamp(100.0, 150.0) / 100.0;
				let Some(dev) = current_mut(snap, side) else {
					return Act::Done(false);
				};
				let next = (js_round((dev.volume + d) * 100.0) / 100.0).clamp(0.0, max);
				if next == dev.volume && !(d > 0.0 && dev.muted) {
					return Act::Done(true); // already at the end: nothing to do
				}
				dev.volume = next;
				if d > 0.0 {
					dev.muted = false;
				}
				Act::Volume { side, name: dev.name.clone(), volume: next, unmute: d > 0.0 }
			}
			"mute" | "micmute" => {
				let Some(dev) = current_mut(snap, side) else {
					return Act::Done(false);
				};
				dev.muted = !dev.muted;
				Act::Mute { side, name: dev.name.clone() }
			}
			"output" | "input" => {
				let list = self.cycle(snap);
				if list.is_empty() {
					return Act::Done(false);
				}
				let def = &mut snap.side_mut(side).default;
				let i = list.iter().position(|d| &d.name == def).map_or(-1, |i| i as i64);
				let next = &list[((i + 1) as usize) % list.len()];
				if &next.name == def {
					return Act::Done(true);
				}
				*def = next.name.clone();
				Act::Default { side, name: next.name.clone() }
			}
			_ => Act::Done(false),
		}
	}

	/// The panel's view of this key's side: every device, the default and the settings.
	pub fn status(&self, snap: &Snapshot) -> Value {
		let s = snap.side(self.side);
		json!({
			"type": "status", "ok": snap.ok, "side": self.side.name(), "settings": self.settings, "default": s.default,
			"devices": s.devices.iter().map(|d| json!({
				"name": d.name, "label": d.label, "short": short_name(&d.label), "icon": d.icon,
				"volume": js_round(d.volume * 100.0) as i64, "muted": d.muted, "available": d.available,
			})).collect::<Vec<_>>(),
		})
	}
}

fn base64(data: &[u8]) -> String {
	const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
	let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
	for c in data.chunks(3) {
		let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
		out.push(T[(n >> 18) as usize & 63] as char);
		out.push(T[(n >> 12) as usize & 63] as char);
		out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
		out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::audio::SideState;

	fn dev(name: &str, volume: f64, muted: bool) -> Device {
		Device { name: name.into(), label: format!("{name} Analog Stereo"), volume, muted, icon: "speaker".into(), available: true }
	}

	fn snap() -> Snapshot {
		Snapshot {
			ok: true,
			output: SideState { default: "a".into(), devices: vec![dev("a", 0.5, true), dev("b", 1.0, false)] },
			input: SideState { default: "mic".into(), devices: vec![dev("mic", 0.98, false)] },
		}
	}

	#[test]
	fn short_names() {
		assert_eq!(short_name("Navi 31 HDMI/DP Audio Cyfrowe stereo (HDMI) [LG ULTRAGEAR]"), "LG ULTRAGEAR");
		assert_eq!(short_name("fifine SC3 Analogowe stereo"), "fifine SC3");
		assert_eq!(short_name("Built-in Audio Analog Stereo"), "Built-in Audio");
		assert_eq!(short_name("USB Audio Speakers"), "USB Audio Speakers");
		assert_eq!(short_name("Stereo"), "Stereo");
	}

	#[test]
	fn volume_up_unmutes_and_caps() {
		let mut s = snap();
		let k = Key::new("io.github.mspiechowicz.systemvolume.up", &json!({ "step": 10 }));
		assert_eq!(k.act(&mut s), Act::Volume { side: Side::Output, name: "a".into(), volume: 0.6, unmute: true });
		assert!(!s.output.devices[0].muted);
		let mic = Key::new("micup", &Value::Null);
		assert_eq!(mic.act(&mut s), Act::Volume { side: Side::Input, name: "mic".into(), volume: 1.0, unmute: true });
		assert_eq!(mic.act(&mut s), Act::Done(true)); // at 100 %, the cap
	}

	#[test]
	fn switch_cycles_the_users_list() {
		let mut s = snap();
		let k = Key::new("output", &json!({ "devices": [{ "name": "b", "label": "Desk" }, { "name": "gone" }] }));
		assert_eq!(k.cycle(&s).iter().map(|d| d.label.as_str()).collect::<Vec<_>>(), ["Desk"]);
		assert_eq!(k.act(&mut s), Act::Default { side: Side::Output, name: "b".into() });
		assert_eq!(k.act(&mut s), Act::Done(true)); // only one device in the list
	}

	#[test]
	fn switch_skips_an_empty_jack() {
		let mut s = snap();
		s.output.devices.push(Device { available: false, ..dev("hp", 1.0, false) });
		let k = Key::new("output", &json!({ "devices": [{ "name": "hp" }, { "name": "a" }] }));
		assert_eq!(k.cycle(&s).iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["a"]);
		s.output.default = "b".into(); // not in the list: the press goes to the first usable one
		assert_eq!(k.act(&mut s), Act::Default { side: Side::Output, name: "a".into() });
	}

	#[test]
	fn missing_device_fails() {
		let mut s = snap();
		s.output.default = "nope".into();
		assert_eq!(Key::new("mute", &Value::Null).act(&mut s), Act::Done(false));
	}
}
