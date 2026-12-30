//! Apple's CrossArchitecture.framework: loaded at the start, with the callbacks it asks for.

use crate::cpu::{self, Cpu, Entry};
use crate::fault;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn dladdr(at: *const c_void, info: *mut DlInfo) -> c_int;
    fn getsectiondata(header: *const c_void, segment: *const c_char, section: *const c_char, size: *mut usize) -> *mut u8;
    fn getsegmentdata(header: *const c_void, segment: *const c_char, size: *mut usize) -> *mut u8;
    pub fn mmap(at: *mut c_void, size: usize, protection: c_int, flags: c_int, fd: c_int, offset: i64) -> *mut c_void;
    pub fn munmap(at: *mut c_void, size: usize) -> c_int;
    pub fn mprotect(at: *mut c_void, size: usize, protection: c_int) -> c_int;
    pub fn pthread_self() -> usize;
    pub fn pthread_mach_thread_np(thread: usize) -> u32;
}
pub const PRIVATE_ANON: c_int = 0x1002;
const PROT_READ: c_int = 1;
const PROT_EXEC: c_int = 4;
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;

unsafe extern "C" {
    fn getpagesize() -> c_int;
}

#[repr(C)]
struct DlInfo {
    file: *const c_char,
    base: *const c_void,
    symbol: *const c_char,
    address: *const c_void,
}

/// What `framework_init` takes.
#[repr(C)]
struct Callbacks {
    host_boundary: unsafe extern "C" fn(),
    syscall_boundary: unsafe extern "C" fn(),
    deferred: unsafe extern "C" fn(),
    is_host: unsafe extern "C" fn(),
    query: unsafe extern "C" fn(),
    protect: unsafe extern "C" fn(),
    unused: usize,
    host_bitmap: usize,
    host_boundary_live: unsafe extern "C" fn(),
    /// 1: `cpuid` answers with AVX, AVX2 and FMA.
    avx: u64,
    zero: [u64; 2],
}

/// What `set_context_gpr_state` takes: registers, flags, selectors, segment bases.
#[repr(C)]
pub struct General {
    pub registers: [u64; 16],
    pub rflags: u64,
    pub selectors: [u16; 4],
    pub unknown: u64,
    pub fs_base: u64,
    pub gs_base: u64,
    pub spare: [u64; 4],
}

pub struct Framework {
    pub create_context: unsafe extern "C" fn(u32) -> *mut u8,
    pub free_context: unsafe extern "C" fn(u32, *mut u8),
    pub set_general: unsafe extern "C" fn(*mut u8, *const General),
    pub read_general: unsafe extern "C" fn(*mut u8, *mut General),
    pub general: unsafe extern "C" fn(*mut u8) -> *mut u64,
    pub vector: unsafe extern "C" fn(*mut u8) -> *mut u64,
    invalidate: unsafe extern "C" fn(u32, u64, u64),
    pub thread_mode: unsafe extern "C" fn(c_int) -> c_int,
    /// (thread, context, event): 0 not x86-64 code's, 1 an exception of its, 2 and 3 dealt with.
    pub determine_action: unsafe extern "C" fn(u32, *mut u8, *mut fault::Event) -> c_int,
    /// (thread, context, event, 0x428 bytes for the result)
    pub convert_to_x86: unsafe extern "C" fn(u32, *mut u8, *const fault::Event, *mut c_void),
}
static FRAMEWORK: OnceLock<Framework> = OnceLock::new();

pub fn get() -> &'static Framework {
    FRAMEWORK.get().expect("silica_cross::start was not called")
}

/// `[our code's start, its size, the marked addresses' start, their size]`, read by `is_host`.
#[unsafe(no_mangle)]
static silica_cross_host: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// `x86_call`, for the assembly.
#[unsafe(no_mangle)]
static silica_cross_x86_call: AtomicUsize = AtomicUsize::new(0);

/// Whether `at` is code of our library.
pub fn is_ours(at: u64) -> bool {
    let h = &silica_cross_host;
    (at as usize).wrapping_sub(h[0].load(Relaxed)) < h[1].load(Relaxed)
}

/// The generic functions' section: its start and size.
static ANY: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
pub fn is_any(at: u64) -> bool {
    (at as usize).wrapping_sub(ANY[0].load(Relaxed)) < ANY[1].load(Relaxed)
}

