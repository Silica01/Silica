#!/bin/sh
# The tests of docs/without-wine.md: x86-64 Windows code and ARM64 code call each other in one process, and
# that code's faults and exceptions go Windows' way, without Wine and without Rosetta. Nothing of the game starts.
#
#   tools/macos/arm64-test.sh [SECONDS] [FOLDER [MINUTES]]
#
# SECONDS (default 2): how long the threads of the first two tests run. FOLDER: one with Microsoft's vcruntime140.dll and
# vcruntime140_1.dll, which the game has in its own: they are read for the test of native-test-pe.sh (C++ exceptions,
# faults, guarded memory, files on all processors) of MINUTES (default 1). Without it no game file is used.
#
# The signed loader (`wine.app`) and Apple's CrossArchitecture.framework come from a Wine for ARM64 that is already on
# this Mac, $WINE_ARM64_LIB. They are only read: the loader is copied to target/arm64-test. The sources are kept here
# because the repository allows no C files.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
. "$ROOT/tools/macos/native-parts.sh"
LIB=${NATIVE_LIB:?no signed loader or no CrossArchitecture.framework (tools/macos/native-parts.sh)}
FRAMEWORK=$LIB/external/CrossArchitecture.framework/Versions/A/CrossArchitecture
OUT=$ROOT/target/arm64-test
LLVM=${LLVM_PREFIX:-/opt/homebrew/opt/llvm}
LLD=${LLD_PREFIX:-/opt/homebrew/opt/lld}
WANT=124d02333d0f2dc4c282f6791e7dd0561fd3bd3101ebbdd2863866ba86efe0c9
[ "$(shasum -a 256 "$FRAMEWORK" | cut -d' ' -f1)" = $WANT ] || { echo "not the CrossArchitecture.framework this was written for: $FRAMEWORK" >&2; exit 1; }
mkdir -p "$OUT/abi" "$OUT/seh" "$OUT/lib"

cat > "$OUT/abi/abi.c" <<'EOF_C'
#include <stdint.h>
#include <stddef.h>
#include <immintrin.h>
int _fltused;
#define API __declspec(dllexport)
#define HOST __declspec(dllimport)
typedef struct { uint64_t a; double b; uint32_t c[3]; } Big;
#define GS(name, type) static type name(uint32_t at) { type v; __asm__ volatile("mov %%gs:(%1), %0" : "=r"(v) : "r"((uint64_t)at)); return v; }
GS(gs8, uint8_t) GS(gs16, uint16_t) GS(gs64, uint64_t)
/* The form the title has, with the displacement in the instruction. */
static inline uint8_t *teb_of(void) { uint8_t *t; __asm__("movq %%gs:0x30, %0" : "=r"(t)); return t; }

HOST uint64_t h_ints(int8_t, uint8_t, int16_t, uint16_t, int32_t, uint32_t, int64_t, uint64_t);
HOST double h_floats(float, double, float, double, float, double);
HOST float h_mixed(int32_t, double, int64_t, float, double, int32_t, float);
HOST uint64_t h_twelve(uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t);
HOST void h_struct(Big *, const Big *);
HOST void h_vector(__m128 *, const __m128 *, uint32_t);
typedef struct { float x, y; } Pair;
typedef struct { uint8_t a, b, c; } Three;
HOST Pair h_pair(Pair, float, uint16_t);
HOST Big h_big(uint32_t, Big, float, Three, Big);
HOST uint64_t h_generic(const void *, uint64_t, uint32_t, uint64_t, uint64_t, uint64_t);
HOST uint8_t h_bool(uint8_t, uint8_t);
HOST int8_t h_i8(int8_t);
HOST int16_t h_i16(int16_t);
HOST int32_t h_i32(int32_t);
HOST float h_f32(float);
HOST void h_nothing(void);
HOST uint64_t h_depth(uint64_t (*)(uint64_t), uint64_t);
HOST double h_third(void);
HOST uint32_t h_last_error(void);
HOST void *h_teb(void);
HOST void h_clobber(void);

/* Implicit TLS without a C runtime. */
__attribute__((section(".tls"))) char _tls_start = 0;
__attribute__((section(".tls$ZZZ"))) char _tls_end = 0;
uint32_t _tls_index = 0;
__attribute__((section(".CRT$XLA"))) void *__xl_a = 0;
__attribute__((section(".CRT$XLZ"))) void *__xl_z = 0;
typedef struct { uint64_t start, end, index, callbacks; uint32_t zero_fill, characteristics; } tls_dir;
const tls_dir _tls_used = {(uint64_t)&_tls_start, (uint64_t)&_tls_end, (uint64_t)&_tls_index, (uint64_t)(&__xl_a + 1), 0, 0};
__declspec(thread) uint64_t tl_value = 0x5eed;

/* ---- x86-64 code calls ARM64 code ---- */
/* Small integers with everything above them set, as Windows allows. */
uint64_t dirty(void);
__asm__(".globl dirty\n"
    "dirty:\n subq $72, %rsp\n"
    " movabsq $0xdeadbeefcafef080, %rcx\n"   /* i8  -128 */
    " movabsq $0xdeadbeefcafeffc8, %rdx\n"   /* u8   200 */
    " movabsq $0xdeadbeefcafe8000, %r8\n"    /* i16 -32768 */
    " movabsq $0xdeadbeefcafeea60, %r9\n"    /* u16 60000 */
    " movabsq $0xdeadbeef80000000, %rax\n movq %rax, 32(%rsp)\n"  /* i32 min */
    " movabsq $0xdeadbeefee6b2800, %rax\n movq %rax, 40(%rsp)\n"  /* u32 4000000000 */
    " movq $-5, 48(%rsp)\n movq $-6, 56(%rsp)\n"
    " callq *__imp_h_ints(%rip)\n addq $72, %rsp\n retq\n");
