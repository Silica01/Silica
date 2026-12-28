//! kernel32's synchronisation: SRW locks, condition variables,
//! `WaitOnAddress`, one-time initialisation, interlocked lists, and the
//! waitable objects (events, mutexes, semaphores) with their waits.
//!
//! The address-based primitives wait with macOS's `os_sync_wait_on_address`
//! on the very words Windows code hands over (an SRW lock and a condition
//! variable are one pointer each, statically initialised to zero).

use super::handles::{self, Kind};
use super::set_last_error;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

unsafe extern "C" {
    fn os_sync_wait_on_address(addr: *mut c_void, value: u64, size: usize, flags: u32) -> i32;
    fn os_sync_wait_on_address_with_timeout(
        addr: *mut c_void,
        value: u64,
        size: usize,
        flags: u32,
        clock: u32,
        timeout_ns: u64,
    ) -> i32;
    fn os_sync_wake_by_address_any(addr: *mut c_void, size: usize, flags: u32) -> i32;
    fn os_sync_wake_by_address_all(addr: *mut c_void, size: usize, flags: u32) -> i32;
}
const OS_CLOCK_MACH_ABSOLUTE_TIME: u32 = 32;

/// Waits while the 8-byte word at `at` holds `value`, for at most `ms` (INFINITE: no limit).
/// False on a timeout (a limit of 0 is one at once; the kernel refuses it).
fn park64(at: *const AtomicU64, value: u64, ms: u32) -> bool {
    if ms == 0 {
        return false;
    }
    // SAFETY: a live word of the caller's; the kernel only compares and sleeps.
    unsafe {
        if ms == handles::INFINITE {
            os_sync_wait_on_address(at as *mut c_void, value, 8, 0);
            true
        } else {
            let r = os_sync_wait_on_address_with_timeout(
                at as *mut c_void,
                value,
                8,
                0,
                OS_CLOCK_MACH_ABSOLUTE_TIME,
                u64::from(ms) * 1_000_000,
            );
            !(r < 0 && *libc_errno() == 60) // ETIMEDOUT
        }
    }
}
fn park32(at: *const AtomicU32, value: u32, ms: u32) -> bool {
    if ms == 0 {
        return false;
    }
    // SAFETY: as park64.
    unsafe {
        if ms == handles::INFINITE {
            os_sync_wait_on_address(at as *mut c_void, u64::from(value), 4, 0);
            true
        } else {
            let r = os_sync_wait_on_address_with_timeout(
                at as *mut c_void,
                u64::from(value),
                4,
                0,
                OS_CLOCK_MACH_ABSOLUTE_TIME,
                u64::from(ms) * 1_000_000,
            );
            !(r < 0 && *libc_errno() == 60)
        }
    }
}
/// Sleeps while `at` is 0, for at most `left` (None: no limit); may return early.
pub(super) fn sleep_while_zero(at: &AtomicU32, left: Option<std::time::Duration>) {
    let at = at.as_ptr() as *mut c_void;
    // SAFETY: a live word; the kernel only compares and sleeps.
    unsafe {
        match left {
            None => os_sync_wait_on_address(at, 0, 4, 0),
            Some(left) => {
                let ns = (left.as_nanos() as u64).max(1);
                os_sync_wait_on_address_with_timeout(at, 0, 4, 0, OS_CLOCK_MACH_ABSOLUTE_TIME, ns)
            }
        };
    }
}
fn wake_all(at: *const c_void, size: usize) {
    // SAFETY: wakes waiters on the word, if any.
    unsafe { os_sync_wake_by_address_all(at as *mut c_void, size, 0) };
}
pub(super) fn wake_one(at: *const c_void, size: usize) {
    // SAFETY: as above.
    unsafe { os_sync_wake_by_address_any(at as *mut c_void, size, 0) };
}
unsafe extern "C" {
    #[link_name = "__error"]
    fn libc_errno() -> *mut i32;
}

