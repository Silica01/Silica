//! The UCRT (`api-ms-win-crt-*`) the title and its DLLs import: start-up
//! and exit tables, errno, memory, strings and their secure forms,
//! character classes (MSVC's `_ctype` table), conversions (Windows `long` is
//! 4 bytes), math, time, the "C" locale, the sprintf and sscanf entries,
//! `qsort` and `bsearch` with Win64 comparators, and low-level file I/O.

use super::fmt::{self, Args};
use super::{wide_len, wide_to_string};
use std::ffi::{CStr, c_char, c_void};
use std::sync::Mutex;

unsafe extern "C" {
    #[link_name = "malloc"]
    fn c_malloc(n: usize) -> *mut c_void;
    #[link_name = "calloc"]
    fn c_calloc(a: usize, b: usize) -> *mut c_void;
    #[link_name = "realloc"]
    fn c_realloc(p: *mut c_void, n: usize) -> *mut c_void;
    #[link_name = "free"]
    fn c_free(p: *mut c_void);
    #[link_name = "strtod"]
    fn c_strtod(s: *const c_char, end: *mut *mut c_char) -> f64;
    #[link_name = "strtoll"]
    fn c_strtoll(s: *const c_char, end: *mut *mut c_char, base: i32) -> i64;
    #[link_name = "strtoull"]
    fn c_strtoull(s: *const c_char, end: *mut *mut c_char, base: i32) -> u64;
    #[link_name = "strftime"]
    fn c_strftime(buf: *mut c_char, max: usize, fmt: *const c_char, tm: *const [i64; 7]) -> usize;
    #[link_name = "timegm"]
    fn c_timegm(tm: *mut [i64; 7]) -> i64;
    #[link_name = "mktime"]
    fn c_mktime(tm: *mut [i64; 7]) -> i64;
    #[link_name = "gmtime_r"]
    fn c_gmtime_r(t: *const i64, tm: *mut [i64; 7]) -> *mut c_void;
    #[link_name = "localtime_r"]
    fn c_localtime_r(t: *const i64, tm: *mut [i64; 7]) -> *mut c_void;
    #[link_name = "getentropy"]
    fn c_getentropy(buf: *mut c_void, n: usize) -> i32;
    #[link_name = "open"]
    fn c_open(path: *const c_char, flags: i32, mode: i32) -> i32;
    #[link_name = "close"]
    fn c_close(fd: i32) -> i32;
    #[link_name = "read"]
    fn c_read(fd: i32, buf: *mut c_void, n: usize) -> isize;
    #[link_name = "write"]
    fn c_write(fd: i32, buf: *const c_void, n: usize) -> isize;
    #[link_name = "lseek"]
    fn c_lseek(fd: i32, off: i64, whence: i32) -> i64;
    #[link_name = "__error"]
    fn c_errno() -> *mut i32;
}

// ---- errno: per thread, as the UCRT keeps it ----
thread_local! {
    static ERRNO: std::cell::UnsafeCell<i32> = const { std::cell::UnsafeCell::new(0) };
}
pub fn set_errno(e: i32) {
    // SAFETY: the calling thread's own value.
    ERRNO.with(|v| unsafe { *v.get() = e });
}
pub extern "win64" fn errno_ptr() -> *mut i32 {
    ERRNO.with(|v| v.get())
}
pub unsafe extern "win64" fn get_errno(out: *mut i32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { *out = *errno_ptr() };
    0
}
pub extern "win64" fn set_errno_export(e: i32) -> i32 {
    set_errno(e);
    0
}
fn host_errno() -> i32 {
    // SAFETY: libc's thread-local errno.
    unsafe { *c_errno() }
}

// ---- start-up and exit ----
type Void = unsafe extern "win64" fn();
type IntFn = unsafe extern "win64" fn() -> i32;
pub unsafe extern "win64" fn initterm(first: *const usize, last: *const usize) {
    let mut p = first;
    while p < last {
        // SAFETY: the image's table of constructors, nulls allowed.
        unsafe {
            if *p != 0 {
                std::mem::transmute::<usize, Void>(*p)();
            }
            p = p.add(1);
        }
    }
}
pub unsafe extern "win64" fn initterm_e(first: *const usize, last: *const usize) -> i32 {
    let mut p = first;
    while p < last {
        // SAFETY: as initterm; a nonzero result stops the walk.
        unsafe {
            if *p != 0 {
                let r = std::mem::transmute::<usize, IntFn>(*p)();
                if r != 0 {
                    return r;
                }
            }
            p = p.add(1);
        }
    }
    0
}
/// `_onexit_table_t`: first, last, end.
pub unsafe extern "win64" fn initialize_onexit_table(t: *mut [usize; 3]) -> i32 {
    // SAFETY: the caller's table.
    unsafe { *t = [0; 3] };
    0
}
pub unsafe extern "win64" fn register_onexit(t: *mut [usize; 3], f: usize) -> i32 {
    // SAFETY: a table made by initialize_onexit_table, grown with our allocator.
    unsafe {
        let [first, last, end] = *t;
        let (mut first, mut last, mut end) = (first as *mut usize, last as *mut usize, end as *mut usize);
        if last == end {
            let n = if first.is_null() { 0 } else { end.offset_from(first) as usize };
            let grown = c_realloc(first.cast(), (n * 2).max(8) * 8) as *mut usize;
            if grown.is_null() {
                return -1;
            }
            last = grown.add(n);
            end = grown.add((n * 2).max(8));
            first = grown;
        }
        *last = f;
        last = last.add(1);
        *t = [first as usize, last as usize, end as usize];
    }
    0
}
pub unsafe extern "win64" fn execute_onexit(t: *mut [usize; 3]) -> i32 {
    // SAFETY: as above; runs the registered functions last first.
    unsafe {
        let [first, last, _] = *t;
        *t = [0; 3];
        let (first, mut last) = (first as *mut usize, last as *mut usize);
        while !first.is_null() && last > first {
            last = last.sub(1);
            if *last != 0 {
                std::mem::transmute::<usize, Void>(*last)();
            }
        }
        if !first.is_null() {
            c_free(first.cast());
        }
    }
    0
}
static AT_EXIT: Mutex<Vec<usize>> = Mutex::new(Vec::new());
pub extern "win64" fn crt_atexit(f: usize) -> i32 {
    AT_EXIT.lock().unwrap_or_else(|e| e.into_inner()).push(f);
    0
}
fn run_at_exit() {
    let fs: Vec<usize> = std::mem::take(&mut *AT_EXIT.lock().unwrap_or_else(|e| e.into_inner()));
    for f in fs.into_iter().rev() {
        // SAFETY: a function the image registered.
        unsafe { std::mem::transmute::<usize, Void>(f)() };
    }
}
pub extern "win64" fn exit(code: i32) -> ! {
    run_at_exit();
    std::process::exit(code)
}
pub extern "win64" fn quick_exit(code: i32) -> ! {
    std::process::exit(code)
}
pub extern "win64" fn zero0() -> i32 {
    0
}
pub extern "win64" fn zero1(_a: usize) -> i32 {
    0
}
pub extern "win64" fn none() {}
// Writable: the CRT writes through these pointers (`*__p__commode() = mode`).
static ARGC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);
static ARGV0: &CStr = c"game_scarlett_master.exe";
static WARGV0: [u16; 25] = {
    let s = *b"game_scarlett_master.exe\0";
    let mut w = [0u16; 25];
    let mut i = 0;
    while i < 25 {
        w[i] = s[i] as u16;
        i += 1;
    }
    w
};
/// `__argv`: the array (argv[0], null), and the variable that points to it.
struct Argv([usize; 2], std::sync::OnceLock<usize>);
// SAFETY: pointers to static data only.
unsafe impl Sync for Argv {}
static ARGV: std::sync::OnceLock<Argv> = std::sync::OnceLock::new();
static WARGV: std::sync::OnceLock<Argv> = std::sync::OnceLock::new();
/// `__p___argv` and `__p___wargv` give the address of the variable
/// (`char ***`), not the array: the title reads `*__p___argv()` as argv.
fn argv_variable(a: &'static Argv) -> *const usize {
    a.1.get_or_init(|| a.0.as_ptr() as usize) as *const usize
}
static COMMODE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
pub extern "win64" fn p_argc() -> *const i32 {
    ARGC.as_ptr()
}
pub extern "win64" fn p_argv() -> *const usize {
    argv_variable(ARGV.get_or_init(|| Argv([ARGV0.as_ptr() as usize, 0], std::sync::OnceLock::new())))
}
pub extern "win64" fn p_wargv() -> *const usize {
    argv_variable(WARGV.get_or_init(|| Argv([WARGV0.as_ptr() as usize, 0], std::sync::OnceLock::new())))
}
pub extern "win64" fn p_commode() -> *const i32 {
    COMMODE.as_ptr()
}
pub extern "win64" fn winmain_command_line() -> *const c_char {
    c"".as_ptr()
}
static INVALID_PARAMETER: Mutex<usize> = Mutex::new(0);
pub extern "win64" fn set_invalid_parameter_handler(f: usize) -> usize {
    std::mem::replace(&mut *INVALID_PARAMETER.lock().unwrap_or_else(|e| e.into_inner()), f)
}
pub extern "win64" fn invalid_parameter_noinfo() {
    set_errno(22);
}
pub extern "win64" fn invalid_parameter_noreturn() -> ! {
    eprintln!("silica-mac: _invalid_parameter_noinfo_noreturn from an image");
    std::process::exit(0xc000_0417_u32 as i32)
}
pub unsafe extern "win64" fn wassert(msg: *const u16, file: *const u16, line: u32) -> ! {
    eprintln!("silica-mac: assertion failed: {} ({}:{line})", wide_to_string(msg), wide_to_string(file));
    std::process::exit(3)
}
pub extern "win64" fn seh_filter(_code: u32, _p: usize) -> i32 {
    0 // EXCEPTION_CONTINUE_SEARCH: nothing of the CRT's own to handle
}
pub extern "win64" fn configthreadlocale(_f: i32) -> i32 {
    2 // _DISABLE_PER_THREAD_LOCALE: what was in effect
}

