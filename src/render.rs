//! System Volume key renderer: pure functions -> 144x144 SVG frames.
//!
//! Every key is a round badge in the key's colour. Volume / mute keys show the level as
//! a ring around the badge and the percentage below; muted turns them the muted colour
//! and slashes the glyph. Device keys show the device's icon, its name and one dot per
//! device in the key's list. Press = squish + a spark lapping the border.

use std::f64::consts::PI;
use std::fmt::Write;

pub const PRESS_MS: f64 = 700.0;

/// A device as a switch key shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DevView {
	pub name: String,
	pub label: String,
	pub icon: String,
}

/// What a key shows. `level` and `muted` are the tweened values on screen.
#[derive(Clone, Debug, Default)]
pub struct Model {
	/// Short action name: up, down, mute, output, micup, micdown, micmute, input
	pub action: String,
	pub ok: bool,
	pub color: Option<String>,
	pub muted_color: Option<String>,
	pub level: f64,
	pub muted: f64,
	pub percent: Option<i64>,
	pub missing: bool,
	pub device: Option<DevView>,
	pub from: Option<DevView>,
	pub slide: Option<f64>,
	/// (number of devices in the list, index of the current one or -1)
	pub dots: Option<(i64, i64)>,
}

/// Press animation: `k` 0..1 progress (1 = idle), `failed` flashes the key red.
#[derive(Clone, Copy, Debug)]
pub struct Anim {
	pub k: f64,
	pub failed: bool,
}

impl Anim {
	pub const IDLE: Anim = Anim { k: 1.0, failed: false };
}

const BG: &str = "#0d1117";
const TEXT: &str = "#e8eaed";
const MUTED_TXT: &str = "#9aa0a6";
const FAIL: &str = "#ff5252";

/// Rounds half up (towards +inf), like JavaScript's Math.round.
pub fn js_round(x: f64) -> f64 {
	let f = x.floor();
	if x - f >= 0.5 { f + 1.0 } else { f }
}

/// Formats a number the way JavaScript prints it (shortest form, no "-0").
fn num(n: f64) -> String {
	if n == 0.0 { "0".into() } else { format!("{n}") }
}

fn r1(n: f64) -> f64 {
	js_round(n * 10.0) / 10.0
}

/// One decimal place, as text.
fn f1(n: f64) -> String {
	num(r1(n))
}

fn r3(n: f64) -> String {
	num(js_round(n * 1000.0) / 1000.0)
}

fn esc(s: &str) -> String {
	s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn hex(h: &str) -> [f64; 3] {
	let p = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0) as f64;
	[p(1), p(3), p(5)]
}

fn to_hex(c: [f64; 3]) -> String {
	format!("#{:02x}{:02x}{:02x}", js_round(c[0]) as u8, js_round(c[1]) as u8, js_round(c[2]) as u8)
}

fn darker(c: &str) -> String {
	let h = hex(c);
	to_hex([h[0] * 0.78, h[1] * 0.78, h[2] * 0.78])
}

fn lerp_color(a: &str, b: &str, t: f64) -> String {
	let (x, y) = (hex(a), hex(b));
	to_hex([0, 1, 2].map(|i| x[i] + (y[i] - x[i]) * t))
}

/// A "#rrggbb" colour in lower case, or the default.
fn valid_color(c: Option<&str>, d: &str) -> String {
	match c {
		Some(c) if c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit()) => c.to_lowercase(),
		_ => d.into(),
	}
}

const TILE: &str = r#"x="9" y="9" width="126" height="126" rx="14""#;

fn open() -> String {
	format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144"><rect width="144" height="144" rx="10" fill="{BG}"/>"#)
}

fn fit_label(text: &str, max_w: f64, max_size: f64) -> (String, f64) {
	let chars: Vec<char> = text.chars().collect();
	let mut n = chars.len();
	let mut size = max_size.min((max_w / (n as f64 * 0.6)).floor());
	while size < 9.0 && n > 1 {
		n -= 1;
		size = max_size.min((max_w / ((n + 1) as f64 * 0.6)).floor());
	}
	let txt: String = chars[..n].iter().collect();
	let txt = if n == chars.len() { txt } else { txt.trim_end().to_string() + "…" };
	(txt, size.max(9.0))
}

