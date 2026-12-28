#!/bin/sh
# Stage 0 feasibility probes for running Silica without Wine (docs/without-wine.md).
# Each probe is an x86_64 macOS program run under Rosetta: no Wine, no game files.
#
#   tools/macos/no-wine-probe.sh p1|p2|p3|p4|p5|wine-p4
#
# p1   address space: what is free below 4 GiB and up to 1 TiB after the
#      frameworks a launcher loads, the reservations XMem needs, and code
#      run and patched on image and thunk pages (default and small __PAGEZERO)
# p2   Win64 code from a PE of ours (llvm clang + lld-link for the MSVC target)
#      calling us and called by us, TEB reads through gs: variant B (gs sites
#      rewritten to thunks) on 8 threads, variant A (gs = TSD and TEB) in a child
# p3   exceptions: the game's own vcruntime140.dll and vcruntime140_1.dll
#      (GAME_DIR) on our unwinder and dispatcher; C++ throw, catch by base,
#      rethrow, SEH on a fault and on RaiseException, __finally, throw cost
# p5   the Metal bridge without Wine: silica_metal.so loaded by a launcher of
#      ours with its own NSWindow, SILICA_METAL_HOST=2, a no-copy wrap, GPU
#      fill and copies, frames presented (needs the GUI session)
# wine-m0  Wine's own memory: a Windows program under Wine with the title's
#      builtin DLLs, 226 threads and a window, but nothing of ours (M0)
# p4   write faults by signal: cost per fault on 1 GiB of guarded 64 KiB blocks
#      (1 and 8 writer threads), and which store shapes Rosetta resumes after
#      the handler gives write access back
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${OUT:-$ROOT/target/no-wine-probe}
mkdir -p "$OUT/src"
OUT=$(cd "$OUT" && pwd)

# The sources (the repository allows no .c files; as in metal-host-probe.sh).
cat > "$OUT/src/p4.c" <<'EOF_P4_C'
// P4: guard-fault tracking by SIGSEGV/SIGBUS under Rosetta.
#define _DARWIN_C_SOURCE
#include <immintrin.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/ucontext.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define BLOCK 0x10000ull /* the guard granule of silica-gpu/src/watch.rs */

static uintptr_t region;
static size_t region_size;
static _Atomic uint64_t n_segv, n_bus, n_write_bit, n_no_write_bit;

static uint64_t now_ns(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW); }

static void on_fault(int sig, siginfo_t *si, void *ucv) {
    ucontext_t *uc = ucv;
    uintptr_t a = (uintptr_t)si->si_addr;
    if (a < region || a >= region + region_size) {
        signal(sig, SIG_DFL); /* not ours: let it crash */
        return;
    }
    /* x86 page-fault error code: bit 1 = write access. */
    if (uc->uc_mcontext->__es.__err & 2) n_write_bit++; else n_no_write_bit++;
    if (sig == SIGBUS) n_bus++; else n_segv++;
    uintptr_t b = a & ~(uintptr_t)(BLOCK - 1);
    mprotect((void *)b, BLOCK, PROT_READ | PROT_WRITE);
}

static void install(void) {
    struct sigaction sa = {0};
    sa.sa_sigaction = on_fault;
    sa.sa_flags = SA_SIGINFO | SA_NODEFER;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGSEGV, &sa, NULL);
    sigaction(SIGBUS, &sa, NULL);
}

/* ---- cost ---- */

typedef struct { int t, nt; size_t nblocks; uint64_t *lat; size_t n; } job_t;

static void *writer(void *p) {
    job_t *j = p;
    j->n = 0;
    for (size_t i = j->t; i < j->nblocks; i += j->nt) {
        volatile uint64_t *w = (uint64_t *)(region + i * BLOCK + 64);
        uint64_t t0 = now_ns();
        *w = i;
        j->lat[j->n++] = now_ns() - t0;
    }
    return NULL;
}

static int cmp_u64(const void *a, const void *b) {
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return x < y ? -1 : x > y;
}

static void cost(int nt) {
    size_t nblocks = region_size / BLOCK;
    uint64_t t0 = now_ns();
    for (size_t i = 0; i < nblocks; i++) mprotect((void *)(region + i * BLOCK), BLOCK, PROT_READ);
    double protect_us = (now_ns() - t0) / 1e3 / nblocks;

    uint64_t *all = calloc(nblocks, sizeof *all);
    job_t jobs[16];
    pthread_t th[16];
    size_t per = nblocks / nt + 1;
    uint64_t before = n_segv + n_bus;
    t0 = now_ns();
    for (int t = 0; t < nt; t++) {
        jobs[t] = (job_t){t, nt, nblocks, calloc(per, sizeof(uint64_t)), 0};
        pthread_create(&th[t], NULL, writer, &jobs[t]);
    }
    size_t n = 0;
    for (int t = 0; t < nt; t++) {
        pthread_join(th[t], NULL);
        memcpy(all + n, jobs[t].lat, jobs[t].n * sizeof(uint64_t));
        n += jobs[t].n;
        free(jobs[t].lat);
    }
    double wall_ms = (now_ns() - t0) / 1e6;
    uint64_t faults = n_segv + n_bus - before;
    qsort(all, n, sizeof *all, cmp_u64);
    double sum = 0;
    for (size_t i = 0; i < n; i++) sum += all[i];
    /* Every block must hold its value: the store resumed after the handler. */
    size_t bad = 0;
    for (size_t i = 0; i < nblocks; i++) bad += *(uint64_t *)(region + i * BLOCK + 64) != i;
    printf("cost %d thread%s: %zu faults over %zu blocks, fault median %.1f us, p99 %.1f us, mean %.1f us,"
           " max %.1f us; wall %.0f ms (%.1f us per fault); mprotect %.2f us a block; wrong values %zu\n",
           nt, nt == 1 ? "" : "s", (size_t)faults, nblocks, all[n / 2] / 1e3, all[n * 99 / 100] / 1e3,
           sum / n / 1e3, all[n - 1] / 1e3, wall_ms, wall_ms * 1e3 / (faults ? faults : 1), protect_us,
           bad);
    free(all);
}

/* ---- store shapes ---- */

typedef void (*store_fn)(void *dst, const void *src);

static void st_mov64(void *d, const void *s) {
    __asm__ volatile("movq (%1), %%rax\n\tmovq %%rax, (%0)" ::"r"(d), "r"(s) : "rax", "memory");
}
static void st_movups(void *d, const void *s) {
    __asm__ volatile("movups (%1), %%xmm0\n\tmovups %%xmm0, (%0)" ::"r"(d), "r"(s) : "xmm0", "memory");
}
static void st_vmovups256(void *d, const void *s) {
    __asm__ volatile("vmovups (%1), %%ymm0\n\tvmovups %%ymm0, (%0)\n\tvzeroupper" ::"r"(d), "r"(s)
                     : "xmm0", "memory");
}
static void st_halves256(void *d, const void *s) { /* the silica-loader/src/wide.rs trampoline form */
    __asm__ volatile("vmovups (%1), %%ymm0\n\tvmovups %%xmm0, (%0)\n\tvextractf128 $1, %%ymm0, 16(%0)\n\t"
                     "vzeroupper" ::"r"(d), "r"(s) : "xmm0", "memory");
}
static void st_vextractf128(void *d, const void *s) {
    __asm__ volatile("vmovups (%1), %%ymm0\n\tvextractf128 $1, %%ymm0, (%0)\n\tvzeroupper" ::"r"(d), "r"(s)
                     : "xmm0", "memory");
}
static void st_vpmaskmovd256(void *d, const void *s) {
    __asm__ volatile("vmovups (%1), %%ymm0\n\tvpcmpeqd %%ymm1, %%ymm1, %%ymm1\n\t"
                     "vpmaskmovd %%ymm0, %%ymm1, (%0)\n\tvzeroupper" ::"r"(d), "r"(s)
                     : "xmm0", "xmm1", "memory");
}
static void st_vpmaskmovd128(void *d, const void *s) {
    __asm__ volatile("movups (%1), %%xmm0\n\tvpcmpeqd %%xmm1, %%xmm1, %%xmm1\n\t"
                     "vpmaskmovd %%xmm0, %%xmm1, (%0)" ::"r"(d), "r"(s) : "xmm0", "xmm1", "memory");
}
static void st_vcvtps2ph(void *d, const void *s) {
    __asm__ volatile("vmovups (%1), %%ymm0\n\tvcvtps2ph $0, %%ymm0, (%0)\n\tvzeroupper" ::"r"(d), "r"(s)
                     : "xmm0", "memory");
}
static void st_rep_stosb(void *d, const void *s) {
    __asm__ volatile("movzbl (%1), %%eax\n\tmovq $32, %%rcx\n\tmovq %0, %%rdi\n\trep stosb" ::"r"(d), "r"(s)
                     : "rax", "rcx", "rdi", "memory");
}
static void st_lock_xadd(void *d, const void *s) {
    __asm__ volatile("movq (%1), %%rax\n\tlock xaddq %%rax, (%0)" ::"r"(d), "r"(s) : "rax", "memory");
}

typedef struct { const char *name; store_fn fn; size_t len; } shape_t;
static const shape_t shapes[] = {
    {"mov64", st_mov64, 8},
    {"movups128", st_movups, 16},
    {"vextractf128", st_vextractf128, 16},
    {"vmovups256", st_vmovups256, 32},
    {"halves256", st_halves256, 32},
    {"vpmaskmovd128", st_vpmaskmovd128, 16},
    {"vpmaskmovd256", st_vpmaskmovd256, 32},
    {"vcvtps2ph", st_vcvtps2ph, 16},
    {"rep_stosb", st_rep_stosb, 32},
    {"lock_xadd", st_lock_xadd, 8},
};

/* One shape at one place, in a child: a store Rosetta cannot resume hangs the process. */
static int shape_child(const shape_t *sh, int cross) {
    uint8_t src[32];
    for (int i = 0; i < 32; i++) src[i] = (uint8_t)(0x41 + i * 7);
    /* What the store writes, from the same instruction on zeroed plain memory. */
    uint8_t want[64];
    memset(want, 0, sizeof want);
    sh->fn(want, src);
    /* Two blocks: the first writable, the second guarded. */
    memset((void *)region, 0, 2 * BLOCK);
    mprotect((void *)(region + BLOCK), BLOCK, PROT_READ);
    uint8_t *d = (uint8_t *)(region + BLOCK + (cross ? -(intptr_t)(sh->len / 2) : 256));
    sh->fn(d, src);
    return memcmp(d, want, sh->len) ? 1 : 0;
}

static void shapes_run(void) {
    for (size_t i = 0; i < sizeof shapes / sizeof *shapes; i++) {
        printf("shape %-14s", shapes[i].name);
        for (int cross = 0; cross < 2; cross++) {
            fflush(stdout);
            pid_t pid = fork();
            if (pid == 0) _exit(shape_child(&shapes[i], cross));
            int st = 0, done = 0;
            for (int k = 0; k < 50 && !done; k++) {
                if (waitpid(pid, &st, WNOHANG) == pid) done = 1; else usleep(100000);
            }
            const char *r;
            if (!done) { kill(pid, SIGKILL); waitpid(pid, &st, 0); r = "HANG"; }
            else if (WIFSIGNALED(st)) r = "CRASH";
            else r = WEXITSTATUS(st) ? "WRONG" : "ok";
            printf("  %s %-5s", cross ? "across:" : "inside:", r);
        }
        printf("\n");
    }
}

int main(int argc, char **argv) {
    const char *what = argc > 1 ? argv[1] : "all";
    printf("page size %d; pid %d\n", getpagesize(), getpid());
    install();
    region_size = 1ull << 30;
    region = (uintptr_t)mmap(NULL, region_size, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE, -1, 0);
    if ((void *)region == MAP_FAILED) { perror("mmap"); return 1; }
    memset((void *)region, 1, region_size); /* resident, as title memory is */
    if (!strcmp(what, "all") || !strcmp(what, "cost")) {
        for (int round = 0; round < 2; round++) { cost(1); cost(8); }
        printf("signals: SIGSEGV %llu, SIGBUS %llu; write bit set %llu, not set %llu\n",
               (unsigned long long)n_segv, (unsigned long long)n_bus, (unsigned long long)n_write_bit,
               (unsigned long long)n_no_write_bit);
    }
    if (!strcmp(what, "all") || !strcmp(what, "shapes")) shapes_run();
    return 0;
}
EOF_P4_C
cat > "$OUT/src/p4w.c" <<'EOF_P4W_C'
// P4 under Wine, for the comparison: the same cost test with a vectored handler and VirtualProtect.
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define BLOCK 0x10000ull

static uintptr_t region;
static size_t region_size;
static volatile LONG64 n_faults;
static double tick_ns;

static uint64_t now_ns(void) {
    LARGE_INTEGER c;
    QueryPerformanceCounter(&c);
    return (uint64_t)(c.QuadPart * tick_ns);
}

static LONG CALLBACK on_fault(EXCEPTION_POINTERS *e) {
    EXCEPTION_RECORD *r = e->ExceptionRecord;
    if (r->ExceptionCode != EXCEPTION_ACCESS_VIOLATION || r->ExceptionInformation[0] != 1)
        return EXCEPTION_CONTINUE_SEARCH;
    uintptr_t a = (uintptr_t)r->ExceptionInformation[1];
    if (a < region || a >= region + region_size) return EXCEPTION_CONTINUE_SEARCH;
    DWORD old;
    VirtualProtect((void *)(a & ~(uintptr_t)(BLOCK - 1)), BLOCK, PAGE_READWRITE, &old);
    InterlockedIncrement64(&n_faults);
    return EXCEPTION_CONTINUE_EXECUTION;
}

typedef struct { int t, nt; size_t nblocks; uint64_t *lat; size_t n; } job_t;

static DWORD WINAPI writer(void *p) {
    job_t *j = p;
    j->n = 0;
    for (size_t i = j->t; i < j->nblocks; i += j->nt) {
        volatile uint64_t *w = (uint64_t *)(region + i * BLOCK + 64);
        uint64_t t0 = now_ns();
        *w = i;
        j->lat[j->n++] = now_ns() - t0;
    }
    return 0;
}

static int cmp_u64(const void *a, const void *b) {
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return x < y ? -1 : x > y;
}