// ---- memory ----
pub unsafe extern "win64" fn realloc(p: *mut c_void, n: usize) -> *mut c_void {
    // SAFETY: a pointer from our allocator.
    unsafe { c_realloc(p, n) }
}
pub unsafe extern "win64" fn calloc_base(a: usize, b: usize) -> *mut c_void {
    // SAFETY: plain allocation.
    unsafe { c_calloc(a, b) }
}
pub unsafe extern "win64" fn free_base(p: *mut c_void) {
    // SAFETY: a pointer from our allocator.
    unsafe { c_free(p) }
}
/// `_aligned_offset_malloc`: the raw block's address is kept just below the aligned one.
pub unsafe extern "win64" fn aligned_offset_malloc(size: usize, align: usize, offset: usize) -> *mut c_void {
    let align = align.max(8).next_power_of_two();
    // SAFETY: a fresh block with room for the alignment and the back pointer.
    unsafe {
        let raw = c_malloc(size + align + 8 + offset) as usize;
        if raw == 0 {
            return std::ptr::null_mut();
        }
        let user = ((raw + 8 + offset + align - 1) & !(align - 1)) - offset;
        *((user - 8) as *mut usize) = raw;
        user as *mut c_void
    }
}
pub unsafe extern "win64" fn aligned_malloc(size: usize, align: usize) -> *mut c_void {
    // SAFETY: as above.
    unsafe { aligned_offset_malloc(size, align, 0) }
}
pub unsafe extern "win64" fn aligned_free(p: *mut c_void) {
    if !p.is_null() {
        // SAFETY: a block from aligned_offset_malloc.
        unsafe { c_free(*((p as usize - 8) as *const *mut c_void)) };
    }
}

