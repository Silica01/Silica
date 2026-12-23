//! mac, diagnostics (`WINMAC_GUARD_HOLDS=1`, off unless set): which places hold the guard lock and the stripes' locks,
//! how long, and which wait for them. In 29 of the 125 hitches of run 1840 (23 Dec) the threads' waits for these locks
//! came to half the frame or more, up to 1.15 s, and nothing said who held them.
//!
//! Fixed tables and atomics alone: the fault handler takes the locks and must not allocate.

use std::panic::Location;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

static ON: AtomicBool = AtomicBool::new(false);

/// Reads the switch, outside any fault (the first present).
pub(crate) fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if crate::switch::on("WINMAC_GUARD_HOLDS") {
            tracing::info!("WINMAC_GUARD_HOLDS=1: the places that hold and wait for the guard locks are timed");
            ON.store(true, Relaxed);
        }
    });
}

/// How a lock is taken.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    Sole = 0,
    Shared = 1,
    Stripe = 2,
}

/// A place's key: its line (20 bits), whether it is in `striped.rs`, the kind. Never 0: lines start at 1.
fn key(at: &Location<'_>, kind: Kind) -> u32 {
    (at.line() & 0xf_ffff) | u32::from(at.file().ends_with("striped.rs")) << 20 | (kind as u32) << 21
}

fn name(key: u32) -> String {
    if key == 0 {
        return "none".into();
    }
    let file = if key >> 20 & 1 != 0 { "striped.rs" } else { "watch.rs" };
    let kind = ["", " shared", " stripe"][(key >> 21) as usize % 3];
    format!("{file}:{}{kind}", key & 0xf_ffff)
}

struct Place {
    key: AtomicU32,
    /// Holds, ns held, the longest; contended waits, ns waited, the longest.
    n: [AtomicU64; 6],
}

static PLACES: [Place; 128] = [const { Place { key: AtomicU32::new(0), n: [const { AtomicU64::new(0) }; 6] } }; 128];

fn place(key: u32) -> Option<&'static Place> {
    let from = key.wrapping_mul(0x9e37_79b1) as usize >> 25;
    (0..PLACES.len()).map(|i| &PLACES[(from + i) % PLACES.len()]).find(|p| {
        p.key.load(Relaxed) == key || p.key.compare_exchange(0, key, Relaxed, Relaxed).map_or_else(|k| k == key, |_| true)
    })
}

/// The longest hold and wait since [`take_frame`]: microseconds << 24 | key.
static FRAME: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn count(key: u32, waited: bool, ns: u64) {
    let first = if waited { 3 } else { 0 };
    if let Some(p) = place(key) {
        p.n[first].fetch_add(1, Relaxed);
        p.n[first + 1].fetch_add(ns, Relaxed);
        p.n[first + 2].fetch_max(ns, Relaxed);
    }
    FRAME[usize::from(waited)].fetch_max((ns / 1000) << 24 | u64::from(key), Relaxed);
}

/// A lock held since this was made; [`Hold::end`] when it is let go.
pub(super) struct Hold(Option<(Instant, u32)>);

impl Hold {
    pub(super) fn begin(at: &Location<'_>, kind: Kind) -> Hold {
        Hold(ON.load(Relaxed).then(|| (Instant::now(), key(at, kind))))
    }

    pub(super) fn end(&mut self) {
        if let Some((since, key)) = self.0.take() {
            count(key, false, since.elapsed().as_nanos() as u64);
        }
    }
}

/// `at` waited for the lock since `started`.
pub(super) fn waited(at: &Location<'_>, kind: Kind, started: Instant) {
    if ON.load(Relaxed) {
        count(key(at, kind), true, started.elapsed().as_nanos() as u64);
    }
}

/// The longest hold and the longest wait that ended since the last call, for a long frame's line.
pub(crate) fn take_frame() -> [(u64, u32); 2] {
    FRAME.each_ref().map(|f| {
        let v = f.swap(0, Relaxed);
        (v >> 24, (v & 0xff_ffff) as u32)
    })
}

/// [`take_frame`]'s, as text; empty with the switch off.
pub(crate) fn frame_text([hold, wait]: [(u64, u32); 2]) -> String {
    if !ON.load(Relaxed) {
        return String::new();
    }
    let one = |(us, key): (u64, u32)| format!("{:.1} ms {}", us as f64 / 1e3, name(key));
    format!("longest hold {}, longest wait {}", one(hold), one(wait))
}

/// The window's line: the places that held longest at once, and those that waited most.
pub(crate) fn log(frames: f64) {
    if !ON.load(Relaxed) {
        return;
    }
    let mut all: Vec<(u32, [u64; 6])> = PLACES
        .iter()
        .filter(|p| p.key.load(Relaxed) != 0)
        .map(|p| (p.key.load(Relaxed), p.n.each_ref().map(|n| n.swap(0, Relaxed))))
        .collect();
    let mut top = |first: usize, by: usize| -> String {
        all.sort_by_key(|(_, n)| std::cmp::Reverse(n[first + by]));
        let some: Vec<String> = all
            .iter()
            .filter(|(_, n)| n[first] != 0)
            .take(6)
            .map(|&(key, n)| {
                let per = |v: u64| v as f64 / frames.max(1.0);
                let (n, ms, longest) = (per(n[first]), per(n[first + 1]) / 1e6, n[first + 2] as f64 / 1e6);
                format!("{} {n:.1}x {ms:.2} ms (longest {longest:.1})", name(key))
            })
            .collect();
        some.join("; ")
    };
    let (held, waited) = (top(0, 2), top(3, 1));
    tracing::info!("guard holds a frame, the longest first: {held} | waits, the most first: {waited}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_keeps_its_line_and_kind() {
        let here = Location::caller();
        for (kind, text) in [(Kind::Sole, ""), (Kind::Shared, " shared"), (Kind::Stripe, " stripe")] {
            let k = key(here, kind);
            assert!(k != 0 && k < 1 << 24, "fits the frame's word");
            assert_eq!(name(k), format!("watch.rs:{}{text}", here.line()));
            assert!(std::ptr::eq(place(k).unwrap(), place(k).unwrap()), "one slot a place");
        }
    }
}
