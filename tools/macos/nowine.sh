#!/bin/bash
# Silica-Nowine: builds the native macOS launcher (apps/silica-mac) and starts the title with it, without Wine
# (docs/without-wine.md). What tools/macos/silica.sh is for Wine; the same scripts lead here with SILICA_RUNTIME=nowine:
#   SILICA_RUNTIME=nowine tools/macos/start-game.zsh                 (Silica.app: Advanced, Runtime)
#   SILICA_RUNTIME=nowine tools/macos/repro-native.sh <the game's executable>
# Direct: tools/macos/nowine.sh <the game's executable> [silica-mac run's arguments]
# Rosetta runs it, as the title's code is x86-64. Saves and settings are its own, not the Wine prefix's:
# ~/Library/Application Support/Silica/data (saves.sh), or SILICA_DATA_DIR. SILICA_NOWINE_CHECK=1 only maps, patches and binds
# the title and says what came of it.
# SILICA_NATIVE_ARCH=arm64: as an ARM64 program without Rosetta (docs/without-wine.md), in the signed loader and with the
# CrossArchitecture.framework of a Wine for ARM64 on this Mac (WINE_ARM64_LIB). The caches are the same.
set -eu
# --build in place of the game only builds what is missing (tools/macos/setup-native.sh).
[ -n "${1:-}" ] || { echo "usage: $0 <the game's executable> [silica-mac run's arguments] | --build" >&2; exit 2; }
exe="$1"; shift
# A Z:\ path, as the launcher and the Wine scripts name the game, is the Mac's own path here.
mac_path() { case "$1" in [Zz]:*) printf '%s' "${1:2}" | tr '\\' '/' ;; *) printf '%s' "$1" ;; esac; }
exe="$(mac_path "$exe")"
[ "$exe" = --build ] || [ -f "$exe" ] || { echo "nowine: no game at $exe" >&2; exit 1; }
for name in SILICA_CACHE_DIR SILICA_BCPACK_TABLES; do
    [ -z "${!name:-}" ] || export "$name=$(mac_path "${!name}")"
done
cd "$(dirname "$0")/../.."
ROOT="$PWD"
[ "$exe" = --build ] || . "$ROOT/tools/macos/saves.sh"
export SILICA_CACHE_DIR="${SILICA_CACHE_DIR:-$HOME/Library/Caches/Silica/native}"
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
. "$ROOT/tools/macos/switch-set.sh"
. "$ROOT/tools/macos/native-parts.sh"
[ -n "$NATIVE_LIB" ] || echo "nowine: no signed loader or no CrossArchitecture.framework here; tools/macos/setup-native.sh gets both" >&2

# The ARM64 bridge is the one an ARM64 Wine loads; BRIDGE_DIR names the one with FSR 4 (repro-native.sh).
case "$SILICA_NATIVE_ARCH" in
    x86_64) bridge="$ROOT/target/metal-nowine" ;;
    arm64) bridge="$ROOT/target/${BRIDGE_DIR:-metal-arm64}" ;;
    *) echo "nowine: SILICA_NATIVE_ARCH is x86_64 or arm64, not $SILICA_NATIVE_ARCH" >&2; exit 2 ;;
esac
# The Metal bridge as a library, loaded directly. Its Windows half is not used, but its script makes both.
so="$bridge/${SILICA_NATIVE_ARCH/arm64/aarch64}-unix/silica_metal.so"
if [ ! -f "$so" ] || [ -n "$(find tools/macos/metal-bridge.sh tools/metal/bridge -newer "$so" -type f 2>/dev/null | head -n 1)" ]; then
    cc="${SILICA_METAL_CC:-}"
    if [ "$SILICA_NATIVE_ARCH" = arm64 ]; then set -- "${SILICA_LLVM_MINGW:-$ROOT/target/llvm-mingw}/bin/arm64ec-w64-mingw32-clang" -- "$@"
    else set -- "$ROOT/target/llvm-mingw/bin/x86_64-w64-mingw32-clang" /opt/homebrew/bin/x86_64-w64-mingw32-gcc -- "$@"; fi
    while [ "$1" != -- ]; do cand="$1"; shift
        [ -n "$cc" ] || { [ -x "$cand" ] && cc="$cand"; } || true
    done; shift
    [ -n "$cc" ] || { echo "nowine: no ${SILICA_NATIVE_ARCH/arm64/arm64ec}-w64-mingw32 compiler for the Metal bridge (brew install mingw-w64)" >&2; exit 1; }
    echo "nowine: building the Metal bridge" >&2
    [ -s "$bridge/fsr4-root" ] && export SILICA_BUILD_FSR4=1
    SILICA_BRIDGE_ARCH="$SILICA_NATIVE_ARCH" sh tools/macos/metal-bridge.sh "$bridge" "$cc" >&2
fi

echo "nowine: building silica-mac (the first time takes a few minutes)" >&2
# The builds below take no packages from the net; the ones a new version brought are fetched here.
for dir in "$ROOT" "$ROOT/arm64"; do
    (cd "$dir" && { cargo metadata --offline --locked --format-version 1 --filter-platform aarch64-apple-darwin > /dev/null 2>&1 ||
        cargo fetch --locked --target aarch64-apple-darwin >&2; })
