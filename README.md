<img src="docs/images/icon.png" width="128" alt="Silica icon: a group of quartz crystals">

# Silica

Silica builds on the GPL-3.0-or-later projects WinMac and Victory; [NOTICE](NOTICE) names their authors.

![Silica: a program window above the layers Silica, CrossArchitecture, Metal and Apple Silicon](docs/images/banner.svg)

[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**Silica** is a compatibility layer that runs an Xbox Series title on Apple Silicon Macs, from files you supply. Since version 0.3 it does so **without Wine and without Rosetta**: on macOS 27 Silica is a native ARM64 program that loads and starts the title itself, answers its Windows and console calls with code of its own, and runs the title's x86-64 code through Apple's CrossArchitecture. GPU work goes through Silica's own **native Metal backend** (with Metal hardware ray tracing for replacement shaders you supply).

On macOS 15 and 26 Silica runs through Wine, as before, and on macOS 27 the launcher can still switch to it.

**This repository contains no game files, code or assets.** You need your own copy of the title. Silica is not affiliated with or endorsed by any developer, publisher or platform holder. See [NOTICE](NOTICE).

---

## Documentation

| Guide | What it covers |
|---|---|
| **[Tuning guide](docs/tuning.md)** | Every setting worth changing before and during play: the F10 menu, `settings.ini`, rays, memory presets, trackpad pressure, the frame-rate counter |
| **[Mac reference](docs/macos.md)** | Controls, game controllers, Wine patches, Metal and Rosetta problems and the switches that fix them |
| **[Without Wine](docs/without-wine.md)** | The default on macOS 27: what it needs, where the saves are, how to go back to Wine, what to do when it does not start |
| **[ARM64 Wine (optional)](docs/macos-arm64.md)** | Guided setup (`tools/macos/setup-arm64.sh`) for the way through a native ARM64 Wine 12 on macOS 27+ |
| **[Architecture](docs/architecture.md)** | How the loader, runtime, GPU layer and shader translator fit together |
| **[Asset policy](docs/asset-policy.md)** | What may and may not be committed |
| **[Developing](DEVELOPING.md) / [Contributing](CONTRIBUTING.md)** | Building, tests, the rules for a change |

---

## Install with the launcher (macOS 27)

Open the Terminal, paste this line and press Return:

```bash
curl -fsSL https://raw.githubusercontent.com/Silica01/Silica/main/install.sh | zsh
```

It downloads Silica to `~/Silica`, builds the launcher into `~/Applications` and opens it. The launcher's setup page shows what is still missing, builds everything with one click and lets you choose your game folder. You need:

- [Homebrew](https://brew.sh) and Apple's command line tools
- Apple's **Game Porting Toolkit 4.0 beta 4 or newer**: one free download that needs your own Apple sign-in. Leave the `.dmg` unopened in `~/Downloads`
- About 12 GB of free space
- Your own copy of the title, in its original folder layout

Building takes a few minutes. The first start then translates the title's shaders and builds their pipelines before the game opens, about 6 minutes on an M5; later starts only add what is missing. When there is a newer version, the launcher shows an update button; the same line works for that too.

**Coming from 0.2?** Press the update button. The launcher then asks for the new setup once. Your saves and settings are copied to a folder of their own at the first start and stay where they were as well.

On macOS 15 or 26 use the steps below.

**Tried it?** [Tell us how it runs or what went wrong](https://github.com/Silica01/Silica/issues/new/choose). The forms ask for your Mac, the settings and the log.

**Questions, or want to share your results?** Join the [Silica server on Discord](https://discord.gg/vgKuZRHGtu).

---

## macOS 15 and 26: through Wine

### Requirements

- Apple Silicon Mac (M1 or newer), macOS 15 or newer. Measured mostly on a Mac mini M5 Pro with 24 GB.
- Rosetta 2 (`softwareupdate --install-rosetta`), the Xcode command line tools and [Homebrew](https://brew.sh).
- About 15 GB of free disk space. The first `./setup.sh` run takes about an hour.
- Apple's **Game Porting Toolkit 4.0 beta 3 or newer** (the `.dmg`, left unopened in `~/Downloads`).
- An `x86_64-w64-mingw32` C compiler for the Windows side of the Metal bridge (`brew install mingw-w64`, or llvm-mingw).
- Your own copy of the title, in its original folder layout.

### Quick start

1. **Get Apple's Game Porting Toolkit** `.dmg` from [developer.apple.com](https://developer.apple.com/games/game-porting-toolkit/) (any Apple account) into `~/Downloads`.
2. **Build everything**: Wine, D3DMetal, Silica and the Metal bridge. About an hour the first time; finished steps are skipped when you run it again.
   ```bash
   ./setup.sh
   ```
3. **Point Silica at your copy.** Setup makes `silica.toml` from `silica.example.toml`: set `game_dir` in it to your game folder (outside this repository). `tools/macos/silica.sh config` shows what was read.
4. **Play on the native Metal backend** with the measured defaults:
   ```bash
   tools/macos/repro-native.sh "/path/to/<title executable>.exe"
   ```
   Or keep a log of the session in `bench-logs/<name>.log`:
   ```bash
   SILICA_GAME_EXE="/path/to/<title executable>.exe" tools/macos/play-logged.sh mysession
   ```
5. **Let the shaders compile, then start again.** The first start translates every shader: 10 minutes or more at 1 to 15 fps, and until they are done some things (water, effects, some objects) may be missing. The frame-rate counter shows `Shaders N left · M done` with an ETA. When it reaches 0, quit and start again: later starts use the cache and run at full speed.

Using an AI agent? Point it at [AGENTS.md](AGENTS.md): it has the setup, the run command, the defaults and what to tell you about the first run.

`tools/macos/play-main-mac.sh "<title executable>"` alone runs the D3DMetal path, which has no Metal ray tracing.

---

## New in Silica

- Runs without Wine and without Rosetta on macOS 27, with a runtime of its own. In our test drives it was about as fast as through Wine; what goes away is the 20 minutes of building Wine and one of the two Apple downloads.
- A launcher app for macOS in English, German and French, where you pick your own game folder and the main settings. It sets Silica up by itself (macOS 27) and has an update button; FSR 4 can be added from its Upscaler list (needs Xcode, mainly worth it on an M5); its defaults were measured on an M5 with 16 GB.
- The running game shows Silica's name and icon in the Dock (macOS 27).
- A sharper picture without the title's dark corners, at next to no cost; each can be [put back](docs/tuning.md).
- The settings menu over the game (F10) in the launcher's look: every option explained, with all the values it takes and whether a change waits for the next start. The frame-rate counter has the same look.
- PlayStation pads over HID with the title's PS5 trigger effects and PlayStation button prompts (the native Bluetooth path for the DualSense comes from WinMac).
- Fewer hitches: priorities for the submit, upload and audio threads, and faster streaming.

---

## Tune before you play

Everything below has a working default; change it only if your Mac or your taste differs. Full details: **[docs/tuning.md](docs/tuning.md)**.

| What | How | Default |
|---|---|---|
| **Settings menu over the game** | **F10** (fn+F10 on a Mac keyboard), or a pad's **View + Menu** together | on (`SILICA_SETTINGS_MENU=0` turns it off) |
| **Ray-traced lighting** | Needs tracing replacement shaders, which Silica does not ship (see [shaders/replace](shaders/replace/README.md)). Without them the launcher runs `RAYS=0`: the translated shaders with the stand-in lighting. With replacements in place rays come on by default and `RAYS=0` turns them off | off (no tracing replacements shipped) |
| **Global illumination** | `SILICA_GI_QUALITY=low\|medium\|high\|ultra` (wins over the menu). With rays on, **low makes shadow edges flicker**: keep medium or higher | `settings.ini` (medium with rays) |
| **Render size** | `SILICA_UPSCALER_MODE=quality\|balanced\|performance\|ultra performance`, or F10 > Upscaler mode | `settings.ini` (balanced with rays) |
| **Output resolution** | F10 > Resolution (takes effect at the next start), or `SILICA_RESOLUTION=1920x1080` | 1280x720 (`repro-native.sh`), 1920x1080 (`play-logged.sh`) |
| **Frame generation** | Launcher: Frame Generation > Off, x2 or x3. F10 > Frame generation (macOS 26 or newer), or `SILICA_METALFX_FG=0`. x3 (`SILICA_METALFX_FG_FRAMES=2`) shows two made frames between every two real ones; it needs Metal 4, no Wine and a 120 Hz display | on (x2) |
| **Trackpad pressure** | On a Force Touch trackpad the click's pressure is an analog throttle and brake while driving. F10 > Controls, or `SILICA_TRACKPAD_PRESSURE=0` | on, driving only |
| **Mouse look** | Click the window to capture the mouse; **F8** or **Option+Esc** releases it. F10 > Mouse look speed | on |
| **Frame-rate counter** | F10 > Frame-rate counter, or `SILICA_METAL_FPS_OVERLAY=0` | on |
| **Memory profile** | Launcher: Advanced > Performance > Memory profile. Scripts: `SILICA_SET=16gb` or `SILICA_SET=32gb` in front | `16gb` in the launcher app, on every Mac; `32gb` is experimental. Macs with 32 GB or less get a Metal budget of 45 % of memory automatically |

Examples:

```bash
# A smaller render size for more frames:
SILICA_UPSCALER_MODE=performance tools/macos/repro-native.sh "/path/to/<title executable>.exe"

# A 16 GB Mac:
SILICA_SET=16gb tools/macos/repro-native.sh "/path/to/<title executable>.exe"
```

A `SILICA_*` variable you set before a launcher wins over the launcher's default. Every F10 change is saved at once to `settings.ini` beside your saves and is read again at the next start.

---

## Controls (PC layout, the default)

| Input | Action |
|---|---|
| Click in the window | Capture the mouse for the camera (F8 or Option+Esc gives the cursor back; plain Esc is the pause menu) |
| Mouse / trackpad movement | Camera |
| Left / right click | Right / left trigger. While driving, **click pressure** sets the throttle |
| Two-finger click, or double click and hold | Brake while driving |
| W A S D | Move. At the wheel W is the throttle and S the brake |
| Shift / Space / F / R | Sprint / jump (handbrake at the wheel) / vehicle / reload |
| Tab, mouse wheel | Weapon wheel, draw the weapon or put it away |
| Q / E | Cover / interact |
| Left Ctrl or C / Z | Crouch / look behind |
| V / Esc or P | Map / pause |
| Arrow keys | D-pad |
| I J K L | Camera from the keyboard |
| F10 | Settings menu; its Keys page changes every key |

`SILICA_KEYMAP=legacy` brings back the older keyboard layout. Xbox and PlayStation pads work through Apple's GameController without Wine and through SDL in Wine: see [docs/macos.md](docs/macos.md).

---

## Repository layout

| Path | What it is |
|---|---|
| `apps/silica-mac`, `arm64` | The program without Wine: maps and starts the title, the Windows functions it calls, window, input and sound; `arm64` is its ARM64 form with the calls to and from x86-64 code |
| `crates/silica-os` | The Windows functions Silica's own crates use, for macOS |
| `apps/silica` | The `silica.exe` program for the way through Wine: commands and the run loop |
| `crates/silica-loader` | Maps and patches the title's image and starts it |
| `crates/silica-hle` | The console runtime: system library stand-ins, input, memory, the settings file |
| `crates/silica-gpu` | D3D12.X to PC D3D12, and the native Metal backend in `src/metal/` |
| `crates/silica-shader` | The shader recompiler (console GPU shaders to DXIL and Metal) |
| `crates/silica-formats` | Texture layouts and codecs |
| `crates/silica-game` | What is specific to the supported title build: hooks and settings fields |
| `crates/silica-metal-host`, `crates/silica-metal-proto` | The macOS side of the Metal bridge and its protocol |
| `shaders/replace` | The replacement-shader format and heap include (five compute replacements of our own are shipped, none for ray tracing) |
| `tools/macos` | Setup, the Wine build and its patches, launchers, `metal-bridge.sh`, the test runner |

## Development

```bash
cargo test --workspace
tools/macos/test-wine.sh --workspace   # GPU tests, under Wine
```

One fix per commit, and new behaviour behind a `SILICA_*` switch. See [DEVELOPING.md](DEVELOPING.md).

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
