//! Plays OpenDeck: a local WebSocket server starts the real plugin binary with the
//! usual CLI flags and checks what it sends back. A fake `pactl` on PATH stands in
//! for the sound server and logs every command, so the test never touches real audio.

use std::path::Path;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

type Ws = WebSocketStream<tokio::net::TcpStream>;

// "jack" has nothing plugged in and "flaky" looks fine: the server refuses both as the default.
const SINKS: &str = r#"[{"index":8,"name":"flaky","description":"Flaky Speaker","mute":false,"volume":{"mono":{"value":65536}},"properties":{}},{"index":9,"name":"jack","description":"USB Audio Front Headphones","mute":false,"volume":{"mono":{"value":65536}},"active_port":"hp","ports":[{"name":"hp","availability":"not available"}],"properties":{}},{"index":1,"name":"spk","description":"Built-in Audio Analog Stereo","mute":false,"volume":{"front-left":{"value":32768},"front-right":{"value":32768}},"properties":{}},{"index":2,"name":"hdmi","description":"HDMI Audio Digital Stereo (HDMI) [LG TV]","mute":false,"volume":{"mono":{"value":65536}},"properties":{}}]"#;
const SOURCES: &str = r#"[{"index":3,"name":"spk.monitor","description":"Monitor of Built-in","mute":false,"volume":{},"properties":{"device.class":"monitor"}},{"index":4,"name":"mic","description":"USB Microphone Mono","mute":false,"volume":{"mono":{"value":65536}},"properties":{}}]"#;

/// A pactl that answers from the fixtures above, appends each call to `log`, keeps the
/// default output in a file and, like WirePlumber, does not keep an unplugged default.
fn fake_pactl(dir: &Path, log: &Path) {
	std::fs::create_dir_all(dir).unwrap();
	let default = dir.join("default-sink");
	std::fs::write(&default, "spk").unwrap();
	let script = format!(
		r#"#!/bin/sh
echo "$*" >> '{log}'
case "$*" in
  "set-default-sink jack"|"set-default-sink flaky") ;;
  "set-default-sink "*) echo "$2" > '{default}' ;;
  "-f json list sinks") echo '{SINKS}' ;;
  "-f json list sources") echo '{SOURCES}' ;;
  "-f json list sink-inputs") echo '[{{"index":7,"properties":{{"media.name":"Music"}}}}]' ;;
  "get-default-sink") cat '{default}' ;;
  "get-default-source") echo mic ;;
  subscribe) sleep 60 ;;
esac
"#,
		log = log.display(),
		default = default.display()
	);
	let path = dir.join("pactl");
	std::fs::write(&path, script).unwrap();
	use std::os::unix::fs::PermissionsExt;
	std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

async fn recv(ws: &mut Ws) -> Value {
	loop {
		let msg = tokio::time::timeout(Duration::from_secs(3), ws.next()).await.expect("plugin went quiet").unwrap().unwrap();
		if let Message::Text(t) = msg {
			return serde_json::from_str(&t).unwrap();
		}
	}
}

/// Waits for the next message with this event (and context), skipping frames for other keys.
async fn expect(ws: &mut Ws, event: &str, ctx: &str) -> Value {
	loop {
		let m = recv(ws).await;
		if m["event"] == event && m["context"] == ctx {
			return m;
		}
	}
}

async fn send(ws: &mut Ws, v: Value) {
	ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

fn ev(event: &str, action: &str, ctx: &str, settings: Value) -> Value {
	json!({ "event": event, "action": format!("io.github.mspiechowicz.systemvolume.{action}"), "context": ctx, "device": "dev",
		"payload": { "settings": settings, "controller": "Keypad", "state": 0, "isInMultiAction": false } })
}

fn svg(img: &Value) -> String {
	let b64 = img["payload"]["image"].as_str().unwrap().strip_prefix("data:image/svg+xml;base64,").unwrap();
	let val = |c: u8| match c {
		b'A'..=b'Z' => c - b'A',
		b'a'..=b'z' => c - b'a' + 26,
		b'0'..=b'9' => c - b'0' + 52,
		b'+' => 62,
		_ => 63,
	} as u32;
	let mut out = Vec::new();
	for chunk in b64.as_bytes().chunks(4) {
		let pad = chunk.iter().filter(|&&c| c == b'=').count();
		let n = chunk.iter().filter(|&&c| c != b'=').fold(0u32, |n, &c| n << 6 | val(c)) << (6 * pad);
		out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8][..3 - pad]);
	}
	String::from_utf8(out).unwrap()
}

/// Waits until the key shows an image containing `text`.
async fn expect_image(ws: &mut Ws, ctx: &str, text: &str) {
	for _ in 0..40 {
		if svg(&expect(ws, "setImage", ctx).await).contains(text) {
			return;
		}
	}
	panic!("{ctx} never showed {text}");
}

