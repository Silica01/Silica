# Shader cost: where the GPU time goes, and what could cut it

State of 11 December 2026. Written to continue the work in another session.

Goal (the user's): less GPU load per frame, so that the freed time can go into image quality at the same
cost. M5 (16 GB), 1080p output, MetalFX balanced (render 1120x624), frame generation on.

## Measurement

Run `bench-logs/play-2026-12-11-1619.log` (copy with the pipeline-to-hash lines:
`target/shader-analysis/profile-2026-12-11-1619.txt`). Started unattended:

```sh
SILICA_KEYS=menu:Enter SILICA_METAL_GPU_TIMES=2 SILICA_METAL_GPU_TIMES_ROWS=80 \
  zsh ~/Desktop/"Silica starten.command"
```

`SILICA_KEYS=menu:Enter` presses Enter at the start screens by what the frames show
(`crates/silica-hle/src/modules/gameinput_menu.rs`), so the game reaches the world with nobody at the
keyboard. `SILICA_METAL_GPU_TIMES=2` gives each program its own encoder and prints, every 5 s, GPU ms
"by pipeline" (a pipeline handle); the "compute pipeline made handle=... shaders=[compute <hash>]" lines
map handles to program hashes. GPU_TIMES=2 itself costs some GPU time (one encoder per program).

Standing at the spawn point, sun on screen, after the scene settled (last 30 s, 436 frames):
GPU 67-74 ms/frame, 14 fps; encoders sum to 49.3 ms/frame.

| Program (compute) | ms/frame | Cumulative | Dispatch |
|---|---|---|---|
| 34fb51b8a0312e82 | 3.43 | 3.4 | 140x156 groups of 8x4 (full render resolution) |
| 922e1d0ee1e19a85 | 1.81 | 5.2 | indirect, 8x16 |
| 8bbcbda6008eaa37 | 1.57 | 6.8 | indirect, 8x4 (only with the sun on screen) |
| 481d8caa494c661c | 1.56 | 8.4 | indirect, 8x4 |
| df3aef23e6df0b24 | 1.44 | 9.8 | indirect, 8x4 |
| c7feccae4e01e454 | 0.60 | 10.4 | indirect, 8x4 |
| 71883e40620a567a | 0.47 | 10.9 | indirect, 8x8 |
| ddff4833d895caf0 | 0.42 | 11.3 | 1x256 groups of 256x1 |
| 811d22a5c9d794db | 0.40 | 11.7 | 256x1 groups of 1x256 |
| be6ce5d849d51127 | 0.38 | 12.1 | indirect, 8x16 |

Top 25 together: 16.5 ms. The rest is a long tail of hundreds of programs. Render passes at render
resolution (1120x624) ~7 ms/frame, shadow cascades (768x3072) ~1.3 ms (run of 11 Dec 05:11).

An earlier run (`bench-logs/play-2026-12-11-0511.log`, also GPU_TIMES=2) has the same 34fb51b8 on top.

## The programs, taken apart (offline)

Translations saved with `SILICA_SHADER_SAVE` (below), disassembled with
`~/GTA6/30fps/notes/tools/dxil-dis` (`DXC_LIB=<D3DMetal's libdxcompiler.dylib>`). In
`target/shader-analysis/`: `<hash>.compute.cdxil` (console container), `.dxil` (Silica's translation),
`.dxil.ll` (its text). Not in git: derived from the title's files (`docs/asset-policy.md`).

All bind through the descriptor heap by index: no names, so what each program is comes from its
operations, not confirmed on screen.

- **34fb51b8** (6,300 lines): full-screen pass, 16 gathers, 14 texture loads, 25 texture stores into
  several targets, 98 branches. Some reconstruction/filter pass. On 10 Dec judged not worth a hand rewrite
  (most of its code emulates console float rules; gain < 1 ms) - see the memory "silica-fast-math-result".
- **922e1d0e** (63,000 lines): large lighting pass: 287 texture samples, 37 shadow compares
  (`sampleCmpLevelZero`), 44 barriers, wave ballots.
- **8bbcbda6, 481d8caa, df3aef23** (~15,000 lines each, nearly identical code): one family of light
  passes with shadow lookups (7 shadow compares, 34-37 samples, 13 stores), indirect, by tile kind.
  Together 4.6 ms. Likely the best single target.

## What is ruled out, and why

- Rewriting every shader by hand: ~6,000 pipelines, no source.
- A 1:1 Metal rewrite to make the same work faster: earlier measurements (mtl4 GPU counters) showed no
  register pressure and no memory stalls; the emulation of console float rules costs ~2 ms in the whole
  game. The GPU really does the console's workload.
- Writing cheaper versions of the lighting passes blind (without running the game): too likely to give
  wrong light or black areas, and other programs read their outputs.

## Half rate: built (11 Dec, afternoon)

`SILICA_HALF_RATE=<hash>[,<hash>...]` (prefixes of the 16-digit hashes work). For each compute program
listed, the translator adds a test at the entry: a thread group whose `x + y + z + frame` is odd ends at
once (`crates/silica-shader/src/emit/lower/mac.rs`, `half_rate`; option `emit::Options::half_rate`;
frame number from the host as user-data word `USER_FRAME_INDEX` = `Other(0x10a)`, filled in
`list/metal.rs` and `draw.rs` from `queue::presented()`). So half the groups run each frame, in a
checkerboard that flips every frame; the skipped groups write nothing, and their pixels keep what the
last frame left there. Works for direct and indirect dispatches alike (no dispatch size changed). Off
unless listed; the shader cache keys on it, so only the listed programs are translated again.

Note: changing the translator's source changes the whole cache key (`silica_shader::SOURCE_HASH`), so the
first run after this change compiled every shader again.

### Half-rate runs (11 Dec, 16:47 and 16:50): failed, do not use

Same launcher, unattended, warm cache, 30 s at the spawn balcony each:

| Run | fps | GPU ms/frame | 34fb51b8 | 8bbcbda6 | 922e1d0e | 776d835d (ms per s of game) |
|---|---|---|---|---|---|---|
| reference `play-2026-12-11-1647.log` | 15.5 | ~63 | 51.3 | 28.3 | 24.7 | 20.3 |
| half rate on all six `play-2026-12-11-1650.log` | 15.2 | ~63 | 49.2 | 22.9 | 16.4 | 21.2 |

(481d8caa and df3aef23 did not run in this scene.)

- **No gain:** half the groups ending at once took off only ~1 ms/frame in all, inside noise.
  34fb51b8 hardly moved (51 -> 49). So these programs' time is not proportional to the groups that do
  work: the cost lies elsewhere (dispatch/encoder overhead, residency, the GPU_TIMES=2 split itself?).
  Untested next step to find out: a run where every group of 34fb51b8 ends at once; if it still costs
  ~3 ms, the cost is not in its code at all.
- **Broken picture:** coloured blocky garbage over the sky and distance, checkerboards in the shadows
  on the deck and on the umbrella (`target/shader-analysis/shots/half-1.png`, `half-2.png`; reference
  `base2-a.png`). So the targets are not kept between frames (transient or reused memory): skipped
  groups show garbage, not last frame's values.
- The switch stays in the code, off by default (no effect without `SILICA_HALF_RATE`).

### Skip-all test of 34fb51b8 (11 Dec, 17:01): its "cost" is not its code

`SILICA_HALF_RATE=34fb51b8a0312e82:none` (mode 2: every group ends at its first instruction), run
`play-2026-12-11-1701.log`, warm cache, same place: **15.0 fps, GPU ~65 ms/frame; 34fb51b8 still
46.4 ms per second of game (~3 ms/frame)** against 51.3 in the reference. A program that does nothing
still shows ~3 ms. And the picture looked right without it (`shots/none-1.png`, water, light and shadow
as in the reference).

Conclusion: in the `SILICA_METAL_GPU_TIMES=2` table, a program's ms are the time of its own encoder,
which includes whatever the GPU waits for at that point (earlier work, barriers, residency), not only
its code. The ranking is therefore not a list of what rewriting a shader would save. 34fb51b8's 3 ms
are spent waiting at its place in the frame. Rewriting the top shaders is not the lever; the next
question is what the GPU waits for there (e.g. Metal System Trace / GPU counters on the encoder
before it, or GPU_TIMES with timestamps per dispatch inside one encoder).

## Options proposed earlier

1. **Half rate** (`SILICA_HALF_RATE=<hash>,...`, a translator option): a program computes every other row
   of its groups per frame, alternating; the other pixels keep last frame's values. Estimated 4-5 ms for
   the top five (computed, not measured). Cost: light and shadows lag a frame in motion (shimmer). Off by
   default, per program. Needs: the translator (`crates/silica-shader`, `emit`) to offset the group id by
   the frame's parity (a root constant), the dispatch halved in y, and the targets not cleared between
   frames - check each program.
2. **Value tweaks** (`SILICA_SHADER_TWEAK=<hash>:cb<n>.<dword>*<factor>`, live through the F10 settings
   menu, `crates/silica-hle/src/settings.rs`): override or scale constant-buffer values or literals of one
   program. Brightness changes cost nothing; GPU savings only from numbers such as shadow sample counts or
   loop counts (the light family takes 7 shadow compares per pixel). Which value is what has to be found
   by trying while playing.
3. Settings first (memory "silica-sun-fps-drop"): `settings.ini` already has volumetrics low and lens
   flares div 3; the sun A/B was never run.

Replacement HLSL (by program hash) already exists as a mechanism: `crates/silica-gpu/src/shader_replace.rs`,
`shaders/replace/README.md`, `SILICA_SHADER_REPLACE=<hash>`.

## Tools added on 11 Dec (uncommitted)

- `SILICA_SHADER_SAVE=<folder>[;<hash>,...]` (`crates/silica-gpu/src/shader_cache.rs`, `save`): writes
  each program's translation and console container as `<hash>.<stage>.dxil` / `.cdxil` (all programs or
  the hashes listed; the folder as a Windows path, e.g. `Z:\...`). The pipelines are made in the start
  screens, so a run to the menu is enough:
  `SILICA_SHADER_SAVE="Z:\path;34fb51b8a0312e82,..." zsh ~/Desktop/"Silica starten.command"`.

## The native Metal host (same day, uncommitted)

The mtl4 fork's arm64 Metal host was ported into `tools/macos/metal-bridge.sh` (bridge ABI 29; Rust:
`crates/silica-gpu/src/metal/mod.rs` status page, `bridge.rs`). Switch: `SILICA_METAL_HOST=1`, off by
default. Result (run `play-2026-12-11-1558.log`): stable, CPU overhead gone (frame time = GPU time +
1-2 ms), but no fps gain because the GPU is the limit (~17 fps, as without it), and more hitches right
after spawning. Worth retrying where the CPU limits (the late slow phases of an hour-long run).

