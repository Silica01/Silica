//! The Win32 memory calls existing code makes, by their Windows names and
//! signatures: on Windows the `windows_sys` items themselves, on macOS the
//! same calls over [`crate::mem`]. Code moves here by changing its `use`
//! lines only; new code calls [`crate::mem`] directly.

#![allow(non_snake_case, non_camel_case_types, non_upper_case_globals)]

#[cfg(windows)]
pub use windows_sys::Win32::Foundation::HANDLE;
#[cfg(windows)]
pub use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
#[cfg(windows)]
pub use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_DECOMMIT, MEM_FREE, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE,
    PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOACCESS, PAGE_PROTECTION_FLAGS, PAGE_READONLY,
    PAGE_READWRITE, VIRTUAL_ALLOCATION_TYPE, VirtualAlloc, VirtualFree, VirtualProtect, VirtualQuery,
};
#[cfg(windows)]
pub use windows_sys::Win32::System::Threading::GetCurrentProcess;
// What silica-hle's XMem uses beyond the basic calls: sections and views,
// placeholders, address requirements, memory statistics.
#[cfg(windows)]
pub use windows_sys::Win32::Foundation::{CloseHandle, ERROR_COMMITMENT_LIMIT, GetLastError, INVALID_HANDLE_VALUE, SetLastError};
#[cfg(windows)]
pub use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
#[cfg(windows)]
pub use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
#[cfg(windows)]
pub use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, GetWriteWatch, MEM_ADDRESS_REQUIREMENTS, MEM_EXTENDED_PARAMETER,
    MEM_PRESERVE_PLACEHOLDER, MEM_REPLACE_PLACEHOLDER, MEM_RESERVE_PLACEHOLDER, MEMORY_MAPPED_VIEW_ADDRESS,
    MapViewOfFile, MapViewOfFile3, MemExtendedParameterAddressRequirements, SEC_COMMIT, SEC_RESERVE, UnmapViewOfFile,
    UnmapViewOfFile2, VirtualAlloc2, VirtualQueryEx,
};
#[cfg(windows)]
pub use windows_sys::Win32::System::ProcessStatus::{
    K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION, PROCESS_MEMORY_COUNTERS,
};
#[cfg(windows)]
pub use windows_sys::core::BOOL;

#[cfg(not(windows))]
pub use imp::*;

#[cfg(not(windows))]
mod imp {
    use crate::mem::{self, Protect, State};
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::sync::Mutex;

    pub type HANDLE = *mut c_void;
    pub type PAGE_PROTECTION_FLAGS = u32;
    pub type VIRTUAL_ALLOCATION_TYPE = u32;
    pub type BOOL = i32;

    pub const MEM_COMMIT: u32 = 0x1000;
    pub const MEM_RESERVE: u32 = 0x2000;
    pub const MEM_DECOMMIT: u32 = 0x4000;
    pub const MEM_RELEASE: u32 = 0x8000;
    pub const MEM_FREE: u32 = 0x1_0000;
    pub const PAGE_NOACCESS: u32 = 0x01;
    pub const PAGE_READONLY: u32 = 0x02;
    pub const PAGE_READWRITE: u32 = 0x04;
    pub const PAGE_EXECUTE: u32 = 0x10;
    pub const PAGE_EXECUTE_READ: u32 = 0x20;
    pub const PAGE_EXECUTE_READWRITE: u32 = 0x40;
    pub const PAGE_GUARD: u32 = 0x100;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct MEMORY_BASIC_INFORMATION {
        pub BaseAddress: *mut c_void,
        pub AllocationBase: *mut c_void,
        pub AllocationProtect: u32,
        pub PartitionId: u16,
        pub RegionSize: usize,
        pub State: u32,
        pub Protect: u32,
        pub Type: u32,
    }

    /// Reservations by base, with their sizes: Windows releases by base alone.
    static RESERVATIONS: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

    fn to_os(page: u32) -> Protect {
        match page & 0xff {
            PAGE_READONLY => Protect::READ,
            PAGE_READWRITE | 0x08 => Protect::READ_WRITE,
            PAGE_EXECUTE | PAGE_EXECUTE_READ => Protect::READ_EXECUTE,
            PAGE_EXECUTE_READWRITE | 0x80 => Protect::READ_WRITE_EXECUTE,
            _ => Protect::NONE,
        }
    }
    fn to_page(p: Protect) -> u32 {
        match p {
            Protect::READ => PAGE_READONLY,
            Protect::READ_WRITE => PAGE_READWRITE,
            Protect::READ_EXECUTE => PAGE_EXECUTE_READ,
            Protect::READ_WRITE_EXECUTE => PAGE_EXECUTE_READWRITE,
            _ => PAGE_NOACCESS,
        }
    }

