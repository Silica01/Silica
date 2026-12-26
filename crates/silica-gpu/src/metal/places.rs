//! `SILICA_METAL_DIRECT_PLACES` (off unless set; 1 entries, 2 memory, 3 both; `alt` goes through the four from one frame
//! summary to the next, to compare them in one run): what the heap slots' writing looks up most has a place worked out
//! from its address, read by every thread with no lock and no search: the entry made of a buffer view's record
//! (`crate::descriptor::metal`), and the wrap that holds an address (`super::memory::translate`).
//!
//! What a place says is of one wrap and holds while that wrap is in [`LIVE`]. A wrap goes only with
//! `super::memory::BUILDING` held for writing, so a reader or writer that holds it for reading never sees one go.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering, fence};

/// Which of the two are on now: bit 0 entries, bit 1 memory.
static NOW: AtomicU8 = AtomicU8::new(0);

/// The value set, and whether the sides alternate.
fn mode() -> (u8, bool) {
    static MODE: OnceLock<(u8, bool)> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse(&std::env::var("SILICA_METAL_DIRECT_PLACES").unwrap_or_default());
        NOW.store(mode.0, Ordering::Relaxed);
        if mode != (0, false) {
            tracing::info!(entries = mode.0 & 1 != 0, memory = mode.0 & 2 != 0, alternating = mode.1, "SILICA_METAL_DIRECT_PLACES: places worked out from the address");
        }
        mode
    })
}

fn parse(v: &str) -> (u8, bool) {
    match v.trim() {
        "alt" => (0, true),
        v => (v.parse::<u8>().ok().filter(|&n| n <= 3).unwrap_or(0), false),
    }
}

pub(crate) fn entries_on() -> bool {
    mode();
    NOW.load(Ordering::Relaxed) & 1 != 0
}

fn memory_on() -> bool {
    mode();
    NOW.load(Ordering::Relaxed) & 2 != 0
}

/// At the frame summary: the side the window ran on (`None`: never on), and the next one's.
pub(crate) fn window_ended() -> Option<u8> {
    let (set, alternates) = mode();
    let ran = NOW.load(Ordering::Relaxed);
    if alternates {
        // 0, 1, 3, 2: one of the two changes at a time.
        NOW.store([1, 3, 0, 2][usize::from(ran & 3)], Ordering::Relaxed);
    }
    (alternates || set != 0).then_some(ran)
}

/// Wraps something is kept of, each at its id's place. An id is never given again; one whose place another took counts
/// as gone.
static LIVE: [AtomicU64; 1 << 17] = [const { AtomicU64::new(0) }; 1 << 17];

fn live(wrap_id: u64) -> &'static AtomicU64 {
    &LIVE[wrap_id as usize & (LIVE.len() - 1)]
}

fn is_live(wrap_id: u64) -> bool {
    wrap_id != 0 && live(wrap_id).load(Ordering::Acquire) == wrap_id
}

/// Wrap `wrap_id` goes (`BUILDING` held for writing).
pub(crate) fn wrap_gone(wrap_id: u64) {
    _ = live(wrap_id).compare_exchange(wrap_id, 0, Ordering::AcqRel, Ordering::Relaxed);
}

/// `N` words that belong together: a reader takes them whole or not at all.
struct Words<const N: usize> {
    /// Odd while they are written.
    turn: AtomicU64,
    words: [AtomicU64; N],
}

impl<const N: usize> Words<N> {
    const EMPTY: Self = Self { turn: AtomicU64::new(0), words: [const { AtomicU64::new(0) }; N] };

    /// The words, if the first is `first`.
    fn read(&self, first: u64) -> Option<[u64; N]> {
        let turn = self.turn.load(Ordering::Acquire);
        if turn & 1 != 0 || self.words[0].load(Ordering::Relaxed) != first {
            return None;
        }
        let words = self.words.each_ref().map(|w| w.load(Ordering::Relaxed));
        fence(Ordering::Acquire);
        (self.turn.load(Ordering::Relaxed) == turn && words[0] == first).then_some(words)
    }

