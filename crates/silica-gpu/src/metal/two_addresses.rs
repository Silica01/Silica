//! `SILICA_METAL_TWO_ADDRESSES=1` (diagnostics, off unless set): title memory the GPU is given under two addresses, one
//! of them to write to. A range over two wraps is wrapped as a buffer of its own (`super::memory`, spans), and the GPU
//! does not see under one address what it wrote under another before its caches are written back: a barrier does that
//! only when it names `MTL4VisibilityOptionResourceAlias`, a new command buffer does not. With the alias pool in
//! sections of 1 MiB the title's index lists for the ray tracing came out wrong so (`super::poolheap`).
//!
//! For each 64 KiB page: how far each kind of use has the GPU's address from the title's. A line every 20 s: the pages
//! where a writer and a reader differ, by the kinds of both, and the first runs of such pages. What a heap slot names
//! counts whether or not a shader reads it, so the numbers are the most there can be.

//!
//! And by program, in the order the GPU runs them ([`ran`]): who read or wrote, under one address, bytes that another command
//! wrote under the other not long before, with the commands between them. On an M5 such a read gets old data, every word of
//! it, until some 4 MiB of other work have pushed the written lines out of the GPU's cache; then it is right. Of two writes
//! the first may end up in memory over the second. Bytes are told by where they really are, so pages that two title
//! addresses show count too.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

/// What the GPU does with an address it is given.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    UnorderedView,
    CopyTo,
    ResourceView,
    ConstantView,
    RootView,
    CopyFrom,
    Other,
    /// By an address a shader computes (`super::pages`): reads, and writes too.
    PageTable,
}
const USES: usize = 8;
const NAMES: [&str; USES] = ["unordered view", "copy to", "resource view", "constant view", "root view", "copy from", "vertices, indices, arguments", "page table"];
const WRITERS: [usize; 2] = [0, 1];

/// The distances a page was used at, by use: two at most of each (0: none).
type Page = [[u64; 2]; USES];

struct State {
    pages: HashMap<u64, Page>,
    said: Instant,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::on() && crate::switch::on("SILICA_METAL_TWO_ADDRESSES"))
}

/// The GPU is given `len` bytes of title memory at `va` as its address `gpu`.
pub(crate) fn given(how: Use, va: u64, len: u64, gpu: u64) {
    if !on() || va == 0 || gpu == 0 || len == 0 {
        return;
    }
    // Told already by this thread: nothing new.
    thread_local! {
        static TOLD: std::cell::RefCell<(u64, [(u64, u64, u64); 1024])> = const { std::cell::RefCell::new((0, [(0, 0, 0); 1024])) };
    }
    let (call, epoch) = ((va, len << 3 | how as u64, gpu), GONE.load(Relaxed));
    let again = TOLD.with(|t| {
        let mut t = t.borrow_mut();
        if t.0 != epoch {
            *t = (epoch, [(0, 0, 0); 1024]);
        }
        let place = &mut t.1[((va ^ va >> 13 ^ call.1).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 54) as usize];
        std::mem::replace(place, call) == call
    });
    if again {
        return;
    }
    let away = gpu.wrapping_sub(va);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = state.get_or_insert_with(|| State { pages: HashMap::new(), said: Instant::now() });
    for page in va >> 16..=(va + len - 1) >> 16 {
        let seen = &mut s.pages.entry(page).or_default()[how as usize];
        if !seen.contains(&away) {
            *seen = [away, seen[0]];
        }
    }
}
/// Counts the title's memory that went ([`gone`]).
static GONE: AtomicU64 = AtomicU64::new(1);

/// A root view of `va`: what follows it in its page, as nothing says how far the shader goes.
pub(crate) fn root_view(writes: bool, va: u64, place: &super::memory::Place) {
    let len = ((1 << 16) - (va & 0xffff)).min(place.left as u64);
    given(if writes { Use::UnorderedView } else { Use::RootView }, va, len, place.gpu);
}