// ---- SRW locks: bit 63 a writer, the rest the readers ----
const WRITER: u64 = 1 << 63;
fn srw(l: *mut u64) -> &'static AtomicU64 {
    // SAFETY: the caller's SRWLOCK, an aligned pointer-sized word.
    unsafe { &*(l as *const AtomicU64) }
}
pub unsafe extern "win64" fn initialize_srw(l: *mut u64) {
    srw(l).store(0, Release);
}
pub unsafe extern "win64" fn acquire_exclusive(l: *mut u64) {
    let a = srw(l);
    loop {
        match a.compare_exchange_weak(0, WRITER, Acquire, Relaxed) {
            Ok(_) => return,
            Err(s) if s != 0 => {
                park64(a, s, handles::INFINITE);
            }
            Err(_) => {}
        }
    }
}
pub unsafe extern "win64" fn acquire_shared(l: *mut u64) {
    let a = srw(l);
    loop {
        let s = a.load(Relaxed);
        if s & WRITER == 0 {
            if a.compare_exchange_weak(s, s + 1, Acquire, Relaxed).is_ok() {
                return;
            }
        } else {
            park64(a, s, handles::INFINITE);
        }
    }
}
pub unsafe extern "win64" fn try_exclusive(l: *mut u64) -> u8 {
    u8::from(srw(l).compare_exchange(0, WRITER, Acquire, Relaxed).is_ok())
}
pub unsafe extern "win64" fn try_shared(l: *mut u64) -> u8 {
    let a = srw(l);
    let s = a.load(Relaxed);
    u8::from(s & WRITER == 0 && a.compare_exchange(s, s + 1, Acquire, Relaxed).is_ok())
}
pub unsafe extern "win64" fn release_exclusive(l: *mut u64) {
    srw(l).store(0, Release);
    wake_all(l as *const c_void, 8);
}
pub unsafe extern "win64" fn release_shared(l: *mut u64) {
    if srw(l).fetch_sub(1, Release) == 1 {
        wake_all(l as *const c_void, 8);
    }
}

// ---- condition variables: a sequence number ----
pub unsafe extern "win64" fn initialize_cv(cv: *mut u64) {
    srw(cv).store(0, Release);
}
pub unsafe extern "win64" fn wake_cv(cv: *mut u64) {
    srw(cv).fetch_add(1, Release);
    wake_one(cv as *const c_void, 8);
}
pub unsafe extern "win64" fn wake_all_cv(cv: *mut u64) {
    srw(cv).fetch_add(1, Release);
    wake_all(cv as *const c_void, 8);
}
pub unsafe extern "win64" fn sleep_cv_srw(cv: *mut u64, l: *mut u64, ms: u32, flags: u32) -> i32 {
    let seq = srw(cv).load(Acquire);
    let shared = flags & 1 != 0;
    // SAFETY: the caller holds the lock as `flags` says.
    unsafe {
        if shared { release_shared(l) } else { release_exclusive(l) }
        let ok = park64(srw(cv), seq, ms);
        if shared { acquire_shared(l) } else { acquire_exclusive(l) }
        if !ok {
            crate::seh::wait_timed_out("condition variable (SRW)", ms);
            set_last_error(1460); // ERROR_TIMEOUT
            return 0;
        }
    }
    1
}
pub unsafe extern "win64" fn sleep_cv_cs(cv: *mut u64, cs: *mut u64, ms: u32) -> i32 {
    let seq = srw(cv).load(Acquire);
    // SAFETY: the caller holds the critical section.
    unsafe {
        super::cs_leave(cs);
        let ok = park64(srw(cv), seq, ms);
        super::cs_enter(cs);
        if !ok {
            crate::seh::wait_timed_out("condition variable (section)", ms);
            set_last_error(1460);
            return 0;
        }
    }
    1
}

// ---- WaitOnAddress: on the aligned 4-byte word that holds the value ----
fn word_of(at: *const c_void) -> *const AtomicU32 {
    ((at as usize) & !3) as *const AtomicU32
}
pub unsafe extern "win64" fn wait_on_address(at: *const c_void, compare: *const c_void, size: usize, ms: u32) -> i32 {
    // Asleep only while the memory holds the caller's value: what is compared
    // is what the kernel compares again. A value read a second time here could
    // be the new one, whose wake has been and gone.
    let ok = if size == 8 {
        // SAFETY: the caller's two 8-byte values.
        let (a, v) = unsafe { (&*(at as *const AtomicU64), (compare as *const u64).read_unaligned()) };
        if a.load(Acquire) != v {
            return 1;
        }
        park64(a, v, ms)
    } else {
        let size = size.min(4);
        let from = at as usize & 3;
        // SAFETY: the containing word is mapped with the value.
        let word = unsafe { (*word_of(at)).load(Acquire) };
        // SAFETY: the caller's value of `size` bytes.
        let same = unsafe { std::slice::from_raw_parts(compare as *const u8, size) } == word.to_le_bytes().get(from..from + size).unwrap_or(&[]);
        if !same {
            return 1;
        }
        park32(word_of(at), word, ms)
    };
    if !ok {
        crate::seh::wait_timed_out("address", ms);
        set_last_error(1460);
    }
    i32::from(ok)
}
pub unsafe extern "win64" fn wake_by_address_single(at: *const c_void) {
    // Every wait on the word: some may be for a neighbouring byte, and the
    // one meant would sleep on. The others look at their value again.
    wake_all(word_of(at) as *const c_void, 4);
    wake_one(at, 8);
}
pub unsafe extern "win64" fn wake_by_address_all(at: *const c_void) {
    wake_all(word_of(at) as *const c_void, 4);
    wake_all(at, 8);
}