static void cost(int nt) {
    size_t nblocks = region_size / BLOCK;
    DWORD old;
    uint64_t t0 = now_ns();
    for (size_t i = 0; i < nblocks; i++) VirtualProtect((void *)(region + i * BLOCK), BLOCK, PAGE_READONLY, &old);
    double protect_us = (now_ns() - t0) / 1e3 / nblocks;
    uint64_t *all = calloc(nblocks, sizeof *all);
    job_t jobs[16];
    HANDLE th[16];
    size_t per = nblocks / nt + 1;
    LONG64 before = n_faults;
    t0 = now_ns();
    for (int t = 0; t < nt; t++) {
        jobs[t] = (job_t){t, nt, nblocks, calloc(per, sizeof(uint64_t)), 0};
        th[t] = CreateThread(NULL, 0, writer, &jobs[t], 0, NULL);
    }
    WaitForMultipleObjects(nt, th, TRUE, INFINITE);
    double wall_ms = (now_ns() - t0) / 1e6;
    size_t n = 0;
    for (int t = 0; t < nt; t++) {
        memcpy(all + n, jobs[t].lat, jobs[t].n * sizeof(uint64_t));
        n += jobs[t].n;
        free(jobs[t].lat);
        CloseHandle(th[t]);
    }
    LONG64 faults = n_faults - before;
    qsort(all, n, sizeof *all, cmp_u64);
    double sum = 0;
    for (size_t i = 0; i < n; i++) sum += all[i];
    size_t bad = 0;
    for (size_t i = 0; i < nblocks; i++) bad += *(uint64_t *)(region + i * BLOCK + 64) != i;
    printf("wine cost %d thread%s: %lld faults over %zu blocks, fault median %.1f us, p99 %.1f us, mean %.1f us,"
           " max %.1f us; wall %.0f ms (%.1f us per fault); VirtualProtect %.2f us a block; wrong values %zu\n",
           nt, nt == 1 ? "" : "s", (long long)faults, nblocks, all[n / 2] / 1e3, all[n * 99 / 100] / 1e3,
           sum / n / 1e3, all[n - 1] / 1e3, wall_ms, wall_ms * 1e3 / (faults ? faults : 1), protect_us, bad);
    fflush(stdout);
    free(all);
}

int main(void) {
    LARGE_INTEGER f;
    QueryPerformanceFrequency(&f);
    tick_ns = 1e9 / (double)f.QuadPart;
    AddVectoredExceptionHandler(1, on_fault);
    region_size = 1ull << 30;
    region = (uintptr_t)VirtualAlloc(NULL, region_size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    if (!region) { printf("VirtualAlloc failed\n"); return 1; }
    memset((void *)region, 1, region_size);
    for (int round = 0; round < 2; round++) { cost(1); cost(8); }
    return 0;
}
EOF_P4W_C
cat > "$OUT/src/p1.c" <<'EOF_P1_C'
// P1: can an x86_64 macOS process under Rosetta hold what the title needs?
// The image and its DLLs are relocated (the loader maps the executable where
// there is room), so the fixed needs are XMem's (silica-hle/src/modules/xmem.rs,
// address_range): 32-bit memory below 4 GiB, and title memory between 4 GiB and
// 1 TiB (40 bits; the BVH builder refuses anything above). Plus thunk pages
// within +-2 GiB of the image (silica-loader/src/tls.rs, near_image), patched
// code on them, and all of it still true after AppKit and Metal are loaded.
#define _DARWIN_C_SOURCE
#include <dlfcn.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

#define GIB (1ull << 30)
#define TIB (1ull << 40)

typedef struct { uint64_t start, size; } run_t;

/* Free runs of [from, to), and the mapped bytes in it. */
static int free_runs(uint64_t from, uint64_t to, run_t *runs, int max, uint64_t *mapped) {
    int n = 0;
    uint64_t at = from, used = 0;
    for (;;) {
        mach_vm_address_t a = at;
        mach_vm_size_t s = 0;
        vm_region_basic_info_data_64_t info;
        mach_msg_type_number_t cnt = VM_REGION_BASIC_INFO_COUNT_64;
        mach_port_t obj;
        kern_return_t kr = mach_vm_region(mach_task_self(), &a, &s, VM_REGION_BASIC_INFO_64,
                                          (vm_region_info_t)&info, &cnt, &obj);
        uint64_t next = kr ? to : a;
        if (next > to) next = to;
        if (next > at && n < max) runs[n++] = (run_t){at, next - at};
        if (kr || a >= to) break;
        uint64_t end = a + s > to ? to : a + s;
        used += end - a;
        at = end;
    }
    *mapped = used;
    return n;
}

static void report(const char *when) {
    static run_t runs[4096];
    uint64_t mapped;
    printf("-- %s\n", when);
    struct { const char *name; uint64_t from, to; } spans[] = {
        {"below 4 GiB", 0, 4 * GIB}, {"4 GiB - 1 TiB", 4 * GIB, TIB}, {"1 TiB - 128 TiB", TIB, 128 * TIB}};
    for (int k = 0; k < 3; k++) {
        int n = free_runs(spans[k].from, spans[k].to, runs, 4096, &mapped);
        uint64_t free_total = 0, biggest = 0, big_at = 0;
        for (int i = 0; i < n; i++) {
            free_total += runs[i].size;
            if (runs[i].size > biggest) { biggest = runs[i].size; big_at = runs[i].start; }
        }
        printf("%-16s mapped %8.1f MiB, free %9.2f GiB in %d runs, biggest %9.2f GiB at %#llx\n",
               spans[k].name, mapped / 1048576.0, free_total / (double)GIB, n, biggest / (double)GIB,
               (unsigned long long)big_at);
    }
    /* What is mapped below 1 TiB, coalesced. */
    uint64_t at = 0;
    int shown = 0;
    for (;;) {
        mach_vm_address_t a = at;
        mach_vm_size_t s = 0;
        vm_region_basic_info_data_64_t info;
        mach_msg_type_number_t cnt = VM_REGION_BASIC_INFO_COUNT_64;
        mach_port_t obj;
        if (mach_vm_region(mach_task_self(), &a, &s, VM_REGION_BASIC_INFO_64, (vm_region_info_t)&info, &cnt, &obj))
            break;
        if (a >= TIB) break;
        uint64_t start = a, end = a + s;
        for (;;) { /* merge adjacent regions */
            mach_vm_address_t b = end;
            mach_vm_size_t t = 0;
            cnt = VM_REGION_BASIC_INFO_COUNT_64;
            if (mach_vm_region(mach_task_self(), &b, &t, VM_REGION_BASIC_INFO_64, (vm_region_info_t)&info, &cnt,
                               &obj) || b != end || b >= TIB)
                break;
            end = b + t;
        }
        if (shown++ < 24) {
            Dl_info dl;
            const char *who = dladdr((void *)start, &dl) && dl.dli_fname ? dl.dli_fname : "";
            printf("   mapped %#14llx - %#14llx  %10.1f MiB  %s\n", (unsigned long long)start,
                   (unsigned long long)end, (end - start) / 1048576.0, who);
        }
        at = end;
    }
}

static int reserve_at(uint64_t at, uint64_t size) {
    mach_vm_address_t a = at;
    kern_return_t kr = mach_vm_allocate(mach_task_self(), &a, size, VM_FLAGS_FIXED);
    if (kr == 0) mach_vm_protect(mach_task_self(), a, size, FALSE, VM_PROT_NONE);
    return kr;
}

/* Reservations as the HLE makes them: 32-bit memory below 4 GiB, the title's pools in 4 GiB - 1 TiB. */
static void reservations(void) {
    static run_t runs[4096];
    uint64_t mapped;
    int n = free_runs(0x10000, 4 * GIB, runs, 4096, &mapped);
    uint64_t low = 0;
    for (int i = 0; i < n; i++) {
        uint64_t s = (runs[i].start + 0xffff) & ~0xffffull, e = (runs[i].start + runs[i].size) & ~0xffffull;
        if (e > s && reserve_at(s, e - s) == 0) low += e - s;
    }
    printf("reserved below 4 GiB: %.2f GiB (the HLE's low guards keep all but 256 MiB for 32-bit requests)\n",
           low / (double)GIB);
    /* 4 GiB - 1 TiB: the title's pools; Wine's run had ~10 GiB committed at 0x100400000-0x1e0000000 and
       64 GiB-class reservations. Reserve 64 GiB pieces until full. */
    n = free_runs(4 * GIB, TIB, runs, 4096, &mapped);
    uint64_t mid = 0;
    int pieces = 0;
    for (int i = 0; i < n; i++) {
        uint64_t s = (runs[i].start + 0xffff) & ~0xffffull, e = (runs[i].start + runs[i].size) & ~0xffffull;
        while (s + 64 * GIB <= e && reserve_at(s, 64 * GIB) == 0) { mid += 64 * GIB; s += 64 * GIB; pieces++; }
    }
    printf("reserved 4 GiB - 1 TiB: %d pieces of 64 GiB = %.0f GiB\n", pieces, mid / (double)GIB);
}

/* An "image" with code, thunk pages next to it, rel32 calls between them, then a patch. */
typedef int (*fn_t)(void);

static int code_test(uint64_t image, const char *where) {
    const uint64_t size = 64ull << 20; /* 64 MiB "image" */
    mach_vm_address_t a = image;
    if (mach_vm_allocate(mach_task_self(), &a, size, VM_FLAGS_FIXED)) { printf("code %s: image refused\n", where); return 1; }
    mach_vm_protect(mach_task_self(), a, size, FALSE, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_EXECUTE);
    /* Thunk pages 1 GiB below and just above, as near_image searches. */
    uint64_t below = image - GIB, above = image + size;
    int ok = 1;
    uint64_t thunks[2] = {below, above};
    for (int t = 0; t < 2; t++) {
        mach_vm_address_t b = thunks[t];
        if (mach_vm_allocate(mach_task_self(), &b, 0x10000, VM_FLAGS_FIXED)) {
            printf("code %s: thunk page at %#llx refused\n", where, (unsigned long long)thunks[t]);
            return 1;
        }
        mach_vm_protect(mach_task_self(), b, 0x10000, FALSE, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_EXECUTE);
        uint8_t *th = (uint8_t *)b;
        /* mov eax, 42 + t; ret */
        th[0] = 0xb8; *(uint32_t *)(th + 1) = 42 + t; th[5] = 0xc3;
        uint8_t *site = (uint8_t *)(image + 0x1000 + t * 0x100000);
        /* call rel32 thunk; add eax, 1; ret */
        int64_t rel = (int64_t)(b - (uint64_t)(site + 5));
        site[0] = 0xe8; *(int32_t *)(site + 1) = (int32_t)rel;
        site[5] = 0x83; site[6] = 0xc0; site[7] = 0x01; site[8] = 0xc3;
        int r1 = ((fn_t)site)();
        /* Patch the thunk (as the loader patches title code) and run again. */
        *(uint32_t *)(th + 1) = 100 + t;
        int r2 = ((fn_t)site)();
        /* Patch the call site itself: mov eax, 7; ret */
        site[0] = 0xb8; *(uint32_t *)(site + 1) = 7; site[5] = 0xc3;
        int r3 = ((fn_t)site)();
        int good = r1 == 43 + t && r2 == 101 + t && r3 == 7;
        ok &= good;
        printf("code %s: image %#llx, thunk %s at %#llx: call %d, after thunk patch %d, after site patch %d: %s\n",
               where, (unsigned long long)image, t ? "above" : "below", (unsigned long long)b, r1, r2, r3,
               good ? "ok" : "WRONG");
    }
    return !ok;
}

int main(int argc, char **argv) {
    (void)argc; (void)argv;
    Dl_info self;
    dladdr((void *)main, &self);
    printf("page size %d; executable at %p\n", getpagesize(), self.dli_fbase);
    report("at start");
    /* Load what the launcher will: AppKit (the window), Metal and QuartzCore (the bridge, CALayerHost). */
    const char *fw[] = {"/System/Library/Frameworks/AppKit.framework/AppKit",
                        "/System/Library/Frameworks/Metal.framework/Metal",
                        "/System/Library/Frameworks/QuartzCore.framework/QuartzCore",
                        "/System/Library/Frameworks/GameController.framework/GameController",
                        "/System/Library/Frameworks/AudioToolbox.framework/AudioToolbox"};
    for (int i = 0; i < 5; i++)
        if (!dlopen(fw[i], RTLD_NOW)) printf("dlopen %s: %s\n", fw[i], dlerror());
    /* Some heap traffic, as Rust's start-up and the shader cache make. */
    for (int i = 0; i < 2000; i++) free(malloc(1 << (10 + i % 14)));
    void *big = malloc(512u << 20);
    memset(big, 1, 1 << 20);
    report("after AppKit, Metal, QuartzCore, GameController, AudioToolbox and 512 MiB of malloc");
    /* Code where the loader may put the image: high (as under Wine, 0x6fff...) and below 4 GiB. */
    int bad = 0;
    bad |= code_test(0x6fff00000000ull, "high");
    bad |= code_test(0xc0000000ull, "low");
    reservations();
    report("after the reservations");
    return bad;
}
EOF_P1_C
cat > "$OUT/src/peload.h" <<'EOF_PELOAD_H'
// A minimal PE mapper for the probes: sections, base relocations, imports by
// name through a resolver, exports, the entry point, and the rewrite of
// `mov r64, gs:[disp32]` into calls to thunks that read a TEB of ours
// (variant B of P2, as silica-loader/src/tls.rs does for gs:[0x58]).
#define _DARWIN_C_SOURCE
#include <fcntl.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/stat.h>
#include <unistd.h>

#define MSABI __attribute__((ms_abi))

typedef struct {
    char name[64];
    uint64_t base, size, image_base;
    uint32_t pdata_rva, pdata_size, entry_rva;
    int gs_patched, gs_other;
    const uint8_t *pdata_abs; /* a module of ours (P3's trampoline): its table, not at base + rva */
} module_t;
static module_t modules[32];
static int nmodules;

typedef void *(*resolver_t)(const char *dll, const char *sym);

static uint32_t rd32(const uint8_t *p) { uint32_t v; memcpy(&v, p, 4); return v; }
static uint16_t rd16(const uint8_t *p) { uint16_t v; memcpy(&v, p, 2); return v; }
static uint64_t rd64(const uint8_t *p) { uint64_t v; memcpy(&v, p, 8); return v; }

static void *rwx(size_t size) {
    mach_vm_address_t a = 0;
    if (mach_vm_allocate(mach_task_self(), &a, size, VM_FLAGS_ANYWHERE)) return NULL;
    mach_vm_protect(mach_task_self(), a, size, FALSE, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_EXECUTE);
    return (void *)a;
}

/* Unresolved imports: a stub that names the import and exits when called. */
static void unresolved_report(const char *what) {
    fprintf(stderr, "\nunresolved import called: %s\n", what);
    fflush(stderr);
    _exit(3);
}
static uint8_t *stub_area;
static size_t stub_used;
static char unresolved_names[4096];
static void *unresolved_stub(const char *dll, const char *sym) {
    if (!stub_area) stub_area = rwx(1 << 20);
    char *label = malloc(strlen(dll) + strlen(sym) + 2);
    sprintf(label, "%s!%s", dll, sym);
    if (strlen(unresolved_names) + strlen(label) + 3 < sizeof unresolved_names) {
        strcat(unresolved_names, " ");
        strcat(unresolved_names, label);
    }
    uint8_t *p = stub_area + stub_used;
    void *f = (void *)unresolved_report;
    p[0] = 0x48; p[1] = 0x83; p[2] = 0xe4; p[3] = 0xf0; /* and rsp, -16 */
    p[4] = 0x48; p[5] = 0xbf; memcpy(p + 6, &label, 8); /* mov rdi, label */
    p[14] = 0x48; p[15] = 0xb8; memcpy(p + 16, &f, 8); /* mov rax, report */
    p[24] = 0xff; p[25] = 0xd0; /* call rax */
    stub_used += 32;
    return p;
}

/* Variant B: the TEB pointer lives in a pthread key's TSD slot, gs:[teb_slot_off]. */
static uint32_t teb_slot_off;
static int patch_gs(uint8_t *text, size_t len, uint8_t **cursor, int *other) {
    int n = 0;
    for (size_t i = 0; i + 9 <= len; i++) {
        if (text[i] != 0x65) continue;
        uint8_t rex = text[i + 1];
        if ((rex & 0xfb) == 0x48 && text[i + 2] == 0x8b && (text[i + 3] & 0xc7) == 0x04 && text[i + 4] == 0x25) {
            int reg = ((text[i + 3] >> 3) & 7) | (rex & 4 ? 8 : 0);
            uint32_t disp = rd32(text + i + 5);
            uint8_t *t = *cursor, *start = t;
            uint8_t r = 0x48 | (reg & 8 ? 4 : 0);
            *t++ = 0x65; *t++ = r; *t++ = 0x8b; *t++ = 0x04 | (reg & 7) << 3; *t++ = 0x25;
            memcpy(t, &teb_slot_off, 4); t += 4;                      /* mov reg, gs:[slot] */
            *t++ = r | (reg & 8 ? 1 : 0); *t++ = 0x8b; *t++ = 0x80 | (reg & 7) << 3 | (reg & 7);
            if ((reg & 7) == 4) *t++ = 0x24;
            memcpy(t, &disp, 4); t += 4;                              /* mov reg, [reg + disp] */
            *t++ = 0xc3;
            int32_t rel = (int32_t)(start - (text + i + 5));
            text[i] = 0xe8; memcpy(text + i + 1, &rel, 4);            /* call thunk */
            text[i + 5] = 0x0f; text[i + 6] = 0x1f; text[i + 7] = 0x40; text[i + 8] = 0x00;
            *cursor = (uint8_t *)(((uintptr_t)t + 15) & ~(uintptr_t)15);
            n++;
            i += 8;
        } else if ((rex & 0xf0) == 0x40 || rex == 0x8b || rex == 0x89 || rex == 0x0f) {
            (*other)++; /* another gs-prefixed form: counted, left alone */
        }
    }
    return n;
}

static void *pe_export(module_t *m, const char *sym) {
    const uint8_t *b = (const uint8_t *)m->base;
    const uint8_t *nt = b + rd32(b + 0x3c), *opt = nt + 24;
    uint32_t rva = rd32(opt + 112), size = rd32(opt + 116);
    if (!rva) return NULL;
    const uint8_t *e = b + rva;
    uint32_t nnames = rd32(e + 24);
    const uint8_t *funcs = b + rd32(e + 28), *names = b + rd32(e + 32), *ords = b + rd32(e + 36);
    for (uint32_t i = 0; i < nnames; i++) {
        if (strcmp((const char *)b + rd32(names + 4 * i), sym)) continue;
        uint32_t f = rd32(funcs + 4 * rd16(ords + 2 * i));
        if (f >= rva && f < rva + size) return NULL; /* a forwarder */
        return (void *)(b + f);
    }
    return NULL;
}

static module_t *module_by_name(const char *dll) {
    for (int i = 0; i < nmodules; i++)
        if (!strcasecmp(modules[i].name, dll)) return &modules[i];
    return NULL;
}

static module_t *pe_load(const char *path, const char *name, resolver_t resolve, int patch) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) { perror(path); return NULL; }
    struct stat st;
    fstat(fd, &st);
    uint8_t *f = malloc(st.st_size);
    if (read(fd, f, st.st_size) != st.st_size) { perror("read"); return NULL; }
    close(fd);
    const uint8_t *nt = f + rd32(f + 0x3c);
    if (memcmp(nt, "PE\0\0", 4)) { fprintf(stderr, "%s: not a PE\n", path); return NULL; }
    const uint8_t *fh = nt + 4, *opt = nt + 24;
    uint16_t nsec = rd16(fh + 2), optsz = rd16(fh + 16);
    uint64_t image_base = rd64(opt + 24);
    uint32_t size_image = rd32(opt + 56), size_hdr = rd32(opt + 60);
    const uint64_t thunk_room = 1 << 20;
    uint8_t *b = rwx(size_image + thunk_room);
    memcpy(b, f, size_hdr);
    const uint8_t *sec = opt + optsz;
    for (int i = 0; i < nsec; i++, sec += 40) {
        uint32_t vs = rd32(sec + 8), va = rd32(sec + 12), raw = rd32(sec + 16), ptr = rd32(sec + 20);
        uint32_t n = vs && vs < raw ? vs : raw;
        if (n) memcpy(b + va, f + ptr, n);
    }
    /* Base relocations. */
    int64_t delta = (int64_t)((uint64_t)b - image_base);
    uint32_t rrva = rd32(opt + 112 + 8 * 5), rsize = rd32(opt + 116 + 8 * 5);
    for (uint32_t off = 0; off < rsize;) {
        const uint8_t *blk = b + rrva + off;
        uint32_t page = rd32(blk), bsize = rd32(blk + 4);
        if (!bsize) break;
        for (uint32_t k = 8; k + 2 <= bsize; k += 2) {
            uint16_t e = rd16(blk + k);
            if (e >> 12 == 10) {
                uint8_t *at = b + page + (e & 0xfff);
                uint64_t v = rd64(at) + delta;
                memcpy(at, &v, 8);
            }
        }
        off += bsize;
    }
    module_t *m = &modules[nmodules++];
    memset(m, 0, sizeof *m);
    snprintf(m->name, sizeof m->name, "%s", name);
    m->base = (uint64_t)b;
    m->size = size_image;
    m->image_base = image_base;
    m->entry_rva = rd32(opt + 16);
    m->pdata_rva = rd32(opt + 112 + 8 * 3);
    m->pdata_size = rd32(opt + 116 + 8 * 3);
    /* Imports. */
    uint32_t irva = rd32(opt + 112 + 8 * 1);
    for (const uint8_t *d = b + irva; irva && rd32(d + 12); d += 20) {
        const char *dll = (const char *)b + rd32(d + 12);
        uint32_t oft = rd32(d) ? rd32(d) : rd32(d + 16), ft = rd32(d + 16);
        for (int k = 0;; k++) {
            uint64_t v = rd64(b + oft + 8 * k);
            if (!v) break;
            char ord[16];
            const char *sym = (const char *)b + (v & 0x7fffffff) + 2;
            if (v >> 63) { snprintf(ord, sizeof ord, "#%u", (unsigned)(v & 0xffff)); sym = ord; }
            void *p = resolve ? resolve(dll, sym) : NULL;
            if (!p) {
                module_t *other = module_by_name(dll);
                if (other) p = pe_export(other, sym);
            }
            if (!p) p = unresolved_stub(dll, sym);
            memcpy(b + ft + 8 * k, &p, 8);
        }
    }
    if (patch) {
        uint8_t *cursor = b + size_image;
        sec = opt + optsz;
        for (int i = 0; i < nsec; i++, sec += 40)
            if (rd32(sec + 36) & 0x20000000)
                m->gs_patched += patch_gs(b + rd32(sec + 12), rd32(sec + 8), &cursor, &m->gs_other);
    }
    free(f);
    return m;
}