uint8_t dirty_bool(void);
__asm__(".globl dirty_bool\n"
    "dirty_bool:\n subq $40, %rsp\n movabsq $0xdeadbeefcafe0100, %rcx\n movabsq $0xdeadbeefcafe0001, %rdx\n"
    " callq *__imp_h_bool(%rip)\n addq $40, %rsp\n retq\n");
/* What a function must leave alone: rbx rbp rsi rdi r12-r15 xmm6-xmm15. The number of those that changed. */
uint32_t preserved(void);
__asm__(".globl preserved\n"
    "preserved:\n pushq %rbx\n pushq %rbp\n pushq %rsi\n pushq %rdi\n pushq %r12\n pushq %r13\n pushq %r14\n pushq %r15\n"
    " subq $200, %rsp\n"
    " movups %xmm6, 32(%rsp)\n movups %xmm7, 48(%rsp)\n movups %xmm8, 64(%rsp)\n movups %xmm9, 80(%rsp)\n movups %xmm10, 96(%rsp)\n"
    " movups %xmm11, 112(%rsp)\n movups %xmm12, 128(%rsp)\n movups %xmm13, 144(%rsp)\n movups %xmm14, 160(%rsp)\n movups %xmm15, 176(%rsp)\n"
    " movq $101, %rbx\n movq $102, %rbp\n movq $103, %rsi\n movq $104, %rdi\n movq $105, %r12\n movq $106, %r13\n movq $107, %r14\n movq $108, %r15\n"
    " .irp n, 6,7,8,9,10,11,12,13,14,15\n movq $\\n, %rax\n movq %rax, %xmm\\n\n punpcklqdq %xmm\\n, %xmm\\n\n .endr\n"
    " callq *__imp_h_clobber(%rip)\n"
    " xorl %ecx, %ecx\n"
    " .macro same reg, value\n cmpq $\\value, \\reg\n setne %al\n movzbl %al, %eax\n addl %eax, %ecx\n .endm\n"
    " same %rbx, 101\n same %rbp, 102\n same %rsi, 103\n same %rdi, 104\n same %r12, 105\n same %r13, 106\n same %r14, 107\n same %r15, 108\n"
    " .irp n, 6,7,8,9,10,11,12,13,14,15\n movq %xmm\\n, %rdx\n same %rdx, \\n\n punpckhqdq %xmm\\n, %xmm\\n\n movq %xmm\\n, %rdx\n same %rdx, \\n\n .endr\n"
    " movl %ecx, %eax\n"
    " movups 32(%rsp), %xmm6\n movups 48(%rsp), %xmm7\n movups 64(%rsp), %xmm8\n movups 80(%rsp), %xmm9\n movups 96(%rsp), %xmm10\n"
    " movups 112(%rsp), %xmm11\n movups 128(%rsp), %xmm12\n movups 144(%rsp), %xmm13\n movups 160(%rsp), %xmm14\n movups 176(%rsp), %xmm15\n"
    " addq $200, %rsp\n popq %r15\n popq %r14\n popq %r13\n popq %r12\n popq %rdi\n popq %rsi\n popq %rbp\n popq %rbx\n retq\n");

API uint64_t g_dirty(void) { return dirty(); }
API uint32_t g_dirty_bool(void) { return dirty_bool(); }
API uint32_t g_preserved(void) { return preserved(); }
API double g_call_floats(void) { return h_floats(1.5f, 2.25, -3.5f, 1e300, 0.125f, -1e300); }
API float g_call_mixed(void) { return h_mixed(-7, 0.5, -9000000000ll, 2.5f, 1024.0, -3, 0.25f); }
API uint64_t g_call_twelve(void) { return h_twelve(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12); }
API int g_call_struct(void) {
    Big in = {0x1122334455667788, -2.5, {7, 8, 9}}, out = {0};
    h_struct(&out, &in);
    return out.a == ~in.a && out.b == 5.0 && out.c[0] == 9 && out.c[1] == 8 && out.c[2] == 7;
}
API int g_call_vector(void) {
    __m128 in = _mm_set_ps(4, 3, 2, 1), out;
    h_vector(&out, &in, 3);
    float f[4];
    _mm_storeu_ps(f, out);
    return f[0] == 3 && f[1] == 6 && f[2] == 9 && f[3] == 12;
}
/* Structs by value: of 8 bytes in a register, of 3 and 32 behind a pointer, a large result where the caller says. */
static const Big big_in = {0x1122334455667788, -2.5, {7, 8, 9}};
static int same(Big a, Big b) { return a.a == b.a && a.b == b.b && a.c[0] == b.c[0] && a.c[1] == b.c[1] && a.c[2] == b.c[2]; }
API int g_call_values(void) {
    Pair p = h_pair((Pair){1.5f, -2}, 4, 3);
    Big more = big_in;
    more.a++;
    Big r = h_big(5, big_in, 0.5f, (Three){1, 2, 3}, more);
    return p.x == -2 * 4 && p.y == 1.5f + 3 && r.a == big_in.a + more.a + 5 && r.b == -2.5 + 0.5 && r.c[0] == 1 && r.c[1] == 2 && r.c[2] == 3 && more.a == big_in.a + 1;
}
API uint64_t g_call_generic(void) { return h_generic(&big_in, 2, 3, 4, 5, 6); }
API Pair g_pair(Pair p, float f, uint16_t n) { return (Pair){p.y * f, p.x + n}; }
API Big g_big(uint32_t n, Big a, float f, Three t, Big b) {
    Big r = {a.a + b.a + n, a.b + f, {t.a, t.b, t.c}};
    a.a = b.a = 0; /* its own copies */
    return r;
}
API int g_same(const Big *a) { return same(*a, big_in); }
/* Results: only the low bits of a small one count. */
API int g_results(void) {
    return h_i8(-128) == 127 && h_i8(5) == -6 && h_i16(-32768) == 32767 && h_i32(-1) == 0 && h_i32(5) == -6 && h_f32(1.5f) == 3.0f
        && h_bool(1, 1) == 1 && h_bool(1, 0) == 0;
}
/* A jump to an ARM64 function in place of a call: it returns to the caller of this one. */
int32_t g_tail(int32_t);
__asm__(".globl g_tail\ng_tail:\n jmpq *__imp_h_i32(%rip)\n");
/* The address of an ARM64 function, through x86-64 code. */
API void *g_address(void) { return (void *)h_i32; }

