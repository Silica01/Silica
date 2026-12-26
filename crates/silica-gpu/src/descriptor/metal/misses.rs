//! Diagnostics, `SILICA_METAL_BUFFER_WHY=1` (off unless set): why slots of buffer views found no kept entry
//! ([`super::buffer_cache_on`]). One record in [`SAMPLE`] is followed, told by its bits, so that every slot of a
//! followed record is seen: when, on which thread and with what end its entry was last made. The window's line says,
//! in slots a frame, whether the record was new, last made by another thread, or by the same thread and then not kept,
//! gone with its memory or pushed out; and what writing a slot takes either way.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// One record of so many is followed.
const SAMPLE: u64 = 16;
const PLACES: usize = 1 << 16;

/// What became of an entry made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum End {
    Kept = 0,
    /// Its range has no memory yet, or not to its end.
    Waits = 1,
    /// Its view is of a shadow.
    Shadow = 2,
    /// Its range ends past its memory, or it has other cause not to be kept.
    Cut = 3,
    /// Some memory went while it was made.
    Raced = 4,
}

/// Why a followed record had no kept entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cause {
    New,
    /// Another thread made it last: in the same frame, or before.
    OtherNow,
    OtherBefore,
    NotKept(u8),
    /// This thread kept it: its memory went; it was made in the same frame (twice in one batch, or pushed out at
    /// once); or it was pushed out, last made up to 3 frames ago or longer.
    MemoryWent,
    SameFrame,
    OutSoon,
    OutLate,
}

impl Cause {
    fn index(self) -> usize {
        match self {
            Cause::New => 0,
            Cause::OtherNow => 1,
            Cause::OtherBefore => 2,
            Cause::NotKept(end) => 2 + end as usize,
            Cause::MemoryWent => 7,
            Cause::SameFrame => 8,
            Cause::OutSoon => 9,
            Cause::OutLate => 10,
        }
    }
}

/// By cause: constant buffers' slots, others'.
static COUNTS: [[AtomicU64; 2]; 11] = [const { [const { AtomicU64::new(0) }; 2] }; 11];
/// Followed slots made and written from a kept entry, with the ns they took.
static MADE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static HIT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Followed look-ups of a kept entry, found or not, with their ns.
static LOOKS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A followed record's last making: tag (32 bits), frame (16), thread (8), end (4), 1.
static LAST: [AtomicU64; PLACES] = [const { AtomicU64::new(0) }; PLACES];

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("SILICA_METAL_BUFFER_WHY");
        if on {
            tracing::info!("SILICA_METAL_BUFFER_WHY=1: why buffer view entries are made anew is counted, one record in {SAMPLE}");
        }
        on
    })
}

pub(super) fn mixed(key: u64) -> u64 {
    let h = key.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (h ^ h >> 32).wrapping_mul(0xd6e8_feb8_6659_fd93)
}

/// Whether `key` is followed; its time is taken from here.
pub(super) fn follow(key: u64) -> Option<Instant> {
    (on() && mixed(key) >> 60 == 0).then(Instant::now)
}

fn thread() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    thread_local! { static ME: u64 = NEXT.fetch_add(1, Relaxed) & 0xff; }
    ME.with(|m| *m)
}

fn place_and_tag(key: u64) -> (usize, u64) {
    let h = mixed(key);
    ((h >> 44) as usize & (PLACES - 1), h >> 12 & 0xffff_ffff)
}

fn packed(tag: u64, frame: u64, thread: u64, end: End) -> u64 {
    tag << 32 | (frame & 0xffff) << 16 | thread << 8 | (end as u64) << 4 | 1
}

fn cause(last: u64, tag: u64, frame: u64, thread: u64, memory_went: bool) -> Cause {
    if last == 0 || last >> 32 != tag {
        return Cause::New;
    }
    let age = frame.wrapping_sub(last >> 16) & 0xffff;
    let end = (last >> 4 & 0xf) as u8;
    if last >> 8 & 0xff != thread {
        if age == 0 { Cause::OtherNow } else { Cause::OtherBefore }
    } else if end != 0 {
        Cause::NotKept(end)
    } else if memory_went {
        Cause::MemoryWent
    } else if age == 0 {
        Cause::SameFrame
    } else if age <= 3 {
        Cause::OutSoon
    } else {
        Cause::OutLate
    }
}