## What the GPU waits for (11 Dec, 17:05-17:40)

Measured unattended (window behind other windows, see the caveat), warm cache, `SILICA_METAL_CPU_TIMES=1`
(GPU busy vs idle between command buffers) and a new `drawable_wait_ms` in the frame summary
(`crates/silica-gpu/src/metal/mod.rs`, from the bridge's `waited_ns`):

| Run | fps | GPU idle | present ms/frame | of it waiting for a drawable |
|---|---|---|---|---|
| normal launcher (FG on) `play-2026-12-11-1735.log` | 17-20 | 26-39 % (~2 gaps > 1 ms a frame) | 13-28 | 12-27 |
| FG off `play-2026-12-11-1730.log` | 18.5-20 | 14-30 % | 23-36 | 23-36 |
| display sync off `play-2026-12-11-1738.log` | 2.4-6 | 75-90 % | 145-385 | all of it |

- `SILICA_METAL_GPU_TIMES=2` itself costs ~16 ms/frame (15 fps with it, 20 without): every per-pipeline
  number above was taken with that overhead in.
- Encoder timelines (`GPU_TIMES=4`, now one every 20 s in `metal-bridge.sh`): ~3/4 of the encoders get no
  timestamp sample on this GPU, so gaps in them are not waits.
- Ruled out: held work behind console memory waits (counted in `metal/queue.rs`, `note_held`: none held).
- **The cause found:** the present runs on the same FIFO submit worker as every other submission
  (`metal/queue.rs` `present` -> `SubmitJob::Present` -> bridge `present` -> `[layer nextDrawable]`).
  While it waits for a drawable, the next frame's command batches queue behind it and do not reach
  the GPU, so the GPU runs dry. CPU and GPU take turns instead of overlapping.
- Caveat: every run had the game window behind the Claude window. macOS hands drawables to an occluded
  window slowly; with display sync off this got extreme (2-6 fps). How long the drawable wait is with
  the window in front (as when playing) is not measured yet.

**Correction (18:50): the GPU does not wait; the fix above was not built.** A run with the window in
front (`play-2026-12-11-1842.log`: same 20 fps, drawable wait 23-36 ms, "idle" ~28 %) and the command
buffer timeline (`SILICA_METAL_TIMELINE=1`, `play` run right after) show:

- The GPU runs ~30 ms behind the CPU: a title command buffer committed at +59.9 ms starts on the GPU at
  +113.6 ms. Work is always queued; the GPU is never starved. The drawable wait in the present is plain
  back-pressure from a GPU-bound frame.
- The two ~4 ms "gaps" per frame between title command buffers are command buffers of our own that
  `SILICA_METAL_CPU_TIMES` does not count as busy: MetalFX temporal upscaling (its own command buffer,
  `K_TEMPORAL_UPSCALE`, after the frame's big 16 ms buffer) and the frame-generation interpolation plus
  the present (`present`, `cb_interp` and `commands`). So the "idle" share is mostly MetalFX.
- Per frame then: title work ~36 ms + MetalFX upscale ~4 ms + frame interpolation and present ~4 ms
  = the ~48 ms frame. The GPU is the limit; to go faster it must do less (render size, settings, or
  dropping frame generation's ~4 ms), not wait less.

Instrumentation left in (all logging only): `drawable_wait_ms` in the frame summary, `metal held work`
lines (`metal/queue.rs`, only when work is held), pipeline limits in the `compute pipeline` line and the
20 s encoder timeline in `metal-bridge.sh`.

## Upscaler mode performance (11 Dec, 18:56)

`SILICA_UPSCALER_MODE=performance` (960x544 rendered, 1920x1080 out), window in front,
`play-2026-12-11-1856.log`: **no black specks** this time (full-size screenshot checked:
`target/shader-analysis/shots/performance-2026-12-11.png`; on 10 Dec they were "everywhere"; what fixed
them since is not known). But it gains little: 20.2-20.5 fps, GPU 46.4-46.9 ms/frame, against balanced
19.5-20.8 fps, GPU 46.9-48.5 ms (`play-2026-12-11-1842.log`, same place, the idle camera differs):
~1.5 ms, within the noise of single runs. Most of the frame does not scale with the render size. The
launcher stays on balanced (sharper picture for the same frame rate).

## Async compute on a second Metal queue: measured, not built (11 Dec, 19:15)

`SILICA_METAL_QUEUE_TIMES=1` (new, off by default) sums the GPU time of the submissions per title queue type and
logs the lists each title queue executes (`metal queue executes`). While it is on, a command buffer carries the work
of one queue type only (chunks are split where the type changes), so the sums are exact.

- With the launcher's `SILICA_SUBRENDER_WORKERS=8` the title's async compute is off: it makes **one** queue (type 0,
  graphics) and all its work is on it (`play-2026-12-11-1906.log`). A second Metal queue has nothing to run.
- With `SILICA_SUBRENDER_WORKERS=5` the title makes four compute queues (`play-2026-12-11-1915.log`): per 5 s,
  graphics 3.1-3.9 s of GPU time, compute 0.42-0.53 s, i.e. **~12 % of the title's GPU time, ~5-6 ms a frame**.
  Same frame rate as with 8 workers (17.5-20.7 fps, GPU 47-54 ms).
- So a second Metal queue could at best hide those ~5-6 ms behind graphics work, if the Apple GPU overlapped them
  fully, which it does only in part: both are mostly ALU work on the same cores. Against that, async compute on costs
  the recording threads (~1 fps, measured for `SILICA_SUBRENDER_WORKERS`). Expected net: 0 to +1 fps.
- Building it means: the four compute queues on a second `MTLCommandQueue`, cross-queue order with `MTLSharedEvent`
  in place of the CPU hold and join of pieces (`hold.rs`, `hold/joined.rs`), and the single global `MTLFence` (one
  queue's order) split per queue. Days of work with a real risk of hangs and corrupt frames. Not built.

## Our own work after the title's frame (11 Dec, 19:24)

`SILICA_METAL_QUEUE_TIMES=1` now also times our own command buffers (`metalfx-temporal`, `fg-interp`, `present`).
Per real frame, launcher defaults, window in front (`play-2026-12-11-1924.log`): title 43-44 ms, MetalFX temporal
0.5 ms, frame interpolation 3.8 ms, present 4.3 ms.

The present's 4.3 ms is not work: with a 1920x1080 drawable instead of 3008x1632 (`SILICA_METAL_DRAWABLE=1920x1080`,
`play-2026-12-11-1926.log`, 2.4x fewer pixels) it stays 4.3 ms and the frame rate is the same (19.2-20.7 fps). A
command buffer's GPU start-to-end includes the time it stands at its fence wait while the title's work ahead of it
still runs, so these figures overstate. This corrects the 18:50 note ("MetalFX ~4 ms + FG ~4 ms"): the work after the
title's frame is small, and neither a smaller drawable nor anything in MetalFX (0.5 ms) is a lever. The frame is the
title's ~44 ms of GPU work; 20-22 real fps needs that cut to ~40-45 ms.

## Render passes and tile memory (11 Dec, 19:36)

`SILICA_METAL_PASS_STATS=1` (new, off by default): per presented frame, the bytes the title's render passes load
and store (estimated from each texture's allocation), clears, passes with no draw, and bytes a pass loads that the
pass right before it stored with no compute or blit encoder between. Launcher defaults, balcony, window in front
(`play-2026-12-11-1934.log`, `-1936.log`):

- ~196 passes a frame; ~45 have no draw, and all of those are clear-only passes (~110 MB stored). None loads and
  stores without drawing.
- Colour: load ~500 MB, store ~600 MB, ~46 clears. Depth/stencil: load ~200 MB, store ~260 MB, ~11 clears.
- Store then load by the next pass with nothing between: 85-105 MB in 12-32 pairs. Folding those (a clear-only pass
  into the next pass's load action, two passes on one target into one) saves at most ~2x that, ~200 MB a frame,
  about 1-1.5 ms at the base M5's memory bandwidth, and only if those passes are bandwidth-bound.
- GPU time split (`SILICA_METAL_GPU_TIMES=1`, same run): compute ~28 ms a frame (~2600 dispatches), render ~15 ms
  (~200 passes, ~1000 draws). The frame is mostly compute work, so tile-memory changes reach a third of it at most.

Conclusion: tile-memory tuning is worth ~1 ms, not the 2-5 ms needed for 20-22 real fps. The larger lever would be the
compute shaders (two thirds of the GPU time): register pressure and FP16 where the console code uses 16-bit maths.

## FP16: `SILICA_F16_HOST=1` measured (11 Dec, 19:56)

Without the switch every f16 result is rounded in integer code (~25 operations, `lower::narrow16`) and `v_fma_f16`
made exact (~55). The ten most expensive programs use almost none of it: of the saved translations only
`71883e40620a567a` has f16 rounding (57 sites, ~12 % of its lines); 34fb, 922e, 8bbc, be6c, c7fe have none.

A/B with the cache built first (`play-2026-12-11-1943.log` built it, `-1956.log` measured, window in front):
18.3-19.3 fps, title GPU 46 ms a frame (4426 ms per 96 frames) against 19.5-20.7 fps and 44 ms
(`play-2026-12-11-1924.log`). No gain (within noise, if anything slower). The switch stays off: it is not exact on
D3DMetal (one f16 step toward zero in ~43 % of inputs, `mac_switches::f16_host`) and buys nothing here.

## From macncheese: built, tested, NOT kept on (11 Dec, evening; uncommitted)

Four GPU-side switches after the macncheese fork (MacBox GDK lineage, GPL-3), in `tools/macos/metal-bridge.sh`
(and `crates/silica-gpu/src/list/metal.rs`, `metal/stream.rs` for the barrier flag). All off unless set; the
desktop launcher sets them:

| Switch | macncheese name | What |
|---|---|---|
| `SILICA_METAL_FAST_IR=1` | `MACBOX_METAL_FAST_IR` | converter without bounds checks (flag 1), sample NaN to zero (32), loop yield; `2` also drops 2, 16, 0x100, coherent views, FP64 emulation. IR cache keys on it |
| `SILICA_METAL_TBDR=1` | `MACBOX_METAL_TBDR_PIPELINE` | render passes update a second fence (`rfence`); the next pass with no title barrier between waits for it only before its fragment stage. Other encoders wait in full; folded back into `fence` at submission / MetalFX boundaries |
| `SILICA_METAL_IMMUTABLE_ARGS=2` | `MACBOX_METAL_SHADER_V1/V2` | buffer 2 (root arguments) immutable in compute (1) and render/mesh (2) pipeline descriptors |
| `SILICA_METAL_FUSE_BARRIERS=1` | `MACBOX_METAL_COMPUTE_V2` | a compute barrier followed only by barriers and then a blit command or the stream's end is left out (the encoder's fence covers it) |
| `SILICA_METAL_TEXTURE_BARRIERS=1` | `MACBOX_METAL_COMPUTE_V3` | a title barrier about plain textures only is recorded with header bit 32 (`Stream::barrier_textures`); in compute the bridge then uses `MTLBarrierScopeTextures` |

Measured standing at the spawn point, warm caches: baseline (`play-2026-12-11-2017.log`) 19.4 fps, frame
51.7 ms, GPU 50.3 ms; all on (`play-2026-12-11-2041.log`, after `pipelines_waiting` reached 0) 20.3 fps,
49.3 ms, GPU 48.0 ms. No GPU errors, and the user saw no picture errors. Not split per switch; one run each.
The first start with FAST_IR / IMMUTABLE_ARGS rebuilds every shader and pipeline (~2,400 pipelines waiting
for minutes): measure only once `pipelines_waiting` is 0.

**Correction (same evening, more runs, auto-spawn, last 30 summaries with GPU > 30 ms):**

| Run | Switches | fps | frame | GPU | upload | exec_sync |
|---|---|---|---|---|---|---|
| 2017 | none | 19.2 | 52.2 | 50.7 | 5.8 | 6.2 |
| 2120 | none (all set to 0) | 18.3 | 54.6 | 53.2 | 6.6 | 4.8 |
| 2041 | 4 on (user spawn) | 19.5 | 51.2 | 49.5 | 5.4 | 6.0 |
| 2054 | 4 on + DISCARD + PASS_STATS | 18.0 | 55.6 | 53.3 | 6.5 | 7.2 |
| 2059 | 4 on + RT_COMPRESS | 8.3 | 120.8 | 60.3 | 19.3 | 24.7 |
| 2108 | 4 on | 7.5 | 133.3 | 53.8 | 18.6 | 19.0 |

The earlier "-2.3 ms" was within run-to-run noise (+-2 ms), and two of four runs with the switches fell to
~8 fps with long CPU waits (upload, exec_sync, submit hitches of 120-280 ms); none without them did. Not
bisected: which switch (TBDR's second fence is the first suspect, as the waits look like GPU idle gaps) is
open. RT_COMPRESS was on in every run (play-main-mac.sh), so it is not the cause. The launcher no longer
sets them. A single A/B run is not enough here: alternate on/off at least twice.

`SILICA_METAL_DISCARD=1` (list/metal.rs, discards -> DontCare load/store) was also built: the title never
calls DiscardResource (0 in a run), so it does nothing. Pass traffic (PASS_STATS, in the world): ~196
passes a frame, 46 of them clear-only (~110 MB), colour ~500 MB loaded / ~610 MB stored, depth ~210 / ~270 MB,
~90 MB stored and loaded by the next pass.

## Render-pass traffic work (11 Dec, late evening; uncommitted)

`SILICA_METAL_CLEAR_STATS=1` (list/metal.rs) logs every 5 s why clears ran as passes of their own. In the
world, per frame: ~12 folded into a pass's load action, ~32 run because a barrier group counted as a barrier
about everything, ~8 because another pass opened, ~5 before a dispatch, ~1 at the list's end.

- `SILICA_METAL_BARRIER_GROUPS=1` (existed, off): barrier groups read for the textures they name. Folded clears
  12 -> 19 a frame, empty passes 46 -> 39, ~45 MB a frame less. Two alternating off/on pairs: GPU 53.0 -> 51.5
  and 53.0 -> 50.5 ms, fps 18.0 -> 18.8 and 17.3 -> 19.0, no GPU errors. Now set by the desktop launcher.
- `SILICA_METAL_RT_NO_PFV=1` (new, after the srt54558 fork): plain targets without PixelFormatView. Two pairs
  (with BARRIER_GROUPS=1): on 50.8 / 49.9 ms, off 49.5 / 49.6 ms GPU: no gain here, no refused views. Off.
- Hardware ray-tracing structure flags (srt54558's PreferFastIntersection) do not apply: the rays path
  (rays.sh) is off without replacement shaders, so no Metal acceleration structures are built.

**FAST_IR alone** (with BARRIER_GROUPS=1): off 49.2 / 51.0 ms GPU (19.2 / 18.8 fps), on 45.7 / 47.4 ms
(21.3 / 19.9 fps), runs 2229-2245, no GPU errors, no slow runs. Set by the desktop launcher. The ~8 fps runs
came with the other three switches; they are tested one at a time next (TBDR the first suspect).
**IMMUTABLE_ARGS=2** (with FAST_IR): on 48.0 / 47.9 / 47.1, off 50.1 / 46.6 ms GPU: noise, off.
**FUSE_BARRIERS=1**: one run only (2320, stopped there by request): 19.8 fps, 49.1 ms GPU, against
46-48 ms for the FAST_IR runs before it: no sign of a gain, off. TEXTURE_BARRIERS and TBDR alone untested.

## Recorder and shader switches of 11/12 Dec (uncommitted), now launcher defaults

`SILICA_METAL_MAX_ANISO=8` (bridge make_sampler), `SILICA_METAL_PASS_MERGE=1` (pass kept open across a
barrier when the next pass has the same targets and loads them all; ~2 a frame), `SILICA_METAL_COMPUTE_COPY=1`
(buffer copies/fills as dispatches in an open serial compute encoder; ~20 a frame), `SILICA_METAL_CLEAR_BATCH=1`
(list/metal.rs `emit_clears`: up to 8 colours + 1 depth a clear pass), `SILICA_HALVES_COALESCE=1` (srt54558's
`bitcode/opt/barriers.rs` ported: 190 modules, 3855 group barriers left out). `SILICA_METAL_DEAD_STORES=1`
never fires in this title (0), off. Counters: the bridge's CPU_TIMES line "merged passes / dead stores /
compute copies", CLEAR_STATS "shared passes".

One free-play run with all of them (2348, 12.5 min): GPU median 47.6 ms (p25 45.8, p75 49.9), 19.6 fps, no GPU
errors, water fine; hitches 11.9/min with worst-frame p90 125 ms, against 9-59/min and p90 145-216 ms in the
user's earlier free-play sessions (12-10 2306, 12-11 0141/0223/1350). No clean A/B at the spawn yet (stopped by
the user); set as defaults on the user's word.

**SILICA_SHADER_CLEAN=1 + SILICA_HALVES_FAST_FIRST=1** (12 Dec, with all launcher defaults, daytime runs):
on 49.8 / 49.8 ms GPU (0033, 0043), off 51.4 / 47.5 ms (0038, 0050); night off run 0022 47.0 ms not counted.
No gain beyond noise, no GPU errors. Left off.

**The clean-up's pass over unseen old values** (`UNDER`, `bitcode/opt/under.rs`, 25 Dec; part of
`SILICA_SHADER_CLEAN=1`, left out again with `SILICA_SHADER_CLEAN_PASSES=31`): a register write kept the old value
for lanes that do not run, also where only running lanes read it. Over the 19,087 programs of the cache that
translate: 2.1 % fewer instructions (compute 3.0 %, pixel 2.1 %, mesh 0.6 %). 33 costly compute programs as Metal's
compiler builds them: 4.6 % smaller, a53a7977 13.9 %, be6ce5d8 7.0 %, 922e1d0e 5.8 %, most others 0-3 %. Same
effects on made-up inputs in every program. A translation takes about a quarter longer. GPU time in the game not
measured yet. Test: `under_scan`. A pass for group barriers with no memory access between them found 30 in 2,388
programs and was dropped.

**SILICA_BACKGROUND_ECORES=1** (new, after vodka 0.6.0): DirectStorage workers and non-urgent pipeline workers
call the bridge's `set_thread_qos` with QOS_CLASS_UTILITY. Spawn A/B (one each, 12 Dec): on 48.8 ms GPU / 19.1
fps, off 49.4 / 18.8; noise. Launcher default on the user's word. `SILICA_METAL_BLIT_MERGE=1` (blit encoders
across barriers between unrelated transfers, copies opening compute before a dispatch) built, smoke run clean
(blit encoders ~37 -> ~28 a frame), no A/B yet, off.

## The GPU's idle gaps (12 Dec, 01:46-02:30)

CPU_TIMES counts ~6.9 ms/frame of idle between the submissions' command buffers. TIMELINE: commits run 20-50 ms
ahead of the GPU, so the CPU is not late; the gaps sit at the present (~2.5 ms before the frame's last command
buffer, ~4.5 ms after the present). QUEUE_TIMES: in them run the present (~4.4 ms/frame), the FG interpolation
(~3.8) and MetalFX temporal (~0.5) command buffers, which the idle count leaves out. FG off: gaps unchanged, +0.5
fps. RETINA=0 (drawable 4x smaller): present still ~4.2 ms, so not pixel work. DISPLAY_SYNC=0: 10-15 fps, worse.
`SILICA_METAL_MAX_DRAWABLES` 4 is not possible (CAMetalLayer allows 2 or 3).

Built, off: `SILICA_METAL_PRESENT_DETACH=1` (drawable passes update `pfence`, the title's plane and overlay copied
first): no change (0220: 18.7 fps). `+ SILICA_METAL_PRESENT_QUEUE=1` (drawable passes on a queue of their own,
shared events between): idle 798 -> 535 ms/5 s, but the graphics command buffers get slower by as much (GPU shared),
fps 19.9 -> 19.4 (0159 vs 0226). The time in the gaps is GPU work or a wait outside our reach; no gain found.

## All compute programs, by cost (12 Dec, run 0245)

`SILICA_METAL_GPU_TIMES=2 SILICA_METAL_GPU_TIMES_ROWS=4000` plus `SILICA_SHADER_SAVE` for all programs
(translations and console containers in `target/shader-analysis/all-2026-12-12/`, 10,050 files; the top 10
disassembled there as `.dxil.ll`). Spawn, day, last 12 windows of 5 s with no pipelines waiting; GPU_TIMES=2
gives each program its own encoder, so 65.7 ms GPU (14.9 fps). Script:
`scratchpad/shprof.py <log> <windows> <rows>`.

Compute 29.4 ms/frame in 503 programs; render 15.2 ms/frame (1120x624 ~10.9 ms, 1920x1080 ~1.2 ms).

| # | Program | ms/frame | What it is (from the DXIL) |
|---|---|---|---|
| 1 | 34fb51b8a0312e82 | 3.26 | full-screen filter, 16 gathers, 25 stores |
| 2 | 922e1d0ee1e19a85 | 1.50 | big lighting pass, 63k lines, 324 samples, 37 shadow compares |
| 3 | 8bbcbda6008eaa37 | 1.04 | tile light pass with shadows (family of 481d8caa/df3aef23) |
| 4 | 776d835da5ffa646 | 0.89 | the same code as 8bbcbda6 (other tile kind) |
| 5 | 71883e40620a567a | 0.43 | 71 barriers, 88 wave ops: a reduction/sort |
| 6 | c7feccae4e01e454 | 0.41 | tile light pass, smaller sibling |
| 7 | ddff4833d895caf0 | 0.39 | separable pass, 256-wide rows, ~7 dispatches/frame |
| 8 | 811d22a5c9d794db | 0.38 | the same in columns |
| 9 | f0c91b4d2578f5bf | 0.35 | half-res pass, 426 branches |
| 10 | 9146291b38ea9ce1 | 0.34 | a strided buffer clear (one store), ~80 dispatches/frame |

Top 10: 9.0 ms. Beyond 25: 16.0 ms, beyond 50: 12.0 ms (~450 programs), beyond 100: 7.5, beyond 200: 3.1.

## VIctory Bogdy v2.1.0 translator changes, ported (12 Dec)

From ByBogdy/victory-bogdy PRs #154 and #157 (framepace), whose translator is of the same family:

- **Vector buffer loads** (`BOGDY_VEC_SBUFFER`): Silica had it already, `wide_loads` (`SILICA_SHADER_OPT=64`, on).
- **`SILICA_LIMIT_EXITS=1`** (PR #157; `lower.rs` `place_limit_exits`): a compute loop whose back edges
  jump back untested tests its iteration limit at an exit branch it has, instead of a way out of the
  program. On Apple: GPU 49 -> 150 ms (runs 0308, 0324; a 1120x624 pass at ~100 ms). Likely the title's
  spin-wait loops (the converter's "forward progress" warnings): a lane the limit stops goes on into the
  next one instead of ending. Off, not to be used.
- **`SILICA_NATIVE_F16=1`** (PR #154; `lower.rs` `half_op`, `half_hsrc`, `max_min_half`, `to_half`,
  `from_half`; `bitcode.rs` `TypeDef::Half`, `Cast::FpTrunc/FpExt`; `shader.rs` `flags::NATIVE_16`, SFI0
  0x40000): `v_add/sub/subrev/mul/fma/fmac/max/min/max3/min3_f16` and `v_pk_add/mul/fma/max/min_f16` as
  native half operations where MODE rounds 16-bit results to nearest even. Spawn (0337): GPU 49.0 -> 46.8
  ms, 19.5 -> 20.6 fps. Free play, day (0344, 3.5 min): GPU median 45.4 (p25 43.1, p75 48.1), 21.5 fps,
  against 47.6 ms / 19.6 fps (2348); no GPU errors, picture fine by eye. **Launcher default.**