/* ---- ARM64 code calls x86-64 code ---- */
API uint64_t g_ints(int8_t a, uint8_t b, int16_t c, uint16_t d, int32_t e, uint32_t f, int64_t g, uint64_t h) {
    return (uint64_t)(int64_t)a * 3 + b * 5ull + (uint64_t)(int64_t)c * 7 + d * 11ull + (uint64_t)(int64_t)e * 13 + f * 17ull + (uint64_t)g * 19 + h * 23;
}
API double g_floats(float a, double b, float c, double d, float e, double f) { return a + b * 2 + c * 4 + (d + f) + e * 8; }
API float g_mixed(int32_t a, double b, int64_t c, float d, double e, int32_t f, float g) { return (float)(a + b * 2 + (double)c / 1e9 + d * 4 + e + f * 16 + g); }
API uint64_t g_twelve(uint64_t a, uint64_t b, uint64_t c, uint64_t d, uint64_t e, uint64_t f, uint64_t g, uint64_t h, uint64_t i, uint64_t j, uint64_t k, uint64_t l) {
    return a + b * 10 + c * 100 + d * 1000 + e * 10000 + f * 100000 + g * 1000000 + h * 10000000 + i * 100000000 + j * 1000000000 + k * 10000000000 + l * 100000000000;
}
API void g_struct(Big *out, const Big *in) { out->a = ~in->a; out->b = in->b * -2; for (int i = 0; i < 3; i++) out->c[i] = in->c[2 - i]; }
API uint8_t g_bool(uint8_t a, uint8_t b) { return a && b; }
API int8_t g_i8(int8_t a) { return ~a; }
API int16_t g_i16(int16_t a) { return ~a; }
API int32_t g_i32(int32_t a) { return ~a; }
API float g_f32(float a) { return a * 2; }
API void g_nothing(void) {}

/* ---- nested ---- */
API uint64_t g_depth(uint64_t n) { return n == 0 ? 1 : 1 + h_depth(g_depth, n - 1); }

/* ---- gs, implicit TLS ---- */
API int g_gs(void) {
    uint8_t *teb = teb_of();
    __asm__ volatile("movl $0x1234, %%gs:0x68" ::: "memory");
    uint8_t here;
    int ok = teb == h_teb() && gs64(0x30) == (uint64_t)teb && h_last_error() == 0x1234;
    ok = ok && gs16(0x68) == 0x1234 && gs8(0x68) == 0x34 && *(uint32_t *)(teb + 0x68) == 0x1234;
    return ok && (uint64_t)&here < gs64(8) && (uint64_t)&here > gs64(0x10);
}
API uint64_t g_tls(uint64_t add) { return tl_value += add; }

/* ---- floating-point modes, AVX2 ---- */
API int g_modes(void) {
    unsigned before = _mm_getcsr();
    volatile float one = 1, three = 3, tiny = 1e-39f;
    _mm_setcsr((before & ~0x6000u) | 0x4000 | 0x8040); /* round up, flush and read denormals as zero */
    float up = one / three;
    double host = h_third();                            /* 1/3 as ARM64 code rounds it: to nearest */
    float again = one / three;
    float flushed = tiny * one;
    unsigned kept = _mm_getcsr() & 0xe040;
    _mm_setcsr(before);
    float nearest = one / three;
    volatile double done = 1, dthree = 3;
    return again == up && flushed == 0 && kept == 0xc040 && host == done / dthree && up >= nearest && tiny * one != 0;
}
__attribute__((target("avx2,fma"))) API int g_avx2(void) {
    int info[4];
    __asm__("cpuid" : "=a"(info[0]), "=b"(info[1]), "=c"(info[2]), "=d"(info[3]) : "a"(7), "c"(0));
    if (!(info[1] & (1 << 5))) return 2;
    uint32_t in[8] = {1, 2, 3, 4, 5, 6, 7, 8}, out[8];
    float f[8];
    __m256i v = _mm256_loadu_si256((const __m256i *)in);
    v = _mm256_permutevar8x32_epi32(_mm256_mullo_epi32(v, v), _mm256_set_epi32(0, 1, 2, 3, 4, 5, 6, 7));
    _mm256_storeu_si256((__m256i *)out, v);
    __m256 w = _mm256_fmadd_ps(_mm256_cvtepi32_ps(v), _mm256_set1_ps(2), _mm256_set1_ps(0.5f));
    _mm256_storeu_ps(f, w);
    for (int i = 0; i < 8; i++) if (out[i] != (8u - i) * (8u - i) || f[i] != out[i] * 2 + 0.5f) return 0;
    return 1;
}

/* ---- threads, time ---- */
API uint64_t g_worker(volatile uint64_t *shared, uint64_t rounds) {
    uint8_t *teb = teb_of();
    uint64_t wrong = 0;
    for (uint64_t i = 0; i < rounds; i++) {
        __atomic_fetch_add(shared, 1, __ATOMIC_SEQ_CST);
        wrong += h_i32((int32_t)i) != ~(int32_t)i;
        wrong += (uint8_t *)h_teb() != teb;
        wrong += h_f32((float)(i & 1023)) != (float)(i & 1023) * 2;
        tl_value++;
    }
    return wrong;
}
API void g_calls(uint64_t n) { while (n--) h_nothing(); }

