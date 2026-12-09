//! Audio backend: PulseAudio's `pactl`, which also drives PipeWire (pipewire-pulse) on
//! every current desktop. Outputs are "sinks", microphones are "sources".

use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
	Output,
	Input,
}

impl Side {
	fn kind(self) -> &'static str {
		match self {
			Side::Output => "sink",
			Side::Input => "source",
		}
	}
	pub fn name(self) -> &'static str {
		match self {
			Side::Output => "output",
			Side::Input => "input",
		}
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
	pub name: String,
	pub label: String,
	/// 0..1.5 (1 = 100 %)
	pub volume: f64,
	pub muted: bool,
	pub icon: String,
	/// false when its port says nothing is plugged in (an empty headphone jack): the
	/// sound server will not take it as the default, so the switch keys skip it.
	pub available: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SideState {
	pub default: String,
	pub devices: Vec<Device>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
	pub ok: bool,
	pub output: SideState,
	pub input: SideState,
}

impl Default for Snapshot {
	fn default() -> Self {
		Self { ok: true, output: SideState::default(), input: SideState::default() }
	}
}

impl Snapshot {
	pub fn side(&self, side: Side) -> &SideState {
		match side {
			Side::Output => &self.output,
			Side::Input => &self.input,
		}
	}
	pub fn side_mut(&mut self, side: Side) -> &mut SideState {
		match side {
			Side::Output => &mut self.output,
			Side::Input => &mut self.input,
		}
	}
}

/// `pactl` with the AppImage library overrides OpenDeck may run under removed.
fn pactl() -> Command {
	let mut cmd = Command::new("pactl");
	for var in ["LD_LIBRARY_PATH", "LD_PRELOAD", "GIO_EXTRA_MODULES", "GSETTINGS_SCHEMA_DIR", "GDK_PIXBUF_MODULE_FILE"] {
		cmd.env_remove(var);
	}
	cmd.stdin(Stdio::null()).kill_on_drop(true);
	cmd
}

/// Runs pactl and returns its output, or None if it failed or took over 3 s.
async fn run(args: &[&str]) -> Option<String> {
	let out = tokio::time::timeout(Duration::from_secs(3), pactl().args(args).stderr(Stdio::null()).output()).await.ok()?.ok()?;
	out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn prop<'a>(d: &'a Value, key: &str) -> &'a str {
	d["properties"][key].as_str().unwrap_or("")
}

fn has_word(text: &str, word: &str) -> bool {
	let is_word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
	text.match_indices(word).any(|(i, _)| !is_word(text[..i].chars().next_back()) && !is_word(text[i + word.len()..].chars().next()))
}

/// An icon for a device, guessed from what the system says about it. The user can
/// pick another one for each device in the settings panel.
pub fn guess_icon(side: Side, d: &Value) -> &'static str {
	let text = format!(
		"{} {} {} {}",
		d["name"].as_str().unwrap_or("undefined"),
		d["description"].as_str().unwrap_or("undefined"),
		prop(d, "device.form_factor"),
		prop(d, "device.icon_name")
	)
	.to_lowercase();
	let any = |words: &[&str]| words.iter().any(|w| text.contains(w));
	if side == Side::Input {
		if any(&["webcam", "camera"]) {
			return "webcam";
		}
		if any(&["headset", "headphone"]) {
			return "headset";
		}
		return "mic";
	}
	if any(&["hdmi", "displayport", "monitor"]) || has_word(&text, "tv") {
		return "monitor";
	}
	if any(&["headset"]) {
		return "headset";
	}
	if any(&["headphone"]) {
		return "headphones";
	}
	"speaker"
}

/// Whether the device's active port can play: "not available" means an empty jack.
fn port_available(d: &Value) -> bool {
	let Some(active) = d["active_port"].as_str() else {
		return true;
	};
	let ports = d["ports"].as_array().map(Vec::as_slice).unwrap_or_default();
	!ports.iter().any(|p| p["name"].as_str() == Some(active) && p["availability"].as_str() == Some("not available"))
}

