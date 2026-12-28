//! The few macOS system calls this crate uses, declared by hand (the
//! workspace takes no `libc` dependency). Layouts are those of
//! `x86_64-apple-darwin`, the target path B runs as under Rosetta, and of
//! `aarch64-apple-darwin` where they are the same (the registers are not).

#![allow(non_camel_case_types, dead_code)]

use std::ffi::{c_char, c_int, c_void};

pub type kern_return_t = c_int;
pub type mach_port_t = u32;
pub type vm_prot_t = c_int;

pub const VM_PROT_NONE: vm_prot_t = 0;
pub const VM_PROT_READ: vm_prot_t = 1;
pub const VM_PROT_WRITE: vm_prot_t = 2;
pub const VM_PROT_EXECUTE: vm_prot_t = 4;
pub const VM_FLAGS_FIXED: c_int = 0;
pub const VM_FLAGS_ANYWHERE: c_int = 1;
pub const VM_FLAGS_OVERWRITE: c_int = 0x4000;
pub const VM_REGION_BASIC_INFO_64: c_int = 9;
pub const MAP_MEM_VM_SHARE: c_int = 0x40_0000;
pub const MACH_TASK_BASIC_INFO: c_int = 20;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct vm_region_basic_info_64 {
    pub protection: vm_prot_t,
    pub max_protection: vm_prot_t,
    pub inheritance: u32,
    pub shared: u32,
    pub reserved: u32,
    pub offset: u64,
    pub behavior: c_int,
    pub user_wired_count: u16,
}
// `#pragma pack(4)` in the system header: 36 bytes, 9 words.
pub const VM_REGION_BASIC_INFO_COUNT_64: u32 = 9;

pub const PROT_NONE: c_int = 0;
pub const PROT_READ: c_int = 1;
pub const PROT_WRITE: c_int = 2;
pub const PROT_EXEC: c_int = 4;
pub const MAP_SHARED: c_int = 0x0001;
pub const MAP_PRIVATE: c_int = 0x0002;
pub const MAP_FIXED: c_int = 0x0010;
pub const MAP_ANON: c_int = 0x1000;
pub const MAP_FAILED: *mut c_void = !0usize as *mut c_void;

pub const SIGBUS: c_int = 10;
pub const SIGSEGV: c_int = 11;
pub const SIGILL: c_int = 4;
pub const SA_SIGINFO: c_int = 0x0040;
pub const SA_NODEFER: c_int = 0x0010;
pub const SA_ONSTACK: c_int = 0x0001;

#[repr(C)]
pub struct sigaction_t {
    pub handler: usize,
    pub mask: u32,
    pub flags: c_int,
}

#[repr(C)]
pub struct siginfo_t {
    pub signo: c_int,
    pub errno: c_int,
    pub code: c_int,
    pub pid: c_int,
    pub uid: u32,
    pub status: c_int,
    pub addr: *mut c_void,
}

/// `__darwin_x86_exception_state64`.
#[repr(C)]
pub struct exception_state {
    pub trapno: u16,
    pub cpu: u16,
    pub err: u32,
    pub faultvaddr: u64,
}

/// `__darwin_x86_thread_state64`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct thread_state {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rsp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    pub rflags: u64,
    pub cs: u64,
    pub fs: u64,
    pub gs: u64,
}
pub const X86_THREAD_STATE64: c_int = 4;
pub const X86_THREAD_STATE64_COUNT: u32 = 42;

/// The start of ARM64's `__darwin_mcontext64`: the faulting address and the
/// exception syndrome, then the registers.
#[cfg(target_arch = "aarch64")]
#[repr(C)]
pub struct mcontext {
    pub far: u64,
    pub esr: u32,
    pub exception: u32,
    pub x: [u64; 29],
    pub fp: u64,
    pub lr: u64,
    pub sp: u64,
    pub pc: u64,
    pub cpsr: u32,
    pub pad: u32,
}

/// The start of `__darwin_mcontext64`: exception state, thread state, then
/// the float state (`__darwin_x86_float_state64`, `xmm0` at its offset 168).
#[cfg(target_arch = "x86_64")]
#[repr(C)]
pub struct mcontext {
    pub es: exception_state,
    pub ss: thread_state,
    pub fs: [u8; 524],
}
pub const FLOAT_XMM0: usize = 168;
pub const FLOAT_MXCSR: usize = 32;

#[repr(C)]
pub struct ucontext_t {
    pub onstack: c_int,
    pub sigmask: u32,
    pub stack_sp: *mut c_void,
    pub stack_size: usize,
    pub stack_flags: c_int,
    pub link: *mut c_void,
    pub mcsize: usize,
    pub mcontext: *mut mcontext,
}

pub const RTLD_NOW: c_int = 2;
pub const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
pub const CLOCK_UPTIME_RAW: c_int = 8;