pub fn is_host(at: u64) -> bool {
    let h = &silica_cross_host;
    is_ours(at)
        || (at as usize).wrapping_sub(h[2].load(Relaxed)) < h[3].load(Relaxed)
}

/// Loads the framework at `path` and lists our functions. `teb` gives the calling thread's TEB, `gs` for x86-64 code.
/// Call once, before any x86-64 code runs.
pub fn start(path: &std::path::Path, teb: fn() -> usize) -> Result<(), String> {
    let file = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: a plain call.
    if unsafe { getpagesize() } != 0x1000 {
        // It puts a guard page of 4 KiB before each of its two stacks of 16 KiB; with the 16 KiB pages of an ARM64 process
        // the guard takes 12 KiB of the stack, and the translator runs into it.
        return Err("this process has not x86-64's 4 KiB pages (silica_os::mem::small_pages)".into());
    }
    // SAFETY: loads a library and looks its functions up; their types are the ones read from it (module comment).
    unsafe {
        let library = dlopen(file.as_ptr(), 2);
        if library.is_null() {
            return Err(CStr::from_ptr(dlerror()).to_string_lossy().into_owned());
        }
        let find = |from: *mut c_void, name: &CStr| -> Result<*mut c_void, String> {
            let p = dlsym(from, name.as_ptr());
            if p.is_null() { Err(format!("{} is missing", name.to_string_lossy())) } else { Ok(p) }
        };
        use std::mem::transmute as t;
        let framework = Framework {
            create_context: t::<*mut c_void, unsafe extern "C" fn(u32) -> *mut u8>(find(library, c"create_context")?),
            free_context: t::<*mut c_void, unsafe extern "C" fn(u32, *mut u8)>(find(library, c"free_context")?),
            set_general: t::<*mut c_void, unsafe extern "C" fn(*mut u8, *const General)>(find(library, c"set_context_gpr_state")?),
            read_general: t::<*mut c_void, unsafe extern "C" fn(*mut u8, *mut General)>(find(library, c"get_context_gpr_state")?),
            general: t::<*mut c_void, unsafe extern "C" fn(*mut u8) -> *mut u64>(find(library, c"get_internal_gpr_state")?),
            vector: t::<*mut c_void, unsafe extern "C" fn(*mut u8) -> *mut u64>(find(library, c"get_internal_fpr_param")?),
            invalidate: t::<*mut c_void, unsafe extern "C" fn(u32, u64, u64)>(find(library, c"invalidate_region")?),
            thread_mode: t::<*mut c_void, unsafe extern "C" fn(c_int) -> c_int>(find(RTLD_DEFAULT, c"thread_set_x86_64_compat")?),
            determine_action: t::<*mut c_void, unsafe extern "C" fn(u32, *mut u8, *mut fault::Event) -> c_int>(
                find(library, c"determine_action")?,
            ),
            convert_to_x86: t::<*mut c_void, unsafe extern "C" fn(u32, *mut u8, *const fault::Event, *mut c_void)>(
                find(library, c"convert_to_x86_context")?,
            ),
        };
        silica_cross_x86_call.store(find(library, c"x86_call")? as usize, Relaxed);

        // Our own code and the list of its functions.
        let mut info: DlInfo = std::mem::zeroed();
        if dladdr(start as *const c_void, &mut info) == 0 {
            return Err("our own image was not found".into());
        }
        let (mut code_size, mut list_size) = (0, 0);
        let code = getsegmentdata(info.base, c"__TEXT".as_ptr(), &mut code_size);
        let list = getsectiondata(info.base, c"__DATA".as_ptr(), c"__silica_host".as_ptr(), &mut list_size);
        let list: &[Entry] =
            if list.is_null() { &[] } else { std::slice::from_raw_parts(list.cast(), list_size / size_of::<Entry>()) };
        cpu::list(list)?;
        let mut any_size = 0;
        let any = getsectiondata(info.base, c"__TEXT".as_ptr(), c"__silica_any".as_ptr(), &mut any_size);
        ANY[0].store(any as usize, Relaxed);
        ANY[1].store(if any.is_null() { 0 } else { any_size }, Relaxed);
        let marks = cpu::marks();
        for (slot, value) in silica_cross_host.iter().zip([code as usize, code_size, marks.0, marks.1]) {
            slot.store(value, Relaxed);
        }
        cpu::set_teb(teb);
        fault::handle();

        // This thread's mode first: a refusal means the program has not Apple's permission.
        let refused = (framework.thread_mode)(1);
        if refused != 0 {
            return Err(format!("macOS refuses the x86-64 thread mode ({refused}): not started by the signed loader"));
        }
        let init: unsafe extern "C" fn(u32, *const Callbacks) = t(find(library, c"framework_init")?);
        let callbacks = Box::leak(Box::new(Callbacks {
            host_boundary: silica_cross_boundary,
            syscall_boundary: silica_cross_syscall,
            deferred,
            is_host: silica_cross_is_host,
            query: silica_cross_query,
            protect: silica_cross_protect,
            unused: 0,
            host_bitmap: 0,
            host_boundary_live: silica_cross_boundary_live,
            avx: 1,
            zero: [0; 2],
        }));
        init(pthread_mach_thread_np(pthread_self()), callbacks);
        let _ = FRAMEWORK.set(framework);
    }
    Ok(())
}

