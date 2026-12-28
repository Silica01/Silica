#!/bin/sh
# The test of docs/without-wine.md: window, keyboard, mouse, pads, Metal and sound in the signed loader, as ARM64
# with 4 KiB pages. Nothing of the game starts. A window opens for SECONDS (default 5) and takes the keyboard, and quiet
# tones play.
#
#   tools/macos/arm64-window-test.sh [SECONDS] [gpu]
#
# With `gpu` also silica-gpu's tests of the Metal bridge, MetalFX among them, in that same process: the test program is
# linked as the library the loader opens. The first build of it takes about two minutes.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
. "$ROOT/tools/macos/native-parts.sh"
FRAMEWORK=${NATIVE_LIB:?no signed loader or no CrossArchitecture.framework (tools/macos/native-parts.sh)}/external/CrossArchitecture.framework/Versions/A/CrossArchitecture
OUT=$ROOT/target/arm64-test
BRIDGE=$ROOT/target/metal-arm64
LLVM=${LLVM_PREFIX:-/opt/homebrew/opt/llvm}
LLD=${LLD_PREFIX:-/opt/homebrew/opt/lld}
[ -f "$BRIDGE/aarch64-unix/silica_metal.so" ] || { echo "no ARM64 Metal bridge in $BRIDGE (docs/without-wine.md)" >&2; exit 1; }
mkdir -p "$OUT/sound"

cat > "$OUT/sound/sound.c" <<'EOF_C'
#include <stdint.h>
int _fltused;
#define API __declspec(dllexport)
#define HOST __declspec(dllimport)
typedef struct { uint32_t a; uint16_t b, c; uint8_t d[8]; } Guid;
HOST int32_t CoCreateInstance(const Guid *, void *, uint32_t, const Guid *, void **);
HOST void *CreateEventA(void *, int, int, const char *);
HOST uint32_t WaitForSingleObject(void *, uint32_t);
HOST int CloseHandle(void *);

/* Method n of a COM object: the address is read from the object's own table, as the title's code reads it. */
#define M(o, n, type) ((type)(*(void ***)(o))[n])
typedef uint32_t (*Release)(void *);
static const Guid ENUMERATOR = {0xbcde0395, 0xe52f, 0x467c, {0x8e, 0x3d, 0xc4, 0x57, 0x92, 0x91, 0x69, 0x2e}};
static const Guid I_ENUMERATOR = {0xa95664d2, 0x9614, 0x4f35, {0xa7, 0x46, 0xde, 0x8d, 0xb6, 0x36, 0x17, 0xe6}};
static const Guid I_SPATIAL = {0xbbf8e066, 0xaaaa, 0x49be, {0x9a, 0x4d, 0xfd, 0x2a, 0x85, 0x8e, 0xa2, 0x7f}};
static const Guid I_STREAM = {0xbab5f473, 0xb423, 0x477b, {0x85, 0xf5, 0xb5, 0xa3, 0x32, 0xa0, 0x41, 0x53}};
#pragma pack(push, 1)
typedef struct { uint16_t tag, channels; uint32_t rate, bytes; uint16_t block, bits, extra; } Format;
#pragma pack(pop)
typedef struct { const Format *format; uint32_t mask, min, max; int32_t category; void *event, *notify; } Activation;
typedef struct { uint16_t kind, reserved[3]; uint32_t size; const void *data; } Blob;

