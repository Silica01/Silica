#!/bin/bash
# Starts the title on the native Metal backend with exactly the settings the published numbers were measured with
# (docs/REPRODUCE.md), as used on the M5 Pro 24 GB.
#   tools/macos/repro-native.sh <full path of the title's executable> [more silica arguments]
# Any SILICA_* switch you set before running this wins over the values below (play-main-mac.sh sets the rest).
set -u
[ -n "${1:-}" ] || { echo "usage: $0 <the game's executable> [silica arguments]" >&2; exit 2; }
exe="$1"; shift
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
# SILICA_RUNTIME: wine, or nowine, without Wine (tools/macos/nowine.sh); runtime.sh says which is the default where.
ROOT=$REPO
. "$REPO/tools/macos/runtime.sh"
case "$SILICA_RUNTIME" in
    wine) ;;
    nowine) export SILICA_WINE_ARM64=0; WINE= ;;
    *) echo "SILICA_RUNTIME is wine or nowine, not $SILICA_RUNTIME" >&2; exit 2 ;;
esac
WINE_IS_ARM64=0
if [ "${SILICA_WINE_ARM64:-0}" = 1 ]; then
    WINE_IS_ARM64=1
elif [ -n "${WINE:-}" ] && file -bL "$WINE" 2>/dev/null | head -n 1 | grep -q 'arm64'; then
    WINE_IS_ARM64=1
fi
# The native launcher as an ARM64 program loads the same ARM64 bridge as an ARM64 Wine.
BRIDGE_IS_ARM64=$WINE_IS_ARM64
if [ "$SILICA_RUNTIME" = nowine ]; then
    . "$REPO/tools/macos/native-parts.sh"
    [ "$SILICA_NATIVE_ARCH" = arm64 ] && BRIDGE_IS_ARM64=1