// ---- strings ----
fn cs<'a>(p: *const c_char) -> &'a [u8] {
    // SAFETY: the caller's NUL-terminated string.
    unsafe { CStr::from_ptr(p) }.to_bytes()
}
fn ws<'a>(p: *const u16) -> &'a [u16] {
    // SAFETY: as above, UTF-16.
    unsafe { std::slice::from_raw_parts(p, wide_len(p)) }
}
pub unsafe extern "win64" fn strlen(s: *const c_char) -> usize {
    cs(s).len()
}
fn cmp<T: Ord + Copy>(a: &[T], b: &[T], n: usize, fold: impl Fn(T) -> T) -> i32 {
    for i in 0..n {
        let (x, y) = (a.get(i).copied().map(&fold), b.get(i).copied().map(&fold));
        match (x, y) {
            (None, None) => return 0,
            (x, y) if x != y => return if x < y { -1 } else { 1 },
            _ => {}
        }
    }
    0
}
pub unsafe extern "win64" fn strcmp(a: *const c_char, b: *const c_char) -> i32 {
    cmp(cs(a), cs(b), usize::MAX, |c| c)
}
pub unsafe extern "win64" fn stricmp(a: *const c_char, b: *const c_char) -> i32 {
    cmp(cs(a), cs(b), usize::MAX, |c: u8| c.to_ascii_lowercase())
}
pub unsafe extern "win64" fn strnicmp(a: *const c_char, b: *const c_char, n: usize) -> i32 {
    cmp(cs(a), cs(b), n, |c: u8| c.to_ascii_lowercase())
}
pub unsafe extern "win64" fn strcpy(d: *mut c_char, s: *const c_char) -> *mut c_char {
    let b = cs(s);
    // SAFETY: the caller's destination, large enough by contract.
    unsafe {
        std::ptr::copy(b.as_ptr(), d as *mut u8, b.len());
        *d.add(b.len()) = 0;
    }
    d
}
pub unsafe extern "win64" fn strncpy(d: *mut c_char, s: *const c_char, n: usize) -> *mut c_char {
    let b = cs(s);
    // SAFETY: the caller's destination of `n` bytes.
    unsafe {
        let k = b.len().min(n);
        std::ptr::copy(b.as_ptr(), d as *mut u8, k);
        std::ptr::write_bytes(d.add(k), 0, n - k);
    }
    d
}
pub unsafe extern "win64" fn strcat(d: *mut c_char, s: *const c_char) -> *mut c_char {
    // SAFETY: as strcpy, at the destination's end.
    unsafe { strcpy(d.add(cs(d).len()), s) };
    d
}
pub unsafe extern "win64" fn strncat(d: *mut c_char, s: *const c_char, n: usize) -> *mut c_char {
    let b = cs(s);
    let k = b.len().min(n);
    // SAFETY: as strcat.
    unsafe {
        let end = d.add(cs(d).len());
        std::ptr::copy(b.as_ptr(), end as *mut u8, k);
        *end.add(k) = 0;
    }
    d
}
/// The secure copies: 0, or EINVAL/ERANGE with the destination emptied.
unsafe fn secure_copy(d: *mut u8, size: usize, src: &[u8], count: usize, append: bool) -> i32 {
    if d.is_null() || size == 0 {
        return 22;
    }
    // SAFETY: the caller's destination of `size` bytes.
    unsafe {
        let start = if append { (0..size).find(|&i| *d.add(i) == 0).unwrap_or(size) } else { 0 };
        let truncate = count == usize::MAX;
        let k = src.len().min(if truncate { usize::MAX } else { count });
        if start + k >= size {
            if truncate && start < size {
                let k = size - 1 - start;
                std::ptr::copy(src.as_ptr(), d.add(start), k);
                *d.add(size - 1) = 0;
                return 80; // STRUNCATE
            }
            *d = 0;
            return 34;
        }
        std::ptr::copy(src.as_ptr(), d.add(start), k);
        *d.add(start + k) = 0;
    }
    0
}
pub unsafe extern "win64" fn strcpy_s(d: *mut c_char, size: usize, s: *const c_char) -> i32 {
    if s.is_null() {
        return 22;
    }
    // SAFETY: as secure_copy.
    unsafe { secure_copy(d as *mut u8, size, cs(s), usize::MAX - 1, false) }
}
pub unsafe extern "win64" fn strncpy_s(d: *mut c_char, size: usize, s: *const c_char, n: usize) -> i32 {
    if s.is_null() {
        return 22;
    }
    // SAFETY: as secure_copy.
    unsafe { secure_copy(d as *mut u8, size, cs(s), n, false) }
}
pub unsafe extern "win64" fn strcat_s(d: *mut c_char, size: usize, s: *const c_char) -> i32 {
    if s.is_null() {
        return 22;
    }
    // SAFETY: as secure_copy.
    unsafe { secure_copy(d as *mut u8, size, cs(s), usize::MAX - 1, true) }
}
unsafe fn secure_copy_w(d: *mut u16, size: usize, src: &[u16], count: usize, append: bool) -> i32 {
    if d.is_null() || size == 0 {
        return 22;
    }
    // SAFETY: the caller's destination of `size` characters.
    unsafe {
        let start = if append { (0..size).find(|&i| *d.add(i) == 0).unwrap_or(size) } else { 0 };
        let truncate = count == usize::MAX;
        let k = src.len().min(count);
        if start + k >= size {
            if truncate && start < size {
                std::ptr::copy(src.as_ptr(), d.add(start), size - 1 - start);
                *d.add(size - 1) = 0;
                return 80;
            }
            *d = 0;
            return 34;
        }
        std::ptr::copy(src.as_ptr(), d.add(start), k);
        *d.add(start + k) = 0;
    }
    0
}
pub unsafe extern "win64" fn wcscpy_s(d: *mut u16, size: usize, s: *const u16) -> i32 {
    // SAFETY: as secure_copy_w.
    unsafe { secure_copy_w(d, size, ws(s), usize::MAX - 1, false) }
}
pub unsafe extern "win64" fn wcsncpy_s(d: *mut u16, size: usize, s: *const u16, n: usize) -> i32 {
    // SAFETY: as secure_copy_w.
    unsafe { secure_copy_w(d, size, ws(s), n, false) }
}
pub unsafe extern "win64" fn wcscat_s(d: *mut u16, size: usize, s: *const u16) -> i32 {
    // SAFETY: as secure_copy_w.
    unsafe { secure_copy_w(d, size, ws(s), usize::MAX - 1, true) }
}
pub unsafe extern "win64" fn wcsncat_s(d: *mut u16, size: usize, s: *const u16, n: usize) -> i32 {
    // SAFETY: as secure_copy_w.
    unsafe { secure_copy_w(d, size, ws(s), n, true) }
}
pub unsafe extern "win64" fn strcspn(s: *const c_char, set: *const c_char) -> usize {
    let set = cs(set);
    cs(s).iter().position(|c| set.contains(c)).unwrap_or(cs(s).len())
}
pub unsafe extern "win64" fn strspn(s: *const c_char, set: *const c_char) -> usize {
    let set = cs(set);
    cs(s).iter().position(|c| !set.contains(c)).unwrap_or(cs(s).len())
}
pub unsafe extern "win64" fn strpbrk(s: *const c_char, set: *const c_char) -> *const c_char {
    let set = cs(set);
    // SAFETY: inside the caller's string.
    cs(s).iter().position(|c| set.contains(c)).map_or(std::ptr::null(), |i| unsafe { s.add(i) })
}
/// strtok_s's walk: the next token of `s` (or of `*ctx`), ending it with a NUL.
unsafe fn tok(s: *mut c_char, delim: *const c_char, ctx: *mut *mut c_char) -> *mut c_char {
    let set = cs(delim).to_vec();
    // SAFETY: the caller's string and context.
    unsafe {
        let mut p = if s.is_null() { *ctx } else { s };
        if p.is_null() {
            return std::ptr::null_mut();
        }
        while *p != 0 && set.contains(&(*p as u8)) {
            p = p.add(1);
        }
        if *p == 0 {
            *ctx = p;
            return std::ptr::null_mut();
        }
        let start = p;
        while *p != 0 && !set.contains(&(*p as u8)) {
            p = p.add(1);
        }
        if *p != 0 {
            *p = 0;
            p = p.add(1);
        }
        *ctx = p;
        start
    }
}
thread_local! {
    static STRTOK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
pub unsafe extern "win64" fn strtok(s: *mut c_char, delim: *const c_char) -> *mut c_char {
    let mut ctx = STRTOK.with(|c| c.get()) as *mut c_char;
    // SAFETY: as tok.
    let r = unsafe { tok(s, delim, &mut ctx) };
    STRTOK.with(|c| c.set(ctx as usize));
    r
}
pub unsafe extern "win64" fn strtok_s(s: *mut c_char, delim: *const c_char, ctx: *mut *mut c_char) -> *mut c_char {
    // SAFETY: as tok.
    unsafe { tok(s, delim, ctx) }
}
pub unsafe extern "win64" fn wcstok_s(s: *mut u16, delim: *const u16, ctx: *mut *mut u16) -> *mut u16 {
    let set = ws(delim).to_vec();
    // SAFETY: the caller's string and context.
    unsafe {
        let mut p = if s.is_null() { *ctx } else { s };
        if p.is_null() {
            return std::ptr::null_mut();
        }
        while *p != 0 && set.contains(&*p) {
            p = p.add(1);
        }
        if *p == 0 {
            *ctx = p;
            return std::ptr::null_mut();
        }
        let start = p;
        while *p != 0 && !set.contains(&*p) {
            p = p.add(1);
        }
        if *p != 0 {
            *p = 0;
            p = p.add(1);
        }
        *ctx = p;
        start
    }
}
pub extern "win64" fn strerror(e: i32) -> *const c_char {
    match e {
        2 => c"No such file or directory".as_ptr(),
        12 => c"Not enough space".as_ptr(),
        13 => c"Permission denied".as_ptr(),
        22 => c"Invalid argument".as_ptr(),
        34 => c"Result too large".as_ptr(),
        _ => c"Unknown error".as_ptr(),
    }
}
pub unsafe extern "win64" fn strncnt(s: *const c_char, n: usize) -> usize {
    let mut k = 0;
    // SAFETY: at most `n` bytes of the caller's string.
    while k < n && unsafe { *s.add(k) } != 0 {
        k += 1;
    }
    k
}
pub unsafe extern "win64" fn wcslen(s: *const u16) -> usize {
    wide_len(s)
}
pub unsafe extern "win64" fn wcsnlen(s: *const u16, n: usize) -> usize {
    let mut k = 0;
    // SAFETY: at most `n` characters.
    while k < n && unsafe { *s.add(k) } != 0 {
        k += 1;
    }
    k
}
pub unsafe extern "win64" fn wcscmp(a: *const u16, b: *const u16) -> i32 {
    cmp(ws(a), ws(b), usize::MAX, |c| c)
}
pub unsafe extern "win64" fn wcsncmp(a: *const u16, b: *const u16, n: usize) -> i32 {
    cmp(ws(a), ws(b), n, |c| c)
}
fn lower16(c: u16) -> u16 {
    char::from_u32(u32::from(c)).map_or(c, |ch| ch.to_lowercase().next().map_or(c, |l| l as u32 as u16))
}
pub unsafe extern "win64" fn wcsicoll(a: *const u16, b: *const u16) -> i32 {
    cmp(ws(a), ws(b), usize::MAX, lower16)
}
pub unsafe extern "win64" fn wcsnicmp(a: *const u16, b: *const u16, n: usize) -> i32 {
    cmp(ws(a), ws(b), n, lower16)
}
pub unsafe extern "win64" fn wcsncpy(d: *mut u16, s: *const u16, n: usize) -> *mut u16 {
    let w = ws(s);
    // SAFETY: the caller's destination of `n` characters.
    unsafe {
        let k = w.len().min(n);
        std::ptr::copy(w.as_ptr(), d, k);
        std::ptr::write_bytes(d.add(k), 0, n - k);
    }
    d
}
pub unsafe extern "win64" fn wcsdup(s: *const u16) -> *mut u16 {
    let w = ws(s);
    // SAFETY: a fresh block for the copy and its NUL.
    unsafe {
        let d = c_malloc((w.len() + 1) * 2) as *mut u16;
        if !d.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), d, w.len());
            *d.add(w.len()) = 0;
        }
        d
    }
}
pub unsafe extern "win64" fn wcstombs(d: *mut u8, s: *const u16, n: usize) -> usize {
    let b = String::from_utf16_lossy(ws(s)).into_bytes();
    if d.is_null() {
        return b.len();
    }
    let k = b.len().min(n);
    // SAFETY: the caller's destination of `n` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), d, k);
        if k < n {
            *d.add(k) = 0;
        }
    }
    k
}
pub unsafe extern "win64" fn wcstombs_s(out: *mut usize, d: *mut u8, size: usize, s: *const u16, n: usize) -> i32 {
    let b = String::from_utf16_lossy(ws(s)).into_bytes();
    let k = b.len().min(n);
    // SAFETY: the caller's pointers.
    unsafe {
        if !d.is_null() {
            if k >= size {
                if size > 0 {
                    *d = 0;
                }
                return 34;
            }
            std::ptr::copy_nonoverlapping(b.as_ptr(), d, k);
            *d.add(k) = 0;
        }
        if !out.is_null() {
            *out = k + 1;
        }
    }
    0
}
pub extern "win64" fn btowc(c: i32) -> u16 {
    if (0..256).contains(&c) { c as u16 } else { 0xffff }
}

