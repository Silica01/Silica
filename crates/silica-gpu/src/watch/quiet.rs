//! mac (`SILICA_WATCH_QUIET`, off unless set): a write announced to the watch ([`super::Writing`]) takes the locks of
//! its stripes only where a block is guarded or a protection call may be under way. DirectStorage announces each piece
//! it streams, up to 170 a frame in the city, and most land where nothing is guarded: five lock steps each for nothing,
//! and with every core busy a thread that has to wait for one waits ~0.7 ms (drive of 27 Dec: 31 ms a frame, all
//! threads together).
//!
//! `1`: on. `2`: on and off in turn, [`WINDOWS`] log windows each, for a comparison within one drive.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

static ON: AtomicBool = AtomicBool::new(false);
/// Announced writes that found nothing to open, and that did not.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
const WINDOWS: u64 = 3;

fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("SILICA_WATCH_QUIET").unwrap_or_default().trim() {
        "" | "0" => 0,
        "2" => 2,
        _ => 1,
    })
}

/// Reads the switch, outside any fault (the first present).
pub(crate) fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if mode() != 0 {
            tracing::info!(mode = mode(), "SILICA_WATCH_QUIET: announced writes pass over stripes with nothing guarded");
            ON.store(true, Relaxed);
        }
    });
}

pub(super) fn on() -> bool {
    #[cfg(test)]
    return TEST_ON.get();
    #[cfg(not(test))]
    ON.load(Relaxed)
}

pub(super) fn count(none: bool) {
    COUNTS[usize::from(!none)].fetch_add(1, Relaxed);
}

/// The window's line; with `2` the next window's turn is set here.
pub(crate) fn log(frames: f64) {
    if mode() == 0 {
        return;
    }
    let was = ON.load(Relaxed);
    let [none, some] = COUNTS.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames.max(1.0));
    if mode() == 2 {
        static WINDOW: AtomicU64 = AtomicU64::new(0);
        ON.store((WINDOW.fetch_add(1, Relaxed) + 1) / WINDOWS % 2 == 0, Relaxed);
    }
    tracing::info!("watch quiet: {} this window, {none:.1} looks a frame found nothing to open, {some:.1} did", if was { "on" } else { "off" });
}

#[cfg(test)]
thread_local! {
    static TEST_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Tests: the switch for the calling thread. Returns how many looks found nothing to open so far.
#[cfg(test)]
pub(super) fn set(on: bool) -> u64 {
    TEST_ON.set(on);
    COUNTS[0].load(Relaxed)
}
