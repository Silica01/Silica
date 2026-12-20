//! macOS port, diagnostics (`WINMAC_FRAME_WAITS=1`; off unless set): where
//! The title's threads stand still, by the place in the title that called.
//!
//! Counts the title's `Sleep` calls by their return address: the title polls with
//! `Sleep` where its render thread ends a frame (a spin on the GPU fence of
//! the frame before) and where one of its pools has run out, and only the
//! place tells those apart. Here the same is done for the title's other
//! waits too (`WaitForSingleObject`, `WaitForSingleObjectEx`,
//! `WaitForMultipleObjects`, `SleepConditionVariableCS`), which are how its
//! threads wait for each other: a sampled profile of a slow stretch showed
//! no thread and not the GPU at its limit, every thread waiting for more
//! than half of each frame, and not for what.
//!
//! With the switch the five imports are bound here instead of to the host;
//! each call is passed on as it is and timed. Every five seconds a line
//! names the places that stood longest: calls, milliseconds a second (of
//! all threads together), the longest call, and how many threads called.
//! Places are offsets in the title's image; nothing of the title is kept.
//!
//! A single call of [`LONG`] or more is also said at once, with the thread, the
//! object, the limit asked for, the time it took and its result: a stall of a
//! second or more shows which wait stood in it, and whether it ended by its
//! limit (`WAIT_TIMEOUT` 258) or was answered. On ARM64EC the caller is not
//! known (places read as "outside the title"); the thread id matches the ones
//! of `WINMAC_METAL_HITCH_STACKS`.
//!
//! The title's `SetEvent` and `ReleaseSemaphore` are bound here as well: each
//! notes the thread that signalled a handle and when, and a long wait that was
//! answered names the last thread that signalled what it waited for, so a
//! stall can be followed back to the thread that ended it.
#![allow(non_snake_case)]

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::{HleModule, hle_export, runtime};

/// The switch.
pub(crate) const SWITCH: &str = "WINMAC_FRAME_WAITS";

/// Whether the title's waits are counted.
pub(crate) fn on() -> bool {
    std::env::var_os(SWITCH).is_some_and(|v| v != "0")
}

/// The calls counted, by their number in a place's key.
const NAMES: [&str; 5] = ["Sleep", "WaitForSingleObject", "WaitForSingleObjectEx", "WaitForMultipleObjects", "SleepConditionVariableCS"];

/// Places counted apart; the rest share one.
const PLACES: usize = 96;

struct Place {
    /// The call's number in the top byte, the return address's offset in the
    /// title's image below it, plus one (0: free).
    key: AtomicUsize,
    calls: AtomicU64,
    nanos: AtomicU64,
    longest: AtomicU64,
    /// The milliseconds asked for (calls with a time limit), and the longest a call ran past its limit.
    asked: AtomicU64,
    late: AtomicU64,
    /// A bit a thread, by its id's low six bits: how many threads called.
    threads: AtomicU64,
}

static COUNTED: [Place; PLACES + 1] = [const {
    Place { key: AtomicUsize::new(0), calls: AtomicU64::new(0), nanos: AtomicU64::new(0), longest: AtomicU64::new(0), asked: AtomicU64::new(0), late: AtomicU64::new(0), threads: AtomicU64::new(0) }
}; PLACES + 1];

fn place(key: usize) -> &'static Place {
    for place in &COUNTED[..PLACES] {
        let at = match place.key.load(Relaxed) {
            0 => place.key.compare_exchange(0, key, Relaxed, Relaxed).err().unwrap_or(key),
            at => at,
        };
        if at == key {
            return place;
        }
    }
    &COUNTED[PLACES]
}

/// A single wait this long or longer is said at once.
const LONG: Duration = Duration::from_millis(500);

