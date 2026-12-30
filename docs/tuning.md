# Tuning guide

How to set Silica up for your Mac before the first start, and what to change while you play. Every setting has a working default; this page says what each one trades.

Three places hold settings, and the higher one wins:

1. **Environment variables** you put in front of a launcher (`SILICA_*`, `RAYS`). They win over everything.
2. **The F10 menu** and its file, **`settings.ini`**, beside your saves.
3. **The launcher's defaults** (`tools/macos/play-main-mac.sh`, `tools/macos/rays.sh`, `tools/macos/repro-native.sh`).

```bash
# A variable before the launcher applies to that run only:
RAYS=0 SILICA_UPSCALER_MODE=performance tools/macos/repro-native.sh "/path/to/<title executable>.exe"
```

---

## 1. Pick a launcher

| Launcher | Use it for |
|---|---|
| Silica Launcher, or `SILICA_GAME_EXE=<exe> tools/macos/start-game.zsh` | **Recommended on macOS 27.** Without Wine ([without-wine.md](without-wine.md)), 1920x1080 output, with the launcher's defaults. `SILICA_RUNTIME=wine` in front, or the launcher's switch, goes through Wine |
| `tools/macos/repro-native.sh <exe>` | **Recommended on macOS 15 and 26.** Native Metal backend, Series S profile, 1280x720 output (rays on only with replacement shaders in place) |
| `SILICA_GAME_EXE=<exe> tools/macos/play-logged.sh <name>` | The same, with a 1920x1080 output and the session's log kept in `bench-logs/<name>.log` (frames over 100 ms are noted) |
| `tools/macos/play-main-mac.sh <exe>` | Apple's D3DMetal path. No Metal ray tracing |

`SILICA_CONSOLE=series-x` plays the Series X profile (more memory and GPU load; Series S is the measured one).

The launchers press Enter on the first screens (20, 30 and 40 s in) so a start reaches the menu by itself. `SILICA_KEYS=` (empty) turns that off.

---

## 2. The F10 settings menu

Press **F10** (fn+F10 on a Mac keyboard), or a pad's **View and Menu buttons together**. Arrows or the d-pad move, Enter or A changes a value, Esc or B goes back, Tab or the shoulders change the page. While the menu is open the game gets no input.

Each change takes effect at once unless it says otherwise, and is written at once to `settings.ini`. `default` leaves a value to the title or the launcher.

### Picture page

| Option | Values | Notes |
|---|---|---|
| Resolution | 3840x2160, 2560x1440, 1920x1080, 1664x936, 1280x720 | **At the next start** (the title makes its window once) |
| Frame-rate cap | 30, 40, 60 | |
| Upscaler (MetalFX) | temporal, spatial, bilinear | temporal is the sharpest |
| Upscaler mode | quality (0.667), balanced (0.58), performance (0.5), ultra performance (0.333) | Render size per side before upscaling. Marked "now, resets": render targets are made again |
| Frame generation | off, on | MetalFX frame interpolation, macOS 26 or newer. Doubles the frames shown; fast pans show streaks at the edges |
| FG motion clean-up | off, on | Mended motion vectors for frame generation: less flicker behind fast vehicles |
| Window scaling | nearest, linear, metalfx | How the picture is scaled to the window |
| Frame-rate counter | off, on | The counter at the top: fps, frame time, CPU, memory, shader progress, `FG` when frame generation runs |
| Render scale, anti-aliasing, motion blur (limit, scale), gamma, sync interval | | The title's own settings |

### Controls page

| Option | Values | Notes |
|---|---|---|
| Trackpad pressure | off, driving, always | Click pressure as an analog trigger. `driving`: only in a driver's seat; on foot a click is a full press |
| Full press at | 40 % to 100 % | How hard a press gives the whole trigger. Lower is lighter |
| Lightest press | 0 % to 40 % | The trigger's value at the lightest click |
| Double click brakes | off, on | Double click and hold the second press to brake |
| W / S at the wheel | off, on | W throttle, S brake in a driver's seat |
| Mouse look speed | 0.25x to 4x | Camera speed for the mouse and trackpad; `[` and `]` change it in play |
| Mouse aims directly | off, on | The camera follows the mouse exactly. Off, the mouse plays the right stick |
| Invert mouse up / down | off, on | |
| Mouse speed, weapon wheel | 0.25x to 4x | In the weapon wheel the mouse is the right stick |
| Mouse wheel | off, weapons, bumpers | What it does in play; in menus it always scrolls |
| Mouse in menus and map | off, on | The map moves, drags and zooms with the mouse; in menus the mouse steps through the entries. Left click is A, right click B |
| Sprint | direct, hold A, tap A, hold left stick, tap left stick | What the sprint key does. `direct`: the title's sprint itself, whatever control scheme is picked in the title |
| Slow walk | 20 % to 80 % | How far the slow walk key lets the stick go |
| Extra keys | off, on | Keys for headlights, horn, nitro, quick throw, shoulder, dive and an aircraft's yaw |
| Throttle key builds up / lets go | off, 300 to 1500 ms / at once to 500 ms | The throttle key's way to a full press and back |
| Camera behind the vehicle | never, after 1.5 s, original | When the camera turns back behind the vehicle |
| Pad bumpers turn the nose | off, on | In an aircraft, for a real pad |
| Button icons | auto, keys, Xbox, PlayStation | **At the next start** |
| Reset keys and mouse | | Every key and control but the trackpad's back to its default |