/// The title's memory at `va` shows other pages from now on, or none.
pub(crate) fn gone(va: u64, len: u64) {
    if !on() || len == 0 {
        return;
    }
    GONE.fetch_add(1, Relaxed);
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        for page in va >> 16..=(va + len - 1) >> 16 {
            s.pages.remove(&page);
        }
    }
}

/// Whether one of `writer`'s distances is none of `reader`'s, or the other way round, where both use the page.
fn differ(writer: &[u64; 2], reader: &[u64; 2]) -> bool {
    writer[0] != 0 && reader[0] != 0 && writer.iter().filter(|a| **a != 0).any(|a| reader.iter().filter(|b| **b != 0).any(|b| a != b))
}

fn say(pages: &HashMap<u64, Page>) {
    let mut pairs = Vec::new();
    for w in WRITERS {
        for r in 0..USES {
            let mut at: Vec<u64> = pages.iter().filter(|(_, p)| differ(&p[w], &p[r])).map(|(&page, _)| page).collect();
            if at.is_empty() {
                continue;
            }
            at.sort_unstable();
            let mut runs: Vec<(u64, u64)> = Vec::new();
            for page in &at {
                match runs.last_mut() {
                    Some((start, n)) if *start + *n == *page => *n += 1,
                    _ => runs.push((*page, 1)),
                }
            }
            let first: Vec<String> = runs.iter().take(4).map(|(start, n)| format!("{:#x}+{} KiB", start << 16, n * 64)).collect();
            pairs.push(format!("{} / {}: {} pages in {} runs ({})", NAMES[w], NAMES[r], at.len(), runs.len(), first.join(", ")));
        }
    }
    let written = pages.values().filter(|p| WRITERS.iter().any(|w| p[*w][0] != 0)).count();
    tracing::info!(
        pages = pages.len(),
        written,
        "metal: title memory given to the GPU under two addresses, one to write to (SILICA_METAL_TWO_ADDRESSES): {}",
        if pairs.is_empty() { "none".to_owned() } else { pairs.join("; ") }
    );
}

/// Commands that are no program's: vertex and index buffers and the arguments of indirect work, copies, clears.
pub(crate) const OTHER: u64 = 1;
pub(crate) const COPY: u64 = 2;
pub(crate) const CLEAR: u64 = 3;
/// A root view says where it starts and not how far the program goes: so many bytes of it at least.
pub(crate) const SURE: u64 = 256;
/// Commands after which a write is no longer looked at.
const NEAR: u64 = 256;

/// What one command is given of title memory that has two GPU addresses.
#[derive(Clone, Copy)]
struct Used {
    from: u64,
    to: u64,
    /// The GPU's address less the title's.
    away: u64,
    /// The program's hash, or one of the numbers above.
    who: u64,
    command: u32,
    writes: bool,
}

/// The same of a recorded segment, in its order.
#[derive(Default)]
pub(crate) struct Uses {
    list: Vec<Used>,
    commands: u32,
    /// The next lookup is told by its caller.
    pub(crate) quiet: bool,
}

/// The title's addresses whose memory the GPU reaches under more than one, in order ([`super::memory::reached_twice`]), as of
/// the last frame.
static DOUBLE: RwLock<Vec<(u64, u64)>> = RwLock::new(Vec::new());

fn double(from: u64, to: u64) -> bool {
    let ranges = DOUBLE.read().unwrap_or_else(|e| e.into_inner());
    ranges.get(ranges.partition_point(|r| r.1 <= from)).is_some_and(|r| r.0 < to)
}

impl Uses {
    pub(crate) fn view(&mut self, hash: &str, writes: bool, from: u64, to: u64) {
        if !on() || !double(from, to) {
            return;
        }
        if let Some(p) = super::memory::translate(from, to - from) {
            self.add(named(hash), writes, from, to.min(from + p.left as u64), p.gpu);
        }
    }

