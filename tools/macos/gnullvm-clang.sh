#!/bin/sh
# C compiler for x86_64-pc-windows-gnullvm on macOS (the C libraries some
# crates build from source with `cc`, such as silica-deflate and
# silica-opus): Homebrew clang against the Homebrew mingw-w64 headers, as
# gnullvm-cc.sh links.
M="${MINGW_PREFIX:-/opt/homebrew/opt/mingw-w64/toolchain-x86_64}"
LLVM="${LLVM_PREFIX:-/opt/homebrew/opt/llvm}"
exec "$LLVM/bin/clang" --target=x86_64-w64-windows-gnu -Qunused-arguments \
    --sysroot="$M/x86_64-w64-mingw32" "$@"