Direct aiming, the extra keys, sprint, jump, crouch and reload on foot, the vehicle camera and the mouse on the map work inside the title and need its build 1.0.2.1. `SILICA_PLAY_HOOKS=0` turns all but the last off: sprint, jump, crouch and reload are then a pad's A, X, left stick and B.

### Keys page

Every action has a row with its key. Enter on a row, then the new key or mouse button; Delete leaves the action without a key, Esc cancels. When another action that counts in the same place (on foot, driving, flying) has the same key, the panel says so. The keys are in `settings.ini` under `[keys]` by the names the page shows (`key_jump = Space`), and changes to that file are taken while the title runs. F8, F10 and F11 stay with the layer.

### DualSense page

For the native DualSense (`SILICA_DUALSENSE=1`, on by default in the launchers). The DualSense's touchpad click with Options opens the menu as View and Menu do. Each row's line below the list says whether a native pad is connected and what a row still needs at start.

| Option | Values | Notes |
|---|---|---|
| Grip vibration | off, 1 to 10 | Both grips. Default 10 |
| Soft vibration boost | off, light, medium, high | Faint vibrations easier to feel |
| Short grip pulses | off, on | Keeps brief vibrations that would end between controller updates (`SILICA_DUALSENSE_PULSES`) |
| Grip routing | combined, split | Split: low tones left, high tones right (`SILICA_DUALSENSE_SPLIT`) |
| Trigger vibration | off, 1 to 10 | The title's L2/R2 motor levels. Default 10 |
| Vehicle resistance | off, 10 % to 40 % | The R2 stop near 70 % in vehicles: the title's stop raised to this strength, or the bridge's own with `SILICA_DUALSENSE_NOTCH=1`. Default 20 % |
| Adaptive speed limiter | off, on | Needs `SILICA_DUALSENSE_NOTCH=1` and `SILICA_DUALSENSE_SPEED_LIMITER=1` at start; changes the driving controls |
| Adaptive resistance | off, 1 to 10 | The title's own trigger effects (weapons and the like). Default 5 with `SILICA_DUALSENSE_EFFECTS=1` |
| Light bar | system, game, custom, off, blue, red, amber, white | `game` follows the title's colours; `custom` is `SILICA_DUALSENSE_LIGHT` (RRGGBB) |
| Touchpad | click, map, swipes, both | One finger drags the open map, two pinch; swipes tap the d-pad outside the map. A click is always View |

### Untested page

About 80 of the title's quality levels and distances (lighting, shadows, reflections, textures, detail distances, ray-traced shadows). They are passed to the title as its own menu would; their effect on a Mac is not measured. The one that matters most is below.

---

## 3. Ray-traced lighting (`RAYS`)

On the native Metal backend the title's own lighting can run on the Mac GPU's ray-tracing hardware: lamps light their own pools, shade is shade, and headlamps throw light where they point. It needs tracing **replacement shaders** for the title's lighting programs, and **Silica does not ship any of those** ([shaders/replace](../shaders/replace/README.md) describes the format). Without them the launcher runs as `RAYS=0`.

| Setting | Effect |
|---|---|
| no replacements (the default) | Rays off: the translated shaders with the stand-in lighting (an even fill light, flatter at night). GI and the upscaler follow `settings.ini` |
| replacements in `shaders/replace` or `SILICA_SHADER_REPLACE_DIR` | Rays on by default: hardware ray tracing, GI quality medium, upscaler balanced |
| **`RAYS=0`** | Rays off even with replacements in place, about 2 fps faster |
| `SILICA_GI_QUALITY=low\|medium\|high\|ultra` | Global illumination quality. Wins over the menu |
| `SILICA_UPSCALER_MODE=...` | Render size. Wins over the menu |
| `RAYS_PLUS=1` | Adds the replacement programs that do not trace (water, decals and others) |