// ---- character classes ----
/// MSVC's `_ctype` flags: _UPPER 1, _LOWER 2, _DIGIT 4, _SPACE 8, _PUNCT 0x10, _CONTROL 0x20, _BLANK 0x40, _HEX 0x80, _ALPHA 0x100.
static CTYPE: std::sync::OnceLock<[u16; 257]> = std::sync::OnceLock::new();
fn ctype() -> &'static [u16; 257] {
    CTYPE.get_or_init(|| {
        let mut t = [0u16; 257];
        for c in 0..128u8 {
            let ch = c as char;
            let mut f = 0;
            if ch.is_ascii_uppercase() {
                f |= 1 | 0x100;
            }
            if ch.is_ascii_lowercase() {
                f |= 2 | 0x100;
            }
            if ch.is_ascii_digit() {
                f |= 4;
            }
            if matches!(c, 9..=13 | 32) {
                f |= 8;
            }
            if ch.is_ascii_punctuation() {
                f |= 0x10;
            }
            if ch.is_ascii_control() {
                f |= 0x20;
            }
            if c == b' ' {
                f |= 0x40;
            }
            if ch.is_ascii_hexdigit() {
                f |= 0x80;
            }
            t[c as usize + 1] = f;
        }
        t
    })
}
pub extern "win64" fn pctype() -> *const u16 {
    // SAFETY: inside the table: entry -1 is EOF.
    unsafe { ctype().as_ptr().add(1) }
}
fn class(c: i32, mask: u16) -> i32 {
    if (0..256).contains(&c) { i32::from(ctype()[c as usize + 1] & mask) } else { 0 }
}
pub extern "win64" fn isalnum(c: i32) -> i32 {
    class(c, 0x107)
}
pub extern "win64" fn isalpha(c: i32) -> i32 {
    class(c, 0x103)
}
pub extern "win64" fn isdigit(c: i32) -> i32 {
    class(c, 4)
}
pub extern "win64" fn islower(c: i32) -> i32 {
    class(c, 2)
}
pub extern "win64" fn isupper(c: i32) -> i32 {
    class(c, 1)
}
pub extern "win64" fn isspace(c: i32) -> i32 {
    class(c, 8)
}
pub extern "win64" fn isxdigit(c: i32) -> i32 {
    class(c, 0x80)
}
pub extern "win64" fn tolower(c: i32) -> i32 {
    if (b'A' as i32..=b'Z' as i32).contains(&c) { c + 32 } else { c }
}
pub extern "win64" fn toupper(c: i32) -> i32 {
    if (b'a' as i32..=b'z' as i32).contains(&c) { c - 32 } else { c }
}
fn wclass(c: u16, f: fn(char) -> bool) -> i32 {
    i32::from(char::from_u32(u32::from(c)).is_some_and(f))
}
pub extern "win64" fn iswalnum(c: u16) -> i32 {
    wclass(c, char::is_alphanumeric)
}
pub extern "win64" fn iswdigit(c: u16) -> i32 {
    wclass(c, |c| c.is_ascii_digit())
}
pub extern "win64" fn iswspace(c: u16) -> i32 {
    wclass(c, char::is_whitespace)
}
pub extern "win64" fn iswxdigit(c: u16) -> i32 {
    wclass(c, |c| c.is_ascii_hexdigit())
}

// ---- conversions (Windows `long` is 32 bits) ----
fn wide_to_c(p: *const u16) -> std::ffi::CString {
    std::ffi::CString::new(String::from_utf16_lossy(ws(p)).replace('\0', "")).unwrap_or_default()
}
pub unsafe extern "win64" fn strtol(s: *const c_char, end: *mut *mut c_char, base: i32) -> i32 {
    // SAFETY: the caller's string and end pointer.
    let v = unsafe { c_strtoll(s, end, base) };
    if v > i64::from(i32::MAX) {
        set_errno(34);
        i32::MAX
    } else if v < i64::from(i32::MIN) {
        set_errno(34);
        i32::MIN
    } else {
        v as i32
    }
}
pub unsafe extern "win64" fn strtoul(s: *const c_char, end: *mut *mut c_char, base: i32) -> u32 {
    // SAFETY: as above.
    let neg = cs(s).iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'-');
    // SAFETY: as strtol.
    let v = unsafe { c_strtoull(s, end, base) };
    let mag = if neg { v.wrapping_neg() } else { v };
    if mag > u64::from(u32::MAX) {
        set_errno(34);
        u32::MAX
    } else {
        v as u32
    }
}
pub unsafe extern "win64" fn strtoll(s: *const c_char, end: *mut *mut c_char, base: i32) -> i64 {
    // SAFETY: as above.
    let v = unsafe { c_strtoll(s, end, base) };
    if host_errno() == 34 {
        set_errno(34);
    }
    v
}
pub unsafe extern "win64" fn strtoull(s: *const c_char, end: *mut *mut c_char, base: i32) -> u64 {
    // SAFETY: as above.
    unsafe { c_strtoull(s, end, base) }
}
pub unsafe extern "win64" fn strtod(s: *const c_char, end: *mut *mut c_char) -> f64 {
    // SAFETY: as above.
    unsafe { c_strtod(s, end) }
}
pub unsafe extern "win64" fn strtof(s: *const c_char, end: *mut *mut c_char) -> f32 {
    // SAFETY: as above.
    unsafe { c_strtod(s, end) as f32 }
}
pub unsafe extern "win64" fn atoi(s: *const c_char) -> i32 {
    // SAFETY: as strtol.
    unsafe { c_strtoll(s, std::ptr::null_mut(), 10) as i32 }
}
pub unsafe extern "win64" fn atoll(s: *const c_char) -> i64 {
    // SAFETY: as strtol.
    unsafe { c_strtoll(s, std::ptr::null_mut(), 10) }
}
pub unsafe extern "win64" fn atof(s: *const c_char) -> f64 {
    // SAFETY: as strtod.
    unsafe { c_strtod(s, std::ptr::null_mut()) }
}
/// The wide conversions go through a narrow copy; the end pointer is mapped back by length.
unsafe fn wide_strto<T>(s: *const u16, end: *mut *mut u16, f: impl FnOnce(*const c_char, *mut *mut c_char) -> T) -> T {
    let c = wide_to_c(s);
    let mut e: *mut c_char = std::ptr::null_mut();
    let v = f(c.as_ptr(), &mut e);
    if !end.is_null() {
        // SAFETY: the narrow copy has one byte per ASCII character the number used.
        unsafe { *end = (s as *mut u16).add(e.offset_from(c.as_ptr()) as usize) };
    }
    v
}
pub unsafe extern "win64" fn wcstoul(s: *const u16, end: *mut *mut u16, base: i32) -> u32 {
    // SAFETY: as wide_strto and strtoul.
    unsafe { wide_strto(s, end, |p, e| strtoul(p, e, base)) }
}
pub unsafe extern "win64" fn wcstoull(s: *const u16, end: *mut *mut u16, base: i32) -> u64 {
    // SAFETY: as wide_strto.
    unsafe { wide_strto(s, end, |p, e| c_strtoull(p, e, base)) }
}
pub unsafe extern "win64" fn wtoi(s: *const u16) -> i32 {
    // SAFETY: as wide_strto.
    unsafe { wide_strto(s, std::ptr::null_mut(), |p, e| c_strtoll(p, e, 10) as i32) }
}
fn radix_string(v: i64, radix: u32) -> String {
    if radix == 10 {
        return v.to_string();
    }
    let mut u = v as u32 as u64;
    if u == 0 {
        return "0".into();
    }
    let mut d = Vec::new();
    while u > 0 {
        d.push(std::char::from_digit((u % u64::from(radix)) as u32, radix).unwrap_or('0'));
        u /= u64::from(radix);
    }
    d.iter().rev().collect()
}
pub unsafe extern "win64" fn itoa(v: i32, buf: *mut c_char, radix: i32) -> *mut c_char {
    let s = radix_string(i64::from(v), radix as u32);
    // SAFETY: the caller's buffer, 33 bytes by contract.
    unsafe {
        std::ptr::copy_nonoverlapping(s.as_ptr(), buf as *mut u8, s.len());
        *buf.add(s.len()) = 0;
    }
    buf
}
pub unsafe extern "win64" fn itow_s(v: i32, buf: *mut u16, size: usize, radix: i32) -> i32 {
    let s = radix_string(i64::from(v), radix as u32);
    if s.len() >= size {
        return 34;
    }
    super::write_wide(buf, size, &s);
    0
}

// ---- math ----
macro_rules! libm {
    ($($name:ident($($a:ident: $t:ty),*) -> $r:ty;)*) => {
        mod m {
            unsafe extern "C" { $(pub fn $name($($a: $t),*) -> $r;)* }
        }
        $(
            pub unsafe extern "win64" fn $name($($a: $t),*) -> $r {
                // SAFETY: a pure libm function.
                unsafe { m::$name($($a),*) }
            }
        )*
    };
}
libm! {
    acos(x: f64) -> f64; asin(x: f64) -> f64; atan(x: f64) -> f64; atan2(y: f64, x: f64) -> f64;
    ceil(x: f64) -> f64; cos(x: f64) -> f64; cosh(x: f64) -> f64; exp(x: f64) -> f64; exp2(x: f64) -> f64;
    expm1(x: f64) -> f64; floor(x: f64) -> f64; fmod(x: f64, y: f64) -> f64; log(x: f64) -> f64;
    log1p(x: f64) -> f64; log2(x: f64) -> f64; pow(x: f64, y: f64) -> f64; sin(x: f64) -> f64;
    sinh(x: f64) -> f64; sqrt(x: f64) -> f64; tan(x: f64) -> f64; ldexp(x: f64, e: i32) -> f64;
    frexp(x: f64, e: *mut i32) -> f64; modf(x: f64, i: *mut f64) -> f64;
    acosf(x: f32) -> f32; asinf(x: f32) -> f32; atanf(x: f32) -> f32; atan2f(y: f32, x: f32) -> f32;
    cbrtf(x: f32) -> f32; ceilf(x: f32) -> f32; cosf(x: f32) -> f32; erff(x: f32) -> f32; expf(x: f32) -> f32;
    exp2f(x: f32) -> f32; fmodf(x: f32, y: f32) -> f32; log10f(x: f32) -> f32; log2f(x: f32) -> f32;
    logf(x: f32) -> f32; modff(x: f32, i: *mut f32) -> f32; nextafterf(x: f32, y: f32) -> f32;
    powf(x: f32, y: f32) -> f32; remainderf(x: f32, y: f32) -> f32; sinf(x: f32) -> f32;
    sinhf(x: f32) -> f32; sqrtf(x: f32) -> f32; tanf(x: f32) -> f32;
}
pub extern "win64" fn nexttowardf(x: f32, y: f64) -> f32 {
    // MSVC's long double is a double.
    // SAFETY: a pure libm function.
    unsafe { m::nextafterf(x, y as f32) }
}
pub extern "win64" fn lroundf(x: f32) -> i32 {
    x.round() as i32
}
pub extern "win64" fn dsign(x: f64) -> i32 {
    i32::from(x.is_sign_negative())
}
pub extern "win64" fn fdsign(x: f32) -> i32 {
    i32::from(x.is_sign_negative())
}
fn classify(c: std::num::FpCategory) -> i16 {
    use std::num::FpCategory::*;
    match c {
        Infinite => 1,
        Nan => 2,
        Normal => -1,
        Subnormal => -2,
        Zero => 0,
    }
}
pub unsafe extern "win64" fn dtest(x: *const f64) -> i16 {
    // SAFETY: the caller's double.
    classify(unsafe { *x }.classify())
}
pub unsafe extern "win64" fn fdtest(x: *const f32) -> i16 {
    // SAFETY: the caller's float.
    classify(unsafe { *x }.classify())
}
pub extern "win64" fn isnan(x: f64) -> i32 {
    i32::from(x.is_nan())
}

