#!/bin/zsh
# Starts GTA VI under Silica (native Metal backend) with
# the settings chosen on 2026-12-10: 1920x1080 output, upscaler mode
# balanced (1120x624 rendered; the title's FidelityFX path on Series S ignores
# SILICA_RENDER_SCALE, the mode is what sets its render size; performance
# showed black specks), MetalFX frame generation on, and the switch set for
# 16 GB Macs. Double-click in Finder to run.
# Log: bench-logs/play-<date-time>.log in this checkout. The game: SILICA_GAME_EXE, which the launcher sets from the
# folder chosen there; without it ~/Games/GTA6.
# A variable set before starting wins (e.g. SILICA_METALFX_FG=0 turns frame
# generation off).

SILICA="${0:A:h:h:h}"   # this checkout, wherever it is

# Native ARM64 Wine with Apple's CrossArchitecture (19 Dec, branch arm64-wine): Silica's own code runs without
# Rosetta, the game's x86-64 code through CrossArchitecture. Measured warm: frame 43 ms at GPU 41 ms (Rosetta:
# 43.4 at 35.8, 7-8 ms of Rosetta overhead), upload 3.9 -> 0.7 ms, worst stall 58 ms. Its own prefix
# (target/wineprefix-arm64-play-crossarch) and pipeline cache. No extra recording threads there (x86-64 only), so
# texture ultra + hair high + RT shadows together run out of a title pool at start. SILICA_WINE_ARM64=0 is Rosetta.
# 0.3.0: without Wine (tools/macos/nowine.sh, docs/without-wine.md) by default, about as fast as with it.
# SILICA_RUNTIME=wine is the way through Wine, as is the launcher's switch.
ROOT=$SILICA
. "$SILICA/tools/macos/runtime.sh"
[ "$SILICA_RUNTIME" = nowine ] && export SILICA_WINE_ARM64=0
export SILICA_WINE_ARM64=${SILICA_WINE_ARM64:-1}
if [ "$SILICA_WINE_ARM64" = 1 ]; then
    export SILICA_ARM64_TRANSLATOR=${SILICA_ARM64_TRANSLATOR:-crossarch}
    metal_cache_default="$SILICA/target/metal-cache-arm64"
else
    metal_cache_default="$SILICA/target/metal-cache"
fi
if [ "$SILICA_RUNTIME" = nowine ]; then
    . "$SILICA/tools/macos/native-parts.sh"
    metal_cache_default="$SILICA/target/metal-cache-native"
fi

# GPU memory limit 13312 MiB on a 16 GB Mac (lost at every reboot). Other sizes keep what macOS gives: nothing was
# measured there. Asks for the password only when the limit is lower: in a terminal by sudo, from the launcher app by
# macOS's own window. Without it the game starts all the same. SILICA_LANG (en, de, fr) comes from the launcher.
wired_limit=13312
if [ "$(sysctl -n hw.memsize)" = 17179869184 ] && [ "$(sysctl -n iogpu.wired_limit_mb)" -lt $wired_limit ]; then
    case "${SILICA_LANG:-en}" in
        de) why="Silica möchte der GPU bis zum nächsten Neustart mehr Arbeitsspeicher geben ($wired_limit MB). Das Spiel startet auch ohne." ;;
        fr) why="Silica souhaite donner plus de mémoire au GPU jusqu’au prochain redémarrage ($wired_limit Mo). Le jeu démarre aussi sans cela." ;;
        *) why="Silica wants to give the GPU more memory until the next restart ($wired_limit MB). The game also starts without it." ;;
    esac
    if [ -t 0 ]; then
        echo "$why"
        sudo sysctl iogpu.wired_limit_mb=$wired_limit
    else
        osascript -e 'on run a' -e 'do shell script "/usr/sbin/sysctl iogpu.wired_limit_mb=" & item 1 of a with prompt (item 2 of a) with administrator privileges' -e 'end run' $wired_limit "$why"
    fi || echo "GPU memory limit not changed; the game starts anyway."
fi

