//! What the arena's committed memory holds (`SILICA_ARENA_COUNT=1`, off unless set): a line every 30 s or so. A step of
//! 32 MiB is memory whole while one page of it is handed out, and the GPU's half stays in memory all the time, so it says
//! how much of that is handed out, how much would go back with smaller steps, and how much holds only textures whose
//! levels lie in textures of Metal's by now.

use super::{ARENA, PAGE, State, shown_at};
use std::panic::Location;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// Which lookup handed each page of the arena to GPU work first since its hand-out: its number in [`WHO`] and 1, 0 for
/// none; [`EARLIER`] for a lookup of what lay there before, in the same piece.
static LOOKED: OnceLock<Box<[AtomicU8]>> = OnceLock::new();
static WHO: Mutex<Vec<Who>> = Mutex::new(Vec::new());
const EARLIER: u8 = 255;

/// Who looked memory up: a place in the code, or a heap slot's buffer view, by its [`VIEWS`].
#[derive(Clone, Copy, PartialEq)]
enum Who {
    At(&'static Location<'static>),
    View(usize),
}

impl std::fmt::Display for Who {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Who::At(w) => write!(f, "{}:{}", w.file().rsplit(['/', '\\']).next().unwrap_or(""), w.line()),
            Who::View(i) => f.write_str(VIEWS[*i]),
        }
    }
}

/// The buffer views heap slots are made of: the slot written by the title or made again after its wrap went, and whether
/// the page had the same view before it was handed out last (then the view is of what lay there before).
const VIEWS: [&str; 4] = ["new view", "new view as before the hand-out", "slot again", "slot again as before the hand-out"];
/// The bit of a lookup that is no view's, after those of [`VIEWS`].
const OTHER: u8 = 1 << 4;
/// The page held nothing but copied levels at the last line.
const HELD: u8 = 1 << 7;
/// For each page [`HELD`], and what looked it up since that line: a bit for each of [`VIEWS`], and [`OTHER`].
static SINCE: OnceLock<Box<[AtomicU8]>> = OnceLock::new();
/// The views of each page, two bits of 256 for each: those since its hand-out, and those before it.
static SEEN: OnceLock<Box<[[AtomicU64; 8]]>> = OnceLock::new();
/// Some new views of pages [`HELD`]: address and bytes.
static SOME: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

fn since() -> &'static [AtomicU8] {
    SINCE.get_or_init(|| (0..ARENA[1].load(Relaxed) / PAGE).map(|_| AtomicU8::new(0)).collect())
}

fn seen() -> &'static [[AtomicU64; 8]] {
    SEEN.get_or_init(|| (0..ARENA[1].load(Relaxed) / PAGE).map(|_| [const { AtomicU64::new(0) }; 8]).collect())
}

/// The two bits of a view of `len` bytes at `at`, as (word, bit).
fn view_bits(at: usize, len: usize) -> [(usize, u64); 2] {
    let h = (at as u64 ^ (len as u64).rotate_left(40)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    [h >> 56, h >> 48 & 255].map(|b| ((b >> 6) as usize, 1 << (b & 63)))
}

/// Notes the view in its page's bits; whether the page had it before its last hand-out.
fn note_view(page: &[AtomicU64; 8], at: usize, len: usize) -> bool {
    let bits = view_bits(at, len);
    for (w, b) in bits {
        page[w].fetch_or(b, Relaxed);
    }
    bits.iter().all(|&(w, b)| page[4 + w].load(Relaxed) & b != 0)
}

/// The page is handed out: its views are those before. With none since the last time those from before that are kept.
fn views_before(page: &[AtomicU64; 8]) {
    let now: [u64; 4] = std::array::from_fn(|i| page[i].swap(0, Relaxed));
    if now != [0; 4] {
        (0..4).for_each(|i| page[4 + i].store(now[i], Relaxed));
    }
}

/// A heap slot gets a view of `len` bytes at `va`, `again` where its wrap went before.
pub(super) fn viewed(va: usize, len: usize, again: bool) {
    let Some(first) = page_of(va) else { return };
    let n = (va % PAGE + len.max(1)).div_ceil(PAGE);
    let Some(page) = seen().get(first) else { return };
    let class = usize::from(again) * 2 + usize::from(note_view(page, va, len));
    first_by(first, n, Who::View(class));
    if since_by(first, n, 1 << class) && class == 0 {
        let mut some = SOME.lock().unwrap_or_else(|e| e.into_inner());
        if some.len() < 6 {
            some.push((va, len));
        }
    }
}

/// Notes `bit` for the pages [`HELD`] of the `n` from `first`; whether one had it not yet.
fn since_by(first: usize, n: usize, bit: u8) -> bool {
    let mut fresh = false;
    for p in since().iter().skip(first).take(n) {
        let old = p.load(Relaxed);
        if old & HELD != 0 && old & bit == 0 {
            p.fetch_or(bit, Relaxed);
            fresh = true;
        }
    }
    fresh
}

fn looked() -> &'static [AtomicU8] {
    LOOKED.get_or_init(|| (0..ARENA[1].load(Relaxed) / PAGE).map(|_| AtomicU8::new(0)).collect())
}

