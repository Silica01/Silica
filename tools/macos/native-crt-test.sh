#!/bin/sh
# Builds the test image of path B's stage 4 (docs/without-wine.md): a
# Windows x86-64 DLL that calls the UCRT and kernel32 functions silica-mac
# provides natively, through their real import names, and checks the
# results.
#
#   tools/macos/native-crt-test.sh [OUT_DIR]   (default target/native-test)
#   cargo run -p silica-mac --target x86_64-apple-darwin --release -- crt-test target/native-test/crt-test.dll
#
# The sources are kept here because the repository allows no C files.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$ROOT/target/native-test}
mkdir -p "$OUT/crt"
OUT=$(cd "$OUT" && pwd)
LLVM=${LLVM_PREFIX:-/opt/homebrew/opt/llvm}
LLD=${LLD_PREFIX:-/opt/homebrew/opt/lld}

cat > "$OUT/crt/ct.c" <<'EOF_CT_C'
#include <stdint.h>
#include <stddef.h>
typedef unsigned short wchar;
typedef char *va_list;
#define va_start(v, l) __builtin_va_start(v, l)
#define va_end(v) __builtin_va_end(v)
int _fltused;
/* Frames over a page probe their stack through __chkstk; the launcher's stacks are mapped whole. */
__asm__(".globl __chkstk\n__chkstk:\n ret\n");

