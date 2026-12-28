#!/bin/sh
# Builds the test image of path B's stage 2 (docs/without-wine.md): a
# Windows x86-64 DLL that silica-mac runs natively under Rosetta.
#
#   tools/macos/native-test-pe.sh [OUT_DIR]   (default target/native-test)
#   cargo run -p silica-mac --target x86_64-apple-darwin --release -- \
#       test target/native-test/native-test.dll --crt <the game's folder> --minutes 60
#
# Each of its threads, until the deadline: implicit TLS (__declspec(thread),
# with an initial value from the image's template) and TlsAlloc slots, C++
# throws through three frames with destructors (catch by type, by base,
# rethrow), SEH on a null read and on RaiseException, whole-file reads with
# a checksum, and writes into memory the launcher guards (each faults once
# per guarding). C++ exceptions go through the game's own vcruntime140.dll,
# so --crt names the game's folder (outside the repository). The sources are
# kept here because the repository allows no C files.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$ROOT/target/native-test}
mkdir -p "$OUT/src"
OUT=$(cd "$OUT" && pwd)
LLVM=${LLVM_PREFIX:-/opt/homebrew/opt/llvm}
LLD=${LLD_PREFIX:-/opt/homebrew/opt/lld}

cat > "$OUT/src/nt.h" <<'EOF_NT_H'
#include <stdint.h>
/* Shared with apps/silica-mac/src/test.rs. */
typedef struct {
    volatile uint8_t *guarded;
    uint64_t guarded_size;
    const char *file;
    uint64_t file_sum;
    uint64_t deadline_ms;
    uint64_t threads;
} nt_api;
typedef struct {
    int64_t iterations, tls_ok, tls_bad, cxx_ok, cxx_bad, seh_ok, seh_bad, files_ok, files_bad, writes;
} nt_stats;
#ifdef __cplusplus
extern "C"
#endif
int nt_cxx(int how); /* 1 when the throw was caught right, its destructors run */
EOF_NT_H
cat > "$OUT/src/nt.c" <<'EOF_NT_C'
#include "nt.h"
typedef struct { uint32_t code, flags; void *rec; void *addr; uint32_t n; uint64_t info[15]; } EXREC;
typedef struct { EXREC *rec; uint8_t *ctx; } EXPTRS;
typedef uint32_t (*thread_start)(void *);
__declspec(dllimport) void *CreateThread(void *, uint64_t, thread_start, void *, uint32_t, uint32_t *);
__declspec(dllimport) uint32_t WaitForSingleObject(void *, uint32_t);
__declspec(dllimport) int CloseHandle(void *);
__declspec(dllimport) uint64_t GetTickCount64(void);
__declspec(dllimport) void *CreateFileA(const char *, uint32_t, uint32_t, void *, uint32_t, uint32_t, void *);
__declspec(dllimport) int ReadFile(void *, void *, uint32_t, uint32_t *, void *);
__declspec(dllimport) uint32_t TlsAlloc(void);
__declspec(dllimport) void *TlsGetValue(uint32_t);
__declspec(dllimport) int TlsSetValue(uint32_t, void *);
__declspec(dllimport) uint32_t GetCurrentThreadId(void);
__declspec(dllimport) void RaiseException(uint32_t, uint32_t, uint32_t, const uint64_t *);
int _fltused;
const void *type_info_vtable[2] __asm__("??_7type_info@@6B@") = {0, 0};

/* Implicit TLS without a C runtime: the directory the CRT's tlssup would give. */
__attribute__((section(".tls"))) char _tls_start = 0;
__attribute__((section(".tls$ZZZ"))) char _tls_end = 0;
uint32_t _tls_index = 0;
__attribute__((section(".CRT$XLA"))) void *__xl_a = 0;
__attribute__((section(".CRT$XLZ"))) void *__xl_z = 0;
typedef struct { uint64_t start, end, index, callbacks; uint32_t zero_fill, characteristics; } tls_dir;
const tls_dir _tls_used = {(uint64_t)&_tls_start, (uint64_t)&_tls_end, (uint64_t)&_tls_index, (uint64_t)(&__xl_a + 1), 0, 0};

__declspec(thread) uint64_t tl_value = 0x5eed;
__declspec(thread) uint64_t tl_zero;

static const nt_api *api;
static nt_stats *stats;
static uint32_t slot;

static int filter(EXPTRS *ep, uint32_t want) { return ep->rec->code == want ? 1 : 0; }
__declspec(noinline) static int read_at(uintptr_t a) { return *(volatile int *)a; }

static int seh_null(void) {
    int r = 0;
    __try { r = read_at(0x10); } __except (filter((EXPTRS *)_exception_info(), 0xc0000005)) { r = -1; }
    return r == -1;
}
static int seh_raise(void) {
    int r = 0;
    __try { uint64_t a[1] = {7}; RaiseException(0xe0001234, 0, 1, a); r = 1; }
    __except (filter((EXPTRS *)_exception_info(), 0xe0001234)) { r = -2; }
    return r == -2;
}

static uint64_t file_sum(const char *name, int *ok) {
    void *h = CreateFileA(name, 0x80000000u, 1, 0, 3, 0, 0);
    if (h == (void *)-1) { *ok = 0; return 0; }
    static __declspec(thread) uint8_t buf[65536];
    uint64_t s = 0xcbf29ce484222325ull;
    uint32_t n = 0;
    while (ReadFile(h, buf, sizeof buf, &n, 0) && n)
        for (uint32_t i = 0; i < n; i++) s = (s ^ buf[i]) * 0x100000001b3ull;
    CloseHandle(h);
    *ok = 1;
    return s;
}

