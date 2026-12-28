//! Address space: reserve, commit, protect, decommit, release, query, and
//! making written code run.
//!
//! The model is Windows': a reservation of address space, pages committed
//! in it, released only whole. On macOS a reservation is `PROT_NONE`
//! anonymous memory, a commit is a protection change (pages come on first
//! touch, zeroed), and a decommit maps fresh pages over the range. Release
//! takes the size on both, because macOS keeps no record of reservations.

/// A page protection. The value is the platform's own (`PAGE_*` on Windows,
/// `PROT_*` bits on macOS), so one read back by [`protect`] or [`query`]
/// can be given back unchanged.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Protect(pub u32);

#[cfg(windows)]
mod consts {
    use windows_sys::Win32::System::Memory as m;
    pub const NONE: u32 = m::PAGE_NOACCESS;
    pub const READ: u32 = m::PAGE_READONLY;
    pub const READ_WRITE: u32 = m::PAGE_READWRITE;
    pub const READ_EXECUTE: u32 = m::PAGE_EXECUTE_READ;
    pub const READ_WRITE_EXECUTE: u32 = m::PAGE_EXECUTE_READWRITE;
}
#[cfg(not(windows))]
mod consts {
    pub const NONE: u32 = 0;
    pub const READ: u32 = 1;
    pub const READ_WRITE: u32 = 3;
    pub const READ_EXECUTE: u32 = 5;
    pub const READ_WRITE_EXECUTE: u32 = 7;
}

impl Protect {
    pub const NONE: Protect = Protect(consts::NONE);
    pub const READ: Protect = Protect(consts::READ);
    pub const READ_WRITE: Protect = Protect(consts::READ_WRITE);
    pub const READ_EXECUTE: Protect = Protect(consts::READ_EXECUTE);
    pub const READ_WRITE_EXECUTE: Protect = Protect(consts::READ_WRITE_EXECUTE);

    /// Whether writes are allowed.
    pub fn writable(self) -> bool {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Memory as m;
            let base = self.0 & 0xff;
            base & (m::PAGE_READWRITE | m::PAGE_WRITECOPY | m::PAGE_EXECUTE_READWRITE | m::PAGE_EXECUTE_WRITECOPY)
                != 0
        }
        #[cfg(not(windows))]
        {
            self.0 & 2 != 0
        }
    }
}

/// What [`query`] finds at an address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Free,
    Reserved,
    Committed,
}

/// A run of pages with the same state and protection.
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub base: usize,
    pub size: usize,
    /// The start of the reservation the run is in (Windows); the run's base on macOS.
    pub allocation_base: usize,
    pub state: State,
    pub protect: Protect,
}

/// The granule reservations are aligned to: 64 KiB, as Windows, on both.
pub const GRANULE: usize = 0x1_0000;

/// The page size protections apply to (4 KiB; Rosetta processes have 4 KiB pages too, ARM64 ones after
/// [`small_pages`]).
pub const PAGE: usize = 0x1000;