# What depends on the Mac's memory: tools/macos/sets/16gb.txt on every Mac. 32gb.txt is there to try by hand; taken by
# itself from 32 GB on, the first tester with 32 GB got a frozen picture entering the world (24 Dec, cause not known yet).
export SILICA_SET=${SILICA_SET:-16gb}
export SILICA_OUTPUT=${SILICA_OUTPUT:-1920x1080}
# 20 Dec: FSR 4 (tools/macos/fsr4, model v4.7 in ~/Library/Application Support/Silica/fsr4-native-macos-v4.7, bridge
# target/metal-arm64-fsr4) upscales in MetalFX temporal's place, at quality (1280x720 rendered). Run 0310: 21.0 fps,
# GPU 44.4 ms, 0 errors (MetalFX balanced, 0253: 22.2 fps, 42.9 ms; recounted without loading frames). SILICA_FSR4=0 goes back to MetalFX; a stale or
# missing FSR bridge falls back to MetalFX by itself. SILICA_UPSCALER_MODE=balanced was the mode before.
# 20 Dec, later: FSR 4 off again. Together with the Metal 4 command queue it stood still for 4.0 s about every
# 30 s while driving on this 16 GB Mac (runs 0609, 0626, 1551, 1602; no GPU error, the title's threads all
# waiting); the original project's launcher turns the Metal 4 queue off with FSR 4 for the same stall (#452), and
# players of 0.1.13 report FSR 4 crashes. MetalFX temporal with the Metal 4 queue is the combination kept.
# SILICA_FSR4=1 puts FSR 4 back.
# 21 Dec: FSR 4 on again. The stall comes with MetalFX too (run 2314) and is the Metal 4 "AGX: Channel error"
# (see PRESENT_DETACH below); FSR 4 now runs in line on the Metal 4 queue (the original project 9946df3). Run 2246
# (8.8 min driving): 24.2 fps median, GPU 38.2 ms, 0 errors. SILICA_FSR4=0 goes back to MetalFX.
export SILICA_FSR4=${SILICA_FSR4:-1}
export SILICA_UPSCALER_MODE=${SILICA_UPSCALER_MODE:-quality}
# 21 Dec: frame generation off. With it, present() waits 25-31 ms a frame for its two drawables on the submit
# thread, the title starts its next frame late and the GPU idles 7.7 ms a frame (trace 0014); off: 0.6 ms
# (trace 0028), 22.9 -> 26.3 fps, GPU 41.5 -> 36.4 ms. PRESENT_DEPTH=2 did not help (0034: 22.3 fps).
# bench-logs/idle-trace-2026-12-21-0014/summary.md.
# Since 0.2.0 on: the generated frame is made and shown beside the next one by now (MTL4_PRESENT below), and by programs of
# our own (METALFX_FG_OWN). SILICA_METALFX_FG=0 turns it off.
export SILICA_METALFX_FG=${SILICA_METALFX_FG:-1}
# The pipelines are built before the game starts: some minutes the first time, later only missing ones. 0 turns it off.
export SILICA_PREWARM=${SILICA_PREWARM:-full}
# Float fix-ups the translation can prove unnecessary left out: bit for bit the
# same picture, ~1.5-2 ms GPU a frame less (balcony A/B, 2026-12-10).
export SILICA_FAST_MATH=${SILICA_FAST_MATH:-1}
export SILICA_FAST_FLUSH=${SILICA_FAST_FLUSH:-1}
# Concurrent compute encoders, a barrier where the compute pipeline changes:
# dispatches of one program overlap instead of draining the GPU between them.
# 12 Dec A/B (2035-2053, alternating): GPU 48.5 -> 45.0 ms, 20.2 -> 21.7 fps,
# 0 GPU errors; picture checked by eye in run 2152.
# 13 Dec: `direct` (indirect dispatches overlap too, up to the title's barrier) with the three switches below, as one
# package: two alternating pairs (runs 1607-1628, no GPU_TIMES): GPU 43.0/43.0 -> 42.2/41.7 ms, 21.2/22.0 -> 22.7/22.7 fps,
# 0 GPU errors, picture checked by the user. `pipeline` was the default before.
# 20 Dec: `0` (compute fully concurrent, only the title's own barriers) with upstream's one targeted barrier after the
# exposure histogram clear (SILICA_METAL_BARRIER_AFTER_PIPES below; the white screen `0` gave on 13 Dec was that race).
# At the spawn, runs 0349 (day) and 0354 (evening): 24-25.6 fps, GPU 38-40 ms against 22.3-23.8 fps, 41-43 ms with
# direct (0310, day); hitches 2.2 and 1.3/min against 5.1; picture normal (user). Run 0349 froze once while driving
# right after a new shader was built (no GPU error); 0354 ran 3 min without. Not a clean A/B. =direct goes back.
export SILICA_METAL_SERIAL_COMPUTE=${SILICA_METAL_SERIAL_COMPUTE:-0}
# Indirect light in shadow (rays are skipped on 16 GB, so it comes from the estimate): a floor
# of 1.5 (play-main-mac.sh has 0.1, which left shadowed areas near black). 12 Dec, spawn
# screenshots: 0.1 black, 0.3 dark, 1.0 good, 1.5 chosen by the user.
# The title's screen-probe resolve (34fb51b8, the most expensive compute program, ~2-3 ms) is
# not dispatched: with AMBIENT_LEFT=0 the estimate replaces its light anyway (SKIP_RESOLVE needs
# LEFT=0). Picture checked by the user 12 Dec (run 2351); no clean A/B yet.
export SILICA_AMBIENT_LEFT=${SILICA_AMBIENT_LEFT:-0}
export SILICA_AMBIENT_FLOOR=${SILICA_AMBIENT_FLOOR:-1.5}
# 17 Dec: the title's own lighting as compute (its BVH builder and ray programs translated), as MacBox does, in place
# of the stand-ins above. Run play-2026-12-17-0019 (title default settings, quality 1280x720, FG off): 19.4 fps,
# GPU 50.1 ms, 0 errors, picture like MacBox; the user's low settings were no faster (19.6 fps).
# 17 Dec: off again by default (driving 76-86 ms GPU, ~12 fps); COMPUTE_RAYS=1 turns it on.
# 20 Dec: hardware ray tracing by the title's own ray programs, translated as Metal ray queries (the original project's
# translator, branch arm64-rays, with the BVH geometry clean-up): on by default, lighting checked by the user.
# First run 19 Dec: 19.4 fps, GPU 48 ms (shader cache still filling). RAYS=0 turns it off, COMPUTE_RAYS=1 the compute way.
if [ "${COMPUTE_RAYS:-0}" != 0 ]; then
  export RAYS=${RAYS:-0}
  export SILICA_BVH_BUILDER=${SILICA_BVH_BUILDER:-1}
  export SILICA_STRUCTURE_VIEWS=${SILICA_STRUCTURE_VIEWS:-1}
  export SILICA_BVH_BRANCH=${SILICA_BVH_BRANCH:-3}
  export SILICA_RAY_SKIP=${SILICA_RAY_SKIP-0}
  export SILICA_AMBIENT=${SILICA_AMBIENT-}
  export SILICA_ALPHA_LIGHT=${SILICA_ALPHA_LIGHT-}
  export SILICA_SKIP_RESOLVE=${SILICA_SKIP_RESOLVE:-0}