    pub(crate) fn root_view(&mut self, hash: &str, writes: bool, at: u64, p: &super::memory::Place) {
        if on() && double(at, at + SURE) {
            self.add(named(hash), writes, at, at + SURE.min(p.left as u64), p.gpu);
        }
    }

    pub(crate) fn command(&mut self, who: u64, writes: bool, at: u64, len: u64, gpu: u64) {
        if on() && !self.quiet && double(at, at + len) {
            self.add(who, writes, at, at + len, gpu);
        }
    }

    fn add(&mut self, who: u64, writes: bool, from: u64, to: u64, gpu: u64) {
        let used = Used { from, to, away: gpu.wrapping_sub(from), who, command: self.commands, writes };
        let same = |u: &Used| u.command == used.command && (u.who, u.from, u.to, u.away, u.writes) == (who, from, to, used.away, writes);
        if !self.list.iter().rev().take(24).any(same) {
            self.list.push(used);
        }
    }

    /// The command they were given to is recorded.
    pub(crate) fn next(&mut self) {
        if on() {
            self.commands += 1;
        }
    }
}

fn named(hash: &str) -> u64 {
    u64::from_str_radix(hash, 16).unwrap_or(0)
}

fn name(who: u64) -> String {
    match who {
        OTHER => "vertices, indices or arguments".into(),
        COPY => "a copy".into(),
        CLEAR => "a clear".into(),
        hash => format!("{hash:016x}"),
    }
}

/// Programs that read title memory at addresses they compute, said once: they go by the page tables.
pub(crate) fn reads_anywhere(hash: &str) {
    static SAID: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
    if on() && SAID.lock().unwrap_or_else(|e| e.into_inner()).insert(named(hash)) {
        tracing::info!(hash, "metal two addresses: a program that reads title memory at addresses it computes");
    }
}

/// Bytes by where they really are, and how far from there the address is that they were used under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Piece {
    from: u64,
    to: u64,
    away: u64,
}

impl Piece {
    fn meets(&self, other: &Piece) -> bool {
        self.from < other.to && other.from < self.to
    }
}

struct Wrote {
    piece: Piece,
    who: u64,
    command: u64,
    /// The title's range it was given.
    at: (u64, u64),
}

#[derive(Default)]
struct Pair {
    times: u64,
    /// Those with less than 8, 32 and 64 commands between.
    near: [u64; 3],
    /// The commands between the two: the least, and all together.
    least: u64,
    between: u64,
    write: (u64, u64),
    then: (u64, u64),
}

/// (Bytes from the start of a range, how many, where they are) of all of it.
type Places = Arc<Vec<(u64, u64, u64)>>;

#[derive(Default)]
struct Run {
    command: u64,
    frames: u64,
    frame: u64,
    /// The last [`NEAR`] commands' writes, each byte with the last that wrote it.
    written: VecDeque<Wrote>,
    /// By who wrote, who used it next under another address, and whether to write.
    pairs: HashMap<(u64, u64, bool), Pair>,
    /// Where the ranges looked up lie, while the wraps are the same.
    places: HashMap<(u64, u64), Places>,
    epoch: u64,
    said: Option<Instant>,
}

impl Run {
    fn used(&mut self, u: &Used, places: &[(u64, u64, u64)], now: u64) {
        while self.written.front().is_some_and(|w| w.command + NEAR < now) {
            self.written.pop_front();
        }
        let pieces: Vec<Piece> = places
            .iter()
            .map(|&(off, len, place)| Piece { from: place, to: place + len, away: (u.from + off).wrapping_add(u.away).wrapping_sub(place) })
            .collect();
        let mut found: Vec<u64> = Vec::new();
        for w in self.written.iter().rev() {
            if found.contains(&w.who) || !pieces.iter().any(|p| p.away != w.piece.away && p.meets(&w.piece)) {
                continue;
            }
            found.push(w.who);
            let between = now.saturating_sub(w.command);
            let p = self.pairs.entry((w.who, u.who, u.writes)).or_insert(Pair { least: u64::MAX, ..Default::default() });
            p.times += 1;
            p.between += between;
            for (n, less) in p.near.iter_mut().zip([8, 32, 64]) {
                *n += u64::from(between < less);
            }
            if between < p.least {
                (p.least, p.write, p.then) = (between, w.at, (u.from, u.to));
            }
        }
        if u.writes {
            for piece in &pieces {
                for w in std::mem::take(&mut self.written) {
                    if !w.piece.meets(piece) {
                        self.written.push_back(w);
                        continue;
                    }
                    for (from, to) in [(w.piece.from, piece.from), (piece.to, w.piece.to)] {
                        if from < to {
                            self.written.push_back(Wrote { piece: Piece { from, to, ..w.piece }, ..w });
                        }
                    }
                }
                self.written.push_back(Wrote { piece: *piece, who: u.who, command: now, at: (u.from, u.to) });
            }
        }
    }
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);