// ---- InitOnceExecuteOnce: 0 not run, 1 running, 2 done ----
type InitFn = unsafe extern "win64" fn(*mut u64, usize, *mut usize) -> i32;
pub unsafe extern "win64" fn init_once(once: *mut u64, f: InitFn, param: usize, context: *mut usize) -> i32 {
    let a = srw(once);
    loop {
        match a.compare_exchange(0, 1, Acquire, Acquire) {
            Ok(_) => {
                // SAFETY: the caller's callback.
                let ok = unsafe { f(once, param, context) } != 0;
                a.store(if ok { 2 } else { 0 }, Release);
                wake_all(once as *const c_void, 8);
                return i32::from(ok);
            }
            Err(2) => return 1,
            Err(s) => {
                park64(a, s, handles::INFINITE);
            }
        }
    }
}

// ---- interlocked singly linked lists (header: depth and sequence, then the first entry) ----
/// The one lock of every list: push, pop and flush must exclude each other,
/// or an entry is handed out twice.
static SLIST: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub unsafe extern "win64" fn initialize_slist(head: *mut u64) {
    // SAFETY: the caller's 16-byte header.
    unsafe { std::ptr::write_bytes(head, 0, 2) };
}
pub unsafe extern "win64" fn push_slist(head: *mut u64, entry: *mut u64) -> u64 {
    let _g = SLIST.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the caller's 16-byte header and entry.
    unsafe {
        let old = *head.add(1);
        *entry = old;
        *head.add(1) = entry as u64;
        *head = (*head).wrapping_add(1) & 0xffff | (*head & !0xffff).wrapping_add(0x10000);
        old
    }
}
pub unsafe extern "win64" fn flush_slist(head: *mut u64) -> u64 {
    let _g = SLIST.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the caller's header.
    unsafe {
        let old = *head.add(1);
        *head.add(1) = 0;
        *head = (*head & !0xffff).wrapping_add(0x10000);
        old
    }
}
pub unsafe extern "win64" fn pop_slist(head: *mut u64) -> u64 {
    let _g = SLIST.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the caller's header and its entries.
    unsafe {
        let first = *head.add(1);
        if first != 0 {
            *head.add(1) = *(first as *const u64);
            *head = (*head).wrapping_sub(1) & 0xffff | (*head & !0xffff).wrapping_add(0x10000);
        }
        first
    }
}
pub unsafe extern "win64" fn depth_slist(head: *mut u64) -> u16 {
    // SAFETY: the caller's header.
    (unsafe { *head } & 0xffff) as u16
}

// ---- events, mutexes, semaphores ----
pub unsafe extern "win64" fn create_event(_sec: usize, manual: i32, initial: i32, _name: usize) -> usize {
    handles::new(Kind::Event { manual: manual != 0, set: initial != 0 })
}
pub unsafe extern "win64" fn create_event_ex(_sec: usize, _name: usize, flags: u32, _access: u32) -> usize {
    handles::new(Kind::Event { manual: flags & 1 != 0, set: flags & 2 != 0 })
}
pub unsafe extern "win64" fn set_event(h: usize) -> i32 {
    i32::from(handles::with(h, |k| if let Kind::Event { set, .. } = k { *set = true }).is_some())
}
/// `SetEvent` of our own code finds the title's events from here on.
pub fn share_events() {
    let _ = silica_os::exports::SET_TITLE_EVENT.set(|h| {
        let set = |k: &mut Kind| if let Kind::Event { set, .. } = k { *set = true; true } else { false };
        handles::with(h, set).unwrap_or(false)
    });
}
pub unsafe extern "win64" fn reset_event(h: usize) -> i32 {
    i32::from(handles::with(h, |k| if let Kind::Event { set, .. } = k { *set = false }).is_some())
}
pub unsafe extern "win64" fn create_mutex(_sec: usize, owned: i32, _name: usize) -> usize {
    let me = silica_os::thread::current_id();
    handles::new(Kind::Mutex { owner: if owned != 0 { me } else { 0 }, count: u32::from(owned != 0) })
}
pub unsafe extern "win64" fn release_mutex(h: usize) -> i32 {
    let me = silica_os::thread::current_id();
    let r = handles::with(h, |k| match k {
        Kind::Mutex { owner, count } if *owner == me => {
            *count -= 1;
            if *count == 0 {
                *owner = 0;
            }
            true
        }
        _ => false,
    });
    if r != Some(true) {
        set_last_error(288); // ERROR_NOT_OWNER
    }
    i32::from(r == Some(true))
}
pub unsafe extern "win64" fn create_semaphore(_sec: usize, initial: i32, max: i32, _name: usize) -> usize {
    handles::new(Kind::Semaphore { count: i64::from(initial), max: i64::from(max) })
}
pub unsafe extern "win64" fn create_semaphore_ex(_sec: usize, initial: i32, max: i32, _name: usize, _f: u32, _a: u32) -> usize {
    handles::new(Kind::Semaphore { count: i64::from(initial), max: i64::from(max) })
}
pub unsafe extern "win64" fn release_semaphore(h: usize, n: i32, previous: *mut i32) -> i32 {
    let r = handles::with(h, |k| match k {
        Kind::Semaphore { count, max } if *count + i64::from(n) <= *max => {
            if !previous.is_null() {
                // SAFETY: the caller's out pointer.
                unsafe { *previous = *count as i32 };
            }
            *count += i64::from(n);
            true
        }
        _ => false,
    });
    if r != Some(true) {
        set_last_error(298); // ERROR_TOO_MANY_POSTS
    }
    i32::from(r == Some(true))
}