fi
export RAYS=${RAYS:-1}
# 20 Dec: upstream's RT speed-ups (cb7cbd6, RT part of 1f59afa, rt.rs part of ef7c4f4): slim top-level builds,
# vertex-only refit, size queries and TLAS copies deferred to the end of the build pass (always on in the build),
# structure sizes reused. Run play-2026-12-20-0055: 23.6 fps, GPU 33.6 ms, 0 errors (before: 19.4 fps, 48 ms, cache
# still filling, not a clean A/B). REUSE_SIZES=0 turns the size reuse off; REBUILD_EVERY (staggered rebuilds) stays off.
export SILICA_METAL_RT_REUSE_SIZES=${SILICA_METAL_RT_REUSE_SIZES:-1}
# 20 Dec: five bridge/translator switches from the original project (9a34da5, a1b0142, a6b4795, 313d6f9). Run
# play-2026-12-20-0116: 23.4 fps, GPU 34.6 ms, 0 errors (0055 without: 23.6 fps, 33.6 ms): no gain measured, on by
# the user's choice. SHADOW_26 never matched here (its two blur shaders did not appear); BARRIER_FILTER skipped ~2 %
# of the barrier groups; IR_YIELD=0 is what FAST_IR=1 already does. Each =0 turns it off.
export SILICA_METAL_SINGLE_CLAMP=${SILICA_METAL_SINGLE_CLAMP:-1}
export SILICA_METAL_BARRIER_FILTER=${SILICA_METAL_BARRIER_FILTER:-1}
export SILICA_METAL_IR_YIELD=${SILICA_METAL_IR_YIELD:-0}
export SILICA_METAL_REFLECTION_OPT=${SILICA_METAL_REFLECTION_OPT:-1}
export SILICA_SHADOW_26=${SILICA_SHADOW_26:-1}
# 20 Dec: the Metal 4 command path from the original project (mtl4-*.h, with this fork's adapter and EARLY_COMMIT in it),
# blits coalesced (=2, as upstream's launcher), and stage-scoped barriers from the title's enhanced barriers. Run
# play-2026-12-20-0154: 23.4 fps, GPU 35.3 ms, 0 errors, picture checked by the user (Metal 3, 0116: 23.4 fps,
# 34.6 ms): no gain yet, on by the user's choice. SILICA_METAL4_CMD=0 goes back to Metal 3.
# 24 Dec: off by default. A tester's M5 with 32 GB (macOS 27.0.1) loaded a save into a black picture with it, and into the
# game without it; the ~4 s stalls came with it only.
# 27 Dec: on again on an M5 with macOS 27, where it has been played: 76 runs, 424 minutes in the world, no GPU error. What
# caused the stalls is gone (MTL4_PRESENT_QUEUE below), and that tester's next black picture came with Metal 3. With Metal 3
# a player's M5 hung within three minutes in the world (26 Dec) and stayed without a picture: macOS ignores a queue after
# its second hang, and only the Metal 4 path makes a new one. Since 0.2.0 on every Mac with macOS 27: it has been played on
# an M5 only, and GPU hangs with other Metal 4 paths have been reported from M3 and M4; SILICA_METAL4_CMD=0 or the
# launcher's switch goes back to Metal 3. The launcher decides the same way (metal4Default).
if [ -z "${SILICA_METAL4_CMD:-}" ]; then
    case "$(sw_vers -productVersion)" in
        <27->*) SILICA_METAL4_CMD=1 ;;
        *) SILICA_METAL4_CMD=0 ;;
    esac
fi
export SILICA_METAL4_CMD
export SILICA_MTL4_BLIT_COALESCE=${SILICA_MTL4_BLIT_COALESCE:-2}
export SILICA_METAL_SCOPED_BARRIERS=${SILICA_METAL_SCOPED_BARRIERS:-1}
# 25 Dec: a pass's geometry starts while earlier passes still run, unless the title's barrier is about something its
# programs before the pixels read (early-geo.h, program_uses.rs). 1 on, 0 as before, ab: changes over every 10 s and
# logs the time a frame took each way. By the barriers' stages alone 11 of 110 passes were free, with no gain; by what
# the programs read 45 are, the frame 0.2 ms shorter (+-0.1), the GPU 0.3 ms less busy (M5, standing). Off.
export SILICA_MTL4_EARLY_GEO=${SILICA_MTL4_EARLY_GEO:-0}
# 26 Dec: the ray tracing structures are built beside the drawing that follows them; only the programs that trace wait
# (rt-lane.h). 1 on, 0 in the list's order, ab: changes over every 2 s and logs the time a frame took each way.
# Two drives with ab, 204 comparisons: 0.31 ms a frame won (90 % 0.21 to 0.41), the picture clean.
# 27 Dec: 2 takes the passes that prepare them and the transforms of distant stand-ins along, and more of the frame gets
# past them; ab2 changes between 1 and 2. One drive, 102 comparisons: 0.36 ms more (90 % 0.22 to 0.50). On.
export SILICA_MTL4_RT_LANE=${SILICA_MTL4_RT_LANE:-2}
# 20 Dec: the drawable passes detached from the next frame (PRESENT_DETACH) and on a queue of their own
# (PRESENT_QUEUE), so the next frame no longer waits for the display to give a drawable back. Runs 1648 / 1702
# (1440p render, frame generation on by settings.ini at the time, Metal 3, RT on, same drive): 15.0 -> 17.2 fps, GPU idle 19.1 -> 9.3 ms a frame, the gap after the
# present 7.4 -> 1.0 ms, GPU work unchanged (60.6 ms). Run 1807 (Metal 4, FG, MetalFX scaling): stable.
# 21 Dec: off again. On Metal 4 every ~4 s stall while driving (9 of 9 on 20 Dec, 22:41-23:46) came with the kernel's
# "AGX: Channel error 2", the GPU idle meanwhile (trace bench-logs/stall-trace/stall-2345); Metal 3 had none.
# Run 2359 (Metal 4, FSR 4, FG off, DETACH=0, 1.8 min): 0 stalls, 0 channel errors, 23.6 fps, GPU 40.3 ms.
# 26 Dec: on with Metal 3, off with Metal 4. On Metal 4 it won about 1 fps (the same 3.5 min drive: 42.6 ms a frame where
# four drives without it took 44.4 to 45.6), but the second drive stood still for 3 s with the kernel's "AGX: Channel
# error 2" again. Metal 4 has that stall without it too, but less often: 5 of 61 runs since 24 Dec (404 min), against 9 in
# an hour with it on 20 Dec. The Metal 4 queue then waits for a signal of the Metal 3 queue that does not come, and macOS
# lets it go on after 4 s. Metal 3 alone has no such wait and never had the stall.
if [ "$SILICA_METAL4_CMD" = 0 ]; then
    export SILICA_METAL_PRESENT_DETACH=${SILICA_METAL_PRESENT_DETACH:-1}
else
    export SILICA_METAL_PRESENT_DETACH=${SILICA_METAL_PRESENT_DETACH:-0}