static uint32_t worker(void *p) {
    uint64_t me = (uint64_t)(uintptr_t)p, i = 0;
    int first = tl_value == 0x5eed && tl_zero == 0;
    __atomic_fetch_add(first ? &stats->tls_ok : &stats->tls_bad, 1, __ATOMIC_RELAXED);
    TlsSetValue(slot, (void *)(uintptr_t)(me + 1));
    while (GetTickCount64() < api->deadline_ms) {
        tl_value = me * 1000003 + i;
        int cxx = nt_cxx((int)(i % 3));
        int tls = tl_value == me * 1000003 + i && TlsGetValue(slot) == (void *)(uintptr_t)(me + 1);
        int seh = (i & 7) ? 1 : seh_null() && seh_raise();
        __atomic_fetch_add(cxx ? &stats->cxx_ok : &stats->cxx_bad, 1, __ATOMIC_RELAXED);
        __atomic_fetch_add(tls ? &stats->tls_ok : &stats->tls_bad, 1, __ATOMIC_RELAXED);
        if (!(i & 7)) __atomic_fetch_add(seh ? &stats->seh_ok : &stats->seh_bad, 1, __ATOMIC_RELAXED);
        if (!(i & 255)) {
            int ok;
            uint64_t s = file_sum(api->file, &ok);
            __atomic_fetch_add(ok && s == api->file_sum ? &stats->files_ok : &stats->files_bad, 1, __ATOMIC_RELAXED);
        }
        /* A write into guarded memory: the launcher's fault handler unguards its 64 KiB block. */
        uint64_t at = (i * 0x10007 + me * 0x9e3779b9) % api->guarded_size;
        api->guarded[at] = (uint8_t)i;
        __atomic_fetch_add(&stats->writes, 1, __ATOMIC_RELAXED);
        __atomic_fetch_add(&stats->iterations, 1, __ATOMIC_RELAXED);
        i++;
    }
    return 0;
}

__declspec(dllexport) int nt_run(const nt_api *a, nt_stats *s) {
    api = a;
    stats = s;
    if (!slot) slot = TlsAlloc();
    void *h[64];
    uint64_t n = a->threads > 64 ? 64 : a->threads;
    for (uint64_t t = 0; t < n; t++) h[t] = CreateThread(0, 0, worker, (void *)(uintptr_t)t, 0, 0);
    for (uint64_t t = 0; t < n; t++) { WaitForSingleObject(h[t], 0xffffffffu); CloseHandle(h[t]); }
    return 0;
}
EOF_NT_C
cat > "$OUT/src/ntcxx.cpp" <<'EOF_NTCXX_CPP'
#include "nt.h"
static __declspec(thread) int dtors;
struct Guard { int id; Guard(int i) : id(i) {} ~Guard() { dtors += id; } };
struct Base { int code; };
struct Derived : Base { int extra; };
__declspec(noinline) static void level3(int how) {
    Guard g(100);
    if (how == 0) throw 42;
    Derived d; d.code = 7; d.extra = 8; throw d;
}
__declspec(noinline) static void level2(int how) { Guard g(10); level3(how); dtors += 1000; }
__declspec(noinline) static void level1(int how) { Guard g(1); level2(how); dtors += 1000; }
extern "C" int nt_cxx(int how) {
    dtors = 0;
    int r = -1;
    try {
        if (how == 2) {
            try { level1(0); } catch (int v) { r = v; throw; }
        } else {
            level1(how);
        }
    } catch (int v) {
        r = how == 1 ? -2 : v; /* 0: thrown, 2: rethrown from the inner catch */
    } catch (Base &b) {
        r = b.code * 100;
    } catch (...) {
        r = -3;
    }
    int want = how == 1 ? 700 : 42;
    return r == want && dtors == 111;
}
EOF_NTCXX_CPP
cat > "$OUT/src/vcruntime140.def" <<'EOF_DEF1'
LIBRARY vcruntime140.dll
EXPORTS
_CxxThrowException
__CxxFrameHandler3
__C_specific_handler
__std_terminate
memset
memcpy
EOF_DEF1
cat > "$OUT/src/kernel32.def" <<'EOF_DEF2'
LIBRARY kernel32.dll
EXPORTS
CreateThread
WaitForSingleObject
CloseHandle
GetTickCount64
CreateFileA
ReadFile
TlsAlloc
TlsGetValue
TlsSetValue
GetCurrentThreadId
RaiseException
EOF_DEF2
cd "$OUT/src"
"$LLVM/bin/llvm-dlltool" -m i386:x86-64 -d vcruntime140.def -l vcruntime140.lib
"$LLVM/bin/llvm-dlltool" -m i386:x86-64 -d kernel32.def -l kernel32.lib
cc() { "$LLVM/bin/clang" --target=x86_64-pc-windows-msvc -O2 -ffreestanding -fno-builtin "$@"; }
cc -fms-extensions -c nt.c -o nt.obj
"$LLVM/bin/clang++" --target=x86_64-pc-windows-msvc -O1 -ffreestanding -fno-builtin -fexceptions -fcxx-exceptions \
    -c ntcxx.cpp -o ntcxx.obj
"$LLD/bin/lld-link" /dll /nodefaultlib /noentry /machine:x64 /out:"$OUT/native-test.dll" nt.obj ntcxx.obj \
    vcruntime140.lib kernel32.lib
echo "$OUT/native-test.dll"