    /// Writes them, unless another thread is at it.
    fn write(&self, words: [u64; N]) -> bool {
        let turn = self.turn.load(Ordering::Relaxed);
        if turn & 1 != 0 || self.turn.compare_exchange(turn, turn + 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
            return false;
        }
        fence(Ordering::Release);
        for (to, w) in self.words.iter().zip(words) {
            to.store(w, Ordering::Relaxed);
        }
        self.turn.store(turn + 2, Ordering::Release);
        true
    }
}

fn mixed(key: u64) -> u64 {
    let h = key.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (h ^ h >> 32).wrapping_mul(0xd6e8_feb8_6659_fd93)
}

/// Words an entry's place holds: its record first, its wrap's id second, the rest the caller's.
pub(crate) const ENTRY_WORDS: usize = 13;

/// An entry's place: one cache line of the M chips.
#[repr(align(128))]
struct EntryPlace {
    words: Words<ENTRY_WORDS>,
    /// The frame it was last used in.
    used: AtomicU64,
}

const ENTRY_PLACES: usize = 1 << 16;
static ENTRIES: [EntryPlace; ENTRY_PLACES] = [const { EntryPlace { words: Words::EMPTY, used: AtomicU64::new(0) } }; ENTRY_PLACES];

/// The two places record `key` may have.
fn entry_places(key: u64) -> [&'static EntryPlace; 2] {
    let at = mixed(key) as usize >> 20 & (ENTRY_PLACES - 1);
    [&ENTRIES[at], &ENTRIES[at ^ 1]]
}

/// The entry kept of record `key`, if its wrap is there still. `BUILDING` is held for reading.
pub(crate) fn entry(key: u64, frame: u64) -> Option<[u64; ENTRY_WORDS]> {
    for p in entry_places(key) {
        if let Some(words) = p.words.read(key) {
            if !is_live(words[1]) {
                return None;
            }
            if p.used.load(Ordering::Relaxed) != frame {
                p.used.store(frame, Ordering::Relaxed);
            }
            return Some(words);
        }
    }
    None
}

/// Keeps an entry whose wrap is there now (`BUILDING` held for reading since it was made), in place of an older one of
/// its record, of one whose wrap went, or of the one not used for longer.
pub(crate) fn keep_entry(words: [u64; ENTRY_WORDS], frame: u64) {
    let [a, b] = entry_places(words[0]);
    let worth = |p: &EntryPlace| {
        let [key, wrap] = [0, 1].map(|i: usize| p.words.words[i].load(Ordering::Relaxed));
        if key == words[0] { 0 } else if !is_live(wrap) { 1 } else { 2 + p.used.load(Ordering::Relaxed) }
    };
    let p = if worth(b) < worth(a) { b } else { a };
    live(words[1]).store(words[1], Ordering::Release);
    if p.words.write(words) {
        p.used.store(frame, Ordering::Relaxed);
    }
}

/// A wrap as [`super::memory`] places addresses in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) base_offset: u64,
    pub(crate) base_gpu: u64,
    pub(crate) handle: u64,
    pub(crate) id: Option<u32>,
    pub(crate) wrap_id: u64,
}

/// First the number of the 64 KiB page asked for, then start, length and id, offset, GPU address, handle, wrap id.
#[repr(align(64))]
struct HeldPlace(Words<7>);

const HELD_PLACES: usize = 1 << 16;
static HELD: [HeldPlace; HELD_PLACES] = [const { HeldPlace(Words::EMPTY) }; HELD_PLACES];

/// The place of the page `va` is in: neighbours have neighbouring places.
fn held_place(va: u64) -> (&'static HeldPlace, u64) {
    let page = va >> 16;
    (&HELD[(page ^ page >> 16) as usize & (HELD_PLACES - 1)], page)
}