/* ---- code that is changed ---- */
__attribute__((noinline)) API uint32_t g_patched(void) { __asm__ volatile("nop"); return 0x11111111; }
EOF_C
cat > "$OUT/abi/host.def" <<'EOF_DEF'
LIBRARY silica-test.dll
EXPORTS
h_ints
h_floats
h_mixed
h_twelve
h_struct
h_vector
h_pair
h_big
h_generic
h_bool
h_i8
h_i16
h_i32
h_f32
h_nothing
h_depth
h_third
h_last_error
h_teb
h_clobber
EOF_DEF
cat > "$OUT/seh/seh.c" <<'EOF_SEH'
#include <stdint.h>
#include <stddef.h>
int _fltused;
#define API __declspec(dllexport)
#define HOST __declspec(dllimport)
#define NOINLINE __declspec(noinline)
typedef struct { uint32_t code, flags; void *rec; uint8_t *address; uint32_t n; uint64_t info[15]; } Record;
typedef struct { Record *rec; uint8_t *ctx; } Pointers;
typedef struct { uint32_t begin, end, unwind; } Function;
typedef struct { uint8_t *pc, *base; Function *function; uint8_t *frame, *target; uint8_t *ctx; void *handler; uint32_t *data; void *history; uint32_t scope, fill; } Dispatcher;
typedef void (*Thunk)(void);
HOST void RaiseException(uint32_t, uint32_t, uint32_t, const uint64_t *);
HOST void RtlUnwindEx(void *, void *, Record *, void *, void *, void *);
HOST void RtlCaptureContext(void *);
HOST Function *RtlLookupFunctionEntry(uint64_t, uint64_t *, void *);
HOST void *RtlVirtualUnwind(uint32_t, uint64_t, uint64_t, Function *, void *, void **, uint64_t *, void *);
HOST void *AddVectoredExceptionHandler(uint32_t, int32_t (*)(Pointers *));
HOST uint32_t RemoveVectoredExceptionHandler(void *);
HOST uint64_t h_call(uint64_t (*)(uint64_t), uint64_t);
#define REG(ctx, r) (*(uint64_t *)((ctx) + 0x78 + 8 * (r)))
#define RIP(ctx) (*(uint64_t *)((ctx) + 0xf8))
#define FLAGS(ctx) (*(uint32_t *)((ctx) + 0x44))
#define MXCSR(ctx) (*(uint32_t *)((ctx) + 0x34))

void *memcpy(void *to, const void *from, size_t n) { void *r = to; __asm__ volatile("rep movsb" : "+D"(to), "+S"(from), "+c"(n)::"memory"); return r; }

/* As Microsoft's: the scopes of a function's __try blocks. */
int __C_specific_handler(Record *rec, uint8_t *frame, uint8_t *ctx, Dispatcher *d) {
    struct { uint32_t begin, end, handler, jump; } *s = (void *)(d->data + 1);
    uint32_t count = *d->data, pc = (uint32_t)(d->pc - d->base), target = (uint32_t)(d->target - d->base);
    for (uint32_t i = d->scope; i < count; i++) {
        if (pc < s[i].begin || pc >= s[i].end) continue;
        if (!(rec->flags & 0x66)) {
            if (!s[i].jump) continue;
            if (s[i].handler != 1) {
                Pointers p = {rec, ctx};
                int r = ((int (*)(Pointers *, void *))(d->base + s[i].handler))(&p, frame);
                if (r < 0) return 0;
                if (r == 0) continue;
            }
            RtlUnwindEx(frame, d->base + s[i].jump, rec, (void *)(uint64_t)rec->code, d->ctx, d->history);
        } else {
            if ((rec->flags & 0x20) && target >= s[i].begin && target < s[i].end) return 1;
            if (s[i].jump) { if ((rec->flags & 0x20) && target == s[i].jump) return 1; continue; }
            d->scope = i + 1;
            ((void (*)(int, void *))(d->base + s[i].handler))(1, frame);
        }
    }
    return 1;
}

/* ---- faults ---- */
static __declspec(thread) Record last;
static int note(Pointers *p, uint32_t want) { last = *p->rec; return p->rec->code == want; }
/* Implicit TLS without a C runtime. */
__attribute__((section(".tls"))) char _tls_start = 0;
__attribute__((section(".tls$ZZZ"))) char _tls_end = 0;
uint32_t _tls_index = 0;
__attribute__((section(".CRT$XLA"))) void *__xl_a = 0;
__attribute__((section(".CRT$XLZ"))) void *__xl_z = 0;
typedef struct { uint64_t start, end, index, callbacks; uint32_t zero_fill, characteristics; } tls_dir;
const tls_dir _tls_used = {(uint64_t)&_tls_start, (uint64_t)&_tls_end, (uint64_t)&_tls_index, (uint64_t)(&__xl_a + 1), 0, 0};

void f_read(void); void f_write(void); void f_div(void); void f_int3(void); void f_ud2(void); void f_canon(void);
extern uint8_t at_read[], at_write[], at_div[], at_int3[], at_ud2[];
__asm__(
    "f_read:\n movl $0x10, %eax\n at_read: movl (%rax), %eax\n retq\n"
    "f_write:\n movl $0x28, %eax\n at_write: movl %eax, (%rax)\n retq\n"
    "f_div:\n xorl %ecx, %ecx\n xorl %edx, %edx\n movl $5, %eax\n at_div: divl %ecx\n retq\n"
    "f_int3:\n nop\n at_int3: int3\n retq\n"
    "f_ud2:\n nop\n at_ud2: ud2\n retq\n"
    "f_canon:\n movabsq $0x8000000000000000, %rax\n movl (%rax), %eax\n retq\n");
static NOINLINE int caught(Thunk f, uint32_t want) {
    __try { f(); } __except (note((Pointers *)_exception_info(), want)) { return _exception_code() == want; }
    return 0;
}
API int g_read(void) { return caught(f_read, 0xc0000005) && last.n == 2 && last.info[0] == 0 && last.info[1] == 0x10 && last.address == at_read; }
API int g_write(void) { return caught(f_write, 0xc0000005) && last.n == 2 && last.info[0] == 1 && last.info[1] == 0x28 && last.address == at_write; }
API int g_div(void) { return caught(f_div, 0xc0000094) && last.address == at_div; }
API int g_int3(void) { return caught(f_int3, 0x80000003) && last.address == at_int3; }
API int g_ud2(void) { return caught(f_ud2, 0xc000001d) && last.address == at_ud2; }
API int g_canon(void) { return caught(f_canon, 0xc0000005); }
/* A call of an address without code: the fault is there, the caller found by its return address. */
static Thunk volatile nowhere;
static NOINLINE void call_null(void) { nowhere(); __asm__ volatile("nop"); }
API int g_null(void) { return caught(call_null, 0xc0000005) && last.info[0] == 8 && last.info[1] == 0 && last.address == 0; }

