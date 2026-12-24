#!/bin/bash
# Plays as tools/macos/repro-native.sh does, with the run's log kept as <tag>.log in the checkout's git-ignored
# bench-logs folder, and every frame longer than 100 ms noted in it (SILICA_METAL_HITCH_MS), so a run that stutters
# can be read afterwards. One difference from repro-native.sh: the output is 1920x1080 (the title renders 1280x720 on a
# Series S and MetalFX scales it up; the window is fitted to the screen) where repro-native.sh's is 1280x720 (853x480
# rendered). The GPU is busy 9 ms more of a frame for it. For a run to compare with repro-native.sh's figures:
#   SILICA_GAME_EXE='Z:\path\to\title.exe' tools/macos/play-logged.sh <tag> SILICA_OUTPUT=1280x720
#   SILICA_GAME_EXE='Z:\path\to\title.exe' tools/macos/play-logged.sh <tag> [SILICA_X=value ...]
# SILICA_GAME_EXE is the full path of the title's executable (a Z:\ path or a macOS path); it may also be given as
# a SILICA_GAME_EXE=... argument. Quit the title to end the log.
set -u
tag="${1:?a name for the log, e.g. city1}"; shift
for kv in "$@"; do export "$kv"; done
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
exe="${SILICA_GAME_EXE:-}"
[ -n "$exe" ] || { echo "usage: SILICA_GAME_EXE=<full path of the title's executable> $0 <tag> [SILICA_X=value ...]" >&2; exit 2; }
: "${SILICA_METAL_HITCH_MS:=100}"; export SILICA_METAL_HITCH_MS
: "${SILICA_OUTPUT:=1920x1080}"; export SILICA_OUTPUT
mkdir -p "$REPO/bench-logs"
echo "log: $REPO/bench-logs/$tag.log"
# Rays (the title's own lighting, tools/macos/rays.sh) are on by default; RAYS=0 turns them off, RAYS=1 goes through
# tools/macos/play-rays.sh (the same).
launcher="$REPO/tools/macos/repro-native.sh"
[ "${RAYS:-}" = 1 ] && launcher="$REPO/tools/macos/play-rays.sh"
# A native sample of the title whenever it stands still for 0.5 s (SILICA_STALL_SAMPLES=12: at most 12; unset: none). It ends with this
# process, which the launcher takes over (exec keeps the pid).
: > "$REPO/bench-logs/$tag.log"
"$REPO/tools/macos/stall-sample.sh" "$REPO/bench-logs/$tag.log" $$ < /dev/null > /dev/null 2>&1 &
exec "$launcher" "$exe" > "$REPO/bench-logs/$tag.log" 2>&1