/* UCRT */
__declspec(dllimport) int __stdio_common_vsprintf(uint64_t, char *, size_t, const char *, void *, va_list);
__declspec(dllimport) int __stdio_common_vswprintf(uint64_t, wchar *, size_t, const wchar *, void *, va_list);
__declspec(dllimport) int __stdio_common_vsscanf(uint64_t, const char *, size_t, const char *, void *, va_list);
__declspec(dllimport) long strtol(const char *, char **, int);
__declspec(dllimport) unsigned long strtoul(const char *, char **, int);
__declspec(dllimport) int atoi(const char *);
__declspec(dllimport) int strcmp(const char *, const char *);
__declspec(dllimport) int _stricmp(const char *, const char *);
__declspec(dllimport) size_t strlen(const char *);
__declspec(dllimport) int strcpy_s(char *, size_t, const char *);
__declspec(dllimport) int strcat_s(char *, size_t, const char *);
__declspec(dllimport) char *strtok_s(char *, const char *, char **);
__declspec(dllimport) double sqrt(double);
__declspec(dllimport) double pow(double, double);
__declspec(dllimport) double floor(double);
__declspec(dllimport) float sinf(float);
__declspec(dllimport) void qsort(void *, size_t, size_t, int (*)(const void *, const void *));
__declspec(dllimport) void *bsearch(const void *, const void *, size_t, size_t, int (*)(const void *, const void *));
__declspec(dllimport) void *malloc(size_t);
__declspec(dllimport) void *realloc(void *, size_t);
__declspec(dllimport) void free(void *);
__declspec(dllimport) void *_aligned_malloc(size_t, size_t);
__declspec(dllimport) void _aligned_free(void *);
__declspec(dllimport) int64_t _time64(int64_t *);
__declspec(dllimport) int _gmtime64_s(int *, const int64_t *);
typedef struct FILE FILE;
__declspec(dllimport) FILE *fopen(const char *, const char *);
__declspec(dllimport) size_t fwrite(const void *, size_t, size_t, FILE *);
__declspec(dllimport) size_t fread(void *, size_t, size_t, FILE *);
__declspec(dllimport) int fseek(FILE *, long, int);
__declspec(dllimport) long ftell(FILE *);
__declspec(dllimport) int fclose(FILE *);
__declspec(dllimport) int *_errno(void);
/* kernel32 */
typedef uint32_t (*thread_fn)(void *);
__declspec(dllimport) void *CreateEventW(void *, int, int, const wchar *);
__declspec(dllimport) int SetEvent(void *);
__declspec(dllimport) uint32_t WaitForSingleObject(void *, uint32_t);
__declspec(dllimport) uint32_t WaitForMultipleObjects(uint32_t, void *const *, int, uint32_t);
__declspec(dllimport) int CloseHandle(void *);
__declspec(dllimport) void *CreateThread(void *, size_t, thread_fn, void *, uint32_t, uint32_t *);
__declspec(dllimport) int GetExitCodeThread(void *, uint32_t *);
__declspec(dllimport) uint32_t ResumeThread(void *);
__declspec(dllimport) void AcquireSRWLockExclusive(void **);
__declspec(dllimport) void ReleaseSRWLockExclusive(void **);
__declspec(dllimport) int SleepConditionVariableSRW(void **, void **, uint32_t, uint32_t);
__declspec(dllimport) void WakeAllConditionVariable(void **);
__declspec(dllimport) int InitOnceExecuteOnce(void **, int (*)(void **, void *, void **), void *, void **);
__declspec(dllimport) int WaitOnAddress(volatile void *, void *, size_t, uint32_t);
__declspec(dllimport) void WakeByAddressSingle(void *);
__declspec(dllimport) void *CreateSemaphoreW(void *, int32_t, int32_t, const wchar *);
__declspec(dllimport) int ReleaseSemaphore(void *, int32_t, int32_t *);
__declspec(dllimport) void *CreateThreadpoolWork(void (*)(void *, void *, void *), void *, void *);
__declspec(dllimport) void SubmitThreadpoolWork(void *);
__declspec(dllimport) void WaitForThreadpoolWorkCallbacks(void *, int);
__declspec(dllimport) void CloseThreadpoolWork(void *);
__declspec(dllimport) int MultiByteToWideChar(uint32_t, uint32_t, const char *, int, wchar *, int);
__declspec(dllimport) int WideCharToMultiByte(uint32_t, uint32_t, const wchar *, int, char *, int, const char *, int *);
__declspec(dllimport) void GetSystemTimeAsFileTime(uint64_t *);
__declspec(dllimport) int FileTimeToSystemTime(const uint64_t *, uint16_t *);
__declspec(dllimport) int GetLogicalProcessorInformationEx(uint32_t, void *, uint32_t *);
__declspec(dllimport) int QueryPerformanceCounter(int64_t *);
__declspec(dllimport) void *CreateFileW(const wchar *, uint32_t, uint32_t, void *, uint32_t, uint32_t, void *);
__declspec(dllimport) int WriteFile(void *, const void *, uint32_t, uint32_t *, void *);
__declspec(dllimport) int ReadFile(void *, void *, uint32_t, uint32_t *, void *);
__declspec(dllimport) int SetFilePointerEx(void *, int64_t, int64_t *, uint32_t);
__declspec(dllimport) int GetFileSizeEx(void *, int64_t *);
__declspec(dllimport) int DeleteFileW(const wchar *);
__declspec(dllimport) void *FindFirstFileW(const wchar *, void *);
__declspec(dllimport) int FindClose(void *);
__declspec(dllimport) void *GetModuleHandleW(const wchar *);
__declspec(dllimport) void *GetProcAddress(void *, const char *);
__declspec(dllimport) void *VirtualAlloc(void *, size_t, uint32_t, uint32_t);
__declspec(dllimport) int VirtualProtect(void *, size_t, uint32_t, uint32_t *);
__declspec(dllimport) int VirtualFree(void *, size_t, uint32_t);
__declspec(dllimport) uint32_t GetLastError(void);
__declspec(dllimport) void Sleep(uint32_t);
__declspec(dllimport) void OutputDebugStringA(const char *);

static char *out;
static size_t room, used;
static int failed;
static void put(const char *s) {
    OutputDebugStringA(s); /* as it happens, for a run that ends early */
    while (*s && used + 1 < room) out[used++] = *s++;
    out[used] = 0;
}
#define CHECK(name, cond) do { int c_ = (cond); put(c_ ? "ok   " : "FAIL "); put(name); put("\n"); if (!c_) failed++; } while (0)

static int same(const char *a, const char *b) { return strcmp(a, b) == 0; }
static int fmt(char *b, size_t n, const char *f, ...) {
    va_list v;
    va_start(v, f);
    int r = __stdio_common_vsprintf(2, b, n, f, 0, v);
    va_end(v);
    return r;
}
static int wfmt(wchar *b, size_t n, const wchar *f, ...) {
    va_list v;
    va_start(v, f);
    int r = __stdio_common_vswprintf(4, b, n, f, 0, v);
    va_end(v);
    return r;
}
static int scan(const char *in, const char *f, ...) {
    va_list v;
    va_start(v, f);
    int r = __stdio_common_vsscanf(0, in, (size_t)-1, f, 0, v);
    va_end(v);
    return r;
}
static int by_int(const void *a, const void *b) { return *(const int *)a - *(const int *)b; }