#[cfg(windows)]
mod imp {
    use super::{Protect, Region, State};
    use std::ffi::c_void;
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory as m;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    pub unsafe fn reserve(at: usize, size: usize) -> *mut u8 {
        // SAFETY: a fresh reservation; nothing refers to it.
        unsafe { m::VirtualAlloc(at as *const c_void, size, m::MEM_RESERVE, m::PAGE_NOACCESS).cast() }
    }
    pub unsafe fn commit(at: usize, size: usize, p: Protect) -> bool {
        // SAFETY: the caller's range, inside a reservation of its own.
        unsafe { !m::VirtualAlloc(at as *const c_void, size, m::MEM_COMMIT, p.0).is_null() }
    }
    pub unsafe fn allocate(at: usize, size: usize, p: Protect) -> *mut u8 {
        // SAFETY: a fresh allocation, at a free address or none.
        unsafe { m::VirtualAlloc(at as *const c_void, size, m::MEM_RESERVE | m::MEM_COMMIT, p.0).cast() }
    }
    pub unsafe fn protect(at: usize, size: usize, p: Protect) -> Option<Protect> {
        let mut old = 0;
        // SAFETY: the caller's committed range.
        (unsafe { m::VirtualProtect(at as *const c_void, size, p.0, &mut old) } != 0).then_some(Protect(old))
    }
    pub unsafe fn decommit(at: usize, size: usize) -> bool {
        // SAFETY: the caller's range; its contents go.
        unsafe { m::VirtualFree(at as *mut c_void, size, m::MEM_DECOMMIT) != 0 }
    }
    pub unsafe fn release(at: usize, _size: usize) -> bool {
        // SAFETY: the caller's whole reservation.
        unsafe { m::VirtualFree(at as *mut c_void, 0, m::MEM_RELEASE) != 0 }
    }
    pub fn query(at: usize) -> Option<Region> {
        // SAFETY: plain data, filled in by the call.
        let mut info: m::MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size; any address may be asked about.
        if unsafe { m::VirtualQuery(at as *const c_void, &mut info, size_of_val(&info)) } == 0 {
            return None;
        }
        let state = match info.State {
            m::MEM_FREE => State::Free,
            m::MEM_RESERVE => State::Reserved,
            _ => State::Committed,
        };
        Some(Region {
            base: info.BaseAddress as usize,
            size: info.RegionSize,
            allocation_base: info.AllocationBase as usize,
            state,
            protect: Protect(info.Protect),
        })
    }
    pub unsafe fn flush_code(at: usize, size: usize) {
        // SAFETY: only tells the processor code there changed.
        unsafe { FlushInstructionCache(GetCurrentProcess(), at as *const c_void, size) };
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{GRANULE, Protect, Region, State};
    use crate::mach::*;
    use std::ffi::c_void;

    /// ARM64: never executable. Written pages would be refused as such, and
    /// the title's x86-64 code is only read, by its translator.
    fn vm(p: Protect) -> vm_prot_t {
        let p = p.0 as vm_prot_t;
        if cfg!(target_arch = "aarch64") { p & !VM_PROT_EXECUTE } else { p }
    }
    /// ARM64: memory below 4 GiB is held by an entry of ours with this tag ([`super::hold_low`]) and given out only by
    /// [`reserve`]. Free, the system would put memory of its own there, and Swift takes no pointer below 4 GiB for one.
    #[cfg(target_arch = "aarch64")]
    mod low {
        use super::*;
        use std::sync::{Mutex, MutexGuard};

        const TAG: u32 = 250; // One of those for applications.
        static LOCK: Mutex<()> = Mutex::new(());

        pub fn lock() -> MutexGuard<'static, ()> {
            LOCK.lock().unwrap_or_else(|e| e.into_inner())
        }
        pub fn is(at: usize, size: usize) -> bool {
            at >= GRANULE && at.checked_add(size).is_some_and(|end| end <= 1 << 32)
        }
        /// Puts fresh pages without access over `[at, at + size)`: held ones, or a reservation.
        pub unsafe fn put(at: usize, size: usize, held: bool) -> bool {
            let mut a = at as u64;
            let flags = VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE | if held { (TAG << 24) as i32 } else { 0 };
            let max = VM_PROT_READ | VM_PROT_WRITE | VM_PROT_EXECUTE;
            // SAFETY: the caller's range.
            unsafe { mach_vm_map(task(), &mut a, size as u64, 0, flags, 0, 0, 0, VM_PROT_NONE, max, 1) == 0 }
        }
        /// How far the held pages go on from `at`; `at` when it is not one of them.
        pub fn held_to(at: usize) -> usize {
            let mut end = at;
            while end < 1 << 32 {
                let (mut a, mut s, mut depth, mut count) = (end as u64, 0, 64, VM_REGION_SUBMAP_SHORT_INFO_COUNT_64);
                let mut info = vm_region_submap_short_info_64::default();
                // SAFETY: out pointers of the right sizes.
                let kr = unsafe { mach_vm_region_recurse(task(), &mut a, &mut s, &mut depth, &mut info, &mut count) };
                if kr != 0 || a > end as u64 || info.user_tag != TAG {
                    break;
                }
                end = (a + s) as usize;
            }
            end
        }
    }
    #[cfg(target_arch = "aarch64")]
    pub unsafe fn hold_low() -> bool {
        let _lock = low::lock();
        // SAFETY: the caller has nothing there; the loader's `__PAGEZERO` cannot be mapped over, only given back.
        unsafe {
            mach_vm_deallocate(task(), GRANULE as u64, (1 << 32) - GRANULE as u64) == 0
                && low::put(GRANULE, (1 << 32) - GRANULE, true)
        }
    }
    pub unsafe fn reserve(at: usize, size: usize) -> *mut u8 {
        #[cfg(target_arch = "aarch64")]
        if low::is(at, size) {
            let _lock = low::lock();
            // SAFETY: pages nobody has.
            let taken = low::held_to(at) >= at + size && unsafe { low::put(at, size, false) };
            return if taken { at as *mut u8 } else { std::ptr::null_mut() };
        }
        let mut a = at as u64;
        // SAFETY: fresh address space, at a free address or anywhere.
        unsafe {
            if at == 0 {
                // Anywhere: on a 64 KiB boundary, as Windows places
                // allocations (its granularity). Code rounds to that, and the
                // Metal bridge shares 16 KiB pages around what it wraps.
                let max = VM_PROT_READ | VM_PROT_WRITE | VM_PROT_EXECUTE;
                let rw = VM_PROT_READ | VM_PROT_WRITE;
                if mach_vm_map(task(), &mut a, size as u64, (GRANULE - 1) as u64, VM_FLAGS_ANYWHERE, 0, 0, 0, rw, max, 1) != 0 {
                    return std::ptr::null_mut();
                }
            } else if mach_vm_allocate(task(), &mut a, size as u64, VM_FLAGS_FIXED) != 0 {
                return std::ptr::null_mut();
            }
            mach_vm_protect(task(), a, size as u64, 0, VM_PROT_NONE);
        }
        a as *mut u8
    }
    pub unsafe fn commit(at: usize, size: usize, p: Protect) -> bool {
        // SAFETY: the caller's range, inside a reservation of its own.
        unsafe { mach_vm_protect(task(), at as u64, size as u64, 0, vm(p)) == 0 }
    }
    pub unsafe fn allocate(at: usize, size: usize, p: Protect) -> *mut u8 {
        // SAFETY: as `reserve` and `commit`.
        unsafe {
            let a = reserve(at, size);
            if !a.is_null() && !commit(a as usize, size, p) {
                release(a as usize, size);
                return std::ptr::null_mut();
            }
            a
        }
    }
    /// The first of Rosetta's own regions (its translations and their
    /// tables) in `[at, at + size)`: start and size. They lie among the
    /// process's, right behind a buffer of ours too. One of them made
    /// read-only stops the thread that writes there next while it holds
    /// Rosetta's translation lock, and with it every other thread.
    fn rosettas(at: usize, size: usize) -> Option<(usize, usize)> {
        let end = at.saturating_add(size) as u64;
        let mut a = at as u64;
        while a < end {
            let (mut s, mut depth, mut count) = (0, 64, VM_REGION_SUBMAP_SHORT_INFO_COUNT_64);
            let mut info = vm_region_submap_short_info_64::default();
            // SAFETY: out pointers of the right sizes.
            if unsafe { mach_vm_region_recurse(task(), &mut a, &mut s, &mut depth, &mut info, &mut count) } != 0 || a >= end {
                return None;
            }
            let tag = info.user_tag;
            if VM_MEMORY_ROSETTA.contains(&tag) {
                return Some((a as usize, s as usize));
            }
            a += s;
        }
        None
    }
    /// The protection of `[at, at + size)` if it is one region, and neither Rosetta's nor held: one question where
    /// [`protect`] otherwise has three (28 Dec, 16,384 regions: 1.8 us a call, not 3.1).
    fn simple(at: usize, size: usize) -> Option<Protect> {
        let (mut a, mut s, mut depth, mut count) = (at as u64, 0, 64, VM_REGION_SUBMAP_SHORT_INFO_COUNT_64);
        let mut info = vm_region_submap_short_info_64::default();
        // SAFETY: out pointers of the right sizes.
        let kr = unsafe { mach_vm_region_recurse(task(), &mut a, &mut s, &mut depth, &mut info, &mut count) };
        let whole = kr == 0 && a <= at as u64 && a + s >= (at + size) as u64;
        (whole && at >= 1 << 32 && !VM_MEMORY_ROSETTA.contains(&info.user_tag)).then_some(Protect(info.protection as u32 & 7))
    }
    pub unsafe fn protect(at: usize, size: usize, p: Protect) -> Option<Protect> {
        if let Some(old) = simple(at, size) {
            // SAFETY: the caller's committed range.
            return (unsafe { mach_vm_protect(task(), at as u64, size as u64, 0, vm(p)) } == 0).then_some(old);
        }
        // Refused, as Windows refuses a range that is not the process's.
        if let Some((theirs, _)) = rosettas(at, size) {
            use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
            static REFUSED: AtomicU32 = AtomicU32::new(0);
            let n = REFUSED.fetch_add(1, Relaxed) + 1;
            if n <= 4 || n.is_power_of_two() {
                eprintln!("silica-os: protection {} of {at:#x}+{size:#x} refused, Rosetta's own memory is at {theirs:#x} ({n} so far)", p.0);
            }
            return None;
        }
        let old = query(at).map_or(Protect::NONE, |r| r.protect);
        // SAFETY: the caller's committed range.
        (unsafe { mach_vm_protect(task(), at as u64, size as u64, 0, vm(p)) } == 0).then_some(old)
    }
    pub unsafe fn decommit(at: usize, size: usize) -> bool {
        // Fresh zero pages over the range, no access, as Windows promises.
        // SAFETY: the caller's range; its contents go.
        unsafe {
            mmap(at as *mut c_void, size, PROT_NONE, MAP_PRIVATE | MAP_ANON | MAP_FIXED, -1, 0) != MAP_FAILED
        }
    }
    pub unsafe fn release(at: usize, size: usize) -> bool {
        #[cfg(target_arch = "aarch64")]
        if low::is(at, size) {
            let _lock = low::lock();
            // SAFETY: the caller's whole reservation.
            return unsafe { low::put(at, size, true) };
        }
        // SAFETY: the caller's whole reservation.
        unsafe { mach_vm_deallocate(task(), at as u64, size as u64) == 0 }
    }
    pub fn query(at: usize) -> Option<Region> {
        let (mut a, mut s) = (at as u64, 0u64);
        let mut info = vm_region_basic_info_64::default();
        let mut count = VM_REGION_BASIC_INFO_COUNT_64;
        let mut object = 0;
        // SAFETY: out pointers of the right sizes.
        let kr = unsafe {
            mach_vm_region(task(), &mut a, &mut s, VM_REGION_BASIC_INFO_64, &mut info, &mut count, &mut object)
        };
        if kr != 0 || a > at as u64 {
            // Free up to the next region (or the end of the address space).
            let end = if kr == 0 { a } else { 0x7fff_ffff_f000 };
            return Some(Region {
                base: at & !(super::PAGE - 1),
                size: (end as usize).saturating_sub(at & !(super::PAGE - 1)),
                allocation_base: 0,
                state: State::Free,
                protect: Protect::NONE,
            });
        }
        #[cfg(target_arch = "aarch64")]
        if at < 1 << 32 {
            let base = at & !(super::PAGE - 1);
            let end = low::held_to(base);
            if end > base {
                return Some(Region { base, size: end - base, allocation_base: 0, state: State::Free, protect: Protect::NONE });
            }
        }
        let protect = Protect(info.protection as u32 & 7);
        // Rosetta's own memory is nobody's here, as under Wine.
        if protect != Protect::NONE
            && let Some((base, size)) = rosettas(at, 1)
        {
            return Some(Region { base, size, allocation_base: 0, state: State::Free, protect: Protect::NONE });
        }
        Some(Region {
            base: a as usize,
            size: s as usize,
            allocation_base: a as usize,
            state: if protect == Protect::NONE { State::Reserved } else { State::Committed },
            protect,
        })
    }
    pub unsafe fn flush_code(at: usize, size: usize) {
        // The title's code has a translator of its own, which is told.
        #[cfg(target_arch = "aarch64")]
        if let Some(changed) = super::CODE_CHANGED.get() {
            changed(at, size);
        }
        // Rosetta watches translated code for writes; this is for native code.
        // SAFETY: only invalidates the instruction cache over the range.
        #[cfg(not(target_arch = "aarch64"))]
        unsafe {
            sys_icache_invalidate(at as *mut c_void, size)
        };
    }
}