fi
export SILICA_METAL_PRESENT_QUEUE=${SILICA_METAL_PRESENT_QUEUE:-1}
# 26 Dec: with Metal 4, the frame between and the pictures shown made on the Metal 4 queue itself (mtl4-present.h), so
# the next frame starts beside them and the frame's end waits for no second queue. Two drives with it: 42.7 and 42.9 ms a
# frame where five without it took 44.4 to 45.6. 0 = the way before. Does nothing with Metal 3.
export SILICA_MTL4_PRESENT=${SILICA_MTL4_PRESENT:-1}
# And they get a Metal 4 queue of their own, so the next frame's ray tracing work does not stand behind them: the gap at a
# frame's end 5.4 -> 2.3 ms, the frame about 0.5 ms shorter, within the scatter of the drives (26 Dec). 0 = one queue.
# 27 Dec: the processor sends them there once the title's picture is copied; the queue used to wait for the copy on the
# GPU, which held up the title's own work for 4 s in a drive on 26 Dec.
export SILICA_MTL4_PRESENT_QUEUE=${SILICA_MTL4_PRESENT_QUEUE:-1}
# The present thread waits for the display's next drawables in place of the submit thread, which goes on with the next
# frame's work. 29 Dec, one drive by turns (34 pairs, M5, 16 GB): frame 39.1 -> 38.6 ms, its spread 5.6 -> 4.0 ms, the
# GPU's gaps 2.2 -> 1.2 ms a frame. Tried without Wine only, so on only there. 0 turns it off.
[ "$SILICA_RUNTIME" = nowine ] && export SILICA_METAL_PRESENT_LATER=${SILICA_METAL_PRESENT_LATER:-1}
# 27 Dec: the frame between made by Silica's own programs in place of MetalFX's interpolator (fg-own.h). In a test program
# 1.4 ms against 3.2 ms and closer to the true frame; in a drive with both in turn its first version (1.1 ms) took 1.6 to
# 1.9 ms less a frame. Does nothing with Metal 3. 0: MetalFX's.
export SILICA_METALFX_FG_OWN=${SILICA_METALFX_FG_OWN:-1}
# And MetalFX's interpolator (52 MB at 1080p) is not even made while ours works. It used to make the two frames after a cut,
# for which ours has no history yet: those are shown without one in between. 0: made and used for them.
export SILICA_METALFX_FG_ALONE=${SILICA_METALFX_FG_ALONE:-1}
# 2 shows two frames between every two real ones (x3), 1 one (x2). Two need a display with room for them: 120 Hz at this
# frame rate; without it there is one. In a test program as close to the true frames as the single one. One drive with 2
# (210 s, 1080p, FSR 4, M5): 25.9 fps, 78.6 shown, 0 GPU errors; two with 1 the same day had 26.3 and 26.6.
export SILICA_METALFX_FG_FRAMES=${SILICA_METALFX_FG_FRAMES:-1}
# 20 Dec: the rest of the original project's 7973888 default set (its m4max-seriesx switches, 34.4 -> 38.5 fps upstream on a
# 24 GB M5 Pro without frame generation). Its shader translation switches come from play-main-mac.sh already. Not
# taken: METAL_MTL4_COMPILER (upstream's whole pipeline cache; load time only), SYNC_SCRATCH (no gain here, removed),
# SERIAL_COMPUTE=0 (taken later on 20 Dec, see SERIAL_COMPUTE above; BARRIER_AFTER_PIPES is what makes it safe).
# Inline MetalFX on the Metal 4 queue (mtl4-fx.h, scalers only).
export SILICA_MTL4_FX=${SILICA_MTL4_FX:-1}
# Compute pipeline hints (macOS 27).
export SILICA_METAL_FWD_PROGRESS=${SILICA_METAL_FWD_PROGRESS:-2}
export SILICA_METAL_CONTENTION_RELIEF=${SILICA_METAL_CONTENTION_RELIEF:-1}
# 21 Dec: 0, as upstream since 20 Dec (d3541b3): indirect compute dispatches go through the clamp again; run from the
# title's arguments they made far trees and buildings blink for a frame (seen on Apple family 10). GPU cost of 0 not
# measured here. 1 puts the direct dispatches back.
export SILICA_METAL_DIRECT_INDIRECT_COMPUTE=${SILICA_METAL_DIRECT_INDIRECT_COMPUTE:-0}
# 21 Dec, from upstream 0.1.15 (both launcher defaults there): render targets the title released are let go after
# cutscenes and new areas (3b1ecba), and overhead wires are drawn again as solid lines after the upscale (0e60f97).
# 0 turns each off. SILICA_METALFX_TEMPORAL_CLAMP=1 (off, as upstream) is for green or magenta fringes in dark scenes.
export SILICA_METAL_TARGET_EVICT_ANY=${SILICA_METAL_TARGET_EVICT_ANY:-1}
export SILICA_WIRE_OVERLAY=${SILICA_WIRE_OVERLAY:-1}
# 22 Dec, from upstream 8870f92 (its rays.sh default): the world radiance cache's second tier (b58eb3ca6ee46427)
# traces against the empty top level, ~1.2 ms GPU less, no visible change on another M5 Pro. On here as a test.
# Empty (SILICA_RAY_EMPTY_PROGRAMS=) traces it again.
export SILICA_RAY_EMPTY_PROGRAMS=${SILICA_RAY_EMPTY_PROGRAMS-b58eb3ca6ee46427}
# 22 Dec, upstream bdb3993 defaults (CPU side, picture unchanged): BIND_REUSE skips Metal encoder bindings equal to
# the last ones (0642fba), PACKET_WINDOW merges command batches up to 88,000 words while work is queued (faad896).
export SILICA_BIND_REUSE=${SILICA_BIND_REUSE:-1}
export SILICA_PACKET_WINDOW=${SILICA_PACKET_WINDOW:-1}
# From PengVIn (23 Dec): one storage thread at normal priority, and four rewrites of hot title code
# (1 = all, or a list of lock,jobs,stream,prefetch; 0 = none).
export SILICA_DSTORAGE_FRONT=${SILICA_DSTORAGE_FRONT:-1}
# The storage threads ask macOS whether a destination is writable, not Wine (whose answer holds its process-wide memory
# lock; ten threads side by side: 249 -> 3.7 ms for 4,000 checks, 23 Dec). 0: Wine as before; verify: both, compared.
export SILICA_DSTORAGE_FAST_CHECK=${SILICA_DSTORAGE_FAST_CHECK:-1}
export SILICA_TITLE_FIXES=${SILICA_TITLE_FIXES:-1}
# Converter without bounds checks (FAST_IR=1 had them off already); 1 puts them back.
export SILICA_METAL_BOUNDS=${SILICA_METAL_BOUNDS:-0}
export SILICA_METAL_BARRIER_AFTER_PIPES=${SILICA_METAL_BARRIER_AFTER_PIPES-d511f57ab09c0a90}
# CPU, bridge and streaming: texture heap hints, packet reuse, descriptor syncs on the heap workers,
# batched DirectStorage, the title's handle-table freeze guard, XInput polled
# off the title's thread.
export SILICA_METAL_TEX_HEAP_CACHE=${SILICA_METAL_TEX_HEAP_CACHE:-1}
export SILICA_PACKET_REUSE=${SILICA_PACKET_REUSE:-1}
export SILICA_METAL_HEAP_ASSIST=${SILICA_METAL_HEAP_ASSIST:-1}
# The cache of decoded textures is off on a Mac of 16 GB since 27 Dec: it held 250 MB all the time and saved some 2 MB of
# decoding a second. The 32gb set keeps it, with a size of its own; 1 turns it on (SILICA_DSTORAGE_MEMCACHE_MB, 256).
[ "$SILICA_SET" = 32gb ] && export SILICA_DSTORAGE_MEMCACHE=${SILICA_DSTORAGE_MEMCACHE:-1}
export SILICA_DSTORAGE_MEMCACHE=${SILICA_DSTORAGE_MEMCACHE:-0}
export SILICA_DSTORAGE_BATCH=${SILICA_DSTORAGE_BATCH:-1}
export SILICA_HANDLE_FIX=${SILICA_HANDLE_FIX:-1}
export SILICA_XINPUT_ASYNC=${SILICA_XINPUT_ASYNC:-1}
export SILICA_SKIP_RESOLVE=${SILICA_SKIP_RESOLVE:-1}
# 21 wave64 programs with each 32-lane half as its own wave, instead of the walk that runs every lane through all of
# the program around its reads across the halves: not exact where the halves would decide differently. 25 Dec, standing:
# 3.4 -> 2.0 ms a frame. be6ce5d849d51127 and 922e1d0ee1e19a85 stay out (17 Dec: suspected tree-shadow flicker in
# sunlight). 2f03a2df10503cef (CS_DepthProcessingHBO) is out since 29 Dec: one lane writes a 16x16 tile's depth range for
# the whole wave, so with its halves apart a tile with only sky in its upper 8 rows lost its sun (dark blocks at roof edges).
# Out for the same reason, found by reading the code (29 Dec): d3e5b737ea7cc150 (CS_ClusterLightsWorldSpace: each half
# saw only its own half of the lights), 0c028454b58543f0 (CS_ShadowUnifiedClearRaster), 51e19585b4753814
# (CS_MotionBlurDownSampleWithVBD), 2da4beb386509b77 (CS_AlphTransmissionPrefilterMip) and 5c6224a6bc3a4066
# (CS_AlphaTransmissionDepthTileGenerationMip1).
# Empty (SILICA_HALVES_LOCAL_FOR=) turns it off.
export SILICA_HALVES_LOCAL_FOR=${SILICA_HALVES_LOCAL_FOR-0a5d4f9047b3dce4,11eeb27c2d15980d,136986812880cead,17af15c4015cb4b6,191ecaed66eea3b1,2809db6c31de483d,2cc4c197ee29e291,2cfa4a6ad9ef005a,31d703207b51549a,55679a0547649d0b,65de113e23fa4fdd,7168dd781ca7efb9,71883e40620a567a,7b2c3c1db2298f44,804b342cb4b9d1e9,a53a7977fe762268,ab5455fc6abb804f,b7953a05b189dfc1,bad01f53f53248e5,c4183d3cbee28e8e,fdd56d97a806bcca}
# Four wave64 programs that share group memory get the waits a console wave does not need: the brightness grid (fd465200)
# and three that find a tile's smallest and largest value. Without them a 32-lane half read what the other had not yet
# written: 1 to 2 % of the grid's values were wrong, at random (26 Dec, test program). No GPU time. Empty turns it off.
export SILICA_HALVES_LDS_ORDER=${SILICA_HALVES_LDS_ORDER-9809b8d965b04935,a2f1004f8d6d7aad,bdf438d5731d36cc,fd46520032208bed}
# The wind's pressure smoothed 4 times a frame in place of 10 (an even number): 25 Dec, standing: 1.2 -> 0.4 ms a frame.
# The wind is a little less exact. 0 turns it off.
export SILICA_WIND_STEPS=${SILICA_WIND_STEPS-4}
# Heap slots the title changed are made ahead on a thread of ours, not all at
# once before each submit: ~4.8 ms a frame less, +1 fps (A/B, 2026-12-10;
# Silica d85467c, on by default there too). 0 turns it off.
export SILICA_METAL_HSYNC_AHEAD=${SILICA_METAL_HSYNC_AHEAD:-1}
# RAM leak fixed in the code (Silica 16dc5c1, always on, no switch): the view shape table no
# longer grows ~100 MB a minute (was 15 GB after one mission, 18 GB after two; now ~14.4 GB
# after 36 min). SILICA_HEAP_COUNT=1 builds a measuring silica.exe that logs Silica's own
# memory by call site every 30 s (a little slower; 0 = normal build).
export SILICA_HEAP_COUNT=${SILICA_HEAP_COUNT:-0}
# Wine's msync (mach-port events and waits, no wineserver round trip): ~5-20 hitches a
# minute instead of ~95 in a one-hour run (2026-12-11). Also in the 16gb set; 0 turns it off.
export WINEMSYNC=${WINEMSYNC:-1}
# The title's barrier groups read for the textures they name, so a clear waits for its target's
# next pass instead of running as a pass of its own at every barrier: 7 fewer passes a frame,
# GPU -1.5 / -2.5 ms in two alternating off/on pairs (2026-12-11). 0 turns it off.
export SILICA_METAL_BARRIER_GROUPS=${SILICA_METAL_BARRIER_GROUPS:-1}
# Shaders converted without bounds checks, sample NaN fix-up and loop yield (after macncheese):
# GPU 49.2/51.0 -> 45.7/47.4 ms in two alternating off/on pairs, no GPU errors (2026-12-11).
# Changing it rebuilds the shaders once. 0 turns it off.
export SILICA_METAL_FAST_IR=${SILICA_METAL_FAST_IR:-1}
# Render-pass and shader work of 2026-12-11/12 (docs/metal/SHADER_COST.md), all in the run the user
# played at 23:48 (water fine, no GPU errors, felt fewer hitches): anisotropic filtering at most 8x,
# passes on the same targets kept as one, buffer copies inside compute encoders, clears sharing passes.
# Each 0 turns it off.
export SILICA_METAL_MAX_ANISO=${SILICA_METAL_MAX_ANISO:-8}
export SILICA_METAL_PASS_MERGE=${SILICA_METAL_PASS_MERGE:-1}
export SILICA_METAL_COMPUTE_COPY=${SILICA_METAL_COMPUTE_COPY:-1}
export SILICA_METAL_CLEAR_BATCH=${SILICA_METAL_CLEAR_BATCH:-1}
# Background workers (DirectStorage reads, pipeline making) kept on the efficiency cores, so the frame threads
# keep the super cores. 2 (14 Dec): macOS refuses QoS on Wine threads, so the bridge puts them in the Darwin
# background band (disk I/O not throttled). =1 never took effect (and until 14 Dec promoted them instead).
# Driving A/B 14 Dec (=1 vs =2): 20.9 -> 22.3 fps, frame 49.1 -> 45.1 ms, no visible pop-in. 0 turns it off.
# TEST 23 Dec: 0 for one run, to see whether the ~1 s hangs while streaming go; back to 2 afterwards.
export SILICA_BACKGROUND_ECORES=${SILICA_BACKGROUND_ECORES:-0}
# Our own pipeline archive and IR cache on disk (14 Dec): Apple's per-app Metal cache for the Wine loader
# (~2.4 GB) evicts, so every start recompiled ~2000 pipelines for ~30 s. Empty (SILICA_METAL_CACHE=) turns it off.
export SILICA_METAL_CACHE=${SILICA_METAL_CACHE-$metal_cache_default}
# Audio threads promoted; the APU mixer and caller get macOS's time-constraint policy (14 Dec). Without it the sound
# crackled under load. Driving A/B: mixer gaps >10 ms 35 -> 18 per 2.5 s, worst gap 58 -> 28 ms, fps the same.
# 0 turns it off.
export SILICA_AUDIO_PRIORITY=${SILICA_AUDIO_PRIORITY:-1}
# The audio decoding workers (apu-worker, dsp-worker, xma-decoder) on the efficiency cores, so the frame threads keep
# the super cores (after bobaknabe's note that audio took up the performance cores); the mixer stays promoted above.
# 19 Dec, one pair on ARM64 Wine (runs 2132 off / 2137 on, uncapped, FG off, 170 s each): mean 22.8 -> 23.2 fps
# (noise), minimum 18.9 -> 21.9 fps, hitches 9 -> 2, sound clear. Default in the code too. `all` also moves the
# mixer (not measured); 0 turns it off.
# Without Wine 0: beside busy threads the efficiency cores' background band held single sounds up to 0.46 s. 29 Dec, a
# drive each: now 15 ms at most, no gap in the sound, frames no longer.
if [ "$SILICA_RUNTIME" = nowine ]; then export SILICA_AUDIO_ECORES=${SILICA_AUDIO_ECORES:-0}
else export SILICA_AUDIO_ECORES=${SILICA_AUDIO_ECORES:-1}; fi
# Five compute programs of our own in place of their translations, 31 to 57 % faster each beside the translation with the
# same inputs; two of them mend a fault of the translation (shaders/replace/README.md). They are built with the compiler
# that comes with the FSR 4 extra; without it the translations run. Add hashes of your own with commas, or leave it
# empty (SILICA_SHADER_REPLACE=) for none.
export SILICA_SHADER_REPLACE=${SILICA_SHADER_REPLACE-117143a278e9a631,488b12f581b37bfc,577248728544d74b,8cb27ccf2d50c606,fd46520032208bed}
# The console's 16-bit float math as native half operations where it rounds to nearest even (after VIctory Bogdy
# PR #154). 12 Dec: GPU 47.6 -> 45.4 ms, 19.6 -> 21.5 fps in free play, picture checked by eye. 0 turns it off.
export SILICA_NATIVE_F16=${SILICA_NATIVE_F16:-1}
# 0.3.0, picture options that cost next to nothing: the upscaled picture sharpened (0 to 1; the title asks for 0, the pass
# runs either way), and the title's dark corners and dark screen edges left out. SILICA_METALFX_SHARPNESS=0,
# SILICA_VIGNETTE=1 and SILICA_DARK_EDGES=1 go back.
export SILICA_METALFX_SHARPNESS=${SILICA_METALFX_SHARPNESS:-0.5}
export SILICA_VIGNETTE=${SILICA_VIGNETTE:-0}
export SILICA_DARK_EDGES=${SILICA_DARK_EDGES:-0}
# HDR (tools/metal/bridge/hdr-out.h): the title makes its picture for an HDR display and macOS shows it so.
# SILICA_HDR_PAPER: the nits of the title's shown as ordinary white (100; higher is darker); SILICA_HDR_NITS: the
# brightest it is told of (1000). About 0.3 ms of GPU a frame. On by default, but off by itself where the main display
# has no HDR (its bright parts would clip). 0 turns it off.
if [ -z "${SILICA_HDR:-}" ]; then
    hdr_range=$(osascript -l JavaScript -e 'ObjC.import("AppKit"); $.NSScreen.mainScreen.maximumPotentialExtendedDynamicRangeColorComponentValue' 2>/dev/null)
    if [ "$hdr_range" = 1 ]; then SILICA_HDR=0; else SILICA_HDR=1; fi