static void *srw, *cv;
static volatile int ready, word;
static uint32_t waker(void *p) {
    (void)p;
    Sleep(20);
    AcquireSRWLockExclusive(&srw);
    ready = 1;
    ReleaseSRWLockExclusive(&srw);
    WakeAllConditionVariable(&cv);
    Sleep(20);
    word = 1;
    WakeByAddressSingle((void *)&word);
    return 7;
}
static int once_runs;
static int once_fn(void **o, void *p, void **c) { (void)o; (void)p; (void)c; once_runs++; return 1; }
static volatile long pool_hits;
static void pool_fn(void *i, void *ctx, void *w) { (void)i; (void)w; __atomic_fetch_add(&pool_hits, (long)(intptr_t)ctx, __ATOMIC_RELAXED); }

__declspec(dllexport) int ct_run(char *buf, size_t n) {
    out = buf; room = n; used = 0; failed = 0;
    char b[256];
    wchar w[64];

    /* printf and scanf */
    fmt(b, sizeof b, "%d|%5s|%-4d|%05.1f|%x|%lld|%c|%%", -42, "ab", 7, 3.14159, 255, 1LL << 40, 'z');
    CHECK("sprintf mixed", same(b, "-42|   ab|7   |003.1|ff|1099511627776|z|%"));
    fmt(b, sizeof b, "%.3e %g %g", 12345.678, 0.0001, 1e20);
    CHECK("sprintf floats", same(b, "1.235e+04 0.0001 1e+20"));
    CHECK("snprintf truncation returns the full length", fmt(b, 4, "%s", "abcdef") == 6 && same(b, "abc"));
    wfmt(w, 64, (const wchar *)L"%s-%d", (const wchar *)L"wide", 5);
    WideCharToMultiByte(65001, 0, w, -1, b, sizeof b, 0, 0);
    CHECK("swprintf with a wide %s", same(b, "wide-5"));
    int i1 = 0; unsigned u1 = 0; float f1 = 0; char s1[16] = {0};
    CHECK("sscanf", scan(" 12 0x1A 2.5 tok", "%d %x %f %15s", &i1, &u1, &f1, s1) == 4 && i1 == 12 && u1 == 26 && f1 == 2.5f && same(s1, "tok"));

    /* strings and conversions */
    CHECK("strtol and Windows' 32-bit long", strtol("123456789012", 0, 10) == 2147483647 && *_errno() == 34);
    CHECK("strtoul hex", strtoul("ff", 0, 16) == 255);
    CHECK("atoi", atoi("  -17x") == -17);
    CHECK("_stricmp", _stricmp("HeLLo", "hello") == 0 && _stricmp("a", "b") < 0);
    char d[8];
    CHECK("strcpy_s fits", strcpy_s(d, sizeof d, "1234567") == 0 && same(d, "1234567"));
    CHECK("strcpy_s too long", strcpy_s(d, sizeof d, "12345678") == 34 && d[0] == 0);
    strcpy_s(d, sizeof d, "ab");
    CHECK("strcat_s", strcat_s(d, sizeof d, "cd") == 0 && same(d, "abcd"));
    char t[] = "a,b,,c";
    char *ctx = 0;
    char *p1 = strtok_s(t, ",", &ctx), *p2 = strtok_s(0, ",", &ctx), *p3 = strtok_s(0, ",", &ctx);
    CHECK("strtok_s", same(p1, "a") && same(p2, "b") && same(p3, "c") && strtok_s(0, ",", &ctx) == 0);

    /* math */
    CHECK("sqrt pow floor", sqrt(81.0) == 9.0 && pow(2.0, 10.0) == 1024.0 && floor(-1.5) == -2.0);
    float sf = sinf(1.5707964f);
    CHECK("sinf", sf > 0.9999f && sf <= 1.0f);

    /* sorting, memory */
    int arr[] = {5, 3, 9, 1, 7};
    qsort(arr, 5, sizeof(int), by_int);
    int key = 7;
    int *found = bsearch(&key, arr, 5, sizeof(int), by_int);
    CHECK("qsort with a Win64 comparator", arr[0] == 1 && arr[2] == 5 && arr[4] == 9);
    CHECK("bsearch", found && *found == 7);
    char *m = malloc(10);
    m = realloc(m, 1000);
    m[999] = 1;
    free(m);
    void *al = _aligned_malloc(100, 256);
    CHECK("_aligned_malloc", al && ((uintptr_t)al & 255) == 0);
    _aligned_free(al);

    /* time */
    int64_t now = _time64(0);
    int tm[9] = {0};
    int64_t zero = 0;
    _gmtime64_s(tm, &zero);
    CHECK("_time64 and _gmtime64_s", now > 1700000000 && tm[5] == 70 && tm[3] == 1 && tm[4] == 0);
    uint64_t ft;
    uint16_t st[8];
    GetSystemTimeAsFileTime(&ft);
    FileTimeToSystemTime(&ft, st);
    CHECK("FILETIME to SYSTEMTIME", st[0] >= 2026 && st[1] >= 1 && st[1] <= 12);
    int64_t q1, q2;
    QueryPerformanceCounter(&q1);
    Sleep(2);
    QueryPerformanceCounter(&q2);
    CHECK("QueryPerformanceCounter moves", q2 > q1);

    /* streams and files */
    FILE *f = fopen("/tmp/silica-ct.txt", "w+");
    CHECK("fopen", f != 0);
    if (f) {
        fwrite("hello file", 1, 10, f);
        fseek(f, 6, 0);
        char r[8] = {0};
        fread(r, 1, 4, f);
        CHECK("fwrite fseek fread ftell", same(r, "file") && ftell(f) == 10);
        fclose(f);
    }
    const wchar *path = (const wchar *)L"Z:\\tmp\\silica-ct2.bin";
    void *h = CreateFileW(path, 0xC0000000u, 0, 0, 2, 0, 0);
    uint32_t nw = 0, nr = 0;
    int64_t size = 0, pos = 0;
    char rb[4] = {0};
    int ok = h != (void *)-1 && WriteFile(h, "wxyz", 4, &nw, 0) && SetFilePointerEx(h, 1, &pos, 0)
        && ReadFile(h, rb, 2, &nr, 0) && GetFileSizeEx(h, &size);
    CHECK("CreateFileW WriteFile SetFilePointerEx ReadFile GetFileSizeEx", ok && nw == 4 && nr == 2 && rb[0] == 'x' && size == 4);
    CloseHandle(h);
    uint8_t fd[592];
    void *fh = FindFirstFileW((const wchar *)L"Z:\\tmp\\silica-ct2.*", fd);
    CHECK("FindFirstFileW", fh != (void *)-1);
    FindClose(fh);
    CHECK("DeleteFileW", DeleteFileW(path) && CreateFileW(path, 0x80000000u, 0, 0, 3, 0, 0) == (void *)-1 && GetLastError() == 2);

    /* synchronisation and threads */
    void *ev = CreateEventW(0, 1, 0, 0);
    CHECK("event times out unset", WaitForSingleObject(ev, 10) == 0x102);
    SetEvent(ev);
    CHECK("event set", WaitForSingleObject(ev, 0) == 0);
    void *sem = CreateSemaphoreW(0, 0, 2, 0);
    ReleaseSemaphore(sem, 2, 0);
    void *both[2] = {ev, sem};
    CHECK("WaitForMultipleObjects all", WaitForMultipleObjects(2, both, 1, 100) == 0);
    CHECK("semaphore counts", WaitForSingleObject(sem, 0) == 0 && WaitForSingleObject(sem, 0) == 0x102);
    uint32_t tid = 0;
    void *th = CreateThread(0, 0, waker, 0, 4 /* suspended */, &tid);
    Sleep(30);
    CHECK("a suspended thread has not run", ready == 0);
    ResumeThread(th);
    AcquireSRWLockExclusive(&srw);
    while (!ready) SleepConditionVariableSRW(&cv, &srw, 2000, 0);
    ReleaseSRWLockExclusive(&srw);
    CHECK("SRW lock and condition variable", ready == 1);
    int zero_v = 0;
    while (word == 0) WaitOnAddress(&word, &zero_v, sizeof word, 2000);
    CHECK("WaitOnAddress", word == 1);
    WaitForSingleObject(th, 2000);
    uint32_t code = 0;
    GetExitCodeThread(th, &code);
    CHECK("thread exit code", code == 7);
    CloseHandle(th);
    void *once = 0;
    InitOnceExecuteOnce(&once, once_fn, 0, 0);
    InitOnceExecuteOnce(&once, once_fn, 0, 0);
    CHECK("InitOnceExecuteOnce", once_runs == 1);
    void *work = CreateThreadpoolWork(pool_fn, (void *)5, 0);
    for (int k = 0; k < 4; k++) SubmitThreadpoolWork(work);
    WaitForThreadpoolWorkCallbacks(work, 0);
    CloseThreadpoolWork(work);
    CHECK("thread pool work", pool_hits == 20);

    /* code pages, system, modules, memory */
    int wn = MultiByteToWideChar(65001, 0, "gr\xc3\xbc\xc3\x9f", -1, w, 64);
    CHECK("MultiByteToWideChar UTF-8", wn == 5 && w[2] == 0xfc && w[3] == 0xdf);
    char back[16];
    CHECK("WideCharToMultiByte UTF-8", WideCharToMultiByte(65001, 0, w, -1, back, 16, 0, 0) == 7 && same(back, "gr\xc3\xbc\xc3\x9f"));
    uint8_t lp[4096];
    uint32_t lpn = sizeof lp;
    CHECK("GetLogicalProcessorInformationEx cores", GetLogicalProcessorInformationEx(0, lp, &lpn) && lpn >= 48 && *(uint32_t *)(lp + 4) == 48);
    void *k32 = GetModuleHandleW((const wchar *)L"kernel32.dll");
    uint64_t (*tick)(void) = (uint64_t (*)(void))GetProcAddress(k32, "GetTickCount64");
    CHECK("GetProcAddress of a host function", tick && tick() > 0);
    CHECK("GetModuleHandleW(NULL)", GetModuleHandleW(0) != 0);
    volatile char *va = VirtualAlloc(0, 65536, 0x3000, 4);
    uint32_t old = 0;
    int vm = va != 0;
    if (vm) {
        va[100] = 5;
        vm = va[100] == 5 && VirtualProtect((void *)va, 4096, 2, &old) && old == 4 && va[100] == 5;
        vm = vm && VirtualFree((void *)va, 0, 0x8000);
    }
    CHECK("VirtualAlloc VirtualProtect VirtualFree", vm);
    return failed;
}
EOF_CT_C
cat > "$OUT/crt/imports.def" <<'EOF_DEF'
LIBRARY ucrtbase.dll
EXPORTS
__stdio_common_vsprintf
__stdio_common_vswprintf
__stdio_common_vsscanf
strtol
strtoul
atoi
strcmp
_stricmp
strlen
strcpy_s
strcat_s
strtok_s
sqrt
pow
floor
sinf
qsort
bsearch
malloc
realloc
free
_aligned_malloc
_aligned_free
_time64
_gmtime64_s
fopen
fwrite
fread
fseek
ftell
fclose
_errno
memset
memcpy
EOF_DEF
cat > "$OUT/crt/kernel32.def" <<'EOF_DEF2'
LIBRARY kernel32.dll
EXPORTS
CreateEventW
SetEvent
WaitForSingleObject
WaitForMultipleObjects
CloseHandle
CreateThread
GetExitCodeThread
ResumeThread
AcquireSRWLockExclusive
ReleaseSRWLockExclusive
SleepConditionVariableSRW
WakeAllConditionVariable
InitOnceExecuteOnce
WaitOnAddress
WakeByAddressSingle
CreateSemaphoreW
ReleaseSemaphore
CreateThreadpoolWork
SubmitThreadpoolWork
WaitForThreadpoolWorkCallbacks
CloseThreadpoolWork
MultiByteToWideChar
WideCharToMultiByte
GetSystemTimeAsFileTime
FileTimeToSystemTime
GetLogicalProcessorInformationEx
QueryPerformanceCounter
CreateFileW
WriteFile
ReadFile
SetFilePointerEx
GetFileSizeEx
DeleteFileW
FindFirstFileW
FindClose
GetModuleHandleW
GetProcAddress
VirtualAlloc
VirtualProtect
VirtualFree
GetLastError
Sleep
OutputDebugStringA
EOF_DEF2
cd "$OUT/crt"
"$LLVM/bin/llvm-dlltool" -m i386:x86-64 -d imports.def -l ucrt.lib
"$LLVM/bin/llvm-dlltool" -m i386:x86-64 -d kernel32.def -l kernel32.lib
"$LLVM/bin/clang" --target=x86_64-pc-windows-msvc -O2 -ffreestanding -fno-builtin -fms-extensions -Wno-incompatible-library-redeclaration \
    -c ct.c -o ct.obj
"$LLD/bin/lld-link" /dll /nodefaultlib /noentry /machine:x64 /out:"$OUT/crt-test.dll" ct.obj ucrt.lib kernel32.lib
echo "$OUT/crt-test.dll"