/// Gives this ARM64 process 4 KiB pages, as the title's code and its page protections need: starts the program again in
/// its own place, with the same arguments. Returns when it has them, or with why it cannot have them.
///
/// macOS gives them only to a program with the cross-architecture entitlement, so to the signed loader; it kills any
/// other at this start ("does not satisfy requirements for 4k page size" in the kernel's log).
///
/// # Safety
/// No other thread runs; `argv` is `main`'s.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub unsafe fn small_pages(argv: *const *const std::ffi::c_char) -> Result<(), String> {
    use crate::mach::*;
    const SET_EXEC: i16 = 0x40;
    const TRIED: &str = "SILICA_SMALL_PAGES_TRIED";
    // SAFETY: plain calls of the system with memory of ours; the caller's arguments.
    unsafe {
        if getpagesize() as usize == PAGE {
            std::env::remove_var(TRIED); // Not for the programs this one starts.
            return Ok(());
        }
        if std::env::var_os(TRIED).is_some() {
            return Err("macOS did not give this process 4 KiB pages".into());
        }
        std::env::set_var(TRIED, "1");
        let (mut path, mut size) = ([0; 4096], 4096);
        let mut attributes = std::ptr::null_mut();
        if _NSGetExecutablePath(path.as_mut_ptr(), &mut size) != 0
            || posix_spawnattr_init(&mut attributes) != 0
            || posix_spawnattr_setflags(&mut attributes, SET_EXEC) != 0
            || posix_spawnattr_set_4k_page_size_np(&mut attributes) != 0
        {
            return Err("4 KiB pages cannot be asked for".into());
        }
        let e = posix_spawn(std::ptr::null_mut(), path.as_ptr(), std::ptr::null(), &attributes, argv, *_NSGetEnviron());
        Err(format!("the start with 4 KiB pages failed: {}", std::io::Error::from_raw_os_error(e)))
    }
}

