//! The upscaler's mode: at what part of the output size the title renders
//! on its FidelityFX path, which MetalFX answers on this line
//! (`crate::modules::fidelityfx`). Asked for at any time ([`ask`]: the
//! layer's settings) and taken up where the title takes up its own
//! settings: at its start and at its frame reset, which makes the
//! render-size targets, the upscaler and its context again from sizes it
//! asks for anew. The reset's callback that sets those sizes is detoured
//! ([`resetting`]) and what is asked is taken there, so every size the
//! reset reads is the new one and none read before it is; outside a reset
//! The title is answered as it was at the last. A change asks the title for
//! the reset by the request its own settings raise, on the title's render
//! thread as it begins a frame ([`render_frame_begins`]). The thread
//! matters: the render thread tests the request twice at a frame's end,
//! before and after it lets the update thread go on. A reset found at the
//! first test runs while the update thread waits; one found only at the
//! second runs while the update thread builds the next frame, which is then
//! recorded with pointers the reset freed (the cascade shadows' shader
//! instance, for one). Raised on the render thread at its frame's begin,
//! the request is there at the first test.
//!
//! The path is the title's own choice (a Series S takes it), not answered
//! on every console, and with nothing asked the title's own size stands.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// Nothing asked: the title's own render size (as a scale's bits, 0.0).
const OWN: u32 = 0;
/// What is asked for: the render size as a part of the output size (an
/// `f32`'s bits), or [`OWN`].
static ASKED: AtomicU32 = AtomicU32::new(OWN);
/// What the title is answered with; nothing until the title first asks.
static TAKEN: AtomicU32 = AtomicU32::new(NOT_TAKEN);
const NOT_TAKEN: u32 = u32::MAX;

/// The title's render size is detoured ([`render_size`] is asked from it).
static SIZE_HOOKED: AtomicBool = AtomicBool::new(false);
/// The title's request for its frame reset (`g_frame_reset_request`, a
/// byte), as an address; 0 where the reset is not hooked, and what is asked
/// later than the start is then for the next start.
static RESET_REQUEST: AtomicUsize = AtomicUsize::new(0);
/// The title's render thread tells its frames' begins
/// ([`render_frame_begins`]); without them the request is not raised.
static RENDER_THREAD: AtomicBool = AtomicBool::new(false);
/// The last answer, for the menu: render width and height, output width
/// and height, 16 bits each; 0 before the title first asks.
static LAST: AtomicU64 = AtomicU64::new(0);

/// Both sides of the title's render size are multiples of this: it makes
/// targets of a half, a quarter and a sixteenth of the size rounding down
/// and counts the 16-pixel tiles they hold rounding up.
const GRID: i32 = 16;

/// Asks for a render size of `scale` of the output size (to the title's
/// grid: [`render_size`]), or with `None` for the title's own; from any
/// thread, taken at the title's frame reset.
pub(super) fn ask(scale: Option<f64>) {
    let bits = scale.filter(|s| (0.2..=1.0).contains(s)).map_or(OWN, |s| (s as f32).to_bits());
    ASKED.store(bits, Relaxed);
}

/// The title's render size on its FidelityFX path is detoured.
pub fn size_hooked() {
    SIZE_HOOKED.store(true, Relaxed);
}

/// The title's frame reset is hooked ([`resetting`] is called from it) and
/// its request is the byte at `request`.
pub fn reset_hooked(request: usize) {
    RESET_REQUEST.store(request, Relaxed);
}

/// The begin of the render thread's frames is hooked
/// ([`render_frame_begins`] is called from it).
pub fn render_thread_hooked() {
    RENDER_THREAD.store(true, Relaxed);
}

/// What is asked for is taken while the title runs.
pub(super) fn live() -> bool {
    SIZE_HOOKED.load(Relaxed) && RESET_REQUEST.load(Relaxed) != 0 && RENDER_THREAD.load(Relaxed)
}