typedef int MSABI dllmain_t(void *, uint32_t, void *);
static int pe_attach(module_t *m) {
    if (!m->entry_rva) return 1;
    return ((dllmain_t *)(m->base + m->entry_rva))((void *)m->base, 1, NULL);
}
EOF_PELOAD_H
cat > "$OUT/src/p2pe.c" <<'EOF_P2PE_C'
// P2's test PE (x86_64-pc-windows-msvc, no imports): Win64 calls both ways and TEB reads through gs.
#include <stdint.h>
int _fltused;
typedef float v4 __attribute__((vector_size(16)));
typedef struct { int64_t a, b, c; } big_t;
typedef struct {
    int64_t (*cb6)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t);
    double (*cbf)(double, float, double, float, double, int64_t, v4 *);
    int64_t (*cbbig)(big_t, int64_t);
    int64_t (*cbcb)(int64_t (*)(int64_t), int64_t);
} api_t;

static uint64_t gs30(void) { uint64_t v; __asm__ volatile("movq %%gs:0x30, %0" : "=r"(v)); return v; }
static uint64_t gs58(void) { uint64_t v; __asm__ volatile("movq %%gs:0x58, %0" : "=r"(v)); return v; }
static uint64_t gs10(void) { uint64_t v; __asm__ volatile("movq %%gs:0x10, %0" : "=r"(v)); return v; }

__declspec(dllexport) int64_t pe_inc(int64_t x) { return x + 1; }

__declspec(dllexport) int64_t pe_sum7(int64_t a, double b, int64_t c, float d, v4 *e, int64_t f, double g) {
    return a + c * 3 + f * 5 + (int64_t)(b * 7 + d * 11 + g * 13) +
           (int64_t)((*e)[0] + (*e)[1] * 2 + (*e)[2] * 3 + (*e)[3] * 4);
}

__declspec(dllexport) int64_t pe_calls(const api_t *api) {
    v4 g = {1, 2, 3, 4};
    double keep = 0.25; /* lives across the calls, in a callee-saved xmm if the compiler likes */
    int64_t r = api->cb6(10, 1, 2, 3, 4, 5);
    double d = api->cbf(1.5, 2.5f, 3.5, 4.5f, 5.5, 6, &g);
    big_t s = {1, 2, 3};
    int64_t b = api->cbbig(s, 4);
    int64_t c = api->cbcb(pe_inc, 41);
    return r + (int64_t)(d * 2) + b + c + (int64_t)(keep * 4);
}

__declspec(dllexport) void pe_teb(uint64_t *out) {
    out[0] = gs30();
    out[1] = gs58();
    out[2] = gs10();
}

__declspec(dllexport) int64_t pe_round(const api_t *api, int64_t i, uint64_t *out) {
    int64_t r = api->cb6(i, 1, 2, 3, 4, 5);
    out[0] = gs30();
    out[1] = gs58();
    return r;
}
EOF_P2PE_C
cat > "$OUT/src/p2host.c" <<'EOF_P2HOST_C'
// P2: Win64 code in a macOS x86_64 process under Rosetta, calling us and called by us, with a TEB.
#include "peload.h"
#include <errno.h>
#include <signal.h>
#include <sys/wait.h>
#include <time.h>

typedef float v4 __attribute__((vector_size(16)));
typedef struct { int64_t a, b, c; } big_t;
typedef int64_t MSABI cb6_t(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t);
typedef double MSABI cbf_t(double, float, double, float, double, int64_t, v4 *);
typedef int64_t MSABI cbbig_t(big_t, int64_t);
typedef int64_t MSABI inc_t(int64_t);
typedef int64_t MSABI cbcb_t(inc_t *, int64_t);
typedef struct { cb6_t *cb6; cbf_t *cbf; cbbig_t *cbbig; cbcb_t *cbcb; } api_t;
typedef int64_t MSABI sum7_t(int64_t, double, int64_t, float, v4 *, int64_t, double);
typedef int64_t MSABI calls_t(const api_t *);
typedef void MSABI teb_t(uint64_t *);
typedef int64_t MSABI round_t(const api_t *, int64_t, uint64_t *);

static _Atomic long bad_args;
static MSABI int64_t h_cb6(int64_t a, int64_t b, int64_t c, int64_t d, int64_t e, int64_t f) {
    if (b != 1 || c != 2 || d != 3 || e != 4 || f != 5) bad_args++;
    return a + b + c + d + e + f;
}
static MSABI double h_cbf(double a, float b, double c, float d, double e, int64_t f, v4 *g) {
    char buf[64]; /* a SysV call that may clobber xmm6-15 and rsi/rdi, which Win64 callers keep */
    snprintf(buf, sizeof buf, "%f %f", a, (double)b);
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + (*g)[0] + (*g)[1] * 2 + (*g)[2] * 3 + (*g)[3] * 4;
}
static MSABI int64_t h_cbbig(big_t s, int64_t x) { return s.a + s.b * 10 + s.c * 100 + x * 1000; }
static MSABI int64_t h_cbcb(inc_t *fn, int64_t x) { return fn(x) * 2; }
static const api_t api = {h_cb6, h_cbf, h_cbbig, h_cbcb};

static pthread_key_t teb_key;
static round_t *pe_round_fn;
static teb_t *pe_teb_fn;
static long per_thread = 1250000;

typedef struct { uint64_t *teb; long bad; double ns; } tres_t;

static uint64_t *new_teb(void) {
    uint64_t *teb = calloc(0x2000, 1);
    teb[0x30 / 8] = (uint64_t)teb;               /* Self */
    teb[0x58 / 8] = (uint64_t)calloc(64, 8);     /* ThreadLocalStoragePointer */
    teb[0x10 / 8] = (uint64_t)pthread_get_stackaddr_np(pthread_self()) - pthread_get_stacksize_np(pthread_self());
    teb[0x08 / 8] = (uint64_t)pthread_get_stackaddr_np(pthread_self()); /* StackBase */
    teb[0x48 / 8] = (uint64_t)pthread_mach_thread_np(pthread_self()); /* ClientId.UniqueThread */
    return teb;
}