// ---- random ----
thread_local! {
    static SEED: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
}
pub extern "win64" fn srand(s: u32) {
    SEED.with(|c| c.set(s));
}
pub extern "win64" fn rand() -> i32 {
    SEED.with(|c| {
        let s = c.get().wrapping_mul(214_013).wrapping_add(2_531_011);
        c.set(s);
        ((s >> 16) & 0x7fff) as i32
    })
}
pub unsafe extern "win64" fn rand_s(out: *mut u32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { c_getentropy(out.cast(), 4) }
}

// ---- time (the 64-bit forms; `struct tm` is nine ints, as C's) ----
type WinTm = [i32; 9];
fn to_host(tm: &WinTm) -> [i64; 7] {
    // macOS' struct tm: nine ints, then a long gmtoff and a zone pointer (7 words in all).
    let mut h = [0i64; 7];
    // SAFETY: the host layout starts with the same nine ints.
    unsafe { std::ptr::copy_nonoverlapping(tm.as_ptr(), h.as_mut_ptr() as *mut i32, 9) };
    h
}
fn from_host(h: &[i64; 7]) -> WinTm {
    let mut t = [0i32; 9];
    // SAFETY: as above.
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr() as *const i32, t.as_mut_ptr(), 9) };
    t
}
pub unsafe extern "win64" fn time64(t: *mut i64) -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    if !t.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *t = now };
    }
    now
}
pub unsafe extern "win64" fn gmtime64_s(out: *mut WinTm, t: *const i64) -> i32 {
    let mut h = [0i64; 7];
    // SAFETY: the caller's time and tm.
    unsafe {
        c_gmtime_r(t, &mut h);
        *out = from_host(&h);
    }
    0
}
pub unsafe extern "win64" fn localtime64_s(out: *mut WinTm, t: *const i64) -> i32 {
    let mut h = [0i64; 7];
    // SAFETY: as above.
    unsafe {
        c_localtime_r(t, &mut h);
        *out = from_host(&h);
    }
    0
}
thread_local! {
    static GMTIME: std::cell::UnsafeCell<WinTm> = const { std::cell::UnsafeCell::new([0; 9]) };
}
pub unsafe extern "win64" fn gmtime64(t: *const i64) -> *mut WinTm {
    let p = GMTIME.with(|g| g.get());
    // SAFETY: the thread's own buffer.
    unsafe { gmtime64_s(p, t) };
    p
}
pub unsafe extern "win64" fn mktime64(tm: *mut WinTm) -> i64 {
    // SAFETY: the caller's tm, normalised back.
    unsafe {
        let mut h = to_host(&*tm);
        let t = c_mktime(&mut h);
        *tm = from_host(&h);
        t
    }
}
pub unsafe extern "win64" fn mkgmtime64(tm: *mut WinTm) -> i64 {
    // SAFETY: as above.
    unsafe {
        let mut h = to_host(&*tm);
        let t = c_timegm(&mut h);
        *tm = from_host(&h);
        t
    }
}
pub extern "win64" fn difftime64(a: i64, b: i64) -> f64 {
    (a - b) as f64
}
pub unsafe extern "win64" fn ftime64(out: *mut u8) {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    // SAFETY: the caller's __timeb64 (time, millitm, timezone, dstflag).
    unsafe {
        *(out as *mut i64) = d.as_secs() as i64;
        *(out.add(8) as *mut u16) = d.subsec_millis() as u16;
        *(out.add(10) as *mut i16) = 0;
        *(out.add(12) as *mut i16) = 0;
    }
}
pub unsafe extern "win64" fn strftime(buf: *mut c_char, max: usize, f: *const c_char, tm: *const WinTm) -> usize {
    // SAFETY: the caller's buffer, format and tm.
    unsafe {
        let h = to_host(&*tm);
        c_strftime(buf, max, f, &h)
    }
}
pub unsafe extern "win64" fn strftime_l(buf: *mut c_char, max: usize, f: *const c_char, tm: *const WinTm, _lc: usize) -> usize {
    // SAFETY: as strftime.
    unsafe { strftime(buf, max, f, tm) }
}
pub unsafe extern "win64" fn wcsftime_l(buf: *mut u16, max: usize, f: *const u16, tm: *const WinTm, _lc: usize) -> usize {
    let c = wide_to_c(f);
    let mut tmp = vec![0u8; max.max(1) * 4];
    // SAFETY: as strftime, into a narrow buffer first.
    let n = unsafe { strftime(tmp.as_mut_ptr() as *mut c_char, tmp.len(), c.as_ptr(), tm) };
    let s = String::from_utf8_lossy(&tmp[..n]).into_owned();
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.len() >= max {
        return 0;
    }
    super::write_wide(buf, max, &s);
    w.len()
}
const DAYS: [&str; 7] = ["Sun", "Sunday", "Mon", "Monday", "Tue", "Tuesday", "Wed"];
fn names(days: bool) -> String {
    if days {
        let d = [("Sun", "Sunday"), ("Mon", "Monday"), ("Tue", "Tuesday"), ("Wed", "Wednesday"), ("Thu", "Thursday"), ("Fri", "Friday"), ("Sat", "Saturday")];
        d.iter().map(|(a, f)| format!(":{a}:{f}")).collect()
    } else {
        let m = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
        m.iter().map(|f| format!(":{}:{f}", &f[..3])).collect()
    }
}
fn malloc_narrow(s: &str) -> *mut c_char {
    // SAFETY: a fresh block the caller frees.
    unsafe {
        let p = c_malloc(s.len() + 1) as *mut u8;
        std::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
        *p.add(s.len()) = 0;
        p as *mut c_char
    }
}
fn malloc_wide(s: &str) -> *mut u16 {
    let w: Vec<u16> = s.encode_utf16().collect();
    // SAFETY: as above.
    unsafe {
        let p = c_malloc((w.len() + 1) * 2) as *mut u16;
        std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
        *p.add(w.len()) = 0;
        p
    }
}
pub extern "win64" fn getdays() -> *mut c_char {
    let _ = DAYS;
    malloc_narrow(&names(true))
}
pub extern "win64" fn getmonths() -> *mut c_char {
    malloc_narrow(&names(false))
}
pub extern "win64" fn w_getdays() -> *mut u16 {
    malloc_wide(&names(true))
}
pub extern "win64" fn w_getmonths() -> *mut u16 {
    malloc_wide(&names(false))
}
/// `_Gettnames`: the "C" locale's `__crt_lc_time_data`, narrow names then wide ones.
pub extern "win64" fn gettnames() -> *mut c_void {
    static DATA: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *DATA.get_or_init(|| {
        let wd = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        let wdf = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
        let mo = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let mof = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
        let rest = ["AM", "PM", "MM/dd/yy", "dddd, MMMM dd, yyyy", "HH:mm:ss"];
        let all: Vec<&str> = wd.iter().chain(&wdf).chain(&mo).chain(&mof).chain(&rest).copied().collect();
        let mut words: Vec<usize> = all.iter().map(|s| malloc_narrow(s) as usize).collect();
        words.push(1252); // ww_caltype
        words.push(1); // refcount
        words.extend(all.iter().map(|s| malloc_wide(s) as usize));
        words.push(malloc_wide("en-US") as usize);
        Box::leak(words.into_boxed_slice()).as_ptr() as usize
    }) as *mut c_void
}