fn avg_volume(vol: &Value) -> f64 {
	let Some(ch) = vol.as_object().filter(|c| !c.is_empty()) else {
		return 0.0;
	};
	let sum: f64 = ch.values().map(|c| c["value"].as_f64().unwrap_or(0.0)).sum();
	sum / ch.len() as f64 / 65536.0
}

/// Devices from `pactl -f json list sinks|sources`, without the "Monitor of <output>"
/// pseudo microphones.
pub fn parse_devices(side: Side, json: &str) -> Option<Vec<Device>> {
	let items: Vec<Value> = serde_json::from_str(json).ok()?;
	Some(
		items
			.iter()
			.filter(|d| {
				let name = d["name"].as_str().unwrap_or("");
				let monitor_of = &d["monitor_of_sink"];
				let is_monitor = prop(d, "device.class") == "monitor"
					|| (!monitor_of.is_null() && monitor_of.as_str() != Some("n/a"))
					|| name.ends_with(".monitor");
				!(side == Side::Input && is_monitor)
			})
			.map(|d| {
				let name = d["name"].as_str().unwrap_or("").to_string();
				Device {
					label: d["description"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| name.clone()),
					name,
					volume: avg_volume(&d["volume"]),
					muted: d["mute"].as_bool().unwrap_or(false),
					icon: guess_icon(side, d).into(),
					available: port_available(d),
				}
			})
			.collect(),
	)
}

async fn read_side(side: Side) -> Option<SideState> {
	let list_arg = format!("{}s", side.kind());
	let default_arg = format!("get-default-{}", side.kind());
	let (list_args, default_args) = (["-f", "json", "list", &list_arg], [default_arg.as_str()]);
	let (list, def) = tokio::join!(run(&list_args), run(&default_args));
	let devices = parse_devices(side, &list?)?;
	Some(SideState { default: def.unwrap_or_default().trim().to_string(), devices })
}

pub async fn snapshot() -> Snapshot {
	let (output, input) = tokio::join!(read_side(Side::Output), read_side(Side::Input));
	if output.is_none() && input.is_none() {
		return Snapshot { ok: false, ..Default::default() };
	}
	Snapshot { ok: true, output: output.unwrap_or_default(), input: input.unwrap_or_default() }
}

/// Sets the volume (0.42 = 42 %) as one absolute value, so every channel ends up level
/// and the cap is exact. `unmute`: raising the volume unmutes, like the desktop's keys.
pub async fn set_volume(side: Side, name: &str, volume: f64, unmute: bool) -> bool {
	let pct = format!("{}%", crate::render::js_round(volume * 100.0) as i64);
	let (set_volume, set_mute) = (format!("set-{}-volume", side.kind()), format!("set-{}-mute", side.kind()));
	let ok = run(&[&set_volume, name, &pct]).await.is_some();
	if ok && unmute {
		run(&[&set_mute, name, "0"]).await;
	}
	ok
}

pub async fn toggle_mute(side: Side, name: &str) -> bool {
	let set_mute = format!("set-{}-mute", side.kind());
	run(&[&set_mute, name, "toggle"]).await.is_some()
}

/// Makes a device the default and moves what is playing (or recording) over to it.
/// The streams move only once the sound server really uses the new default: it can
/// refuse one (WirePlumber falls back from an unplugged port at once), and moving the
/// music there would silence it.
pub async fn set_default(side: Side, name: &str) -> bool {
	let (set_default, get_default) = (format!("set-default-{}", side.kind()), format!("get-default-{}", side.kind()));
	if run(&[&set_default, name]).await.is_none() {
		return false;
	}
	let mut taken = false;
	for _ in 0..5 {
		tokio::time::sleep(Duration::from_millis(60)).await;
		taken = run(&[&get_default]).await.is_some_and(|d| d.trim() == name);
		if !taken {
			break; // refused: it went straight back
		}
	}
	if !taken {
		log::warn!("{} {name} was not kept by the sound server", side.name());
		return false;
	}
	let (list_arg, move_arg) = match side {
		Side::Output => ("sink-inputs", "move-sink-input"),
		Side::Input => ("source-outputs", "move-source-output"),
	};
	let streams: Vec<Value> = run(&["-f", "json", "list", list_arg]).await.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
	let indexes = streams
		.iter()
		.filter(|s| !prop(s, "application.id").starts_with("org.PulseAudio.pavucontrol") && !prop(s, "media.name").to_lowercase().contains("peak detect"))
		.filter_map(|s| s["index"].as_i64());
	for index in indexes {
		run(&[move_arg, &index.to_string(), name]).await;
	}
	true
}

