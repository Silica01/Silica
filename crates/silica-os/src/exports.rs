//! mac: the Win32 functions our own Rust code calls on macOS, by
//! their Windows names, for the declarations windows-sys and silica-d3d
//! make (`extern "system"`, the C convention here; silica-gpu and
//! silica-shader build there as on Windows, see their build.rs). The
//! linker resolves those declarations to these definitions.
//!
//! - Memory and sections: silica-os's emulation ([`crate::win`]).
//! - Events: a handle table of our own ([`CreateEventW`], [`SetEvent`],
//!   [`WaitForSingleObject`]).
//! - Time, ids, system and memory figures: from macOS.
//! - D3D12, DXGI, the shader compiler, windows and messages, the registry,
//!   libraries: refused. The Metal backend makes no D3D12 object and no
//!   window of its own; the code that would is not reached.
//!
//! Not the title's imports: the launcher answers those (`silica-mac`,
//! Win64 convention).

#![allow(non_snake_case, clippy::missing_safety_doc, clippy::upper_case_acronyms, clippy::type_complexity)]

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::mach;
use crate::win::{self, BOOL, HANDLE};

type HRESULT = i32;
const E_NOTIMPL: HRESULT = 0x8000_4001_u32 as i32;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x102;
const WAIT_FAILED: u32 = u32::MAX;
const INFINITE: u32 = u32::MAX;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_NOT_SUPPORTED: u32 = 50;

/// Logs, once per name, that a refused function was called.
fn refused(name: &'static str) {
    static SEEN: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&name) {
        seen.push(name);
        tracing::debug!(name, "Win32 function not available on macOS: refused");
    }
}

/// Functions that refuse: log once, return zero.
macro_rules! refuse_zero {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {$(
        #[unsafe(no_mangle)]
        pub extern "system" fn $name($(_: $ty),*) -> $ret {
            refused(stringify!($name));
            0 as $ret
        }
    )*};
}

// ---- events ----
struct Event {
    manual: bool,
    set: Mutex<bool>,
    changed: Condvar,
}
static EVENTS: Mutex<BTreeMap<usize, &'static Event>> = Mutex::new(BTreeMap::new());

fn event(handle: HANDLE) -> Option<&'static Event> {
    EVENTS.lock().unwrap_or_else(|e| e.into_inner()).get(&(handle as usize)).copied()
}

fn close_event(handle: HANDLE) -> bool {
    // The event itself stays (a waiter may still hold it); only its handle goes.
    EVENTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&(handle as usize)).is_some()
}

#[unsafe(no_mangle)]
pub extern "system" fn CreateEventW(_attrs: *const c_void, manual: BOOL, initial: BOOL, _name: *const u16) -> HANDLE {
    let _ = win::CLOSE_OTHER.set(close_event);
    let e: &'static Event = Box::leak(Box::new(Event { manual: manual != 0, set: Mutex::new(initial != 0), changed: Condvar::new() }));
    let handle = e as *const Event as usize;
    EVENTS.lock().unwrap_or_else(|e| e.into_inner()).insert(handle, e);
    handle as HANDLE
}

