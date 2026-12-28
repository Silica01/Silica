#!/bin/zsh
# One-command setup for playing without Wine, on an Apple Silicon Mac with macOS 27 or newer (docs/without-wine.md).
#
#   tools/macos/setup-native.sh
#
# It gathers what nobody can build here into target/native-parts/lib: the signed loader macOS lets run x86-64 code beside
# ours (tools/macos/fetch-arm64-loader.sh), and out of Apple's Game Porting Toolkit in Downloads the
# CrossArchitecture.framework, the shader converter and the shader compiler. Then it builds Silica (nowine.sh --build).
# Safe to run again: finished steps are skipped. Nothing is installed outside target/, Homebrew's rustup and the caches of
# cargo and the loader. An ARM64 Wine set up before (setup-arm64.sh) has the first two parts already, and they are used.
set -eu
ROOT="${0:A:h:h:h}"
cd "$ROOT"
say() { print -P "%F{cyan}==>%f $*"; }
warn() { print -P "%F{yellow}note:%f $*" >&2; }
die() { print -P "%F{red}error:%f $*" >&2; exit 1; }

# 1. The machine.
[[ $(uname -m) == arm64 ]] || die "this needs an Apple Silicon Mac (M1 or newer)"
macos_major="${$(sw_vers -productVersion)%%.*}"
(( macos_major >= 27 )) || die "playing without Wine needs macOS 27 or newer, for Apple's CrossArchitecture. On macOS ${macos_major}, use ./setup.sh (Wine and Rosetta 2) instead."
xcode-select -p > /dev/null 2>&1 || die "Apple's command line tools are missing. Install them with: xcode-select --install"
command -v brew > /dev/null || die "Homebrew is missing. Install it from https://brew.sh and run tools/macos/setup-native.sh again"
if [[ ! -f target/arm64-test/lib/ntdll.so ]]; then
  free_gb=$(( $(df -Pk "$ROOT" | awk 'NR == 2 { print $4 }') / 1024 / 1024 ))
  (( free_gb >= 12 )) || die "the setup and the shaders of the first start need about 12 GB and this disk has ${free_gb} GB free. Free some space and run tools/macos/setup-native.sh again"
fi
mkdir -p "$ROOT/target"

# 2. Rust, and the compiler for the Metal bridge's Windows half.
if ! brew list --formula rustup > /dev/null 2>&1; then
  say "installing rustup with Homebrew"
  brew install rustup || true
  brew list --formula rustup > /dev/null 2>&1 || die "Homebrew could not install rustup. Fix the error above and run tools/macos/setup-native.sh again"
fi
export PATH="$(brew --prefix)/opt/rustup/bin:$PATH"
say "setting up Rust"
rustup show active-toolchain > /dev/null 2>&1 || rustup toolchain install "$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)" --profile minimal
SILICA_LLVM_MINGW="$("$ROOT/tools/macos/fetch-llvm-mingw.sh")" || die "llvm-mingw is missing. Fix the error above and run tools/macos/setup-native.sh again"
export SILICA_LLVM_MINGW

# 3. The parts from elsewhere.
parts="$ROOT/target/native-parts/lib"
. "$ROOT/tools/macos/native-parts.sh"
# A copy is made beside its place and moved there, so that a stopped setup leaves no half of one.
stage() {
  mkdir -p "${2:h}"
  rm -rf "$2.part"
  ditto "$1" "$2.part"
  rm -rf "$2"
  mv "$2.part" "$2"
}
# What a folder of Apple's holds of the parts: its framework if none is there yet, its converter and compiler.
stage_apple() {
  local lib="$1" what found
  for what in CrossArchitecture.framework libmetalirconverter.dylib libdxcompiler.dylib; do
    [[ ! -e $parts/external/$what ]] || continue
    found="$(find "$lib" -name "$what" -not -path '*_iOS*' 2>/dev/null | head -n 1 || true)"
    [[ -n $found ]] || continue
    [[ $what == *.framework ]] || lipo -archs "$found" 2>/dev/null | grep -q arm64 || continue
    say "staging $what"
    stage "$found" "$parts/external/$what"
  done
}
complete() { [[ -n $NATIVE_LIB || -d $parts/external/CrossArchitecture.framework ]] && [[ -f $parts/external/libdxcompiler.dylib ]]; }