static void *stress(void *p) {
    tres_t *r = p;
    r->teb = new_teb();
    pthread_setspecific(teb_key, r->teb);
    uint64_t out[2];
    uint64_t t0 = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    for (long i = 0; i < per_thread; i++) {
        int64_t v = pe_round_fn(&api, i, out);
        if (v != i + 15 || out[0] != (uint64_t)r->teb || out[1] != r->teb[0x58 / 8]) r->bad++;
        if ((i & 1023) == 0) free(malloc(64 + (i & 4095))); /* libsystem's TSD in between */
    }
    r->ns = (double)(clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - t0) / per_thread;
    return NULL;
}

/* Variant A: gs = one block that is both libsystem's TSD and the TEB. */
extern void _thread_set_tsd_base(void *);
static int variant_a_child(void) {
    uint64_t *blk = calloc(0x2000, 1);
    for (int i = 0; i < 0x1000 / 8; i++) {
        uint64_t v, off = i * 8;
        __asm__ volatile("movq %%gs:(%1), %0" : "=r"(v) : "r"(off));
        blk[i] = v;
    }
    uint64_t *tsd_copy = malloc(0x1000);
    memcpy(tsd_copy, blk, 0x1000);
    /* The TEB fields the title reads, over libsystem's slots 1, 2, 6, 11, 13. */
    uint64_t *teb = new_teb();
    int fields[] = {0x08, 0x10, 0x30, 0x48, 0x58, 0x68};
    printf("variant A: libsystem slots under the TEB fields:");
    for (int k = 0; k < 6; k++) printf(" %#x=%#llx", fields[k], (unsigned long long)blk[fields[k] / 8]);
    printf("\n");
    blk[0x08 / 8] = teb[0x08 / 8];
    blk[0x10 / 8] = teb[0x10 / 8];
    blk[0x30 / 8] = (uint64_t)blk;
    blk[0x48 / 8] = teb[0x48 / 8];
    blk[0x58 / 8] = teb[0x58 / 8];
    blk[0x68 / 8] = 0;
    fflush(stdout);
    _thread_set_tsd_base(blk);
    uint64_t out[3];
    pe_teb_fn(out);
    int ok_gs = out[0] == (uint64_t)blk && out[1] == teb[0x58 / 8] && out[2] == teb[0x10 / 8];
    void *m = malloc(100);
    free(m);
    int fd = open("/nonexistent/x", O_RDONLY);
    int e = errno;
    char buf[64];
    snprintf(buf, sizeof buf, "%d", 42);
    mach_port_t self = mach_thread_self();
    struct task_basic_info ti;
    mach_msg_type_number_t cnt = TASK_BASIC_INFO_COUNT;
    kern_return_t kr = task_info(mach_task_self(), TASK_BASIC_INFO, (task_info_t)&ti, &cnt);
    int intact = blk[0x08 / 8] == teb[0x08 / 8] && blk[0x10 / 8] == teb[0x10 / 8] && blk[0x30 / 8] == (uint64_t)blk &&
                 blk[0x58 / 8] == teb[0x58 / 8];
    char line[256];
    snprintf(line, sizeof line,
             "variant A: gs reads %s; open() errno %d (want %d, fd %d); task_info kr %d; thread port %u;"
             " TEB fields after libsystem %s\n",
             ok_gs ? "ok" : "WRONG", e, ENOENT, fd, kr, self, intact ? "intact" : "OVERWRITTEN");
    write(1, line, strlen(line));
    (void)tsd_copy;
    _exit(ok_gs && e == ENOENT && kr == 0 && intact ? 0 : 1);
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    pthread_key_create(&teb_key, NULL);
    teb_slot_off = (uint32_t)teb_key * 8;
    module_t *pb = pe_load(argv[1], "p2pe.dll", NULL, 1);
    if (!pb) return 1;
    printf("p2pe.dll at %#llx: %d gs sites rewritten, %d other gs forms; TEB pointer at gs:%#x (key %lu)\n",
           (unsigned long long)pb->base, pb->gs_patched, pb->gs_other, teb_slot_off, (unsigned long)teb_key);
    sum7_t *sum7 = pe_export(pb, "pe_sum7");
    calls_t *calls = pe_export(pb, "pe_calls");
    pe_round_fn = pe_export(pb, "pe_round");
    v4 e = {1, 2, 3, 4};
    int64_t s = sum7(1, 2.0, 3, 4.0f, &e, 6, 7.0);
    int64_t c = calls(&api);
    printf("us -> Win64, 7 args (ints, double, float, __m128 by reference): %lld (want 219) %s\n", (long long)s,
           s == 219 ? "ok" : "WRONG");
    printf("Win64 -> us: 6 ints, mixed floats + __m128*, 24-byte struct by value, callback back in: %lld (want 4688)"
           " %s; bad args %ld\n", (long long)c, c == 4688 ? "ok" : "WRONG", (long)bad_args);
    /* Variant B under load: 8 threads, each its own TEB. */
    tres_t r[8] = {0};
    pthread_t th[8];
    for (int t = 0; t < 8; t++) pthread_create(&th[t], NULL, stress, &r[t]);
    long bad = 0;
    double ns = 0;
    for (int t = 0; t < 8; t++) { pthread_join(th[t], NULL); bad += r[t].bad; ns += r[t].ns / 8; }
    printf("variant B: %ld round trips on 8 threads (call into Win64, callback out, 2 TEB reads): %ld wrong,"
           " %.1f ns each\n", per_thread * 8, bad, ns);
    /* Variant A in a child: it may break libsystem. */
    module_t *pa = pe_load(argv[1], "p2pe-unpatched.dll", NULL, 0);
    pe_teb_fn = pe_export(pa, "pe_teb");
    fflush(stdout);
    pid_t pid = fork();
    if (pid == 0) {
        pthread_t t;
        pthread_create(&t, NULL, (void *(*)(void *))variant_a_child, NULL);
        pthread_join(t, NULL);
        _exit(9);
    }
    int st = 0, done = 0;
    for (int k = 0; k < 50 && !done; k++) {
        if (waitpid(pid, &st, WNOHANG) == pid) done = 1; else usleep(100000);
    }
    if (!done) { kill(pid, SIGKILL); waitpid(pid, &st, 0); printf("variant A: HANG\n"); }
    else if (WIFSIGNALED(st)) printf("variant A: CRASH (signal %d)\n", WTERMSIG(st));
    else printf("variant A: %s\n", WEXITSTATUS(st) ? "FAILED" : "passed");
    return 0;
}
EOF_P2HOST_C
cat > "$OUT/src/p5.m" <<'EOF_P5_M'
// P5: the Metal bridge without Wine. A launcher of ours loads silica_metal.so
// (built by metal-bridge.sh), gives it the window table winemac.drv gives it
// under Wine (macdrv_functions), and calls its entries directly instead of
// through __wine_unix_call. With SILICA_METAL_HOST=2 the library starts the
// arm64 host, which shows the frames through CALayerHost in our NSWindow.
#import <Cocoa/Cocoa.h>
#import <QuartzCore/CAMetalLayer.h>
#import <Metal/Metal.h>
#include <dlfcn.h>
#include <stdint.h>
#include <sys/mman.h>
#include <time.h>

typedef uint64_t u64;
typedef uint32_t (*entry_t)(void *);
static const void **funcs;
static uint32_t call(int e, void *a) { return ((entry_t)funcs[e])(a); }

/* The table winemac.drv exports for D3DMetal; the library reads its first ten entries. */
struct macdrv_functions {
    void (*init_display_devices)(int);
    void *(*get_win_data)(void *hwnd);
    void (*release_win_data)(void *data);
    void *(*get_cocoa_window)(void *hwnd, int require_on_screen);
    void *(*create_metal_device)(void);
    void (*release_metal_device)(void *device);
    void *(*view_create_metal_view)(void *view, void *device);
    void *(*view_get_metal_layer)(void *metal_view);
    void (*view_release_metal_view)(void *metal_view);
    void (*on_main_thread)(dispatch_block_t block);
};
static NSWindow *window;
static char win_data[64]; /* client_cocoa_view at offset 24, as winemac's */
static void on_main(dispatch_block_t b) {
    if ([NSThread isMainThread]) b(); else dispatch_sync(dispatch_get_main_queue(), b);
}
static void *get_win_data(void *hwnd) { (void)hwnd; return win_data; }
static void release_win_data(void *d) { (void)d; }
static void *create_metal_view(void *view, void *device) {
    __block CAMetalLayer *l = nil;
    on_main(^{
        NSView *v = (__bridge NSView *)view;
        l = [CAMetalLayer layer];
        l.device = (__bridge id<MTLDevice>)device;
        l.frame = v.bounds;
        l.contentsScale = window.backingScaleFactor;
        l.drawableSize = CGSizeMake(v.bounds.size.width * l.contentsScale, v.bounds.size.height * l.contentsScale);
        l.autoresizingMask = kCALayerWidthSizable | kCALayerHeightSizable;
        [v.layer addSublayer:l];
    });
    return (__bridge_retained void *)l;
}
static void *get_metal_layer(void *mv) { return mv; }
static void release_metal_view(void *mv) { (void)mv; }
__attribute__((visibility("default"))) struct macdrv_functions macdrv_functions = {
    NULL, get_win_data, release_win_data, NULL, NULL, NULL, create_metal_view, get_metal_layer, release_metal_view,
    on_main};

/* The library's argument structs (metal-bridge.sh), only 64-bit words and byte arrays. */
struct init_args { u64 abi, ok, completion, errors, gpu_ns, max_buffer, working_set, unified, max_samplers, physical_memory; char name[64]; char err[128]; };
struct layer_args { u64 hwnd, ok, width, height; char err[128]; };
struct present_args { u64 frame, refit, texture, overlay, ok, width, height, cpu_ns, waited_ns, hold_made, hold_of; };
struct wrap_args { u64 va, len, ok, handle, gpu; };
struct submit_args { u64 stream, words, ok, serial, bad; };
struct wait_args { u64 serial, timeout_ms, done; };
struct texture_args { u64 type, format, width, height, depth, layers, levels, samples, usage, storage, exclusive, ok, handle, resource_id, bytes, heap; };
struct region_args { u64 texture, write, level, slice, x, y, z, width, height, depth, memory, row_bytes, image_bytes, ok; };
enum { E_INIT = 0, E_NOP = 1, E_LAYER = 2, E_PRESENT = 3, E_WRAP = 4, E_SUBMIT = 7, E_WAIT = 8, E_TEXTURE = 9, E_REGION = 11 };
enum { K_BARRIER = 2, K_COPY = 3, K_FILL = 4 };
#define REC(k, len) ((u64)(k) | (u64)(len) << 16)

static u64 now_ns(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW); }
static int failures;
#define CHECK(c, ...) do { int ok_ = (c); printf("%s: ", ok_ ? "ok" : "FAILED"); printf(__VA_ARGS__); printf("\n"); fflush(stdout); if (!ok_) failures++; } while (0)

static void run(const char *lib) {
    void *h = dlopen(lib, RTLD_NOW);
    if (!h) { printf("FAILED: dlopen %s: %s\n", lib, dlerror()); failures++; return; }
    funcs = dlsym(h, "__wine_unix_call_funcs");
    CHECK(funcs != NULL, "silica_metal.so loaded with dlopen, its entry table found");
    if (!funcs) return;
    struct init_args ia = {.abi = BRIDGE_ABI};
    call(E_INIT, &ia);
    CHECK(ia.ok, "init: %s, %llu MiB working set%s%s", ia.name, ia.working_set >> 20, ia.err[0] ? ", " : "", ia.err);
    if (!ia.ok) return;
    u64 t0 = now_ns();
    for (int i = 0; i < 100000; i++) call(E_NOP, NULL);
    printf("an entry call, direct: %.1f ns (under Wine it goes through __wine_unix_call)\n", (now_ns() - t0) / 1e5);
    struct layer_args la = {.hwnd = 1};
    call(E_LAYER, &la);
    CHECK(la.ok, "layer on our NSWindow: %llux%llu%s%s", la.width, la.height, la.err[0] ? ", " : "", la.err);

    /* Title-like memory: plain mmap, wrapped without a copy. */
    const u64 size = 64ull << 20, mib = 1 << 20;
    uint8_t *mem = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE, -1, 0);
    for (u64 i = 0; i < size; i++) mem[i] = (uint8_t)(i * 7 + 3);
    struct wrap_args wa = {.va = (u64)mem, .len = size};
    call(E_WRAP, &wa);
    CHECK(wa.ok, "wrap of 64 MiB of mmap memory without a copy: GPU address %#llx", wa.gpu);
    if (!wa.ok) return;
    u64 stream[] = {REC(K_FILL, 5), wa.handle, 0, mib, 0xab,
                    REC(K_BARRIER, 1),
                    REC(K_COPY, 6), wa.handle, 0, wa.handle, 32 * mib, mib,
                    REC(K_COPY, 6), wa.handle, 2 * mib, wa.handle, 40 * mib, mib};
    struct submit_args sa = {.stream = (u64)stream, .words = sizeof stream / 8};
    call(E_SUBMIT, &sa);
    struct wait_args wt = {.serial = sa.serial, .timeout_ms = 5000};
    call(E_WAIT, &wt);
    int fill_ok = 1, copy_ok = 1, cpu_ok = 1;
    for (u64 i = 0; i < mib; i++) {
        fill_ok &= mem[i] == 0xab && mem[32 * mib + i] == 0xab;
        copy_ok &= mem[40 * mib + i] == (uint8_t)((2 * mib + i) * 7 + 3);
    }
    for (u64 i = mib; i < 2 * mib; i++) cpu_ok &= mem[i] == (uint8_t)(i * 7 + 3);
    CHECK(sa.ok && wt.done && fill_ok && copy_ok && cpu_ok,
          "GPU fill and copies on the wrapped memory (submit ok %llu, serial %llu done %llu): the CPU sees the GPU's"
          " writes %s, the GPU sees the CPU's %s, memory around untouched %s",
          sa.ok, sa.serial, wt.done, fill_ok ? "yes" : "NO", copy_ok ? "yes" : "NO", cpu_ok ? "yes" : "NO");

    /* The picture: a texture filled from the CPU, presented for 3 s. */
    const u64 w = 640, hgt = 360;
    struct texture_args ta = {.type = MTLTextureType2D, .format = MTLPixelFormatBGRA8Unorm, .width = w, .height = hgt,
                              .usage = MTLTextureUsageShaderRead, .storage = MTLStorageModeShared};
    call(E_TEXTURE, &ta);
    CHECK(ta.ok, "texture made (handle %#llx)", ta.handle);
    uint32_t *px = malloc(w * hgt * 4);
    u64 presented = 0, frames = 0, pw = 0, ph = 0;
    t0 = now_ns();
    for (u64 f = 0; now_ns() - t0 < 3000000000ull; f++) {
        for (u64 y = 0; y < hgt; y++)
            for (u64 x = 0; x < w; x++) {
                int bar = ((x + f * 8) % w) < 40;
                px[y * w + x] = bar ? 0xffffffff : 0xff000000 | (uint32_t)(x * 255 / w) << 16 | (uint32_t)(y * 255 / hgt) << 8 | 0x60;
            }
        struct region_args ra = {.texture = ta.handle, .write = 1, .width = w, .height = hgt, .depth = 1,
                                 .memory = (u64)px, .row_bytes = w * 4, .image_bytes = w * hgt * 4};
        call(E_REGION, &ra);
        struct present_args pa = {.frame = f + 1, .refit = f == 0, .texture = ta.handle};
        call(E_PRESENT, &pa);
        presented += pa.ok;
        pw = pa.width, ph = pa.height;
        frames++;
        if (f == 45) system("screencapture -x -o -l \"$P5_WINDOW\" \"$P5_SHOT\" 2>/dev/null");
        usleep(16000);
    }
    CHECK(presented == frames && frames > 0, "%llu of %llu frames presented into our window (%llux%llu)", presented,
          frames, pw, ph);
}

