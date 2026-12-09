#!/bin/sh
# Starts the title with its own lighting on the Mac GPU's ray-tracing hardware (tools/macos/rays.sh), which is the
# launcher's default: this is tools/macos/repro-native.sh with RAYS=1 made sure of.
# Usage: tools/macos/play-rays.sh <the title's executable> [more winmac arguments]
# RAYS_PLUS=1 adds the nineteen shader replacements that do not trace (see rays.sh).
# Through repro-native.sh: it chooses the native Metal backend and names the bridge (WINMAC_GPU, WINMAC_METAL_DLL,
# WINEDLLPATH), without which no Metal structure is built, and then calls play-main-mac.sh, which reads rays.sh.
RAYS=1 exec "$(dirname "$0")/repro-native.sh" "$@"