done
# The replacement shaders the Wine build uses, compiled by the DXC of FSR 4's folder, else by the one of Apple's toolkit.
if [ -z "${SILICA_HELPER_DXC:-}" ] && [ ! -s "$ROOT/target/metal-arm64-fsr4/fsr4-root" ] &&
    [ -f "$ROOT/target/native-parts/lib/external/libdxcompiler.dylib" ]; then
    export DXC_LIB="$ROOT/target/native-parts/lib/external/libdxcompiler.dylib" SILICA_HELPER_DXC="$ROOT/target/dxc-native"
    [ -x "$SILICA_HELPER_DXC" ] && [ ! tools/macos/dxc-d3dmetal.sh -nt "$SILICA_HELPER_DXC" ] ||
        SILICA_DXC_ARCH=arm64 sh tools/macos/dxc-d3dmetal.sh "$SILICA_HELPER_DXC"
fi
cargo run --quiet --offline --locked -p xtask -- replacements > /dev/null ||
    echo "nowine: the replacement shaders were not compiled; the title's own run in their place" >&2
if [ "$SILICA_NATIVE_ARCH" = arm64 ]; then
    [ -n "$NATIVE_LIB" ] || { echo "nowine: no signed loader or no CrossArchitecture.framework (tools/macos/native-parts.sh); SILICA_NATIVE_ARCH=x86_64 runs through Rosetta" >&2; exit 1; }
    lib="$(sh tools/macos/arm64-lib.sh)"
    framework="$NATIVE_LIB/external/CrossArchitecture.framework/Versions/A/CrossArchitecture"
    bin=("$lib/Silica.app/Contents/MacOS/wine" "$framework")
else
src="$(zsh tools/macos/native-src.sh)"
export CARGO_TARGET_DIR="$ROOT/target/nowine"
(cd "$src" && cargo build --quiet --release -p silica-mac --target x86_64-apple-darwin)
bin=("$CARGO_TARGET_DIR/x86_64-apple-darwin/release/silica-mac")
unset CARGO_TARGET_DIR
# The linker leaves an x86_64 program unsigned. Without a valid signature macOS refuses MetalFX's temporal scaler (the
# bridge's mfx_temporal_allowed), and the spatial one in its place gives a grainy, shimmering picture.
codesign -v "${bin[0]}" 2>/dev/null || codesign -f -s - "${bin[0]}" 2>/dev/null ||
    echo "nowine: silica-mac could not be signed; the picture will shimmer (no temporal upscaling)" >&2
fi

if [ -z "${SILICA_MSC_LIB:-}" ]; then
    for cand in /usr/local/lib/libmetalirconverter.dylib "$ROOT/target/native-parts/lib/external/libmetalirconverter.dylib" \
        "$ROOT/target/wine-cx/lib/external/D3DMetal.framework/Versions/A/Resources/libmetalirconverter.dylib"; do
        [ -f "$cand" ] && file "$cand" | grep -q "$SILICA_NATIVE_ARCH" && { export SILICA_MSC_LIB="$cand"; break; }
    done
    [ -n "${SILICA_MSC_LIB:-}" ] || { echo "nowine: no $SILICA_NATIVE_ARCH libmetalirconverter.dylib (Apple's Metal shader converter); set SILICA_MSC_LIB" >&2; exit 1; }
fi
# silica-mac lies one folder deeper, so it does not find the replacement shaders itself.
[ -n "${SILICA_SHADER_REPLACE_DIR:-}" ] || [ ! -d "$ROOT/target/shader-replace" ] ||
    export SILICA_SHADER_REPLACE_DIR="$ROOT/target/shader-replace"
# Rosetta tells the game about AVX and AVX2, which it checks for.
export ROSETTA_ADVERTISE_AVX=1 NO_COLOR=1
[ "$exe" = --build ] && { echo "nowine: built" >&2; exit 0; }
[ "${SILICA_NOWINE_CHECK:-0}" = 1 ] && exec "${bin[@]}" map "$exe"
# SILICA_PREWARM=full: before the game, every shader of its pack is translated and every pipeline made, with this run's
# switches (part of the cache's keys); a second time only what is missing. =pipelines does only that. As silica.sh.
case "${SILICA_PREWARM:-0}" in
    full|pipelines)
        pack="$(dirname "$exe")/shaders.rpf"
        prebuild_log="$ROOT/target/prebuild-$(date +%Y%m%d-%H%M).log"
        echo "Metal pipeline pre-build ($pack), log: $prebuild_log" >&2
        # The launcher follows the pre-build through this name (tools/macos/game-launcher).
        ln -sf "$prebuild_log" "$ROOT/target/prebuild-current.log"
        "${bin[@]}" prebuild "$pack" --bridge "$bridge" --jobs "${SILICA_PREWARM_JOBS:-$(sysctl -n hw.ncpu 2>/dev/null || echo 8)}" 2>&1 |
            tee "$prebuild_log" | grep --line-buffered -aE '^(containers|pipelines|cache) |skipped|[Ee]rror' >&2 || true
        echo "SILICA_END" >> "$prebuild_log"
        [ "$SILICA_PREWARM" = full ] || exit 0
        ;;
esac
exec "${bin[@]}" run "$exe" --bridge "$bridge" "$@"
