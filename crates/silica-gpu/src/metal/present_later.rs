//! `SILICA_METAL_PRESENT_LATER=1` (off unless set; Metal 4's present with its own queue): the submit thread hands the
//! title's picture on and goes on with the next frame's work, and the bridge's present thread waits for the display's next
//! drawables (tools/metal/bridge/present-late.h). They took the submit thread 20 ms a frame, and in every fifth frame the
//! GPU ran dry meanwhile with work ready behind it. `swap` changes it every three seconds and logs both sides
//! (`spare_trial`).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static NOW: AtomicBool = AtomicBool::new(false);

fn mode() -> &'static str {
    static MODE: OnceLock<&'static str> = OnceLock::new();
    MODE.get_or_init(|| {
        let mode = match std::env::var("SILICA_METAL_PRESENT_LATER").as_deref().map(str::trim) {
            Ok("1") => "1",
            Ok("swap") => "swap",
            _ => "",
        };
        NOW.store(mode == "1", Relaxed);
        mode
    })
}
/// Whether any present of this run may be one of those.
pub(super) fn wanted() -> bool {
    !mode().is_empty()
}
pub(super) fn swaps() -> bool {
    mode() == "swap"
}
/// Whether the next present is.
pub(super) fn now() -> bool {
    wanted() && NOW.load(Relaxed)
}
pub(super) fn set(on: bool) {
    NOW.store(on, Relaxed);
}