/// Signals noted, by a handle's low bits: the handle, the thread that signalled
/// it last, and when (nanoseconds since [`EPOCH`]).
const SIGNAL_SLOTS: usize = 4096;
static SIGNAL_HANDLE: [AtomicUsize; SIGNAL_SLOTS] = [const { AtomicUsize::new(0) }; SIGNAL_SLOTS];
static SIGNAL_THREAD: [AtomicU64; SIGNAL_SLOTS] = [const { AtomicU64::new(0) }; SIGNAL_SLOTS];
static SIGNAL_AT: [AtomicU64; SIGNAL_SLOTS] = [const { AtomicU64::new(0) }; SIGNAL_SLOTS];
static EPOCH: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

fn signal_slot(handle: usize) -> usize {
    (handle >> 2) % SIGNAL_SLOTS
}

/// `handle` was signalled by this thread now.
fn note_signal(handle: usize) {
    let i = signal_slot(handle);
    // SAFETY: no arguments.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    SIGNAL_THREAD[i].store(thread as u64, Relaxed);
    SIGNAL_AT[i].store(EPOCH.elapsed().as_nanos() as u64, Relaxed);
    SIGNAL_HANDLE[i].store(handle, Relaxed);
}

/// The thread that signalled `handle` last, and how many milliseconds before now; `None` if none is noted.
fn last_signal(handle: usize) -> Option<(u64, u64)> {
    let i = signal_slot(handle);
    (handle != 0 && SIGNAL_HANDLE[i].load(Relaxed) == handle).then(|| {
        let ago = (EPOCH.elapsed().as_nanos() as u64).saturating_sub(SIGNAL_AT[i].load(Relaxed));
        (SIGNAL_THREAD[i].load(Relaxed), ago / 1_000_000)
    })
}

/// What a long wait's line says of the object's last signal.
fn signal_text(handle: usize) -> String {
    match last_signal(handle) {
        Some((thread, ago)) => format!("thread {thread}, {ago} ms ago"),
        None => "none noted".to_owned(),
    }
}

/// Call `call` (its number in [`NAMES`]) made from `caller` took `wait`; `ms` is the time limit it asked for,
/// `what` the object it waits for (a handle or an address; 0 for none); `signalled` names, for a long one, the
/// handle whose last signal is said (0 for none).
fn counted<R: std::fmt::Debug>(call: usize, caller: usize, ms: u32, what: usize, signalled: impl FnOnce(&R) -> usize, wait: impl FnOnce() -> R) -> R {
    // An address outside the image is a caller above the title, and reads as one.
    let offset = runtime::main_image().and_then(|base| caller.checked_sub(base)).filter(|&o| o < 1 << 40).unwrap_or(0);
    let place = place((call << 56 | offset) + 1);
    let began = Instant::now();
    let result = wait();
    let nanos = began.elapsed().as_nanos() as u64;
    place.calls.fetch_add(1, Relaxed);
    place.nanos.fetch_add(nanos, Relaxed);
    place.longest.fetch_max(nanos, Relaxed);
    if ms != u32::MAX {
        place.asked.fetch_add(ms as u64, Relaxed);
        place.late.fetch_max(nanos.saturating_sub(ms as u64 * 1_000_000), Relaxed);
    }
    // SAFETY: no arguments.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    place.threads.fetch_or(1 << ((thread >> 2) & 63), Relaxed);
    if nanos >= LONG.as_nanos() as u64 {
        let asked = if ms == u32::MAX { "none".to_owned() } else { format!("{ms} ms") };
        let handle = signalled(&result);
        let signal = if handle == 0 { "-".to_owned() } else { signal_text(handle) };
        tracing::info!(
            call = NAMES.get(call).copied().unwrap_or("?"),
            thread,
            object = format_args!("{what:#x}"),
            caller = format_args!("{offset:#x}"),
            limit = asked,
            took_ms = nanos / 1_000_000,
            result = ?result,
            signalled_by = signal,
            "title wait: a long one ({SWITCH})"
        );
    }
    result
}

