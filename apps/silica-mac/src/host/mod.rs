//! The host functions the images import, as Windows code calls them
//! (`extern "win64"`): the UCRT and kernel32 subset the game's
//! `vcruntime140.dll` and `vcruntime140_1.dll` need (probe P3), the
//! exception entries (crate::seh), and threads, TLS slots, files, waits and
//! time for the stage 2 test image. Not a general Windows: what is missing
//! is a stub that names itself when called (crate::image).

pub mod audio;
mod crt;
mod files;
mod fmt;
pub mod handles;
mod stdio;
mod stubs;
pub mod sync;
mod system;
pub mod threads;

pub use system::{GAME_DIR, hook_export, hook_module, hook_path, note_path};

use crate::seh;
use crate::teb;
use std::ffi::{CStr, c_char, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The length of a NUL-terminated UTF-16 string.
pub(crate) fn wide_len(p: *const u16) -> usize {
    let mut n = 0;
    // SAFETY: the caller's NUL-terminated string.
    while unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    n
}
/// A NUL-terminated UTF-16 string (empty for null).
pub(crate) fn wide_to_string(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: as wide_len.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, wide_len(p)) })
}
/// Writes `s` and a NUL into `buf` of `cap` characters if it fits; the characters it needs
/// without the NUL when it fits, with the NUL when it does not (as most Win32 calls answer).
pub(crate) fn write_wide(buf: *mut u16, cap: usize, s: &str) -> usize {
    let w: Vec<u16> = s.encode_utf16().collect();
    if buf.is_null() || cap <= w.len() {
        return w.len() + 1;
    }
    // SAFETY: the caller's buffer of `cap` characters.
    unsafe {
        std::ptr::copy_nonoverlapping(w.as_ptr(), buf, w.len());
        *buf.add(w.len()) = 0;
    }
    w.len()
}
/// Now as a FILETIME (100 ns since 1601).
pub(crate) fn filetime_now() -> u64 {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    d.as_nanos() as u64 / 100 + 116_444_736_000_000_000
}

pub(crate) fn set_last_error(e: u32) {
    // SAFETY: the calling thread's TEB.
    unsafe { *teb::field(teb::LAST_ERROR) = e as usize };
}

// ---- C runtime ----
unsafe extern "win64" fn malloc(n: usize) -> *mut c_void {
    // SAFETY: plain allocation (16-byte aligned, as the UCRT's).
    unsafe { libc_malloc(n) }
}
unsafe extern "win64" fn calloc(a: usize, b: usize) -> *mut c_void {
    // SAFETY: as above.
    unsafe { libc_calloc(a, b) }
}
unsafe extern "win64" fn free(p: *mut c_void) {
    if !ours(p) {
        return;
    }
    // SAFETY: a pointer from malloc or calloc.
    unsafe { libc_free(p) }
}

/// Whether `p` (not null) is a block of the process's malloc: freeing
/// anything else aborts on macOS, where Windows' heap only fails the call.
/// Such a pointer is logged with the caller, once per caller, and kept.
#[inline(never)]
pub fn ours(p: *mut c_void) -> bool {
    unsafe extern "C" {
        fn malloc_zone_from_ptr(p: *const c_void) -> *mut c_void;
    }
    if p.is_null() {
        return true;
    }
    // SAFETY: a lookup only.
    if !unsafe { malloc_zone_from_ptr(p) }.is_null() {
        return true;
    }
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let place = crate::image::module_of(p as usize)
        .map_or_else(|| format!("{p:?}"), |m| format!("{}+{:#x}", m.name, p as usize - m.base));
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < 32 && !seen.contains(&place) {
        eprintln!("silica-mac: free of a block that is not malloc's, kept: {place}");
        seen.push(place);
    }
    false
}
unsafe extern "C" {
    #[link_name = "malloc"]
    fn libc_malloc(n: usize) -> *mut c_void;
    #[link_name = "calloc"]
    fn libc_calloc(a: usize, b: usize) -> *mut c_void;
    #[link_name = "free"]
    fn libc_free(p: *mut c_void);
    #[link_name = "strncmp"]
    fn libc_strncmp(a: *const c_char, b: *const c_char, n: usize) -> i32;
}
extern "win64" fn abort() -> ! {
    eprintln!("silica-mac: abort() from an image");
    std::process::exit(7);
}
extern "win64" fn terminate() -> ! {
    eprintln!("silica-mac: terminate() from an image");
    std::process::exit(9);
}
unsafe extern "win64" fn strncmp(a: *const c_char, b: *const c_char, n: usize) -> i32 {
    // SAFETY: the caller's strings.
    unsafe { libc_strncmp(a, b, n) }
}
unsafe extern "win64" fn atol(s: *const c_char) -> i32 {
    // SAFETY: the caller's string.
    let s = unsafe { CStr::from_ptr(s) }.to_string_lossy();
    s.trim().split(|c: char| !c.is_ascii_digit() && c != '-').next().and_then(|v| v.parse().ok()).unwrap_or(0)
}