/// `vm_region_submap_short_info_64` (packed to 4 bytes): it names a region's
/// tag without counting its pages.
#[repr(C, packed(4))]
#[derive(Clone, Copy, Default)]
pub struct vm_region_submap_short_info_64 {
    pub protection: vm_prot_t,
    pub max_protection: vm_prot_t,
    pub inheritance: u32,
    pub offset: u64,
    pub user_tag: u32,
    pub ref_count: u32,
    pub shadow_depth: u16,
    pub external_pager: u8,
    pub share_mode: u8,
    pub is_submap: c_int,
    pub behavior: c_int,
    pub object_id: u32,
    pub user_wired_count: u16,
    pub flags: u16,
}
pub const VM_REGION_SUBMAP_SHORT_INFO_COUNT_64: u32 = 12;
const _: () = assert!(size_of::<vm_region_submap_short_info_64>() == 48);
/// The tags of Rosetta's own memory (`VM_MEMORY_ROSETTA` and the nine after it).
pub const VM_MEMORY_ROSETTA: std::ops::RangeInclusive<u32> = 230..=239;

unsafe extern "C" {
    pub static mach_task_self_: mach_port_t;
    pub fn mach_vm_allocate(task: mach_port_t, address: *mut u64, size: u64, flags: c_int) -> kern_return_t;
    pub fn mach_vm_deallocate(task: mach_port_t, address: u64, size: u64) -> kern_return_t;
    pub fn mach_vm_protect(
        task: mach_port_t,
        address: u64,
        size: u64,
        set_maximum: c_int,
        prot: vm_prot_t,
    ) -> kern_return_t;
    pub fn mach_vm_region(
        task: mach_port_t,
        address: *mut u64,
        size: *mut u64,
        flavor: c_int,
        info: *mut vm_region_basic_info_64,
        count: *mut u32,
        object: *mut mach_port_t,
    ) -> kern_return_t;
    pub fn mach_vm_region_recurse(
        task: mach_port_t,
        address: *mut u64,
        size: *mut u64,
        depth: *mut u32,
        info: *mut vm_region_submap_short_info_64,
        count: *mut u32,
    ) -> kern_return_t;
    pub fn mach_make_memory_entry_64(
        task: mach_port_t,
        size: *mut u64,
        offset: u64,
        permission: vm_prot_t,
        handle: *mut mach_port_t,
        parent: mach_port_t,
    ) -> kern_return_t;
    pub fn mach_vm_map(
        task: mach_port_t,
        address: *mut u64,
        size: u64,
        mask: u64,
        flags: c_int,
        object: mach_port_t,
        offset: u64,
        copy: c_int,
        cur: vm_prot_t,
        max: vm_prot_t,
        inheritance: u32,
    ) -> kern_return_t;
    pub fn mach_port_deallocate(task: mach_port_t, name: mach_port_t) -> kern_return_t;
    pub fn task_info(task: mach_port_t, flavor: c_int, info: *mut u32, count: *mut u32) -> kern_return_t;
    pub fn sysctlbyname(name: *const c_char, old: *mut c_void, len: *mut usize, new: *const c_void, newlen: usize) -> c_int;
    pub fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
    pub fn munmap(addr: *mut c_void, len: usize) -> c_int;
    pub fn dup(fd: c_int) -> c_int;
    pub fn close(fd: c_int) -> c_int;
    pub fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    pub fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
    pub fn sys_icache_invalidate(start: *mut c_void, len: usize);
    pub fn sigaction(sig: c_int, act: *const sigaction_t, old: *mut sigaction_t) -> c_int;
    pub fn pthread_self() -> usize;
    pub fn pthread_mach_thread_np(thread: usize) -> mach_port_t;
    pub fn pthread_get_stackaddr_np(thread: usize) -> *mut c_void;
    pub fn pthread_get_stacksize_np(thread: usize) -> usize;
    pub fn mach_thread_self() -> mach_port_t;
    pub fn thread_suspend(thread: mach_port_t) -> kern_return_t;
    pub fn thread_resume(thread: mach_port_t) -> kern_return_t;
    pub fn thread_get_state(thread: mach_port_t, flavor: c_int, state: *mut u32, count: *mut u32) -> kern_return_t;
    pub fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    pub fn clock_gettime_nsec_np(clock: c_int) -> u64;
    pub fn getpagesize() -> c_int;
}

#[cfg(target_arch = "aarch64")]
unsafe extern "C" {
    pub fn posix_spawnattr_init(attributes: *mut *mut c_void) -> c_int;
    pub fn posix_spawnattr_setflags(attributes: *mut *mut c_void, flags: i16) -> c_int;
    /// Not in Apple's headers; ARM64 Wine imports it too.
    pub fn posix_spawnattr_set_4k_page_size_np(attributes: *mut *mut c_void) -> c_int;
    pub fn posix_spawn(
        pid: *mut c_int,
        path: *const c_char,
        actions: *const c_void,
        attributes: *const *mut c_void,
        argv: *const *const c_char,
        environment: *const *const c_char,
    ) -> c_int;
    pub fn _NSGetExecutablePath(buffer: *mut c_char, size: *mut u32) -> c_int;
    pub fn _NSGetEnviron() -> *const *const *const c_char;
}

pub fn task() -> mach_port_t {
    // SAFETY: a constant the kernel sets before main.
    unsafe { mach_task_self_ }
}