**Keep GI at medium or higher with rays on.** At `low` the screen probes get too few rays and light and shadow edges flicker from frame to frame near lamps. Medium costs about 6 fps at the same render size; the balanced upscaler wins most of it back.

Measured on a 24 GB M5 Pro, Series S, standing at night: about 23.5 fps with rays (GI medium, balanced) against about 25 without.

To keep your own menu values for GI and the upscaler while rays stay on, set the variables empty:

```bash
SILICA_GI_QUALITY= SILICA_UPSCALER_MODE= tools/macos/repro-native.sh "<exe>"
```

`SILICA_METAL_RT_SHARE_VERTICES=1` opts into a positions copy for indexed float3 geometry without a transform. A full group of 32 lanes can read a vertex once when all its indices fit in a span of 32 vertices. Wider spans use packed reads. Other formats, short sources and partial groups use the original loop. The copy still occupies 36 bytes per triangle. It takes fresh data on each update. Unset the variable to restore the default pipeline.

Build the offscreen check with `sh tools/metal/rt-positions/build.sh` and run `target/rt-positions/check` on a Mac with a 32-lane Metal GPU. It compares the entire destination and the diagnostic counts, then checks which groups used sharing with a separate instrumented kernel.

Hardware rays use `SILICA_METAL_RT_OVERLAP=1` by default. Metal can run consecutive geometry preparation jobs together when they use the same pipeline and write disjoint ranges in the same private buffer. Set `SILICA_METAL_RT_OVERLAP=0` to restore a barrier between jobs when comparing performance or troubleshooting rendering issues.

---

## 4. Trackpad, mouse and keyboard

| Variable | Default | Effect |
|---|---|---|
| `SILICA_KEYMAP` | `pc` | `legacy` brings back the older keyboard table |
| `SILICA_TRACKPAD_PRESSURE` | `1` | `0` off, `1` while driving, `always` |
| `SILICA_TRACKPAD_CURVE` | `0.05,0.4,1` | `<lightest>,<full>,<gamma>`: trigger = lightest + (1 - lightest) × (pressure / full)^gamma. Raise `full` for a firmer press, gamma above 1 for a softer start |
| `SILICA_TRACKPAD_DOUBLE_BRAKE` | on | Double click and hold brakes; `SILICA_TRACKPAD_DOUBLE_MS` is the double-click window (350 ms) |
| `SILICA_TRACKPAD_BEHAVIOR` | `generic` | `default`, `accelerator` or `click` for the trackpad's pressure steps |
| `SILICA_KEYBOARD_DRIVING` | `1` | W / S as throttle and brake at the wheel |
| `SILICA_PLAY_HOOKS` | on | `0`: no direct aiming, extra keys or vehicle camera hold, and sprint, jump, crouch and reload go through pad buttons |
| `SILICA_MOUSE_PAD` | on | `0` turns mouse look off |
| `SILICA_MOUSE_SENS`, `SILICA_MOUSE_DEADZONE` | | Mouse look speed and dead zone |
| `SILICA_STEER_RAMP` | on | A / D steering ramps to full lock in about 110 ms; `0` is instant |
| `SILICA_STICK_DEADZONE` | `0.15` | A pad's stick dead zone |
| `SILICA_PAD_RUMBLE` | `0` | `1` turns pad rumble on (every pad but the native DualSense, which has its own). Without Wine not tried on a pad yet |

### DualSense (PlayStation 5 controller)

The DualSense is read natively, over Bluetooth, through Apple's GameController in the Metal bridge (from
the original project). It needs no Wine HID setting. Pair it in System Settings → Bluetooth before the start. While it is
connected it is the only pad; Wine's copy of it is left out.