fn label(text: &str, y: i32, color: &str, max: f64) -> String {
	if text.is_empty() {
		return String::new();
	}
	let (txt, size) = fit_label(text, 112.0, max);
	format!(
		r#"<text x="72" y="{y}" text-anchor="middle" font-family="sans-serif" font-weight="700" font-size="{}" fill="{color}">{}</text>"#,
		num(size),
		esc(&txt)
	)
}

// ---- border spark, squish, fail flash ----
const RR: (f64, f64, f64, f64, f64) = (9.0, 9.0, 126.0, 126.0, 14.0);

fn perim() -> f64 {
	let (_, _, w, h, r) = RR;
	2.0 * (w + h - 4.0 * r) + 2.0 * PI * r
}

fn rr_path() -> String {
	let (x, y, w, h, r) = RR;
	let n = num;
	format!(
		"M{},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} Z",
		n(x + w / 2.0), n(y), n(x + w - r), n(y), n(r), n(r), n(x + w), n(y + r), n(x + w), n(y + h - r), n(r), n(r),
		n(x + w - r), n(y + h), n(x + r), n(y + h), n(r), n(r), n(x), n(y + h - r), n(x), n(y + r), n(r), n(r), n(x + r), n(y)
	)
}

fn runner(c: &str, k: f64) -> String {
	let p = perim();
	let head = (k * 2.0 * p) % p;
	let seg = 46.0;
	let fade = (k * 6.0).min((1.0 - k) * 5.0).min(1.0);
	let dash = format!(r#"stroke-dasharray="{} {}" stroke-dashoffset="{}""#, num(seg), f1(p - seg), f1(seg - head));
	format!(
		r##"<path d="{0}" fill="none" stroke="{c}" stroke-opacity="{1}" stroke-width="10" stroke-linecap="round" {dash}/><path d="{0}" fill="none" stroke="#ffffff" stroke-opacity="{2}" stroke-width="3.5" stroke-linecap="round" {dash}/>"##,
		rr_path(),
		f1(0.3 * fade),
		f1(fade)
	)
}

fn squish(k: f64) -> f64 {
	let t = (k * PRESS_MS) / 1000.0;
	if t < 0.07 {
		return 1.0 - (t / 0.07) * 0.08;
	}
	if t < 0.32 {
		return 0.92 + 0.08 * (1.0 - (((t - 0.07) / 0.25) * PI).cos()) / 2.0;
	}
	1.0
}

fn scaled(s: f64, inner: &str) -> String {
	if s >= 0.999 {
		inner.into()
	} else {
		format!(r#"<g transform="translate(72 72) scale({}) translate(-72 -72)">{inner}</g>"#, r3(s))
	}
}

fn fail_flash(a: Anim) -> String {
	if !a.failed || a.k >= 1.0 {
		return String::new();
	}
	let o = (1.0 - a.k * 1.6).max(0.0);
	format!(r#"<rect {TILE} fill="{FAIL}" fill-opacity="{}" stroke="{FAIL}" stroke-opacity="{}" stroke-width="4"/>"#, f1(o * 0.18), f1(o))
}

// ---- glyphs, drawn on a 48 grid and centred on their own bounding box ----

/// Places 48-grid content centred on (cx, cy) at the given size.
fn g(inner: &str, cx: f64, cy: f64, size: f64) -> String {
	let k = size / 48.0;
	format!(r#"<g transform="translate({} {}) scale({})">{inner}</g>"#, f1(cx - 24.0 * k), f1(cy - 24.0 * k), r3(k))
}

fn mv(dx: f64, dy: f64, inner: &str) -> String {
	format!(r#"<g transform="translate({} {})">{inner}</g>"#, num(dx), num(dy))
}

fn spk(c: &str) -> String {
	format!(r#"<path d="M6 18 h7 l11 -9 v30 l-11 -9 h-7 z" fill="{c}" stroke="{c}" stroke-width="3" stroke-linejoin="round"/>"#)
}

fn waves(c: &str, level: f64, mute: f64) -> String {
	// all three waves always drawn (the ones above the level faint, like the desktop's
	// icon), so the glyph keeps one outline at every level
	let w = [0.0, 1.0, 2.0].map(|i| (level * 3.0 - i).clamp(0.0, 1.0));
	// concentric arcs round (24, 24), ±48° from the horizontal
	let arc = |r: f64, o: f64| {
		let (dx, dy) = (r1(r * 0.84f64.cos()), r1(r * 0.84f64.sin()));
		format!(
			r#"<path d="M{} {} A{} {} 0 0 1 {} {}" fill="none" stroke="{c}" stroke-width="3.6" stroke-linecap="round" opacity="{}"/>"#,
			f1(24.0 + dx),
			f1(24.0 - dy),
			num(r),
			num(r),
			f1(24.0 + dx),
			f1(24.0 + dy),
			f1(o)
		)
	};
	let dim = 1.0 - 0.55 * mute;
	let on = |v: f64| 0.28 + 0.72 * v;
	arc(9.0, on(w[0].max(mute)) * dim) + &arc(15.0, on(w[1].max(mute)) * dim) + &arc(21.0, on(w[2].max(mute)) * dim)
}

/// The muted slash, drawn in from top-left, with a gap cut round it in the badge colour.
fn slash(c: &str, cut: &str, t: f64, x0: f64, y0: f64, len: f64) -> String {
	if t <= 0.01 {
		return String::new();
	}
	let (x1, y1) = (x0 + len * t, y0 + len * t);
	let d = format!("M{} {} L{} {}", num(x0), num(y0), f1(x1), f1(y1));
	format!(
		r#"<path d="{d}" stroke="{cut}" stroke-width="9" stroke-linecap="round"/><path d="{d}" stroke="{c}" stroke-width="4" stroke-linecap="round"/>"#
	)
}

fn plus(c: &str, plus: bool) -> String {
	let mut s = format!(r#"<path d="M30 24 h14" stroke="{c}" stroke-width="4.5" stroke-linecap="round"/>"#);
	if plus {
		let _ = write!(s, r#"<path d="M37 17 v14" stroke="{c}" stroke-width="4.5" stroke-linecap="round"/>"#);
	}
	s
}

fn mic(c: &str) -> String {
	format!(
		r#"<rect x="18" y="5" width="12" height="23" rx="6" fill="{c}"/><path d="M12 21 a12 12 0 0 0 24 0" fill="none" stroke="{c}" stroke-width="3.6" stroke-linecap="round"/><path d="M24 33 v8 M17 42 h14" stroke="{c}" stroke-width="3.6" stroke-linecap="round"/>"#
	)
}

/// Glyph for a volume / mute key: (colour, level, mute, cut colour). The offsets are
/// measured so each glyph's bounding box sits on the centre.
fn glyph(name: &str, c: &str, l: f64, m: f64, cut: &str) -> String {
	match name {
		"speaker" => mv(-1.65, 0.0, &(spk(c) + &waves(c, l, m) + &slash(c, cut, m, 7.0, 7.0, 34.0))),
		"up" => mv(-1.4, 0.0, &(spk(c) + &plus(c, true))),
		"down" => mv(-1.4, 0.0, &(spk(c) + &plus(c, false))),
		"mic" => mv(0.0, -0.15, &(mic(c) + &slash(c, cut, m, 9.0, 6.0, 30.0))),
		"micUp" => mv(-0.3, -0.9, &(mv(-9.0, 0.5, &mic(c)) + &mv(1.0, 0.0, &plus(c, true)))),
		_ => mv(-0.3, -0.9, &(mv(-9.0, 0.5, &mic(c)) + &mv(1.0, 0.0, &plus(c, false)))),
	}
}

/// Device icons a switch key can show (the settings panel offers the same names).
fn device_icon(name: &str, c: &str) -> Option<String> {
	Some(match name {
		"speaker" => mv(0.0, -1.0, &format!(r#"<rect x="7" y="13" width="34" height="24" rx="10" fill="none" stroke="{c}" stroke-width="4"/><circle cx="17" cy="25" r="5" fill="{c}"/><circle cx="31" cy="25" r="5" fill="{c}"/>"#)),
		"headphones" => mv(0.0, 0.0, &format!(r#"<path d="M9 30 v-6 a15 15 0 0 1 30 0 v6" fill="none" stroke="{c}" stroke-width="4" stroke-linecap="round"/><rect x="6" y="27" width="9" height="14" rx="4" fill="{c}"/><rect x="33" y="27" width="9" height="14" rx="4" fill="{c}"/>"#)),
		"headset" => mv(0.0, -2.7, &format!(r#"<path d="M9 28 v-4 a15 15 0 0 1 30 0 v4" fill="none" stroke="{c}" stroke-width="4" stroke-linecap="round"/><rect x="6" y="26" width="9" height="14" rx="4" fill="{c}"/><rect x="33" y="26" width="9" height="14" rx="4" fill="{c}"/><path d="M12 40 q0 5 9 5" fill="none" stroke="{c}" stroke-width="2.5" stroke-linecap="round"/>"#)),
		"monitor" => mv(0.0, -1.5, &format!(r#"<rect x="5" y="9" width="38" height="25" rx="4" fill="none" stroke="{c}" stroke-width="4"/><path d="M18 42 h12 M24 34 v8" stroke="{c}" stroke-width="4" stroke-linecap="round"/>"#)),
		"mic" => mv(0.0, -0.4, &mic(c)),
		"webcam" => mv(0.0, -0.5, &format!(r#"<circle cx="24" cy="20" r="13" fill="none" stroke="{c}" stroke-width="4"/><circle cx="24" cy="20" r="5" fill="{c}"/><path d="M14 42 h20 M24 33 v9" stroke="{c}" stroke-width="4" stroke-linecap="round"/>"#)),
		_ => return None,
	})
}

fn disc(cx: i32, cy: i32, r: i32, color: &str, id: &str) -> String {
	format!(
		r#"<defs><linearGradient id="{id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{color}"/><stop offset="1" stop-color="{}"/></linearGradient></defs><circle cx="{cx}" cy="{cy}" r="{r}" fill="url(#{id})"/>"#,
		darker(color)
	)
}

fn ring(cx: i32, cy: i32, r: i32, v: f64, color: &str) -> String {
	let c = 2.0 * PI * r as f64;
	let frac = v.clamp(0.0, 1.0);
	let mut s = format!(r##"<circle cx="{cx}" cy="{cy}" r="{r}" fill="none" stroke="#ffffff" stroke-opacity="0.12" stroke-width="5"/>"##);
	if frac > 0.01 {
		let _ = write!(
			s,
			r#"<circle cx="{cx}" cy="{cy}" r="{r}" fill="none" stroke="{color}" stroke-width="5" stroke-linecap="round" stroke-dasharray="{} {}" transform="rotate(-90 {cx} {cy})"/>"#,
			f1(c * frac),
			f1(c)
		);
	}
	// above 100 %: a second, brighter lap
	if v > 1.005 {
		let _ = write!(
			s,
			r##"<circle cx="{cx}" cy="{cy}" r="{r}" fill="none" stroke="#ffffff" stroke-opacity="0.85" stroke-width="2" stroke-linecap="round" stroke-dasharray="{} {}" transform="rotate(-90 {cx} {cy})"/>"##,
			f1(c * (v - 1.0).min(1.0)),
			f1(c)
		);
	}
	s
}

fn unavailable(text: &str, a: Anim) -> String {
	format!(
		r##"{}<rect {TILE} fill="#ffffff" fill-opacity="0.03" stroke="{MUTED_TXT}" stroke-opacity="0.5" stroke-width="2" stroke-dasharray="7 6"/>{}{}{}</svg>"##,
		open(),
		g(&device_icon("speaker", MUTED_TXT).unwrap_or_default(), 72.0, 58.0, 46.0),
		label(text, 112, MUTED_TXT, 12.0),
		fail_flash(a)
	)
}

pub fn render_key(m: &Model, a: Anim) -> String {
	if !m.ok {
		return unavailable("No audio server", a);
	}
	let color = valid_color(m.color.as_deref(), "#20c9b5");
	let muted_color = valid_color(m.muted_color.as_deref(), "#ff4b5c");
	let s = if a.k < 1.0 { squish(a.k) } else { 1.0 };
	let id = format!("d{}", m.action);
	let level_glyph = match m.action.as_str() {
		"up" => Some("up"),
		"down" => Some("down"),
		"mute" => Some("speaker"),
		"micup" => Some("micUp"),
		"micdown" => Some("micDown"),
		"micmute" => Some("mic"),
		_ => None,
	};
	if let Some(gl) = level_glyph {
		if m.missing {
			return unavailable("Device not found", a);
		}
		let mu = m.muted.clamp(0.0, 1.0);
		let col = lerp_color(&color, &muted_color, mu);
		let is_mute = gl == "speaker" || gl == "mic";
		// Mute keys show on / off only (no level: that's what the +/- keys are for): a bigger
		// badge, "Mute" while the sound is on, the muted colour + slash + "Muted" when off.
		let body = if is_mute {
			disc(72, 58, 38, &col, &id) + &g(&glyph(gl, "#ffffff", 1.0, mu, &col), 72.0, 58.0, 52.0)
		} else {
			ring(72, 60, 41, m.level, &col)
				+ &disc(72, 60, 33, &col, &id)
				+ &g(&glyph(gl, "#ffffff", m.level, 0.0, &col), 72.0, 60.0, 46.0)
		};
		let what = if gl == "mic" { "Mic" } else { "Sound" };
		let text = if is_mute {
			format!("{what} {}", if mu > 0.5 { "off" } else { "on" })
		} else if mu > 0.5 {
			"Muted".into()
		} else {
			m.percent.map(|p| format!("{p}%")).unwrap_or_default()
		};
		return format!(
			r#"{}<rect {TILE} fill="{col}" fill-opacity="0.07" stroke="{col}" stroke-opacity="0.45" stroke-width="2"/>{}{}{}{}</svg>"#,
			open(),
			scaled(s, &body),
			label(&text, 122, if mu > 0.5 { &col } else { TEXT }, 14.0),
			if a.k < 1.0 { runner(&col, a.k) } else { String::new() },
			fail_flash(a)
		);
	}
	// device switch keys (output / input)
	let input = m.action == "input";
	let Some(device) = &m.device else {
		return unavailable(if input { "No microphone" } else { "No output" }, a);
	};
	let p = m.slide.unwrap_or(1.0).clamp(0.0, 1.0);
	let e = 1.0 - (1.0 - p).powf(3.0);
	let icon = |name: &str| {
		device_icon(name, "#ffffff").unwrap_or_else(|| device_icon(if input { "mic" } else { "speaker" }, "#ffffff").unwrap_or_default())
	};
	let mut inner = disc(72, 56, 33, &color, &id);
	if let Some(from) = &m.from
		&& e < 1.0
	{
		let _ = write!(
			inner,
			r#"<g opacity="{}" transform="translate({} 0)">{}</g>"#,
			f1(1.0 - e),
			f1(-30.0 * e),
			g(&icon(&from.icon), 72.0, 56.0, 38.0)
		);
	}
	let _ = write!(
		inner,
		r#"<g opacity="{}" transform="translate({} 0)">{}</g>"#,
		f1(if m.from.is_some() { e } else { 1.0 }),
		f1(if m.from.is_some() { 30.0 * (1.0 - e) } else { 0.0 }),
		g(&icon(&device.icon), 72.0, 56.0, 38.0)
	);
	let mut dots = String::new();
	let many = m.dots.is_some_and(|(n, _)| n > 1);
	if let Some((n, cur)) = m.dots
		&& n > 1
	{
		let n = n.min(9);
		let x0 = 72 - (n - 1) * 6;
		for i in 0..n {
			let on = i == cur;
			let _ = write!(
				dots,
				r#"<circle cx="{}" cy="124" r="{}" fill="{}" fill-opacity="{}"/>"#,
				x0 + i * 12,
				if on { "3" } else { "2.2" },
				if on { color.as_str() } else { "#ffffff" },
				if on { "1" } else { "0.25" }
			);
		}
	}
	format!(
		r#"{}<rect {TILE} fill="{color}" fill-opacity="0.07" stroke="{color}" stroke-opacity="0.45" stroke-width="2"/>{}{}{dots}{}{}</svg>"#,
		open(),
		scaled(s, &inner),
		label(&device.label, if many { 111 } else { 118 }, TEXT, 13.0),
		if a.k < 1.0 { runner(&color, a.k) } else { String::new() },
		fail_flash(a)
	)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn colours() {
		assert_eq!(darker("#20c9b5"), "#199d8d");
		assert_eq!(lerp_color("#000000", "#ffffff", 0.5), "#808080");
		assert_eq!(valid_color(Some("#ABCDEF"), "#000000"), "#abcdef");
		assert_eq!(valid_color(Some("red"), "#000000"), "#000000");
	}

	#[test]
	fn long_labels_are_cut() {
		let (t, size) = fit_label("A very very long device name that will not fit", 112.0, 13.0);
		assert!(t.ends_with('…'));
		assert_eq!(size, 9.0);
		assert_eq!(fit_label("Speakers", 112.0, 13.0), ("Speakers".into(), 13.0));
	}
}