/* ---- going on where it was ---- */
uint64_t dump[17 + 32], good = 0x600d;
static uint8_t seen[0x4d0];
extern uint8_t at_regs[];
void regs(void);
__asm__("regs:\n pushq %rbx\n pushq %rbp\n pushq %rsi\n pushq %rdi\n pushq %r12\n pushq %r13\n pushq %r14\n pushq %r15\n subq $168, %rsp\n"
    " .irp n, 6,7,8,9,10,11,12,13,14,15\n movups %xmm\\n, 16*(\\n-6)(%rsp)\n .endr\n"
    " .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15\n movl $0x100+\\n, %eax\n movq %rax, %xmm\\n\n punpcklqdq %xmm\\n, %xmm\\n\n .endr\n"
    " pushq $0x8d5\n popfq\n"
    " movq $1, %rax\n movq $2, %rcx\n movq $3, %rdx\n movq $4, %rbx\n movq $6, %rbp\n movq $7, %rsi\n movq $8, %rdi\n movq $9, %r8\n"
    " movq $10, %r9\n movq $0x18, %r10\n movq $12, %r11\n movq $13, %r12\n movq $14, %r13\n movq $15, %r14\n movq $16, %r15\n"
    "at_regs: movq (%r10), %r11\n"
    " movq %rax, dump+0(%rip)\n movq %rcx, dump+8(%rip)\n movq %rdx, dump+16(%rip)\n movq %rbx, dump+24(%rip)\n movq %rbp, dump+40(%rip)\n"
    " movq %rsi, dump+48(%rip)\n movq %rdi, dump+56(%rip)\n movq %r8, dump+64(%rip)\n movq %r9, dump+72(%rip)\n movq %r10, dump+80(%rip)\n"
    " movq %r11, dump+88(%rip)\n movq %r12, dump+96(%rip)\n movq %r13, dump+104(%rip)\n movq %r14, dump+112(%rip)\n movq %r15, dump+120(%rip)\n"
    " pushfq\n popq %rax\n movq %rax, dump+128(%rip)\n"
    " .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15\n movups %xmm\\n, dump+136+16*\\n(%rip)\n .endr\n"
    " .irp n, 6,7,8,9,10,11,12,13,14,15\n movups 16*(\\n-6)(%rsp), %xmm\\n\n .endr\n"
    " addq $168, %rsp\n popq %r15\n popq %r14\n popq %r13\n popq %r12\n popq %rdi\n popq %rsi\n popq %rbp\n popq %rbx\n retq\n");
static int32_t repair(Pointers *p) {
    if (p->rec->address != at_regs) return 0;
    for (int i = 0; i < 0x4d0; i++) seen[i] = p->ctx[i];
    REG(p->ctx, 10) = (uint64_t)&good;
    return -1;
}
static uint32_t kept(uint64_t (*reg)(int), uint64_t (*xmm)(int), uint64_t r10, uint64_t r11) {
    static const uint64_t want[16] = {1, 2, 3, 4, 0, 6, 7, 8, 9, 10, 0, 0, 13, 14, 15, 16};
    uint32_t bad = 0;
    for (int i = 0; i < 16; i++) bad += i != 4 && reg(i) != (i == 10 ? r10 : i == 11 ? r11 : want[i]);
    for (int i = 0; i < 32; i++) bad += xmm(i) != 0x100u + i / 2;
    return bad;
}
static uint64_t seen_reg(int i) { return REG(seen, i); }
static uint64_t seen_xmm(int i) { return *(uint64_t *)(seen + 0x1a0 + 8 * i); }
static uint64_t dump_reg(int i) { return dump[i]; }
static uint64_t dump_xmm(int i) { return dump[17 + i]; }
/* The registers that were wrong in the handler's context, and after it (from bit 8), the flags (bit 16, 17). */
API uint32_t g_regs(void) {
    void *h = AddVectoredExceptionHandler(1, repair);
    regs();
    RemoveVectoredExceptionHandler(h);
    return kept(seen_reg, seen_xmm, 0x18, 12) | kept(dump_reg, dump_xmm, (uint64_t)&good, 0x600d) << 8
        | (uint32_t)((FLAGS(seen) & 0x8d5) != 0x8d5 || RIP(seen) != (uint64_t)at_regs) << 16 | (uint32_t)((dump[16] & 0x8d5) != 0x8d5) << 17;
}
/* The same from a filter; and the rounding mode, in the context and after it. */
static uint32_t noted_mxcsr;
static int mend(Pointers *p) { noted_mxcsr = MXCSR(p->ctx); REG(p->ctx, 0) = (uint64_t)&good; return -1; }
static NOINLINE uint32_t load_at(uint64_t at) { uint32_t v; __asm__ volatile("movl (%1), %0" : "=r"(v) : "a"(at)); return v; }
static void setcsr(uint32_t v) { __asm__ volatile("ldmxcsr %0" :: "m"(v)); }
static uint32_t getcsr(void) { uint32_t v; __asm__ volatile("stmxcsr %0" : "=m"(v)); return v; }
API int g_filter_continues(void) {
    uint32_t before = getcsr(), v = 0;
    setcsr(0xdfc0); /* up, results and operands flushed */
    __try { v = load_at(0x20); } __except (mend((Pointers *)_exception_info())) { v = 1; }
    uint32_t after = getcsr() & 0xffc0;
    setcsr(before);
    return v == 0x600d && (noted_mxcsr & 0xffc0) == 0xdfc0 && after == 0xdfc0;
}
static int32_t skip_int3(Pointers *p) { if (p->rec->code != 0x80000003) return 0; RIP(p->ctx) += 1; return -1; }
API int g_step_over(void) {
    void *h = AddVectoredExceptionHandler(1, skip_int3);
    f_int3();
    return RemoveVectoredExceptionHandler(h) == 1;
}
/* The console's instructions that a Mac has not, which stage 1's loader does in a vectored handler: clzero, monitorx, mwaitx, rdpru, and
   SSE4a's extrq, insertq, movntss. Each has to come as an illegal instruction at its own address. */