/// Takes the first 4 GiB of the address space from the signed loader's `__PAGEZERO`: the title wants memory there
/// (32-bit addresses). From then on it is free to [`reserve`] and [`query`] and to nobody else. All but the lowest
/// 64 KiB, as Windows; macOS lets only a program with the cross-architecture entitlement do this.
///
/// # Safety
/// The program has nothing below 4 GiB: before its first use of such memory.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub unsafe fn hold_low() -> bool {
    // SAFETY: the caller keeps this function's contract.
    unsafe { imp::hold_low() }
}

/// Reserves `size` bytes at `at` (0: anywhere). Null if refused.
///
/// # Safety
/// Takes address space; `at` must be free or the call fails.
pub unsafe fn reserve(at: usize, size: usize) -> *mut u8 {
    // SAFETY: the caller keeps this function's contract, which is the platform call's.
    unsafe { imp::reserve(at, size) }
}

/// Commits `[at, at + size)` of a reservation with protection `p`.
///
/// # Safety
/// The range is the caller's.
pub unsafe fn commit(at: usize, size: usize, p: Protect) -> bool {
    // SAFETY: the caller keeps this function's contract, which is the platform call's.
    unsafe { imp::commit(at, size, p) }
}

/// Reserves and commits `size` bytes at `at` (0: anywhere). Null if refused.
///
/// # Safety
/// As [`reserve`].
pub unsafe fn allocate(at: usize, size: usize, p: Protect) -> *mut u8 {
    // SAFETY: the caller keeps this function's contract, which is the platform call's.
    unsafe { imp::allocate(at, size, p) }
}