if [[ -z $NATIVE_LIB && ! -x $parts/wine/aarch64-unix/wine.app/Contents/MacOS/wine ]]; then
  # One of your own, signed with the cross-architecture entitlement, goes first.
  loader="${WINE_SIGNED_LOADER:-$HOME/.config/silica-macos/wine.app}"
  if [[ ! -d $loader ]]; then
    say "fetching a signed loader"
    loader="$(bash "$ROOT/tools/macos/fetch-arm64-loader.sh")" || die "the signed loader could not be fetched. Check your internet connection and run tools/macos/setup-native.sh again"
    loader="${loader##*$'\n'}"
  fi
  stage "$loader" "$parts/wine/aarch64-unix/wine.app"
fi

if ! complete; then
  outer="$(mktemp -d)"; inner="$(mktemp -d)"
  unmount() {
    hdiutil detach -quiet "$inner" 2> /dev/null || true
    hdiutil detach -quiet "$outer" 2> /dev/null || true
  }
  trap 'unmount; rmdir "$inner" "$outer" 2> /dev/null || true' EXIT
  for dmg in ${GPTK_DMG:+"$GPTK_DMG"} "$HOME"/Downloads/Game_Porting_Toolkit*.dmg(Nom); do
    complete && break
    say "checking ${dmg:t} for Apple's parts"
    if hdiutil attach -quiet -nobrowse -readonly -mountpoint "$outer" "$dmg"; then
      for eval_dmg in "$outer"/Evaluation*.dmg(N); do
        hdiutil attach -quiet -nobrowse -readonly -mountpoint "$inner" "$eval_dmg" && stage_apple "$inner/redist/lib"
        break
      done
    else
      warn "could not open ${dmg:t}"
    fi
    unmount
  done
  for cx_app in "/Applications/CrossOver Preview.app" "$HOME/Applications/CrossOver Preview.app"; do
    complete && break
    [[ ! -d $cx_app ]] || stage_apple "$cx_app/Contents/SharedSupport/CrossOver/lib"
  done
fi
unset SILICA_NATIVE_ARCH
. "$ROOT/tools/macos/native-parts.sh"
[[ -n $NATIVE_LIB ]] || die "Apple's Game Porting Toolkit 4.0 beta 4 or newer is missing. Download it from https://developer.apple.com/download/all/?q=game%20porting%20toolkit (free Apple account), leave the .dmg in Downloads and run tools/macos/setup-native.sh again"
# Its interface is Apple's own affair and may change: the one Silica was written for is that of 4.0 beta 4.
tested=124d02333d0f2dc4c282f6791e7dd0561fd3bd3101ebbdd2863866ba86efe0c9
[[ "$(shasum -a 256 "$NATIVE_LIB/external/CrossArchitecture.framework/Versions/A/CrossArchitecture" | cut -d ' ' -f 1)" == $tested ]] ||
  warn "Silica was tested with the CrossArchitecture.framework of Game Porting Toolkit 4.0 beta 4, and this is another one. If the game does not start, put that .dmg into Downloads, delete target/native-parts and run tools/macos/setup-native.sh again"
[[ -f $parts/external/libdxcompiler.dylib || -s target/metal-arm64-fsr4/fsr4-root ]] ||
  warn "Silica's own shaders, which are a little faster than the game's, are left out: their compiler is in the Game Porting Toolkit. Put its .dmg into Downloads and run tools/macos/setup-native.sh again to add them"

# 4. The Metal bridge, the replacement shaders and Silica itself.
say "building Silica"
bash "$ROOT/tools/macos/nowine.sh" --build || die "Silica could not be built. Fix the error above and run tools/macos/setup-native.sh again"
[[ -f silica.toml ]] || cp silica.example.toml silica.toml

print
print -P "%F{green}Setup finished.%f Start the game with Silica Launcher.app or tools/macos/start-game.zsh."