/// The line for the last `seconds`, longest standing first.
fn report(seconds: f64) {
    let mut places: Vec<(usize, u64, u64, u64, u32, u64, u64)> = COUNTED
        .iter()
        .filter_map(|p| {
            let calls = p.calls.swap(0, Relaxed);
            let (nanos, longest, threads) = (p.nanos.swap(0, Relaxed), p.longest.swap(0, Relaxed), p.threads.swap(0, Relaxed));
            let (asked, late) = (p.asked.swap(0, Relaxed), p.late.swap(0, Relaxed));
            (calls > 0).then(|| (p.key.load(Relaxed), calls, nanos, longest, threads.count_ones(), asked, late))
        })
        .collect();
    if places.is_empty() {
        return;
    }
    places.sort_by_key(|p| std::cmp::Reverse(p.2));
    let text: Vec<String> = places
        .iter()
        .take(18)
        .map(|&(key, calls, nanos, longest, threads, asked, late)| {
            let (call, offset) = (key.wrapping_sub(1) >> 56, key.wrapping_sub(1) & ((1 << 56) - 1));
            let name = NAMES.get(call).copied().unwrap_or("?");
            let at = if key == 0 { "further places".to_owned() } else if offset == 0 { format!("{name} outside the title") } else { format!("{name} +{offset:#x}") };
            // Where a time limit was asked for: its sum, and the longest a call ran past it (a late wake).
            let limit = if asked > 0 || late > 0 {
                format!(", asked {:.1} ms/s, latest {:.1} ms over", asked as f64 / seconds, late as f64 / 1e6)
            } else {
                String::new()
            };
            format!(
                "{at}: {:.0} calls/s, {:.1} ms/s, longest {:.1} ms, {threads} threads{limit}",
                calls as f64 / seconds,
                nanos as f64 / 1e6 / seconds,
                longest as f64 / 1e6
            )
        })
        .collect();
    tracing::info!("title waits, last {seconds:.0} s ({SWITCH}): {}", text.join("; "));
}

/// `Sleep(ms)`: the return address is the place, and it is on the stack only
/// here, before any frame of ours.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
extern "system" fn Sleep(_ms: u32) {
    core::arch::naked_asm!("mov rdx, [rsp]", "jmp {from}", from = sym sleep_from)
}

#[cfg(not(target_arch = "x86_64"))]
extern "system" fn Sleep(ms: u32) {
    sleep_from(ms, 0);
}

extern "system" fn sleep_from(ms: u32, caller: usize) {
    // The title's call, passed on (through `WINMAC_SLEEP_DIRECT` where that is on).
    counted(0, caller, ms, 0, |_| 0, || super::sleep_direct::sleep(ms));
}

#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
extern "system" fn WaitForSingleObject(_handle: isize, _ms: u32) -> u32 {
    core::arch::naked_asm!("mov r8, [rsp]", "jmp {from}", from = sym wait_one_from)
}

#[cfg(not(target_arch = "x86_64"))]
extern "system" fn WaitForSingleObject(handle: isize, ms: u32) -> u32 {
    wait_one_from(handle, ms, 0)
}

extern "system" fn wait_one_from(handle: isize, ms: u32, caller: usize) -> u32 {
    // SAFETY: the title's call, passed on.
    counted(1, caller, ms, handle as usize, |&r| if r == 0 { handle as usize } else { 0 }, || unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(handle as _, ms) })
}

#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
extern "system" fn WaitForSingleObjectEx(_handle: isize, _ms: u32, _alertable: i32) -> u32 {
    core::arch::naked_asm!("mov r9, [rsp]", "jmp {from}", from = sym wait_one_ex_from)
}

#[cfg(not(target_arch = "x86_64"))]
extern "system" fn WaitForSingleObjectEx(handle: isize, ms: u32, alertable: i32) -> u32 {
    wait_one_ex_from(handle, ms, alertable, 0)
}

extern "system" fn wait_one_ex_from(handle: isize, ms: u32, alertable: i32, caller: usize) -> u32 {
    // SAFETY: the title's call, passed on.
    counted(2, caller, ms, handle as usize, |&r| if r == 0 { handle as usize } else { 0 }, || unsafe { windows_sys::Win32::System::Threading::WaitForSingleObjectEx(handle as _, ms, alertable) })
}