fi
# A bridge older than its sources means stale: the plain one, and FSR 4's (the original project, tools/macos/fsr4).
bridge_stale() {
    local input
    for input in "$REPO/tools/macos/metal-bridge.sh" "$REPO/tools/macos/fsr4/build.sh" \
                 "$REPO/tools/metal/bridge"/dualsense*.m "$REPO/tools/metal/bridge"/*.h \
                 "$REPO/tools/metal/bridge/msc-worker.c" \
                 "$REPO/tools/metal/fg-projection/projected.h" "$REPO/tools/metal/frame-replay"/*capture.h; do
        [[ $input -nt $1 || $input -nt $2 ]] && return 0
    done
    return 1
}
# SILICA_FSR4=1 (or 412): FSR 4.1.2 INT8 Lite upscales in MetalFX temporal's place (tools/macos/fsr4/README.md). It
# needs the optional bridge in target/metal-fsr4 and its runtime folder, which sh tools/macos/fsr4/install.sh makes.
# SILICA_FSR4_MODE picks the model (lite, lite-pixfix, full, full-exact, full-lossy,
# plus lite-rg and full-rg with the port's v4.7 release).
# The launcher's wired speaker bridge is the fallback for a missing or stale
# FSR build. Other explicit bridge directories and DLL overrides still win.
case "${SILICA_FSR4:-0}" in
    1|412)
        if [ "$BRIDGE_IS_ARM64" = 1 ]; then
            fsr_dir=metal-arm64-fsr4
            fsr_win=aarch64-windows
            fsr_unix=aarch64-unix
        else
            fsr_dir=metal-fsr4
            fsr_win=x86_64-windows
            fsr_unix=x86_64-unix
        fi
        if [ -z "${SILICA_METAL_DLL:-}" ] && {
            [ -z "${BRIDGE_DIR:-}" ] ||
            { [ "${BRIDGE_DIR:-}" = metal-speaker-trial ] && [ "${SILICA_DUALSENSE_SPEAKER:-0}" = 1 ]; }
        }; then
            fsr_dll="$REPO/target/$fsr_dir/$fsr_win/silica_metal.dll"
            fsr_so="$REPO/target/$fsr_dir/$fsr_unix/silica_metal.so"
            # After an update of Silica the native ARM64 one is built again here, as the plain bridge is below.
            fsr_cc="${SILICA_METAL_CC:-${SILICA_LLVM_MINGW:-$REPO/target/llvm-mingw}/bin/arm64ec-w64-mingw32-clang}"
            fsr_noted=$(cat "$REPO/target/$fsr_dir/fsr4-root" 2>/dev/null || true)
            if [ "$BRIDGE_IS_ARM64" = 1 ] && [ -s "$fsr_dll" ] && [ -d "$fsr_noted/src" ] && [ -x "$fsr_cc" ] && bridge_stale "$fsr_dll" "$fsr_so"; then
                echo "repro-native: building the FSR 4 bridge again" >&2
                SILICA_BRIDGE_ARCH=arm64 SILICA_FSR4_ROOT="$fsr_noted" SILICA_BUILD_FSR4=1 \
                    sh "$REPO/tools/macos/metal-bridge.sh" "$REPO/target/$fsr_dir" "$fsr_cc" >&2 || true
            fi
            if [ -s "$fsr_dll" ] && bridge_stale "$fsr_dll" "$fsr_so"; then
                # A bridge older than the program reads the wrong fields (docs/tuning.md, "When something is wrong").
                echo "repro-native: the FSR 4 bridge is older than its source (sh tools/macos/fsr4/install.sh builds it again); MetalFX temporal upscales" >&2
            elif [ -s "$fsr_so" ] && [ -s "$fsr_dll" ]; then
                BRIDGE_DIR="$fsr_dir"
            else
                echo "repro-native: FSR 4 is not installed (Silica.app: System, FSR 4 upscaler; or sh tools/macos/fsr4/install.sh); MetalFX temporal upscales" >&2
            fi
        fi
        # The runtime folder install.sh built the bridge against (an install from before it noted one used the
        # folder below).
        fsr_root=$(cat "$REPO/target/$fsr_dir/fsr4-root" 2>/dev/null || cat "$REPO/target/metal-fsr4/fsr4-root" 2>/dev/null || true)
        if [ -n "$fsr_root" ] || [ -n "${HOME:-}" ]; then
            export SILICA_FSR4_ROOT="${SILICA_FSR4_ROOT:-${fsr_root:-$HOME/Library/Application Support/fsr4-native-macos}}"
        fi
        ;;
esac
d() { eval "[ -n \"\${$1+x}\" ]" || export "$1=$2"; }
d SILICA_GPU metal
d SILICA_OUTPUT 1280x720
if [ "$SILICA_RUNTIME" = nowine ]; then
    export BRIDGE_DIR="${BRIDGE_DIR:-}"   # nowine.sh builds its bridge, by this name if there is one
elif [ "$WINE_IS_ARM64" = 1 ]; then
    BRIDGE_DIR="${BRIDGE_DIR:-metal-arm64}"
    WIN_SUB=aarch64-windows
    UNIX_SUB=aarch64-unix
    bridge_root="$REPO/target/$BRIDGE_DIR"
    if [ "$BRIDGE_DIR" = metal-arm64 ] && { [ ! -f "$bridge_root/$WIN_SUB/silica_metal.dll" ] ||
       [ ! -f "$bridge_root/$UNIX_SUB/silica_metal.so" ] ||
       bridge_stale "$bridge_root/$WIN_SUB/silica_metal.dll" "$bridge_root/$UNIX_SUB/silica_metal.so"; }; then
        if [ -n "${SILICA_METAL_CC:-}" ]; then
            CC_WIN="$SILICA_METAL_CC"
        elif [ -n "${SILICA_LLVM_MINGW:-}" ] && [ -x "$SILICA_LLVM_MINGW/bin/arm64ec-w64-mingw32-clang" ]; then
            CC_WIN="$SILICA_LLVM_MINGW/bin/arm64ec-w64-mingw32-clang"
        elif [ -x "$REPO/target/llvm-mingw/bin/arm64ec-w64-mingw32-clang" ]; then
            CC_WIN="$REPO/target/llvm-mingw/bin/arm64ec-w64-mingw32-clang"
        elif [ -n "${HOME:-}" ] && [ -x "$HOME/Library/Caches/silica-macos-arm64/target/llvm-mingw/bin/arm64ec-w64-mingw32-clang" ]; then
            CC_WIN="$HOME/Library/Caches/silica-macos-arm64/target/llvm-mingw/bin/arm64ec-w64-mingw32-clang"
        else
            CC_WIN="arm64ec-w64-mingw32-clang"
        fi
        SILICA_BRIDGE_ARCH=arm64 sh "$REPO/tools/macos/metal-bridge.sh" "$bridge_root" "$CC_WIN" || exit 1
    fi
    d SILICA_METAL_DLL "Z:$(echo "$REPO" | tr '/' '\\')\\target\\$BRIDGE_DIR\\$WIN_SUB\\silica_metal.dll"
    d SILICA_METAL_DYLIB "$bridge_root/arm64-unix/silica_metal.dylib"
    export WINEDLLPATH="$bridge_root:${WINEDLLPATH:-}"
    if [ -z "${SILICA_MSC_LIB:-}" ]; then
        if [ -f /usr/local/lib/libmetalirconverter.dylib ] && file -bL /usr/local/lib/libmetalirconverter.dylib 2>/dev/null | head -n 1 | grep -q 'arm64'; then
            export SILICA_MSC_LIB=/usr/local/lib/libmetalirconverter.dylib
        else
            for _cx_app in "/Applications/CrossOver Preview.app" "${HOME:+$HOME/Applications/CrossOver Preview.app}"; do
                [ -n "$_cx_app" ] || continue
                _cx_msc="$_cx_app/Contents/SharedSupport/CrossOver/lib/apple_gptk/external/D3DMetal.framework/Versions/A/Resources/libmetalirconverter.dylib"
                if [ -f "$_cx_msc" ] && file -bL "$_cx_msc" 2>/dev/null | head -n 1 | grep -q 'arm64'; then
                    export SILICA_MSC_LIB="$_cx_msc"
                    break
                fi
            done
            d SILICA_MSC_LIB /usr/local/lib/libmetalirconverter.dylib
        fi
    fi
else
    BRIDGE_DIR="${BRIDGE_DIR:-metal}"                       # a folder under target/ made by tools/macos/metal-bridge.sh
    d SILICA_METAL_DLL "Z:$(echo "$REPO" | tr '/' '\\')\\target\\$BRIDGE_DIR\\x86_64-windows\\silica_metal.dll"
    d SILICA_METAL_DYLIB "$REPO/target/$BRIDGE_DIR/arm64-unix/silica_metal.dylib"
    export WINEDLLPATH="$REPO/target/$BRIDGE_DIR:${WINEDLLPATH:-}"
    if [ -z "${SILICA_MSC_LIB+x}" ]; then
        _msc_default="$REPO/target/wine-cx/lib/external/D3DMetal.framework/Versions/A/Resources/libmetalirconverter.dylib"
        if [ -n "${WINE:-}" ]; then
            _msc_wine="$(dirname "$WINE")/../lib/external/D3DMetal.framework/Versions/A/Resources/libmetalirconverter.dylib"
            [ -f "$_msc_wine" ] && _msc_default="$_msc_wine"
        fi
        export SILICA_MSC_LIB="$_msc_default"
    fi
fi
# Native DualSense (from the original project): the pad is read through Apple's GameController in the Metal bridge
# (Bluetooth), with PlayStation prompts, rumble, trigger vibration, the title's adaptive trigger effects and light
# bar, and the touchpad on the map. SILICA_DUALSENSE=0 goes back to Wine's pad (and the HID reader).
# The title's own trigger curves stay in charge in vehicles (engine start, L2 when reversing); the bridge raises
# its weak R2 driving stop to F10 -> DualSense -> Vehicle resistance. SILICA_DUALSENSE_NOTCH=1 is the bridge's
# own R2 stop instead, which takes over R2 and L2 in vehicles (SILICA_DUALSENSE_SPEED_LIMITER=1 its limiter,
# SILICA_DUALSENSE_BRAKE=1 the L2 brake stop).
d SILICA_DUALSENSE 1
d SILICA_DUALSENSE_EFFECTS 1
d SILICA_DUALSENSE_MAP 1
d SILICA_NATIVE_CLEAR_LOOPS 1
d SILICA_NATIVE_SSE4A 1
d SILICA_METAL_MEMLOG 1
# Memory: 24 GB Macs get a 10.8 GB Metal budget; play-main-mac.sh derives the budget for other sizes (45 % of the
# memory). No mip level is left out (see play-main-mac.sh). The step limit is empty (the title's own
# 1/15 s limit applies).
d SILICA_TIME_STEP_MAX ""
d SILICA_METAL_TEX_MIP_DROP 0
# SILICA_METAL_CAPTURE_AT=<present> captures one frame as a GPU trace for Xcode (the bridge's notes): Metal
# allows a capture only with MTL_CAPTURE_ENABLED=1; the trace goes to the Desktop unless SILICA_METAL_CAPTURE says.
if [ -n "${SILICA_METAL_CAPTURE_AT:-}" ]; then
    export MTL_CAPTURE_ENABLED=1
    d SILICA_METAL_CAPTURE "$HOME/Desktop"
fi
cd "$REPO" || exit 1
# SILICA_CONSOLE=series-x plays the Series X profile (more memory and GPU load; not measured on 24 GB).
exec bash tools/macos/play-main-mac.sh "$exe" --console "${SILICA_CONSOLE:-series-s}" "$@"