| Variable | Default in the launchers | Effect |
|---|---|---|
| `SILICA_DUALSENSE` | `1` | `1` reads one DualSense natively (Metal backend only). `0`: Wine's pad, and the HID reader below |
| `SILICA_DUALSENSE_EFFECTS` | `1` | The title's adaptive trigger effects (Adaptive resistance 5) and its light-bar colours |
| `SILICA_DUALSENSE_MAP` | `1` | Touchpad gestures on the open map |
| `SILICA_DUALSENSE_FEEDBACK` | `1` | `0` turns grip vibration and every trigger effect off |
| `SILICA_DUALSENSE_NOTCH` | `0` | `1`: the bridge's own R2 stop in vehicles at 70 % travel; it takes over R2 and L2 in vehicles. `0`: the title's PS5 curves reach the pad, and its R2 driving stop (one zone at 1/8) is raised to Vehicle resistance |
| `SILICA_DUALSENSE_BRAKE` | `0` | `1`: the title's heavy-brake L2 curves become an L2 stop. `SILICA_DUALSENSE_EARLY_BRAKE=1` prepares it between throttle and brake |
| `SILICA_DUALSENSE_SPEED_LIMITER` | `0` | With the notch: the adaptive speed limiter and its F10 row |
| `SILICA_DUALSENSE_GRIP`, `_TRIGGER`, `_ADAPTIVE`, `_RESISTANCE`, `_BOOST`, `_LIGHT_MODE`, `_TOUCHPAD` | | Start values of the F10 rows above |
| `SILICA_DUALSENSE_TRACE` | `0` | `1` logs every title effect sent to the pad |
| `SILICA_PROMPTS` | `auto` | `auto`: PlayStation symbols with the native DualSense asked for or a PlayStation pad on HID; without Wine the title's own if only other pads are connected at the start; `playstation` always; `xbox` the title's own; `keys` the keys as bound. Unset, the menu's "Button icons" decides |

Without the native path (`SILICA_DUALSENSE=0`, or not on Metal) a PlayStation pad is read from Wine's HID
(`SILICA_DS_TRIGGERS`, `SILICA_DS_TRIGGER_STRENGTH`, `SILICA_DS_LIGHTBAR`); that needs the Wine prefix's raw HID
(`DisableHidraw` unset), which `setup-arm64.sh` turns off. USB haptics, the controller speaker and the USB volume
guard of upstream are not built.

The pressure throttle reads which seat the player is in, for the one supported build of the title only. On any other build pressure stays off and a click is a full press.

---

## 5. Memory