/// Tells the framework that the x86-64 code in `[at, at + size)` was changed: its translation is dropped.
pub fn invalidate(at: usize, size: usize) {
    if let Some(f) = FRAMEWORK.get() {
        let from = at & !0xfff;
        let size = (at + size).next_multiple_of(0x1000) - from;
        // SAFETY: a range of whole pages; the framework only drops what it holds of it.
        unsafe { (f.invalidate)(pthread_mach_thread_np(pthread_self()), from as u64, size as u64) };
    }
}

/// An address of code as its symbol, for a report.
pub fn name(at: usize) -> String {
    // SAFETY: plain data, filled in by the call, which takes any address.
    unsafe {
        let mut info: DlInfo = std::mem::zeroed();
        if dladdr(at as *const c_void, &mut info) == 0 || info.symbol.is_null() {
            return format!("{at:#x}");
        }
        format!("{}+{:#x}", CStr::from_ptr(info.symbol).to_string_lossy(), at - info.address as usize)
    }
}

unsafe extern "C" fn deferred() {
    eprintln!("silica-cross: the framework's deferred handler was reached");
    std::process::abort();
}

#[repr(C)]
pub struct Region {
    valid: u32,
    protection: u32,
    from: u64,
    to: u64,
}
/// What the framework asks about an address it is to translate. Code is told as readable and executable, not writable:
/// then it leaves the pages' protection alone, and [`invalidate`] is ours to call. What cannot be read is no code: going
/// there is a fault of the x86-64 code.
#[unsafe(no_mangle)]
extern "C" fn silica_cross_query_rust(at: u64) -> Region {
    let page = at & !0xfff;
    let valid = !is_host(at) && readable(page);
    Region { valid: valid.into(), protection: if valid { (PROT_READ | PROT_EXEC) as u32 } else { 0 }, from: page, to: page + 0x1000 }
}
fn readable(page: u64) -> bool {
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn mach_vm_region(task: u32, at: *mut u64, size: *mut u64, flavor: c_int, info: *mut i32, count: *mut u32, object: *mut u32) -> c_int;
    }
    const BASIC_64: c_int = 9;
    let (mut at, mut size, mut info, mut count, mut object) = (page, 0, [0; 9], 9, 0);
    // SAFETY: the region at or after an address: its protection is the first word.
    let e = unsafe { mach_vm_region(mach_task_self_, &mut at, &mut size, BASIC_64, info.as_mut_ptr(), &mut count, &mut object) };
    e == 0 && at <= page && info[0] & PROT_READ != 0
}
/// x86-64 code is only read: it is never executable for the Mac.
#[unsafe(no_mangle)]
extern "C" fn silica_cross_protect_rust(at: *mut c_void, size: usize, protection: c_int) -> c_int {
    let p = if protection & PROT_EXEC != 0 { (protection & !PROT_EXEC) | PROT_READ } else { protection };
    // SAFETY: the framework's own request about pages of x86-64 code.
    unsafe { mprotect(at, size, p) }
}