// ---- errors, pointers, filters ----
extern "win64" fn get_last_error() -> u32 {
    // SAFETY: the calling thread's TEB.
    unsafe { *teb::field(teb::LAST_ERROR) as u32 }
}
extern "win64" fn set_last_error_export(e: u32) {
    set_last_error(e)
}
extern "win64" fn encode_pointer(p: usize) -> usize {
    p
}
static FILTER: Mutex<usize> = Mutex::new(0);
extern "win64" fn set_unhandled_exception_filter(f: usize) -> usize {
    std::mem::replace(&mut *FILTER.lock().unwrap_or_else(|e| e.into_inner()), f)
}
extern "win64" fn unhandled_exception_filter(_p: usize) -> i32 {
    0
}
extern "win64" fn is_processor_feature_present(f: u32) -> i32 {
    i32::from(f != 23) // no __fastfail
}

// ---- critical sections, fibers' storage (the interlocked lists are sync.rs's) ----
/// A critical section's first word: a leaked reentrant lock of ours.
struct Section {
    owner: std::sync::atomic::AtomicU64,
    depth: AtomicU32,
    lock: Mutex<()>,
    cond: std::sync::Condvar,
}
unsafe extern "win64" fn cs_init(cs: *mut u64, _spin: u32, _flags: u32) -> i32 {
    let s = Box::leak(Box::new(Section {
        owner: 0.into(),
        depth: 0.into(),
        lock: Mutex::new(()),
        cond: std::sync::Condvar::new(),
    }));
    // SAFETY: the caller's 40-byte CRITICAL_SECTION.
    unsafe {
        std::ptr::write_bytes(cs, 0, 5);
        *cs = s as *mut Section as u64;
    }
    1
}
unsafe extern "win64" fn cs_init_plain(cs: *mut u64) {
    // SAFETY: as cs_init.
    unsafe { cs_init(cs, 0, 0) };
}
fn section<'a>(cs: *mut u64) -> &'a Section {
    // SAFETY: a section made by cs_init.
    unsafe { &*(*cs as *const Section) }
}
unsafe extern "win64" fn cs_enter(cs: *mut u64) {
    let s = section(cs);
    let me = silica_os::thread::current_id();
    if s.owner.load(Relaxed) == me {
        s.depth.fetch_add(1, Relaxed);
        return;
    }
    let mut g = s.lock.lock().unwrap_or_else(|e| e.into_inner());
    while s.owner.load(Relaxed) != 0 {
        g = s.cond.wait(g).unwrap_or_else(|e| e.into_inner());
    }
    s.owner.store(me, Relaxed);
    s.depth.store(1, Relaxed);
}
unsafe extern "win64" fn cs_leave(cs: *mut u64) {
    let s = section(cs);
    if s.depth.fetch_sub(1, Relaxed) == 1 {
        let _g = s.lock.lock().unwrap_or_else(|e| e.into_inner());
        s.owner.store(0, Relaxed);
        s.cond.notify_one();
    }
}
unsafe extern "win64" fn cs_delete(_cs: *mut u64) {}
unsafe extern "win64" fn cs_init_spin(cs: *mut u64, _spin: u32) -> i32 {
    // SAFETY: as cs_init.
    unsafe { cs_init(cs, 0, 0) }
}
unsafe extern "win64" fn cs_try_enter(cs: *mut u64) -> i32 {
    let s = section(cs);
    let me = silica_os::thread::current_id();
    if s.owner.load(Relaxed) == me {
        s.depth.fetch_add(1, Relaxed);
        return 1;
    }
    let _g = s.lock.lock().unwrap_or_else(|e| e.into_inner());
    if s.owner.load(Relaxed) != 0 {
        return 0;
    }
    s.owner.store(me, Relaxed);
    s.depth.store(1, Relaxed);
    1
}