/// The arena's page of `va`, in either window.
fn page_of(va: usize) -> Option<usize> {
    let (base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    let inside = |at: usize| (base..base + size).contains(&at).then(|| (at - base) / PAGE);
    inside(va).or_else(|| shown_at(va)[1].and_then(inside))
}

pub(super) fn looked_up(va: usize, len: usize, who: &'static Location<'static>) {
    let Some(first) = page_of(va) else { return };
    let n = (va % PAGE + len.max(1)).div_ceil(PAGE);
    first_by(first, n, Who::At(who));
    // The lookups of heap slots are told as views ([`viewed`]).
    if !who.file().replace('\\', "/").ends_with("descriptor/metal.rs") {
        since_by(first, n, OTHER);
    }
}

/// `who` looks up the `n` pages from `first`: noted where nobody did since their hand-out.
fn first_by(first: usize, n: usize, who: Who) {
    for page in looked().iter().skip(first).take(n) {
        if matches!(page.load(Relaxed), 0 | EARLIER) {
            let mut all = WHO.lock().unwrap_or_else(|e| e.into_inner());
            let i = all.iter().position(|w| *w == who).unwrap_or_else(|| {
                all.push(who);
                all.len() - 1
            });
            page.store(i.min(EARLIER as usize - 2) as u8 + 1, Relaxed);
        }
    }
}

/// `pages` pages from `page` are handed out: what was looked up there is gone.
pub(super) fn handed_out(page: u32, pages: u32) {
    if on() {
        for p in looked().iter().skip(page as usize).take(pages as usize) {
            if p.load(Relaxed) != 0 {
                p.store(EARLIER, Relaxed);
            }
        }
        since().iter().skip(page as usize).take(pages as usize).for_each(|p| p.store(0, Relaxed));
        seen().iter().skip(page as usize).take(pages as usize).for_each(views_before);
    }
}

/// A new piece lies at `[at, at + len)`.
pub(super) fn fresh(at: usize, len: usize) {
    if let Some(first) = page_of(at) {
        looked().iter().skip(first).take(len / PAGE).for_each(|p| p.store(0, Relaxed));
    }
}

const LIVE: u8 = 1;
/// A level that was copied to a Metal texture lies there.
const COPIED: u8 = 2;
/// A level of a known texture that was not copied (not looked at yet) lies there.
const WAITING: u8 = 4;
/// Committed: there is memory for it.
const COMMITTED: u8 = 8;
/// Past the chunk of a block, in the pages its power of two takes.
const TAIL: u8 = 16;

/// Pages of the parts whose giving back is counted: 1 to 32 MiB.
const PARTS: [usize; 6] = [16, 32, 64, 128, 256, 512];

#[derive(Default, Debug, PartialEq, Clone)]
pub(super) struct Half {
    /// All in pages of 64 KiB.
    committed: usize,
    live: usize,
    /// Handed-out pages that hold copied levels alone; copied and waiting ones; waiting ones alone. The rest is no texture.
    copied: usize,
    mixed: usize,
    waiting: usize,
    /// Committed, handed out to nobody, and kept from others by a block's power of two (with `SILICA_ARENA_TAILS=1`
    /// only by blocks larger than 2 MiB).
    tails: usize,
    /// By part size: pages in parts with nothing handed out.
    empty: [usize; PARTS.len()],
    /// By part size: pages in parts with something handed out, and nothing but copied levels.
    only_copied: [usize; PARTS.len()],
}

/// Why a piece of the GPU's half is in the GPU's memory: it is not; only because its pages were named for what lay there
/// before; something asked for a page of it since it was made; a lookup handed it to GPU work.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Why {
    Not,
    NamedBefore,
    Asked,
    LookedUp,
}

/// The pieces of one [`Why`], in pages of 64 KiB.
#[derive(Default, Debug, PartialEq, Clone, Copy)]
struct Reason {
    committed: usize,
    /// Handed-out pages with copied levels alone, and all others handed out.
    copied: usize,
    other: usize,
    /// All pages of the pieces that hold nothing but copied levels.
    only_copied: usize,
}