fi
export SILICA_HDR
export SILICA_HDR_PAPER=${SILICA_HDR_PAPER:-100}
# macOS full screen with the drawable at the game's 1920x1080 output: the window server hands the layer straight to
# the display (its own GPU work 54 -> 1 ms/s) and the present pass no longer scales. 12 Dec, 60 Hz: 22.6 fps,
# GPU 42.8 ms. 0 turns full screen off; SILICA_METAL_DRAWABLE= (empty) brings back the window-sized drawable.
export SILICA_METAL_FULLSCREEN=${SILICA_METAL_FULLSCREEN:-1}
# 20 Dec: the drawable at the display's own 2560x1440 and the game's 1920x1080 scaled to it by MetalFX spatial (as a
# player on an M5 MacBook Pro does), not by the display. Runs 1754 / 1801 (1080p quality, no FG, Metal 4): picture
# sharper by the user's eye, 23.6 -> 22.3 fps, GPU 38.3 -> 39.5 ms. SILICA_METAL_DRAWABLE=1920x1080 and
# SILICA_METAL_PRESENT_FILTER=nearest go back. The F10 menu's "Window scaling" wins over the filter when set.
export SILICA_METAL_DRAWABLE=${SILICA_METAL_DRAWABLE-2560x1440}
export SILICA_METAL_PRESENT_FILTER=${SILICA_METAL_PRESENT_FILTER:-metalfx}
# Part of the 13 Dec package with SERIAL_COMPUTE=direct (see there): render passes overlap the pass before up to its
# fragment stage (TBDR), texture barriers by texture (TEXTURE_BARRIERS), and every mesh/pixel pair linked (outputs the
# pixel shader never reads left out, exact; LINK_MESH_OVER=0 instead of only pairs over 24 KiB). Each 0 (or unset
# LINK_MESH_OVER) goes back. (11 Dec: TBDR with IMMUTABLE_ARGS and FUSE_BARRIERS had given ~8 fps runs; not seen with
# these four.)
export SILICA_METAL_TBDR=${SILICA_METAL_TBDR:-1}
export SILICA_METAL_TEXTURE_BARRIERS=${SILICA_METAL_TEXTURE_BARRIERS:-1}
export SILICA_LINK_MESH_OVER=${SILICA_LINK_MESH_OVER-0}
# From the original project (13 Dec), four switches measured together, one pair standing at the spawn (runs 2039 off,
# 2046 on): 22.8 -> 23.9 fps, GPU 42.0 -> 40.5 ms, 0 GPU errors. One pair only, within noise; not yet tried driving.
# SHADOW_REFRESH=shown: only the typed-view copies a heap slot still shows are read again before each submit
# (3673 -> 1). Flickering or stale textures would be this: `spans` goes back.
export SILICA_METAL_SHADOW_REFRESH=${SILICA_METAL_SHADOW_REFRESH:-shown}
# Buffer view entries kept per recording thread while no wrap moves (~51,000 slots a frame). 0 turns it off.
export SILICA_METAL_BUFFER_CACHE=${SILICA_METAL_BUFFER_CACHE:-1}
# Streamed mip levels kept for the next look: 320 MiB in place of 128 (less texture pop-in, up to 192 MB more memory).
[ "$SILICA_SET" = 32gb ] || export SILICA_KEPT_MIPS_MB=${SILICA_KEPT_MIPS_MB:-160}   # the 32gb set has its own
# 22 Dec: colour targets without pixel-format views, so the M5 compresses them losslessly (picture unchanged). It learns
# which targets the title views in another format: the first run of 5 minutes or more only watches, later ones save.
# On since 0.3.0; how much it gains in the game is not measured. The launcher app has a switch for it; 0 turns it off.
export SILICA_METAL_TEX_COMPRESS=${SILICA_METAL_TEX_COMPRESS:-1}
# Below 32 GB, world detail starts at 0.7 of the title's distance (far things appear later); from 32 GB on it is the
# title's own. "Object detail distance" in the F10 menu changes it on every Mac. SILICA_DRAW_SCALE=<0.2 to 1.5> fixes it
# for one run, and the menu then cannot.
if [ "$(sysctl -n hw.memsize)" -lt 34359738368 ]; then
    export SILICA_DRAW_SCALE_START=${SILICA_DRAW_SCALE_START-0.7}