async fn wait_for_log(log: &Path, line: &str) {
	for _ in 0..60 {
		if std::fs::read_to_string(log).unwrap_or_default().lines().any(|l| l == line) {
			return;
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	panic!("pactl was never called with: {line}\n{}", std::fs::read_to_string(log).unwrap_or_default());
}

#[tokio::test]
async fn talks_openaction() {
	let tmp = std::env::temp_dir().join(format!("systemvolume-test-{}", std::process::id()));
	let (bin, log) = (tmp.join("bin"), tmp.join("pactl.log"));
	fake_pactl(&bin, &log);

	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let port = listener.local_addr().unwrap().port().to_string();
	let info = json!({ "application": { "platform": "linux", "version": "test" }, "plugin": { "uuid": "x", "version": "0" }, "devices": [] });
	let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_systemvolume"))
		.args(["-port", &port, "-pluginUUID", "io.github.mspiechowicz.systemvolume", "-registerEvent", "registerPlugin", "-info"])
		.arg(info.to_string())
		.env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
		.kill_on_drop(true)
		.spawn()
		.unwrap();
	let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await.unwrap().unwrap();
	let mut ws = accept_async(stream).await.unwrap();
	assert_eq!(recv(&mut ws).await["event"], "registerPlugin");

	// Keys appear: an empty title, then the live level / device once pactl was read.
	send(&mut ws, ev("willAppear", "up", "up", json!({ "step": 10 }))).await;
	assert_eq!(expect(&mut ws, "setTitle", "up").await["payload"]["title"], "");
	expect_image(&mut ws, "up", ">50%<").await;
	send(&mut ws, ev("willAppear", "output", "out", json!({}))).await;
	expect_image(&mut ws, "out", ">Built-in Audio<").await;
	send(&mut ws, ev("willAppear", "micmute", "mic", json!({}))).await;
	expect_image(&mut ws, "mic", ">Mic on<").await;

	// Volume up by the key's step, as one absolute value, and it unmutes.
	send(&mut ws, ev("keyDown", "up", "up", Value::Null)).await;
	send(&mut ws, ev("keyUp", "up", "up", Value::Null)).await;
	wait_for_log(&log, "set-sink-volume spk 60%").await;
	wait_for_log(&log, "set-sink-mute spk 0").await;
	expect_image(&mut ws, "up", ">60%<").await;

	// Holding repeats: 70 %, 80 % ... until the key is let go.
	send(&mut ws, ev("keyDown", "up", "up", Value::Null)).await;
	wait_for_log(&log, "set-sink-volume spk 80%").await;
	send(&mut ws, ev("keyUp", "up", "up", Value::Null)).await;

	// Mic mute toggles and the key shows it at once.
	send(&mut ws, ev("keyDown", "micmute", "mic", Value::Null)).await;
	wait_for_log(&log, "set-source-mute mic toggle").await;
	expect_image(&mut ws, "mic", ">Mic off<").await;

	// Output switch: the unplugged "jack" is skipped, the next device becomes the
	// default and the playing stream moves.
	send(&mut ws, ev("keyDown", "output", "out", Value::Null)).await;
	wait_for_log(&log, "set-default-sink hdmi").await;
	wait_for_log(&log, "move-sink-input 7 hdmi").await;
	expect_image(&mut ws, "out", ">LG TV<").await;
	assert!(!std::fs::read_to_string(&log).unwrap().contains("jack"), "switched to the unplugged output");

	// The server refuses a default it was given: the music must stay where it is, the
	// key flashes red and goes back to the real current output.
	send(&mut ws, ev("willAppear", "output", "out2", json!({ "devices": [{ "name": "flaky" }] }))).await;
	expect_image(&mut ws, "out2", ">LG TV<").await;
	send(&mut ws, ev("keyDown", "output", "out2", Value::Null)).await;
	wait_for_log(&log, "set-default-sink flaky").await;
	expect_image(&mut ws, "out2", "#ff5252").await;
	expect_image(&mut ws, "out2", ">LG TV<").await;
	assert!(!std::fs::read_to_string(&log).unwrap().contains("move-sink-input 7 flaky"), "moved the music to a refused output");

	// Settings panel: status lists the devices without the monitor source.
	send(&mut ws, json!({ "event": "sendToPlugin", "action": "io.github.mspiechowicz.systemvolume.micmute", "context": "mic", "payload": { "type": "status" } })).await;
	let status = expect(&mut ws, "sendToPropertyInspector", "mic").await["payload"].clone();
	assert_eq!(status["side"], "input");
	assert_eq!(status["devices"].as_array().unwrap().len(), 1);
	assert_eq!(status["devices"][0]["short"], "USB Microphone");

	// Colours for all keys: every key gets them saved.
	send(&mut ws, json!({ "event": "sendToPlugin", "action": "io.github.mspiechowicz.systemvolume.up", "context": "up",
		"payload": { "type": "colorsAll", "color": "#3366ff", "mutedColor": "#aa0000" } })).await;
	let mut saved = std::collections::BTreeSet::new();
	while saved.len() < 4 {
		let m = recv(&mut ws).await;
		if m["event"] == "setSettings" {
			assert_eq!(m["payload"]["color"], "#3366ff");
			saved.insert(m["context"].as_str().unwrap().to_string());
		}
	}
	assert_eq!(saved.into_iter().collect::<Vec<_>>(), ["mic", "out", "out2", "up"]);

	// Closing the connection ends the plugin.
	drop(ws);
	let status = tokio::time::timeout(Duration::from_secs(3), child.wait()).await.expect("plugin did not exit").unwrap();
	assert!(status.success());
	let _ = std::fs::remove_dir_all(&tmp);
}
