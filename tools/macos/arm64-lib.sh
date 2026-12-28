#!/bin/sh
# Builds the ARM64 library (arm64/run) and puts it beside a copy of the signed loader, which opens it as its ntdll.so:
# target/arm64-test/lib, printed. For the tests arm64-test.sh and arm64-window-test.sh.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
. "$ROOT/tools/macos/native-parts.sh"
LIB=${NATIVE_LIB:?no signed loader or no CrossArchitecture.framework (tools/macos/native-parts.sh)}
OUT=$ROOT/target/arm64-test
mkdir -p "$OUT/lib"
# The slow cores alone while the game runs: somebody may be measuring it.
if pgrep -q wineserver || pgrep -q silica-mac; then low='taskpolicy -b'; else low=; fi
# Of a copy, in which each function for the title's code has its adapter.
COPY=$(zsh "$ROOT/tools/macos/native-src.sh" arm64-title)
# shellcheck disable=SC2086
# mimalloc gives freed pages back through arm64/run/src/heap.rs.
(cd "$COPY/arm64" && CFLAGS_aarch64_apple_darwin="-Dmadvise=silica_madvise" CARGO_TARGET_DIR="$ROOT/target/arm64-title-build" $low cargo build --offline --release --target aarch64-apple-darwin -p silica-arm64-run)

[ -d "$OUT/lib/wine.app" ] || ditto "$LIB/wine/aarch64-unix/wine.app" "$OUT/lib/wine.app"
# The Dock shows the name of the folder a program was started from, and the loader finds its library by its own folder's
# name, which has to stay wine.app: started through this link it is Silica (nowine.sh).
ln -sfn wine.app "$OUT/lib/Silica.app"
# A new file each time: macOS keeps the signature it has seen for a file it has mapped.
rm -f "$OUT/lib/ntdll.so"
cp "$ROOT/target/arm64-title-build/aarch64-apple-darwin/release/libsilica_arm64_run.dylib" "$OUT/lib/ntdll.so"
codesign -f -s - "$OUT/lib/ntdll.so" 2> /dev/null
echo "$OUT/lib"
