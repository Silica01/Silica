#!/bin/zsh
# Writes the sources the native launcher (no Wine) is built from:
# target/native-src, a copy of this tree in which the functions the title
# calls have the Windows x64 calling convention.
#
# In the tree they are `extern "system"`. For Windows that is the right
# convention, on x86-64 and on ARM64EC. For x86_64 macOS it means the Mac's own,
# and `extern "win64"` does not exist on ARM64EC, so no one spelling serves
# all three. Functions the host calls, not the title, are marked
# `extern "system" /* host */` and stay. `extern "C"` is the Mac's own too: the few such functions that code placed in
# the title calls are marked `extern "C" /* title */`.
#
#   tools/macos/native-src.sh          prints the folder
#   tools/macos/native-src.sh arm64    the same for the ARM64 build (docs/without-wine.md): target/arm64-src, the
#                                      conventions left as they are, since ARM64 has no Windows x64 one
#   tools/macos/native-src.sh arm64-title   the same for the ARM64 library that holds the title (arm64/): target/arm64-title,
#                                      each function for the title with its adapter (arm64/convert)
#
# Only files that changed are written, so cargo builds only those again.
set -e
root=${0:A:h:h:h}
out=$root/target/native-src
[[ ${1:-} == arm64 ]] && out=$root/target/arm64-src
[[ ${1:-} == arm64-title ]] && out=$root/target/arm64-title
tmp=$(mktemp -d); trap 'rm -rf $tmp' EXIT
mkdir -p $out
rsync -a --exclude .DS_Store $root/Cargo.toml $root/Cargo.lock $root/rust-toolchain.toml $root/.silica-root $root/silica.example.toml \
    $root/.cargo $root/apps $root/crates $root/shaders $root/xtask $root/tools $root/third-party $tmp/
mkdir -p $tmp/docs/images; cp -p $root/docs/images/app-icon.png $tmp/docs/images/
if [[ ${1:-} == arm64-title ]]; then
    # The root's lock file as a build in the other copies leaves it: part of the shader cache's key, which has to be theirs.
    (cd $tmp && cargo metadata --offline --format-version 1 --filter-platform aarch64-apple-darwin > /dev/null)
    rsync -a --exclude .DS_Store $root/arm64 $tmp/
    (cd $root/arm64 && CARGO_TARGET_DIR=$root/target/arm64-build cargo run --quiet --offline --release -p silica-arm64-convert -- $tmp >&2)
fi
[[ ${1:-} == arm64* ]] || find $tmp/crates $tmp/apps -name '*.rs' -not -path '*/silica-os/*' -not -path '*/silica-d3d/*' -not -path '*/silica-mac/*' -print0 |
    xargs -0 perl -pi -e 's{extern "system(-unwind)?"(?! /\* host \*/)}{extern "win64$1"}g; s{extern "C" /\* title \*/}{extern "win64"}g'
rsync -rlpc --delete $tmp/ $out/
echo $out