// ---- the "C" locale ----
pub extern "win64" fn setlocale(_cat: i32, _l: *const c_char) -> *const c_char {
    c"C".as_ptr()
}
#[repr(C)]
struct Lconv([usize; 10], [u8; 8], [usize; 8]);
// SAFETY: pointers to static strings only.
unsafe impl Sync for Lconv {}
pub extern "win64" fn localeconv() -> *const c_void {
    static L: std::sync::OnceLock<Lconv> = std::sync::OnceLock::new();
    static WDOT: [u16; 2] = [b'.' as u16, 0];
    static WNONE: [u16; 1] = [0];
    L.get_or_init(|| {
        let none = c"".as_ptr() as usize;
        let mut narrow = [none; 10];
        narrow[0] = c".".as_ptr() as usize;
        let mut wide = [WNONE.as_ptr() as usize; 8];
        wide[0] = WDOT.as_ptr() as usize;
        Lconv(narrow, [127; 8], wide)
    }) as *const Lconv as *const c_void
}
pub extern "win64" fn lc_codepage() -> u32 {
    0
}
pub extern "win64" fn lc_locale_name() -> *const usize {
    static NONE: [usize; 6] = [0; 6];
    NONE.as_ptr()
}
pub extern "win64" fn mb_cur_max() -> i32 {
    1
}

// ---- sprintf and sscanf ----
/// Writes `text` (and a NUL) into `buf` of `count` units; the length, or -1 when it did not fit.
unsafe fn put_narrow(buf: *mut u8, count: usize, b: &[u8], standard: bool) -> i32 {
    if buf.is_null() || count == 0 {
        return if standard || buf.is_null() { b.len() as i32 } else { -1 };
    }
    // SAFETY: the caller's buffer of `count` bytes.
    unsafe {
        if b.len() < count {
            std::ptr::copy_nonoverlapping(b.as_ptr(), buf, b.len());
            *buf.add(b.len()) = 0;
            b.len() as i32
        } else {
            std::ptr::copy_nonoverlapping(b.as_ptr(), buf, count - 1);
            *buf.add(count - 1) = 0;
            if standard { b.len() as i32 } else { -1 }
        }
    }
}
unsafe fn put_wide(buf: *mut u16, count: usize, text: &str, standard: bool) -> i32 {
    let w: Vec<u16> = text.encode_utf16().collect();
    if buf.is_null() || count == 0 {
        return if standard || buf.is_null() { w.len() as i32 } else { -1 };
    }
    // SAFETY: the caller's buffer of `count` characters.
    unsafe {
        if w.len() < count {
            std::ptr::copy_nonoverlapping(w.as_ptr(), buf, w.len());
            *buf.add(w.len()) = 0;
            w.len() as i32
        } else {
            std::ptr::copy_nonoverlapping(w.as_ptr(), buf, count - 1);
            *buf.add(count - 1) = 0;
            if standard { w.len() as i32 } else { -1 }
        }
    }
}
const STANDARD_SNPRINTF: u64 = 2;
pub unsafe extern "win64" fn vsprintf(o: u64, buf: *mut u8, count: usize, f: *const c_char, _l: usize, va: *const u64) -> i32 {
    let text = fmt::format_narrow(f, &mut Args(va), o);
    // SAFETY: the caller's buffer.
    unsafe { put_narrow(buf, count, &text, o & STANDARD_SNPRINTF != 0) }
}
pub unsafe extern "win64" fn vsprintf_s(o: u64, buf: *mut u8, count: usize, f: *const c_char, _l: usize, va: *const u64) -> i32 {
    let text = fmt::format_narrow(f, &mut Args(va), o);
    if text.len() >= count {
        if !buf.is_null() && count > 0 {
            // SAFETY: the caller's buffer.
            unsafe { *buf = 0 };
        }
        set_errno(34);
        return -1;
    }
    // SAFETY: as above.
    unsafe { put_narrow(buf, count, &text, false) }
}
pub unsafe extern "win64" fn vsnprintf_s(o: u64, buf: *mut u8, count: usize, max: usize, f: *const c_char, _l: usize, va: *const u64) -> i32 {
    let text = fmt::format_narrow(f, &mut Args(va), o);
    let limit = if max == usize::MAX { count } else { (max + 1).min(count) };
    // SAFETY: as above.
    let r = unsafe { put_narrow(buf, limit, &text, false) };
    if r < 0 && max != usize::MAX {
        set_errno(34);
    }
    r
}
pub unsafe extern "win64" fn vswprintf(o: u64, buf: *mut u16, count: usize, f: *const u16, _l: usize, va: *const u64) -> i32 {
    let text = fmt::format(&fmt::chars_wide(f), &mut Args(va), true, o);
    // SAFETY: the caller's buffer.
    unsafe { put_wide(buf, count, &text, o & STANDARD_SNPRINTF != 0) }
}
pub unsafe extern "win64" fn vswprintf_s(o: u64, buf: *mut u16, count: usize, f: *const u16, _l: usize, va: *const u64) -> i32 {
    let text = fmt::format(&fmt::chars_wide(f), &mut Args(va), true, o);
    if text.encode_utf16().count() >= count {
        if !buf.is_null() && count > 0 {
            // SAFETY: as above.
            unsafe { *buf = 0 };
        }
        set_errno(34);
        return -1;
    }
    // SAFETY: as above.
    unsafe { put_wide(buf, count, &text, false) }
}
pub unsafe extern "win64" fn vsnwprintf_s(o: u64, buf: *mut u16, count: usize, max: usize, f: *const u16, _l: usize, va: *const u64) -> i32 {
    let text = fmt::format(&fmt::chars_wide(f), &mut Args(va), true, o);
    let limit = if max == usize::MAX { count } else { (max + 1).min(count) };
    // SAFETY: as above.
    unsafe { put_wide(buf, limit, &text, false) }
}
pub unsafe extern "win64" fn vsscanf(_o: u64, buf: *const c_char, n: usize, f: *const c_char, _l: usize, va: *const u64) -> i32 {
    let mut input = fmt::chars_narrow(buf);
    if n != usize::MAX {
        input.truncate(n);
    }
    fmt::scan(&input, &fmt::chars_narrow(f), &mut Args(va), false)
}
pub unsafe extern "win64" fn vswscanf(_o: u64, buf: *const u16, n: usize, f: *const u16, _l: usize, va: *const u64) -> i32 {
    let mut input = fmt::chars_wide(buf);
    if n != usize::MAX {
        input.truncate(n);
    }
    fmt::scan(&input, &fmt::chars_wide(f), &mut Args(va), true)
}

// ---- sorting and searching with Win64 comparators ----
type Compare = unsafe extern "win64" fn(*const c_void, *const c_void) -> i32;
/// The stable order of `n` elements, `after(a, b)` telling whether `a` belongs behind `b`. Not the
/// standard library's sort: that one panics on a comparator without a total order, and the title has
/// one (29 Dec, a crash in play). This merge ends with every element in place once whatever it is told.
fn merge_order(n: usize, after: impl Fn(usize, usize) -> bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let mut merged: Vec<usize> = Vec::with_capacity(n);
    let mut run = 1;
    while run < n {
        merged.clear();
        for pair in order.chunks(run * 2) {
            let (left, right) = pair.split_at(run.min(pair.len()));
            // In order already, or no right half.
            if right.is_empty() || !after(left[run - 1], right[0]) {
                merged.extend_from_slice(pair);
                continue;
            }
            let (mut l, mut r) = (0, 0);
            while l < left.len() && r < right.len() {
                if after(left[l], right[r]) {
                    merged.push(right[r]);
                    r += 1;
                } else {
                    merged.push(left[l]);
                    l += 1;
                }
            }
            merged.extend_from_slice(&left[l..]);
            merged.extend_from_slice(&right[r..]);
        }
        std::mem::swap(&mut order, &mut merged);
        run *= 2;
    }
    order
}
pub unsafe extern "win64" fn qsort(base: *mut u8, n: usize, size: usize, cmp: Compare) {
    if n < 2 || size == 0 {
        return;
    }
    // SAFETY: the caller's array of `n` elements of `size` bytes, sorted through a copy.
    unsafe {
        let copy = std::slice::from_raw_parts(base, n * size).to_vec();
        let order = merge_order(n, |a, b| cmp(copy.as_ptr().add(a * size).cast(), copy.as_ptr().add(b * size).cast()) > 0);
        for (i, &o) in order.iter().enumerate() {
            std::ptr::copy_nonoverlapping(copy.as_ptr().add(o * size), base.add(i * size), size);
        }
    }
}
pub unsafe extern "win64" fn bsearch(key: *const c_void, base: *const u8, n: usize, size: usize, cmp: Compare) -> *const c_void {
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        // SAFETY: an element of the caller's sorted array.
        let at = unsafe { base.add(mid * size) }.cast();
        // SAFETY: the caller's comparator on the key and an element.
        match unsafe { cmp(key, at) } {
            0 => return at,
            r if r < 0 => hi = mid,
            _ => lo = mid + 1,
        }
    }
    std::ptr::null()
}