fi
# A submission that has been encoded for 2 ms is committed up to the next pass or barrier and goes on in a new command
# buffer, so the GPU starts while the rest is encoded (13 Dec Metal System Trace: ~2/3 of the GPU's idle time was
# waiting for the encoding of the big submissions). One off/on pair standing (runs 2123, 2129): 23.3 -> 24.3 fps,
# frame 42.9 -> 41.1 ms, 0 GPU errors; set on the user's word, picture not checked yet. 0 turns it off.
export SILICA_METAL_EARLY_COMMIT=${SILICA_METAL_EARLY_COMMIT:-2}
# The Metal submit thread kept on the performance cores (thread precedence 31; macOS refuses the QoS class for a Wine
# thread). While driving its Metal calls took 2-3x as long as standing; with it they cost as standing does. Driving runs
# 2240 / 2253 (13 Dec, not the same route): encode 2361 -> 647 ms per 5 s, 16.9 -> 19.0 fps. 0 turns it off.
export SILICA_METAL_SUBMIT_QOS=${SILICA_METAL_SUBMIT_QOS:-1}
# Test 13 Dec: the upload thread and the hsync-ahead thread promoted the same way. Driving runs 2313 -> 2320 -> 2327
# (not the same route): upload_wait 11.8 -> 5.8 ms, exec_sync 4.6 -> 3.5 ms, 19.1 -> 20.9 fps. A/B pending. 0 turns off.
export SILICA_METAL_UPLOAD_QOS=${SILICA_METAL_UPLOAD_QOS:-1}
# Four promoted threads of the upload's own for a frame's textures, in place of rayon's plain ones. Run 1840 (23 Dec, 28
# min, by turns): upload wait 2.7 -> 1.35 ms a frame, lower in 159 of 163 pairs; fps the same. 0 turns it off.
export SILICA_METAL_UPLOAD_POOL=${SILICA_METAL_UPLOAD_POOL:-1}
export SILICA_METAL_HSYNC_QOS=${SILICA_METAL_HSYNC_QOS:-1}
# 23 Dec, not measured yet: the same for the completion thread (it tells the title that the GPU is done, about once a frame)
# and for the three workers a large heap sync waits for. 0 turns either off.
export SILICA_METAL_COMPLETION_QOS=${SILICA_METAL_COMPLETION_QOS:-1}
export SILICA_HEAP_SYNC_QOS=${SILICA_HEAP_SYNC_QOS:-1}
# The title's recording threads go before its job workers, which held them back while the GPU waited for their lists. 29
# Dec, three drives by turns (M5, 16 GB): 1.3 to 1.8 ms less a frame, the GPU's gaps about halved. Without Wine only. 0
# turns it off.
export SILICA_LIST_PRIORITY=${SILICA_LIST_PRIORITY:-1}
# Diagnosis 23 Dec: which places hold the memory guards' locks and for how long (29 of 125 hitches in run 1840 waited for
# them). Lines "guard holds" and "metal hitch ... guards=". 0 turns it off.
export SILICA_GUARD_HOLDS=${SILICA_GUARD_HOLDS:-1}
# Less memory while driving (25 Dec, a Mac of 16 GB): about 0.7 GB less in all, by single drives.
# The streaming memory is committed in steps of 2 MB, not 32 (32 is as it was), with one buffer for each larger block:
# half empty steps go back to macOS, about 0.44 GB. A piece stays out of the GPU's memory until the GPU is handed it (LAZY).
# The price: more steps come and go. If driving stutters more than before, SILICA_ARENA_STEP_MB=32 SILICA_ARENA_LAZY=0.
export SILICA_ARENA_STEP_MB=${SILICA_ARENA_STEP_MB:-2}
export SILICA_ARENA_LAZY=${SILICA_ARENA_LAZY:-1}
# A third of the streaming memory in use by the GPU lies in memory and is handed out to nobody. 1: blocks of up to 2 MB are
# placed page by page, in the fullest step they fit in, so that emptier steps go back to macOS (27 Dec, one drive each:
# about 400 MB of holes in place of 490; no faster by it). 0: as before.
export SILICA_ARENA_TAILS=${SILICA_ARENA_TAILS:-1}
# Empty steps kept: 128 MB of them, not 256 (the 32gb set keeps 256). Sections of over 16 MB are Metal buffers of their
# own, the heaps for smaller ones have 64 MB; SILICA_METAL_BUF_HEAP_MB=256 is as it was.
[ "$SILICA_SET" = 32gb ] || export SILICA_ARENA_KEEP=${SILICA_ARENA_KEEP:-128}
# The blocks the streamed textures lie in: 8 MB in place of 16, as a block goes back only when its last texture is gone.
export SILICA_METAL_TEX_HEAP_MB=${SILICA_METAL_TEX_HEAP_MB:-8}
# The title's large commits are wrapped in steps of 4 MB, each wired whole from its first use on. With 32 (as it was until
# 27 Dec) 0.6 to 0.9 GB more was wired while driving on a Mac of 16 GB, much of it memory the title never wrote; the frames
# were no faster with 4 in single drives (25 and 27 Dec), but macOS has that much more room when the city fills it.
export SILICA_METAL_LAZY_STEP_MB=${SILICA_METAL_LAZY_STEP_MB:-4}
# 27 Dec: our tables with a word per descriptor slot, and the shapes of the title's views, stay in memory (about 50 MB).
# When memory ran short macOS packed them and had to unpack them again right after, some eight times in 4 s. 0: as any other.
export SILICA_PIN_TABLES=${SILICA_PIN_TABLES:-1}
# 27 Dec: a write DirectStorage announces takes the write watch's locks only where a block is guarded: in the city 95 % of
# up to 170 a frame land where none is. On and off in turn within a drive: 2.6 ms less waiting a frame, all threads
# together. 0: always. 2: on and off in turn, with a log line for each.
export SILICA_WATCH_QUIET=${SILICA_WATCH_QUIET:-1}
# The title's shared pool for passing images (297 MB) in one block. In pieces of 1 MB that get memory only when something
# uses them (1, the default from 0.1.3 to 0.1.6) it takes about 0.1 GB less, but a range over two pieces has a second
# address on the GPU, and what the GPU writes under one address it does not see under the other: triangle lists of the ray
# tracing came out wrong, and the GPU hung in the first scene of a new story.
export SILICA_METAL_ALIAS_LAZY=${SILICA_METAL_ALIAS_LAZY:-0}
# Kept buffer entries go with their own memory only, not with every move of any; and the write watches of textures no
# longer shown are let go on a thread of their own. 0 turns each off.
export SILICA_METAL_BUFFER_KEEP=${SILICA_METAL_BUFFER_KEEP:-1}
export SILICA_METAL_UNTRACK_ASIDE=${SILICA_METAL_UNTRACK_ASIDE:-1}
# The positions' pool of the ray tracing: up to 512 MB in pieces of 16 MB, resident only while copies are in them. In one
# block of 256 MB it was full while the world loaded, and up to 789 copies were refused, whose reflections go without
# (25 Dec). PIECE_MB=0 with MB=256 is as it was.
export SILICA_METAL_RT_POSITIONS_MB=${SILICA_METAL_RT_POSITIONS_MB:-512}
export SILICA_METAL_RT_POSITIONS_PIECE_MB=${SILICA_METAL_RT_POSITIONS_PIECE_MB:-16}
# Not set: IMMUTABLE_ARGS and FUSE_BARRIERS (11 Dec: noise / no gain).
# From vodka (Silica 2026-12-11, all on in the build, no switch needed here): faster XMA
# decoder, libopus, libdeflate, empty streaming memory kept (SILICA_ARENA_KEEP, 0
# off), title fence waits answered without an event (SILICA_FENCE_WAIT=0 off), thin LTO.
# Crowd and traffic density live in the F10 menu, or e.g. SILICA_TRAFFIC_DENSITY=50%.
# TEMPORARY diagnosis (14 Dec): log every UI movie request and dump the movies, to find where Xbox prompts remain.
export SILICA_PROMPTS_TRACE=${SILICA_PROMPTS_TRACE-$SILICA/target/prompts-trace}
if [ -z "${SILICA_GAME_EXE:-}" ]; then
    SILICA_GAME_EXE="Z:$(print -rn -- "$HOME/Games/GTA6/game_scarlett_master.exe" | tr / '\\')"
