//! System Volume for OpenDeck: volume up / down / mute and output-device switching for
//! the speakers, and the same four keys for the microphone.
//!
//! Built on the OpenAction API crate. Frames are SVGs pushed with setImage.

mod audio;
mod keys;
mod render;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use openaction::{Action, Instance, OpenActionResult, async_trait, get_instance, run};
use serde_json::Value;
use tokio::sync::Notify;

use audio::Snapshot;
use keys::{Act, Key};

const TICK: Duration = Duration::from_millis(33);
const REFRESH_MS: f64 = 5000.0; // fallback; `pactl subscribe` reports changes at once
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(110);

struct State {
	snap: Snapshot,
	keys: HashMap<String, Key>,
}

/// Shared audio state and every key. Locked only briefly, never across an await.
static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State { snap: Snapshot::default(), keys: HashMap::new() }));
/// Tells apart two keys that were put on the same slot one after the other.
static KEY_IDS: AtomicU64 = AtomicU64::new(1);
static KEY_ID: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

fn state() -> MutexGuard<'static, State> {
	STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> f64 {
	std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

async fn set_image(context: String, image: String) {
	if let Some(instance) = get_instance(context).await
		&& let Err(e) = instance.set_image(Some(image), Some(0)).await
	{
		log::error!("setImage: {e}");
	}
}

/// Draws one key (if it is still there).
async fn render_one(context: &str, force: bool) {
	let image = {
		let mut st = state();
		let State { snap, keys } = &mut *st;
		keys.get_mut(context).and_then(|k| k.render(snap, force, now_ms()))
	};
	if let Some(image) = image {
		set_image(context.into(), image).await;
	}
}

async fn render_all(force: bool) {
	let images: Vec<(String, String)> = {
		let mut st = state();
		let State { snap, keys } = &mut *st;
		let now = now_ms();
		keys.iter_mut().filter_map(|(ctx, k)| k.render(snap, force, now).map(|img| (ctx.clone(), img))).collect()
	};
	for (ctx, image) in images {
		set_image(ctx, image).await;
	}
}

/// Reads the devices again. Callers that arrive while a read is running wait for it
/// instead of starting another one.
async fn refresh() {
	static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
	static DONE: AtomicU64 = AtomicU64::new(0);
	let seen = DONE.load(Ordering::SeqCst);
	let _guard = LOCK.lock().await;
	if DONE.load(Ordering::SeqCst) != seen {
		return; // someone else refreshed while we waited
	}
	let snap = audio::snapshot().await;
	state().snap = snap;
	DONE.fetch_add(1, Ordering::SeqCst);
}

/// One press of a key: local state first, then the sound server.
async fn press(context: String, repeat: bool) {
	let act = {
		let mut st = state();
		let State { snap, keys } = &mut *st;
		let Some(k) = keys.get_mut(&context) else { return };
		k.start_press(repeat, now_ms());
		k.act(snap)
	};
	// One command at a time, in press order: quick presses must not interleave
	// (a later switch finishing before an earlier one would leave the streams behind).
	static AUDIO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
	let _turn = AUDIO.lock().await;
	let ok = match act {
		Act::Done(ok) => ok,
		Act::Volume { side, name, volume, unmute } => audio::set_volume(side, &name, volume, unmute).await,
		Act::Mute { side, name } => audio::toggle_mute(side, &name).await,
		Act::Default { side, name } => audio::set_default(side, &name).await,
	};
	drop(_turn);
	if !ok {
		if let Some(k) = state().keys.get_mut(&context) {
			k.fail(now_ms());
		}
		refresh().await; // the local guess was wrong: show what the server really has
	}
	render_all(false).await;
}

struct Handler;

impl Handler {
	async fn will_appear(&self, instance: &Instance, settings: &Value) -> OpenActionResult<()> {
		let ctx = instance.instance_id.clone();
		let id = KEY_IDS.fetch_add(1, Ordering::Relaxed);
		{
			let mut st = state();
			if let Some(mut old) = st.keys.insert(ctx.clone(), Key::new(&instance.action_uuid, settings)) {
				old.stop_repeat();
			}
		}
		KEY_ID.lock().unwrap_or_else(|e| e.into_inner()).insert(ctx.clone(), id);
		instance.set_title(Some(""), Some(0)).await?;
		render_one(&ctx, true).await;
		// OpenDeck may put the action's default image up just after this (a freshly dragged
		// key), so send the live image again once the state is read, and once more later.
		tokio::spawn(async move {
			refresh().await;
			render_one(&ctx, true).await;
			let mut waited = Duration::ZERO;
			for at in [Duration::from_millis(400), Duration::from_millis(1200)] {
				tokio::time::sleep(at.saturating_sub(waited)).await;
				waited = at;
				if KEY_ID.lock().unwrap_or_else(|e| e.into_inner()).get(&ctx) == Some(&id) {
					render_one(&ctx, true).await;
				}
			}
		});
		Ok(())
	}

	async fn will_disappear(&self, instance: &Instance) -> OpenActionResult<()> {
		if let Some(mut k) = state().keys.remove(&instance.instance_id) {
			k.stop_repeat();
		}
		KEY_ID.lock().unwrap_or_else(|e| e.into_inner()).remove(&instance.instance_id);
		Ok(())
	}

	async fn key_down(&self, instance: &Instance) -> OpenActionResult<()> {
		let ctx = instance.instance_id.clone();
		let repeats = state().keys.get(&ctx).map(Key::repeats);
		let Some(repeats) = repeats else { return Ok(()) };
		tokio::spawn(press(ctx.clone(), false));
		if repeats {
			// hold to keep changing
			let task = tokio::spawn({
				let ctx = ctx.clone();
				async move {
					tokio::time::sleep(REPEAT_DELAY).await;
					loop {
						press(ctx.clone(), true).await;
						tokio::time::sleep(REPEAT_EVERY).await;
					}
				}
			});
			match state().keys.get_mut(&ctx) {
				Some(k) => {
					k.stop_repeat();
					k.repeat = Some(task.abort_handle());
				}
				None => task.abort(),
			}
		}
		Ok(())
	}

	async fn key_up(&self, instance: &Instance) -> OpenActionResult<()> {
		if let Some(k) = state().keys.get_mut(&instance.instance_id) {
			k.stop_repeat();
		}
		Ok(())
	}

	async fn did_receive_settings(&self, instance: &Instance, settings: &Value) -> OpenActionResult<()> {
		let found = state().keys.get_mut(&instance.instance_id).map(|k| k.settings = keys::with_defaults(settings)).is_some();
		if found {
			render_one(&instance.instance_id, true).await;
		}
		Ok(())
	}

	async fn send_to_plugin(&self, instance: &Instance, payload: &Value) -> OpenActionResult<()> {
		let ctx = instance.instance_id.clone();
		if !state().keys.contains_key(&ctx) {
			return Ok(());
		}
		match payload["type"].as_str() {
			Some("status") => {
				refresh().await;
				let status = {
					let st = state();
					st.keys.get(&ctx).map(|k| k.status(&st.snap))
				};
				if let Some(status) = status {
					instance.send_to_property_inspector(status).await?;
				}
			}
			Some("settings") if payload["settings"].is_object() => {
				let settings = keys::with_defaults(&payload["settings"]);
				if let Some(k) = state().keys.get_mut(&ctx) {
					k.settings = settings.clone();
				}
				instance.set_settings(&settings).await?;
				render_one(&ctx, true).await;
			}
			Some("colorsAll") => {
				// the same colours on every key of this plugin
				let changed: Vec<(String, serde_json::Map<String, Value>)> = {
					let mut st = state();
					st.keys
						.iter_mut()
						.map(|(c, k)| {
							k.settings.insert("color".into(), payload["color"].clone());
							k.settings.insert("mutedColor".into(), payload["mutedColor"].clone());
							(c.clone(), k.settings.clone())
						})
						.collect()
				};
				for (c, settings) in changed {
					if let Some(other) = get_instance(c.clone()).await {
						other.set_settings(&settings).await?;
					}
					render_one(&c, true).await;
				}
			}
			_ => {}
		}
		Ok(())
	}
}

static HANDLER: Handler = Handler;

/// One Action type per manifest UUID, all handled the same way.
macro_rules! actions {
	($($ty:ident = $uuid:literal),* $(,)?) => {
		$(
			struct $ty;
			#[async_trait]
			impl Action for $ty {
				const UUID: &'static str = $uuid;
				type Settings = Value;
				async fn will_appear(&self, i: &Instance, s: &Value) -> OpenActionResult<()> { HANDLER.will_appear(i, s).await }
				async fn will_disappear(&self, i: &Instance, _: &Value) -> OpenActionResult<()> { HANDLER.will_disappear(i).await }
				async fn key_down(&self, i: &Instance, _: &Value) -> OpenActionResult<()> { HANDLER.key_down(i).await }
				async fn key_up(&self, i: &Instance, _: &Value) -> OpenActionResult<()> { HANDLER.key_up(i).await }
				async fn did_receive_settings(&self, i: &Instance, s: &Value) -> OpenActionResult<()> { HANDLER.did_receive_settings(i, s).await }
				async fn send_to_plugin(&self, i: &Instance, _: &Value, p: &Value) -> OpenActionResult<()> { HANDLER.send_to_plugin(i, p).await }
			}
		)*
		async fn register_actions() { $(openaction::register_action($ty).await;)* }
	};
}

actions! {
	Up = "io.github.mspiechowicz.systemvolume.up",
	Down = "io.github.mspiechowicz.systemvolume.down",
	Mute = "io.github.mspiechowicz.systemvolume.mute",
	Output = "io.github.mspiechowicz.systemvolume.output",
	MicUp = "io.github.mspiechowicz.systemvolume.micup",
	MicDown = "io.github.mspiechowicz.systemvolume.micdown",
	MicMute = "io.github.mspiechowicz.systemvolume.micmute",
	Input = "io.github.mspiechowicz.systemvolume.input",
}

/// Frames for animating keys, and a slow fallback refresh.
async fn tick_loop() {
	let mut timer = tokio::time::interval(TICK);
	timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
	let (mut last_tick, mut last_refresh) = (now_ms(), 0.0);
	loop {
		timer.tick().await;
		let now = now_ms();
		let dt = (now - last_tick) / 1000.0;
		last_tick = now;
		let images: Vec<(String, String)> = {
			let mut st = state();
			if st.keys.is_empty() {
				continue;
			}
			let State { snap, keys } = &mut *st;
			keys.iter_mut()
				.filter(|(_, k)| k.animating(snap))
				.filter_map(|(ctx, k)| {
					k.step(snap, dt);
					k.render(snap, false, now).map(|img| (ctx.clone(), img))
				})
				.collect()
		};
		if now - last_refresh >= REFRESH_MS {
			last_refresh = now;
			tokio::spawn(async {
				refresh().await;
				render_all(false).await;
			});
		}
		for (ctx, image) in images {
			set_image(ctx, image).await;
		}
	}
}

/// Live updates from `pactl subscribe`; a burst of events (one per channel / stream)
/// becomes one refresh.
async fn watch_audio() {
	let changed = Arc::new(Notify::new());
	tokio::spawn(audio::subscribe({
		let changed = changed.clone();
		move || changed.notify_one()
	}));
	loop {
		changed.notified().await;
		loop {
			tokio::select! {
				_ = tokio::time::sleep(Duration::from_millis(40)) => break,
				_ = changed.notified() => continue,
			}
		}
		refresh().await;
		render_all(false).await;
	}
}

struct StderrLog;
impl log::Log for StderrLog {
	fn enabled(&self, m: &log::Metadata) -> bool {
		m.level() <= log::Level::Warn
	}
	fn log(&self, r: &log::Record) {
		if self.enabled(r.metadata()) {
			eprintln!("[systemvolume] {}: {}", r.level(), r.args());
		}
	}
	fn flush(&self) {}
}

/// Developer commands for tools/ and tests; OpenDeck never passes these.
///   --render-key  reads JSON lines {"m": model, "a": anim}, prints one SVG per line
///   --devices     prints what the plugin reads from the sound server, as JSON
fn dev_command(args: &[String]) -> bool {
	use std::io::{BufRead, Write};
	match args.get(1).map(String::as_str) {
		Some("--render-key") => {}
		Some("--devices") => {
			let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
			let snap = rt.block_on(audio::snapshot());
			let side = |s: &audio::SideState| {
				serde_json::json!({ "default": s.default, "devices": s.devices.iter().map(|d| serde_json::json!({
					"name": d.name, "label": d.label, "short": keys::short_name(&d.label), "icon": d.icon,
					"volume": d.volume, "muted": d.muted, "available": d.available })).collect::<Vec<_>>() })
			};
			println!("{}", serde_json::json!({ "ok": snap.ok, "output": side(&snap.output), "input": side(&snap.input) }));
			return true;
		}
		_ => return false,
	}
	let out = &mut std::io::stdout().lock();
	for line in std::io::stdin().lock().lines().map_while(Result::ok) {
		let v: Value = serde_json::from_str(&line).unwrap_or_default();
		let (m, a) = (&v["m"], &v["a"]);
		let dev = |d: &Value| {
			d.is_object().then(|| render::DevView {
				name: String::new(),
				label: d["label"].as_str().unwrap_or("").into(),
				icon: d["icon"].as_str().unwrap_or("").into(),
			})
		};
		let model = render::Model {
			action: m["action"].as_str().unwrap_or("").into(),
			ok: m["ok"].as_bool().unwrap_or(false),
			color: m["color"].as_str().map(String::from),
			muted_color: m["mutedColor"].as_str().map(String::from),
			level: m["level"].as_f64().unwrap_or(0.0),
			muted: m["muted"].as_f64().unwrap_or(0.0),
			percent: m["percent"].as_i64(),
			missing: m["missing"].as_bool().unwrap_or(false),
			device: dev(&m["device"]),
			from: dev(&m["from"]),
			slide: m["slide"].as_f64(),
			dots: m["dots"].is_object().then(|| (m["dots"]["n"].as_i64().unwrap_or(0), m["dots"]["i"].as_i64().unwrap_or(-1))),
		};
		let anim = render::Anim { k: a["k"].as_f64().unwrap_or(1.0), failed: a["failed"].as_bool().unwrap_or(false) };
		let _ = writeln!(out, "{}", render::render_key(&model, anim));
	}
	true
}

fn main() {
	let args: Vec<String> = std::env::args().collect();
	if dev_command(&args) {
		return;
	}
	tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(plugin(args));
}

async fn plugin(args: Vec<String>) {
	let _ = log::set_logger(&StderrLog).map(|()| log::set_max_level(log::LevelFilter::Warn));
	register_actions().await;
	tokio::spawn(watch_audio());
	tokio::spawn(tick_loop());
	// OpenDeck owns our lifetime: run() returns when it closes the connection.
	if let Err(e) = run(args).await {
		log::error!("{e}");
		std::process::exit(1);
	}
}
