# Notes for AI agents

You are helping someone set up and run Silica, a compatibility layer that runs an Xbox Series title they own on
an Apple Silicon Mac: without Wine on macOS 27 ([docs/without-wine.md](docs/without-wine.md)), through CrossOver Wine and
Rosetta on macOS 15 and 26, on a native Metal backend either way. This file is what you need to do that
well. The README and `docs/tuning.md` have the details.

## What the user must provide (you cannot)

- **Their own copy of the game**, dumped from their own console, in a folder **outside this repository**. Never
  download game files, and never fetch them from anywhere but the user's own disk.
- **Apple's Game Porting Toolkit `.dmg`**: from https://developer.apple.com/games/game-porting-toolkit/ with their
  Apple account (a free one works), saved in `~/Downloads`. They sign in themselves; you do not handle their Apple
  ID. `setup.sh` finds the `.dmg` there (or `GPTK_DMG=<path>`).
- Their go-ahead for Homebrew installs, about 15 GB of disk, and an hour of building (macOS 27 without Wine: about 12 GB
  and a few minutes).

Requirements: Apple Silicon Mac, macOS 15 or newer (frame generation needs macOS 26), Rosetta
(`softwareupdate --install-rosetta`), the Xcode command line tools (`xcode-select --install`), Homebrew, 16 GB of
memory or more (24 GB is the measured size).

## Setup

On macOS 27 use the launcher app or `tools/macos/setup-native.sh` (see "The launcher app" below). On macOS 15 and 26:

```bash
./setup.sh
```

One command, safe to run again (finished steps are skipped). It installs Homebrew tools and Rust, builds Wine from
CodeWeavers' CrossOver source (the long part, about an hour), adds D3DMetal from the `.dmg`, builds Silica and
builds the Metal bridge. Run it in the background and tell the user it takes about an hour the first time.

If mounting the `.dmg` fails inside your sandbox, setup says so: ask the user to run `./setup.sh` once from their
own Terminal, then carry on.

Then point Silica at the game: `setup.sh` copies `silica.example.toml` to `silica.toml`; set `game_dir` to the
user's game folder and check it:

```bash
tools/macos/silica.sh config
```

## Run

```bash
tools/macos/repro-native.sh "/path/to/<the game's executable>.exe"
```

That is the recommended launcher (native Metal backend, the measured defaults). A macOS path or a `Z:\...` path
both work. To keep a log of the session in `bench-logs/<name>.log`:

```bash
SILICA_GAME_EXE="/path/to/<the game's executable>.exe" tools/macos/play-logged.sh <name>
```

The launchers press Enter on the first screens by themselves (20, 30 and 40 s after start).

## The launcher app (macOS 27 or newer)

Silica Launcher is a window with the main settings and a button to choose the game folder. It starts the title **without
Wine**, not with what `./setup.sh` makes, so it needs its own setup (about 12 GB free):

1. `./install.sh` (or the `curl` line in the README, which also downloads the repository to `~/Silica`) builds the app
   into `~/Applications` and opens it.
2. Its setup page lists what is missing. The user downloads the Game Porting Toolkit 4.0 beta 4 (or newer) `.dmg` with
   their Apple sign-in and leaves it in `~/Downloads`.
3. "Set up" in the app runs `tools/macos/setup-native.sh`, which you can also run yourself: safe to run again, and it
   stops with instructions when something is missing. The app's log of it is `target/setup.log`. With the switch
   "Without Wine" off (Advanced page) it is `tools/macos/setup-arm64.sh`, which builds an ARM64 Wine and also needs Apple's
   Metal Shader Converter ([docs/macos-arm64.md](docs/macos-arm64.md)).
4. **Updates:** when `main` on GitHub is newer than the commit the app was built from, an update button appears at the top
   right ("Check for updates" on the Advanced page looks at once). It runs `git pull --ff-only`, builds the app again and
   reopens it; the next start of the game builds Silica and the Metal bridge again, so that start takes longer. An
   installed FSR 4 is built again then too. The update stops when files in the checkout were changed by hand; the app's build log is `target/update.log`. An app from before
   the button existed gets it by running the `curl` line once more.
5. **FSR 4** is optional: Upscaler > FSR 4 > Install in the app runs `tools/macos/fsr4/install.sh`, which needs Xcode
   (opened once). MetalFX upscales without it. The app's log of it is `target/fsr4-install.log`.

