//! `SILICA_LIST_PRIORITY=1` (off unless set): the title's recording threads go before its other workers. The title gives its
//! job workers a higher priority and its recording threads none, so with every core taken the recorders stand while the
//! GPU waits for their lists. `swap` changes it every three seconds and logs both sides (`spare_trial`).
//!
//! Only threads of the usual importance are raised: what the title or we placed higher or lower stays there.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// Above the 9 of the title's priority 2, below the submit thread's 31 and the 32 of its priority 15.
const RAISED: i32 = 14;
/// A thread that began this many lists is a recorder.
const LISTS: u32 = 200;

static NOW: AtomicBool = AtomicBool::new(false);
/// The recorders, by their Mach ports.
static RECORDERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn mode() -> &'static str {
    static MODE: OnceLock<&'static str> = OnceLock::new();
    MODE.get_or_init(|| {
        let mode = match std::env::var("SILICA_LIST_PRIORITY").as_deref().map(str::trim) {
            Ok("1") => "1",
            Ok("swap") => "swap",
            _ => "",
        };
        NOW.store(mode == "1", Relaxed);
        mode
    })
}
pub(super) fn swaps() -> bool {
    mode() == "swap"
}

/// THREAD_PRECEDENCE_POLICY of a thread of this process: its importance beside the others.
#[cfg(target_os = "macos")]
mod importance {
    unsafe extern "C" /* host */ {
        fn thread_policy_set(port: u32, flavor: i32, value: *const i32, count: u32) -> i32;
        fn thread_policy_get(port: u32, flavor: i32, value: *mut i32, count: *mut u32, default: *mut i32) -> i32;
    }
    const PRECEDENCE: i32 = 3;
    pub fn get(port: u32) -> Option<i32> {
        let (mut value, mut count, mut default) = (0, 1, 0);
        // SAFETY: the policy is one integer.
        (unsafe { thread_policy_get(port, PRECEDENCE, &raw mut value, &raw mut count, &raw mut default) } == 0).then_some(value)
    }
    pub fn set(port: u32, value: i32) -> bool {
        // SAFETY: as above.
        unsafe { thread_policy_set(port, PRECEDENCE, &raw const value, 1) == 0 }
    }
}
#[cfg(not(target_os = "macos"))]
mod importance {
    pub fn get(_port: u32) -> Option<i32> {
        None
    }
    pub fn set(_port: u32, _value: i32) -> bool {
        false
    }
}

/// The calling thread begins a list.
pub(crate) fn list_begins() {
    thread_local!(static BEGUN: Cell<u32> = const { Cell::new(0) });
    if mode().is_empty() {
        return;
    }
    let n = BEGUN.get().saturating_add(1);
    BEGUN.set(n);
    if n == LISTS {
        let port = silica_os::thread::current_id() as u32;
        let before = importance::get(port);
        let taken = before == Some(0);
        if taken {
            let mut all = RECORDERS.lock().unwrap_or_else(|e| e.into_inner());
            all.push(port);
            if NOW.load(Relaxed) {
                importance::set(port, RAISED);
            }
        }
        tracing::info!(thread = port, ?before, taken, "SILICA_LIST_PRIORITY: a thread that records lists");
    }
}

/// Puts the recorders before the title's other workers, or back.
pub(super) fn raise(on: bool) {
    let all = RECORDERS.lock().unwrap_or_else(|e| e.into_inner());
    NOW.store(on, Relaxed);
    for &port in all.iter() {
        importance::set(port, if on { RAISED } else { 0 });
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_recorder_is_raised_and_put_back() {
        std::thread::spawn(|| {
            let port = silica_os::thread::current_id() as u32;
            assert_eq!(importance::get(port), Some(0));
            RECORDERS.lock().unwrap().push(port);
            raise(true);
            assert_eq!(importance::get(port), Some(RAISED));
            raise(false);
            assert_eq!(importance::get(port), Some(0));
            RECORDERS.lock().unwrap().clear();
        })
        .join()
        .unwrap();
    }
}