/* 0, or the step that failed. `updates` of 10 ms: a quiet tone on the two front speakers. */
API int32_t s_play(uint32_t updates) {
    void *e = 0, *device = 0, *client = 0, *stream = 0, *front[2] = {0, 0};
    uint32_t mask = 0;
    if (CoCreateInstance(&ENUMERATOR, 0, 23, &I_ENUMERATOR, &e)) return 1;
    if (M(e, 4, int32_t (*)(void *, uint32_t, uint32_t, void **))(e, 0, 1, &device)) return 2;
    if (M(device, 3, int32_t (*)(void *, const Guid *, uint32_t, void *, void **))(device, &I_SPATIAL, 23, 0, &client)) return 3;
    if (M(client, 4, int32_t (*)(void *, uint32_t *))(client, &mask) || (mask & 6) != 6) return 4;
    Format f = {3, 1, 48000, 192000, 4, 32, 0};
    if (M(client, 8, int32_t (*)(void *, const Format *))(client, &f)) return 5;
    void *event = CreateEventA(0, 0, 0, 0);
    Activation a = {&f, 6, 0, 0, 0, event, 0};
    Blob b = {0x41, {0}, sizeof a, &a};
    if (M(client, 10, int32_t (*)(void *, const Blob *, const Guid *, void **))(client, &b, &I_STREAM, &stream)) return 6;
    for (int i = 0; i < 2; i++) {
        if (M(stream, 10, int32_t (*)(void *, uint32_t, void **))(stream, 2u << i, &front[i])) return 7;
        /* The volume is a float in the second register. */
        if (M(front[i], 8, int32_t (*)(void *, float))(front[i], 0.5f)) return 8;
    }
    if (M(stream, 5, int32_t (*)(void *))(stream)) return 9;
    /* A tone of 440 Hz without a sine function: each value from the two before it. */
    double now = 0, before = -0.0023038, turn = 1.9966832;
    for (uint32_t u = 0; u < updates; u++) {
        uint32_t dynamic = 1, frames = 0, bytes = 0;
        float *at[2];
        if (WaitForSingleObject(event, 1000)) return 10;
        if (M(stream, 8, int32_t (*)(void *, uint32_t *, uint32_t *))(stream, &dynamic, &frames) || dynamic || frames != 480) return 11;
        for (int i = 0; i < 2; i++)
            if (M(front[i], 3, int32_t (*)(void *, float **, uint32_t *))(front[i], &at[i], &bytes) || bytes != 1920) return 12;
        for (uint32_t n = 0; n < frames; n++) {
            double next = turn * now - before;
            before = now;
            now = next;
            at[0][n] = at[1][n] = (float)now;
        }
        if (M(stream, 9, int32_t (*)(void *))(stream)) return 13;
    }
    if (M(stream, 6, int32_t (*)(void *))(stream)) return 14;
    for (int i = 0; i < 2; i++) if (M(front[i], 2, Release)(front[i])) return 15;
    void *all[] = {stream, client, device, e};
    for (int i = 0; i < 4; i++) if (M(all[i], 2, Release)(all[i])) return 16;
    CloseHandle(event);
    return 0;
}
API void s_spin(const volatile uint32_t *go) { while (*go) for (volatile int i = 0; i < 1000; i++) {} }
EOF_C
cat > "$OUT/sound/host.def" <<'EOF_DEF'
LIBRARY kernel32.dll
EXPORTS
CoCreateInstance
CreateEventA
WaitForSingleObject
CloseHandle
EOF_DEF
(
    cd "$OUT/sound"
    "$LLVM/bin/llvm-dlltool" -m i386:x86-64 -d host.def -l host.lib
    "$LLVM/bin/clang" --target=x86_64-pc-windows-msvc -O2 -ffreestanding -fno-builtin -Wall -c sound.c -o sound.obj
    "$LLD/bin/lld-link" /dll /nodefaultlib /noentry /machine:x64 /out:"$OUT/sound-test.dll" sound.obj host.lib
) &
sound=$!
sh "$ROOT/tools/macos/arm64-lib.sh" > /dev/null
wait $sound

status=0
run() { perl -e 'alarm 60; exec @ARGV' "$OUT/lib/Silica.app/Contents/MacOS/wine" "$FRAMEWORK" "$@"; }
echo "== sound"
run sound "$OUT/sound-test.dll" || status=$?
echo "== window"
run window "$BRIDGE" "${1:-5}" || status=$?
[ "${2:-}" = gpu ] || exit $status