| Mac | What to do |
|---|---|
| 16 GB | `SILICA_SET=16gb` (reads `tools/macos/sets/16gb.txt`: unused textures given up near the device's working set with `SILICA_METAL_GOVERNOR=1`, shader containers kept on disk). Use 1280x720 and the performance upscaler mode |
| 24 GB | Nothing (the launcher app takes the `16gb` set); the launcher sets a Metal budget of 45 % of memory and logs memory every 5 s |
| 32 GB | As 24 GB. `SILICA_SET=32gb` (launcher app: Advanced > Performance > Memory profile) is experimental: nothing given up early, larger caches for streamed textures; a tester's game froze entering the world with it |
| 48 GB and more | As 32 GB. If runs slow down partway, see [SLOW-RUNS.md](SLOW-RUNS.md) for the wire limit |

If memory is tight or textures turn to coloured noise:

| Variable | Effect |
|---|---|
| `SILICA_METAL_TEX_MIP_DROP=0..3` | Leaves out the finest levels of large textures (saves memory, less sharp). Default 0 |
| `SILICA_METAL_BUDGET_GB=<n>` | Above this the device gives empty heaps back at once |
| `SILICA_ARENA_STEP_MB=<1..32>` | The streaming memory is committed in steps of this size, a power of two, 2 unless set. That held about 0.44 GB less than 32 while driving. More steps come and go, so if driving stutters more than before, try 32 with `SILICA_ARENA_LAZY=0` |
| `SILICA_ARENA_LAZY=1` | A piece of the streaming memory is in the GPU's memory only once the GPU is handed it (on unless `0`) |
| `SILICA_ARENA_TAILS=1` | Start script: on. Blocks of the streaming memory of up to 2 MiB are placed page by page, in the fullest step they fit in, and the emptier steps go back to macOS: about 400 MiB in memory and handed out to nobody in place of 490 (one drive each, 27 Dec) |
| `SILICA_DSTORAGE_MEMCACHE=1` | A cache of decoded textures (`SILICA_DSTORAGE_MEMCACHE_MB`, 256 unless set). Start script: off but with the `32gb` set; on a 16 GB Mac it held 250 MiB and saved some 2 MiB of decoding a second |
| `SILICA_ARENA_KEEP=<MB>` | Empty steps of the streaming memory kept for the next use. The launcher sets 128, but 256 with the `32gb` set |
| `SILICA_METAL_BUF_HEAP_MB=<MB>` | The size of the heaps small pieces of the title's physical memory share, 16 to 1024. Default 64 (256 until 0.1.2) |
| `SILICA_METAL_TEX_COMPRESS=0` | On in the start script and the launcher (off unless set elsewhere). Colour targets keep the GPU's lossless compression (M5: also those shaders write). Learns first: a target goes without pixel-format views once runs with the switch saw it for 5 minutes and the game never viewed it in another format (`texture-casts.txt` beside the pipeline cache; delete it to learn again). Picture unchanged; gain in the game not measured yet. `0`: off |
| `SILICA_METAL_TEX_HEAP_MB=<MB>` | The size of the heaps streamed textures lie in, 4 to 64. The launcher sets 8; 16 unless set |
| `SILICA_METAL_ALIAS_LAZY=1` | The title's 297 MB pool for passing images in pieces of 1 MB that get memory only when something uses them, about 0.1 GB less. Off, as unless set: with it the GPU reads old data where a range reaches over two pieces, and it hung in the first scene of a new story |
| `SILICA_METAL_GOVERNOR=1` | Frees unused textures when the device nears its working set, and refuses a settings change that resets the frame with less than 1.5 GiB of room. The `16gb` set turns it on (`0` turns it off). Its line once a minute says how much of the use is outside the residency set: that part is counted, and no pass can free it |

---

## 6. Picture and speed

| Variable | Default | Effect |
|---|---|---|
| `SILICA_DRAW_SCALE_START` | `0.7` below 32 GB, else unset | Where "Object detail distance" in the F10 menu starts: lower shows far things later and saves GPU time and memory. The menu and `settings.ini` win over it. `SILICA_DRAW_SCALE` (0.2 to 1.5) fixes the value for a run instead, and the menu then cannot change it |
| `SILICA_FIDELITYFX_METALFX` | `temporal` | `spatial`, `bilinear`, or `0` for the title's own upscaler |
| `SILICA_METALFX_FG` | `1` | MetalFX frame generation; `0` off |
| `SILICA_METALFX_FG_CLEAN` | `1` | Motion-vector clean-up for frame generation |
| `SILICA_METALFX_PREMAKE` | `1` | Makes the MetalFX temporal scaler the last run used again at the start, on a thread of its own (its key: `metalfx-temporal.key` in the shader cache folder), so the world's first upscale takes it instead of making one. Making it held that frame 270-378 ms on a 16 GB M5; with it the world's first frame took 206 ms instead of 665 ms. `0` off |
| `SILICA_FSR4_PREPARE` | `1` | With FSR 4 on: makes its kernels, weights and pipelines at the start, on a thread of its own, for the kind of frame the last run upscaled (its key: `fsr4-frame.key` in the shader cache folder), so the world's first frame does not wait for them. The first start with a new size or without the file makes them there as before. `0`: always there. |
| `SILICA_METALFX_FG_EDGE` | on | Frame generation without the faint rectangle near the picture's border while driving: the generated frame goes over to the one real frame that still has the place gradually. About 0.13 ms GPU per generated frame at 1080p. `0` off |
| `SILICA_METALFX_FG_RIDE` | on | Frame generation without a second shadow and the car's rear smeared over the road behind it while driving: what rides with the car is taken from where it stands in both real frames. About 0.4 ms of GPU a generated frame on an M5; `0` off |
| `SILICA_METALFX_FG_OWN` | `1` (start script) | With `SILICA_MTL4_PRESENT=1`. `1`: the generated frame is made by Silica's own programs from both real frames, their depth and their motion, in place of MetalFX's frame interpolator and the two corrections above. In a test program on an M5 2.5 to 3.2 ms of GPU a generated frame at 1080p with real frames of the title, against 3.0 to 3.1 ms (up to 0.3.5 it took 2.2 to 2.8 ms, with more faults about the car); in a drive with both in turn a frame took 1.6 to 1.9 ms less (its first version, 1.1 ms). The first two frames after a cut have none in between (`SILICA_METALFX_FG_ALONE`); with Metal 3 MetalFX makes them all. `0`: always MetalFX. `ab` changes between both every 2 s (`SILICA_METALFX_FG_OWN_MS`) and logs what a frame took each way; `SILICA_METALFX_FG_OWN_SAVE=<folder>` saves a few frames' picture, depth and motion every 1200 frames (`SILICA_METALFX_FG_OWN_SAVE_EVERY`), 40 times at most, for comparing both offline |
| `SILICA_METALFX_FG_ALONE` | `1` (start script) | With `SILICA_METALFX_FG_OWN=1`. `1`: MetalFX's frame interpolator (52 MiB of memory at 1080p, 90 at 1440p) and the texture of its corrections are made only if Silica's own programs cannot be. The two frames after a cut, for which the own way has no history yet, are shown without one in between. `0`: the interpolator is always there and makes those two |
| `SILICA_METALFX_FG_FRAMES` | `1` | How many frames are made between every two real ones: `1` (x2) or `2` (x3). Two need `SILICA_METALFX_FG_OWN=1`, `SILICA_METALFX_FG_ALONE=1`, `SILICA_MTL4_PRESENT_QUEUE=1` and `SILICA_METAL_PRESENT_LATER=1` (the start script's own without Wine), and a display with at least three refreshes a real frame: 120 Hz up to 40 fps, 60 Hz up to 20 fps. Else there is one. The controls answer no faster, the real picture is shown up to one refresh later than with one |
| `SILICA_METALFX_FG_TIMES` | `0` | `1`: logs every 300 real frames how long the real and the generated pictures stayed on the display |
| `SILICA_METALFX_SYNC_INIT` | off | `1`: the temporal scaler compiles its upscaler as it is made (in the frame that first upscales). Off: MetalFX compiles it in the background and upscales the first few frames more simply meanwhile |
| `SILICA_SLEEP_DIRECT` | on for native Metal | For sound that stutters while the CPU is busy. Wine yields before every `Sleep`, and on macOS a yield with every core busy can hold a thread back for a 10 ms scheduler quantum: the title's mixer paces its 5.33 ms blocks with `Sleep(2)`, which then took exactly 10 ms again and again. `1`: a timed `Sleep` of any of the title's threads waits without the yield, and `Sleep(0)` on its audio threads returns at once. `0`: Wine's own `Sleep`. `audio`: its audio threads only (the mixer's pacing thread is not one of them, so this was not enough). With 12 busy processes beside the game on an M5 Pro the mixer made 178 blocks a second on average (101.8 at worst) without it and 187.5 (186.0 at worst) with `1`. `SILICA_FRAME_WAITS=1` shows the sleeps: `asked` and `latest ... over` |
| `SILICA_STALL_SAMPLES` | `0` | How many native samples of the title a run may take, one at each standstill of 0.5 s (`bench-logs/<run>-stall-<n>.txt`). For diagnosis only: taking one makes the standstill longer and the sound crackle. `12` is a good number |
| `SILICA_AUDIO_PATIENCE_MS` | `1000` | The title closes and reopens its whole sound output when one period's signal is 100 ms late, which crackles while the world loads. This is how long the output may take nothing before that is allowed (title 1.0.2.1). The log gives each request's reason and each opening (`sound output:`). `0`: at once, as the title does it |
| `SILICA_MAC_AUDIO_AHEAD_MS` | `30`; `50` for AirPods with their microphone in use | Without Wine only. How much sound is kept waiting for the output device, 10 to 500 ms: more for sound that stutters, but it comes later by as much. A device that takes more than usual at once has that on top of the 30 ms: Bluetooth headphones whose microphone is in use take 20 ms. The log names the device (`sound device`) and, every 10 s in which the title was late, the gaps (`sound gaps`) |
| `SILICA_AUDIO_ECORES` | `1`; `0` without Wine | Without Wine `0`, as single sounds came up to 0.46 s late with `1`. Audio threads on the efficiency cores (the Darwin background band; macOS refuses a QoS on Wine threads), so the frame threads keep the performance cores. `1`: the decoding workers (`apu-worker`, `dsp-worker`, `xma-decoder`); `all`: every audio thread, the mixer too; `0` off. Wins over `SILICA_AUDIO_PRIORITY` for those threads. One pair on a 24 GB M5 Pro (ARM64 Wine, uncapped, FG off): mean fps the same within noise, minimum 18.9 -> 21.9 fps, hitches 9 -> 2, sound clear. `all` is not measured: if sound crackles, go back to `1`. The log shows `SILICA_AUDIO_ECORES: audio thread on the efficiency cores` once per thread (`band` 0: set) |
| `SILICA_WIND_STEPS` | `4` | How often a frame the wind's pressure is smoothed; the title does it 10 times. An even number, `0`: as the title does it. The wind is a little less exact. 1.2 to 0.4 ms GPU a frame on an M5, standing |
| `SILICA_HALVES_LOCAL_FOR` | 21 programs | Compute programs, by hash, whose two halves of a 64-lane wave run as waves of their own, without the hand-overs that keep them in step: less exact. 3.4 to 2.0 ms GPU a frame on an M5, standing. If shadows, hair or trees flicker, start with it empty (`SILICA_HALVES_LOCAL_FOR=`) and please report it |
| `SILICA_HALVES_LDS_ORDER` | 4 programs | Compute programs, by hash, that get waits for the other half of a 64-lane wave where they share group memory. Without them the brightness grid had wrong values at random. No GPU time. Empty: none |
| `SILICA_METALFX_SHARPNESS` | `0.5` (start script) | Sharpens the upscaled picture, `0` to `1`. `0`: as the title asks for |
| `SILICA_VIGNETTE`, `SILICA_DARK_EDGES` | `0` (start script) | The title darkens the picture's corners and edges. `0`: without; `1`: as the title does it |
| `SILICA_HDR` | `1` (start script), `0` where the main display has no HDR, or with HDR off in the launcher app (Advanced > Game) | `1`: the title makes its picture for an HDR display and macOS shows it so. `0`: the ordinary picture (SDR). Tried without Wine on one M5 only. About 0.3 ms of GPU time a frame. `SILICA_HDR_PAPER` (`100` in the start script, else `203`) is the brightness of the title's shown as ordinary white: lower is brighter |
| `SILICA_METAL4_CMD` | `1` with macOS 27 or newer, else `0` | `1`: the Metal 4 command path. It is built to go on with a new queue when macOS ignores the old one after GPU hangs; with Metal 3 the picture then stays away. `0`: Metal 3, as on every Mac before macOS 26. The launcher has a switch for it |
| `SILICA_MTL4_EARLY_GEO` | `0` | Metal 4 path only. `1`: the geometry of a render pass starts while earlier passes still run, unless a barrier is about something its vertex and mesh programs read. About 0.2 ms a frame on an M5. `ab` changes between both every 10 s (`SILICA_MTL4_EARLY_GEO_SECS`) and logs the time a frame took each way |
| `SILICA_MTL4_RT_LANE` | `2` (start script) | Metal 4 path only. `1`: the ray tracing structures are built and updated beside the drawing that follows them, and only the programs that trace rays wait for them. `2`: the passes that prepare them and the title's transforms of distant stand-ins go beside the drawing too, and more of the frame gets past them. `ab` (`0` and `1`) and `ab2` (`1` and `2`) change between two ways every 2 s (`SILICA_MTL4_RT_LANE_MS`) and log the time a frame took each way. On an M5 `1` won 0.31 ms a frame (two drives), `2` another 0.36 ms (one drive) |
| `SILICA_METAL_PRESENT_DETACH` | `1` with Metal 3, `0` with Metal 4 | `1`: the next frame starts while the last one is still being shown and the generated frame is made, both on a queue of their own; about 1 fps more. With the Metal 4 path the picture can stand still for 3 to 4 s now and then (the driver's "Channel error 2"), and more often with this on, so it is off there; `SILICA_MTL4_PRESENT` takes its place |
| `SILICA_MTL4_PRESENT` | `1` | `1`, with the Metal 4 command path: the generated frame and the pictures shown are made on the Metal 4 queue itself, beside the next frame, in place of a Metal 3 queue that both wait for; about 1 fps more (M5) |
| `SILICA_MTL4_PRESENT_QUEUE` | `1` | `1`, with `SILICA_MTL4_PRESENT=1`: the generated frame and the pictures shown get a Metal 4 queue of their own, so the next frame's ray tracing work does not stand behind them. The processor sends them there once the title's picture is copied: neither queue waits for the other on the GPU, where such a wait could hold up both for 4 s. `0`: on the title's queue. Under test |
| `SILICA_METAL_RETINA` | `1` | Draws at the display's own pixels. `0` if you get a black window |
| `SILICA_METAL_PRESENT_FILTER` | `nearest` | `linear` or `metalfx` scaling to the window |
| `SILICA_METAL_FPS_OVERLAY` | on | `0` hides the counter; `SILICA_METAL_HUD_SCALE=1..6` sizes it (`2`: one pixel a point; unset it follows the output height). It shows the frame rate (with an `FG` chip while frame generation makes pictures), the frame time, CPU %, memory footprint and macOS thermal pressure (Nominal, Moderate, Heavy where GPU clocks may throttle, Trapping, Sleeping; transitions are logged as `silica_metal: thermal pressure level N (<name>)`) |
| `SILICA_GPU_BRAKE_HINT` | on | A notice at the top of the picture, for 20 s and once a run, when macOS has slowed the GPU down for a minute because the processor's fast cores are too hot (its power controller reports `FAST_DIE`). On an M5 that cost 8 ms a frame (48.5 against 40.6), and a restart of the Mac ended it: which part gives way was only seen to change with a restart. The log has a line whenever what holds the GPU's clock changes. `0` turns it off, `test` shows the notice right after the start |
| `SILICA_METAL_NO_APP_NAP` | `1` | Keeps macOS App Nap away from the game's process only |
| `SILICA_F16_LEAN` | `1` | Shorter exact f16 roundings in the translator: nearest-even narrowing by an f32 addition, fused `v_fma_f16` through a round-to-odd sum. The same bits, fewer instructions (its own shader cache key). Upstream measured GPU 30.4 -> 27.6 ms a frame on a 24 GB M5 Pro. `0` turns it off |
| `SILICA_WINE_ARM64` | off | `1`: run on native ARM64 macOS Wine 12 + `arm64ec-pc-windows-msvc` instead of Rosetta CrossOver Wine. Requires the ARM64 Wine build, standalone Metal Shader Converter, and ARM64EC SDK ([macos-arm64.md](macos-arm64.md)) |
| `SILICA_ARM64_TRANSLATOR` | `auto` (when `SILICA_WINE_ARM64=1`) | Selects the default ARM64 Wine prefix when `WINEPREFIX` is unset: `crossarch` (`wineprefix-arm64-play-crossarch`), `fex` (`wineprefix-arm64-play`), or `auto` (prefers CrossArchitecture.framework when `libcrossarchitecture.dll` is installed) |

**Textures packed in BCPack.** Many of the title's textures are stored in Microsoft's BCPack format. Silica unpacks them with the format's constant tables, built in (`crates/silica-formats/src/bcpack-tables.bin`). `SILICA_BCPACK_TABLES=<file>` reads another copy of the tables instead (a macOS or `Z:\...` path); you should not need it.

Shader cache: the first start, and the first start after an update that changes the translator, translates every shader again: 10 minutes or more at 1 to 15 fps, with things such as water missing until their shaders are done. Quit when the counter's `Shaders N left` reaches 0 and start again. `SILICA_METAL_CACHE=<folder>` moves the cache; `SILICA_METAL_NO_CACHE=1` bypasses it.

Compiled pipelines are kept in one archive per kind (`pipelines-compute.metallib`, `-render`, `-mesh`, `-mesh2` in the cache folder, `SILICA_METAL_ARCHIVE_SPLIT`, on unless `0`). The single `pipelines.metallib` of before failed its first save at loading in every run (`expecting 'fragment' stage`), and every pipeline added before that save was then gone from it: each start found about 950 of 5,500 pipelines, none of the 1,468 compute ones, and compiled the rest again, among them a screen pass the world's first frame waited 2-9 s for. Split, a start finds about 4,380 (all compute ones); the render kind still fails that first save, so the render pipelines made while loading (about 420) are compiled again each start. `SILICA_METAL_ARCHIVE_PROBE=1` (log only) looks each added pipeline up again at once, notes the first missed descriptors, and names the render pipeline a failed save names. The old `pipelines.metallib` is no longer read.

---

## 7. `settings.ini`

The F10 menu writes `settings.ini` beside the saves. On macOS 27, with the launcher:

```
~/Library/Application Support/Silica/data/<title id>/settings.ini
```

Under the Wine of `./setup.sh`:

```
<Wine prefix>/drive_c/users/crossover/AppData/Local/silica/data/<title id>/settings.ini
```

The default prefix is `target/wineprefix-play` (set `WINEPREFIX` to use another). You can edit the file by hand with the game closed. Example:

```ini
[picture]
resolution = 1920x1080
frame_rate = 30
upscaler = temporal
upscaler_mode = balanced
frame_generation = on
present_filter = metalfx
frame_counter = on

[controls]
trackpad_pressure = driving
pressure_full = 40%
pressure_min = 5%
double_click_brake = on
keyboard_driving = on
mouse_speed = 1x

[untested]
global_illumination_quality = medium
```

A value the option does not take is reported in the log and ignored. Environment variables still win: the log's `settings` line lists what was "fixed by the environment".

---

## 8. When something is wrong

| Symptom | Try |
|---|---|
| Input stops right after an update, or the trackpad does nothing | Build the Metal bridge again (`sh tools/macos/metal-bridge.sh target/metal <mingw compiler>`). A bridge older than the program reads the wrong fields |
| A crash some seconds into the start after an update | The same: rebuild the bridge |
| Skin or other surfaces in one flat colour, `BCPack requests fail` in the log | The BCPack tables did not load: unset `SILICA_BCPACK_TABLES`, or check the file it names (section 6) |
| Very slow first minutes | Shaders are being translated; watch the counter's `Shaders N left` |
| Shadow edges flicker at night | GI quality is low; set it to medium |
| Black window | `SILICA_METAL_RETINA=0` |
| Runs slow down after hours of play | App Nap or the wire limit: see [SLOW-RUNS.md](SLOW-RUNS.md) |
| A pad is not seen | [macos.md](macos.md), game controllers |

More switches, and the problems they solve: [macos.md](macos.md).
