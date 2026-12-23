#!/bin/sh
# Builds Silica for Windows and runs it on macOS under CrossOver Wine with
# Apple's D3DMetal. Arguments go to silica.exe, for example:
#   tools/macos/silica.sh config
#   tools/macos/silica.sh run --execute <path to the game's executable>
# WINE defaults to the Wine that tools/macos/build-crossover-wine.sh builds:
# this checkout's own (target/wine-cx), else the one behind the space-free
# link in ~/Library/Caches/silica-macos. Every checkout's setup points that
# link at its own target/, so it names whichever ran setup last; only the
# build needs it.
# SILICA_DIAGNOSTICS=1 builds with the diagnostics feature (debug logs,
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
    if [ "${SILICA_WINE_ARM64:-0}" = 1 ]; then
        for cand in "$ROOT/target/wine-arm64/bin/wine" "$HOME/Library/Caches/silica-macos-arm64/target/wine-arm64/bin/wine"; do
            [ -x "$cand" ] && { WINE="$cand"; break; }
        done
        if [ -z "${WINE:-}" ]; then
            echo "SILICA_WINE_ARM64=1 requested, but native ARM64 Wine is not installed." >&2
            echo "Run tools/macos/setup-arm64.sh first, or unset SILICA_WINE_ARM64 to run with Rosetta 2." >&2
            exit 1
        fi
    else
        WINE="$ROOT/target/wine-cx/bin/wine"
        [ -x "$WINE" ] || WINE="$HOME/Library/Caches/silica-macos/target/wine-cx/bin/wine"
    fi
fi
[ -x "$WINE" ] || { echo "no Wine at $WINE: run tools/macos/build-crossover-wine.sh (or tools/macos/setup-arm64.sh for ARM64) first" >&2; exit 1; }
WINE_IS_ARM64=0
if file -bL "$WINE" 2>/dev/null | head -n 1 | grep -q 'arm64'; then
    WINE_IS_ARM64=1
fi
if [ "${SILICA_WINE_ARM64:-0}" = 1 ] && [ "$WINE_IS_ARM64" = 0 ]; then
    echo "SILICA_WINE_ARM64=1 requested, but $WINE is not an arm64 Wine binary." >&2
    echo "Unset WINE (and run tools/macos/setup-arm64.sh) or unset SILICA_WINE_ARM64 to run with Rosetta 2." >&2
    exit 1
fi
SDK_DIR="${SILICA_ARM64EC_SDK:-$HOME/Library/Caches/silica-macos-arm64/arm64ec-sdk}"
if [ -z "${SILICA_ARM64EC+x}" ] && [ "$WINE_IS_ARM64" = 1 ] \
    && [ -f "$SDK_DIR/crt/lib/arm64ec/msvcrt.lib" ] \
    && [ -d "$(rustc --print sysroot 2>/dev/null)/lib/rustlib/arm64ec-pc-windows-msvc" ]; then
    SILICA_ARM64EC=1
fi
if [ "${SILICA_ARM64EC:-0}" = 1 ]; then
    [ "$WINE_IS_ARM64" = 1 ] || {
        echo "SILICA_ARM64EC=1 requires native ARM64 Wine (set SILICA_WINE_ARM64=1)" >&2
        exit 1
    }
    [ -f "$SDK_DIR/crt/lib/arm64ec/msvcrt.lib" ] || {
        echo "ARM64EC SDK not found at $SDK_DIR: run tools/macos/fetch-arm64ec-sdk.sh first" >&2
        exit 1
    }
    TARGET=arm64ec-pc-windows-msvc
fi
if [ "${SILICA_GPU:-}" != metal ]; then
    [ -d "$(dirname "$WINE")/../lib/external/D3DMetal.framework" ] || {
        echo "D3DMetal is missing: copy the redist/lib folder of Apple's evaluation environment over $(dirname "$WINE")/../lib" >&2
        exit 1
    }
fi
# The 64-thread argument clamp is compiled at build time with a native DXC on PATH
# or with the DXC that D3DMetal ships: CrossOver's own compiler refuses it, and
# without it the one-thread form runs instead. A SILICA_HELPER_DXC already set wins.
if [ -z "${SILICA_HELPER_DXC:-}" ]; then
    native_dxc=$(command -v dxc 2>/dev/null || true)
    if [ -n "$native_dxc" ] && [ -x "$native_dxc" ]; then
        export SILICA_HELPER_DXC="$native_dxc"
    fi