/// A frame was presented.
pub(crate) fn frame(frame: u64) {
    if !on() {
        return;
    }
    FRAME.store(frame, Relaxed);
    if let Some(ranges) = super::memory::reached_twice() {
        *DOUBLE.write().unwrap_or_else(|e| e.into_inner()) = ranges;
    }
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|s| s.said.elapsed() > Duration::from_secs(20)) {
        s.said = Instant::now();
        say(&s.pages);
    }
}

/// A segment's uses, in the order the segments go to the GPU.
pub(crate) fn ran(uses: &Uses) {
    if !on() || uses.commands == 0 {
        return;
    }
    let mut run = RUN.lock().unwrap_or_else(|e| e.into_inner());
    let r = run.get_or_insert_with(Run::default);
    let frame = FRAME.load(Relaxed);
    if frame != r.frame {
        (r.frame, r.frames) = (frame, r.frames + 1);
    }
    let epoch = super::memory::wrap_epoch();
    if epoch != r.epoch {
        r.epoch = epoch;
        r.places.clear();
    }
    let base = r.command;
    r.command += u64::from(uses.commands);
    for of in uses.list.chunk_by(|a, b| a.command == b.command) {
        let now = base + u64::from(of[0].command);
        // What a command reads, then what it writes.
        for writes in [false, true] {
            for u in of.iter().filter(|u| u.writes == writes) {
                let places =
                    r.places.entry((u.from, u.to)).or_insert_with(|| Arc::new(super::memory::real_places(u.from, u.to))).clone();
                r.used(u, &places, now);
            }
        }
    }
    if r.said.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(20) {
        let (frames, pairs) = (std::mem::take(&mut r.frames), std::mem::take(&mut r.pairs));
        r.said = Some(Instant::now());
        drop(run);
        tell(frames.max(1), &pairs);
    }
}