extern uint8_t amd[];
uint64_t run_amd(void);
__asm__("run_amd:\n movl $1, %eax\n xorl %ecx, %ecx\n xorl %edx, %edx\n"
    "amd: .byte 0x0f,0x01,0xfc\n .byte 0x0f,0x01,0xfa\n .byte 0x0f,0x01,0xfb\n .byte 0x0f,0x01,0xfd\n"
    " .byte 0x66,0x0f,0x78,0xc0,0x08,0x08\n .byte 0xf2,0x0f,0x78,0xc1,0x08,0x08\n .byte 0xf3,0x0f,0x2b,0x02\n addl $1, %eax\n retq\n"
    "run_waits:\n movl %ecx, %eax\n2: .byte 0x0f,0x01,0xfa\n decl %eax\n jnz 2b\n retq\n");
void run_waits(uint32_t);
static const uint8_t amd_at[] = {0, 3, 6, 9, 12, 18, 24, 28};
static uint32_t amd_seen;
static int32_t skip_amd(Pointers *p) {
    if (p->rec->code != 0xc000001d || p->rec->address != (uint8_t *)RIP(p->ctx)) return 0;
    for (int i = 0; i < 7; i++) if (p->rec->address == amd + amd_at[i]) { amd_seen |= 1u << i; RIP(p->ctx) = (uint64_t)amd + amd_at[i + 1]; return -1; }
    RIP(p->ctx) += 3;
    return -1;
}
/* The ones that came, a bit each; bit 7: the code behind them ran with its registers. */
API uint32_t g_amd(void) {
    void *h = AddVectoredExceptionHandler(1, skip_amd);
    amd_seen = 0;
    uint32_t ok = run_amd() == 2;
    RemoveVectoredExceptionHandler(h);
    return amd_seen | ok << 7;
}
API void g_waits(uint32_t n) { void *h = AddVectoredExceptionHandler(1, skip_amd); run_waits(n); RemoveVectoredExceptionHandler(h); }
static int resume_raise(Pointers *p) { return p->rec->code == 0xe0000001 ? -1 : 0; }
API int g_raise_continues(void) {
    int r = 0;
    uint64_t a[3] = {11, 22, 33};
    __try { RaiseException(0xe0000001, 0, 3, a); r = 1; } __except (resume_raise((Pointers *)_exception_info())) { r = 2; }
    return r;
}

/* ---- unwinding ---- */
static __declspec(thread) uint64_t order;
static void raise(uint32_t code) { uint64_t a[2] = {code, 7}; RaiseException(code, 0, 2, a); }
static NOINLINE uint64_t raises(uint64_t code) { raise((uint32_t)code); return 0; }
static NOINLINE uint64_t finally_1(uint64_t code) { uint64_t r = 0; __try { r = raises(code); } __finally { order = order * 10 + 1; } return r; }
static NOINLINE uint64_t faults_2(uint64_t code) { (void)code; uint64_t r = 0; __try { f_read(); } __finally { order = order * 10 + 2; } return r; }
/* x86-64, ARM64, x86-64: the exception goes past our function. */
static NOINLINE uint64_t through(uint64_t code) { uint64_t r = 0; __try { r = h_call(finally_1, code); } __finally { order = order * 10 + 3; } return r; }
static NOINLINE uint64_t through_fault(uint64_t code) { uint64_t r = 0; __try { r = h_call(faults_2, code); } __finally { order = order * 10 + 4; } return r; }
API int g_through(void) {
    order = 0;
    __try { h_call(through, 0xe0000002); } __except (note((Pointers *)_exception_info(), 0xe0000002)) { return order == 13 && last.n == 2 && last.info[0] == 0xe0000002 && last.info[1] == 7; }
    return 0;
}
API int g_through_fault(void) {
    order = 0;
    __try { h_call(through_fault, 0); } __except (note((Pointers *)_exception_info(), 0xc0000005)) { return order == 24; }
    return 0;
}
/* A termination handler that raises itself: it runs once, and the second exception is the one that counts. */
static NOINLINE void finally_raises(void) { __try { raises(0xe0000003); } __finally { order = order * 10 + 5; raises(0xe0000004); } }
static NOINLINE void with_finally(void) { __try { finally_raises(); } __finally { order = order * 10 + 6; } }
API int g_collided(void) {
    order = 0;
    int r = 0;
    __try {
        __try { with_finally(); } __except (_exception_code() == 0xe0000003) { r = 3; }
    } __except (_exception_code() == 0xe0000004) { r = 4; }
    return r == 4 && order == 56;
}
/* An exception inside a filter, dealt with there. */
static int busy_filter(Pointers *p) { uint32_t code = p->rec->code; int inner = caught(f_read, 0xc0000005) && g_through(); return inner && code == 0xe0000005 && p->rec->code == code; }
API int g_in_filter(void) {
    __try { raises(0xe0000005); } __except (busy_filter((Pointers *)_exception_info())) { return 1; }
    return 0;
}
/* An unwind without an exception, as longjmp's: rax is the value given, a __finally between runs. */
uint64_t g_jump(void);
static NOINLINE uint64_t jumps(uint64_t frame, uint64_t target) {
    uint8_t ctx[0x4e0], *c = (uint8_t *)(((uint64_t)ctx + 15) & ~15ull);
    uint64_t r = 0;
    __try { RtlUnwindEx((void *)frame, (void *)target, 0, (void *)77, c, 0); r = 1; } __finally { order = 9; }
    return r;
}
uint64_t jump_from(uint64_t frame, uint64_t target) { order = 0; return jumps(frame, target); }
__asm__(".globl g_jump\n.seh_proc g_jump\ng_jump:\n subq $40, %rsp\n .seh_stackalloc 40\n .seh_endprologue\n"
    " movq %rsp, %rcx\n leaq 1f(%rip), %rdx\n callq jump_from\n int3\n1: addq $1, %rax\n addq $40, %rsp\n retq\n.seh_endproc\n");