/// Changes the protection of `[at, at + size)`; the old one (of its first page) if it worked.
///
/// # Safety
/// The range is the caller's and committed; code running in it must cope.
pub unsafe fn protect(at: usize, size: usize, p: Protect) -> Option<Protect> {
    // SAFETY: the caller keeps this function's contract, which is the platform call's.
    unsafe { imp::protect(at, size, p) }
}

/// Decommits `[at, at + size)`: its pages go; committing again gives zeros.
///
/// # Safety
/// Nothing may use the range's contents any more.
pub unsafe fn decommit(at: usize, size: usize) -> bool {
    // SAFETY: the caller keeps this function's contract, which is the platform call's.
    unsafe { imp::decommit(at, size) }
}

/// Releases a whole reservation made by [`reserve`] or [`allocate`].
///
/// # Safety
/// Nothing may use the reservation any more.
pub unsafe fn release(at: usize, size: usize) -> bool {
    // SAFETY: the caller keeps this function's contract, which is the platform call's.
    unsafe { imp::release(at, size) }
}

/// What is at `at`.
pub fn query(at: usize) -> Option<Region> {
    imp::query(at)
}

/// mac, ARM64: what is told of each change of the title's code (`at`, `size`; 0, 0: anywhere), as nothing here sees its
/// translations. The launcher sets it.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub static CODE_CHANGED: std::sync::OnceLock<fn(usize, usize)> = std::sync::OnceLock::new();