// ---- waits ----
pub extern "win64" fn wait_single(h: usize, ms: u32) -> u32 {
    handles::wait(&[h], false, ms)
}
pub extern "win64" fn wait_single_ex(h: usize, ms: u32, _alertable: i32) -> u32 {
    handles::wait(&[h], false, ms)
}
pub unsafe extern "win64" fn wait_multiple(n: u32, hs: *const usize, all: i32, ms: u32) -> u32 {
    // SAFETY: the caller's array of `n` handles.
    let hs = unsafe { std::slice::from_raw_parts(hs, n as usize) };
    handles::wait(hs, all != 0, ms)
}
pub unsafe extern "win64" fn wait_multiple_ex(n: u32, hs: *const usize, all: i32, ms: u32, _alertable: i32) -> u32 {
    // SAFETY: as above.
    unsafe { wait_multiple(n, hs, all, ms) }
}

pub fn resolve(sym: &str) -> Option<usize> {
    Some(match sym {
        "InitializeSRWLock" => initialize_srw as *const () as usize,
        "AcquireSRWLockExclusive" => acquire_exclusive as *const () as usize,
        "AcquireSRWLockShared" => acquire_shared as *const () as usize,
        "TryAcquireSRWLockExclusive" => try_exclusive as *const () as usize,
        "TryAcquireSRWLockShared" => try_shared as *const () as usize,
        "ReleaseSRWLockExclusive" => release_exclusive as *const () as usize,
        "ReleaseSRWLockShared" => release_shared as *const () as usize,
        "InitializeConditionVariable" => initialize_cv as *const () as usize,
        "WakeConditionVariable" => wake_cv as *const () as usize,
        "WakeAllConditionVariable" => wake_all_cv as *const () as usize,
        "SleepConditionVariableSRW" => sleep_cv_srw as *const () as usize,
        "SleepConditionVariableCS" => sleep_cv_cs as *const () as usize,
        "WaitOnAddress" => wait_on_address as *const () as usize,
        "WakeByAddressSingle" => wake_by_address_single as *const () as usize,
        "WakeByAddressAll" => wake_by_address_all as *const () as usize,
        "InitOnceExecuteOnce" => init_once as *const () as usize,
        "InitializeSListHead" => initialize_slist as *const () as usize,
        "InterlockedPushEntrySList" => push_slist as *const () as usize,
        "InterlockedFlushSList" => flush_slist as *const () as usize,
        "InterlockedPopEntrySList" => pop_slist as *const () as usize,
        "QueryDepthSList" => depth_slist as *const () as usize,
        "CreateEventA" | "CreateEventW" => create_event as *const () as usize,
        "CreateEventExW" => create_event_ex as *const () as usize,
        "SetEvent" => set_event as *const () as usize,
        "ResetEvent" => reset_event as *const () as usize,
        "CreateMutexA" | "CreateMutexW" => create_mutex as *const () as usize,
        "ReleaseMutex" => release_mutex as *const () as usize,
        "CreateSemaphoreW" => create_semaphore as *const () as usize,
        "CreateSemaphoreExW" => create_semaphore_ex as *const () as usize,
        "ReleaseSemaphore" => release_semaphore as *const () as usize,
        "WaitForSingleObject" => wait_single as *const () as usize,
        "WaitForSingleObjectEx" => wait_single_ex as *const () as usize,
        "WaitForMultipleObjects" => wait_multiple as *const () as usize,
        "WaitForMultipleObjectsEx" => wait_multiple_ex as *const () as usize,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Threads push and pop the same entries: none is ever held by two, none is lost.
    #[test]
    fn an_entry_of_a_list_has_one_owner() {
        const ENTRIES: usize = 64;
        #[repr(C, align(16))]
        struct Entry([AtomicU64; 2]);
        #[repr(C, align(16))]
        struct Head([u64; 2]);
        let entries: Vec<Entry> = (0..ENTRIES).map(|_| Entry([0.into(), 0.into()])).collect();
        let mut head = Head([0; 2]);
        let h = head.0.as_mut_ptr() as usize;
        for e in &entries {
            // SAFETY: our own header and entries.
            unsafe { push_slist(h as *mut u64, e as *const Entry as *mut u64) };
        }
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..50_000 {
                        // SAFETY: as above; a popped entry is this thread's until pushed again.
                        unsafe {
                            let e = pop_slist(h as *mut u64);
                            if e == 0 {
                                continue;
                            }
                            let held = &(*(e as *const Entry)).0[1];
                            assert_eq!(held.swap(1, AcqRel), 0, "held twice");
                            held.store(0, Release);
                            push_slist(h as *mut u64, e as *mut u64);
                        }
                    }
                });
            }
        });
        // SAFETY: as above.
        unsafe {
            assert_eq!(usize::from(depth_slist(h as *mut u64)), ENTRIES);
            let mut n = 0;
            let mut e = flush_slist(h as *mut u64);
            while e != 0 {
                n += 1;
                e = *(e as *const u64);
            }
            assert_eq!(n, ENTRIES);
            assert_eq!(depth_slist(h as *mut u64), 0);
        }
    }

    /// Two threads hand a number back and forth: a missed wake would end in the timeout.
    #[test]
    fn a_wait_on_an_address_misses_no_wake() {
        let turn = AtomicU32::new(0);
        let at = &turn as *const AtomicU32 as *const c_void;
        std::thread::scope(|s| {
            for me in 0..2u32 {
                let (turn, at) = (&turn, at as usize);
                s.spawn(move || {
                    for _ in 0..20_000 {
                        loop {
                            let v = turn.load(Acquire);
                            if v % 2 == me {
                                break;
                            }
                            // SAFETY: our own word and value.
                            let woken = unsafe { wait_on_address(at as *const c_void, (&raw const v).cast(), 4, 5000) };
                            assert_eq!(woken, 1, "a wake was missed");
                        }
                        turn.fetch_add(1, Release);
                        // SAFETY: as above.
                        unsafe { wake_by_address_all(at as *const c_void) };
                    }
                });
            }
        });
        let byte = [0u8, 7, 0, 0];
        // SAFETY: as above: one byte inside a word, equal and not.
        unsafe {
            assert_eq!(wait_on_address(byte.as_ptr().add(1).cast(), [7u8].as_ptr().cast(), 1, 1), 0);
            assert_eq!(wait_on_address(byte.as_ptr().add(1).cast(), [8u8].as_ptr().cast(), 1, 1), 1);
        }
    }
}

#[cfg(test)]
mod byte_wakes {
    use super::*;

    /// Threads that wait for bytes of one word: a wake for one byte reaches the thread that waits for it.
    #[test]
    fn a_wake_for_a_byte_reaches_its_own_wait() {
        for _ in 0..200 {
            let word: &'static AtomicU32 = Box::leak(Box::default());
            let byte = move |i: usize| (word.as_ptr() as usize + i) as *const std::sync::atomic::AtomicU8;
            let threads: Vec<_> = (0..4)
                .map(|i| {
                    std::thread::spawn(move || {
                        let (at, zero) = (byte(i), 0u8);
                        // SAFETY: a leaked word.
                        while unsafe { (*at).load(Acquire) } == 0 {
                            if unsafe { wait_on_address(at.cast(), (&raw const zero).cast(), 1, 3000) } == 0 {
                                return false;
                            }
                        }
                        true
                    })
                })
                .collect();
            std::thread::sleep(std::time::Duration::from_micros(300));
            for i in (0..4).rev() {
                // SAFETY: as above.
                unsafe {
                    (*byte(i)).store(1, Release);
                    wake_by_address_single(byte(i).cast());
                }
            }
            assert!(threads.into_iter().all(|t| t.join().unwrap()));
        }
    }
}