    /// # Safety
    /// As Windows' `VirtualAlloc`.
    pub unsafe fn VirtualAlloc(at: *const c_void, size: usize, kind: u32, protect: u32) -> *mut c_void {
        let size = size.next_multiple_of(mem::PAGE);
        // SAFETY: as the caller's `VirtualAlloc`.
        unsafe {
            if kind & MEM_RESERVE != 0 {
                let at = (at as usize) & !(mem::GRANULE - 1);
                let a = if kind & MEM_COMMIT != 0 {
                    mem::allocate(at, size, to_os(protect))
                } else {
                    mem::reserve(at, size)
                };
                if !a.is_null() {
                    RESERVATIONS.lock().unwrap_or_else(|e| e.into_inner()).insert(a as usize, size);
                }
                a.cast()
            } else if kind & MEM_COMMIT != 0 {
                let base = (at as usize) & !(mem::PAGE - 1);
                if mem::commit(base, size, to_os(protect)) { base as *mut c_void } else { std::ptr::null_mut() }
            } else {
                std::ptr::null_mut()
            }
        }
    }

    /// # Safety
    /// As Windows' `VirtualProtect`.
    pub unsafe fn VirtualProtect(at: *const c_void, size: usize, protect: u32, old: *mut u32) -> BOOL {
        let base = (at as usize) & !(mem::PAGE - 1);
        let len = (at as usize + size).next_multiple_of(mem::PAGE) - base;
        // SAFETY: as the caller's `VirtualProtect`.
        match unsafe { mem::protect(base, len, to_os(protect)) } {
            Some(was) => {
                if !old.is_null() {
                    // SAFETY: the caller's out pointer.
                    unsafe { *old = to_page(was) };
                }
                1
            }
            None => 0,
        }
    }

    /// # Safety
    /// As Windows' `VirtualFree`.
    pub unsafe fn VirtualFree(at: *mut c_void, size: usize, kind: u32) -> BOOL {
        // Splitting a placeholder: the range becomes a reservation of its own.
        if kind & MEM_RELEASE != 0 && kind & MEM_PRESERVE_PLACEHOLDER != 0 {
            return BOOL::from(split(at as usize, size));
        }
        // SAFETY: as the caller's `VirtualFree`.
        unsafe {
            if kind & MEM_RELEASE != 0 {
                let Some(size) = RESERVATIONS.lock().unwrap_or_else(|e| e.into_inner()).remove(&(at as usize))
                else {
                    return 0;
                };
                BOOL::from(mem::release(at as usize, size))
            } else if kind & MEM_DECOMMIT != 0 {
                BOOL::from(mem::decommit(at as usize, size.next_multiple_of(mem::PAGE)))
            } else {
                0
            }
        }
    }

    /// # Safety
    /// As Windows' `VirtualQuery`.
    pub unsafe fn VirtualQuery(at: *const c_void, out: *mut MEMORY_BASIC_INFORMATION, len: usize) -> usize {
        if len < size_of::<MEMORY_BASIC_INFORMATION>() {
            return 0;
        }
        let Some(r) = mem::query(at as usize) else { return 0 };
        let allocation = RESERVATIONS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .range(..=at as usize)
            .next_back()
            .filter(|&(&b, &s)| (at as usize) < b + s)
            .map_or(r.allocation_base, |(&b, _)| b);
        let info = MEMORY_BASIC_INFORMATION {
            BaseAddress: r.base as *mut c_void,
            AllocationBase: allocation as *mut c_void,
            AllocationProtect: PAGE_NOACCESS,
            PartitionId: 0,
            RegionSize: r.size,
            State: match r.state {
                State::Free => MEM_FREE,
                State::Reserved => MEM_RESERVE,
                State::Committed => MEM_COMMIT,
            },
            Protect: if r.state == State::Committed { to_page(r.protect) } else { 0 },
            Type: 0x2_0000,
        };
        // SAFETY: the caller's out pointer, of the size checked above.
        unsafe { out.write(info) };
        size_of::<MEMORY_BASIC_INFORMATION>()
    }

    /// # Safety
    /// As Windows' `FlushInstructionCache`.
    pub unsafe fn FlushInstructionCache(_process: HANDLE, at: *const c_void, size: usize) -> BOOL {
        if (!at.is_null() && size != 0) || cfg!(target_arch = "aarch64") {
            // SAFETY: the caller's mapped code, or (ARM64, 0 and 0) all there is.
            unsafe { mem::flush_code(at as usize, size) };
        }
        1
    }

