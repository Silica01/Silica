#!/bin/sh
# Build the standalone positions check. No game, Wine installation or Metal bridge library required.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-"$here/../../../target/rt-positions"}
mkdir -p "$out"
sed -n '/^struct rt_positions_args {/,/^}/p' "$here/../../macos/metal-bridge.sh" >"$out/positions.h"
exec xcrun clang -O0 -fobjc-arc -fblocks -std=gnu11 -Wall -Wextra -Werror -I"$out" \
    -framework Foundation -framework Metal "$here/check.m" -o "$out/check"