@interface Delegate : NSObject <NSApplicationDelegate>
@property const char *lib;
@end
@implementation Delegate
- (void)applicationDidFinishLaunching:(NSNotification *)n {
    (void)n;
    window = [[NSWindow alloc] initWithContentRect:NSMakeRect(200, 200, 640, 360)
                                         styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
                                           backing:NSBackingStoreBuffered
                                             defer:NO];
    window.title = @"no-wine probe P5";
    window.contentView.wantsLayer = YES;
    *(void **)(win_data + 24) = (__bridge void *)window.contentView;
    [window makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];
    char id[32];
    snprintf(id, sizeof id, "%ld", (long)window.windowNumber);
    setenv("P5_WINDOW", id, 1);
    const char *lib = self.lib;
    [NSThread detachNewThreadWithBlock:^{
        run(lib);
        printf("%s\n", failures ? "P5: FAILED" : "P5: passed");
        fflush(stdout);
        exit(failures ? 1 : 0);
    }];
}
@end

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        Delegate *d = [Delegate new];
        d.lib = argv[1];
        NSApp.delegate = d;
        [NSApp run];
    }
    return 0;
}
EOF_P5_M
cat > "$OUT/src/p3cxx.cpp" <<'EOF_P3CXX_CPP'
// P3's C++ half (x86_64-pc-windows-msvc, MSVC C++ ABI, __CxxFrameHandler3 of the game's vcruntime140.dll).
static int dtors;
struct Guard {
    int id;
    Guard(int i) : id(i) {}
    ~Guard() { dtors += id; }
};
struct Base { int code; };
struct Derived : Base { int extra; };

__declspec(noinline) static void level3(int how) {
    Guard g(100);
    if (how == 0) throw 42;
    if (how == 1) { Derived d; d.code = 7; d.extra = 8; throw d; }
}
__declspec(noinline) static void level2(int how) { Guard g(10); level3(how); dtors += 1000; }
__declspec(noinline) static void level1(int how) { Guard g(1); level2(how); dtors += 1000; }

extern "C" __declspec(dllexport) int p3_cxx(int how, int *dtors_out) {
    dtors = 0;
    int r = -1;
    try {
        level1(how);
        r = 0;
    } catch (int v) {
        r = v;
    } catch (Base &b) {
        r = b.code * 100;
    }
    *dtors_out = dtors;
    return r;
}

extern "C" __declspec(dllexport) int p3_rethrow(int *dtors_out) {
    dtors = 0;
    int r = -1;
    try {
        try {
            level1(0);
        } catch (int v) {
            dtors += v;
            throw;
        }
    } catch (...) {
        r = 5;
    }
    *dtors_out = dtors;
    return r;
}

extern "C" __declspec(dllexport) int p3_many(int n) {
    int caught = 0;
    for (int i = 0; i < n; i++) {
        try { level1(0); } catch (int) { caught++; }
    }
    return caught;
}
EOF_P3CXX_CPP
cat > "$OUT/src/p3seh.c" <<'EOF_P3SEH_C'
// P3's SEH half: __try/__except and __try/__finally through __C_specific_handler.
#include <stdint.h>
typedef struct { uint32_t code, flags; void *rec; void *addr; uint32_t n; uint64_t info[15]; } EXREC;
typedef struct { EXREC *rec; uint8_t *ctx; } EXPTRS;
__declspec(dllimport) void RaiseException(uint32_t, uint32_t, uint32_t, const uint64_t *);
int _fltused;
/* type_info's vtable, which the C++ type descriptors name; matching goes by name. */
const void *type_info_vtable[2] __asm__("??_7type_info@@6B@") = {0, 0};

static uint64_t seen[4];
static int filter(EXPTRS *ep) {
    seen[0] = ep->rec->code;
    seen[1] = ep->rec->info[0];
    seen[2] = ep->rec->info[1];
    seen[3] = *(uint64_t *)(ep->ctx + 0xf8); /* Rip */
    return 1; /* EXCEPTION_EXECUTE_HANDLER */
}

/* Clang's __try covers calls, not faulting instructions of its own (no /EHa): the read is in a callee. */
__declspec(noinline) static int read_at(uintptr_t a) { return *(volatile int *)a; }

__declspec(dllexport) int p3_seh_null(uint64_t *out) {
    int r = 0;
    __try {
        r = read_at(0x10);
    } __except (filter((EXPTRS *)_exception_info())) {
        r = -1;
    }
    for (int i = 0; i < 4; i++) out[i] = seen[i];
    return r;
}

__declspec(dllexport) int p3_seh_raise(uint64_t *out) {
    int r = 0;
    __try {
        uint64_t a[2] = {11, 22};
        RaiseException(0xe0001234, 0, 2, a);
        r = 1;
    } __except (filter((EXPTRS *)_exception_info())) {
        r = -2;
    }
    for (int i = 0; i < 4; i++) out[i] = seen[i];
    return r;
}

__declspec(dllexport) int p3_seh_finally(void) {
    int r = 0;
    volatile int fin = 0;
    __try {
        __try {
            RaiseException(0xe0005678, 0, 0, 0);
        } __finally {
            fin = 1;
        }
    } __except (1) {
        r = fin ? 3 : -3;
    }
    return r;
}
EOF_P3SEH_C
cat > "$OUT/src/vcruntime140.def" <<'EOF_VCR_DEF'
LIBRARY vcruntime140.dll
EXPORTS
_CxxThrowException
__CxxFrameHandler3
__C_specific_handler
__std_terminate
memset
memcpy
EOF_VCR_DEF
cat > "$OUT/src/kernel32.def" <<'EOF_K32_DEF'
LIBRARY kernel32.dll
EXPORTS
RaiseException
EOF_K32_DEF
cat > "$OUT/src/p3host.c" <<'EOF_P3HOST_C'
// P3: the title's exception model without Wine. The game's own vcruntime140.dll
// and vcruntime140_1.dll, mapped by peload.h, run on ~40 host functions of
// ours, among them the x64 unwinder (RtlLookupFunctionEntry, RtlVirtualUnwind,
// RtlUnwindEx with STATUS_UNWIND_CONSOLIDATE, RtlCaptureContext) and the
// dispatcher (RaiseException; hardware faults from SIGSEGV/SIGBUS).
#include "peload.h"
#include <dlfcn.h>
#include <errno.h>
#include <signal.h>
#include <sys/ucontext.h>
#include <sys/wait.h>
#include <time.h>

/* ---- Windows structures ---- */
typedef struct __attribute__((aligned(16))) { uint8_t b[0x4d0]; } CONTEXT;
#define C64(c, off) (*(uint64_t *)((c)->b + (off)))
#define RSP(c) C64(c, 0x98)
#define RIP(c) C64(c, 0xf8)
#define RAX(c) C64(c, 0x78)
#define GPR(c, r) C64(c, 0x78 + 8 * (r))
#define XMM(c, r) ((c)->b + 0x1a0 + 16 * (r))
typedef struct { uint32_t code, flags; void *rec; uint64_t addr; uint32_t n; uint64_t info[15]; } EXREC;
typedef struct { uint32_t begin, end, unwind; } RF;
typedef struct {
    uint64_t ControlPc, ImageBase, FunctionEntry, EstablisherFrame, TargetIp;
    CONTEXT *ContextRecord;
    void *LanguageHandler, *HandlerData, *HistoryTable;
    uint32_t ScopeIndex, Fill0;
} DC;
typedef int32_t MSABI handler_t(EXREC *, uint64_t, CONTEXT *, DC *);
enum { UNW_EHANDLER = 1, UNW_UHANDLER = 2, UNW_CHAININFO = 4 };
enum { EH_NONCONTINUABLE = 1, EH_UNWINDING = 2, EH_EXIT_UNWIND = 4, EH_TARGET_UNWIND = 0x20 };
#define STATUS_UNWIND_CONSOLIDATE 0x80000029u
#define STATUS_ACCESS_VIOLATION 0xc0000005u

static _Atomic long n_raise, n_faults, n_handler_calls, n_unwinds, n_consolidations;

/* ---- context capture and restore (Win64 and SysV entries in assembly) ---- */
void raise_stub(void);
void capture_context(void);
void restore_context(CONTEXT *c) __attribute__((noreturn));
void consolidate(CONTEXT *c, EXREC *rec, void *callback) __attribute__((noreturn));
void consolidate_start(void), consolidate_call_ret(void), consolidate_end(void);
__asm__(".text\n"
        /* RaiseException (Win64): the caller's context, then raise_dispatch(code, flags, n, params, ctx). */
        ".globl _raise_stub\n_raise_stub:\n"
        "subq $0x4d8, %rsp\n"
        "movq %rax, 0x78(%rsp)\n movq %rcx, 0x80(%rsp)\n movq %rdx, 0x88(%rsp)\n movq %rbx, 0x90(%rsp)\n"
        "movq %rbp, 0xa0(%rsp)\n movq %rsi, 0xa8(%rsp)\n movq %rdi, 0xb0(%rsp)\n movq %r8, 0xb8(%rsp)\n"
        "movq %r9, 0xc0(%rsp)\n movq %r10, 0xc8(%rsp)\n movq %r11, 0xd0(%rsp)\n movq %r12, 0xd8(%rsp)\n"
        "movq %r13, 0xe0(%rsp)\n movq %r14, 0xe8(%rsp)\n movq %r15, 0xf0(%rsp)\n"
        "leaq 0x4e0(%rsp), %rax\n movq %rax, 0x98(%rsp)\n"
        "movq 0x4d8(%rsp), %rax\n movq %rax, 0xf8(%rsp)\n"
        "movaps %xmm0, 0x1a0(%rsp)\n movaps %xmm1, 0x1b0(%rsp)\n movaps %xmm2, 0x1c0(%rsp)\n"
        "movaps %xmm3, 0x1d0(%rsp)\n movaps %xmm4, 0x1e0(%rsp)\n movaps %xmm5, 0x1f0(%rsp)\n"
        "movaps %xmm6, 0x200(%rsp)\n movaps %xmm7, 0x210(%rsp)\n movaps %xmm8, 0x220(%rsp)\n"
        "movaps %xmm9, 0x230(%rsp)\n movaps %xmm10, 0x240(%rsp)\n movaps %xmm11, 0x250(%rsp)\n"
        "movaps %xmm12, 0x260(%rsp)\n movaps %xmm13, 0x270(%rsp)\n movaps %xmm14, 0x280(%rsp)\n"
        "movaps %xmm15, 0x290(%rsp)\n"
        "stmxcsr 0x34(%rsp)\n stmxcsr 0x118(%rsp)\n"
        "pushfq\n popq %rax\n movl %eax, 0x44(%rsp)\n movl $0x10000f, 0x30(%rsp)\n"
        "movq %rcx, %rdi\n movq %rdx, %rsi\n movq %r8, %rdx\n movq %r9, %rcx\n movq %rsp, %r8\n"
        "call _raise_dispatch\n"
        "movq %rsp, %rdi\n call _restore_context\n ud2\n"
        /* RtlCaptureContext (Win64, rcx = CONTEXT): the caller's registers, Rip its return address. */
        ".globl _capture_context\n_capture_context:\n"
        "movq %rax, 0x78(%rcx)\n movq %rcx, 0x80(%rcx)\n movq %rdx, 0x88(%rcx)\n movq %rbx, 0x90(%rcx)\n"
        "movq %rbp, 0xa0(%rcx)\n movq %rsi, 0xa8(%rcx)\n movq %rdi, 0xb0(%rcx)\n movq %r8, 0xb8(%rcx)\n"
        "movq %r9, 0xc0(%rcx)\n movq %r10, 0xc8(%rcx)\n movq %r11, 0xd0(%rcx)\n movq %r12, 0xd8(%rcx)\n"
        "movq %r13, 0xe0(%rcx)\n movq %r14, 0xe8(%rcx)\n movq %r15, 0xf0(%rcx)\n"
        "leaq 8(%rsp), %rax\n movq %rax, 0x98(%rcx)\n movq (%rsp), %rax\n movq %rax, 0xf8(%rcx)\n"
        "movaps %xmm0, 0x1a0(%rcx)\n movaps %xmm1, 0x1b0(%rcx)\n movaps %xmm2, 0x1c0(%rcx)\n"
        "movaps %xmm3, 0x1d0(%rcx)\n movaps %xmm4, 0x1e0(%rcx)\n movaps %xmm5, 0x1f0(%rcx)\n"
        "movaps %xmm6, 0x200(%rcx)\n movaps %xmm7, 0x210(%rcx)\n movaps %xmm8, 0x220(%rcx)\n"
        "movaps %xmm9, 0x230(%rcx)\n movaps %xmm10, 0x240(%rcx)\n movaps %xmm11, 0x250(%rcx)\n"
        "movaps %xmm12, 0x260(%rcx)\n movaps %xmm13, 0x270(%rcx)\n movaps %xmm14, 0x280(%rcx)\n"
        "movaps %xmm15, 0x290(%rcx)\n"
        "stmxcsr 0x34(%rcx)\n stmxcsr 0x118(%rcx)\n"
        "pushfq\n popq %rax\n movl %eax, 0x44(%rcx)\n movl $0x10000f, 0x30(%rcx)\n"
        "movq 0x78(%rcx), %rax\n ret\n"
        /* restore_context (SysV, rdi = CONTEXT): Rip goes just below the target Rsp, then ret. */
        ".globl _restore_context\n_restore_context:\n"
        "movq 0x98(%rdi), %rax\n subq $8, %rax\n movq 0xf8(%rdi), %rcx\n movq %rcx, (%rax)\n"
        "movaps 0x1a0(%rdi), %xmm0\n movaps 0x1b0(%rdi), %xmm1\n movaps 0x1c0(%rdi), %xmm2\n"
        "movaps 0x1d0(%rdi), %xmm3\n movaps 0x1e0(%rdi), %xmm4\n movaps 0x1f0(%rdi), %xmm5\n"
        "movaps 0x200(%rdi), %xmm6\n movaps 0x210(%rdi), %xmm7\n movaps 0x220(%rdi), %xmm8\n"
        "movaps 0x230(%rdi), %xmm9\n movaps 0x240(%rdi), %xmm10\n movaps 0x250(%rdi), %xmm11\n"
        "movaps 0x260(%rdi), %xmm12\n movaps 0x270(%rdi), %xmm13\n movaps 0x280(%rdi), %xmm14\n"
        "movaps 0x290(%rdi), %xmm15\n ldmxcsr 0x34(%rdi)\n"
        "movq %rax, %rsp\n"
        "movq 0x78(%rdi), %rax\n movq 0x80(%rdi), %rcx\n movq 0x88(%rdi), %rdx\n movq 0x90(%rdi), %rbx\n"
        "movq 0xa0(%rdi), %rbp\n movq 0xa8(%rdi), %rsi\n movq 0xb8(%rdi), %r8\n movq 0xc0(%rdi), %r9\n"
        "movq 0xc8(%rdi), %r10\n movq 0xd0(%rdi), %r11\n movq 0xd8(%rdi), %r12\n movq 0xe0(%rdi), %r13\n"
        "movq 0xe8(%rdi), %r14\n movq 0xf0(%rdi), %r15\n movq 0xb0(%rdi), %rdi\n ret\n"
        /* consolidate (SysV: rdi = target CONTEXT, rsi = record, rdx = callback): a frame below the
           current stack (the thrower's frames stay: the C++ exception object lives in them) that holds a
           copy of the target context and record, unwinds to the target context (its unwind info:
           consolidate_unwind), and calls callback(record), Win64; then the target context resumes at
           the address it returns. */
        ".p2align 4\n.globl _consolidate\n_consolidate:\n.globl _consolidate_start\n_consolidate_start:\n"
        "movq %rsp, %rax\n subq $0x5e0, %rax\n andq $-16, %rax\n movq %rax, %rsp\n"
        "movq %rdi, %r8\n movq %rsi, %r9\n movq %rdx, %r10\n"
        "leaq 32(%rsp), %rdi\n movq %r8, %rsi\n movl $0x4d0, %ecx\n rep movsb\n"
        "movq 0xf8(%r8), %rax\n movq %rax, 0x500(%rsp)\n movq 0x98(%r8), %rax\n movq %rax, 0x518(%rsp)\n"
        "leaq 0x530(%rsp), %rdi\n movq %r9, %rsi\n movl $152, %ecx\n rep movsb\n"
        "movq 0xb0(%rsp), %rbx\n movq 0xc0(%rsp), %rbp\n movq 0xc8(%rsp), %rsi\n movq 0xd0(%rsp), %rdi\n"
        "movq 0xf8(%rsp), %r12\n movq 0x100(%rsp), %r13\n movq 0x108(%rsp), %r14\n movq 0x110(%rsp), %r15\n"
        "leaq 0x530(%rsp), %rcx\n call *%r10\n"
        ".globl _consolidate_call_ret\n_consolidate_call_ret:\n"
        "leaq 32(%rsp), %rdi\n movq %rax, 0xf8(%rdi)\n call _restore_context\n ud2\n"
        ".globl _consolidate_end\n_consolidate_end:\n");