API int g_long_jump(void) { return g_jump() == 78 && order == 9; }
/* The stack from the inside, over one of our functions. */
static uint64_t walked[8];
static NOINLINE uint64_t walk(uint64_t n) {
    uint8_t ctx[0x4e0], *c = (uint8_t *)(((uint64_t)ctx + 15) & ~15ull);
    RtlCaptureContext(c);
    for (uint64_t i = 0; i < 8; i++) walked[i] = 0;
    for (uint64_t i = 0; i < n; i++) {
        uint64_t base = 0, frame;
        void *data;
        Function *f = RtlLookupFunctionEntry(RIP(c), &base, 0);
        if (!f) break;
        walked[i] = base + f->begin;
        RtlVirtualUnwind(0, base, RIP(c), f, c, &data, &frame, 0);
    }
    return n;
}
static NOINLINE uint64_t walk_outer(uint64_t n) { uint64_t r = walk(n); __asm__ volatile(""); return r + 1; }
API int g_walk(void) { return walk_outer(2) == 3 && walked[0] == (uint64_t)walk && walked[1] == (uint64_t)walk_outer; }

/* Exceptions inside handlers inside handlers. */
static NOINLINE uint64_t deep(uint64_t n) {
    uint64_t r = 0;
    __try { raises(0xe0000006); } __except (1) { r = n == 0 ? 1 : 1 + h_call(deep, n - 1); }
    return r;
}
API uint64_t g_deep(uint64_t n) { return deep(n); }

API NOINLINE uint64_t g_overflow(uint64_t n) { volatile uint8_t room[512]; room[n & 511] = 1; return n == 0 ? 0 : g_overflow(n + 1) + room[n & 255]; }

/* ---- many ---- */
API uint64_t g_many(uint64_t n) {
    uint64_t wrong = 0;
    for (uint64_t i = 0; i < n; i++) wrong += !g_read() + !g_through() + !g_through_fault() + !g_collided() + (g_raise_continues() != 1);
    return wrong;
}
API uint64_t g_raises(uint64_t n) { uint64_t ok = 0; while (n--) { __try { raises(0xe0000007); } __except (1) { ok++; } } return ok; }
API uint64_t g_faults(uint64_t n) { uint64_t ok = 0; while (n--) { __try { f_read(); } __except (1) { ok++; } } return ok; }

/* ---- memory ---- */
API void g_store(volatile uint8_t *at, uint64_t size, uint64_t stride) { for (uint64_t i = 0; i < size; i += stride) at[i] = (uint8_t)(i / stride + 1); }
/* Locked instructions on an operand that crosses 16 bytes, a cache line, a page. */
API uint32_t g_locked(uint32_t *at) {
    uint32_t v = 5, old = 12, one = 100;
    *at = 7;
    __asm__ volatile("lock xaddl %0, %1" : "+r"(v), "+m"(*at)::"cc");              /* 12, v 7 */
    __asm__ volatile("lock cmpxchgl %2, %1" : "+a"(old), "+m"(*at) : "r"(one) : "cc"); /* 100 */
    __asm__ volatile("lock incl %0" : "+m"(*at)::"cc");                            /* 101 */
    __asm__ volatile("lock orl $0x400, %0" : "+m"(*at)::"cc");                     /* 1125 */
    uint32_t swapped = 3;
    __asm__ volatile("xchgl %0, %1" : "+r"(swapped), "+m"(*at));
    return v == 7 && old == 12 && swapped == 1125 && *at == 3;
}
/* Each of them on an operand of `size` bytes: the results and flags together, to compare with those of an aligned one. */
static uint64_t mixed;
static void mix(uint64_t v) { mixed = (mixed ^ v) * 0x100000001b3ull; mixed ^= mixed >> 29; }
#define FLAGGED(text, type, at, in, start) { type x = (type)(in); uint64_t fl; *(at) = (type)(start); \
    __asm__ volatile("pushq $0x203\n popfq\n lock " text "\n pushfq\n popq %2" : "+r"(x), "+m"(*(at)), "=&r"(fl)::"cc", "memory"); \
    mix(x); mix(*(at)); mix(fl & 0x8d5); }
#define KNOWN(text, type, at, start) { uint64_t fl; *(at) = (type)(start); \
    __asm__ volatile("pushq $0x202\n popfq\n lock " text "\n pushfq\n popq %1" : "+m"(*(at)), "=&r"(fl)::"cc", "memory"); \
    mix(*(at)); mix(fl & 0x8d5); }
/* The kinds by number, for `kinds` of g_locked_every: 0 xadd, 1 add, 2 adc, 3 sub, 4 sbb, 5 and, 6 or, 7 xor, 8 inc, 9 dec, 10 neg, 11 not, 12 and 13 a
   constant, 14 bts, 15 btr, 16 btc, 17 cmpxchg, 18 cmpxchg8b. */