/// What is handed out, taken under the allocator's lock.
pub(super) struct Taken {
    base: usize,
    half: usize,
    pages: Vec<u8>,
    /// The pieces of the GPU's half: first page, pages, and why they are in the GPU's memory.
    pieces: Vec<(usize, usize, Why)>,
}

pub(super) fn take(s: &State) -> Taken {
    let mut pages = vec![0u8; s.pages as usize];
    let blocks = s.blocks.iter().map(|(&page, b)| (page, b.committed));
    let small = s.small.keys().map(|&page| (page, 1));
    let resting = s.resting.iter().map(|&(page, _, committed)| (page, committed));
    for (page, n) in blocks.chain(small).chain(resting) {
        let from = page as usize;
        let to = (from + n as usize).min(pages.len());
        pages[from.min(to)..to].fill(LIVE);
    }
    for (&page, b) in &s.blocks {
        let (from, to) = ((page + b.committed) as usize, (page + s.held(b.order as usize, b.committed)) as usize);
        let to = to.min(pages.len());
        pages[from.min(to)..to].iter_mut().for_each(|p| *p |= TAIL);
    }
    let mut pieces = Vec::new();
    for (&first, p) in &s.pieces {
        let (at, len) = s.piece_range(first, p.steps);
        let from = (at - s.base) / PAGE;
        pages[from..from + len / PAGE].iter_mut().for_each(|p| *p |= COMMITTED);
        if first * s.grain >= s.half {
            pieces.push((from, len / PAGE, super::why_resident(at, len)));
        }
    }
    Taken { base: s.base, half: s.half as usize, pages, pieces }
}

impl Taken {
    /// Notes a texture's level, the bytes `[from, to)` of memory.
    pub(super) fn level(&mut self, from: usize, to: usize, copied: bool) {
        let end = self.base + self.pages.len() * PAGE;
        let (from, to) = (from.max(self.base), to.min(end));
        if from < to {
            let to = (to - self.base).div_ceil(PAGE);
            self.pages[(from - self.base) / PAGE..to].iter_mut().for_each(|p| *p |= if copied { COPIED } else { WAITING });
        }
    }

    /// The pieces of the GPU's half by [`Why`].
    fn reasons(&self) -> [Reason; 4] {
        let mut all = [Reason::default(); 4];
        for &(from, n, why) in &self.pieces {
            let live = || self.pages[from..from + n].iter().filter(|&&p| p & LIVE != 0);
            let copied = live().filter(|&&p| p & (COPIED | WAITING) == COPIED).count();
            let other = live().count() - copied;
            let r = &mut all[why as usize];
            r.committed += n;
            r.copied += copied;
            r.other += other;
            r.only_copied += if copied > 0 && other == 0 { n } else { 0 };
        }
        all
    }

    /// Of the pieces a lookup brought in that hold nothing but copied levels, in pages: those where a lookup met one of
    /// the textures themselves, and those where only something gone since was looked up. Then by who looked first: the
    /// pages of copied levels and the others it met.
    fn lookups(&self, looked: impl Fn(usize) -> u8) -> ([usize; 2], Vec<[usize; 2]>) {
        let (mut alone, mut by) = ([0; 2], vec![[0; 2]; EARLIER as usize]);
        for &(from, n, _) in self.pieces.iter().filter(|p| p.2 == Why::LookedUp) {
            let (mut copied, mut other, mut met) = (0, 0, false);
            for i in (from..from + n).filter(|&i| self.pages[i] & LIVE != 0) {
                let is_copied = self.pages[i] & (COPIED | WAITING) == COPIED;
                *(if is_copied { &mut copied } else { &mut other }) += 1;
                if let who @ 1..EARLIER = looked(i) {
                    by[who as usize - 1][usize::from(!is_copied)] += 1;
                    met |= is_copied;
                }
            }
            if copied > 0 && other == 0 {
                alone[usize::from(!met)] += n;
            }
        }
        (alone, by)
    }