/// The wrap that holds `[va, end)`, if its place says so. `BUILDING` is held for reading.
pub(crate) fn held(va: u64, end: u64) -> Option<Held> {
    if !memory_on() {
        return None;
    }
    let (place, page) = held_place(va);
    let [_, start, len_id, base_offset, base_gpu, handle, wrap_id] = place.0.read(page)?;
    let h = Held { start, end: start + (len_id >> 32), base_offset, base_gpu, handle, id: (len_id as u32).checked_sub(1), wrap_id };
    (va >= h.start && end <= h.end && is_live(wrap_id)).then_some(h)
}

/// Keeps `h` for the page of `va`, an address in it. `BUILDING` is held for reading since it was found.
pub(crate) fn keep_held(va: u64, h: &Held) {
    let id = h.id.map_or(Some(0), |id| id.checked_add(1));
    let (Some(id), Ok(len)) = (id, u32::try_from(h.end - h.start)) else { return };
    if !memory_on() {
        return;
    }
    let (place, page) = held_place(va);
    live(h.wrap_id).store(h.wrap_id, Ordering::Release);
    place.0.write([page, h.start, u64::from(len) << 32 | u64::from(id), h.base_offset, h.base_gpu, h.handle, h.wrap_id]);
}

#[cfg(test)]
pub(crate) fn side_for_test(side: u8) {
    mode();
    NOW.store(side, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads() {
        assert_eq!(["", "0", "1", "3", "4", "alt", "x"].map(parse), [(0, false), (0, false), (1, false), (3, false), (0, false), (0, true), (0, false)]);
        assert_eq!((std::mem::size_of::<EntryPlace>(), std::mem::size_of::<HeldPlace>()), (128, 64));
    }

    #[test]
    fn an_entry_is_found_until_its_wrap_goes() {
        // Ids and keys no other test has.
        let words = |key: u64, wrap: u64| std::array::from_fn(|i| [key, wrap].get(i).copied().unwrap_or(key + i as u64));
        let (key, wrap) = (0x4111_0000_0000_0001, (1 << 40) + 5);
        assert_eq!(entry(key, 1), None);
        keep_entry(words(key, wrap), 1);
        assert_eq!(entry(key, 2), Some(words(key, wrap)));
        wrap_gone(wrap + LIVE.len() as u64);
        assert!(entry(key, 2).is_some(), "another wrap of the same place went");
        wrap_gone(wrap);
        assert_eq!(entry(key, 3), None);
        keep_entry(words(key, wrap + 1), 3);
        assert_eq!(entry(key, 3), Some(words(key, wrap + 1)), "made again of another wrap");
    }

    #[test]
    fn of_two_at_a_place_the_one_in_use_stays() {
        let same: Vec<u64> = (0x4222_0000_0000_0000u64..).filter(|&k| mixed(k) as usize >> 20 & (ENTRY_PLACES - 1) & !1 == 777 << 1).take(3).collect();
        let words = |key: u64| std::array::from_fn(|i| [key, (1 << 41) + 9].get(i).copied().unwrap_or(1));
        keep_entry(words(same[0]), 10);
        keep_entry(words(same[1]), 11);
        assert!(entry(same[0], 12).is_some() && entry(same[1], 11).is_some());
        keep_entry(words(same[2]), 13);
        assert_eq!(same.iter().map(|&k| entry(k, 13).is_some()).collect::<Vec<_>>(), [true, false, true]);
    }

    /// Writers and readers at one place at once: what is read is always one writer's whole.
    #[test]
    fn words_are_read_whole() {
        static W: Words<13> = Words::EMPTY;
        let done = std::sync::atomic::AtomicBool::new(false);
        let reads = AtomicU64::new(0);
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        if let Some(w) = W.read(7) {
                            assert!(w[2..].iter().all(|&x| x == w[1]), "{w:?}");
                            reads.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                });
            }
            let writers: Vec<_> = (0..2u64).map(|t| s.spawn(move || (0..200_000u64).for_each(|i| _ = W.write(std::array::from_fn(|k| if k == 0 { 7 } else { i << 1 | t }))))).collect();
            writers.into_iter().for_each(|w| w.join().expect("a writer"));
            while reads.load(Ordering::Relaxed) == 0 {
                std::hint::spin_loop();
            }
            done.store(true, Ordering::Relaxed);
        });
    }
}