/// Four arguments in registers: the place goes on the stack as a fifth, in a
/// frame of this function's own (no unwind data: a stack walk from inside the
/// wait ends here).
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
extern "system" fn WaitForMultipleObjects(_count: u32, _handles: *const isize, _all: i32, _ms: u32) -> u32 {
    core::arch::naked_asm!(
        "sub rsp, 0x38",
        "mov rax, [rsp + 0x38]",
        "mov [rsp + 0x20], rax",
        "call {from}",
        "add rsp, 0x38",
        "ret",
        from = sym wait_many_from
    )
}

#[cfg(not(target_arch = "x86_64"))]
extern "system" fn WaitForMultipleObjects(count: u32, handles: *const isize, all: i32, ms: u32) -> u32 {
    wait_many_from(count, handles, all, ms, 0)
}

extern "system" fn wait_many_from(count: u32, handles: *const isize, all: i32, ms: u32, caller: usize) -> u32 {
    // SAFETY: the title's call, passed on.
    let answered = |&r: &u32| {
        // SAFETY: the title's array of `count` handles, live for its call.
        if r < count && !handles.is_null() { unsafe { *handles.add(r as usize) as usize } } else { 0 }
    };
    counted(3, caller, ms, if count > 0 { handles as usize } else { 0 }, answered, || unsafe { windows_sys::Win32::System::Threading::WaitForMultipleObjects(count, handles.cast(), all, ms) })
}

#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
extern "system" fn SleepConditionVariableCS(_variable: *mut core::ffi::c_void, _section: *mut core::ffi::c_void, _ms: u32) -> i32 {
    core::arch::naked_asm!("mov r9, [rsp]", "jmp {from}", from = sym sleep_condition_from)
}

#[cfg(not(target_arch = "x86_64"))]
extern "system" fn SleepConditionVariableCS(variable: *mut core::ffi::c_void, section: *mut core::ffi::c_void, ms: u32) -> i32 {
    sleep_condition_from(variable, section, ms, 0)
}

extern "system" fn sleep_condition_from(variable: *mut core::ffi::c_void, section: *mut core::ffi::c_void, ms: u32, caller: usize) -> i32 {
    // SAFETY: the title's call, passed on.
    counted(4, caller, ms, variable as usize, |_| 0, || unsafe { windows_sys::Win32::System::Threading::SleepConditionVariableCS(variable.cast(), section.cast(), ms) })
}

/// `SetEvent`, passed on; the signal is noted.
extern "system" fn SetEvent(handle: isize) -> i32 {
    note_signal(handle as usize);
    // SAFETY: the title's call, passed on.
    unsafe { windows_sys::Win32::System::Threading::SetEvent(handle as _) }
}

/// `ReleaseSemaphore`, passed on; the signal is noted.
extern "system" fn ReleaseSemaphore(handle: isize, count: i32, previous: *mut i32) -> i32 {
    note_signal(handle as usize);
    // SAFETY: the title's call, passed on.
    unsafe { windows_sys::Win32::System::Threading::ReleaseSemaphore(handle as _, count, previous) }
}

pub(crate) fn module() -> HleModule {
    // The report's thread, for the life of the process.
    let _ = std::thread::Builder::new().name("winmac frame waits".into()).spawn(|| {
        let mut last = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let now = Instant::now();
            report(now.duration_since(last).as_secs_f64());
            last = now;
        }
    });
    HleModule {
        name: "frame_waits",
        dlls: &["kernel32.dll", "kernelbase.dll", "api-ms-win-core-synch-*"],
        exports: vec![
            hle_export!(Sleep),
            hle_export!(WaitForSingleObject),
            hle_export!(WaitForSingleObjectEx),
            hle_export!(WaitForMultipleObjects),
            hle_export!(SleepConditionVariableCS),
            hle_export!(SetEvent),
            hle_export!(ReleaseSemaphore),
        ],
    }
}
