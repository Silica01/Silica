#!/bin/zsh
# Gets llvm-mingw, whose compilers for Windows build the Metal bridge's Windows half and the ARM64 Wine, and prints its
# folder: SILICA_LLVM_MINGW, one that is there already, or a download into target/, checked against its checksum.
# For tools/macos/setup-native.sh and setup-arm64.sh.
set -eu
ROOT="${0:A:h:h:h}"
ALIAS="$HOME/Library/Caches/silica-macos-arm64"
mkdir -p "$ROOT/target"
say() { print -P "%F{cyan}==>%f $*" >&2; }
die() { print -P "%F{red}error:%f $*" >&2; exit 1; }

LLVM_MINGW_VER="20261202"
LLVM_MINGW_TAR="llvm-mingw-${LLVM_MINGW_VER}-ucrt-macos-universal.tar.xz"
LLVM_MINGW_URL="https://github.com/mstorsjo/llvm-mingw/releases/download/${LLVM_MINGW_VER}/${LLVM_MINGW_TAR}"
LLVM_MINGW_SHA="cbf33e0d169989c45f250c01e22f6db85471def1c53474a9b408419de2f2e4fa"

LLVM_MINGW="${SILICA_LLVM_MINGW:-}"
if [[ -z $LLVM_MINGW ]]; then
  for cand in "$ROOT/target/llvm-mingw" "$ALIAS/target/llvm-mingw"; do
    [[ -x $cand/bin/arm64ec-w64-mingw32-clang ]] && { LLVM_MINGW="$cand"; break; }
  done
fi
if [[ -z $LLVM_MINGW || ! -x $LLVM_MINGW/bin/arm64ec-w64-mingw32-clang ]]; then
  LLVM_MINGW="$ROOT/target/llvm-mingw"
  tar_path="$ROOT/target/$LLVM_MINGW_TAR"
  say "downloading llvm-mingw ${LLVM_MINGW_VER} (~120 MB)"
  if [[ ! -f $tar_path ]] || [[ "$(shasum -a 256 "$tar_path" | awk '{print $1}')" != "$LLVM_MINGW_SHA" ]]; then
    curl -fL --retry 3 -o "$tar_path.part" "$LLVM_MINGW_URL" \
      || die "could not download $LLVM_MINGW_URL. Check your internet connection and run the setup again"
    got_sha="$(shasum -a 256 "$tar_path.part" | awk '{print $1}')"
    [[ "$got_sha" == "$LLVM_MINGW_SHA" ]] \
      || { rm -f "$tar_path.part"; die "llvm-mingw download checksum mismatch (got $got_sha)"; }
    mv -f "$tar_path.part" "$tar_path"
  fi
  say "extracting llvm-mingw into target/llvm-mingw"
  rm -rf "$LLVM_MINGW.tmp"
  mkdir -p "$LLVM_MINGW.tmp"
  tar -xf "$tar_path" --strip-components=1 -C "$LLVM_MINGW.tmp" \
    || die "failed to extract $tar_path"
  rm -rf "$LLVM_MINGW"
  mv "$LLVM_MINGW.tmp" "$LLVM_MINGW"
else
  say "llvm-mingw already installed at $LLVM_MINGW"
fi
print -r -- "$LLVM_MINGW"