/* consolidate's unwind info: its frame unwinds to the target context it holds. */
static uint8_t consolidate_unwind[4 + 2 * 48] __attribute__((aligned(4)));
static RF consolidate_rf;
static void consolidate_unwind_init(module_t *m) {
    uint8_t *u = consolidate_unwind, *code = u + 4;
    int n = 0;
    const int regs[] = {3, 5, 6, 7, 12, 13, 14, 15}; /* rbx rbp rsi rdi r12-r15 */
    for (int i = 0; i < 8; i++) {
        code[2 * n] = 0; code[2 * n + 1] = 4 | regs[i] << 4; n++; /* UWOP_SAVE_NONVOL */
        uint16_t off = (32 + 0x78 + 8 * regs[i]) / 8;
        memcpy(code + 2 * n, &off, 2); n++;
    }
    for (int x = 6; x < 16; x++) {
        code[2 * n] = 0; code[2 * n + 1] = 8 | x << 4; n++; /* UWOP_SAVE_XMM128 */
        uint16_t off = (32 + 0x1a0 + 16 * x) / 16;
        memcpy(code + 2 * n, &off, 2); n++;
    }
    code[2 * n] = 0; code[2 * n + 1] = 1; n++; /* UWOP_ALLOC_LARGE, size / 8 in the next slot */
    uint16_t sz = 0x500 / 8;
    memcpy(code + 2 * n, &sz, 2); n++;
    code[2 * n] = 0; code[2 * n + 1] = 10; n++; /* UWOP_PUSH_MACHFRAME: Rip at [rsp], Rsp at [rsp + 24] */
    u[0] = 1; u[1] = 0; u[2] = (uint8_t)n; u[3] = 0;
    uint64_t base = (uint64_t)consolidate_start;
    consolidate_rf.begin = (uint32_t)((uint64_t)consolidate_start - base);
    consolidate_rf.end = (uint32_t)((uint64_t)consolidate_end - base);
    consolidate_rf.unwind = (uint32_t)((uint64_t)consolidate_unwind - base);
    memset(m, 0, sizeof *m);
    snprintf(m->name, sizeof m->name, "(consolidate)");
    m->base = base;
    m->size = (uint64_t)consolidate_end - base;
    m->pdata_abs = (const uint8_t *)&consolidate_rf;
    m->pdata_size = sizeof consolidate_rf;
}

/* ---- the unwinder ---- */
static module_t *module_of(uint64_t pc) {
    for (int i = 0; i < nmodules; i++)
        if (pc >= modules[i].base && pc < modules[i].base + modules[i].size) return &modules[i];
    return NULL;
}

static MSABI RF *Rtl_LookupFunctionEntry(uint64_t pc, uint64_t *base, void *history) {
    (void)history;
    module_t *m = module_of(pc);
    if (!m) { *base = 0; return NULL; }
    *base = m->base;
    RF *t = (RF *)(m->pdata_abs ? m->pdata_abs : (const uint8_t *)m->base + m->pdata_rva);
    long lo = 0, hi = (long)(m->pdata_size / sizeof(RF)) - 1;
    uint32_t rva = (uint32_t)(pc - m->base);
    while (lo <= hi) {
        long mid = (lo + hi) / 2;
        if (rva < t[mid].begin) hi = mid - 1;
        else if (rva >= t[mid].end) lo = mid + 1;
        else return &t[mid];
    }
    return NULL;
}

static int code_slots(const uint8_t *c) {
    switch (c[1] & 15) {
    case 1: return (c[1] >> 4) ? 3 : 2;
    case 4: case 6: case 8: return 2;
    case 5: case 7: case 9: return 3;
    default: return 1;
    }
}

static MSABI void *Rtl_VirtualUnwind(uint32_t type, uint64_t base, uint64_t pc, RF *fn, CONTEXT *c,
                                     void **hdata, uint64_t *frame_out, void *ptrs) {
    (void)ptrs;
    const uint8_t *info = NULL;
    uint64_t frame = RSP(c), prolog_offset = ~0ull;
    int machframe = 0;
    const uint8_t *primary = NULL;
    *frame_out = frame;
    for (;;) {
        uint32_t ud = fn->unwind;
        if (ud & 1) fn = (RF *)(base + (ud & ~1u)), ud = fn->unwind; /* chained by RVA of a RUNTIME_FUNCTION */
        info = (const uint8_t *)base + ud;
        if (!primary) primary = info;
        int count = info[2], freg = info[3] & 15, foff = info[3] >> 4;
        if (freg) *frame_out = frame = GPR(c, freg) - 16ull * foff;
        uint64_t start = base + fn->begin;
        prolog_offset = pc >= start && pc < start + info[1] ? pc - start : ~0ull;
        const uint8_t *codes = info + 4;
        for (int i = 0; i < count; i += code_slots(codes + 2 * i)) {
            const uint8_t *k = codes + 2 * i;
            if (prolog_offset < k[0]) continue; /* not run yet */
            int op = k[1] & 15, oi = k[1] >> 4;
            uint16_t s16; uint32_t s32;
            switch (op) {
            case 0: GPR(c, oi) = *(uint64_t *)RSP(c); RSP(c) += 8; break;
            case 1:
                if (oi) { memcpy(&s32, k + 2, 4); RSP(c) += s32; }
                else { memcpy(&s16, k + 2, 2); RSP(c) += 8ull * s16; }
                break;
            case 2: RSP(c) += 8ull * (oi + 1); break;
            case 3: RSP(c) = *frame_out = frame; break;
            case 4: memcpy(&s16, k + 2, 2); GPR(c, oi) = *(uint64_t *)(frame + 8ull * s16); break;
            case 5: memcpy(&s32, k + 2, 4); GPR(c, oi) = *(uint64_t *)(frame + s32); break;
            case 8: memcpy(&s16, k + 2, 2); memcpy(XMM(c, oi), (void *)(frame + 16ull * s16), 16); break;
            case 9: memcpy(&s32, k + 2, 4); memcpy(XMM(c, oi), (void *)(frame + s32), 16); break;
            case 10:
                if (oi) RSP(c) += 8;
                RIP(c) = *(uint64_t *)RSP(c);
                RSP(c) = *(uint64_t *)(RSP(c) + 24);
                machframe = 1;
                break;
            default: break; /* 6 epilog (version 2), 7 spare */
            }
        }
        if (!(info[0] >> 3 & UNW_CHAININFO)) break;
        fn = (RF *)(codes + 2 * ((count + 1) & ~1));
    }
    if (!machframe) { RIP(c) = *(uint64_t *)RSP(c); RSP(c) += 8; }
    int flags = primary[0] >> 3;
    if (!(flags & type) || prolog_offset != ~0ull) return NULL;
    const uint8_t *h = primary + 4 + 2 * ((primary[2] + 1) & ~1);
    *hdata = (void *)(h + 4);
    return (void *)(base + *(const uint32_t *)h);
}

/* ---- dispatch ---- */
static __thread CONTEXT *active_ctx; /* the context the exception being dispatched was raised in */

static int dispatch(EXREC *rec, CONTEXT *ctx) {
    CONTEXT *prev = active_ctx;
    active_ctx = ctx;
    CONTEXT c = *ctx;
    for (int depth = 0; depth < 512; depth++) {
        uint64_t pc = RIP(&c), base;
        RF *fn = Rtl_LookupFunctionEntry(pc, &base, NULL);
        if (!fn) {
            if (!module_of(pc)) break; /* out of the PE world: unhandled */
            RIP(&c) = *(uint64_t *)RSP(&c), RSP(&c) += 8; /* a leaf */
            continue;
        }
        void *hd;
        uint64_t frame;
        handler_t *h = Rtl_VirtualUnwind(UNW_EHANDLER, base, pc, fn, &c, &hd, &frame, NULL);
        if (!h) continue;
        DC dc = {pc, base, (uint64_t)fn, frame, 0, &c, (void *)h, hd, NULL, 0, 0};
        n_handler_calls++;
        int32_t r = h(rec, frame, ctx, &dc);
        if (r == 0) { /* ExceptionContinueExecution */
            active_ctx = prev;
            return 1;
        }
    }
    active_ctx = prev;
    return 0;
}

static void unhandled(EXREC *rec, CONTEXT *ctx) {
    module_t *m = module_of(RIP(ctx));
    fprintf(stderr, "unhandled exception %#x at %#llx (%s+%#llx)\n", rec->code, (unsigned long long)RIP(ctx),
            m ? m->name : "?", m ? (unsigned long long)(RIP(ctx) - m->base) : 0ull);
    _exit(4);
}

void raise_dispatch(uint32_t code, uint32_t flags, uint32_t n, const uint64_t *params, CONTEXT *ctx) {
    n_raise++;
    EXREC rec = {code, flags & EH_NONCONTINUABLE, NULL, RIP(ctx), n > 15 ? 15 : n, {0}};
    for (uint32_t i = 0; i < rec.n; i++) rec.info[i] = params[i];
    if (!dispatch(&rec, ctx)) unhandled(&rec, ctx);
    /* returns to raise_stub, which resumes ctx */
}

static MSABI void Rtl_UnwindEx(uint64_t end_frame, uint64_t target_ip, EXREC *rec, uint64_t retval,
                               CONTEXT *orig, void *history) {
    (void)orig; (void)history;
    n_unwinds++;
    EXREC local = {0xc0000027u /* STATUS_UNWIND */, 0, NULL, 0, 0, {0}};
    if (!rec) rec = &local;
    if (!active_ctx) {
        fprintf(stderr, "RtlUnwindEx outside a dispatch: not in this probe\n");
        _exit(5);
    }
    rec->flags |= EH_UNWINDING | (end_frame ? 0 : EH_EXIT_UNWIND);
    CONTEXT c = *active_ctx;
    for (int depth = 0; depth < 512; depth++) {
        uint64_t pc = RIP(&c), base;
        RF *fn = Rtl_LookupFunctionEntry(pc, &base, NULL);
        if (!fn) {
            if (!module_of(pc)) { fprintf(stderr, "unwind left the PE world before its target\n"); _exit(6); }
            RIP(&c) = *(uint64_t *)RSP(&c), RSP(&c) += 8;
            continue;
        }
        CONTEXT next = c;
        void *hd;
        uint64_t frame;
        handler_t *h = Rtl_VirtualUnwind(UNW_UHANDLER, base, pc, fn, &next, &hd, &frame, NULL);
        if (end_frame && frame > end_frame) { fprintf(stderr, "unwind passed its target frame\n"); _exit(6); }
        if (frame == end_frame) rec->flags |= EH_TARGET_UNWIND;
        if (h) {
            DC dc = {pc, base, (uint64_t)fn, frame, target_ip, &c, (void *)h, hd, NULL, 0, 0};
            n_handler_calls++;
            h(rec, frame, &c, &dc);
        }
        if (frame == end_frame) break;
        c = next;
    }
    rec->flags &= ~(EH_UNWINDING | EH_TARGET_UNWIND);
    RAX(&c) = retval;
    RIP(&c) = target_ip;
    if (rec->code == STATUS_UNWIND_CONSOLIDATE && rec->n >= 1) {
        n_consolidations++;
        consolidate(&c, rec, (void *)rec->info[0]);
    }
    restore_context(&c);
}