/// Sets an event of the title's, whose handles are the native launcher's: our GPU fences and sound decoders are given
/// such events to say when they are done. False if it is none.
pub static SET_TITLE_EVENT: std::sync::OnceLock<fn(usize) -> bool> = std::sync::OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn SetEvent(handle: HANDLE) -> BOOL {
    let Some(e) = event(handle) else {
        return SET_TITLE_EVENT.get().is_some_and(|set| set(handle as usize)).into();
    };
    *e.set.lock().unwrap_or_else(|e| e.into_inner()) = true;
    if e.manual { e.changed.notify_all() } else { e.changed.notify_one() }
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn WaitForSingleObject(handle: HANDLE, ms: u32) -> u32 {
    let Some(e) = event(handle) else { return WAIT_FAILED };
    let deadline = (ms != INFINITE).then(|| Instant::now() + Duration::from_millis(u64::from(ms)));
    let mut set = e.set.lock().unwrap_or_else(|e| e.into_inner());
    while !*set {
        match deadline {
            None => set = e.changed.wait(set).unwrap_or_else(|e| e.into_inner()),
            Some(d) => {
                let left = d.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return WAIT_TIMEOUT;
                }
                set = e.changed.wait_timeout(set, left).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
    }
    if !e.manual {
        *set = false;
    }
    WAIT_OBJECT_0
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn CloseHandle(handle: HANDLE) -> BOOL {
    let _ = win::CLOSE_OTHER.set(close_event);
    // SAFETY: the caller's handle.
    unsafe { win::CloseHandle(handle) }
}

// ---- memory ----
#[unsafe(no_mangle)]
pub unsafe extern "system" fn VirtualAlloc2(
    process: HANDLE,
    at: *const c_void,
    size: usize,
    kind: u32,
    protect: u32,
    params: *mut win::MEM_EXTENDED_PARAMETER,
    count: u32,
) -> *mut c_void {
    // SAFETY: as the caller's.
    unsafe { win::VirtualAlloc2(process, at, size, kind, protect, params, count) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn VirtualQuery(at: *const c_void, out: *mut win::MEMORY_BASIC_INFORMATION, len: usize) -> usize {
    // SAFETY: as the caller's.
    unsafe { win::VirtualQuery(at, out, len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn CreateFileMappingW(
    file: HANDLE,
    attrs: *const c_void,
    protect: u32,
    high: u32,
    low: u32,
    name: *const u16,
) -> HANDLE {
    // SAFETY: as the caller's.
    unsafe { win::CreateFileMappingW(file, attrs, protect, high, low, name) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn MapViewOfFile(handle: HANDLE, access: u32, high: u32, low: u32, size: usize) -> win::MEMORY_MAPPED_VIEW_ADDRESS {
    // SAFETY: as the caller's.
    unsafe { win::MapViewOfFile(handle, access, high, low, size) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn UnmapViewOfFile(view: win::MEMORY_MAPPED_VIEW_ADDRESS) -> BOOL {
    // SAFETY: as the caller's.
    unsafe { win::UnmapViewOfFile(view) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetWriteWatch(f: u32, at: *const c_void, n: usize, out: *mut *mut c_void, count: *mut usize, g: *mut u32) -> u32 {
    // SAFETY: as the caller's.
    unsafe { win::GetWriteWatch(f, at, n, out, count, g) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn VirtualAlloc(at: *const c_void, size: usize, kind: u32, protect: u32) -> *mut c_void {
    // SAFETY: as the caller's.
    unsafe { win::VirtualAlloc(at, size, kind, protect) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn VirtualFree(at: *mut c_void, size: usize, kind: u32) -> BOOL {
    // SAFETY: as the caller's.
    unsafe { win::VirtualFree(at, size, kind) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn VirtualProtect(at: *const c_void, size: usize, protect: u32, old: *mut u32) -> BOOL {
    // SAFETY: as the caller's.
    unsafe { win::VirtualProtect(at, size, protect, old) }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn MapViewOfFile3(
    handle: HANDLE,
    process: HANDLE,
    at: *const c_void,
    offset: u64,
    size: usize,
    kind: u32,
    protect: u32,
    params: *mut win::MEM_EXTENDED_PARAMETER,
    count: u32,
) -> win::MEMORY_MAPPED_VIEW_ADDRESS {
    // SAFETY: as the caller's.
    unsafe { win::MapViewOfFile3(handle, process, at, offset, size, kind, protect, params, count) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn UnmapViewOfFile2(process: HANDLE, view: win::MEMORY_MAPPED_VIEW_ADDRESS, flags: u32) -> BOOL {
    // SAFETY: as the caller's.
    unsafe { win::UnmapViewOfFile2(process, view, flags) }
}

#[unsafe(no_mangle)]
pub extern "system" fn ResetWriteWatch(_at: *const c_void, _size: usize) -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn GetLastError() -> u32 {
    win::GetLastError()
}

#[unsafe(no_mangle)]
pub extern "system" fn LocalFree(_mem: *mut c_void) -> *mut c_void {
    std::ptr::null_mut()
}

/// Copies from our own memory without faulting on pages that are not there.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ReadProcessMemory(_process: HANDLE, from: *const c_void, to: *mut c_void, size: usize, read: *mut usize) -> BOOL {
    unsafe extern "C" {
        fn mach_vm_read_overwrite(task: mach::mach_port_t, at: u64, size: u64, to: u64, out: *mut u64) -> i32;
    }
    let mut n = 0u64;
    // SAFETY: the kernel copies, or fails for a range not all readable.
    let kr = unsafe { mach_vm_read_overwrite(mach::task(), from as u64, size as u64, to as u64, &mut n) };
    if !read.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *read = if kr == 0 { n as usize } else { 0 } };
    }
    BOOL::from(kr == 0)
}

#[repr(C)]
pub struct MEMORYSTATUSEX {
    pub dwLength: u32,
    pub dwMemoryLoad: u32,
    pub ullTotalPhys: u64,
    pub ullAvailPhys: u64,
    pub ullTotalPageFile: u64,
    pub ullAvailPageFile: u64,
    pub ullTotalVirtual: u64,
    pub ullAvailVirtual: u64,
    pub ullAvailExtendedVirtual: u64,
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GlobalMemoryStatusEx(out: *mut MEMORYSTATUSEX) -> BOOL {
    // SAFETY: plain data, filled in by the call.
    let mut perf: win::PERFORMANCE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: room for it.
    if unsafe { win::K32GetPerformanceInfo(&mut perf, size_of::<win::PERFORMANCE_INFORMATION>() as u32) } == 0 {
        return 0;
    }
    let total = (perf.PhysicalTotal * perf.PageSize) as u64;
    let avail = (perf.PhysicalAvailable * perf.PageSize) as u64;
    let s = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        dwMemoryLoad: (avail * 100).checked_div(total).map_or(0, |free| (100 - free) as u32),
        ullTotalPhys: total,
        ullAvailPhys: avail,
        ullTotalPageFile: (perf.CommitLimit * perf.PageSize) as u64,
        ullAvailPageFile: (perf.CommitLimit.saturating_sub(perf.CommitTotal) * perf.PageSize) as u64,
        ullTotalVirtual: 1 << 47,
        ullAvailVirtual: 1 << 46,
        ullAvailExtendedVirtual: 0,
    };
    // SAFETY: the caller's out struct.
    unsafe { out.write(s) };
    1
}

#[repr(C)]
pub struct SYSTEM_INFO {
    pub wProcessorArchitecture: u16,
    pub wReserved: u16,
    pub dwPageSize: u32,
    pub lpMinimumApplicationAddress: *mut c_void,
    pub lpMaximumApplicationAddress: *mut c_void,
    pub dwActiveProcessorMask: usize,
    pub dwNumberOfProcessors: u32,
    pub dwProcessorType: u32,
    pub dwAllocationGranularity: u32,
    pub wProcessorLevel: u16,
    pub wProcessorRevision: u16,
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetSystemInfo(out: *mut SYSTEM_INFO) {
    let cpus = std::thread::available_parallelism().map_or(8, |n| n.get()) as u32;
    let s = SYSTEM_INFO {
        wProcessorArchitecture: 9, // AMD64
        wReserved: 0,
        dwPageSize: 4096,
        lpMinimumApplicationAddress: 0x1_0000 as *mut c_void,
        lpMaximumApplicationAddress: 0x7fff_fffe_ffff as *mut c_void,
        dwActiveProcessorMask: if cpus >= 64 { usize::MAX } else { (1usize << cpus) - 1 },
        dwNumberOfProcessors: cpus,
        dwProcessorType: 8664,
        dwAllocationGranularity: 0x1_0000,
        wProcessorLevel: 6,
        wProcessorRevision: 0,
    };
    // SAFETY: the caller's out struct.
    unsafe { out.write(s) };
}

// ---- time, ids ----
#[unsafe(no_mangle)]
pub unsafe extern "system" fn QueryPerformanceCounter(out: *mut i64) -> BOOL {
    // SAFETY: the caller's out pointer; 100 ns ticks as Wine counts them.
    unsafe { *out = (mach::clock_gettime_nsec_np(4) / 100) as i64 };
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn QueryPerformanceFrequency(out: *mut i64) -> BOOL {
    // SAFETY: the caller's out pointer.
    unsafe { *out = 10_000_000 };
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn GetCurrentProcessId() -> u32 {
    std::process::id()
}

#[unsafe(no_mangle)]
pub extern "system" fn GetCurrentThreadId() -> u32 {
    // SAFETY: a plain query.
    unsafe { mach::pthread_mach_thread_np(mach::pthread_self()) }
}

/// The pseudo-handle for the calling thread, as Windows gives it.
#[unsafe(no_mangle)]
pub extern "system" fn GetCurrentThread() -> HANDLE {
    -2isize as HANDLE
}

#[unsafe(no_mangle)]
pub extern "system" fn SwitchToThread() -> BOOL {
    std::thread::yield_now();
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn SetThreadPriority(_thread: HANDLE, _priority: i32) -> BOOL {
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn GetThreadTimes(_t: HANDLE, _c: *mut u64, _e: *mut u64, _k: *mut u64, _u: *mut u64) -> BOOL {
    refused("GetThreadTimes");
    win::SetLastError(ERROR_NOT_SUPPORTED);
    0
}

#[unsafe(no_mangle)]
pub extern "system" fn RtlCaptureStackBackTrace(_skip: u32, _n: u32, _frames: *mut *mut c_void, _hash: *mut u32) -> u16 {
    0
}

// ---- exceptions ----
/// The launcher's vectored handlers (`silica-mac`'s dispatcher): add (first, handler) and remove.
pub static VECTORED: OnceLock<(fn(bool, usize) -> usize, fn(usize) -> bool)> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn AddVectoredExceptionHandler(first: u32, handler: *const c_void) -> *mut c_void {
    match VECTORED.get() {
        Some((add, _)) => add(first != 0, handler as usize) as *mut c_void,
        None => {
            refused("AddVectoredExceptionHandler");
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn RemoveVectoredExceptionHandler(id: *mut c_void) -> u32 {
    VECTORED.get().map_or(0, |(_, remove)| u32::from(remove(id as usize)))
}

// ---- modules ----
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetModuleHandleA(name: *const u8) -> HANDLE {
    // SAFETY: as the caller's.
    unsafe { win::GetModuleHandleA(name) }
}

fn wide_name(name: *const u16) -> String {
    if name.is_null() {
        return String::new();
    }
    let mut n = 0;
    // SAFETY: the caller's NUL-terminated name.
    unsafe {
        while *name.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(name, n))
    }
}
fn narrow_name(name: *const u8) -> String {
    if name.is_null() {
        return String::new();
    }
    // SAFETY: the caller's NUL-terminated name.
    unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_string_lossy().into_owned()
}
/// The module's name without its folder.
fn file_part(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}
fn not_found(h: HANDLE) -> HANDLE {
    if h.is_null() {
        win::SetLastError(126); // ERROR_MOD_NOT_FOUND
    }
    h
}

#[unsafe(no_mangle)]
pub extern "system" fn GetModuleHandleW(name: *const u16) -> HANDLE {
    not_found(win::module(file_part(&wide_name(name))))
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetModuleHandleExW(flags: u32, name: *const u16, out: *mut HANDLE) -> BOOL {
    const FROM_ADDRESS: u32 = 4;
    let h = if flags & FROM_ADDRESS != 0 { win::module("") } else { win::module(file_part(&wide_name(name))) };
    if !out.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *out = h };
    }
    BOOL::from(!not_found(h).is_null())
}

#[unsafe(no_mangle)]
pub extern "system" fn LoadLibraryW(name: *const u16) -> HANDLE {
    not_found(win::module(file_part(&wide_name(name))))
}

#[unsafe(no_mangle)]
pub extern "system" fn LoadLibraryExW(name: *const u16, _file: HANDLE, _flags: u32) -> HANDLE {
    not_found(win::module(file_part(&wide_name(name))))
}

#[unsafe(no_mangle)]
pub extern "system" fn LoadLibraryExA(name: *const u8, _file: HANDLE, _flags: u32) -> HANDLE {
    not_found(win::module(file_part(&narrow_name(name))))
}

#[unsafe(no_mangle)]
pub extern "system" fn FreeLibrary(_module: HANDLE) -> BOOL {
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn DisableThreadLibraryCalls(_module: HANDLE) -> BOOL {
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetProcAddress(module: HANDLE, name: *const u8) -> Option<unsafe extern "C" fn() -> isize> {
    // SAFETY: as the caller's.
    unsafe { win::GetProcAddress(module, name) }
}

#[unsafe(no_mangle)]
pub extern "system" fn RegGetValueW(
    _key: HANDLE,
    _sub: *const u16,
    _value: *const u16,
    _flags: u32,
    _kind: *mut u32,
    _data: *mut c_void,
    _len: *mut u32,
) -> u32 {
    ERROR_FILE_NOT_FOUND
}

// ---- other threads, the module list, the registry, unwinding: refused (the
// Windows sampler's; macOS has its own) ----
refuse_zero! {
    CreateToolhelp32Snapshot(a: u32, b: u32) -> isize;
    Thread32First(a: HANDLE, b: *mut c_void) -> BOOL;
    Thread32Next(a: HANDLE, b: *mut c_void) -> BOOL;
    Module32FirstW(a: HANDLE, b: *mut c_void) -> BOOL;
    Module32NextW(a: HANDLE, b: *mut c_void) -> BOOL;
    OpenThread(a: u32, b: BOOL, c: u32) -> isize;
    SuspendThread(a: HANDLE) -> u32;
    ResumeThread(a: HANDLE) -> u32;
    GetThreadContext(a: HANDLE, b: *mut c_void) -> BOOL;
    GetExitCodeThread(a: HANDLE, b: *mut u32) -> BOOL;
    RtlLookupFunctionEntry(a: u64, b: *mut u64, c: *mut c_void) -> isize;
    RtlVirtualUnwind(a: u32, b: u64, c: u64, d: *const c_void, e: *mut c_void, f: *mut *mut c_void, g: *mut u64, h: *mut c_void) -> isize;
}
const ERROR_ACCESS_DENIED: u32 = 5;
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetThreadDescription(_thread: HANDLE, out: *mut *mut u16) -> HRESULT {
    if !out.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *out = std::ptr::null_mut() };
    }
    E_NOTIMPL
}
#[unsafe(no_mangle)]
pub extern "system" fn NtQueryInformationThread(_t: HANDLE, _class: u32, _info: *mut c_void, _len: u32, _ret: *mut u32) -> i32 {
    refused("NtQueryInformationThread");
    STATUS_NOT_IMPLEMENTED
}
macro_rules! refuse_registry {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {$(
        #[unsafe(no_mangle)]
        pub extern "system" fn $name($(_: $ty),*) -> u32 {
            refused(stringify!($name));
            ERROR_ACCESS_DENIED
        }
    )*};
}
refuse_registry! {
    RegCreateKeyExW(a: HANDLE, b: *const u16, c: u32, d: *const u16, e: u32, f: u32, g: *const c_void, h: *mut HANDLE, i: *mut u32);
    RegSetValueExW(a: HANDLE, b: *const u16, c: u32, d: u32, e: *const u8, f: u32);
    RegDeleteKeyW(a: HANDLE, b: *const u16);
    RegNotifyChangeKeyValue(a: HANDLE, b: BOOL, c: u32, d: HANDLE, e: BOOL);
    RegCloseKey(a: HANDLE);
}

// ---- D3D12, DXGI, the shader compiler: refused ----
macro_rules! refuse_hresult {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {$(
        #[unsafe(no_mangle)]
        pub extern "system" fn $name($(_: $ty),*) -> HRESULT {
            refused(stringify!($name));
            E_NOTIMPL
        }
    )*};
}
refuse_hresult! {
    D3D12CreateDevice(a: *mut c_void, b: i32, c: *const c_void, d: *mut *mut c_void);
    D3D12GetDebugInterface(a: *const c_void, b: *mut *mut c_void);
    D3D12SerializeVersionedRootSignature(a: *const c_void, b: *mut *mut c_void, c: *mut *mut c_void);
    D3D12SerializeRootSignature(a: *const c_void, b: i32, c: *mut *mut c_void, d: *mut *mut c_void);
    CreateDXGIFactory2(a: u32, b: *const c_void, c: *mut *mut c_void);
    D3DCompile(a: *const c_void, b: usize, c: *const u8, d: *const c_void, e: *mut c_void, f: *const u8, g: *const u8, h: u32, i: u32, j: *mut *mut c_void, k: *mut *mut c_void);
}

// ---- windows and messages: none here (the launcher's window is Cocoa's) ----
/// The native launcher's window frame (left, top, right, bottom) for any
/// handle: its one window is the only one the Metal backend presents to.
pub static WINDOW_RECT: std::sync::OnceLock<fn() -> Option<[i32; 4]>> = std::sync::OnceLock::new();

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetWindowRect(_hwnd: HANDLE, rect: *mut i32) -> BOOL {
    match WINDOW_RECT.get().and_then(|f| f()) {
        Some(r) if !rect.is_null() => {
            // SAFETY: the caller's RECT (four LONGs).
            unsafe { std::ptr::copy_nonoverlapping(r.as_ptr(), rect, 4) };
            1
        }
        _ => {
            refused("GetWindowRect");
            0
        }
    }
}

refuse_zero! {
    AdjustWindowRect(a: *mut c_void, b: u32, c: BOOL) -> BOOL;
    RegisterClassExW(a: *const c_void) -> u16;
    DefWindowProcW(a: HANDLE, b: u32, c: usize, d: isize) -> isize;
    DispatchMessageW(a: *const c_void) -> isize;
    TranslateMessage(a: *const c_void) -> BOOL;
    GetMessageW(a: *mut c_void, b: HANDLE, c: u32, d: u32) -> BOOL;
    EnumWindows(a: *const c_void, b: isize) -> BOOL;
    InternalGetWindowText(a: HANDLE, b: *mut u16, c: i32) -> i32;
    IsWindowVisible(a: HANDLE) -> BOOL;
    SetWindowTextW(a: HANDLE, b: *const u16) -> BOOL;
    DestroyWindow(a: HANDLE) -> BOOL;
}

#[unsafe(no_mangle)]
pub extern "system" fn LoadCursorW(_instance: HANDLE, _name: *const u16) -> HANDLE {
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn CreateWindowExW(
    _ex: u32,
    _class: *const u16,
    _title: *const u16,
    _style: u32,
    _x: i32,
    _y: i32,
    _w: i32,
    _h: i32,
    _parent: HANDLE,
    _menu: HANDLE,
    _instance: HANDLE,
    _param: *const c_void,
) -> HANDLE {
    refused("CreateWindowExW");
    std::ptr::null_mut()
}

// ---- named in `#[link(name = "ntdll")]` blocks (Win64), and pipes and
// descriptor reads (windows-sys's declarations: the C convention here; the
// Windows thread sampler's tests declare these three Win64 and do not run
// on macOS) ----
const STATUS_NOT_IMPLEMENTED: i32 = 0xC000_0002_u32 as i32;

#[cfg(target_arch = "x86_64")]
#[unsafe(no_mangle)]
pub extern "win64" fn NtQuerySystemInformation(_class: u32, _info: *mut u8, _len: u32, _ret: *mut u32) -> i32 {
    refused("NtQuerySystemInformation");
    STATUS_NOT_IMPLEMENTED
}

/// As ARM64 the sources keep the C convention (tools/macos/native-src.sh).
#[cfg(target_arch = "aarch64")]
#[unsafe(no_mangle)]
pub extern "system" fn NtQuerySystemInformation(_class: u32, _info: *mut u8, _len: u32, _ret: *mut u32) -> i32 {
    refused("NtQuerySystemInformation");
    STATUS_NOT_IMPLEMENTED
}

/// Anonymous pipes: descriptors as handles.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CreatePipe(read: *mut HANDLE, write: *mut HANDLE, _attrs: *const c_void, _size: u32) -> BOOL {
    unsafe extern "C" {
        fn pipe(fds: *mut i32) -> i32;
    }
    let mut fds = [0i32; 2];
    // SAFETY: room for two descriptors; the caller's out pointers.
    unsafe {
        if pipe(fds.as_mut_ptr()) != 0 {
            return 0;
        }
        *read = fds[0] as isize as HANDLE;
        *write = fds[1] as isize as HANDLE;
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn ReadFile(file: HANDLE, buf: *mut u8, len: u32, got: *mut u32, _overlapped: *mut c_void) -> BOOL {
    unsafe extern "C" {
        fn read(fd: i32, buf: *mut u8, len: usize) -> isize;
    }
    // SAFETY: the caller's descriptor and buffer.
    let n = unsafe { read(file as isize as i32, buf, len as usize) };
    if !got.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *got = n.max(0) as u32 };
    }
    BOOL::from(n >= 0)
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn WriteFile(file: HANDLE, buf: *const u8, len: u32, written: *mut u32, _overlapped: *mut c_void) -> BOOL {
    unsafe extern "C" {
        fn write(fd: i32, buf: *const u8, len: usize) -> isize;
    }
    // SAFETY: the caller's descriptor and buffer.
    let n = unsafe { write(file as isize as i32, buf, len as usize) };
    if !written.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *written = n.max(0) as u32 };
    }
    BOOL::from(n >= 0)
}

// ---- strings, randomness, the process ----
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MultiByteToWideChar(page: u32, _flags: u32, src: *const u8, len: i32, dst: *mut u16, room: i32) -> i32 {
    const CP_UTF8: u32 = 65001;
    if src.is_null() {
        return 0;
    }
    // SAFETY: the caller's string, NUL-ended when `len` is -1.
    let bytes = unsafe {
        if len < 0 {
            std::ffi::CStr::from_ptr(src.cast()).to_bytes_with_nul()
        } else {
            std::slice::from_raw_parts(src, len as usize)
        }
    };
    let wide: Vec<u16> = if page == CP_UTF8 {
        String::from_utf8_lossy(bytes).encode_utf16().collect()
    } else {
        bytes.iter().map(|&b| u16::from(b)).collect() // the ANSI page as Latin-1
    };
    if room == 0 {
        return wide.len() as i32;
    }
    if wide.len() > room as usize {
        win::SetLastError(122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    // SAFETY: room for `room` units.
    unsafe { std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len()) };
    wide.len() as i32
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn BCryptGenRandom(_alg: HANDLE, buf: *mut u8, len: u32, _flags: u32) -> i32 {
    unsafe extern "C" {
        fn arc4random_buf(buf: *mut u8, n: usize);
    }
    // SAFETY: the caller's buffer of `len` bytes.
    unsafe { arc4random_buf(buf, len as usize) };
    0
}

/// The launcher's module paths (`0`: the main image); the running program's without it.
pub static MODULE_PATHS: OnceLock<fn(usize) -> Option<String>> = OnceLock::new();

fn module_path(module: HANDLE) -> String {
    MODULE_PATHS
        .get()
        .and_then(|f| f(module as usize))
        .or_else(|| std::env::current_exe().ok().map(|p| p.display().to_string()))
        .unwrap_or_default()
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetModuleFileNameW(module: HANDLE, buf: *mut u16, room: u32) -> u32 {
    let wide: Vec<u16> = module_path(module).encode_utf16().collect();
    let n = wide.len().min(room.saturating_sub(1) as usize);
    // SAFETY: room for `room` units.
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), buf, n);
        *buf.add(n) = 0;
    }
    n as u32
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetModuleFileNameA(module: HANDLE, buf: *mut u8, room: u32) -> u32 {
    let path = module_path(module);
    let n = path.len().min(room.saturating_sub(1) as usize);
    // SAFETY: room for `room` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(path.as_ptr(), buf, n);
        *buf.add(n) = 0;
    }
    n as u32
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize) {
    // SAFETY: plain queries; the caller's out pointers.
    unsafe {
        let me = mach::pthread_self();
        let top = mach::pthread_get_stackaddr_np(me) as usize;
        *high = top;
        *low = top - mach::pthread_get_stacksize_np(me);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn SetLastError(e: u32) {
    win::SetLastError(e);
}

static UNHANDLED: Mutex<usize> = Mutex::new(0);
/// The filter our crates set (`SetUnhandledExceptionFilter`), for the
/// launcher's dispatcher to run last.
pub fn unhandled_filter() -> usize {
    *UNHANDLED.lock().unwrap_or_else(|e| e.into_inner())
}

#[unsafe(no_mangle)]
pub extern "system" fn SetUnhandledExceptionFilter(filter: usize) -> usize {
    std::mem::replace(&mut UNHANDLED.lock().unwrap_or_else(|e| e.into_inner()), filter)
}

#[unsafe(no_mangle)]
pub extern "system" fn IsDebuggerPresent() -> BOOL {
    0
}

/// Asked for only with a debugger there.
#[unsafe(no_mangle)]
pub extern "system" fn DebugBreak() {}

#[unsafe(no_mangle)]
pub extern "system" fn TerminateProcess(process: HANDLE, code: u32) -> BOOL {
    if process as isize == -1 {
        std::process::exit(code as i32);
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DuplicateHandle(
    _from: HANDLE,
    handle: HANDLE,
    _to: HANDLE,
    out: *mut HANDLE,
    _access: u32,
    _inherit: BOOL,
    _options: u32,
) -> BOOL {
    // Our handles are not counted: the same one serves.
    // SAFETY: the caller's out pointer.
    unsafe { *out = handle };
    1
}

// ---- power requests: the launcher keeps the display awake itself ----
#[unsafe(no_mangle)]
pub extern "system" fn PowerCreateRequest(_context: *const c_void) -> HANDLE {
    1 as HANDLE
}
#[unsafe(no_mangle)]
pub extern "system" fn PowerSetRequest(_request: HANDLE, _kind: i32) -> BOOL {
    1
}
#[unsafe(no_mangle)]
pub extern "system" fn PowerClearRequest(_request: HANDLE, _kind: i32) -> BOOL {
    1
}

// ---- files: the title's go through the launcher; these are our crates' few ----
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn CreateFileW(_name: *const u16, _a: u32, _s: u32, _sec: *const c_void, _d: u32, _f: u32, _t: HANDLE) -> HANDLE {
    refused("CreateFileW"); // HID devices, by their Windows paths
    win::SetLastError(ERROR_FILE_NOT_FOUND);
    win::INVALID_HANDLE_VALUE
}

#[unsafe(no_mangle)]
pub extern "system" fn GetLogicalDrives() -> u32 {
    // `Z:` is the host's root, as under Wine (the launcher's paths use it),
    // so the HLE's own drives take other letters.
    1 << 25
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetDiskFreeSpaceExW(_path: *const u16, free: *mut u64, total: *mut u64, all_free: *mut u64) -> BOOL {
    #[repr(C)]
    struct StatFs {
        bsize: u32,
        iosize: i32,
        blocks: u64,
        bfree: u64,
        bavail: u64,
        rest: [u8; 2136],
    }
    // All of macOS' `struct statfs`: the call fills every byte. It was 88
    // short, and the zeros went over the return address (a jump to 0 as the
    // title saved its game).
    const _: () = assert!(std::mem::size_of::<StatFs>() == 2168);
    unsafe extern "C" {
        // ARM64 has only this form, under the plain name.
        #[cfg_attr(target_arch = "x86_64", link_name = "statfs$INODE64")]
        fn statfs(path: *const std::ffi::c_char, buf: *mut StatFs) -> i32;
    }
    // SAFETY: plain data, filled in by the call.
    let mut st: StatFs = unsafe { std::mem::zeroed() };
    // SAFETY: a path and room for the answer.
    if unsafe { statfs(c"/".as_ptr(), &mut st) } != 0 {
        return 0;
    }
    let b = u64::from(st.bsize);
    // SAFETY: the caller's out pointers, each optional.
    unsafe {
        if !free.is_null() {
            *free = st.bavail * b;
        }
        if !total.is_null() {
            *total = st.blocks * b;
        }
        if !all_free.is_null() {
            *all_free = st.bfree * b;
        }
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetFinalPathNameByHandleW(file: HANDLE, buf: *mut u16, room: u32, _flags: u32) -> u32 {
    unsafe extern "C" {
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }
    const F_GETPATH: i32 = 50;
    let mut path = [0u8; 1024];
    // SAFETY: room for MAXPATHLEN bytes.
    if unsafe { fcntl(file as isize as i32, F_GETPATH, path.as_mut_ptr()) } != 0 {
        return 0;
    }
    let end = path.iter().position(|&b| b == 0).unwrap_or(path.len());
    let wide: Vec<u16> = String::from_utf8_lossy(&path[..end]).encode_utf16().collect();
    if wide.len() >= room as usize {
        return wide.len() as u32 + 1;
    }
    // SAFETY: room for `room` units.
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), buf, wide.len());
        *buf.add(wide.len()) = 0;
    }
    wide.len() as u32
}

refuse_zero! {
    CancelIoEx(a: HANDLE, b: *const c_void) -> BOOL;
    GetOverlappedResult(a: HANDLE, b: *const c_void, c: *mut u32, d: BOOL) -> BOOL;
    GetOverlappedResultEx(a: HANDLE, b: *const c_void, c: *mut u32, d: u32, e: BOOL) -> BOOL;
}

// ---- pads: XInput's come from GameController through the launcher; HID has nothing here ----
/// `XINPUT_STATE`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PadReading {
    pub packet: u32,
    pub buttons: u16,
    pub triggers: [u8; 2],
    /// Left x and y, right x and y.
    pub sticks: [i16; 4],
}
/// What the native launcher knows of the pads, by XInput slot.
pub struct Pads {
    /// The pad's last reading, and whether it is a PlayStation pad.
    pub read: fn(u32) -> Option<(PadReading, bool)>,
    /// The speeds of its slow and its fast motor; whether there is a pad.
    pub rumble: fn(u32, u16, u16) -> bool,
}
/// Set by the launcher; without it no pad is connected.
pub static PADS: std::sync::OnceLock<Pads> = std::sync::OnceLock::new();
const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
#[unsafe(no_mangle)]
pub unsafe extern "system" fn XInputGetState(slot: u32, state: *mut c_void) -> u32 {
    let Some((reading, _)) = PADS.get().and_then(|p| (p.read)(slot)) else { return ERROR_DEVICE_NOT_CONNECTED };
    // SAFETY: the caller's XINPUT_STATE.
    unsafe { state.cast::<PadReading>().write_unaligned(reading) };
    0
}
#[unsafe(no_mangle)]
pub unsafe extern "system" fn XInputSetState(slot: u32, vibration: *const c_void) -> u32 {
    // SAFETY: the caller's XINPUT_VIBRATION, two speeds.
    let [low, high] = unsafe { vibration.cast::<[u16; 2]>().read_unaligned() };
    if PADS.get().is_some_and(|p| (p.rumble)(slot, low, high)) { 0 } else { ERROR_DEVICE_NOT_CONNECTED }
}
#[unsafe(no_mangle)]
pub extern "system" fn XInputEnable(_on: BOOL) {}
#[unsafe(no_mangle)]
pub extern "system" fn SetupDiGetClassDevsW(_guid: *const c_void, _e: *const u16, _w: HANDLE, _f: u32) -> isize {
    -1
}
refuse_zero! {
    SetupDiEnumDeviceInterfaces(a: isize, b: *const c_void, c: *const c_void, d: u32, e: *mut c_void) -> BOOL;
    SetupDiGetDeviceInterfaceDetailW(a: isize, b: *const c_void, c: *mut c_void, d: u32, e: *mut u32, f: *mut c_void) -> BOOL;
    SetupDiDestroyDeviceInfoList(a: isize) -> BOOL;
    HidD_GetHidGuid(a: *mut c_void) -> usize;
    HidD_GetAttributes(a: HANDLE, b: *mut c_void) -> u8;
    HidD_GetPreparsedData(a: HANDLE, b: *mut isize) -> u8;
    HidD_FreePreparsedData(a: isize) -> u8;
    HidD_GetFeature(a: HANDLE, b: *mut c_void, c: u32) -> u8;
    HidD_GetSerialNumberString(a: HANDLE, b: *mut c_void, c: u32) -> u8;
    HidP_GetCaps(a: isize, b: *mut c_void) -> i32;
}

// ---- the keyboard: the native launcher's window ----
/// What the native launcher knows of the keyboard, by Windows virtual key.
pub struct Keyboard {
    /// Whether the launcher's window has the focus.
    pub focused: fn() -> bool,
    pub down: fn(u8) -> bool,
    /// The set-1 scan code (0xE0xx when extended), 0 for a key it has not.
    pub scan_code: fn(u8) -> u32,
}
/// Set by the launcher; without it no key is down and no window has the focus.
pub static KEYBOARD: std::sync::OnceLock<Keyboard> = std::sync::OnceLock::new();
/// The launcher's one window, as the Metal backend knows it too.
const LAUNCHER_WINDOW: isize = 1;

#[unsafe(no_mangle)]
pub extern "system" fn GetForegroundWindow() -> isize {
    if KEYBOARD.get().is_some_and(|k| (k.focused)()) { LAUNCHER_WINDOW } else { 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetWindowThreadProcessId(window: HANDLE, process: *mut u32) -> u32 {
    if window as isize != LAUNCHER_WINDOW {
        return 0;
    }
    if !process.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *process = std::process::id() };
    }
    1 // a thread id that is not 0: the window exists
}

#[unsafe(no_mangle)]
pub extern "system" fn GetAsyncKeyState(key: i32) -> i16 {
    let down = u8::try_from(key).is_ok_and(|vk| KEYBOARD.get().is_some_and(|k| (k.down)(vk)));
    if down { i16::MIN } else { 0 }
}

/// Virtual key to scan code only: MAPVK_VK_TO_VSC (0) and its extended form (4).
#[unsafe(no_mangle)]
pub extern "system" fn MapVirtualKeyW(code: u32, kind: u32) -> u32 {
    let scan = u8::try_from(code).ok().zip(KEYBOARD.get()).map_or(0, |(vk, k)| (k.scan_code)(vk));
    match kind {
        0 => scan & 0xff,
        4 => scan,
        _ => 0,
    }
}

// ---- more of Win32's windows: none here ----
refuse_zero! {
    CallWindowProcW(a: usize, b: HANDLE, c: u32, d: usize, e: isize) -> isize;
    DialogBoxIndirectParamW(a: HANDLE, b: *const c_void, c: HANDLE, d: usize, e: isize) -> isize;
    EndDialog(a: HANDLE, b: isize) -> BOOL;
    EnumDisplayMonitors(a: HANDLE, b: *const c_void, c: usize, d: isize) -> BOOL;
    GetClassLongPtrW(a: HANDLE, b: i32) -> usize;
    GetDlgItem(a: HANDLE, b: i32) -> isize;
    GetMonitorInfoW(a: HANDLE, b: *mut c_void) -> BOOL;
    GetPropW(a: HANDLE, b: *const u16) -> isize;
    GetWindowLongPtrW(a: HANDLE, b: i32) -> isize;
    GetWindowTextLengthW(a: HANDLE) -> i32;
    GetWindowTextW(a: HANDLE, b: *mut u16, c: i32) -> i32;
    MonitorFromPoint(a: i64, b: u32) -> isize;
    PostMessageW(a: HANDLE, b: u32, c: usize, d: isize) -> BOOL;
    RemovePropW(a: HANDLE, b: *const u16) -> isize;
    SendMessageTimeoutW(a: HANDLE, b: u32, c: usize, d: isize, e: u32, f: u32, g: *mut usize) -> isize;
    SendMessageW(a: HANDLE, b: u32, c: usize, d: isize) -> isize;
    SetFocus(a: HANDLE) -> isize;
    SetPropW(a: HANDLE, b: *const u16, c: HANDLE) -> BOOL;
    SetWindowLongPtrW(a: HANDLE, b: i32, c: isize) -> isize;
    ShowWindow(a: HANDLE, b: i32) -> BOOL;
    SystemParametersInfoW(a: u32, b: u32, c: *mut c_void, d: u32) -> BOOL;
}
#[unsafe(no_mangle)]
pub extern "system" fn PostQuitMessage(_code: i32) {}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn CreateWindowExA(
    _ex: u32,
    _class: *const u8,
    _title: *const u8,
    _style: u32,
    _x: i32,
    _y: i32,
    _w: i32,
    _h: i32,
    _parent: HANDLE,
    _menu: HANDLE,
    _instance: HANDLE,
    _param: *const c_void,
) -> HANDLE {
    refused("CreateWindowExA");
    std::ptr::null_mut()
}

/// The image's TLS directory the Windows linker makes (silica-loader reads
/// it in its thread callback, which macOS does not run): empty.
#[repr(C)]
pub struct TlsDirectory {
    start: usize,
    end: usize,
    index: *const u32,
    callbacks: usize,
    zero_fill: u32,
    characteristics: u32,
}
// SAFETY: read-only, pointing at a constant.
unsafe impl Sync for TlsDirectory {}
static TLS_INDEX: u32 = 0;
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static _tls_used: TlsDirectory =
    TlsDirectory { start: 0, end: 0, index: &TLS_INDEX, callbacks: 0, zero_fill: 0, characteristics: 0 };

// ---- the pointer and the window's inside, for the mouse camera (silica-hle's gameinput) ----
#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}
#[link(name = "CoreGraphics", kind = "framework")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventGetLocation(event: *const c_void) -> CGPoint;
    fn CGWarpMouseCursorPosition(to: CGPoint) -> i32;
    fn CGAssociateMouseAndMouseCursorPosition(on: i32) -> i32;
    fn CFRelease(object: *const c_void);
}

fn window_frame() -> Option<[i32; 4]> {
    WINDOW_RECT.get().and_then(|f| f())
}

/// The launcher's window has no border in its rectangle's coordinates: its inside is the whole of it.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetClientRect(_hwnd: HANDLE, rect: *mut i32) -> BOOL {
    let Some([left, top, right, bottom]) = window_frame().filter(|_| !rect.is_null()) else { return 0 };
    // SAFETY: the caller's RECT (four LONGs).
    unsafe { std::ptr::copy_nonoverlapping([0, 0, right - left, bottom - top].as_ptr(), rect, 4) };
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn ClientToScreen(_hwnd: HANDLE, point: *mut i32) -> BOOL {
    let Some([left, top, ..]) = window_frame().filter(|_| !point.is_null()) else { return 0 };
    // SAFETY: the caller's POINT (two LONGs).
    unsafe {
        *point += left;
        *point.add(1) += top;
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetCursorPos(point: *mut i32) -> BOOL {
    if point.is_null() {
        return 0;
    }
    // SAFETY: an event of ours, released after its place is read; the caller's POINT.
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return 0;
        }
        let CGPoint { x, y } = CGEventGetLocation(event);
        CFRelease(event);
        *point = x as i32;
        *point.add(1) = y as i32;
    }
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn SetCursorPos(x: i32, y: i32) -> BOOL {
    // SAFETY: plain calls. The second ends the quarter second a warp holds the mouse still for.
    unsafe {
        let moved = CGWarpMouseCursorPosition(CGPoint { x: f64::from(x), y: f64::from(y) }) == 0;
        CGAssociateMouseAndMouseCursorPosition(1);
        BOOL::from(moved)
    }
}

// ---- for hooks shared with the Wine launcher ----
/// Defined here so that no declaration of it reaches HIServices' function of the same name, which writes to its argument.
#[unsafe(no_mangle)]
pub extern "system" fn GetCurrentProcess() -> HANDLE {
    -1isize as HANDLE
}
/// Ours for the same reason: CoreServices has a `Sleep` too.
#[unsafe(no_mangle)]
pub extern "system" fn Sleep(ms: u32) {
    if ms == INFINITE {
        loop {
            std::thread::park();
        }
    }
    if ms == 0 { std::thread::yield_now() } else { std::thread::sleep(Duration::from_millis(u64::from(ms))) }
}
/// x86 keeps its instruction cache itself, and Rosetta sees the pages change; as ARM64 the translator is told.
#[unsafe(no_mangle)]
pub extern "system" fn FlushInstructionCache(_process: HANDLE, at: *const c_void, size: usize) -> BOOL {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: tells the title's translator, and writes nothing.
    unsafe {
        crate::mem::flush_code(at as usize, size)
    };
    let _ = (at, size);
    1
}
/// No console here: a Ctrl-C ends the process as it does any program.
#[unsafe(no_mangle)]
pub extern "system" fn SetConsoleCtrlHandler(_handler: *const c_void, _add: i32) -> i32 {
    1
}
#[unsafe(no_mangle)]
pub extern "system" fn WaitForSingleObjectEx(handle: HANDLE, ms: u32, _alertable: BOOL) -> u32 {
    WaitForSingleObject(handle, ms)
}
/// Named by the HLE's hooks of the title's waits, which the launcher answers itself: not reached.
#[unsafe(no_mangle)]
pub extern "system" fn WaitForMultipleObjects(_n: u32, _handles: *const HANDLE, _all: BOOL, _ms: u32) -> u32 {
    refused("WaitForMultipleObjects");
    WAIT_FAILED
}
refuse_zero! {
    ReleaseSemaphore(a: HANDLE, b: i32, c: *mut i32) -> BOOL;
    SleepConditionVariableCS(a: *mut c_void, b: *mut c_void, c: u32) -> BOOL;
    RtlPcToFileHeader(a: *const c_void, b: *mut *mut c_void) -> usize;
}
// GDI, which silica-game reads the key caps' letters with: no font, so those keep the title's own pictures.
refuse_zero! {
    CreateCompatibleDC(a: HANDLE) -> usize;
    DeleteDC(a: HANDLE) -> BOOL;
    DeleteObject(a: HANDLE) -> BOOL;
    SelectObject(a: HANDLE, b: HANDLE) -> usize;
    GetTextFaceW(a: HANDLE, b: i32, c: *mut u16) -> i32;
    GetGlyphIndicesW(a: HANDLE, b: *const u16, c: i32, d: *mut u16, e: u32) -> u32;
    GetGlyphOutlineW(a: HANDLE, b: u32, c: u32, d: *mut c_void, e: u32, f: *mut c_void, g: *const c_void) -> u32;
    CreateFontW(a: i32, b: i32, c: i32, d: i32, e: i32, f: u32, g: u32, h: u32, i: u32, j: u32, k: u32, l: u32, m: u32, n: *const u16) -> usize;
}