/// For the settings menu: how the render size stands against what was
/// asked for; empty with nothing to say.
pub(super) fn status() -> String {
    if !SIZE_HOOKED.load(Relaxed) {
        return "Not there: no hook of the title's render size for this build.".to_owned();
    }
    let taken = TAKEN.load(Relaxed);
    if taken != NOT_TAKEN && taken != ASKED.load(Relaxed) {
        return if live() { "Waits for the title's frame reset." } else { "Taken at the next start." }.to_owned();
    }
    match LAST.load(Relaxed) {
        0 => "The title has not asked yet: only its FidelityFX path does (a Series S).".to_owned(),
        last => {
            let part = |shift: u32| (last >> shift) & 0xFFFF;
            format!("Renders at {}x{} for an output of {}x{}.", part(48), part(32), part(16), part(0))
        }
    }
}

/// What the title is answered with: at its first question what is asked,
/// from then on what its last frame reset took ([`resetting`]).
fn taken() -> u32 {
    let asked = ASKED.load(Relaxed);
    match TAKEN.compare_exchange(NOT_TAKEN, asked, Relaxed, Relaxed) {
        Ok(_) => asked,
        Err(taken) => taken,
    }
}

/// The title's render thread begins a frame: while what is asked is not
/// what the title was answered with, its request for the frame reset is
/// raised, here and on this thread so that the frame's end finds it at its
/// first test (module comment), and at every frame until the reset has
/// taken it.
pub fn render_frame_begins() {
    let request = RESET_REQUEST.load(Relaxed);
    let taken = TAKEN.load(Relaxed);
    if request != 0 && taken != NOT_TAKEN && taken != ASKED.load(Relaxed) {
        // SAFETY: the title's global in its mapped image, a byte its own
        // code sets to 1 (`frame_reset_request`) and reads on its update
        // and render threads.
        unsafe { (request as *mut u8).write_volatile(1) };
    }
}

/// The title's frame reset is about to set its output and render size, the
/// first thing it makes again: what is asked is taken from here on.
pub fn resetting() {
    // mac: the targets the title gives up from here on are the reset's (`WINMAC_METAL_TARGET_EVICT`).
    winmac_gpu::live::frame_reset_begins();
    let asked = ASKED.load(Relaxed);
    let was = TAKEN.swap(asked, Relaxed);
    if was != asked {
        println!(
            "upscaler       the settings' render size taken at the title's frame reset: {}",
            if asked == OWN { "The title's own".to_owned() } else { format!("{:.3} of the output", f32::from_bits(asked)) }
        );
    }
}

/// A side of the render size: `scale` of the output's, to the nearest line
/// of the title's grid ([`GRID`]) that is not past the output's.
fn side(output: i32, scale: f64) -> i32 {
    let lines = (f64::from(output) * scale / f64::from(GRID) + 0.5).floor() as i32;
    lines.min(output / GRID).max(1) * GRID
}

/// The render size on the title's FidelityFX path for an output of `width`
/// x `height`, where the settings ask for one: each side the scale taken of
/// the output's, on the title's grid. `None`: the title's own, `own`,
/// stands. Either way the answer is kept for the menu.
pub fn render_size(width: i32, height: i32, own: (i32, i32)) -> Option<(i32, i32)> {
    let taken = taken();
    let size = (taken != OWN).then(|| {
        let scale = f64::from(f32::from_bits(taken));
        (side(width, scale), side(height, scale))
    });
    let (w, h) = size.unwrap_or(own);
    let part = |v: i32| (v.clamp(0, 0xFFFF) as u64) & 0xFFFF;
    let last = part(w) << 48 | part(h) << 32 | part(width) << 16 | part(height);
    if LAST.swap(last, Relaxed) != last {
        println!(
            "upscaler       the title renders at {w}x{h} for an output of {width}x{height} ({})",
            if size.is_some() { "the settings' upscaler mode" } else { "its own size" }
        );
    }
    size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_is_on_the_grid_and_inside_the_output() {
        // 1280x720, a Series S: quality, balanced, performance, ultra performance.
        assert_eq!((side(1280, 2.0 / 3.0), side(720, 2.0 / 3.0)), (848, 480));
        assert_eq!((side(1280, 0.58), side(720, 0.58)), (736, 416));
        assert_eq!((side(1280, 0.5), side(720, 0.5)), (640, 368));
        assert_eq!((side(1280, 1.0 / 3.0), side(720, 1.0 / 3.0)), (432, 240));
        // Never past the output, never nothing.
        assert_eq!(side(1080, 1.0), 1072);
        assert_eq!(side(100, 0.01), 16);
    }
}
