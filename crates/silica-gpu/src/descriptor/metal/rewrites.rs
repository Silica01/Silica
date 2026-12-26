//! Diagnostics, `SILICA_METAL_SLOT_SAME=1` (off unless set): what a heap slot's writing changes. A slot that has its
//! record already is not written at all; these have another record, whose entry may still say the same. One record in
//! [`SAMPLE`] is looked at, told by its bits. The window's line says, in slots a frame and by how the entry was come by,
//! how many were left as they were, how many changed in part, and how many records they were of.

use super::Entry;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// One record of so many is looked at.
const SAMPLE: u64 = 16;
const PLACES: usize = 1 << 16;

/// All a slot says of its view.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Shown {
    /// The slot's record: 0 none.
    pub(super) key: u64,
    pub(super) entry: Entry,
    pub(super) words: [u32; 4],
    pub(super) stride: u32,
    pub(super) wrap: u64,
    pub(super) null_view: u64,
    pub(super) texture: usize,
    /// The GPU has yet to write its entry.
    pub(super) late: bool,
}

/// How the entry written was come by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum From {
    KeptBuffer = 0,
    KeptTexture = 1,
    Made = 2,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Change {
    /// None but the record.
    Nothing = 0,
    /// The entry is the same, something beside it is not.
    Beside = 1,
    /// The entry's address only.
    Address = 2,
    Entry = 3,
    /// The slot had no record.
    Empty = 4,
    /// The GPU writes it, or was to.
    Late = 5,
}

static COUNTS: [[AtomicU64; 6]; 3] = [const { [const { AtomicU64::new(0) }; 6] }; 3];
/// Records looked at, each once a frame.
static RECORDS: AtomicU64 = AtomicU64::new(0);
/// The frame a record was last seen in: tag (48 bits), frame (16).
static SEEN: [AtomicU64; PLACES] = [const { AtomicU64::new(0) }; PLACES];

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("SILICA_METAL_SLOT_SAME");
        if on {
            tracing::info!("SILICA_METAL_SLOT_SAME=1: heap slots written with what they had are counted, one record in {SAMPLE}");
        }
        on
    })
}

/// Whether the slots of record `key` are looked at.
pub(super) fn looks_at(key: u64) -> bool {
    on() && super::misses::mixed(key) >> 60 == 0
}

fn change(before: &Shown, after: &Shown) -> Change {
    if before.late || after.late {
        Change::Late
    } else if before.key == 0 {
        Change::Empty
    } else if (Shown { key: after.key, ..*before }) == *after {
        Change::Nothing
    } else if before.entry == after.entry {
        Change::Beside
    } else if (Entry { gpu: after.entry.gpu, ..before.entry }) == after.entry {
        Change::Address
    } else {
        Change::Entry
    }
}

/// Whether record `key` is seen for the first time in `frame`.
fn first_in(key: u64, frame: u64) -> bool {
    let h = super::misses::mixed(key);
    let now = h << 16 | (frame & 0xffff);
    SEEN[(h >> 44) as usize & (PLACES - 1)].swap(now, Relaxed) != now
}

/// A slot was written: what it showed before and shows now.
pub(super) fn written(from: From, before: &Shown, after: &Shown) {
    COUNTS[from as usize][change(before, after) as usize].fetch_add(1, Relaxed);
    if first_in(after.key, crate::frame::current()) {
        RECORDS.fetch_add(1, Relaxed);
    }
}

/// The window's line.
pub(super) fn log(frames: f64) {
    if !on() {
        return;
    }
    let a_frame = |n: u64| (n * SAMPLE) as f64 / frames.max(1.0);
    let [buffers, textures, made] = COUNTS.each_ref().map(|c| {
        let n = c.each_ref().map(|n| a_frame(n.swap(0, Relaxed)));
        n.map(|n| format!("{n:.0}")).join("/")
    });
    tracing::info!(
        kept_buffers = %buffers,
        kept_textures = %textures,
        made = %made,
        records = format_args!("{:.0}", a_frame(RECORDS.swap(0, Relaxed))),
        "metal heap slots written, a frame: nothing new/beside the entry/address only/entry/was empty/late"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_told() {
        let entry = Entry { gpu: 1, view: 2, metadata: 3 };
        let a = Shown { key: 9, entry, words: [4; 4], stride: 5, wrap: 6, null_view: 7, texture: 8, late: false };
        assert_eq!(change(&a, &Shown { key: 10, ..a }), Change::Nothing, "another record that says the same");
        for beside in [Shown { words: [4, 4, 4, 0], ..a }, Shown { stride: 0, ..a }, Shown { wrap: 0, ..a }, Shown { null_view: 0, ..a }, Shown { texture: 0, ..a }] {
            assert_eq!(change(&a, &beside), Change::Beside);
        }
        assert_eq!(change(&a, &Shown { entry: Entry { gpu: 0, ..entry }, words: [0; 4], ..a }), Change::Address);
        assert_eq!(change(&a, &Shown { entry: Entry { view: 0, ..entry }, ..a }), Change::Entry);
        assert_eq!(change(&a, &Shown { entry: Entry { metadata: 0, ..entry }, ..a }), Change::Entry);
        assert_eq!(change(&Shown { key: 0, ..a }, &a), Change::Empty);
        assert_eq!(change(&a, &Shown { late: true, ..a }), Change::Late);
        assert_eq!(change(&Shown { late: true, ..a }, &a), Change::Late);
    }

    #[test]
    fn a_record_counts_once_a_frame() {
        let key = 0x5151_0000_0000_0007;
        assert_eq!([first_in(key, 5), first_in(key, 5), first_in(key, 6), first_in(key, 6)], [true, false, true, false]);
    }
}