`tools/macos/start-game.zsh` holds the launcher's defaults. They were measured on an M5 with 16 GB. On a 16 GB Mac
it raises the GPU memory limit (`iogpu.wired_limit_mb`) to 13312 MiB until the next restart; macOS asks the user for the
password, and the game starts without it too. Other memory sizes keep macOS's own limit. On macOS 15 or 26 use `./setup.sh` and `tools/macos/repro-native.sh` instead.

## Tell the user this before the first start: shaders compile on the first run

The first start translates every one of the game's shaders for Metal. **Say this to the user before you launch**:

- The first run is slow: a black screen for the first minute or so, then 1 to 15 fps, for 10 minutes or more.
- Things can be missing until their shaders are done: **water, effects and some objects may not show**, and the
  picture may look broken in places. That is expected, not a failed setup.
- The frame-rate counter at the top left shows `Shaders: N left, M done` with the time to go.
- **When the counter's "left" reaches 0, quit the game and start it again.** Later starts read the shader cache and
  run at the normal speed (about 20 to 30 fps on a 24 GB M5 Pro).
- The cache is rebuilt after an update that changes the shader translation code, so the first run after such an
  update is slow again. Say so when you update the checkout for them.

The launcher app builds them before the game opens instead (about 6 minutes on an M5 the first time), so none of this
shows there.

To quit: the game's own menu, or close the window. If it hangs under Wine:
`WINEPREFIX="$PWD/target/wineprefix-play" target/wine-cx/bin/wineserver -k`

## What the game runs at if the user sets nothing

| What | Default |
|---|---|
| Backend | Native Metal (`SILICA_GPU=metal`), Series S console profile |
| Output size | 1280x720 with `repro-native.sh`, 1920x1080 with `play-logged.sh`; the window fits the screen |
| Render size | The game's own (quality, 0.667 of the output a side), scaled up by MetalFX temporal |
| Frame generation | On (macOS 26 or newer): MetalFX makes a frame between every two, with motion clean-up |
| Frame-rate cap | The game's own (30) |
| Lighting | Ray-traced lighting off (it needs tracing replacement shaders, which Silica does not ship): the game's translated shaders with the stand-in lighting |
| Quality levels | The game's own for every setting |
| Frame-rate counter | On |
| Controls | PC keyboard and mouse; click the window to capture the mouse, F8 or Option+Esc releases it; Force Touch trackpad pressure is throttle and brake while driving; game pads work; a DualSense paired over Bluetooth is read natively (`SILICA_DUALSENSE=1`: PlayStation symbols, adaptive triggers, light bar, touchpad on the map, F10 → DualSense) |
| Memory | On Macs with 32 GB or less, Metal may hold 45 % of memory; the launcher app takes the `16gb` memory profile on every Mac (`32gb` is experimental: a tester's game froze with it). With the scripts use `SILICA_SET=16gb` on a 16 GB Mac, which also gives unused textures up near the device's working set (`SILICA_METAL_GOVERNOR=1`) |

## Tuning

- **F10** (fn+F10) opens the settings menu over the game. Every change is saved at once to `settings.ini`, inside
  the Wine prefix: `target/wineprefix-play/drive_c/users/crossover/AppData/Local/silica/data/<title id>/settings.ini`.
  You can also edit that file before a start; `docs/tuning.md` lists every key.
- Any `SILICA_*` variable put in front of a launcher wins over the launcher's default and over `settings.ini`.
- More frames: `SILICA_UPSCALER_MODE=performance`, or a lower resolution in F10 (takes effect at the next start).
- Crashes are noted in `.../silica/data/<title id>/crashes.log`; a `play-logged.sh` log has the rest.

## If you change the code

- Build: `tools/macos/silica.sh --version` (it sets the compiler variables the build needs). After any change to
  `tools/macos/metal-bridge.sh`, build the bridge again:
  `sh tools/macos/metal-bridge.sh target/metal "$(brew --prefix)/bin/x86_64-w64-mingw32-gcc"`.
- Do not run `cargo fmt` on whole crates: the tree is not rustfmt-clean and it would rewrite hundreds of files.
  Format only the lines you touch.
- Nothing from the game is ever committed: no executables, shaders, textures, saves or logs. `cargo xtask policy`
  checks the tree; `bench-logs/` and `silica.toml` are git-ignored.