    /// What looked at the textures since the last line, by the pages' [`SINCE`], in pages: those of copied levels then and
    /// now; of them those with each of [`VIEWS`], with another lookup, and with none. Then of the pieces of copied
    /// textures alone in the GPU's memory: all, and those nothing looked at since.
    fn looks(&self, since: impl Fn(usize) -> u8) -> ([usize; 7], [usize; 2]) {
        let is_copied = |i: usize| self.pages[i] & (LIVE | COPIED | WAITING) == LIVE | COPIED;
        let (mut by, mut pieces) = ([0; 7], [0; 2]);
        for s in (0..self.pages.len()).filter(|&i| is_copied(i)).map(&since).filter(|s| s & HELD != 0) {
            by[0] += 1;
            (0..5).filter(|b| s >> b & 1 != 0).for_each(|b| by[1 + b] += 1);
            by[6] += usize::from(s == HELD);
        }
        for &(from, n, _) in self.pieces.iter().filter(|p| p.2 != Why::Not) {
            let live = || (from..from + n).filter(|&i| self.pages[i] & LIVE != 0);
            if live().count() > 0 && live().all(is_copied) {
                pieces[0] += n;
                pieces[1] += if live().all(|i| since(i) == HELD) { n } else { 0 };
            }
        }
        (by, pieces)
    }

    /// The CPU's half and the GPU's.
    fn halves(&self) -> [Half; 2] {
        let (cpu, gpu) = self.pages.split_at(self.half);
        [cpu, gpu].map(|pages| {
            let mut h = Half::default();
            // 32 MiB at a time, most of which have nothing.
            let blocks = || pages.chunks(PARTS[PARTS.len() - 1]).filter(|b| b.iter().any(|p| p & COMMITTED != 0));
            for &p in blocks().flatten().filter(|&&p| p & COMMITTED != 0) {
                h.committed += 1;
                h.live += usize::from(p & LIVE != 0);
                h.tails += usize::from(p & (LIVE | TAIL) == TAIL);
                match (p & LIVE != 0, p & COPIED != 0, p & WAITING != 0) {
                    (true, true, false) => h.copied += 1,
                    (true, true, true) => h.mixed += 1,
                    (true, false, true) => h.waiting += 1,
                    _ => {}
                }
            }
            for (i, &n) in PARTS.iter().enumerate() {
                for part in blocks().flat_map(|b| b.chunks(n)) {
                    let there = part.iter().filter(|&&p| p & COMMITTED != 0).count();
                    if part.iter().all(|p| p & LIVE == 0) {
                        h.empty[i] += there;
                    } else if part.iter().all(|p| p & LIVE == 0 || p & (COPIED | WAITING) == COPIED) {
                        h.only_copied[i] += there;
                    }
                }
            }
            h
        })
    }
}

pub(super) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("SILICA_ARENA_COUNT").is_ok_and(|v| v.trim() == "1"))
}