/// Makes code written to `[at, at + size)` run.
///
/// # Safety
/// The range is mapped.
pub unsafe fn flush_code(at: usize, size: usize) {
    // SAFETY: the caller keeps this function's contract, which is the platform call's.
    unsafe { imp::flush_code(at, size) }
}

/// Writes `bytes` over code at `at`: writable for the moment of the write,
/// the old protection back after, and the code made to run. False if the
/// pages could not be made writable.
///
/// # Safety
/// `at` is code nothing runs while it changes, or a change that is atomic
/// for the code that may run it.
pub unsafe fn write_code(at: *mut u8, bytes: &[u8]) -> bool {
    // SAFETY: the caller's code range, writable only for the copy.
    unsafe {
        let Some(old) = protect(at as usize, bytes.len(), Protect::READ_WRITE_EXECUTE) else {
            return false;
        };
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
        protect(at as usize, bytes.len(), old);
        flush_code(at as usize, bytes.len());
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_commit_protect_decommit_release() {
        let _serial = crate::test_lock();
        unsafe {
            let a = reserve(0, 4 * GRANULE);
            assert!(!a.is_null());
            assert_eq!(query(a as usize).unwrap().state, State::Reserved);
            assert!(commit(a as usize, GRANULE, Protect::READ_WRITE));
            *a = 7;
            assert_eq!(query(a as usize).unwrap().state, State::Committed);
            assert_eq!(protect(a as usize, GRANULE, Protect::READ), Some(Protect::READ_WRITE));
            assert!(!query(a as usize).unwrap().protect.writable());
            assert!(protect(a as usize, GRANULE, Protect::READ_WRITE).is_some());
            assert!(decommit(a as usize, GRANULE));
            assert!(commit(a as usize, GRANULE, Protect::READ_WRITE));
            assert_eq!(*a, 0, "a recommit gives zeros");
            assert!(release(a as usize, 4 * GRANULE));
            // Free now (unless a test running beside this one took the address again).
            assert!(query(a as usize).is_some_and(|r| r.state == State::Free || r.base != a as usize || r.protect != Protect::READ_WRITE));
        }
    }

    /// A block of ours with memory of Rosetta's behind it, as a guard one
    /// block too long meets it.
    #[cfg(target_os = "macos")]
    #[test]
    fn rosettas_memory_is_not_protected() {
        use crate::mach::*;
        let _serial = crate::test_lock();
        unsafe {
            let a = allocate(0, 2 * GRANULE, Protect::READ_WRITE) as usize;
            let mut theirs = (a + GRANULE) as u64;
            assert_eq!(mach_vm_deallocate(mach_task_self_, theirs, GRANULE as u64), 0);
            let tagged = VM_FLAGS_FIXED | (*VM_MEMORY_ROSETTA.start() << 24) as i32;
            assert_eq!(mach_vm_allocate(mach_task_self_, &mut theirs, GRANULE as u64, tagged), 0);
            assert_eq!(query(theirs as usize).unwrap().state, State::Free);
            assert_eq!(protect(theirs as usize, GRANULE, Protect::READ), None);
            assert_eq!(protect(a, 2 * GRANULE, Protect::READ), None, "nor with ours before it");
            *(theirs as *mut u8) = 1;
            *(a as *mut u8) = 1;
            assert_eq!(protect(a, GRANULE, Protect::READ), Some(Protect::READ_WRITE), "ours still is");
            assert!(release(a, 2 * GRANULE));
        }
    }

    // x86_64 only: native arm64 refuses writable code outside MAP_JIT.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn written_code_runs() {
        let _serial = crate::test_lock();
        unsafe {
            let a = allocate(0, GRANULE, Protect::READ_EXECUTE);
            assert!(!a.is_null());
            // mov eax, 41; ret -- then patched to 42
            assert!(write_code(a, &[0xb8, 41, 0, 0, 0, 0xc3]));
            let f: extern "C" fn() -> u32 = std::mem::transmute(a);
            assert_eq!(f(), 41);
            assert!(write_code(a.add(1), &[42]));
            assert_eq!(f(), 42);
            assert!(release(a as usize, GRANULE));
        }
    }
}