#define KIND(n) if (kinds >> (n) & 1)
#define EVERY(type, s, at, a, b) \
    KIND(0) FLAGGED("xadd" s " %0, %1", type, at, a, b) KIND(1) FLAGGED("add" s " %0, %1", type, at, a, b) KIND(2) FLAGGED("adc" s " %0, %1", type, at, a, b) \
    KIND(3) FLAGGED("sub" s " %0, %1", type, at, a, b) KIND(4) FLAGGED("sbb" s " %0, %1", type, at, a, b) KIND(5) FLAGGED("and" s " %0, %1", type, at, a, b) \
    KIND(6) FLAGGED("or" s " %0, %1", type, at, a, b) KIND(7) FLAGGED("xor" s " %0, %1", type, at, a, b) \
    KIND(8) KNOWN("inc" s " %0", type, at, b) KIND(9) KNOWN("dec" s " %0", type, at, b) KIND(10) KNOWN("neg" s " %0", type, at, b) KIND(11) KNOWN("not" s " %0", type, at, b) \
    KIND(12) KNOWN("add" s " $-3, %0", type, at, b) KIND(13) KNOWN("sub" s " $0x1234, %0", type, at, b) KIND(14) KNOWN("bts" s " $9, %0", type, at, b) \
    KIND(15) KNOWN("btr" s " $3, %0", type, at, b) KIND(16) KNOWN("btc" s " $14, %0", type, at, b) \
    KIND(17) { uint64_t fl, c = (uint64_t)(a) | 0xabcd000000000000ull; type n = (type)(b); *(at) = (type)(a); \
      __asm__ volatile("lock cmpxchg" s " %3, %1\n pushfq\n popq %2" : "+a"(c), "+m"(*(at)), "=&r"(fl) : "r"(n) : "cc"); mix(c); mix(*(at)); mix(fl & 0x8d5); \
      __asm__ volatile("lock cmpxchg" s " %3, %1\n pushfq\n popq %2" : "+a"(c), "+m"(*(at)), "=&r"(fl) : "r"(n) : "cc"); mix(c); mix(*(at)); mix(fl & 0x8d5); }
API uint64_t g_locked_every(uint8_t *at, uint32_t kinds) {
    static const uint64_t v[] = {0, 1, 0xf, 0x7fff, 0x8000, 0xffff, 0x7fffffff, 0x80000000, 0xffffffff, 0x7fffffffffffffff, 0x8000000000000000, ~0ull, 0x123456789abcdef0};
    mixed = 0;
    for (int i = 0; i < 13; i++) for (int k = 0; k < 13; k++) {
        EVERY(uint16_t, "w", (volatile uint16_t *)at, v[i], v[k])
        EVERY(uint32_t, "l", (volatile uint32_t *)at, v[i], v[k])
        EVERY(uint64_t, "q", (volatile uint64_t *)at, v[i], v[k])
        KIND(18) {
        uint32_t low = (uint32_t)v[i], high = (uint32_t)(v[i] >> 32);
        *(volatile uint64_t *)at = (i ^ k) & 1 ? v[i] : v[k];
        uint8_t equal;
        __asm__ volatile("lock cmpxchg8b %0\n sete %3" : "+m"(*(volatile uint64_t *)at), "+a"(low), "+d"(high), "=r"(equal) : "b"((uint32_t)v[k]), "c"(77) : "cc");
        mix(low); mix(high); mix(equal); mix(*(volatile uint64_t *)at);
        }
    }
    return mixed;
}
API void g_locked_adds(uint32_t *at, uint64_t n) { while (n--) __asm__ volatile("lock addl $1, %0" : "+m"(*at)::"cc"); }
EOF_SEH
cat > "$OUT/seh/host.def" <<'EOF_DEF2'
LIBRARY silica-test.dll
EXPORTS
h_call
RaiseException
RtlUnwindEx
RtlCaptureContext
RtlLookupFunctionEntry
RtlVirtualUnwind
AddVectoredExceptionHandler
RemoveVectoredExceptionHandler
EOF_DEF2
(
    cd "$OUT/seh"
    "$LLVM/bin/llvm-dlltool" -m i386:x86-64 -d host.def -l host.lib
    "$LLVM/bin/clang" --target=x86_64-pc-windows-msvc -O2 -ffreestanding -fno-builtin -fms-extensions -fasynchronous-unwind-tables \
        -Wall -c seh.c -o seh.obj
    "$LLD/bin/lld-link" /dll /nodefaultlib /noentry /machine:x64 /out:"$OUT/seh-test.dll" seh.obj host.lib
) &
seh=$!
(
    cd "$OUT/abi"
    "$LLVM/bin/llvm-dlltool" -m i386:x86-64 -d host.def -l host.lib
    "$LLVM/bin/clang" --target=x86_64-pc-windows-msvc -O2 -ffreestanding -fno-builtin -Wall -c abi.c -o abi.obj
    "$LLD/bin/lld-link" /dll /nodefaultlib /noentry /machine:x64 /export:g_tail /out:"$OUT/abi-test.dll" abi.obj host.lib
) &
abi=$!
sh "$ROOT/tools/macos/native-crt-test.sh" "$OUT" > /dev/null &
crt=$!
sh "$ROOT/tools/macos/arm64-lib.sh" > /dev/null
wait $abi
wait $seh
wait $crt

status=0
run() { perl -e 'alarm 60; exec @ARGV' "$OUT/lib/wine.app/Contents/MacOS/wine" "$FRAMEWORK" "$@"; }
# The first two measure times, so they run one after the other; the third is one thread's work, beside them.
run crt "$OUT/crt-test.dll" > "$OUT/crt.log" 2>&1 &
crt=$!
echo "== abi"
run abi "$OUT/abi-test.dll" "${1:-2}" || status=$?
echo "== seh"
run seh "$OUT/seh-test.dll" "${1:-2}" || status=$?
said=$(run overflow "$OUT/seh-test.dll" 2>&1) && status=1
case $said in *"unhandled exception 0xc00000fd"*) echo "ok   an endless recursion ends with a report" ;; *) echo "FAIL an endless recursion: $said"; status=1 ;; esac
echo "== crt"
wait $crt || status=$?
cat "$OUT/crt.log"
if [ -n "${2:-}" ]; then
    echo "== native"
    sh "$ROOT/tools/macos/native-test-pe.sh" "$OUT" > /dev/null
    "$OUT/lib/wine.app/Contents/MacOS/wine" "$FRAMEWORK" native "$OUT/native-test.dll" "$2" "${3:-1}" || status=$?
fi
exit $status