static MSABI void Rtl_Unwind(uint64_t frame, uint64_t ip, EXREC *rec, uint64_t retval) {
    CONTEXT c;
    Rtl_UnwindEx(frame, ip, rec, retval, &c, NULL);
}

static MSABI uint64_t Rtl_PcToFileHeader(uint64_t pc, uint64_t *base) {
    module_t *m = module_of(pc);
    *base = m && !m->pdata_abs ? m->base : 0;
    return *base;
}

/* Hardware faults: the signal handler moves the fault to the faulting thread's stack. */
static void fault_entry(EXREC *rec, CONTEXT *ctx) {
    if (dispatch(rec, ctx)) restore_context(ctx);
    unhandled(rec, ctx);
}
static void on_fault(int sig, siginfo_t *si, void *ucv) {
    ucontext_t *uc = ucv;
    _STRUCT_X86_THREAD_STATE64 *ss = &uc->uc_mcontext->__ss;
    if (!module_of(ss->__rip)) {
        Dl_info dl;
        int named = dladdr((void *)ss->__rip, &dl) && dl.dli_sname;
        fprintf(stderr, "fault outside the PE modules: rip %#llx (%s), address %p\n", (unsigned long long)ss->__rip,
                named ? dl.dli_sname : "?", si->si_addr);
        signal(sig, SIG_DFL);
        return;
    }
    n_faults++;
    uint64_t sp = (ss->__rsp - 0x100 - sizeof(CONTEXT) - sizeof(EXREC)) & ~15ull;
    CONTEXT *c = (CONTEXT *)sp;
    EXREC *rec = (EXREC *)(sp + sizeof(CONTEXT));
    memset(c, 0, sizeof *c);
    uint64_t g[16] = {ss->__rax, ss->__rcx, ss->__rdx, ss->__rbx, ss->__rsp, ss->__rbp, ss->__rsi, ss->__rdi,
                      ss->__r8, ss->__r9, ss->__r10, ss->__r11, ss->__r12, ss->__r13, ss->__r14, ss->__r15};
    for (int i = 0; i < 16; i++) GPR(c, i) = g[i];
    RIP(c) = ss->__rip;
    *(uint32_t *)(c->b + 0x44) = (uint32_t)ss->__rflags;
    *(uint32_t *)(c->b + 0x34) = uc->uc_mcontext->__fs.__fpu_mxcsr;
    *(uint32_t *)(c->b + 0x30) = 0x10000f;
    memcpy(XMM(c, 0), &uc->uc_mcontext->__fs.__fpu_xmm0, 16 * 16);
    memset(rec, 0, sizeof *rec);
    rec->code = STATUS_ACCESS_VIOLATION;
    rec->addr = ss->__rip;
    rec->n = 2;
    rec->info[0] = uc->uc_mcontext->__es.__err & 2 ? 1 : 0;
    rec->info[1] = (uint64_t)si->si_addr;
    ss->__rsp = sp - 8;
    ss->__rdi = (uint64_t)rec;
    ss->__rsi = (uint64_t)c;
    ss->__rip = (uint64_t)fault_entry;
}

/* ---- the rest of what the two DLLs import ---- */
static pthread_key_t teb_key;
static uint64_t *new_teb(void) {
    uint64_t *teb = calloc(0x2000, 1);
    teb[0x30 / 8] = (uint64_t)teb;
    teb[0x58 / 8] = (uint64_t)calloc(64, 8);
    teb[0x08 / 8] = (uint64_t)pthread_get_stackaddr_np(pthread_self());
    teb[0x10 / 8] = teb[1] - pthread_get_stacksize_np(pthread_self());
    teb[0x40 / 8] = (uint64_t)getpid();
    teb[0x48 / 8] = (uint64_t)pthread_mach_thread_np(pthread_self());
    pthread_setspecific(teb_key, teb);
    return teb;
}
static __thread uint32_t last_error;
static __thread uint64_t fls_slots[128];
static _Atomic int fls_next = 1;
static void *uef;
static pthread_mutex_t slist_lock = PTHREAD_MUTEX_INITIALIZER;
static char called[64][48];
static int ncalled;
static pthread_mutex_t called_lock = PTHREAD_MUTEX_INITIALIZER;
#define CALLED(name) do { static int once; if (!once) { once = 1; pthread_mutex_lock(&called_lock); \
    if (ncalled < 64) snprintf(called[ncalled++], 48, "%s", name); pthread_mutex_unlock(&called_lock); } } while (0)

static MSABI void *h_malloc(size_t n) { CALLED("malloc"); return malloc(n); }
static MSABI void *h_calloc(size_t a, size_t b) { CALLED("calloc"); return calloc(a, b); }
static MSABI void h_free(void *p) { CALLED("free"); free(p); }
static MSABI void h_abort(void) { fprintf(stderr, "abort() from the PE side\n"); _exit(7); }
static MSABI int h_strncmp(const char *a, const char *b, size_t n) { CALLED("strncmp"); return strncmp(a, b, n); }
static MSABI int h_strcpy_s(char *d, size_t n, const char *s) {
    CALLED("strcpy_s");
    if (!d || !s || strlen(s) >= n) return 22;
    strcpy(d, s);
    return 0;
}
static MSABI long h_atol(const char *s) { CALLED("atol"); return atol(s); }
static MSABI int h_vsprintf_s(uint64_t opt, char *buf, size_t n, const char *fmt, void *loc, void *va) {
    (void)opt; (void)loc; (void)va;
    CALLED("__stdio_common_vsprintf_s");
    snprintf(buf, n, "%s", fmt); /* only messages; the format is not expanded */
    return (int)strlen(buf);
}
static MSABI void *h_encode(void *p) { CALLED("EncodePointer"); return p; }
static MSABI uint32_t h_getlasterror(void) { return last_error; }
static MSABI void h_setlasterror(uint32_t e) { last_error = e; }
static MSABI int32_t h_uef_call(void *ep) { (void)ep; CALLED("UnhandledExceptionFilter"); return 0; }
static MSABI void *h_set_uef(void *f) { CALLED("SetUnhandledExceptionFilter"); void *o = uef; uef = f; return o; }
static MSABI void *h_slist_push(uint64_t *head, uint64_t *entry) {
    CALLED("InterlockedPushEntrySList");
    pthread_mutex_lock(&slist_lock);
    void *old = (void *)head[1];
    entry[0] = head[1];
    head[1] = (uint64_t)entry;
    head[0]++;
    pthread_mutex_unlock(&slist_lock);
    return old;
}
static MSABI void *h_slist_flush(uint64_t *head) {
    CALLED("InterlockedFlushSList");
    pthread_mutex_lock(&slist_lock);
    void *old = (void *)head[1];
    head[1] = 0;
    head[0] = 0;
    pthread_mutex_unlock(&slist_lock);
    return old;
}
static MSABI int h_cs_init(uint64_t *cs, uint32_t spin, uint32_t flags) {
    (void)spin; (void)flags;
    CALLED("InitializeCriticalSectionEx");
    pthread_mutex_t *m = malloc(sizeof *m);
    pthread_mutexattr_t a;
    pthread_mutexattr_init(&a);
    pthread_mutexattr_settype(&a, PTHREAD_MUTEX_RECURSIVE);
    pthread_mutex_init(m, &a);
    memset(cs, 0, 40);
    cs[0] = (uint64_t)m;
    return 1;
}
static MSABI void h_cs_enter(uint64_t *cs) { CALLED("EnterCriticalSection"); pthread_mutex_lock((pthread_mutex_t *)cs[0]); }
static MSABI void h_cs_leave(uint64_t *cs) { CALLED("LeaveCriticalSection"); pthread_mutex_unlock((pthread_mutex_t *)cs[0]); }
static MSABI void h_cs_delete(uint64_t *cs) { CALLED("DeleteCriticalSection"); (void)cs; }
static MSABI uint32_t h_fls_alloc(void *cb) { (void)cb; CALLED("FlsAlloc"); return fls_next++; }
static MSABI int h_fls_free(uint32_t i) { (void)i; CALLED("FlsFree"); return 1; }
static MSABI uint64_t h_fls_get(uint32_t i) { CALLED("FlsGetValue"); return i < 128 ? fls_slots[i] : 0; }
static MSABI int h_fls_set(uint32_t i, uint64_t v) { CALLED("FlsSetValue"); if (i >= 128) return 0; fls_slots[i] = v; return 1; }
static MSABI void *h_loadlib(const uint16_t *n, void *f, uint32_t fl) { (void)n; (void)f; (void)fl; CALLED("LoadLibraryExW"); return NULL; }
static MSABI uint32_t h_modfile(void *m, uint16_t *b, uint32_t n) { (void)m; CALLED("GetModuleFileNameW"); if (n) b[0] = 0; return 0; }
static MSABI void *h_modhandle(const uint16_t *n) { (void)n; CALLED("GetModuleHandleW"); return NULL; }
static MSABI int h_qpc(int64_t *v) { CALLED("QueryPerformanceCounter"); *v = (int64_t)(clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 100); return 1; }
static MSABI uint32_t h_tid(void) { CALLED("GetCurrentThreadId"); return pthread_mach_thread_np(pthread_self()); }
static MSABI int h_terminate_process(void *p, uint32_t code) { (void)p; fprintf(stderr, "TerminateProcess(%u)\n", code); _exit(8); }
static MSABI void *h_curproc(void) { CALLED("GetCurrentProcess"); return (void *)-1; }
static MSABI uint32_t h_pid(void) { CALLED("GetCurrentProcessId"); return getpid(); }
static MSABI void h_systime(uint64_t *ft) {
    CALLED("GetSystemTimeAsFileTime");
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    *ft = (uint64_t)ts.tv_sec * 10000000ull + ts.tv_nsec / 100 + 116444736000000000ull;
}
static MSABI int h_feature(uint32_t f) { CALLED("IsProcessorFeaturePresent"); return f != 23; /* no __fastfail */ }
static MSABI void h_terminate(void) { fprintf(stderr, "terminate() from the PE side\n"); _exit(9); }

static void *resolve(const char *dll, const char *sym) {
    (void)dll;
    static const struct { const char *n; void *f; } t[] = {
        {"malloc", h_malloc}, {"calloc", h_calloc}, {"free", h_free}, {"abort", h_abort}, {"terminate", h_terminate},
        {"strncmp", h_strncmp}, {"strcpy_s", h_strcpy_s}, {"atol", h_atol},
        {"__stdio_common_vsprintf_s", h_vsprintf_s},
        {"RtlLookupFunctionEntry", Rtl_LookupFunctionEntry}, {"RtlVirtualUnwind", Rtl_VirtualUnwind},
        {"RtlUnwindEx", Rtl_UnwindEx}, {"RtlUnwind", Rtl_Unwind}, {"RtlPcToFileHeader", Rtl_PcToFileHeader},
        {"RtlCaptureContext", capture_context}, {"RaiseException", raise_stub},
        {"EncodePointer", h_encode}, {"GetLastError", h_getlasterror}, {"SetLastError", h_setlasterror},
        {"UnhandledExceptionFilter", h_uef_call}, {"SetUnhandledExceptionFilter", h_set_uef},
        {"InterlockedPushEntrySList", h_slist_push}, {"InterlockedFlushSList", h_slist_flush},
        {"InitializeCriticalSectionEx", h_cs_init}, {"EnterCriticalSection", h_cs_enter},
        {"LeaveCriticalSection", h_cs_leave}, {"DeleteCriticalSection", h_cs_delete},
        {"FlsAlloc", h_fls_alloc}, {"FlsFree", h_fls_free}, {"FlsGetValue", h_fls_get}, {"FlsSetValue", h_fls_set},
        {"LoadLibraryExW", h_loadlib}, {"GetModuleFileNameW", h_modfile}, {"GetModuleHandleW", h_modhandle},
        {"QueryPerformanceCounter", h_qpc}, {"GetCurrentThreadId", h_tid}, {"TerminateProcess", h_terminate_process},
        {"GetCurrentProcess", h_curproc}, {"GetCurrentProcessId", h_pid},
        {"GetSystemTimeAsFileTime", h_systime}, {"IsProcessorFeaturePresent", h_feature},
    };
    for (size_t i = 0; i < sizeof t / sizeof *t; i++)
        if (!strcmp(t[i].n, sym)) return t[i].f;
    return NULL;
}

/* ---- the cases ---- */
typedef int MSABI cxx_t(int, int *);
typedef int MSABI rethrow_t(int *);
typedef int MSABI many_t(int);
typedef int MSABI seh_t(uint64_t *);
typedef int MSABI fin_t(void);
static module_t *test;

static void *many_thread(void *p) {
    new_teb();
    *(int *)p = ((many_t *)pe_export(test, "p3_many"))(2000);
    return NULL;
}