// ---- low-level I/O (the CRT's file descriptors are the host's) ----
fn open_flags(f: i32) -> i32 {
    let mut h = f & 3; // _O_RDONLY 0, _O_WRONLY 1, _O_RDWR 2: the same
    if f & 0x8 != 0 {
        h |= 0x8; // O_APPEND
    }
    if f & 0x100 != 0 {
        h |= 0x200; // O_CREAT
    }
    if f & 0x200 != 0 {
        h |= 0x400; // O_TRUNC
    }
    if f & 0x400 != 0 {
        h |= 0x800; // O_EXCL
    }
    h
}
fn host_c(path: &str) -> std::ffi::CString {
    std::ffi::CString::new(super::files::host_path(path).display().to_string()).unwrap_or_default()
}
pub unsafe extern "win64" fn open(path: *const c_char, flags: i32, _mode: i32) -> i32 {
    let p = host_c(&String::from_utf8_lossy(cs(path)));
    // SAFETY: a host path.
    let fd = unsafe { c_open(p.as_ptr(), open_flags(flags), 0o644) };
    if fd < 0 {
        set_errno(host_errno());
    }
    fd
}
pub unsafe extern "win64" fn wopen(path: *const u16, flags: i32, _mode: i32) -> i32 {
    let p = host_c(&wide_to_string(path));
    // SAFETY: as above.
    let fd = unsafe { c_open(p.as_ptr(), open_flags(flags), 0o644) };
    if fd < 0 {
        set_errno(host_errno());
    }
    fd
}
pub extern "win64" fn close(fd: i32) -> i32 {
    // SAFETY: the caller's descriptor.
    unsafe { c_close(fd) }
}
pub unsafe extern "win64" fn read(fd: i32, buf: *mut c_void, n: u32) -> i32 {
    // SAFETY: the caller's buffer of `n` bytes.
    unsafe { c_read(fd, buf, n as usize) as i32 }
}
pub unsafe extern "win64" fn write(fd: i32, buf: *const c_void, n: u32) -> i32 {
    // SAFETY: as above.
    unsafe { c_write(fd, buf, n as usize) as i32 }
}
pub extern "win64" fn lseeki64(fd: i32, off: i64, whence: i32) -> i64 {
    // SAFETY: the caller's descriptor.
    unsafe { c_lseek(fd, off, whence) }
}
/// `_wstat64`: struct _stat64 (dev, ino, mode, nlink, uid, gid, rdev, size, atime, mtime, ctime).
pub unsafe extern "win64" fn wstat64(path: *const u16, out: *mut u8) -> i32 {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(super::files::host_path(&wide_to_string(path))) {
        Ok(m) => {
            // SAFETY: the caller's _stat64 (56 bytes).
            unsafe {
                std::ptr::write_bytes(out, 0, 56);
                *(out as *mut u32) = m.dev() as u32;
                let mode: u16 = if m.is_dir() { 0x4000 | 0x49 } else { 0x8000 } | 0x100 | if m.permissions().readonly() { 0 } else { 0x80 };
                *(out.add(6) as *mut u16) = mode;
                *(out.add(8) as *mut i16) = m.nlink() as i16;
                *(out.add(24) as *mut i64) = m.len() as i64;
                *(out.add(32) as *mut i64) = m.atime();
                *(out.add(40) as *mut i64) = m.mtime();
                *(out.add(48) as *mut i64) = m.ctime();
            }
            0
        }
        Err(_) => {
            set_errno(2);
            -1
        }
    }
}
fn path_result(r: std::io::Result<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            set_errno(if e.kind() == std::io::ErrorKind::NotFound { 2 } else { 13 });
            -1
        }
    }
}
pub unsafe extern "win64" fn wchdir(p: *const u16) -> i32 {
    path_result(std::env::set_current_dir(super::files::host_path(&wide_to_string(p))))
}
pub unsafe extern "win64" fn wgetcwd(buf: *mut u16, n: i32) -> *mut u16 {
    let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
    if buf.is_null() {
        return malloc_wide(&cwd);
    }
    if super::write_wide(buf, n as usize, &cwd) >= n as usize {
        set_errno(34);
        return std::ptr::null_mut();
    }
    buf
}
pub unsafe extern "win64" fn wremove(p: *const u16) -> i32 {
    path_result(std::fs::remove_file(super::files::host_path(&wide_to_string(p))))
}
pub unsafe extern "win64" fn remove(p: *const c_char) -> i32 {
    path_result(std::fs::remove_file(super::files::host_path(&String::from_utf8_lossy(cs(p)))))
}
pub unsafe extern "win64" fn wrename(a: *const u16, b: *const u16) -> i32 {
    path_result(std::fs::rename(super::files::host_path(&wide_to_string(a)), super::files::host_path(&wide_to_string(b))))
}
pub unsafe extern "win64" fn wrmdir(p: *const u16) -> i32 {
    path_result(std::fs::remove_dir(super::files::host_path(&wide_to_string(p))))
}
pub unsafe extern "win64" fn putenv_s(name: *const c_char, value: *const c_char) -> i32 {
    let (n, v) = (String::from_utf8_lossy(cs(name)).into_owned(), String::from_utf8_lossy(cs(value)).into_owned());
    // SAFETY: the title sets its environment during start-up.
    unsafe {
        if v.is_empty() { std::env::remove_var(n) } else { std::env::set_var(n, v) }
    }
    0
}

