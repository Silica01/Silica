#!/bin/sh
# Builds WinMac for Windows and runs it on macOS under CrossOver Wine with
# Apple's D3DMetal. Arguments go to winmac.exe, for example:
#   tools/macos/winmac.sh config
#   tools/macos/winmac.sh run --execute <path to the game's executable>
# WINE defaults to the Wine that tools/macos/build-crossover-wine.sh builds:
# this checkout's own (target/wine-cx), else the one behind the space-free
# link in ~/Library/Caches/winmac-macos. Every checkout's setup points that
# link at its own target/, so it names whichever ran setup last; only the
# build needs it.
# WINMAC_DIAGNOSTICS=1 builds with the diagnostics feature (debug logs,
# black-frame reports, frame capture and the other debugging switches).
set -e
# Resolve a caller-supplied relative path before entering the checkout.
case "${WINE:-}" in
    ''|/*) ;;
    *) WINE="$PWD/$WINE" ;;
esac
cd "$(dirname "$0")/../.."
ROOT="$PWD"
TARGET=x86_64-pc-windows-gnullvm
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
if [ -z "${WINE:-}" ]; then
    WINE="$ROOT/target/wine-cx/bin/wine"
    [ -x "$WINE" ] || WINE="$HOME/Library/Caches/winmac-macos/target/wine-cx/bin/wine"
fi
[ -x "$WINE" ] || { echo "no Wine at $WINE: run tools/macos/build-crossover-wine.sh first" >&2; exit 1; }
[ -d "$(dirname "$WINE")/../lib/external/D3DMetal.framework" ] || {
    echo "D3DMetal is missing: copy the redist/lib folder of Apple's evaluation environment over $(dirname "$WINE")/../lib" >&2
    exit 1
}
# macOS Game Mode (WINMAC_GAME_MODE, on unless 0): macOS only sees a game in an app bundle whose
# Info.plist says so, and Wine's loader is a bare executable. target/WinMac.app holds a copy of it
# with lib linked beside, so it finds its ntdll.so as before. 14 Dec, 1080p standing: the GPU at its
# maximum performance state 97 % of the time instead of 53-68 %, GPU 39.5/40.2 -> 37.7 ms,
# 24.5/24.0 -> 25.4 fps. Made again when the Wine it copies is newer.
if [ "${WINMAC_GAME_MODE:-1}" != 0 ] && [ "$(basename "$WINE")" = wine ]; then
    app="$ROOT/target/WinMac.app"
    if [ ! -x "$app/Contents/MacOS/wine" ] || [ "$WINE" -nt "$app/Contents/MacOS/wine" ]; then
        rm -rf "$app"
        mkdir -p "$app/Contents/MacOS"
        cp -p "$WINE" "$app/Contents/MacOS/wine"
        ln -s "$(cd "$(dirname "$WINE")/../lib" && pwd -P)" "$app/Contents/lib"
        cat > "$app/Contents/Info.plist" << 'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>wine</string>
    <key>CFBundleIdentifier</key><string>dev.winmac.game</string>
    <key>CFBundleName</key><string>WinMac</string>
    <key>CFBundleDisplayName</key><string>WinMac</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>1.0</string>
    <key>CFBundleVersion</key><string>1.0</string>
    <key>NSPrincipalClass</key><string>WineApplication</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.games</string>
    <key>GCSupportsGameMode</key><true/>
    <key>LSUIElement</key><string>1</string>
</dict>
</plist>
PLIST
        codesign -f -s - "$app" > /dev/null 2>&1 ||
            echo "winmac.sh: could not sign $app; MetalFX temporal upscaling will fall back to spatial" >&2
    fi
    WINE="$app/Contents/MacOS/wine"
fi
# The 64-thread argument clamp is compiled at build time with the DXC that
# D3DMetal ships: CrossOver's own compiler refuses it, and without it the
# one-thread form runs instead. A WINMAC_HELPER_DXC already set wins.
DXC_LIB="$(dirname "$WINE")/../lib/external/D3DMetal.framework/Versions/A/Resources/libdxcompiler.dylib"
if [ -z "${WINMAC_HELPER_DXC:-}" ] && [ -f "$DXC_LIB" ]; then
    # A build product of this checkout, as its target/ holds them.
    helper="$ROOT/target/dxc-d3dmetal"
    mkdir -p "$ROOT/target"
    if [ ! -x "$helper" ] || [ tools/macos/dxc-d3dmetal.sh -nt "$helper" ]; then
        sh tools/macos/dxc-d3dmetal.sh "$helper" || helper=
    fi
    if [ -n "$helper" ]; then
        export DXC_LIB WINMAC_HELPER_DXC="$helper"
    fi
fi
# Wine runs every Windows program as its loader. macOS services that check their caller, such
# as the Neural Engine behind MetalFX temporal upscaling (WINMAC_FIDELITYFX_METALFX), refuse a process without a valid
# code signature, and a source build of Wine has none: an ad hoc one is enough. Checked at every start, since a Wine
# already built is never built again; a loader that cannot be signed only leaves MetalFX on its spatial scaler.
for loader in "$WINE" "$(dirname "$WINE")/../lib/wine/x86_64-unix/wine"; do
    [ -f "$loader" ] || continue
    codesign --verify "$loader" 2> /dev/null || codesign -f -s - "$loader" > /dev/null 2>&1 ||
        echo "winmac.sh: could not sign $loader; MetalFX temporal upscaling will fall back to spatial" >&2
done
if [ "${WINMAC_DIAGNOSTICS:-0}" = 1 ]; then
    cargo build --quiet --release -p winmac --features diagnostics --target "$TARGET"
elif [ "${WINMAC_HEAP_COUNT:-0}" = 1 ]; then
    # mac: the Rust heap by size class and call site in the log every 30 s (a memory census, winmac_gpu::heap_count).
    cargo build --quiet --release -p winmac --features heap-count --target "$TARGET"
elif [ "${WINMAC_MIMALLOC:-1}" = 0 ]; then
    # Wine's Windows heap for Rust's allocations, as before mimalloc (A/B).
    cargo build --quiet --release -p winmac --no-default-features --target "$TARGET"
else
    cargo build --quiet --release -p winmac --target "$TARGET"
fi
# Ask Cargo where it built the executable, including any configured target directory.
metadata=$(cargo metadata --format-version 1 --no-deps)
target_dir=$(printf '%s\n' "$metadata" | /usr/bin/plutil -extract target_directory raw -o - -)
# WINMAC_SET=<name> reads the switches in tools/macos/sets/<name>.txt (one
# NAME=value a line, # comments), as a named set testers can compare runs by.
# A variable already set in the environment wins over the set.
if [ -n "${WINMAC_SET:-}" ]; then
    case "$WINMAC_SET" in
        *[!A-Za-z0-9_-]*) echo "WINMAC_SET names a file in tools/macos/sets: $WINMAC_SET" >&2; exit 1 ;;
    esac
    applied=
    set_file="$ROOT/tools/macos/sets/$WINMAC_SET.txt"
    [ -f "$set_file" ] || { echo "no switch set $WINMAC_SET: the sets are $(ls "$ROOT/tools/macos/sets" | sed 's/\.txt$//' | tr '\n' ' ')" >&2; exit 1; }
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in
            ''|'#'*) continue ;;
        esac
        name=${line%%=*}
        case "$name" in
            WINMAC_*|WINE*) ;;
            *) echo "$set_file: not a WINMAC_ or WINE variable: $line" >&2; exit 1 ;;
        esac
        if ! printenv "$name" > /dev/null; then
            export "$name=${line#*=}"
        fi
        applied="${applied:+$applied }$name=$(printenv "$name")"
    done < "$set_file"
    echo "switch set $WINMAC_SET: $applied" >&2
fi
export WINEPREFIX="${WINEPREFIX:-$ROOT/target/wineprefix-play}"
export WINEDEBUG="${WINEDEBUG:--all}"
export WINEDLLOVERRIDES="mscoree,mshtml=;winedbg.exe=d;d3d12,d3d12core,dxgi=b${WINEDLLOVERRIDES:+;$WINEDLLOVERRIDES}"
# Rosetta tells the game about AVX and AVX2, which it may check for.
export ROSETTA_ADVERTISE_AVX=1
# WINMAC_METAL=1: the native Metal bridge (docs/metal/). Builds the Mac-side
# dylib and injects it into Wine's process; winmac.exe connects to it through
# the file WINMAC_METAL_BOX names.
set --  "$WINE" "$target_dir/$TARGET/release/winmac.exe" "$@"
if [ "${WINMAC_METAL:-0}" = 1 ]; then
    cargo build --quiet --release -p winmac-metal-host --target x86_64-apple-darwin
    export WINMAC_METAL_BOX="$target_dir/metal-box.txt"
    rm -f "$WINMAC_METAL_BOX" "${WINMAC_METAL_BOX%.txt}.claimed"
    set -- /usr/bin/env DYLD_INSERT_LIBRARIES="$target_dir/x86_64-apple-darwin/release/libwinmac_metal_host.dylib" "$@"
fi
exec "$@"
