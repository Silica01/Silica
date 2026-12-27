//! mac (`SILICA_METAL_ONE_ADDRESS`, on unless 0): a buffer of the title's that the GPU writes has one GPU address.
//!
//! A title buffer may lie over several wraps (`super::memory`): over the edge between two steps of a large commit, or over
//! physical pages that do not follow each other in their section. A view of all of it then got a buffer of its own over them
//! (a span) while a view of a part, the page tables and most root views went by the wraps: the same memory under two GPU
//! addresses. The GPU's caches go by the address. What was written under one is read old under the other until some 4 MiB of
//! other work have gone through, and of two writes close to each other the first may end up in memory over the second
//! (measured on an M5, with Metal 3 and Metal 4 alike: every word of the one, up to 46 % of the other; no barrier helps but
//! Metal 4's for aliased resources). A title that writes the arguments of a dispatch through a view of its whole heap and
//! dispatches two commands later read the arguments of the frame before.
//!
//! So such a buffer gets a wrap of its own when it is made, or when its memory is mapped, whichever comes later and before
//! anything has used it (`super::memory::one_wrap`): the wraps around it end where it begins and begin again where it ends.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Instant;

use super::memory::{One, one_wrap};

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::on() && std::env::var_os("SILICA_METAL_ONE_ADDRESS").is_none_or(|v| v != "0"))
}

/// The title's buffers by address and object: where they end, and whether the GPU may write them through a view.
static BUFFERS: RwLock<BTreeMap<(u64, usize), (u64, bool)>> = RwLock::new(BTreeMap::new());
/// The longest of them so far: one starting further below an address does not reach it.
static LONGEST: AtomicU64 = AtomicU64::new(0);
/// Shorter ones that the GPU does not write are left out: they lie in one 64 KiB page or two.
const LEAST: u64 = 64 << 10;
/// Longer ones are left as they are.
pub(crate) const MOST: u64 = 256 << 20;

/// The title made buffer `object` of `len` bytes at `start`; `written`: the GPU may write it through a view.
pub(crate) fn made(object: usize, start: u64, len: u64, written: bool) {
    if !on() || len == 0 || (len < LEAST && !written) {
        return;
    }
    let began = Instant::now();
    if len <= MOST {
        LONGEST.fetch_max(len, Relaxed);
        BUFFERS.write().unwrap_or_else(|e| e.into_inner()).insert((start, object), (start + len, written));
    }
    give("made", start, start + len, written);
    COUNTS[4].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
}

/// The title released it.
pub(crate) fn gone(object: usize, start: u64) {
    if on() {
        BUFFERS.write().unwrap_or_else(|e| e.into_inner()).remove(&(start, object));
    }
}

/// The title's memory `[at, at + len)` was mapped or committed just now: the buffers made there before get theirs.
pub(crate) fn mapped(at: usize, len: usize) {
    if !on() || len == 0 {
        return;
    }
    let began = Instant::now();
    let (from, to) = (at as u64, (at + len) as u64);
    let over: Vec<(u64, u64, bool)> = BUFFERS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .range((from.saturating_sub(LONGEST.load(Relaxed)), 0)..(to, 0))
        .filter(|(_, b)| b.0 > from)
        .map(|(k, b)| (k.0, b.0, b.1))
        .collect();
    for (start, end, written) in over {
        give("mapped", start, end, written);
    }
    COUNTS[4].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
}

/// Found so far: buffers given a wrap of their own, their bytes, those left as they are though the GPU may write them, and
/// buffers over an edge between two commits' steps that it does not write; and the time all of this took, in ns.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// They, for the frame summary, if they are others than at the last call.
pub(crate) fn changed() -> Option<[u64; 5]> {
    static LAST: Mutex<[u64; 5]> = Mutex::new([0; 5]);
    let now = std::array::from_fn(|i| COUNTS[i].load(Relaxed));
    (std::mem::replace(&mut *LAST.lock().unwrap_or_else(|e| e.into_inner()), now) != now).then_some(now)
}

fn give(when: &str, start: u64, end: u64, written: bool) {
    // A buffer the GPU only reads is left where it lies over an edge between buffers of ours: a wrap more for each such would
    // cost more than its second address, which does no harm.
    let began = Instant::now();
    let how = one_wrap(start as usize, end as usize, !written);
    let count = match how {
        One::Already | One::NotAll => return,
        One::Made(_, bytes, ..) => {
            COUNTS[1].fetch_add(bytes as u64, Relaxed);
            0
        }
        One::Left => 3 - usize::from(written),
    };
    let n = COUNTS[count].fetch_add(1, Relaxed) + 1;
    if let One::Made(from, bytes, wraps, slices) = how
        && (n <= 60 || n.is_power_of_two())
    {
        tracing::info!(
            n,
            when,
            written,
            ms = format_args!("{:.2}", began.elapsed().as_secs_f64() * 1e3),
            "metal one address: the title's buffer {start:#x}+{:#x} lay over {wraps} {}; it has a buffer of its own now, {from:#x}+{bytes:#x}",
            end - start,
            if slices { "views of physical pages" } else { "wraps" },
        );
    } else if how == One::Left && written && n <= 20 {
        tracing::info!(n, when, "metal one address: the title's buffer {start:#x}+{:#x} is left over several wraps", end - start);
    }
}