static int run_case(int k) {
    int d = 0, r;
    uint64_t o[4] = {0};
    switch (k) {
    case 0:
        r = ((cxx_t *)pe_export(test, "p3_cxx"))(0, &d);
        printf("C++ throw 42 through 3 frames, catch (int): %d (want 42), destructors %d (want 111)", r, d);
        return r == 42 && d == 111;
    case 1:
        r = ((cxx_t *)pe_export(test, "p3_cxx"))(1, &d);
        printf("C++ throw Derived, catch (Base &): %d (want 700), destructors %d (want 111)", r, d);
        return r == 700 && d == 111;
    case 2:
        r = ((rethrow_t *)pe_export(test, "p3_rethrow"))(&d);
        printf("C++ rethrow from a catch block, caught by catch (...): %d (want 5), destructors + 42 = %d (want 153)",
               r, d);
        return r == 5 && d == 153;
    case 3:
        r = ((seh_t *)pe_export(test, "p3_seh_null"))(o);
        printf("SEH __try/__except on a read of 0x10 (SIGSEGV/SIGBUS): %d (want -1), code %#llx, %s at %#llx, Rip in"
               " p3test+%#llx", r, (unsigned long long)o[0], o[1] ? "write" : "read", (unsigned long long)o[2],
               (unsigned long long)(o[3] - test->base));
        return r == -1 && o[0] == STATUS_ACCESS_VIOLATION && o[1] == 0 && o[2] == 0x10 && module_of(o[3]) == test;
    case 4:
        r = ((seh_t *)pe_export(test, "p3_seh_raise"))(o);
        printf("SEH __try/__except on RaiseException(0xe0001234, 2 args): %d (want -2), code %#llx, args %llu %llu",
               r, (unsigned long long)o[0], (unsigned long long)o[1], (unsigned long long)o[2]);
        return r == -2 && o[0] == 0xe0001234 && o[1] == 11 && o[2] == 22;
    case 5:
        r = ((fin_t *)pe_export(test, "p3_seh_finally"))();
        printf("SEH __finally runs during the unwind to an outer __except: %d (want 3)", r);
        return r == 3;
    case 6: {
        uint64_t t0 = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        r = ((many_t *)pe_export(test, "p3_many"))(10000);
        double us = (clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - t0) / 1e3 / 10000;
        printf("10,000 C++ throws through 3 frames: %d caught, %.1f us a throw", r, us);
        return r == 10000;
    }
    case 7: {
        int got[8];
        pthread_t th[8];
        for (int t = 0; t < 8; t++) pthread_create(&th[t], NULL, many_thread, &got[t]);
        int all = 0;
        for (int t = 0; t < 8; t++) { pthread_join(th[t], NULL); all += got[t]; }
        printf("8 threads, 2,000 throws each, each its own TEB: %d caught (want 16000)", all);
        return all == 16000;
    }
    }
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 4) { fprintf(stderr, "usage: p3host <vcruntime140.dll> <vcruntime140_1.dll> <p3test.dll>\n"); return 2; }
    pthread_key_create(&teb_key, NULL);
    teb_slot_off = (uint32_t)teb_key * 8;
    new_teb();
    struct sigaction sa = {0};
    sa.sa_sigaction = on_fault;
    sa.sa_flags = SA_SIGINFO | SA_NODEFER;
    sigaction(SIGSEGV, &sa, NULL);
    sigaction(SIGBUS, &sa, NULL);
    consolidate_unwind_init(&modules[nmodules++]);
    module_t *v = pe_load(argv[1], "VCRUNTIME140.dll", resolve, 1);
    if (!v) return 1;
    int ok1 = pe_attach(v);
    printf("the game's vcruntime140.dll at %#llx: %d gs sites rewritten, %d other gs forms; DllMain %s\n",
           (unsigned long long)v->base, v->gs_patched, v->gs_other, ok1 ? "ok" : "FAILED");
    module_t *v1 = pe_load(argv[2], "VCRUNTIME140_1.dll", resolve, 1);
    if (!v1) return 1;
    int ok2 = pe_attach(v1);
    printf("the game's vcruntime140_1.dll at %#llx: %d gs sites rewritten, %d other gs forms; DllMain %s\n",
           (unsigned long long)v1->base, v1->gs_patched, v1->gs_other, ok2 ? "ok" : "FAILED");
    test = pe_load(argv[3], "p3test.dll", resolve, 1);
    if (!test) return 1;
    printf("unresolved imports: %s\n", unresolved_names[0] ? unresolved_names : "none");
    fflush(stdout);
    int passed = 0, cases = 8;
    for (int k = 0; k < cases; k++) {
        pid_t pid = fork();
        if (pid == 0) {
            int ok = run_case(k);
            printf(" -- %s; raises %ld, faults %ld, handler calls %ld, unwinds %ld, consolidations %ld\n",
                   ok ? "ok" : "WRONG", (long)n_raise, (long)n_faults, (long)n_handler_calls, (long)n_unwinds,
                   (long)n_consolidations);
            if (k == cases - 1) {
                printf("host functions the DLLs called:");
                for (int i = 0; i < ncalled; i++) printf(" %s", called[i]);
                printf("\n");
            }
            fflush(stdout);
            _exit(ok ? 0 : 1);
        }
        int st = 0, done = 0;
        for (int t = 0; t < 300 && !done; t++) {
            if (waitpid(pid, &st, WNOHANG) == pid) done = 1; else usleep(100000);
        }
        if (!done) { kill(pid, SIGKILL); waitpid(pid, &st, 0); printf("case %d: HANG\n", k); }
        else if (WIFSIGNALED(st)) printf("case %d: CRASH (signal %d)\n", k, WTERMSIG(st));
        else if (WEXITSTATUS(st) == 0) passed++;
        else if (WEXITSTATUS(st) != 1) printf("case %d: exit %d\n", k, WEXITSTATUS(st));
        fflush(stdout);
    }
    printf("P3: %d of %d cases %s\n", passed, cases, passed == cases ? "passed" : "passed, the rest FAILED");
    return passed == cases ? 0 : 1;
}
EOF_P3HOST_C
cat > "$OUT/src/p3w.c" <<'EOF_P3W_C'
// P3 under Wine, for the comparison: p3test.dll's throws on Wine's own vcruntime140 and unwinder.
#include <windows.h>
#include <stdio.h>
typedef int (*many_t)(int);
int main(int argc, char **argv) {
    HMODULE m = LoadLibraryA(argc > 1 ? argv[1] : "p3test.dll");
    if (!m) { printf("wine: LoadLibrary failed (%lu)\n", GetLastError()); return 1; }
    many_t many = (many_t)GetProcAddress(m, "p3_many");
    LARGE_INTEGER f, a, b;
    QueryPerformanceFrequency(&f);
    many(100);
    QueryPerformanceCounter(&a);
    int r = many(10000);
    QueryPerformanceCounter(&b);
    printf("wine: 10,000 C++ throws through 3 frames: %d caught, %.1f us a throw\n", r,
           (double)(b.QuadPart - a.QuadPart) * 1e6 / f.QuadPart / 10000);
    return 0;
}
EOF_P3W_C
cat > "$OUT/src/m0w.c" <<'EOF_M0W_C'
// M0's baseline: Wine with nothing of ours or the title's. The builtin DLLs the
// title's imports reach under Wine (silica-hle's HostPolicy) and as many
// threads as the game runs (226 on the street), each with a touched stack;
// the launcher then reads this process's and wineserver's footprint.
#include <windows.h>
#include <stdio.h>
static DWORD WINAPI idle(void *p) {
    volatile char buf[16384];
    for (int i = 0; i < (int)sizeof buf; i += 4096) buf[i] = 1;
    WaitForSingleObject((HANDLE)p, INFINITE);
    return buf[0];
}
int main(int argc, char **argv) {
    int threads = argc > 1 ? atoi(argv[1]) : 226;
    const char *dlls[] = {"kernelbase", "ucrtbase", "vcruntime140", "msvcp140", "ws2_32", "bcrypt", "crypt32",
                          "winhttp", "ole32", "advapi32", "dbghelp", "xaudio2_9", "mfplat", "mfreadwrite",
                          "user32", "gdi32", "mmdevapi", "xinput1_4", "hid", "setupapi", "dwrite", "combase"};
    int loaded = 0;
    for (int i = 0; i < (int)(sizeof dlls / sizeof *dlls); i++) loaded += LoadLibraryA(dlls[i]) != NULL;
    HANDLE stop = CreateEventA(NULL, TRUE, FALSE, NULL);
    for (int i = 0; i < threads; i++) CloseHandle(CreateThread(NULL, 0, idle, stop, 0, NULL));
    /* A window, as the game's (winemac.drv). */
    HWND w = CreateWindowExA(0, "STATIC", "m0", WS_OVERLAPPEDWINDOW, 0, 0, 320, 200, NULL, NULL, NULL, NULL);
    ShowWindow(w, SW_SHOW);
    printf("m0: %d of %d builtin DLLs, %d threads, window %s; ready\n", loaded,
           (int)(sizeof dlls / sizeof *dlls), threads, w ? "up" : "none");
    fflush(stdout);
    DWORD until = GetTickCount() + 25000;
    MSG m;
    while (GetTickCount() < until) {
        while (PeekMessageA(&m, NULL, 0, 0, PM_REMOVE)) DispatchMessageA(&m);
        Sleep(50);
    }
    return 0;
}
EOF_M0W_C
cd "$OUT/src"

clang -arch x86_64 -O2 -mavx2 -mf16c p4.c -o "$OUT/p4"
# P1 twice: as an ordinary x86_64 binary (4 GiB __PAGEZERO) and with the small one a launcher needs.
clang -arch x86_64 -O2 p1.c -o "$OUT/p1-default"
clang -arch x86_64 -O2 p1.c -o "$OUT/p1-small" -Wl,-pagezero_size,0x1000
MINGW_CC=${MINGW_CC:-$ROOT/tools/macos/gnullvm-cc.sh}
# Test PEs: clang for the MSVC target and lld-link, from Homebrew's llvm and lld.
LLVM=${LLVM_PREFIX:-/opt/homebrew/opt/llvm}
LLD=${LLD_PREFIX:-/opt/homebrew/opt/lld}
pe_cc() { "$LLVM/bin/clang" --target=x86_64-pc-windows-msvc -O2 -ffreestanding -fno-builtin "$@"; }
pe_link() { "$LLD/bin/lld-link" /dll /nodefaultlib /machine:x64 "$@"; }
case "${1:-}" in
p2)
    pe_cc -c p2pe.c -o p2pe.obj
    pe_link /noentry /out:"$OUT/p2pe.dll" p2pe.obj
    clang -arch x86_64 -O2 p2host.c -o "$OUT/p2host"
    ;;
p3)
    # The test PE: C++ and SEH for the MSVC ABI, against import libraries of the two DLLs it uses.
    "$LLVM/bin/llvm-dlltool" -m i386:x86-64 -d vcruntime140.def -l vcruntime140.lib
    "$LLVM/bin/llvm-dlltool" -m i386:x86-64 -d kernel32.def -l kernel32.lib
    pe_cc -fms-extensions -c p3seh.c -o p3seh.obj
    "$LLVM/bin/clang++" --target=x86_64-pc-windows-msvc -O1 -ffreestanding -fno-builtin -fexceptions \
        -fcxx-exceptions -c p3cxx.cpp -o p3cxx.obj
    pe_link /noentry /out:"$OUT/p3test.dll" p3cxx.obj p3seh.obj vcruntime140.lib kernel32.lib
    clang -arch x86_64 -O1 p3host.c -o "$OUT/p3host"
    "$MINGW_CC" -O2 p3w.c -o "$OUT/p3w.exe"
    ;;
p5)
    # The bridge as the game uses it, the stub DLL included (unused here).
    "$ROOT/tools/macos/metal-bridge.sh" "$OUT/metal" "$MINGW_CC" >/dev/null
    abi=$(sed -n 's/^#define ABI \([0-9]*\)$/\1/p' "$ROOT/tools/macos/metal-bridge.sh")
    clang -arch x86_64 -O2 -fobjc-arc -DBRIDGE_ABI="$abi" p5.m -o "$OUT/p5" -framework Cocoa -framework Metal \
        -framework QuartzCore
    ;;
esac
if [ "${1:-}" = wine-p4 ]; then
    "$MINGW_CC" -O2 p4w.c -o "$OUT/p4w.exe"
fi
if [ "${1:-}" = wine-m0 ]; then
    "$MINGW_CC" -O2 m0w.c -o "$OUT/m0w.exe" -luser32
fi

cd "$OUT"
case "${1:-}" in
p1) for v in default small; do echo "== p1-$v"; ./p1-$v || echo "p1-$v: exit $?"; done ;;
p2) ./p2host "$OUT/p2pe.dll" ;;
p3)
    # GAME_DIR: the folder of the game's executable, which ships vcruntime140.dll and vcruntime140_1.dll.
    [ -n "${GAME_DIR:-}" ] || { echo "p3 needs GAME_DIR, the game's folder (outside the repository)" >&2; exit 2; }
    ./p3host "$GAME_DIR/vcruntime140.dll" "$GAME_DIR/vcruntime140_1.dll" "$OUT/p3test.dll"
    # The same throws under Wine (its builtin vcruntime140), if WINE is set.
    if [ -n "${WINE:-}" ]; then
        WINEPREFIX=${WINEPREFIX:-$OUT/wineprefix} WINEDEBUG=-all "$WINE" "$OUT/p3w.exe" 'Z:'"$(echo "$OUT/p3test.dll" | tr / '\\\\')" 2>&1 |
            grep '^wine:'
    fi
    ;;
p5) SILICA_METAL_HOST=2 P5_SHOT="$OUT/p5-window.png" ./p5 "$OUT/metal/x86_64-unix/silica_metal.so" ;;
p4) ROSETTA_ADVERTISE_AVX=1 ./p4 "${2:-all}" ;;
wine-p4)
    # WINE: path to wine (the CrossOver build of build-crossover-wine.sh); WINEPREFIX as set, else one here.
    WINE=${WINE:-$ROOT/target/wine-cx/bin/wine}
    export WINEPREFIX=${WINEPREFIX:-$OUT/wineprefix}
    WINEDEBUG=-all ROSETTA_ADVERTISE_AVX=1 "$WINE" "$OUT/p4w.exe"
    ;;
wine-m0)
    # Wine's own memory without the game: this process and wineserver, by footprint (no sudo for our own).
    WINE=${WINE:-$ROOT/target/wine-cx/bin/wine}
    export WINEPREFIX=${WINEPREFIX:-$OUT/wineprefix}
    WINEDEBUG=-all "$WINE" "$OUT/m0w.exe" "${2:-226}" > m0.txt 2>&1 &
    for _ in $(seq 1 60); do grep -q ready m0.txt 2>/dev/null && break; sleep 0.5; done
    sleep 3
    grep '^m0:' m0.txt
    for p in $(pgrep -f '^/.*/m0w.exe') $(pgrep -f 'bin/wineserver' | tail -1); do
        footprint -p "$p" 2>/dev/null | sed -n '2p;6,14p'
    done
    wait
    ;;
*) echo "usage: $0 p1 | p2 | p3 | p4 [cost|shapes] | p5 | wine-p4 | wine-m0 [threads]" >&2; exit 2 ;;
esac
