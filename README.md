# opendeck-system-volume

**System Volume** is a plugin for [OpenDeck](https://github.com/nekename/OpenDeck) that puts your speaker and microphone volume on Stream Deck keys: up, down, mute, and one-press switching between output and input devices. It runs on Linux (PipeWire or PulseAudio) as a small native binary built on the [OpenAction API Rust crate](https://github.com/OpenActionAPI/rust), so there is nothing else to install.

![keys: volume up, down, mute, output device, mic up, mic down, mic mute (muted), input device](docs/keys.png)

⬇️ **Download ready-to-install zip:** [`SystemVolume.zip`](https://github.com/MSpiechowicz/opendeck-system-volume/releases/latest/download/SystemVolume.zip) (always the latest version; release notes and older versions are on the [Releases page](https://github.com/MSpiechowicz/opendeck-system-volume/releases/latest)). See [Installation](#installation) below.

## Keys

| Key | What it does |
|---|---|
| **Volume Up / Volume Down** | Changes the current output's volume by the key's step (5 % by default). Hold the key to keep going. Raising the volume also unmutes. |
| **Mute** | Mutes or unmutes the current output. |
| **Output Device** | Switches to the next output in the key's list (speakers, headphones, monitor…). What is playing moves over with it. |
| **Mic Volume Up / Mic Volume Down** | The same for the current microphone. |
| **Mic Mute** | Mutes or unmutes the current microphone. |
| **Input Device** | Switches to the next microphone in the key's list. |

The volume keys show the live level as a ring around their badge and the percentage below it. The mute keys show only on or off: "Sound on" / "Mic on", or the muted colour with a slashed speaker or microphone (like the desktop's own icon) and "Sound off" / "Mic off". While muted, the volume keys turn the muted colour and say "Muted". The keys update straight away when the volume changes anywhere else: the desktop's volume slider, media keys, or another app.

### The keys follow the current device

The volume and mute keys always act on the **current** output or microphone. After you switch devices (with the Output / Input Device key, or anywhere else), they control the new device at once and show its level.

### Device lists

The settings panel of an Output Device or Input Device key lists every device. Tick the ones the key should switch between, put them in order with ▲▼, and give each one a short name and an icon (speaker, headphones, headset, monitor, microphone, webcam) for the key. The key shows the current device's icon and name, with one dot per device in its list. With nothing ticked, the key cycles through all devices.

### Colours

Each key has a **normal** and a **muted** colour, with presets (Teal, Blue, Violet, Amber, Green, Mono). **Use these colours on all keys** copies them to every key of the plugin.

## How it works

The plugin talks to the sound server with `pactl`, which works with PipeWire (through `pipewire-pulse`, the default on current desktops) and with PulseAudio. It reads the devices, volumes and mute states as JSON, and `pactl subscribe` reports every change. Switching a device sets it as the default and moves the playing (or recording) streams to it.

## Requirements

- Linux with PipeWire (`pipewire-pulse`) or PulseAudio, and `pactl` (package `libpulse` / `pulseaudio-utils`).
- x86_64 or aarch64, glibc ≥ 2.35, OpenDeck ≥ 6.0.

## Installation

### Option A: from the zip

1. **Download the zip:** [`SystemVolume.zip`](https://github.com/MSpiechowicz/opendeck-system-volume/releases/latest/download/SystemVolume.zip).
   It always points to the latest release. The [Releases page](https://github.com/MSpiechowicz/opendeck-system-volume/releases/latest) has the version number, release notes and older versions.
2. **Install it in OpenDeck:** go to **Plugins → Install from file** and pick the downloaded zip. Don't unpack it first.
3. **Put it on keys:** find the **System Volume** category in the action list and drag the keys you want onto your deck. You don't need to restart anything.

### Option B: from source (git clone)

Needs a Rust toolchain ([rustup](https://rustup.rs)).

```bash
git clone https://github.com/MSpiechowicz/opendeck-system-volume.git
cd opendeck-system-volume
./build-zip.sh   # builds the binary and copies it into the plugin folder
ln -s "$PWD/io.github.mspiechowicz.systemvolume.sdPlugin" ~/.config/opendeck/plugins/
pkill -x opendeck || true
setsid opendeck >/dev/null 2>&1 &
```

### Troubleshooting

- **The keys say "No audio server":** `pactl` is missing or can't reach the sound server. Check `pactl info`.
- **A device is missing from the list:** it isn't connected or is turned off in the system's sound settings (its profile is "Off"). The list updates as soon as it appears.
- **The keys stay on their default images:** the plugin binary did not start. Look at `~/.local/share/opendeck/logs/plugins/io.github.mspiechowicz.systemvolume.sdPlugin.log`. A source checkout needs `./build-zip.sh` first, which puts the binary into the plugin folder.

## Releases (automatic)

Every push to `main` that changes the plugin folder, the Rust sources (`src/`, `Cargo.*`) or `build-zip.sh` builds a release: [`.github/workflows/release.yml`](.github/workflows/release.yml) runs the tests, builds the binary for x86_64 and aarch64 Linux, picks the next version from the [Conventional Commits](https://www.conventionalcommits.org/) messages since the last tag (`fix:` bumps the patch number, `feat:` the minor one). It writes the version into `manifest.json`, then builds the zip and publishes it as a GitHub Release.

```bash
cargo test --release            # unit tests + a protocol test (fake OpenDeck, fake pactl)
./build-zip.sh                  # builds the binary, then dist/SystemVolume.zip (version from manifest.json)
target/release/systemvolume --devices   # what the plugin reads from the sound server
tools/make-icons.sh             # renders every icon SVG to PNG (1x + @2x) and docs/store-icon.png
python3 tools/next-version.py   # prints the version the next release would get
```

## Repo layout

```
├── .github/workflows/release.yml # test, build, auto version + zip + GitHub Release on push to main
├── Cargo.toml / Cargo.lock      # Rust package
├── src/
│   ├── main.rs                  # OpenAction actions, hold-to-repeat, frame timer, live updates
│   ├── keys.rs                  # per-key state, what a press does, device lists
│   ├── audio.rs                 # pactl: devices, volume, mute, default device, subscribe
│   └── render.rs                # key frames (SVG)
├── tests/protocol.rs            # fake OpenDeck + fake pactl driving the real binary
├── build-zip.sh                 # builds the binary and packages dist/SystemVolume.zip
├── docs/                        # key sheet, store icon
├── tools/                       # next-version.py, make-icons.sh
└── io.github.mspiechowicz.systemvolume.sdPlugin/
    ├── manifest.json            # plugin + the eight actions
    ├── <target>/bin/systemvolume # the binary (built, not in git)
    ├── pi/inspector.html        # settings panel: step, device list, colours
    ├── icon.svg / icon.png      # plugin icon (+ @2x)
    └── icons/                   # action list icons + default key images (SVG + PNG)
```

## License

See [LICENSE](LICENSE).