fi
if [ -z "${SILICA_HELPER_DXC:-}" ]; then
    if [ -z "${DXC_LIB:-}" ]; then
        for cand in \
            "$(dirname "$WINE")/../lib/external/D3DMetal.framework/Versions/A/Resources/libdxcompiler.dylib" \
            "$ROOT/target/wine-cx/lib/external/D3DMetal.framework/Versions/A/Resources/libdxcompiler.dylib" \
            "$HOME/Library/Caches/silica-macos/target/wine-cx/lib/external/D3DMetal.framework/Versions/A/Resources/libdxcompiler.dylib"; do
            [ -f "$cand" ] && { DXC_LIB="$cand"; break; }
        done
    fi
    if [ -n "${DXC_LIB:-}" ] && [ -f "$DXC_LIB" ]; then
        # A build product of this checkout, as its target/ holds them.
        helper="$ROOT/target/dxc-d3dmetal"
        mkdir -p "$ROOT/target"
        if [ ! -x "$helper" ] || [ tools/macos/dxc-d3dmetal.sh -nt "$helper" ]; then
            sh tools/macos/dxc-d3dmetal.sh "$helper" || helper=
        fi
        if [ -n "$helper" ]; then
            export DXC_LIB SILICA_HELPER_DXC="$helper"
        fi
    fi
fi
# Wine runs every Windows program as its loader. macOS services that check their caller, such
# as the Neural Engine behind MetalFX temporal upscaling (SILICA_FIDELITYFX_METALFX), refuse a process without a valid
# code signature, and a source build of Wine has none: an ad hoc one is enough. Checked at every start, since a Wine
# already built is never built again; a loader that cannot be signed only leaves MetalFX on its spatial scaler.
# Skipped under native ARM64 Wine, whose wine.app carries a Developer ID signature that an ad hoc one would strip.
if [ "$WINE_IS_ARM64" = 0 ]; then
    for loader in "$WINE" "$(dirname "$WINE")/../lib/wine/x86_64-unix/wine"; do
        [ -f "$loader" ] || continue
        codesign --verify "$loader" 2> /dev/null || codesign -f -s - "$loader" > /dev/null 2>&1 ||
            echo "silica.sh: could not sign $loader; MetalFX temporal upscaling will fall back to spatial" >&2
    done
else
    arm64_unix="$(dirname "$WINE")/../lib/wine/aarch64-unix"
    arm64_app="$arm64_unix/wine.app"
    if [ ! -x "$arm64_app/Contents/MacOS/wine" ]; then
        echo "native ARM64 Wine loader is missing at $arm64_app: run tools/macos/setup-arm64.sh first (or unset SILICA_WINE_ARM64 to run with Rosetta 2)" >&2
        exit 1
    fi
    if ! codesign --verify "$arm64_app" 2> /dev/null; then
        echo "native ARM64 Wine loader at $arm64_app is not validly signed: run tools/macos/setup-arm64.sh first (or unset SILICA_WINE_ARM64 to run with Rosetta 2)" >&2
        exit 1
    fi
    if [ -f "$arm64_unix/ntdll.so" ] && ! grep -a -q 'silica-legacy-x18' "$arm64_unix/ntdll.so" &&
        nm -u "$arm64_unix/ntdll.so" 2> /dev/null | grep -q '_os_set_custom_x18_abi_enabled'; then
        for loader in "$WINE" "$arm64_app/Contents/MacOS/wine"; do
            [ -f "$loader" ] || continue
            sdk="$(otool -arch arm64 -l "$loader" 2> /dev/null | awk '
                $1 == "Load" && $2 == "command" { in_ver = 0 }
                $1 == "cmd" && ($2 == "LC_BUILD_VERSION" || $2 == "LC_VERSION_MIN_MACOSX") { in_ver = 1 }
                in_ver && $1 == "sdk" { print $2; exit }
            ')"
            sdk_major="${sdk%%.*}"
            case "$sdk_major" in
                ''|*[!0-9]*) ;;
                *)
                    if [ "$sdk_major" -gt 0 ] && [ "$sdk_major" -lt 13 ]; then
                        echo "native ARM64 Wine loader at $loader was linked against macOS SDK $sdk (< 13.0), which conflicts with ntdll.so's os_set_custom_x18_abi_enabled on macOS 26.4+: rebuild ARM64 Wine with tools/macos/setup-arm64.sh or use a loader linked against macOS SDK 13.0+" >&2
                        exit 1
                    fi
                    ;;
            esac
        done
    fi