// ---- virtual memory (the HLE's under Wine; plain here, over silica_os::win) ----
unsafe extern "win64" fn virtual_alloc(at: *const c_void, size: usize, kind: u32, protect: u32) -> *mut c_void {
    // SAFETY: the caller's request, as Windows takes it.
    unsafe { silica_os::win::VirtualAlloc(at, size, kind, protect) }
}
unsafe extern "win64" fn virtual_free(at: *mut c_void, size: usize, kind: u32) -> i32 {
    // SAFETY: as above.
    unsafe { silica_os::win::VirtualFree(at, size, kind) }
}
unsafe extern "win64" fn virtual_protect(at: *const c_void, size: usize, protect: u32, old: *mut u32) -> i32 {
    // SAFETY: as above.
    unsafe { silica_os::win::VirtualProtect(at, size, protect, old) }
}
unsafe extern "win64" fn virtual_query(at: *const c_void, out: *mut silica_os::win::MEMORY_BASIC_INFORMATION, n: usize) -> usize {
    // SAFETY: as above.
    unsafe { silica_os::win::VirtualQuery(at, out, n) }
}
unsafe extern "win64" fn virtual_query_ex(_p: usize, at: *const c_void, out: *mut silica_os::win::MEMORY_BASIC_INFORMATION, n: usize) -> usize {
    // SAFETY: as above, in this process.
    unsafe { silica_os::win::VirtualQuery(at, out, n) }
}

static FLS_NEXT: AtomicU32 = AtomicU32::new(1);
thread_local! {
    static FLS: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}
extern "win64" fn fls_alloc(_callback: usize) -> u32 {
    FLS_NEXT.fetch_add(1, Relaxed)
}
extern "win64" fn fls_free(_i: u32) -> i32 {
    1
}
extern "win64" fn fls_get(i: u32) -> usize {
    FLS.with(|f| f.borrow().get(i as usize).copied().unwrap_or(0))
}
extern "win64" fn fls_set(i: u32, v: usize) -> i32 {
    FLS.with(|f| {
        let mut f = f.borrow_mut();
        if f.len() <= i as usize {
            f.resize(i as usize + 1, 0);
        }
        f[i as usize] = v;
    });
    1
}

// ---- TlsAlloc slots (in the TEB, as Windows keeps the first 64) ----
static TLS_USED: Mutex<u64> = Mutex::new(0);
extern "win64" fn tls_alloc() -> u32 {
    let mut used = TLS_USED.lock().unwrap_or_else(|e| e.into_inner());
    match (0..teb::SLOTS as u32).find(|i| *used & 1 << i == 0) {
        Some(i) => {
            *used |= 1 << i;
            i
        }
        None => u32::MAX,
    }
}
extern "win64" fn tls_free(i: u32) -> i32 {
    *TLS_USED.lock().unwrap_or_else(|e| e.into_inner()) &= !(1 << i);
    1
}
extern "win64" fn tls_get(i: u32) -> usize {
    set_last_error(0);
    // SAFETY: a slot of the calling thread's TEB.
    unsafe { *teb::field(teb::TLS_SLOTS + 8 * (i as usize % teb::SLOTS)) }
}
extern "win64" fn tls_set(i: u32, v: usize) -> i32 {
    // SAFETY: as above.
    unsafe { *teb::field(teb::TLS_SLOTS + 8 * (i as usize % teb::SLOTS)) = v };
    1
}

// ---- modules, process, time ----
unsafe extern "win64" fn qpc(v: *mut i64) -> i32 {
    // 10 MHz, as Wine's.
    // SAFETY: the caller's out pointer.
    unsafe { *v = (silica_os::time::now_ns() / 100) as i64 };
    1
}
unsafe extern "win64" fn qpf(v: *mut i64) -> i32 {
    // SAFETY: as above.
    unsafe { *v = 10_000_000 };
    1
}
extern "win64" fn tick_count64() -> u64 {
    silica_os::time::now_ns() / 1_000_000
}
extern "win64" fn current_thread_id() -> u32 {
    silica_os::thread::current_id() as u32
}
extern "win64" fn current_process_id() -> u32 {
    std::process::id()
}
extern "win64" fn current_process() -> usize {
    usize::MAX
}
extern "win64" fn terminate_process(_p: usize, code: u32) -> ! {
    eprintln!("silica-mac: TerminateProcess({code})");
    std::process::exit(8);
}
unsafe extern "win64" fn system_time(ft: *mut u64) {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    // SAFETY: the caller's out pointer.
    unsafe { *ft = d.as_nanos() as u64 / 100 + 116_444_736_000_000_000 };
}
extern "win64" fn sleep(ms: u32) {
    std::thread::sleep(std::time::Duration::from_millis(u64::from(ms)));
}