fi
export SILICA_GAME_EXE

# Metal leaves several ~400 MB gpuarchiver folders per run in the user cache and never removes them (17 Dec: 787
# folders, 24 GB; 20 Dec: 230 folders, 40 GB in a few hours under the arm64 loader's com.metalsharp.wine). Those older than
# 30 minutes go (never reused); our own pipeline cache is SILICA_METAL_CACHE. SILICA_KEEP_GPUARCHIVER=1 keeps them.
if [ "${SILICA_KEEP_GPUARCHIVER:-0}" != 1 ]; then
  for app in dev.silica.game com.metalsharp.wine; do
    ga="$(getconf DARWIN_USER_CACHE_DIR)$app/com.apple.gpuarchiver"
    [ -d "$ga" ] && find "$ga" -mindepth 1 -maxdepth 1 -type d -name 'gpuarchiver-*' -mmin +30 -exec rm -rf {} + 2>/dev/null
  done
fi

cd "$SILICA" || exit 1
tag="play-$(date +%Y-%m-%d-%H%M)"
if [ "$SILICA_WINE_ARM64" = 1 ]; then host="ARM64 + CrossArchitecture"; else host="Rosetta"; fi
[ "$SILICA_RUNTIME" = nowine ] && { [ "$SILICA_NATIVE_ARCH" = arm64 ] && host="nativ, ohne Wine" || host="ohne Wine, Rosetta"; }
echo "Silica startet ($host, Ausgabe $SILICA_OUTPUT, Upscaler $SILICA_UPSCALER_MODE, Speicherprofil $SILICA_SET, FSR 4 ${SILICA_FSR4}, Frame Generation ${SILICA_METALFX_FG}, Metal 4 ${SILICA_METAL4_CMD}). Log: $SILICA/bench-logs/$tag.log"
# Read by the Silica Launcher app (tools/macos/game-launcher) to offer the run's log.
echo "LOG: $SILICA/bench-logs/$tag.log"
bash tools/macos/play-logged.sh "$tag"