fi
if [ "${SILICA_DIAGNOSTICS:-0}" = 1 ]; then
    cargo build --quiet --release -p silica --features diagnostics --target "$TARGET"
elif [ "${SILICA_HEAP_COUNT:-0}" = 1 ]; then
    # mac: the Rust heap by size class and call site in the log every 30 s (a memory census, silica_gpu::heap_count).
    cargo build --quiet --release -p silica --features heap-count --target "$TARGET"
elif [ "${SILICA_MIMALLOC:-1}" = 0 ]; then
    # Wine's Windows heap for Rust's allocations, as before mimalloc (A/B).
    cargo build --quiet --release -p silica --no-default-features --target "$TARGET"
else
    cargo build --quiet --release -p silica --target "$TARGET"
fi
# Ask Cargo where it built the executable, including any configured target directory.
metadata=$(cargo metadata --format-version 1 --no-deps)
target_dir=$(printf '%s\n' "$metadata" | /usr/bin/plutil -extract target_directory raw -o - -)
# SILICA_SET=<name> reads the switches in tools/macos/sets/<name>.txt (one
# NAME=value a line, # comments), as a named set testers can compare runs by.
# A variable already set in the environment wins over the set.
if [ -n "${SILICA_SET:-}" ]; then
    case "$SILICA_SET" in
        *[!A-Za-z0-9_-]*) echo "SILICA_SET names a file in tools/macos/sets: $SILICA_SET" >&2; exit 1 ;;
    esac
    applied=
    set_file="$ROOT/tools/macos/sets/$SILICA_SET.txt"
    [ -f "$set_file" ] || { echo "no switch set $SILICA_SET: the sets are $(ls "$ROOT/tools/macos/sets" | sed 's/\.txt$//' | tr '\n' ' ')" >&2; exit 1; }
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in
            ''|'#'*) continue ;;
        esac
        name=${line%%=*}
        case "$name" in
            SILICA_*|WINE*) ;;
            *) echo "$set_file: not a SILICA_ or WINE variable: $line" >&2; exit 1 ;;
        esac
        if ! printenv "$name" > /dev/null; then
            export "$name=${line#*=}"
        fi
        applied="${applied:+$applied }$name=$(printenv "$name")"
    done < "$set_file"
    echo "switch set $SILICA_SET: $applied" >&2
fi
if [ "$WINE_IS_ARM64" = 1 ]; then
    if [ -z "${WINEPREFIX:-}" ]; then
        _translator="${SILICA_ARM64_TRANSLATOR:-auto}"
        _has_crossarch=0
        [ -f "$(dirname "$WINE")/../lib/wine/aarch64-windows/libcrossarchitecture.dll" ] && _has_crossarch=1
        if [ "$_translator" != fex ] && { [ "$_translator" = crossarch ] || [ "$_has_crossarch" = 1 ]; }; then
            if [ -d "$ROOT/target/wineprefix-arm64-play-crossarch" ]; then
                WINEPREFIX="$ROOT/target/wineprefix-arm64-play-crossarch"
            elif [ -d "$HOME/Library/Caches/silica-macos-arm64/target/wineprefix-arm64-play-crossarch" ]; then
                WINEPREFIX="$HOME/Library/Caches/silica-macos-arm64/target/wineprefix-arm64-play-crossarch"
            fi
        fi
        if [ -z "${WINEPREFIX:-}" ]; then
            if [ -d "$ROOT/target/wineprefix-arm64-play" ]; then
                WINEPREFIX="$ROOT/target/wineprefix-arm64-play"
            elif [ -d "$HOME/Library/Caches/silica-macos-arm64/target/wineprefix-arm64-play" ]; then
                WINEPREFIX="$HOME/Library/Caches/silica-macos-arm64/target/wineprefix-arm64-play"
            elif [ "$_translator" = crossarch ]; then
                WINEPREFIX="$ROOT/target/wineprefix-arm64-play-crossarch"
            else
                WINEPREFIX="$ROOT/target/wineprefix-arm64-play"
            fi
        fi
    fi
    export WINEPREFIX
    export LMISXH_AKMOCL_EFLAGS="${LMISXH_AKMOCL_EFLAGS:-0}"
    export WINEMSYNC="${WINEMSYNC:-1}"
    export FEX_MULTIBLOCK="${FEX_MULTIBLOCK:-1}"
    export FEX_DISKCACHE="${FEX_DISKCACHE:-1}"
    export FEX_DISABLEL2CACHE="${FEX_DISABLEL2CACHE:-1}"
    export FEX_DISKCACHEMAXFILESIZE="${FEX_DISKCACHEMAXFILESIZE:-4294967296}"