    /// The process itself, as Windows' pseudo handle.
    pub fn GetCurrentProcess() -> HANDLE {
        -1isize as HANDLE
    }

    // ---- what XMem needs beyond the basic calls ----
    use crate::mach;

    pub type WIN32_ERROR = u32;
    pub const ERROR_COMMITMENT_LIMIT: WIN32_ERROR = 1455;
    pub const INVALID_HANDLE_VALUE: HANDLE = -1isize as HANDLE;
    pub const MEM_PRESERVE_PLACEHOLDER: u32 = 0x2;
    pub const MEM_REPLACE_PLACEHOLDER: u32 = 0x4000;
    pub const MEM_RESERVE_PLACEHOLDER: u32 = 0x4_0000;
    pub const SEC_COMMIT: u32 = 0x800_0000;
    pub const SEC_RESERVE: u32 = 0x400_0000;
    pub const FILE_MAP_WRITE: u32 = 2;
    pub const MemExtendedParameterAddressRequirements: i32 = 1;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct MEM_ADDRESS_REQUIREMENTS {
        pub LowestStartingAddress: *mut c_void,
        pub HighestEndingAddress: *mut c_void,
        pub Alignment: usize,
    }
    impl Default for MEM_ADDRESS_REQUIREMENTS {
        fn default() -> Self {
            Self { LowestStartingAddress: std::ptr::null_mut(), HighestEndingAddress: std::ptr::null_mut(), Alignment: 0 }
        }
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct MEM_EXTENDED_PARAMETER_0 {
        pub _bitfield: u64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub union MEM_EXTENDED_PARAMETER_1 {
        pub ULong64: u64,
        pub Pointer: *mut c_void,
        pub Size: usize,
        pub Handle: HANDLE,
        pub ULong: u32,
    }
    impl Default for MEM_EXTENDED_PARAMETER_1 {
        fn default() -> Self {
            Self { ULong64: 0 }
        }
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct MEM_EXTENDED_PARAMETER {
        pub Anonymous1: MEM_EXTENDED_PARAMETER_0,
        pub Anonymous2: MEM_EXTENDED_PARAMETER_1,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct MEMORY_MAPPED_VIEW_ADDRESS {
        pub Value: *mut c_void,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct PERFORMANCE_INFORMATION {
        pub cb: u32,
        pub CommitTotal: usize,
        pub CommitLimit: usize,
        pub CommitPeak: usize,
        pub PhysicalTotal: usize,
        pub PhysicalAvailable: usize,
        pub SystemCache: usize,
        pub KernelTotal: usize,
        pub KernelPaged: usize,
        pub KernelNonpaged: usize,
        pub PageSize: usize,
        pub HandleCount: u32,
        pub ProcessCount: u32,
        pub ThreadCount: u32,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct PROCESS_MEMORY_COUNTERS {
        pub cb: u32,
        pub PageFaultCount: u32,
        pub PeakWorkingSetSize: usize,
        pub WorkingSetSize: usize,
        pub QuotaPeakPagedPoolUsage: usize,
        pub QuotaPagedPoolUsage: usize,
        pub QuotaPeakNonPagedPoolUsage: usize,
        pub QuotaNonPagedPoolUsage: usize,
        pub PagefileUsage: usize,
        pub PeakPagefileUsage: usize,
    }

    thread_local! {
        static LAST_ERROR: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    pub fn GetLastError() -> WIN32_ERROR {
        LAST_ERROR.with(|e| e.get())
    }
    pub fn SetLastError(e: WIN32_ERROR) {
        LAST_ERROR.with(|v| v.set(e));
    }

    /// Splits the reservation around `[at, at + size)`, which becomes one of its own.
    fn split(at: usize, size: usize) -> bool {
        let mut r = RESERVATIONS.lock().unwrap_or_else(|e| e.into_inner());
        let Some((&base, &len)) = r.range(..=at).next_back() else { return false };
        if at + size > base + len {
            return false;
        }
        if base == at && len == size {
            return true;
        }
        r.remove(&base);
        if at > base {
            r.insert(base, at - base);
        }
        r.insert(at, size);
        if at + size < base + len {
            r.insert(at + size, base + len - at - size);
        }
        true
    }
    fn note(at: usize, size: usize) {
        RESERVATIONS.lock().unwrap_or_else(|e| e.into_inner()).insert(at, size);
    }

    /// The first free, aligned run of `size` bytes in `[lowest, highest]`.
    fn free_run(lowest: usize, highest: usize, size: usize, align: usize) -> Option<usize> {
        let align = align.max(mem::GRANULE);
        let mut at = lowest.max(mem::GRANULE).next_multiple_of(align);
        while at.checked_add(size)? <= highest.saturating_add(1) {
            let region = mem::query(at)?;
            if region.state == State::Free {
                let end = region.base + region.size;
                if end >= at + size {
                    return Some(at);
                }
                at = end.next_multiple_of(align);
            } else {
                at = (region.base + region.size).next_multiple_of(align);
            }
        }
        None
    }

    /// # Safety
    /// As Windows' `VirtualAlloc2`.
    pub unsafe fn VirtualAlloc2(
        _process: HANDLE,
        at: *const c_void,
        size: usize,
        kind: u32,
        protect: u32,
        params: *mut MEM_EXTENDED_PARAMETER,
        count: u32,
    ) -> *mut c_void {
        let size = size.next_multiple_of(mem::PAGE);
        let mut requirements = MEM_ADDRESS_REQUIREMENTS::default();
        for i in 0..count as usize {
            // SAFETY: the caller's `count` parameters.
            let p = unsafe { *params.add(i) };
            if (p.Anonymous1._bitfield & 0xff) as i32 == MemExtendedParameterAddressRequirements {
                // SAFETY: an address-requirements parameter points at one.
                requirements = unsafe { *(p.Anonymous2.Pointer as *const MEM_ADDRESS_REQUIREMENTS) };
            }
        }
        if !at.is_null() || kind & MEM_RESERVE == 0 {
            // At a given address, or a commit in what is reserved: the plain call.
            let kind = kind & !(MEM_RESERVE_PLACEHOLDER | MEM_REPLACE_PLACEHOLDER);
            let kind = if kind & (MEM_RESERVE | MEM_COMMIT) == 0 { MEM_COMMIT } else { kind };
            // SAFETY: as VirtualAlloc.
            return unsafe { VirtualAlloc(at, size, kind, protect) };
        }
        let lowest = requirements.LowestStartingAddress as usize;
        let highest = match requirements.HighestEndingAddress as usize {
            0 => 0x7fff_ffff_ffff,
            h => h,
        };
        // The first free run the kernel takes: a run it reports free can still be refused (the
        // area dyld and Rosetta keep around the executable).
        let align = requirements.Alignment.max(mem::GRANULE);
        let mut from = lowest;
        let mut step = align;
        let mut p = std::ptr::null_mut();
        for _ in 0..4096 {
            let Some(place) = free_run(from, highest, size, align) else { break };
            p = if kind & MEM_RESERVE_PLACEHOLDER != 0 || kind & MEM_COMMIT == 0 {
                // SAFETY: free address space, just found.
                unsafe { mem::reserve(place, size) }
            } else {
                // SAFETY: as above.
                unsafe { mem::allocate(place, size, to_os(protect)) }
            };
            if !p.is_null() {
                break;
            }
            // A refused run is often one large area the kernel does not report (a 4 GiB
            // __PAGEZERO): step past it in growing strides.
            from = place + step;
            step = (step * 2).min(1 << 32);
        }
        if p.is_null() {
            SetLastError(8); // ERROR_NOT_ENOUGH_MEMORY
            return std::ptr::null_mut();
        }
        note(p as usize, size);
        p.cast()
    }

    /// A section: anonymous memory of ours, shared through a Mach memory entry.
    struct Section {
        entry: mach::mach_port_t,
        backing: usize,
        size: usize,
    }
    static SECTIONS: Mutex<BTreeMap<usize, Section>> = Mutex::new(BTreeMap::new());
    static VIEWS: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

    /// A section over a file: its descriptor (a `File`'s handle is its
    /// descriptor here), mapped with `mmap`.
    struct FileSection {
        fd: i32,
        size: usize,
        write: bool,
    }
    static FILE_SECTIONS: Mutex<BTreeMap<usize, FileSection>> = Mutex::new(BTreeMap::new());
    /// File views, unmapped with `munmap`.
    static FILE_VIEWS: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

    fn file_section(file: HANDLE, protect: u32, high: u32, low: u32) -> HANDLE {
        // SAFETY: the caller's open descriptor, duplicated so the section outlives the file.
        let fd = unsafe { mach::dup(file as isize as i32) };
        if fd < 0 {
            SetLastError(6); // ERROR_INVALID_HANDLE
            return std::ptr::null_mut();
        }
        let mut size = ((high as usize) << 32) | low as usize;
        if size == 0 {
            // SAFETY: a plain query of our descriptor's length.
            size = unsafe { mach::lseek(fd, 0, 2) }.max(0) as usize;
        }
        let write = protect & (PAGE_READWRITE | PAGE_EXECUTE_READWRITE) != 0;
        let handle = Box::into_raw(Box::new(0u8)) as usize;
        FILE_SECTIONS.lock().unwrap_or_else(|e| e.into_inner()).insert(handle, FileSection { fd, size, write });
        handle as HANDLE
    }

    fn map_file_view(handle: HANDLE, at: usize, offset: u64, size: usize) -> Option<usize> {
        let s = FILE_SECTIONS.lock().unwrap_or_else(|e| e.into_inner());
        let section = s.get(&(handle as usize))?;
        let size = if size == 0 { section.size.saturating_sub(offset as usize) } else { size };
        let prot = mach::PROT_READ | if section.write { mach::PROT_WRITE } else { 0 };
        let flags = mach::MAP_SHARED | if at == 0 { 0 } else { mach::MAP_FIXED };
        // SAFETY: maps the file over a placeholder of ours, or anywhere.
        let p = unsafe { mach::mmap(at as *mut c_void, size, prot, flags, section.fd, offset as i64) };
        if p == mach::MAP_FAILED {
            return Some(0);
        }
        FILE_VIEWS.lock().unwrap_or_else(|e| e.into_inner()).insert(p as usize, size);
        Some(p as usize)
    }

    /// # Safety
    /// As Windows' `CreateFileMappingW`: pagefile-backed, or over a file
    /// whose handle is its descriptor.
    pub unsafe fn CreateFileMappingW(file: HANDLE, _sec: *const c_void, protect: u32, high: u32, low: u32, _name: *const u16) -> HANDLE {
        if file != INVALID_HANDLE_VALUE && !file.is_null() {
            return file_section(file, protect, high, low);
        }
        let size = (((high as usize) << 32) | low as usize).next_multiple_of(mem::PAGE);
        // SAFETY: fresh memory of ours, and an entry naming it.
        unsafe {
            let backing = mem::allocate(0, size, Protect::READ_WRITE) as usize;
            if backing == 0 {
                SetLastError(ERROR_COMMITMENT_LIMIT);
                return std::ptr::null_mut();
            }
            let mut len = size as u64;
            let mut entry = 0;
            let kr = mach::mach_make_memory_entry_64(
                mach::task(),
                &mut len,
                backing as u64,
                mach::VM_PROT_READ | mach::VM_PROT_WRITE | mach::MAP_MEM_VM_SHARE,
                &mut entry,
                0,
            );
            if kr != 0 {
                mem::release(backing, size);
                SetLastError(ERROR_COMMITMENT_LIMIT);
                return std::ptr::null_mut();
            }
            let handle = Box::into_raw(Box::new(0u8)) as usize;
            SECTIONS.lock().unwrap_or_else(|e| e.into_inner()).insert(handle, Section { entry, backing, size });
            handle as HANDLE
        }
    }

    fn map_view(handle: HANDLE, at: usize, offset: u64, size: usize) -> usize {
        if let Some(at) = map_file_view(handle, at, offset, size) {
            return at;
        }
        let s = SECTIONS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(section) = s.get(&(handle as usize)) else { return 0 };
        let size = if size == 0 { section.size - offset as usize } else { size };
        let mut a = at as u64;
        let flags = if at == 0 { mach::VM_FLAGS_ANYWHERE } else { mach::VM_FLAGS_FIXED | mach::VM_FLAGS_OVERWRITE };
        let rw = mach::VM_PROT_READ | mach::VM_PROT_WRITE;
        // SAFETY: maps the section's pages over a placeholder of ours, or anywhere.
        let kr = unsafe { mach::mach_vm_map(mach::task(), &mut a, size as u64, 0, flags, section.entry, offset, 0, rw, rw, 2) };
        if kr != 0 {
            return 0;
        }
        VIEWS.lock().unwrap_or_else(|e| e.into_inner()).insert(a as usize, size);
        a as usize
    }

    /// # Safety
    /// As Windows' `MapViewOfFile3`.
    pub unsafe fn MapViewOfFile3(
        handle: HANDLE,
        _process: HANDLE,
        at: *const c_void,
        offset: u64,
        size: usize,
        _kind: u32,
        _protect: u32,
        _params: *mut MEM_EXTENDED_PARAMETER,
        _count: u32,
    ) -> MEMORY_MAPPED_VIEW_ADDRESS {
        MEMORY_MAPPED_VIEW_ADDRESS { Value: map_view(handle, at as usize, offset, size) as *mut c_void }
    }

    /// # Safety
    /// As Windows' `MapViewOfFile`.
    pub unsafe fn MapViewOfFile(handle: HANDLE, _access: u32, high: u32, low: u32, size: usize) -> MEMORY_MAPPED_VIEW_ADDRESS {
        let offset = (u64::from(high) << 32) | u64::from(low);
        MEMORY_MAPPED_VIEW_ADDRESS { Value: map_view(handle, 0, offset, size) as *mut c_void }
    }

    /// # Safety
    /// As Windows' `UnmapViewOfFile2`: with MEM_PRESERVE_PLACEHOLDER the range becomes a placeholder again.
    pub unsafe fn UnmapViewOfFile2(_process: HANDLE, view: MEMORY_MAPPED_VIEW_ADDRESS, flags: u32) -> BOOL {
        let at = view.Value as usize;
        if let Some(size) = FILE_VIEWS.lock().unwrap_or_else(|e| e.into_inner()).remove(&at) {
            // SAFETY: the caller's file view, no longer used.
            return BOOL::from(unsafe { mach::munmap(at as *mut c_void, size) } == 0);
        }
        let Some(size) = VIEWS.lock().unwrap_or_else(|e| e.into_inner()).remove(&at) else { return 0 };
        // SAFETY: the caller's view, no longer used.
        unsafe {
            if flags & MEM_PRESERVE_PLACEHOLDER != 0 {
                let p = mach::mmap(at as *mut c_void, size, mach::PROT_NONE, mach::MAP_PRIVATE | mach::MAP_ANON | mach::MAP_FIXED, -1, 0);
                BOOL::from(p != mach::MAP_FAILED)
            } else {
                BOOL::from(mem::release(at, size))
            }
        }
    }

    /// # Safety
    /// As Windows' `UnmapViewOfFile`.
    pub unsafe fn UnmapViewOfFile(view: MEMORY_MAPPED_VIEW_ADDRESS) -> BOOL {
        // SAFETY: as above.
        unsafe { UnmapViewOfFile2(GetCurrentProcess(), view, 0) }
    }

    /// # Safety
    /// As Windows' `CloseHandle`, for the sections made here.
    pub unsafe fn CloseHandle(handle: HANDLE) -> BOOL {
        if let Some(f) = FILE_SECTIONS.lock().unwrap_or_else(|e| e.into_inner()).remove(&(handle as usize)) {
            // SAFETY: our duplicate descriptor and handle box; views keep their pages.
            unsafe {
                mach::close(f.fd);
                drop(Box::from_raw(handle as *mut u8));
            }
            return 1;
        }
        if let Some(close) = CLOSE_OTHER.get()
            && close(handle)
        {
            return 1;
        }
        let Some(s) = SECTIONS.lock().unwrap_or_else(|e| e.into_inner()).remove(&(handle as usize)) else {
            return 0;
        };
        // SAFETY: the section's own entry and memory; views keep their pages.
        unsafe {
            mach::mach_port_deallocate(mach::task(), s.entry);
            mem::release(s.backing, s.size);
            drop(Box::from_raw(handle as *mut u8));
        }
        1
    }

    /// Closes handles made elsewhere in this crate (events); true if it was one.
    pub(crate) static CLOSE_OTHER: std::sync::OnceLock<fn(HANDLE) -> bool> = std::sync::OnceLock::new();

    /// # Safety
    /// As Windows' `VirtualQueryEx`, for this process.
    pub unsafe fn VirtualQueryEx(_process: HANDLE, at: *const c_void, out: *mut MEMORY_BASIC_INFORMATION, len: usize) -> usize {
        // SAFETY: as VirtualQuery.
        unsafe { VirtualQuery(at, out, len) }
    }

    /// Write watching is Windows' (and Wine's); fault tracking here is silica_os::fault's.
    ///
    /// # Safety
    /// None: it only fails.
    pub unsafe fn GetWriteWatch(_f: u32, _at: *const c_void, _n: usize, _out: *mut *mut c_void, _count: *mut usize, _g: *mut u32) -> u32 {
        1
    }

    fn physical() -> usize {
        let mut v = 0u64;
        let mut n = 8usize;
        // SAFETY: an out value of the size given.
        unsafe { mach::sysctlbyname(c"hw.memsize".as_ptr(), (&raw mut v).cast(), &mut n, std::ptr::null(), 0) };
        v as usize
    }

    /// # Safety
    /// As Windows' `K32GetPerformanceInfo`.
    pub unsafe fn K32GetPerformanceInfo(out: *mut PERFORMANCE_INFORMATION, cb: u32) -> BOOL {
        let pages = physical() / mem::PAGE;
        // SAFETY: the caller's structure of `cb` bytes.
        unsafe {
            *out = PERFORMANCE_INFORMATION {
                cb,
                CommitTotal: pages / 2,
                CommitLimit: pages * 2,
                CommitPeak: pages / 2,
                PhysicalTotal: pages,
                PhysicalAvailable: pages / 2,
                PageSize: mem::PAGE,
                ..Default::default()
            };
        }
        1
    }

    /// # Safety
    /// As Windows' `K32GetProcessMemoryInfo`, for this process.
    pub unsafe fn K32GetProcessMemoryInfo(_process: HANDLE, out: *mut PROCESS_MEMORY_COUNTERS, cb: u32) -> BOOL {
        // MACH_TASK_BASIC_INFO: virtual, resident, resident max (u64 each), then times.
        let mut info = [0u32; 12];
        let mut count = 12;
        // SAFETY: an out buffer of `count` words.
        unsafe { mach::task_info(mach::task(), mach::MACH_TASK_BASIC_INFO, info.as_mut_ptr(), &mut count) };
        let word = |i: usize| u64::from(info[2 * i]) | (u64::from(info[2 * i + 1]) << 32);
        // SAFETY: the caller's structure of `cb` bytes.
        unsafe {
            *out = PROCESS_MEMORY_COUNTERS {
                cb,
                WorkingSetSize: word(1) as usize,
                PeakWorkingSetSize: word(2) as usize,
                PagefileUsage: word(1) as usize,
                PeakPagefileUsage: word(2) as usize,
                ..Default::default()
            };
        }
        1
    }

    /// A host library's handle: there are none here (the native launcher's images answer `GetProcAddress`).
    ///
    /// # Safety
    /// None.
    pub unsafe fn GetModuleHandleA(name: *const u8) -> HANDLE {
        let name = if name.is_null() {
            String::new()
        } else {
            // SAFETY: the caller's NUL-terminated name.
            unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_string_lossy().into_owned()
        };
        module(&name)
    }

    /// The launcher's modules by name (`""`: the main image): the title's
    /// images, or a handle of its own for a host DLL it answers (kernel32 and
    /// the like), whose functions [`EXPORTS`] gives. Null without the hook.
    pub static MODULES: std::sync::OnceLock<fn(&str) -> Option<usize>> = std::sync::OnceLock::new();

    /// A module by name, through [`MODULES`].
    pub fn module(name: &str) -> HANDLE {
        MODULES.get().and_then(|m| m(name)).unwrap_or(0) as HANDLE
    }

    /// How the native launcher answers `GetProcAddress` for its mapped images.
    pub static EXPORTS: std::sync::OnceLock<fn(usize, &str) -> Option<usize>> = std::sync::OnceLock::new();

    /// # Safety
    /// As Windows' `GetProcAddress`; asks the launcher's images (`EXPORTS`).
    pub unsafe fn GetProcAddress(module: HANDLE, name: *const u8) -> Option<unsafe extern "C" fn() -> isize> {
        if module.is_null() {
            return None;
        }
        let name = if (name as usize) < 0x1_0000 {
            format!("#{}", name as usize)
        } else {
            // SAFETY: the caller's NUL-terminated name.
            unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_string_lossy().into_owned()
        };
        let at = EXPORTS.get()?(module as usize, &name)?;
        // SAFETY: an exported function's address.
        Some(unsafe { std::mem::transmute::<usize, unsafe extern "C" fn() -> isize>(at) })
    }

    /// No stack walk here yet.
    ///
    /// # Safety
    /// None.
    pub unsafe fn RtlCaptureStackBackTrace(_skip: u32, _n: u32, _frames: *mut *mut c_void, _hash: *mut u32) -> u16 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_requirements_place_a_reservation_in_range() {
        let _serial = crate::test_lock();
        unsafe {
            let mut req = MEM_ADDRESS_REQUIREMENTS {
                LowestStartingAddress: (1usize << 32) as _,
                HighestEndingAddress: ((1usize << 40) - 1) as _,
                Alignment: 2 << 20,
            };
            let mut p = MEM_EXTENDED_PARAMETER::default();
            p.Anonymous1._bitfield = MemExtendedParameterAddressRequirements as u64;
            p.Anonymous2.Pointer = (&raw mut req).cast();
            let a = VirtualAlloc2(GetCurrentProcess(), std::ptr::null(), 8 << 20, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE, &mut p, 1) as usize;
            assert!(a >= 1 << 32 && a + (8 << 20) <= 1 << 40, "{a:#x}");
            assert_eq!(a % (2 << 20), 0);
            *(a as *mut u8) = 1;
            assert_ne!(VirtualFree(a as _, 0, MEM_RELEASE), 0);
        }
    }

    #[test]
    fn a_section_maps_over_a_split_placeholder_and_back() {
        let _serial = crate::test_lock();
        unsafe {
            let section = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE | SEC_RESERVE, 0, 0x2_0000, std::ptr::null());
            assert!(!section.is_null());
            let place = VirtualAlloc2(GetCurrentProcess(), std::ptr::null(), 0x4_0000, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, std::ptr::null_mut(), 0) as usize;
            assert_ne!(place, 0);
            // Split off the second 128 KiB and map the section there; a second view of it elsewhere.
            assert_ne!(VirtualFree((place + 0x2_0000) as _, 0x2_0000, MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER), 0);
            let view = MapViewOfFile3(section, GetCurrentProcess(), (place + 0x2_0000) as _, 0, 0x2_0000, MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0);
            assert_eq!(view.Value as usize, place + 0x2_0000);
            let other = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, 0);
            assert!(!other.Value.is_null());
            *(view.Value as *mut u32).add(5) = 0xfeed;
            assert_eq!(*(other.Value as *const u32).add(5), 0xfeed, "both views see the same pages");
            assert_ne!(UnmapViewOfFile2(GetCurrentProcess(), view, MEM_PRESERVE_PLACEHOLDER), 0);
            let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            VirtualQuery((place + 0x2_0000) as _, &mut info, size_of_val(&info));
            assert_ne!(info.State, MEM_COMMIT, "a placeholder again");
            assert_ne!(UnmapViewOfFile(other), 0);
            assert_ne!(VirtualFree(place as _, 0, MEM_RELEASE), 0);
            assert_ne!(VirtualFree((place + 0x2_0000) as _, 0, MEM_RELEASE), 0);
            assert_ne!(CloseHandle(section), 0);
        }
    }

    #[test]
    fn memory_statistics() {
        let _serial = crate::test_lock();
        unsafe {
            let mut p = PERFORMANCE_INFORMATION::default();
            assert_ne!(K32GetPerformanceInfo(&mut p, size_of::<PERFORMANCE_INFORMATION>() as u32), 0);
            assert!(p.PhysicalTotal > 0 && p.PageSize > 0);
            let mut c = PROCESS_MEMORY_COUNTERS::default();
            assert_ne!(K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, size_of::<PROCESS_MEMORY_COUNTERS>() as u32), 0);
            assert!(c.WorkingSetSize > 0);
        }
    }

    #[test]
    fn reserve_and_commit_in_one_call() {
        let _serial = crate::test_lock();
        unsafe {
            let a = VirtualAlloc(std::ptr::null(), 0x10000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) as *mut u8;
            assert!(!a.is_null());
            *a.add(100) = 5;
            let mut old = 0;
            assert_ne!(VirtualProtect(a.cast(), 0x1000, PAGE_READONLY, &mut old), 0);
            assert_eq!(old, PAGE_READWRITE);
            assert_ne!(VirtualFree(a.cast(), 0, MEM_RELEASE), 0);
        }
    }

    #[test]
    fn reserve_commit_protect_release_by_the_windows_names() {
        let _serial = crate::test_lock();
        unsafe {
            let a = VirtualAlloc(std::ptr::null(), 0x20000, MEM_RESERVE, PAGE_NOACCESS);
            assert!(!a.is_null());
            assert!(!VirtualAlloc(a, 0x1000, MEM_COMMIT, PAGE_READWRITE).is_null());
            *(a as *mut u8) = 5;
            let mut old = 0;
            assert_ne!(VirtualProtect(a, 0x1000, PAGE_READONLY, &mut old), 0);
            assert_eq!(old, PAGE_READWRITE);
            let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            assert_ne!(VirtualQuery(a, &mut info, size_of_val(&info)), 0);
            assert_eq!(info.State, MEM_COMMIT);
            assert_eq!(info.Protect & 0xff, PAGE_READONLY);
            assert_eq!(info.AllocationBase, a);
            assert_ne!(FlushInstructionCache(GetCurrentProcess(), a, 0x1000), 0);
            assert_ne!(VirtualFree(a, 0, MEM_RELEASE), 0);
        }
    }
}