/// A followed record's slot was made since `since`, as its thread had no entry of it.
pub(super) fn made(key: u64, since: Instant, constant: bool, memory_went: bool, end: End) {
    MADE[0].fetch_add(1, Relaxed);
    MADE[1].fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
    let (place, tag) = place_and_tag(key);
    let (frame, thread) = (crate::frame::current(), thread());
    let last = LAST[place].swap(packed(tag, frame, thread, end), Relaxed);
    COUNTS[cause(last, tag, frame, thread, memory_went).index()][usize::from(!constant)].fetch_add(1, Relaxed);
}

/// The entry made of `key` just now is not kept after all.
pub(super) fn raced(key: u64) {
    if on() && mixed(key) >> 60 == 0 {
        let (place, tag) = place_and_tag(key);
        LAST[place].store(packed(tag, crate::frame::current(), thread(), End::Raced), Relaxed);
    }
}

/// A followed record's slot was written from its kept entry.
pub(super) fn hit(since: Instant) {
    HIT[0].fetch_add(1, Relaxed);
    HIT[1].fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
}

/// A followed record's entry was looked for.
pub(super) fn looked(since: Instant) {
    LOOKS[0].fetch_add(1, Relaxed);
    LOOKS[1].fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
}

/// The window's line; `side`: which of `crate::metal::places` it ran with (-1: never on).
pub(super) fn log(frames: f64, side: Option<u8>) {
    if !on() {
        return;
    }
    let n = COUNTS.each_ref().map(|c| {
        let [constant, other] = c.each_ref().map(|c| (c.swap(0, Relaxed) * SAMPLE) as f64 / frames.max(1.0));
        format!("{constant:.0}+{other:.0}")
    });
    let ns = |c: &[AtomicU64; 2]| {
        let [n, ns] = c.each_ref().map(|c| c.swap(0, Relaxed));
        ns / n.max(1)
    };
    tracing::info!(
        direct = side.map_or(-1, i32::from),
        new = %n[0],
        other_thread_now = %n[1],
        other_thread_before = %n[2],
        waits = %n[3],
        shadow = %n[4],
        cut = %n[5],
        raced = %n[6],
        memory_went = %n[7],
        same_frame = %n[8],
        out_soon = %n[9],
        out_late = %n[10],
        made_ns = ns(&MADE),
        hit_ns = ns(&HIT),
        look_ns = ns(&LOOKS),
        "metal buffer entries made, a frame: why none was kept (constant buffers + others)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_making_is_told_by_the_one_before() {
        let last = packed(0xabcd_1234, 0x1_0005, 7, End::Kept);
        let of = |last, frame, thread, went| cause(last, 0xabcd_1234, frame, thread, went);
        assert_eq!(of(0, 5, 7, false), Cause::New);
        assert_eq!(cause(last, 0xabcd_1235, 0x1_0005, 7, false), Cause::New, "another record at its place");
        assert_eq!(of(last, 0x1_0005, 8, false), Cause::OtherNow);
        assert_eq!(of(last, 0x1_0006, 8, true), Cause::OtherBefore);
        assert_eq!(of(last, 0x1_0007, 7, true), Cause::MemoryWent);
        assert_eq!(of(last, 0x1_0005, 7, false), Cause::SameFrame);
        assert_eq!(of(last, 0x1_0008, 7, false), Cause::OutSoon);
        assert_eq!(of(last, 0x1_0009, 7, false), Cause::OutLate);
        let ends = [End::Waits, End::Shadow, End::Cut, End::Raced];
        let mut seen: Vec<usize> = ends.iter().map(|&e| of(packed(0xabcd_1234, 5, 7, e), 5, 7, false).index()).collect();
        assert_eq!(seen, [3, 4, 5, 6]);
        seen.extend([Cause::New, Cause::OtherNow, Cause::OtherBefore, Cause::MemoryWent, Cause::SameFrame, Cause::OutSoon, Cause::OutLate].map(Cause::index));
        seen.sort_unstable();
        assert_eq!(seen, (0..COUNTS.len()).collect::<Vec<_>>());
        // Records differ in few bits: about one in 16 is followed, spread over the places.
        let followed: Vec<u64> = (0..160_000u64).map(|i| 0x4000_0000_0000_0000 | i << 8).filter(|&k| mixed(k) >> 60 == 0).collect();
        assert!((8_000..12_000).contains(&followed.len()), "{}", followed.len());
        let places: std::collections::HashSet<usize> = followed.iter().map(|&k| place_and_tag(k).0).collect();
        assert!(places.len() > followed.len() * 8 / 10, "{} places", places.len());
    }
}