#[allow(improper_ctypes)] // `Cpu` goes through the assembly as it is.
unsafe extern "C" {
    pub fn silica_cross_enter(thread: u32, context: *mut u8, rip: u64, left: *mut cpu::Left);
    /// Calls `f(cpu)`: 0 when it returned, 1 when [`silica_cross_leave`] came back here from deeper.
    pub fn silica_cross_serve(f: unsafe extern "C" fn(*mut Cpu), cpu: *mut Cpu, saved: *mut [u64; 21]) -> c_int;
    pub fn silica_cross_leave(saved: *const [u64; 21]) -> !;
    fn silica_cross_boundary();
    fn silica_cross_boundary_live();
    fn silica_cross_syscall();
    fn silica_cross_is_host();
    fn silica_cross_query();
    fn silica_cross_protect();
}

// The framework keeps the stack pointer `x86_call` was entered with and sets it again before it jumps to a boundary
// function, so everything needed on the way back lies on this stack.
std::arch::global_asm!(
    ".text", ".p2align 2",
    // silica_cross_enter(thread, context, rip, left): runs x86-64 code until it leaves for an address of ours.
    ".globl _silica_cross_enter", "_silica_cross_enter:",
    "sub sp, sp, #0xe0",
    "stp x29, x30, [sp, #0x00]", "stp x19, x20, [sp, #0x10]", "stp x21, x22, [sp, #0x20]", "stp x23, x24, [sp, #0x30]",
    "stp x25, x26, [sp, #0x40]", "stp x27, x28, [sp, #0x50]", "stp d8, d9, [sp, #0x60]", "stp d10, d11, [sp, #0x70]",
    "stp d12, d13, [sp, #0x80]", "stp d14, d15, [sp, #0x90]",
    "mrs x9, FPCR", "stp x9, x3, [sp, #0xa0]", "str x1, [sp, #0xb0]", "str w0, [sp, #0xc8]",
    // x86_call loads xmm0 to xmm3 alone; the others are ours to put in their registers, here and back at a boundary.
    "ldp q4, q5, [x1, #0x1d0]", "ldp q6, q7, [x1, #0x1f0]", "ldp q8, q9, [x1, #0x210]", "ldp q10, q11, [x1, #0x230]",
    "ldp q12, q13, [x1, #0x250]", "ldp q14, q15, [x1, #0x270]",
    // The same with the x86-64 code's rounding and denormal modes: the byte at 0x15e says that they are set.
    "ldr x9, [x3, #0x20]", "msr FPCR, x9", "mov w9, #1", "strb w9, [x1, #0x15e]",
    "adrp x16, _silica_cross_x86_call@PAGE", "ldr x16, [x16, _silica_cross_x86_call@PAGEOFF]", "br x16",
    // x0 = where the x86-64 code goes, x1 = 1 when a return address (x2) is still to be pushed.
    ".globl _silica_cross_boundary", "_silica_cross_boundary:",
    // One of the functions that go the short way (cpu::short)? Their table: the lowest address, the span, 64 places.
    "adrp x9, _silica_cross_short@PAGE", "add x9, x9, _silica_cross_short@PAGEOFF",
    "ldp x10, x11, [x9], #0x10", "sub x12, x0, x10", "cmp x12, x11", "b.hs 7f",
    "ubfx x12, x0, #2, #6",
    "5:", "add x13, x9, x12, lsl #4", "ldp x14, x15, [x13]", "cmp x14, x0", "b.eq 6f",
    "cbz x14, 7f", "add x12, x12, #1", "and x12, x12, #0x3f", "b 5b",
    "7:",
    "mov w4, #1",
    "1:",
    "ldp x9, x3, [sp, #0xa0]", "mrs x10, FPCR", "msr FPCR, x9", "stp x0, x1, [x3]", "stp x2, x4, [x3, #0x10]",
    "str x10, [x3, #0x20]", "ldr x5, [sp, #0xb0]",
    "stp q4, q5, [x5, #0x1d0]", "stp q6, q7, [x5, #0x1f0]", "stp q8, q9, [x5, #0x210]", "stp q10, q11, [x5, #0x230]",
    "stp q12, q13, [x5, #0x250]", "stp q14, q15, [x5, #0x270]",
    "ldp x29, x30, [sp, #0x00]", "ldp x19, x20, [sp, #0x10]", "ldp x21, x22, [sp, #0x20]", "ldp x23, x24, [sp, #0x30]",
    "ldp x25, x26, [sp, #0x40]", "ldp x27, x28, [sp, #0x50]", "ldp d8, d9, [sp, #0x60]", "ldp d10, d11, [sp, #0x70]",
    "ldp d12, d13, [sp, #0x80]", "ldp d14, d15, [sp, #0x90]",
    "add sp, sp, #0xe0", "ret",
    // The short way: its adapter (x15) runs here, on x86_call's frame and with the x86-64 code's modes, as writing the
    // FPCR twice costs more than such a function. Only while that code rounds to nearest, as ours does.
    "6:", "mrs x10, FPCR", "tst x10, #0xc00000", "b.ne 7b",
    "ldr x5, [sp, #0xb0]", "stp x1, x2, [sp, #0xb8]",
    "stp q4, q5, [x5, #0x1d0]", "stp q6, q7, [x5, #0x1f0]", "stp q8, q9, [x5, #0x210]", "stp q10, q11, [x5, #0x230]",
    "stp q12, q13, [x5, #0x250]", "stp q14, q15, [x5, #0x270]",
    "ldr x3, [sp, #0xa8]", "ldr x0, [x3, #0x28]", "mov x29, sp", "blr x15",
    "ldr x5, [sp, #0xb0]", "ldp x1, x2, [sp, #0xb8]",
    "ldp q4, q5, [x5, #0x1d0]", "ldp q6, q7, [x5, #0x1f0]", "ldp q8, q9, [x5, #0x210]", "ldp q10, q11, [x5, #0x230]",
    "ldp q12, q13, [x5, #0x250]", "ldp q14, q15, [x5, #0x270]",
    // On behind the call: the return address is in x2, or on the x86-64 stack (its rsp is at 0x30).
    "cbnz x1, 8f", "ldr x6, [x5, #0x30]", "ldr x2, [x6], #8", "str x6, [x5, #0x30]",
    "8:", "mov x0, x2", "bl _silica_cross_is_host", "cbnz w0, 9f",
    "mov w9, #1", "strb w9, [x5, #0x15e]", "ldr w0, [sp, #0xc8]", "mov x1, x5",
    "adrp x16, _silica_cross_x86_call@PAGE", "ldr x16, [x16, _silica_cross_x86_call@PAGEOFF]", "br x16",
    // It returns to an address of ours: the long way from here.
    "9:", "mov x0, x2", "mov x1, #0", "mov x2, #0", "b 7b",
    ".globl _silica_cross_syscall", "_silica_cross_syscall:",
    "mov w4, #2", "b 1b",
    // The same, with the x86-64 registers still in x0..x15 and q0..q3 and the target in x16.
    ".globl _silica_cross_boundary_live", "_silica_cross_boundary_live:",
    "ldr x17, [sp, #0xb0]",
    "stp x0, x1, [x17, #0x10]", "stp x2, x3, [x17, #0x20]", "stp x4, x5, [x17, #0x30]", "stp x6, x7, [x17, #0x40]",
    "stp x8, x9, [x17, #0x50]", "stp x10, x11, [x17, #0x60]", "stp x12, x13, [x17, #0x70]", "stp x14, x15, [x17, #0x80]",
    "stp q0, q1, [x17, #0x190]", "stp q2, q3, [x17, #0x1b0]",
    "mov x0, x16", "mov x1, #0", "mov x2, #0", "b _silica_cross_boundary",
    // The same after a signal: the handler has set the stack pointer, x18 and x16 (crate::fault).
    ".globl _silica_cross_fault", "_silica_cross_fault:",
    "ldr x17, [sp, #0xb0]",
    "stp x0, x1, [x17, #0x10]", "stp x2, x3, [x17, #0x20]", "stp x4, x5, [x17, #0x30]", "stp x6, x7, [x17, #0x40]",
    "stp x8, x9, [x17, #0x50]", "stp x10, x11, [x17, #0x60]", "stp x12, x13, [x17, #0x70]", "stp x14, x15, [x17, #0x80]",
    "stp q0, q1, [x17, #0x190]", "stp q2, q3, [x17, #0x1b0]",
    "mov x0, x16", "mov x1, #0", "mov x2, #0", "mov w4, #3", "b 1b",
    // silica_cross_serve(f, cpu, saved), silica_cross_leave(saved): what a call keeps, and the way back to it.
    ".globl _silica_cross_serve", "_silica_cross_serve:",
    "stp x19, x20, [x2, #0x00]", "stp x21, x22, [x2, #0x10]", "stp x23, x24, [x2, #0x20]", "stp x25, x26, [x2, #0x30]",
    "stp x27, x28, [x2, #0x40]", "stp x29, x30, [x2, #0x50]", "stp d8, d9, [x2, #0x60]", "stp d10, d11, [x2, #0x70]",
    "stp d12, d13, [x2, #0x80]", "stp d14, d15, [x2, #0x90]", "mov x9, sp", "str x9, [x2, #0xa0]",
    "stp x29, x30, [sp, #-0x10]!", "mov x29, sp", "mov x9, x0", "mov x0, x1", "blr x9",
    "ldp x29, x30, [sp], #0x10", "mov w0, #0", "ret",
    ".globl _silica_cross_leave", "_silica_cross_leave:",
    "ldp x19, x20, [x0, #0x00]", "ldp x21, x22, [x0, #0x10]", "ldp x23, x24, [x0, #0x20]", "ldp x25, x26, [x0, #0x30]",
    "ldp x27, x28, [x0, #0x40]", "ldp x29, x30, [x0, #0x50]", "ldp d8, d9, [x0, #0x60]", "ldp d10, d11, [x0, #0x70]",
    "ldp d12, d13, [x0, #0x80]", "ldp d14, d15, [x0, #0x90]", "ldr x9, [x0, #0xa0]", "mov sp, x9", "mov w0, #1", "ret",
    // bool is_host(address): only x8 to x10 may change.
    ".globl _silica_cross_is_host", "_silica_cross_is_host:",
    "adrp x8, _silica_cross_host@PAGE", "add x8, x8, _silica_cross_host@PAGEOFF",
    "ldp x9, x10, [x8]", "sub x9, x0, x9", "cmp x9, x10", "b.lo 2f",
    "ldp x9, x10, [x8, #0x10]", "sub x9, x0, x9", "cmp x9, x10",
    "2:", "cset w0, lo", "ret",
    // The two calls in Rust, with the vector registers kept: they hold x86-64 values.
    ".macro SILICA_KEEP name, target",
    ".globl \\name", "\\name:",
    "stp x29, x30, [sp, #-0x10]!", "mov x29, sp", "sub sp, sp, #0x200",
    "stp q0, q1, [sp, #0x000]", "stp q2, q3, [sp, #0x020]", "stp q4, q5, [sp, #0x040]", "stp q6, q7, [sp, #0x060]",
    "stp q8, q9, [sp, #0x080]", "stp q10, q11, [sp, #0x0a0]", "stp q12, q13, [sp, #0x0c0]", "stp q14, q15, [sp, #0x0e0]",
    "stp q16, q17, [sp, #0x100]", "stp q18, q19, [sp, #0x120]", "stp q20, q21, [sp, #0x140]", "stp q22, q23, [sp, #0x160]",
    "stp q24, q25, [sp, #0x180]", "stp q26, q27, [sp, #0x1a0]", "stp q28, q29, [sp, #0x1c0]", "stp q30, q31, [sp, #0x1e0]",
    "bl \\target",
    "ldp q0, q1, [sp, #0x000]", "ldp q2, q3, [sp, #0x020]", "ldp q4, q5, [sp, #0x040]", "ldp q6, q7, [sp, #0x060]",
    "ldp q8, q9, [sp, #0x080]", "ldp q10, q11, [sp, #0x0a0]", "ldp q12, q13, [sp, #0x0c0]", "ldp q14, q15, [sp, #0x0e0]",
    "ldp q16, q17, [sp, #0x100]", "ldp q18, q19, [sp, #0x120]", "ldp q20, q21, [sp, #0x140]", "ldp q22, q23, [sp, #0x160]",
    "ldp q24, q25, [sp, #0x180]", "ldp q26, q27, [sp, #0x1a0]", "ldp q28, q29, [sp, #0x1c0]", "ldp q30, q31, [sp, #0x1e0]",
    "add sp, sp, #0x200", "ldp x29, x30, [sp], #0x10", "ret",
    ".endm",
    "SILICA_KEEP _silica_cross_query, _silica_cross_query_rust",
    "SILICA_KEEP _silica_cross_protect, _silica_cross_protect_rust",
);