else
    export WINEPREFIX="${WINEPREFIX:-$ROOT/target/wineprefix-play}"
fi
export WINEDEBUG="${WINEDEBUG:--all}"
export WINEDLLOVERRIDES="mscoree,mshtml=;winedbg.exe=d;d3d12,d3d12core,dxgi=b${WINEDLLOVERRIDES:+;$WINEDLLOVERRIDES}"
# silica.exe runs under Wine and expects a Windows path for SILICA_CACHE_DIR,
# while metal-bridge.sh converts Z:\... back to POSIX automatically.
case "${SILICA_CACHE_DIR:-}" in
    /*) export SILICA_CACHE_DIR="Z:$(printf '%s' "$SILICA_CACHE_DIR" | tr '/' '\\')" ;;
esac
# Rosetta tells the game about AVX and AVX2, which it may check for (not under native ARM64 Wine: no Rosetta).
if [ "$WINE_IS_ARM64" = 0 ]; then
    export ROSETTA_ADVERTISE_AVX=1
fi
# SILICA_METAL=1: the native Metal bridge (docs/metal/). Builds the Mac-side
# dylib and injects it into Wine's process; silica.exe connects to it through
# the file SILICA_METAL_BOX names.
# SILICA_PREWARM=full: before the game, every graphics and compute pipeline of its shader pack is made once
# into the Metal binary archive the run reads (the original project d8f412c), with this run's switches, so the cache
# keys are the run's; =pipelines does only that and exits. A second time only what is missing is made.
if [ "${1:-}" = run ] && [ "${2:-}" = --execute ] && [ "${SILICA_GPU:-}" = metal ]; then
    case "${SILICA_PREWARM:-0}" in
        full|pipelines)
            pack="${3%\\*}\\shaders.rpf"
            prebuild_log="$ROOT/target/prebuild-$(date +%Y%m%d-%H%M).log"
            echo "Metal pipeline pre-build ($pack), log: $prebuild_log" >&2
            # The launcher follows the pre-build through this name (tools/macos/game-launcher).
            ln -sf "$prebuild_log" "$ROOT/target/prebuild-current.log"
            "$WINE" "$target_dir/$TARGET/release/silica.exe" translate --cache --pipelines \
                --jobs "${SILICA_PREWARM_JOBS:-$(sysctl -n hw.ncpu 2>/dev/null || echo 8)}" "$pack" 2>&1 |
                tee "$prebuild_log" | grep --line-buffered -E '^(containers|pipelines|cache) |skipped|error' >&2 || true
            echo "SILICA_END" >> "$prebuild_log"
            [ "$SILICA_PREWARM" = full ] || exit 0
            ;;
    esac
fi
set --  "$WINE" "$target_dir/$TARGET/release/silica.exe" "$@"
if [ "${SILICA_METAL:-0}" = 1 ]; then
    cargo build --quiet --release -p silica-metal-host --target x86_64-apple-darwin
    export SILICA_METAL_BOX="$target_dir/metal-box.txt"
    rm -f "$SILICA_METAL_BOX" "${SILICA_METAL_BOX%.txt}.claimed"
    set -- /usr/bin/env DYLD_INSERT_LIBRARIES="$target_dir/x86_64-apple-darwin/release/libsilica_metal_host.dylib" "$@"
fi
exec "$@"