echo "== gpu"
GPU=$OUT/gpu
mkdir -p "$GPU/lib"
cat > "$GPU/start.c" <<'EOF_C'
/* The test program's `main` as the function the loader calls, with 4 KiB pages (silica_os::mem::small_pages). */
#include <mach-o/dyld.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
extern char ***_NSGetEnviron(void);
int main(int, char **);
int SetWindowPos(void) { return 0; } /* One test for Windows alone names it. */
__attribute__((visibility("default"), used)) void __wine_main(int argc, char **argv) {
    if (getpagesize() != 4096) {
        char path[4096];
        uint32_t size = sizeof path;
        posix_spawnattr_t a;
        if (getenv("SILICA_SMALL_PAGES_TRIED")) { fprintf(stderr, "no 4 KiB pages\n"); exit(97); }
        setenv("SILICA_SMALL_PAGES_TRIED", "1", 1);
        _NSGetExecutablePath(path, &size);
        posix_spawnattr_init(&a);
        posix_spawnattr_setflags(&a, 0x40 /* in place of this program */);
        posix_spawnattr_set_4k_page_size_np(&a);
        exit(posix_spawn(0, path, 0, &a, argv, *_NSGetEnviron()) ? 98 : 0);
    }
    exit(main(argc, argv));
}
EOF_C
/usr/bin/clang -arch arm64 -O1 -Wno-unguarded-availability-new -c "$GPU/start.c" -o "$GPU/start.o"
COPY=$(zsh "$ROOT/tools/macos/native-src.sh" arm64)
(
    cd "$COPY"
    export CARGO_TARGET_DIR="$ROOT/target/arm64-native" CARGO_PROFILE_TEST_OPT_LEVEL=2 CARGO_PROFILE_DEV_OPT_LEVEL=2 \
        CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
    cargo rustc --quiet --offline --target aarch64-apple-darwin -p silica-gpu --lib --profile test -- \
        -C link-arg=-dynamiclib -C link-arg="$GPU/start.o" -C link-arg=-Wl,-exported_symbol,___wine_main --emit link="$GPU/tests.dylib" 2> "$GPU/build.log"
) || { tail -30 "$GPU/build.log"; exit 1; }
[ -d "$GPU/lib/wine.app" ] || ditto "$OUT/lib/wine.app" "$GPU/lib/wine.app"
rm -f "$GPU/lib/ntdll.so"
cp "$GPU/tests.dylib" "$GPU/lib/ntdll.so"
codesign -f -s - "$GPU/lib/ntdll.so" 2> /dev/null
export SILICA_METAL_SO="$BRIDGE/aarch64-unix/silica_metal.so" SILICA_CACHE_DIR="$GPU/cache" \
    SILICA_MSC_LIB="${SILICA_MSC_LIB:-/usr/local/lib/libmetalirconverter.dylib}"
WINE=$GPU/lib/wine.app/Contents/MacOS/wine
# Each test in a process of its own: they share one device otherwise, and one that fails takes the others along.
"$WINE" --list 2> /dev/null | sed -n 's/^\(metal::.*\): test$/\1/p' > "$GPU/names"
xargs -P 3 -I{} sh -c 'perl -e "alarm 30; exec @ARGV" "$1" --exact "$2" > /dev/null 2>&1; echo "$? $2"' _ "$WINE" {} < "$GPU/names" 2> /dev/null | sort -k2 > "$GPU/results"
grep -v '^0 ' "$GPU/results" | sed 's/^[0-9]* /FAIL /' || true
echo "$(grep -c '^0 ' "$GPU/results") of $(wc -l < "$GPU/names" | tr -d ' ') tests of the Metal bridge passed"
for path in 0 1; do
    SILICA_METAL4_CMD=$path "$WINE" --exact --nocapture metal::tests::temporal_upscale_keeps_its_pace_at_the_titles_size 2>&1 |
        sed -n "s/^\[/MetalFX temporal (SILICA_METAL4_CMD=$path): [/p"
done
exit $status
