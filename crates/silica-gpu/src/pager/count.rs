//! What the arena's committed memory holds (`SILICA_ARENA_COUNT=1`, off unless set): a line every 30 s or so. A step of
//! 32 MiB is memory whole while one page of it is handed out, and the GPU's half stays in memory all the time, so it says
//! how much of that is handed out, how much would go back with smaller steps, and how much holds only textures whose
//! levels lie in textures of Metal's by now.

use super::{PAGE, State};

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

/// What is handed out, taken under the allocator's lock.
pub(super) struct Taken {
    base: usize,
    half: usize,
    pages: Vec<u8>,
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
    for (&first, p) in &s.pieces {
        let (at, len) = s.piece_range(first, p.steps);
        let from = (at - s.base) / PAGE;
        pages[from..from + len / PAGE].iter_mut().for_each(|p| *p |= COMMITTED);
    }
    Taken { base: s.base, half: s.half as usize, pages }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_counted_by_what_they_hold() {
        let step = 512;
        let base = 0x10_0000_0000;
        // Two steps in each half, the last one not committed.
        let mut t = Taken { base, half: 2 * step, pages: vec![COMMITTED; 4 * step] };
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
        assert_eq!(gpu.empty, [step - 48, step - 64, step - 64, step - 128, step - 256, 0]);
        assert_eq!(gpu.only_copied, [16, 0, 0, 0, 0, 0]);
    }
}
