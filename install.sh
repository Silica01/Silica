#!/bin/zsh
# Gets Silica and its launcher onto this Mac. In the Terminal:
#
#   curl -fsSL https://raw.githubusercontent.com/Silica01/Silica/main/install.sh | zsh
#
# It downloads the repository to ~/Silica (SILICA_DIR=<folder> names another), builds the launcher app from source into
# ~/Applications and opens it; the launcher's setup page does the rest. Nothing is installed outside these two places
# and nothing needs a password. Run again, it brings Silica up to date.
main() {
  set -eu
  say() { print -P "%F{cyan}==>%f $1"; }
  die() { print -u2 -P "%F{red}error:%f $1"; exit 1; }
  local repo="${SILICA_REPO:-https://github.com/Silica01/Silica.git}" dir="${SILICA_DIR:-$HOME/Silica}"
  local apps="${SILICA_APPS:-$HOME/Applications}"

  [[ $(uname -m) == arm64 ]] || die "Silica needs an Apple Silicon Mac (M1 or newer)."
  local version="$(sw_vers -productVersion)"
  (( ${version%%.*} >= 27 )) || die "The launcher needs macOS 27; this Mac has $version. For macOS 15 and 26 see $repo (./setup.sh)."

  if ! xcode-select -p > /dev/null 2>&1; then
    say "Apple's command line tools are missing. Click Install in the window that opens; this goes on by itself."
    xcode-select --install > /dev/null 2>&1 || true
    until xcode-select -p > /dev/null 2>&1; do sleep 5; done
  fi

  if [[ -d $dir/.git ]]; then
    say "bringing $dir up to date"
    git -C "$dir" pull --quiet --ff-only || die "$dir has changes of its own, so it was left as it is."
  elif [[ -e $dir ]]; then
    die "$dir already exists and is not Silica. Choose another folder: SILICA_DIR=<folder>"
  else
    say "downloading Silica to $dir"
    git clone --quiet "$repo" "$dir" || die "The download failed. Check your internet connection and run this again."
  fi

  say "building the launcher (about a minute)"
  mkdir -p "$apps"
  "$dir/tools/macos/game-launcher/build.sh" "$apps" > /dev/null || die "The launcher could not be built."
  say "done: $apps/Silica Launcher.app"
  [[ ${SILICA_NO_OPEN:-0} == 1 ]] || open "$apps/Silica Launcher.app"
}
main "$@"