/// The address of the import `sym` (the DLL name does not matter: one namespace).
pub fn resolve(dll: &str, sym: &str) -> Option<usize> {
    own(sym)
        .or_else(|| sync::resolve(sym))
        .or_else(|| threads::resolve(sym))
        .or_else(|| files::resolve(sym))
        .or_else(|| system::resolve(sym))
        .or_else(|| crt::resolve(sym))
        .or_else(|| stubs::resolve(dll, sym))
}

fn own(sym: &str) -> Option<usize> {
    Some(match sym {
        "malloc" => malloc as *const () as usize,
        "calloc" => calloc as *const () as usize,
        "free" => free as *const () as usize,
        "abort" => abort as *const () as usize,
        "terminate" => terminate as *const () as usize,
        "strncmp" => strncmp as *const () as usize,
        "atol" => atol as *const () as usize,
        "RtlLookupFunctionEntry" => seh::lookup_function_entry as *const () as usize,
        "RtlVirtualUnwind" => seh::virtual_unwind_export as *const () as usize,
        "RtlUnwindEx" => seh::unwind_ex as *const () as usize,
        "RtlUnwind" => seh::unwind as *const () as usize,
        "RtlPcToFileHeader" => seh::pc_to_file_header as *const () as usize,
        "RtlCaptureContext" => seh::capture(),
        "RaiseException" => seh::raise_exception(),
        "EncodePointer" | "DecodePointer" => encode_pointer as *const () as usize,
        "InitializeCriticalSectionAndSpinCount" => cs_init_spin as *const () as usize,
        "TryEnterCriticalSection" => cs_try_enter as *const () as usize,
        "VirtualAlloc" => virtual_alloc as *const () as usize,
        "VirtualFree" => virtual_free as *const () as usize,
        "VirtualProtect" => virtual_protect as *const () as usize,
        "VirtualQuery" => virtual_query as *const () as usize,
        "VirtualQueryEx" => virtual_query_ex as *const () as usize,
        "GetLastError" => get_last_error as *const () as usize,
        "SetLastError" => set_last_error_export as *const () as usize,
        "UnhandledExceptionFilter" => unhandled_exception_filter as *const () as usize,
        "SetUnhandledExceptionFilter" => set_unhandled_exception_filter as *const () as usize,
        "InitializeCriticalSectionEx" => cs_init as *const () as usize,
        "InitializeCriticalSection" => cs_init_plain as *const () as usize,
        "EnterCriticalSection" => cs_enter as *const () as usize,
        "LeaveCriticalSection" => cs_leave as *const () as usize,
        "DeleteCriticalSection" => cs_delete as *const () as usize,
        "FlsAlloc" => fls_alloc as *const () as usize,
        "FlsFree" => fls_free as *const () as usize,
        "FlsGetValue" => fls_get as *const () as usize,
        "FlsSetValue" => fls_set as *const () as usize,
        "TlsAlloc" => tls_alloc as *const () as usize,
        "TlsFree" => tls_free as *const () as usize,
        "TlsGetValue" => tls_get as *const () as usize,
        "TlsSetValue" => tls_set as *const () as usize,
        "QueryPerformanceCounter" => qpc as *const () as usize,
        "QueryPerformanceFrequency" => qpf as *const () as usize,
        "GetTickCount64" => tick_count64 as *const () as usize,
        "GetCurrentThreadId" => current_thread_id as *const () as usize,
        "GetCurrentProcessId" => current_process_id as *const () as usize,
        "GetCurrentProcess" => current_process as *const () as usize,
        "TerminateProcess" => terminate_process as *const () as usize,
        "GetSystemTimeAsFileTime" => system_time as *const () as usize,
        "IsProcessorFeaturePresent" => is_processor_feature_present as *const () as usize,
        "Sleep" => sleep as *const () as usize,
        _ => return None,
    })
}