fn tell(frames: u64, pairs: &HashMap<(u64, u64, bool), Pair>) {
    let at = |(from, to): (u64, u64)| match crate::shadow::buffer_holding(from, 1) {
        Some((start, len)) => format!("{from:#x}+{:#x} (byte {:#x} of a buffer of {len:#x})", to - from, from - start),
        None => format!("{from:#x}+{:#x} (in no buffer)", to - from),
    };
    let a_frame = |n: u64| n as f64 / frames as f64;
    let sum = |writes: bool, f: fn(&Pair) -> u64| a_frame(pairs.iter().filter(|((.., w), _)| *w == writes).map(|(_, p)| f(p)).sum());
    let double: u64 = DOUBLE.read().unwrap_or_else(|e| e.into_inner()).iter().map(|r| r.1 - r.0).sum();
    tracing::info!(
        frames,
        pairs = pairs.len(),
        mib = double >> 20,
        "metal two addresses: a frame, within {NEAR} commands of a write under another address: {:.2} reads ({:.2} within 8, {:.2} within 32), {:.2} writes ({:.2} within 8, {:.2} within 32)",
        sum(false, |p| p.times),
        sum(false, |p| p.near[0]),
        sum(false, |p| p.near[1]),
        sum(true, |p| p.times),
        sum(true, |p| p.near[0]),
        sum(true, |p| p.near[1]),
    );
    let mut most: Vec<_> = pairs.iter().collect();
    most.sort_by_key(|(_, p)| std::cmp::Reverse((p.near[1], p.times)));
    for ((w, r, writes), p) in most.iter().take(50) {
        tracing::info!(
            "metal two addresses: {} writes, then {} {}: {:.2} a frame, {:.2} within 8 commands, {:.2} within 32; {} at least, {} on average; there {} then {}",
            name(*w),
            name(*r),
            if *writes { "writes" } else { "reads" },
            a_frame(p.times),
            a_frame(p.near[0]),
            a_frame(p.near[1]),
            p.least,
            p.between / p.times.max(1),
            at(p.write),
            at(p.then),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Run, Used, differ};

    /// `[from, to)` used under an address `away` from the title's, which lies at `from` + 0x100_0000.
    fn used(r: &mut Run, now: u64, who: u64, writes: bool, (from, to): (u64, u64), away: u64) {
        r.used(&Used { from, to, away, who, command: 0, writes }, &[(0, to - from, from + 0x100_0000)], now);
    }

    #[test]
    fn a_use_is_told_with_who_wrote_the_same_bytes_last_under_another_address() {
        let mut r = Run::default();
        used(&mut r, 5, 10, true, (0x1000, 0x2000), 7);
        used(&mut r, 6, 11, true, (0x1_0000, 0x40_0000), 7);
        used(&mut r, 8, 20, false, (0x1800, 0x1900), 9);
        used(&mut r, 8, 21, false, (0x2000, 0x2100), 9);
        used(&mut r, 8, 22, false, (0x1800, 0x1900), 7);
        used(&mut r, 9, 23, true, (0x20_0000, 0x20_0100), 9);
        used(&mut r, 10, 24, false, (0x20_0000, 0x20_0100), 9);
        used(&mut r, 11, 25, false, (0x20_0000, 0x20_0200), 9);
        used(&mut r, 400, 26, false, (0x1800, 0x1900), 9);
        let mut told: Vec<_> = r.pairs.iter().map(|(who, p)| (*who, p.times, p.least)).collect();
        told.sort_unstable();
        assert_eq!(
            told,
            [((10, 20, false), 1, 3), ((11, 23, true), 1, 3), ((11, 25, false), 1, 5)],
            "21 reads other bytes, 22 goes by the writer's address, 24 reads what 23 wrote after 11, 26 comes too late"
        );
    }

    #[test]
    fn bytes_shown_at_two_title_addresses_are_the_same_bytes() {
        let mut r = Run::default();
        let write = Used { from: 0x1000, to: 0x3000, away: 0x10, who: 1, command: 0, writes: true };
        // Two pages the wrong way round, under one address of their own.
        r.used(&write, &[(0, 0x1000, 0x9000), (0x1000, 0x1000, 0x8000)], 1);
        let read = |from: u64, away: u64| Used { from, to: from + 0x1000, away, who: 2, command: 0, writes: false };
        r.used(&read(0x5000, 0x9000 - 0x5000), &[(0, 0x1000, 0x9000)], 2);
        assert_eq!(r.pairs.len(), 1, "the page's own address is another than the writer's");
        r.pairs.clear();
        r.used(&read(0x1000, 0x10), &[(0, 0x1000, 0x9000)], 3);
        assert!(r.pairs.is_empty(), "the writer's address");
    }

    #[test]
    fn only_a_writer_and_a_reader_at_other_addresses_differ() {
        assert!(!differ(&[0, 0], &[7, 0]), "nothing writes");
        assert!(!differ(&[7, 0], &[0, 0]), "nothing reads");
        assert!(!differ(&[7, 0], &[7, 0]), "one address");
        assert!(differ(&[7, 0], &[9, 0]), "two addresses");
        assert!(differ(&[7, 0], &[9, 7]), "read under both");
        assert!(differ(&[9, 7], &[7, 0]), "written under both");
    }
}