pub fn resolve(sym: &str) -> Option<usize> {
    macro_rules! table {
        ($($n:literal => $f:expr,)*) => { match sym { $($n => $f as *const () as usize,)* _ => return super::stdio::resolve(sym) } };
    }
    Some(table! {
        "_errno" => errno_ptr, "_get_errno" => get_errno, "_set_errno" => set_errno_export,
        "_initterm" => initterm, "_initterm_e" => initterm_e,
        "_initialize_onexit_table" => initialize_onexit_table, "_register_onexit_function" => register_onexit,
        "_execute_onexit_table" => execute_onexit, "_crt_atexit" => crt_atexit, "_crt_at_quick_exit" => crt_atexit,
        "_register_thread_local_exe_atexit_callback" => none,
        "exit" => exit, "_exit" => quick_exit, "_c_exit" => none, "_cexit" => none,
        "_configure_narrow_argv" => zero1, "_configure_wide_argv" => zero1, "_initialize_narrow_environment" => zero0,
        "_get_narrow_winmain_command_line" => winmain_command_line,
        "__p___argc" => p_argc, "__p___argv" => p_argv, "__p___wargv" => p_wargv, "__p__commode" => p_commode,
        "_set_app_type" => none, "_set_fmode" => zero1, "__setusermatherr" => none, "_set_new_mode" => zero1,
        "_set_new_handler" => zero1, "_callnewh" => zero1,
        "_seh_filter_exe" => seh_filter, "_seh_filter_dll" => seh_filter,
        "_set_invalid_parameter_handler" => set_invalid_parameter_handler,
        "_invalid_parameter_noinfo" => invalid_parameter_noinfo,
        "_invalid_parameter_noinfo_noreturn" => invalid_parameter_noreturn, "_invoke_watson" => invalid_parameter_noreturn,
        "_wassert" => wassert, "_configthreadlocale" => configthreadlocale,
        "realloc" => realloc, "_calloc_base" => calloc_base, "_free_base" => free_base,
        "_aligned_malloc" => aligned_malloc, "_aligned_offset_malloc" => aligned_offset_malloc, "_aligned_free" => aligned_free,
        "strlen" => strlen, "strcmp" => strcmp, "_stricmp" => stricmp, "_strnicmp" => strnicmp,
        "strcpy" => strcpy, "strncpy" => strncpy, "strcat" => strcat, "strncat" => strncat,
        "strcpy_s" => strcpy_s, "strncpy_s" => strncpy_s, "strcat_s" => strcat_s,
        "wcscpy_s" => wcscpy_s, "wcsncpy_s" => wcsncpy_s, "wcscat_s" => wcscat_s, "wcsncat_s" => wcsncat_s,
        "strcspn" => strcspn, "strspn" => strspn, "strpbrk" => strpbrk, "strtok" => strtok, "strtok_s" => strtok_s,
        "wcstok_s" => wcstok_s, "strerror" => strerror, "__strncnt" => strncnt,
        "wcslen" => wcslen, "wcsnlen" => wcsnlen, "wcscmp" => wcscmp, "wcsncmp" => wcsncmp, "wcscoll" => wcscmp,
        "_wcsicoll" => wcsicoll, "_wcsnicmp" => wcsnicmp, "wcsncpy" => wcsncpy, "_wcsdup" => wcsdup,
        "wcstombs" => wcstombs, "wcstombs_s" => wcstombs_s, "btowc" => btowc,
        "__pctype_func" => pctype, "isalnum" => isalnum, "isalpha" => isalpha, "isdigit" => isdigit,
        "islower" => islower, "isupper" => isupper, "isspace" => isspace, "isxdigit" => isxdigit,
        "tolower" => tolower, "toupper" => toupper, "iswalnum" => iswalnum, "iswdigit" => iswdigit,
        "iswspace" => iswspace, "iswxdigit" => iswxdigit,
        "strtol" => strtol, "strtoul" => strtoul, "strtoll" => strtoll, "_strtoi64" => strtoll,
        "strtoull" => strtoull, "_strtoui64" => strtoull, "strtod" => strtod, "strtof" => strtof,
        "atoi" => atoi, "atoll" => atoll, "atof" => atof, "wcstoul" => wcstoul, "wcstoull" => wcstoull,
        "_wtoi" => wtoi, "_itoa" => itoa, "_itow_s" => itow_s,
        "acos" => acos, "asin" => asin, "atan" => atan, "atan2" => atan2, "ceil" => ceil, "cos" => cos,
        "cosh" => cosh, "exp" => exp, "exp2" => exp2, "expm1" => expm1, "floor" => floor, "fmod" => fmod,
        "log" => log, "log1p" => log1p, "log2" => log2, "pow" => pow, "sin" => sin, "sinh" => sinh,
        "sqrt" => sqrt, "tan" => tan, "ldexp" => ldexp, "frexp" => frexp, "modf" => modf,
        "acosf" => acosf, "asinf" => asinf, "atanf" => atanf, "atan2f" => atan2f, "cbrtf" => cbrtf,
        "ceilf" => ceilf, "cosf" => cosf, "erff" => erff, "expf" => expf, "exp2f" => exp2f, "fmodf" => fmodf,
        "log10f" => log10f, "log2f" => log2f, "logf" => logf, "modff" => modff, "nextafterf" => nextafterf,
        "nexttowardf" => nexttowardf, "powf" => powf, "remainderf" => remainderf, "sinf" => sinf,
        "sinhf" => sinhf, "sqrtf" => sqrtf, "tanf" => tanf, "lroundf" => lroundf,
        "_dsign" => dsign, "_ldsign" => dsign, "_fdsign" => fdsign, "_dtest" => dtest, "_fdtest" => fdtest,
        "_isnan" => isnan, "rand" => rand, "srand" => srand, "rand_s" => rand_s,
        "_time64" => time64, "_gmtime64" => gmtime64, "_gmtime64_s" => gmtime64_s, "_localtime64_s" => localtime64_s,
        "_mktime64" => mktime64, "_mkgmtime64" => mkgmtime64, "_difftime64" => difftime64, "_ftime64" => ftime64,
        "strftime" => strftime, "_Strftime" => strftime_l, "_Wcsftime" => wcsftime_l,
        "_Getdays" => getdays, "_Getmonths" => getmonths, "_W_Getdays" => w_getdays, "_W_Getmonths" => w_getmonths,
        "_Gettnames" => gettnames, "_W_Gettnames" => gettnames,
        "setlocale" => setlocale, "localeconv" => localeconv, "___lc_codepage_func" => lc_codepage,
        "___lc_collate_cp_func" => lc_codepage, "___lc_locale_name_func" => lc_locale_name,
        "___mb_cur_max_func" => mb_cur_max, "_lock_locales" => none, "_unlock_locales" => none,
        "__stdio_common_vsprintf" => vsprintf, "__stdio_common_vsprintf_s" => vsprintf_s,
        "__stdio_common_vsnprintf_s" => vsnprintf_s, "__stdio_common_vswprintf" => vswprintf,
        "__stdio_common_vswprintf_s" => vswprintf_s, "__stdio_common_vsnwprintf_s" => vsnwprintf_s,
        "__stdio_common_vsscanf" => vsscanf, "__stdio_common_vswscanf" => vswscanf,
        "qsort" => qsort, "bsearch" => bsearch,
        "_open" => open, "_wopen" => wopen, "_close" => close, "_read" => read, "_write" => write,
        "_lseeki64" => lseeki64, "_wstat64" => wstat64, "_wchdir" => wchdir, "_wgetcwd" => wgetcwd,
        "_wremove" => wremove, "remove" => remove, "_wrename" => wrename, "_wrmdir" => wrmdir,
        "_putenv_s" => putenv_s,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `*__p___argv()` is argv, and `argv[0]` the program's name (the title
    /// read the name's bytes as a pointer when it got the array itself).
    #[test]
    fn argv_reads_through_its_variable() {
        // SAFETY: the static variable, array and name.
        unsafe {
            let argv = *p_argv() as *const usize;
            assert_eq!(CStr::from_ptr(*argv as *const c_char), ARGV0);
            assert_eq!(*argv.add(1), 0);
            let wargv = *p_wargv() as *const usize;
            assert_eq!(*(*wargv as *const u16), u16::from(b'g'));
        }
    }

    /// Narrow formats and strings are bytes, passed through as they are: the title's German price format has a
    /// UTF-8 no-break space before the `$`, which came out as "\u{c2}\u{a0}".
    #[test]
    fn sprintf_leaves_utf8_as_it_is() {
        let run = |f: &CStr, args: &[u64], count: usize| {
            let mut buf = [0xffu8; 64];
            // SAFETY: the buffer's own size, and as many arguments as the format asks for.
            let n = unsafe { vsprintf(STANDARD_SNPRINTF, buf.as_mut_ptr(), count, f.as_ptr(), 0, args.as_ptr()) };
            (n, CStr::from_bytes_until_nul(&buf).unwrap().to_bytes().to_vec())
        };
        let price = c"9 500".as_ptr() as u64;
        assert_eq!(run(c"%s\xc2\xa0$", &[price], 64), (8, b"9 500\xc2\xa0$".to_vec()));
        let umlaut = c"verf\xc3\xbcgbar".as_ptr() as u64;
        assert_eq!(run(c"%s", &[umlaut], 64), (10, b"verf\xc3\xbcgbar".to_vec()));
        // Single bytes, and a precision and a width that count bytes.
        assert_eq!(run(c"%c%c", &[0xc3, 0xbc], 64), (2, b"\xc3\xbc".to_vec()));
        assert_eq!(run(c"%.6s|%12s", &[umlaut, umlaut], 64), (19, b"verf\xc3\xbc|  verf\xc3\xbcgbar".to_vec()));
        // A wide argument becomes UTF-8.
        let wide: Vec<u16> = "\u{fc}\0".encode_utf16().collect();
        assert_eq!(run(c"%ls", &[wide.as_ptr() as u64], 64), (2, b"\xc3\xbc".to_vec()));
        assert_eq!(run(c"%s", &[umlaut], 5), (10, b"verf".to_vec()));
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    #[repr(C)]
    struct Item {
        key: u32,
        place: u32,
    }
    /// Pseudo-random keys below `keys`, each with its place in the array.
    fn items(n: u32, keys: u32) -> Vec<Item> {
        let mut x = 0x9e37_79b9u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        (0..n).map(|place| Item { key: next() % keys, place }).collect()
    }
    fn sort(v: &mut [Item], cmp: Compare) {
        // SAFETY: the array, its length and its element's size; the comparators read two items.
        unsafe { qsort(v.as_mut_ptr().cast(), v.len(), size_of::<Item>(), cmp) }
    }

    #[test]
    fn qsort_sorts_and_keeps_equal_ones_in_order() {
        unsafe extern "win64" fn by_key(a: *const c_void, b: *const c_void) -> i32 {
            // SAFETY: two items of the test's array.
            let (a, b) = unsafe { (*a.cast::<Item>(), *b.cast::<Item>()) };
            a.key as i32 - b.key as i32
        }
        for n in (0..70).chain([1000, 4097]) {
            for keys in [1, 7, 1 << 20] {
                let mut v = items(n, keys);
                let mut want = v.clone();
                want.sort_by_key(|i| i.key);
                sort(&mut v, by_key);
                assert_eq!(v, want, "{n} items, {keys} keys");
            }
        }
    }

    /// Comparators without a total order, as the title has one: no panic, and no element lost.
    #[test]
    fn qsort_bears_a_comparator_without_an_order() {
        unsafe extern "win64" fn in_a_ring(a: *const c_void, b: *const c_void) -> i32 {
            // SAFETY: as above.
            let (a, b) = unsafe { (*a.cast::<Item>(), *b.cast::<Item>()) };
            if (a.key + 1) % 3 == b.key { -1 } else { 1 }
        }
        unsafe extern "win64" fn never_equal(a: *const c_void, b: *const c_void) -> i32 {
            // SAFETY: as above.
            let (a, b) = unsafe { (*a.cast::<Item>(), *b.cast::<Item>()) };
            if a.key < b.key { -1 } else { 1 }
        }
        for cmp in [in_a_ring as Compare, never_equal] {
            for n in (0..70).chain([1000, 4097]) {
                let mut v = items(n, 3);
                let want = v.clone();
                sort(&mut v, cmp);
                v.sort_by_key(|i| i.place);
                assert_eq!(v, want, "{n} items");
            }
        }
    }
}