/// One line for each half.
pub(super) fn say(t: &Taken) {
    let mb = |pages: usize| (pages * PAGE) >> 20;
    for (name, h) in ["CPU", "GPU"].iter().zip(t.halves()) {
        tracing::info!(
            half = name,
            committed_mib = mb(h.committed),
            handed_out_mib = mb(h.live),
            tails_mib = mb(h.tails),
            copied_mib = mb(h.copied),
            copied_and_waiting_mib = mb(h.mixed),
            waiting_mib = mb(h.waiting),
            no_texture_mib = mb(h.live - h.copied - h.mixed - h.waiting),
            empty_by_1_2_4_8_16_32_mib = ?h.empty.map(mb),
            only_copied_by_1_2_4_8_16_32_mib = ?h.only_copied.map(mb),
            "streamed memory: what the arena's steps hold (SILICA_ARENA_COUNT)"
        );
    }
    let (alone, by) = t.lookups(|page| looked()[page].load(Relaxed));
    let who = WHO.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut by: Vec<_> = who.iter().zip(by).filter(|(_, n)| n[0] + n[1] > 0).collect();
    by.sort_by_key(|(_, n)| std::cmp::Reverse(n[0]));
    let by: Vec<String> = by
        .iter()
        .map(|(w, n)| format!("{w} {} / {}", mb(n[0]), mb(n[1])))
        .collect();
    tracing::info!(
        texture_itself = mb(alone[0]),
        something_gone = mb(alone[1]),
        "streamed memory: what brought the pieces of copied textures alone in, MiB; first lookup, MiB of copied textures / of \
         others: {}",
        by.join(", ")
    );
    let (by, pieces) = t.looks(|page| since()[page].load(Relaxed));
    let by = by.map(mb);
    tracing::info!(
        still = by[0],
        new_view = by[1],
        new_as_before = by[2],
        again = by[3],
        again_as_before = by[4],
        other_lookup = by[5],
        none = by[6],
        pieces = ?pieces.map(mb),
        some_new = ?std::mem::take(&mut *SOME.lock().unwrap_or_else(|e| e.into_inner())),
        "streamed memory: what looked at the copied textures of the last line since, MiB; pieces of textures alone in the GPU's \
         memory, and those nothing looked at"
    );
    for (p, page) in since().iter().zip(&t.pages) {
        p.store(if page & (LIVE | COPIED | WAITING) == LIVE | COPIED { HELD } else { 0 }, Relaxed);
    }
    let r = t.reasons().map(|r| [r.committed, r.copied, r.other, r.only_copied].map(mb));
    tracing::info!(
        not_there = ?r[0],
        named_before = ?r[1],
        asked_since = ?r[2],
        looked_up = ?r[3],
        "streamed memory: why the GPU's half is in the GPU's memory, MiB of pieces: committed, holding copied textures, \
         holding others, pieces of copied textures alone"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_counted_by_what_they_hold() {
        let step = 512;
        let base = 0x10_0000_0000;
        // Two steps in each half, the last one not committed.
        let mut t = Taken { base, half: 2 * step, pages: vec![COMMITTED; 4 * step], pieces: Vec::new() };
        t.pieces = vec![(2 * step, 18, Why::NamedBefore), (2 * step + 18, step - 18, Why::Asked), (3 * step, step, Why::Not)];
        t.pages[3 * step..].fill(0);
        t.pages[..10].fill(LIVE | COMMITTED);
        t.pages[2 * step..2 * step + 40].fill(LIVE | COMMITTED);
        t.pages[2 * step + 40..2 * step + 44].fill(TAIL | COMMITTED);
        t.pages[3 * step..3 * step + 5].fill(LIVE);
        let gpu = base + 2 * step * PAGE;
        // A level over 20 pages (its last page in part), one not copied over two, one outside the arena.
        t.level(gpu, gpu + 19 * PAGE + 1, true);
        t.level(gpu + 18 * PAGE, gpu + 20 * PAGE, false);
        t.level(0x1000, 0x2000, true);
        t.level(base + 4 * step * PAGE - PAGE, base + 9 * step * PAGE, true);
        let [cpu, gpu] = t.halves();
        assert_eq!((cpu.committed, cpu.live, cpu.copied), (2 * step, 10, 0));
        assert_eq!(cpu.empty, [2 * step - 16, 2 * step - 32, 2 * step - 64, 2 * step - 128, 2 * step - 256, step]);
        assert_eq!((gpu.committed, gpu.live, gpu.copied, gpu.mixed, gpu.waiting), (step, 40, 18, 2, 0));
        assert_eq!((cpu.tails, gpu.tails), (0, 4));
        let reason = |committed, copied, other, only_copied| Reason { committed, copied, other, only_copied };
        assert_eq!(t.reasons(), [reason(step, 0, 5, 0), reason(18, 18, 0, 18), reason(step - 18, 0, 22, 0), Reason::default()]);
        // Of two looked-up pieces of textures alone one was met itself, in the other something gone since.
        let mut l = Taken { base, half: 0, pages: vec![LIVE | COPIED; 96], pieces: Vec::new() };
        l.pages[70] = LIVE;
        l.pieces = vec![(0, 32, Why::LookedUp), (32, 32, Why::LookedUp), (64, 32, Why::LookedUp), (0, 32, Why::Asked)];
        let (alone, by) = l.lookups(|page| [(3, 1), (40, EARLIER), (70, 2), (71, 2)].iter().find(|p| p.0 == page).map_or(0, |p| p.1));
        assert_eq!((alone, &by[..3]), ([32, 32], &[[1, 0], [1, 1], [0, 0]][..]));
        // The first piece had a new view and a slot made again, the second nothing, the third holds no texture alone.
        let now = [(0, HELD | 1), (1, HELD | 1 << 3 | OTHER), (2, 0)];
        let (by, pieces) = l.looks(|page| now.iter().find(|p| p.0 == page).map_or(HELD, |p| p.1));
        assert_eq!((by, pieces), ([94, 1, 0, 0, 1, 1, 92], [96, 32]));
        // A view is one from before only once its page was handed out since.
        let page = [const { AtomicU64::new(0) }; 8];
        assert!(!note_view(&page, 0x1000, 64) && !note_view(&page, 0x1000, 64));
        views_before(&page);
        assert!(!note_view(&page, 0x2000, 64) && note_view(&page, 0x1000, 64));
        views_before(&page);
        views_before(&page);
        assert!(note_view(&page, 0x2000, 64), "a hand-out without a view keeps them");
        assert_eq!(gpu.empty, [step - 48, step - 64, step - 64, step - 128, step - 256, 0]);
        assert_eq!(gpu.only_copied, [16, 0, 0, 0, 0, 0]);
    }
}
