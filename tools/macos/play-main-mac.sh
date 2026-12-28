#!/bin/sh
# Starts the title with the launcher's default settings (see README.md).
# Usage: tools/macos/play-main-mac.sh <the title's executable> [more silica arguments]
# Any switch you set yourself before running this wins over the defaults below.
[ -n "$1" ] || { echo "usage: $0 <the game's executable>" >&2; exit 2; }
exe="$1"; shift
# A macOS path (/Users/...) becomes the Z: drive path Wine gives the same file.
case "$exe" in /*) exe="Z:$(printf '%s' "$exe" | tr '/' '\\')" ;; esac
# The BCPack tables file (SILICA_BCPACK_TABLES, docs/tuning.md) the same way.
case "${SILICA_BCPACK_TABLES:-}" in /*) SILICA_BCPACK_TABLES="Z:$(printf '%s' "$SILICA_BCPACK_TABLES" | tr '/' '\\')"; export SILICA_BCPACK_TABLES ;; esac
d() { eval "[ -n \"\${$1+x}\" ]" || export "$1=$2"; }
# The title's own lighting on the Mac GPU's ray-tracing hardware (tools/macos/rays.sh): the stand-ins below
# (SILICA_AMBIENT, SILICA_ALPHA_LIGHT, SILICA_RAY_SKIP) left out, global illumination at medium, the upscaler at
# balanced. Native Metal backend only (SILICA_GPU=metal). Read first, so that its settings win over the stand-ins'.
# RAYS=0 turns it off: the stand-ins, GI and the upscaler as settings.ini has them.
# RAYS=1 traces by the title's own ray programs, translated as Metal ray queries (SILICA_RAY_QUERIES): no shader
# files are needed. With tracing replacements in shaders/replace or SILICA_SHADER_REPLACE_DIR, RAYS defaults to 1;
# otherwise to 0, the stand-ins.
rays_default=0
if ls "$(dirname "$0")/../../shaders/replace/"*.compute.views > /dev/null 2>&1 || [ -n "${SILICA_SHADER_REPLACE_DIR:-}" ]; then
  rays_default=1
fi
if [ "${SILICA_GPU:-}" = metal ] && [ "${RAYS:-$rays_default}" != 0 ]; then
  . "$(dirname "$0")/rays.sh"
fi
d SILICA_PATCH_MASKED all;        d SILICA_FAULT_TRACKING 1
d SILICA_HALVES_LOCAL 1;          d SILICA_HALVES_SHARED_LDS 1
d SILICA_HALVES_EXCHANGE 1;       d SILICA_HALVES_WALK 1
d SILICA_GUARD_LOOKUP 1;          d SILICA_AMBIENT estimate
d SILICA_MAPDATA_BUDGET 40;       d SILICA_COPY_ORDER split
d SILICA_BATCH_CLAMPS 1;          d SILICA_UAV_SIZE_LEVEL0 07f451a14b13fecb
d SILICA_TEXTURE_BACK 256x256f41,256x256f16,64x64f16,128x128f36
d SILICA_HEAP_LOCKS 1;            d SILICA_HEAP_SYNC_THREADS 4
d SILICA_ASYNC_SUBMIT 1;          d SILICA_ASYNC_PREWARM 1
d SILICA_ASYNC_HEAP_SYNC 1;       d SILICA_ASYNC_SIGNALS 1
d SILICA_ASYNC_SETTLE_ALL 1;      d SILICA_ALIAS_BUFFERS 1
d SILICA_CENSUS_FAST 1;           d SILICA_CENSUS_BATCH 1
d SILICA_SHADER_OPT 64;           d SILICA_AMBIENT_FLOOR 0.1
d SILICA_PLACED_TWIN 1;           d SILICA_AMBIENT_REFLECT_FLOOR 0.15
d SILICA_SKIP_PIPELINES '';      d SILICA_HALVES_WHOLE_WAVE 1
d SILICA_ALPHA_LIGHT 0;          d SILICA_RAY_SKIP activate,shadow
d SILICA_HALVES_WHOLE_WAVE_LDS 03e3e26783a5799b,fd8393c7f4e0e3da,7168dd781ca7efb9,d2b169b82f67ec5b,edb8e66237fc38e6,049459e0c78e0d50,11276d0c8bbe180a
d SILICA_NULL_PAGE 1
d SILICA_METAL_BC_CASTS 1
d SILICA_NO_DEPTH_WRITE edc1cad8ffb79bc9
d SILICA_DSTORAGE_ORDER 1
d SILICA_AMBIENT_SKY 0.36,0.01,0.4
d SILICA_HEAP_SYNC_FAST 1;       d SILICA_EXPOSURE_REALTIME 1
# Constant buffer views and placed views are named whole in their records, with no table lock (the lock cost about
# 40 ms a frame with six threads creating views: 91.6 -> 45.9 ms on an M5 Pro 24 GB).
d SILICA_VIEW_INLINE all
d SILICA_HALVES_LDS_ROUNDS 1;     d SILICA_PLACED_AT_ONCE keep
d SILICA_INPUT_LATCH 1;           d SILICA_INPUT_REFOCUS 1
# PC keyboard and mouse controls: click the window to capture the mouse for the camera, left / right click are the
# triggers, F8 or Option+Esc gives the cursor back; on a Force Touch trackpad the click's pressure sets throttle and
# brake; W / S are throttle and brake while driving. The settings menu's Controls page (F10) changes them in play.
# SILICA_KEYMAP=legacy, SILICA_TRACKPAD_PRESSURE=0, SILICA_KEYBOARD_DRIVING=0 turn each off.
d SILICA_KEYMAP pc;              d SILICA_TRACKPAD_PRESSURE 1
d SILICA_KEYBOARD_DRIVING 1
d SILICA_INPUT_WATCH 1;           d SILICA_STICK_DEADZONE 0.15
d SILICA_TIME_STEP_MAX 0.25;     d SILICA_DESCRIPTOR_AS_DATA 1
d SILICA_PAD_REARM 1;            d SILICA_PAD_RUMBLE 0
d SILICA_SLOT_STEPS batch;       d SILICA_QUAD_SWAP 1
d SILICA_VETTED_PAGES 1;         d SILICA_WATCH_RUNS 1
# Presses Enter on the first screens (20, 30 and 40 s in). Set SILICA_KEYS= to turn it off.
d SILICA_KEYS 20:Enter,30:Enter,40:Enter
# Series S profile (--console series-s): show the world's plane, with the subtitles drawn over it.
case " $* " in *series-s*) d SILICA_PRESENT_PLANE 0; d SILICA_PRESENT_COMPOSITE 1;; esac
# Faster, lower resolution: SILICA_OUTPUT=1920x1080
# Native Metal (SILICA_GPU=metal). On Macs with 32 GB or less: empty Metal heaps go back once the device holds more
# than 45% of the Mac's memory, and memory is logged every 5 s.
if [ "${SILICA_GPU:-}" = metal ]; then
  # Native ARM64 Wine (SILICA_WINE_ARM64=1): a 20 ms reserve in front of CoreAudio for the title's output stream
  # (coreaudio-underrun-cushion.patch, from the original project 09c0048). The stream holds one period, so one late wake
  # under a busy CPU was heard as a dropout. Measured upstream on a 24 GB M5 Pro only. It adds 20 ms of latency.
  # Rosetta keeps Wine's own behaviour. 0 turns it off.
  if [ "${SILICA_WINE_ARM64:-0}" = 1 ]; then d SILICA_AUDIO_CUSHION_MS 20; fi
  # The title's Sleep without Wine's yield: with every core busy the yield held the mixer's pacing thread back for
  # 10 ms at a time and the sound stuttered (docs/tuning.md). 0 gives Wine's own Sleep back.
  # Native ARM64 Wine (SILICA_WINE_ARM64=1) takes `audio`: the title's audio threads only. With every thread's
  # timed sleep changed (1) the mixer made its 187.5 blocks a second in under half of the 2.5 s windows of an idle
  # run and the sound stuttered; with `audio` or 0 it kept them. Measured on Apple family 10 only (24 GB M5 Pro,
  # 19 Dec 2026, FSR 4, hardware rays, 240 to 300 s idle in the city, mixer below 187 in: 1 58 of 117 and 64 of
  # 100 windows, 0 5 of 93, audio 2 of 93; Rosetta with 1 0 of 114). Rosetta keeps 1.
  if [ "${SILICA_WINE_ARM64:-0}" = 1 ]; then d SILICA_SLEEP_DIRECT audio; fi
  d SILICA_SLEEP_DIRECT 1
  # The title's hair keeps the nearest fragment of a texel with a 64-bit maximum. From M3 on (Apple family 9) Metal has
  # one of its own; before, the threads waited at locks for each other, and a crowd held single GPU jobs for hundreds
  # of milliseconds. M1 and M2 keep the locks. SILICA_ATOMIC_LOCKS=1 puts them back; the first launch after a change
  # translates every shader again.
  case "$(sysctl -n machdep.cpu.brand_string 2>/dev/null)" in
    "Apple M1"|"Apple M1 "*|"Apple M2"|"Apple M2 "*) ;;
    "Apple M"*) d SILICA_ATOMIC_LOCKS rest ;;
  esac
  # Off unless set: SILICA_METAL_NATIVE_SAMPLES=1 leaves compute shaders' biased samples to Apple's converter (the
  # rewrite as gradient samples, SILICA_BIAS_AS_GRADIENTS, is for D3DMetal, and its DerivFineX/Y are wrong where compute
  # threads are not quads and across a cube's faces) and the bridge keeps the converter's sample-NaN-to-zero flag on
  # Apple 10. This is a launcher default rather than a change in crates/silica-gpu/src/shader_cache.rs, whose source is
  # part of the translation cache's key. SILICA_BIAS_AS_GRADIENTS=1 still overrides.
  [ "${SILICA_METAL_NATIVE_SAMPLES:-}" = 1 ] && d SILICA_BIAS_AS_GRADIENTS 0
  # The translator's shorter 16-bit float roundings, the same bits as its default ones (from the original project 63ebb66,
  # a7069b4). Measured upstream on a 24 GB M5 Pro (18 Dec 2026): GPU time 30.4 -> 27.6 ms a frame standing still and
  # 43.9 -> 41.2 ms looking at a crowd, no GPU error. The first launch with it translates every shader again.
  # 0 turns it off.
  d SILICA_F16_LEAN 1
  # From the original project's translator (v0.1.13, taken whole into crates/silica-shader): 16-bit float sums, products
  # and multiply-adds on the GPU's binary16 arithmetic (upstream, M5 Pro: compute-graph programs 3.41 -> 1.69 ms), and
  # the translation switches of its m4max-seriesx set, on by default there on every Apple family since 20 Dec 2026
  # (with its Metal 4 switches, which this bridge does not have: 34.4 -> 38.5 fps on a 24 GB M5 Pro, hardware rays).
  # Fast float maths, the D3D9 legacy multiply without its 0 * anything guard, direct min/max, native 16-bit host
  # ops, wave64 group skips, full DXIL clean-up. Each takes 0 to turn it off; the first launch translates again.
  d SILICA_NATIVE_F16 1;           d SILICA_F16_HOST 1
  d SILICA_METAL_F16_RNE 0;        d SILICA_FAST_MATH 1
  d SILICA_FAST_FLUSH 1;           d SILICA_FAST_MINMAX 1
  d SILICA_FAST_LEGACY_MUL 1;      d SILICA_DXIL_FAST_MATH 1
  d SILICA_HALVES_FAST_FIRST 1;    d SILICA_HALVES_GROUP_SKIP 1
  d SILICA_SHADER_CLEAN 1
  mem=$(sysctl -n hw.memsize 2>/dev/null || echo 0)
  if [ "$mem" -gt 0 ] && [ "$mem" -le 34359738368 ]; then
    d SILICA_METAL_BUDGET_GB "$(awk -v m="$mem" 'BEGIN{printf "%.1f", m/1073741824*0.45}')"
    d SILICA_METAL_MEMLOG 1
    # No mip level is left out. With the two finest levels left out, characters' skin showed coloured noise where the
    # title copies skin parts into textures missing those levels. It fits in memory with SILICA_MIPS_ON_CARD,
    # SILICA_METAL_ALIAS_SHARE and SILICA_PAGER_ARENA (11.6 GiB on the device). 2 puts the old setting back.
    d SILICA_METAL_TEX_MIP_DROP 0
  fi
  # Runs of 128 or more compute dispatches go to a concurrent encoder (lowest 5 s windows from about 10 to 16 fps on a
  # 24 GB M5 Pro; 128 beat 256 by 0.5 fps, 512 was worse). 0 turns it off.
  d SILICA_METAL_CONCURRENT_RUN 128
  # App Nap off for the title's process alone (a process activity in the Metal bridge): runs that App Nap caught fell
  # from 25.7 fps to 18-23 fps. 0 turns it off.
  d SILICA_METAL_NO_APP_NAP 1
  # Typed-view shadows packed into 4 MiB slabs instead of a 64 KiB buffer each: unpacked they grew about 50 MiB a minute
  # until command buffers ran out of memory at ~40 minutes; packed, the buffer heaps stay flat. 0 turns it off.
  d SILICA_METAL_SHADOW_SLABS 1
  # Those shadows are copied again from title memory before each submission, so the title's per-frame typed data does
  # not freeze (vehicles' headlamps flashed every other frame without it). "spans" copies them with one read for each
  # run of shadows lying close together instead of one system call a shadow: in scenes with more than 10,000 shadows
  # the copy a shadow at a time took 65 of an 85 ms frame on the render thread (10-12 fps); with spans the frame stays
  # GPU-bound (47 ms, 20-21 fps on a 24 GB M5 Pro). 1 copies a shadow at a time, 0 turns it off.
  d SILICA_METAL_SHADOW_REFRESH spans
  # Distant trees and buildings no longer pop in and out: the meshlet cull 4fb41636's indirect dispatch read a stale group
  # count when the passes that fill it were in the same command buffer, so the command buffer is committed in front of it
  # (SILICA_DRAIN_BEFORE=<hash prefixes>[:cut], empty turns it off). ":cut" commits without waiting for the GPU (waiting
  # cost three quarters of the frame rate). And the depth pyramid build 2dc60219 reads its 3x3 taps as minimum gathers
  # of 2x2 texels, so an occluder no longer hides objects behind thin gaps (SILICA_CONSERVATIVE_HIZ, 0 turns it off).
  d SILICA_DRAIN_BEFORE 4fb41636:cut
  d SILICA_CONSERVATIVE_HIZ 1
  # New allocations go on a pending list instead of waiting on the residency lock a commit holds, and commits run on a
  # background thread (city: 13.7 / 12.1 -> 15.0 fps mean, lock waits from ~500 ms in 5 s to 0). 0 turns them off.
  d SILICA_METAL_RESIDENCY_QUEUE 1
  d SILICA_METAL_ASYNC_RESIDENCY 1
  # The residency set is not attached to the queue but made resident after each commit. Attached, once the set passes
  # half its wired limit the driver unwires and rewires 8 to 12 GiB at submissions, 100 to 240 ms with the GPU idle
  # (frames over 100 ms from 140 to 18, 21.3 -> 25.2 fps; 0.4 to 1.7 GiB more stays wired). 0 turns it off.
  d SILICA_METAL_RESIDENCY_DETACH 1
  # Title commits of 64 MiB or more are wrapped as 32 MiB steps made resident only once used, so memory the title
  # commits and never writes is not wired (wired memory 15.9 -> 14.3 GiB, far fewer memory-pressure warnings). 0 turns it off.
  d SILICA_METAL_LAZY_RESIDENCY 1
  # Compute dispatches overlap until a direct dispatch changes the pipeline or the title's own barrier, and a single
  # uncounted indirect dispatch runs from the title's arguments with no clamp ahead of it (5 ms less GPU time a frame).
  # 0 turns each off; SILICA_METAL_SERIAL_COMPUTE=1 is the old order (`pipeline` showed wrong exposure, 0 a white screen).
  # With it SILICA_METAL_CONCURRENT_RUN has nothing to do.
  # 20 Dec: `0` (fully concurrent, only the title's barriers) plus one targeted barrier after the exposure histogram
  # clear d511f57ab09c0a90 (the original project's pairing; the 13 Dec white screen under 0 was that race): ~3 ms less GPU
  # time at the spawn, fewer hitches, picture normal. =direct goes back.
  d SILICA_METAL_SERIAL_COMPUTE 0
  d SILICA_METAL_BARRIER_AFTER_PIPES d511f57ab09c0a90
  d SILICA_METAL_DIRECT_INDIRECT_COMPUTE 1
  # Picture fixes: a mesh record of (n, 0, 0) runs as (n, 1, 1), integer targets are cleared as D3D clears them, the
  # depth plane is copied between D32_FLOAT_S8X24 and D32_FLOAT, a refused wrap is tried again, and a pipeline Apple's
  # compiler service dropped is made once more.
  d SILICA_METAL_MESH_N00 1
  d SILICA_METAL_INT_CLEARS 1
  d SILICA_METAL_DEPTH_PLANE_COPY 1
  d SILICA_METAL_WRAP_RETRY 1
  d SILICA_METAL_COMPILE_RETRY 1
  # EXEC of a wave64 program run as two halves is balloted where it is written. The shader cache keys on it: the first
  # sessions with it translate every program again.
  d SILICA_HALVES_EXEC_BALLOT 1
  # Stalls: a use waits 12 to 100 ms for a new pipeline and is then left out for the frame instead of holding it up to
  # half a second; held GPU work is tested every millisecond; AMD-only instructions are rewritten at their first trap;
  # a DirectStorage read that needs no staging starts ahead of one that waits for it.
  d SILICA_LIVE_BUDGET 1
  d SILICA_METAL_HELD_POLL 1
  d SILICA_REWRITE_TRAPS 1
  d SILICA_DSTORAGE_UNSTAGED 1
  # Write faults: a write to a 4 KiB page of a guarded block that no tracker's bytes lie on opens that page alone, and a
  # texture's tracker covers only the levels uploaded (238 -> 96 write faults a frame). A texture that stays coarse or
  # stale would be these: 0 to rule out.
  d SILICA_WATCH_SUBPAGES 1
  d SILICA_METAL_TRACK_LEVELS 1
  # Eight recording threads for the title's render phases instead of five (turns the title's async compute off): about
  # 1 fps more with the camera swinging, far fewer windows under 20 fps.
  d SILICA_SUBRENDER_WORKERS 8
  # A render target the title did not make for unordered access gets no shader write ahead of need, which lets an Apple
  # GPU compress it losslessly. 0 turns it off.
  d SILICA_METAL_RT_COMPRESS 1
  # Apple's MetalFX temporal scaler in place of the title's FidelityFX upscaler. It needs Wine's loader signed, which
  # silica.sh does; unsigned it falls back to MetalFX spatial. 0 gives the title's own upscaler back; spatial and
  # bilinear are the others.
  d SILICA_FIDELITYFX_METALFX temporal
  # MetalFX frame interpolation: a frame made between every two the title presents, from the temporal upscale's depth and
  # motion vectors (macOS 26 or later; needs SILICA_FIDELITYFX_METALFX=temporal). A fast pan shows streaks at the edge of
  # made frames, and the real frame is shown half a frame later. 0 turns it off.
  d SILICA_METALFX_FG 1
  # A wrap that overlaps no other is added without the lock that every heap slot built on a recording thread reads
  # (recording threads stood 7 ms of a 49 ms frame on it; 2 to 4 ms shorter frames at like load). 0 turns it off.
  d SILICA_METAL_WRAP_FAST 1
  # The settings menu over the title (F10, or a pad's View and Menu buttons together), saved as settings.ini beside the
  # saves: MetalFX upscaler, frame generation, window scaling, frame-rate counter and the title's own graphics settings,
  # changed while it runs. With nothing set in the file it changes nothing. 0 turns it off.
  d SILICA_SETTINGS_MENU 1
  # A render target the title gave up at its frame reset is released once nothing has looked it up for 300 frames, no
  # texture of its size stands at its memory and nothing else holds it. Without it targets from before a reset (a
  # settings change that "resets") stay beside the new ones: render-target heaps 1.76 -> 3.1 GiB at each reset. 0 turns it off.
  d SILICA_METAL_TARGET_EVICT 1
  # Frame interpolation gets mended motion vectors (placeholder vectors filled from the nearest-depth neighbour, moving
  # edges widened by a pixel) and the title's own camera (near 0.15, far 10000, 38 degrees) in place of a fixed 0.1,
  # 1000 and 60. "FG motion clean-up" in the settings menu toggles it in play. 0 turns it off. With it comes a fixed
  # exposure of 1.0 for the temporal scaler; SILICA_METALFX_AUTO_EXPOSURE=1 is the old behaviour.
  d SILICA_METALFX_FG_CLEAN 1
  # A block of title memory is guarded and opened under the lock of its 4 MiB stripe instead of one guard lock held across
  # calls into Wine (guard-lock waits 43.4 -> 10.7 ms a frame, 20.6 -> 22.0 fps). It changes every path that protects
  # title memory: a stale texture, a freeze or a crash in a write would be this, 0 to rule out.
  d SILICA_WATCH_STRIPES 1
  # The window is drawn at the display's own pixels (two a point on a Retina display) instead of macOS doubling a
  # drawable of one pixel a point. Black screens with it were reported on one Mac: 0 turns it off.
  d SILICA_METAL_RETINA 1
  # Left off: SILICA_WATCH_TAKE_MANY, SILICA_WATCH_BATCHES, SILICA_METAL_UNMAP_BATCH and SILICA_METAL_PUMP_WRAP_CACHE
  # (no frame rate gained, three times the write faults) and SILICA_WATCH_READ_AHEAD (it opened no block ahead).
  # A copy that names a mip level SILICA_METAL_TEX_MIP_DROP left out goes on with the texture made again whole, where the
  # copy itself was dropped before (skin in coloured noise). 0 turns it off.
  d SILICA_METAL_MIP_COPY_WHOLE 1
  # The title's mip streaming replaced: a streamed texture's levels live on the GPU only, at the levels streamed in
  # (about 1 fps more, device peak 13.5 GiB against 14.7 to 15.0, 1.0 GiB less wired). 0 turns it off.
  d SILICA_MIPS_ON_CARD 1
  # The alias pool's render targets share GPU memory where the title has them share pages (1.0 GiB less at the device's
  # peak, a reset takes 0.3 to 0.4 GiB where it took 1.3). Skin in coloured noise was seen in some runs with it and not
  # explained: 0 turns it off.
  d SILICA_METAL_ALIAS_SHARE 1
  # The title's stream pool (3,977 MiB wired whole as a Series S) is never made; its pager hands out an arena that
  # becomes memory in 32 MiB steps and gives empty steps back (wired 13.2 -> 11.1 GiB, about 1.5 fps more). It needs
  # SILICA_MIPS_ON_CARD=1 and residency asked for again every 250 ms (SILICA_METAL_RESIDENCY_KEEP; without it macOS
  # dropped 3 GiB of the residency set for seconds, the picture black meanwhile). SILICA_PAGER_ARENA=0 turns it off.
  d SILICA_PAGER_ARENA 1
  d SILICA_METAL_RESIDENCY_KEEP 250
  # Texture and sampler view entries kept by view index, so a slot given a view made before skips the view table, the
  # texture lookup and the sampler map (about 1 fps more). 0 turns it off.
  d SILICA_METAL_VIEW_CACHE 1
  # Placed texture views kept by record, their shards swept again only after they grow, and texture pages last seen all
  # zero compared with zeros before they are hashed (level with the baseline, the picture the same). 0 turns each off.
  d SILICA_METAL_PLACED_CACHE 1
  d SILICA_METAL_AMORTIZE_VIEW_PRUNE 1
  d SILICA_METAL_CLEAN_VERIFY 1
  # Left off: SILICA_METAL_VIEWED_SCAN and SILICA_METAL_LATE_ENTRIES (with the view cache together, coloured blocks over
  # skin in one run); SILICA_APU_ASYNC, SILICA_DSP_ASYNC, SILICA_DSP_RAMP, SILICA_AUDIO_PRIORITY and
  # SILICA_PROCESS_PRIORITY (together 1 to 2 fps slower).
  # Left off: SILICA_BCPACK_FAST (under Rosetta 1.2 to 1.3 times faster for 256 KiB of output or more, 8 to 10 % slower
  # for smaller BC7 and BC6H textures).
fi
# Slow state (docs/SLOW-RUNS.md "Optional: the wire limit"): raising the limit needs root, so only a hint,
# and only on Macs with 48 GB or more (the only size measured).
[ "$(sysctl -n hw.memsize 2>/dev/null || echo 0)" -lt 51539607552 ] ||
  [ "$(sysctl -n vm.global_user_wire_limit 2>/dev/null || echo 0)" -ge 68719476736 ] ||
  echo "play-main-mac.sh: runs may slow down partway; see docs/SLOW-RUNS.md \"Optional: the wire limit\" (needs sudo)" >&2
# Without Wine: tools/macos/nowine.sh in its place.
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tools/macos/runtime.sh"
[ "$SILICA_RUNTIME" = nowine ] && exec "$ROOT/tools/macos/nowine.sh" "$exe" "$@"
exec "$(dirname "$0")/silica.sh" run --execute "$exe" "$@"