/// Whether a `pactl subscribe` line is a change worth a refresh.
pub fn is_change(line: &str) -> bool {
	["'change' on ", "'new' on ", "'remove' on "]
		.iter()
		.any(|ev| line.match_indices(ev).any(|(i, _)| ["sink", "source", "server", "card"].iter().any(|k| line[i + ev.len()..].starts_with(k))))
}

/// Runs `pactl subscribe` for as long as the plugin lives and calls `on_change` for every
/// change anywhere (volume, mute, devices, default). Restarts it if it dies (audio
/// server restart, suspend).
pub async fn subscribe(on_change: impl Fn()) {
	loop {
		if let Ok(mut child) = pactl().args(["subscribe"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
			&& let Some(out) = child.stdout.take()
		{
			let mut lines = BufReader::new(out).lines();
			while let Ok(Some(line)) = lines.next_line().await {
				if is_change(&line) {
					on_change();
				}
			}
			let _ = child.wait().await;
		}
		tokio::time::sleep(Duration::from_secs(2)).await;
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn icons_from_device_info() {
		assert_eq!(guess_icon(Side::Output, &json!({ "name": "alsa_output.hdmi-stereo", "description": "HDMI" })), "monitor");
		assert_eq!(guess_icon(Side::Output, &json!({ "name": "x", "description": "Living room TV" })), "monitor");
		assert_eq!(guess_icon(Side::Output, &json!({ "name": "x", "description": "Stereo" })), "speaker");
		assert_eq!(guess_icon(Side::Output, &json!({ "name": "x", "description": "y", "properties": { "device.form_factor": "headphone" } })), "headphones");
		assert_eq!(guess_icon(Side::Input, &json!({ "name": "x", "description": "USB Camera" })), "webcam");
		assert_eq!(guess_icon(Side::Input, &json!({ "name": "x", "description": "Headset Mic" })), "headset");
	}

	#[test]
	fn parses_pactl_json_without_monitors() {
		let j = r#"[{"name":"a.monitor","description":"Monitor","mute":false,"volume":{},"properties":{"device.class":"monitor"}},
			{"name":"mic","description":"","mute":true,"volume":{"mono":{"value":32768}},"properties":{}}]"#;
		let d = parse_devices(Side::Input, j).unwrap();
		assert_eq!(d.len(), 1);
		assert_eq!((d[0].label.as_str(), d[0].volume, d[0].muted, d[0].available), ("mic", 0.5, true, true));
		assert_eq!(parse_devices(Side::Output, j).unwrap().len(), 2);
	}

	#[test]
	fn empty_jack_is_unavailable() {
		let j = r#"[{"name":"hp","description":"Front Headphones","mute":false,"volume":{},"active_port":"hp-out",
			"ports":[{"name":"hp-out","availability":"not available"}]},
			{"name":"spk","description":"Speaker","mute":false,"volume":{},"active_port":"out","ports":[{"name":"out","availability":"availability unknown"}]}]"#;
		let d = parse_devices(Side::Output, j).unwrap();
		assert_eq!(d.iter().map(|d| d.available).collect::<Vec<_>>(), [false, true]);
	}

	#[test]
	fn subscribe_filter() {
		assert!(is_change("Event 'change' on sink #56"));
		assert!(is_change("Event 'new' on sink-input #12"));
		assert!(is_change("Event 'remove' on card #3"));
		assert!(!is_change("Event 'change' on client #4"));
	}
}
