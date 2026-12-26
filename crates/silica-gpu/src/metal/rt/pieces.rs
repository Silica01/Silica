//! The memory of the positions' pool ([`super::Pool`]). A replacement reads a copy at a 32-bit offset from one address,
//! so all copies must lie within 4 GiB of it, and a buffer made later need not (the driver gives addresses out upwards:
//! after some minutes a new one lies past that). So the pool's pieces are all made at its start, next to each other,
//! as buffers over memory nothing has touched and which is not resident: they cost addresses and no memory. A piece is
//! made resident when the ones in use have no room for a copy, and once it has held none for a while it leaves the
//! residency set again and its pages go back to macOS; its buffer and address stay.
//!
//! One piece as large as the pool (no `SILICA_METAL_RT_POSITIONS_PIECE_MB`) is resident for good.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::Runs;
use crate::metal::bridge::Rest;
use crate::metal::{Handle, Metal, Wrapped};

/// How long a piece holds no copy before it leaves the residency set: an address the GPU still has is long past use.
const EMPTY: Duration = Duration::from_secs(10);
/// How long macOS is given to unwire its pages then (1 to 1.5 s measured); wired ones cannot be handed back.
const UNWIRED: Duration = Duration::from_secs(3);
/// Sets of buffers made at most to find near ones.
const SETS: usize = 24;

enum Stage {
    /// Resident, and since when it has held no copy.
    In(Option<Instant>),
    /// Out of the residency set since then.
    Left(Instant),
    /// A thread hands its pages back; true once it has.
    Handing(Arc<AtomicBool>),
    /// It has no pages.
    Away,
}

struct Piece {
    at: usize,
    handle: Handle,
    /// From the pool's address.
    offset: u64,
    size: u64,
    free: Runs,
    used: u64,
    stage: Stage,
}

/// Where a copy lies: its piece's buffer and the offset in it, what the CPU writes it through, and its offset from the
/// pool's address, which names it.
pub(super) struct Taken {
    pub(super) buffer: (Handle, u64),
    pub(super) at: *mut u8,
    pub(super) offset: u64,
}

pub(super) struct Pieces {
    /// By their offsets.
    list: Vec<Piece>,
    base: u64,
    /// Whether an empty piece gives its memory back.
    rests: bool,
    /// Pieces made resident and given back since the start, for the log.
    pub(super) made: u64,
    pub(super) gone: u64,
}

/// The pieces' sizes for a pool of `size` bytes: equal ones, and a last one four times as large for a copy that fits
/// in none of them. `piece` 0, or too large to be of use: the pool in one.
fn sizes(size: u64, piece: u64) -> Vec<u64> {
    let large = 4 * piece;
    if piece == 0 || size < 2 * large {
        return vec![size];
    }
    let mut out = vec![piece; ((size - large) / piece) as usize];
    out.push(large);
    out
}

/// For each piece the set whose buffer to take, so that all lie within a 32-bit offset of the first; `sets` holds each
/// set's addresses in the order of `sizes`. The offset of all ones is no copy, so nothing may reach it.
fn window(sets: &[Vec<u64>], sizes: &[u64]) -> Option<Vec<usize>> {
    sets.iter().flatten().find_map(|&first| {
        let within = |at: u64, size: u64| at >= first && at - first + size < u64::from(u32::MAX);
        sizes.iter().enumerate().map(|(i, &size)| sets.iter().position(|set| within(set[i], size))).collect()
    })
}

impl Pieces {
    /// `size` bytes in pieces of `piece`; `None` when the memory or the buffers cannot be had, or lie too far apart.
    pub(super) fn new(m: &Metal, size: u64, piece: u64) -> Option<Pieces> {
        let sizes = sizes(size, piece);
        let one = sizes.len() == 1;
        // SAFETY: fresh memory of the pool's own; nothing touches a page of it before its piece is resident.
        let all = unsafe { VirtualAlloc(std::ptr::null(), size as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        if all == 0 {
            return None;
        }
        let starts: Vec<usize> = sizes.iter().scan(all, |at, size| Some(std::mem::replace(at, *at + *size as usize))).collect();
        // The driver fills holes among its addresses first, wherever they are: at the title's start the pieces of one
        // set lay up to 15 GiB apart. So there are more sets over the same memory, until one buffer of each piece lies
        // near enough to the others' (three sets at the most in 18 tries); the rest go.
        let mut sets: Vec<Vec<Wrapped>> = Vec::new();
        let near = loop {
            let set = starts.iter().zip(&sizes).map_while(|(&at, &size)| {
                let va = at as *const u8;
                if one { m.wrap(va, size as usize) } else { m.wrap_deferred(va, size as usize) }
            });
            sets.push(set.collect());
            let whole = sets.last().is_some_and(|set| set.len() == sizes.len());
            let near = window(&sets.iter().filter(|set| set.len() == sizes.len()).map(|set| set.iter().map(|w| w.gpu).collect()).collect::<Vec<_>>(), &sizes);
            if near.is_some() || !whole || sets.len() == SETS {
                break near;
            }
        };
        let tried = sets.len();
        let mut made = Vec::new();
        for (k, set) in sets.into_iter().enumerate() {
            for (i, w) in set.into_iter().enumerate() {
                if near.as_ref().is_some_and(|near| near[i] == k) {
                    made.push((starts[i], sizes[i], w));
                } else {
                    m.release(w.handle);
                }
            }
        }
        if near.is_none() {
            tracing::warn!(tried, pieces = sizes.len(), "metal rt: the positions' pool's pieces lie too far apart or could not be made");
            // SAFETY: as above; no buffer is left on it.
            unsafe { VirtualFree(all as *mut _, 0, MEM_RELEASE) };
            return None;
        }
        let base = made.iter().map(|p| p.2.gpu).min().unwrap_or(0);
        tracing::info!(tried, pieces = made.len(), span = made.iter().map(|p| p.2.gpu - base + p.1).max(), "metal rt: the positions' pool's pieces are made");
        let mut list: Vec<Piece> = made
            .into_iter()
            .map(|(at, size, w)| Piece {
                at,
                handle: w.handle,
                offset: w.gpu - base,
                size,
                free: Runs([(0, size)].into()),
                used: 0,
                stage: if one { Stage::In(None) } else { Stage::Away },
            })
            .collect();
        list.sort_by_key(|p| (p.size, p.offset));
        Some(Pieces { list, base, rests: !one, made: 0, gone: 0 })
    }

    /// The address the offsets count from.
    pub(super) fn base(&self) -> u64 {
        self.base
    }

    /// Room for a copy of `len` bytes: in the first resident piece that has it, so that the later ones empty; else in
    /// one more, one that has just left before one with no pages.
    pub(super) fn take(&mut self, m: &Metal, len: u64) -> Option<Taken> {
        let found = self.list.iter_mut().enumerate().find_map(|(i, p)| match p.stage {
            Stage::In(_) => p.free.take(len).map(|at| (i, at)),
            _ => None,
        });
        let (i, at) = match found {
            Some(found) => found,
            None => {
                let order = |p: &Piece| match &p.stage {
                    Stage::In(_) => None,
                    Stage::Left(_) => Some(0),
                    Stage::Away => Some(1),
                    Stage::Handing(done) => done.load(Ordering::Acquire).then_some(1),
                };
                let next = self.list.iter().enumerate().filter(|(_, p)| p.size >= len).filter_map(|(i, p)| order(p).map(|o| (p.size, o, i))).min();
                let (_, _, i) = next?;
                let p = &mut self.list[i];
                if !matches!(p.stage, Stage::Left(_)) {
                    m.rest(p.handle, p.at, p.size as usize, Rest::Take);
                }
                // Back only when it is resident: the caller's list names it.
                m.make_resident(p.handle);
                p.stage = Stage::In(None);
                self.made += 1;
                (i, p.free.take(len)?)
            }
        };
        let p = &mut self.list[i];
        p.used += len;
        p.stage = Stage::In(None);
        Some(Taken { buffer: (p.handle, at), at: (p.at + at as usize) as *mut u8, offset: p.offset + at })
    }

    fn piece_of(&self, offset: u64) -> Option<usize> {
        self.list.iter().position(|p| (p.offset..p.offset + p.size).contains(&offset))
    }

    /// `len` bytes at `offset` are free again: no list and nothing the GPU has names them.
    pub(super) fn give(&mut self, offset: u64, len: u64) {
        let Some(i) = self.piece_of(offset) else { return };
        let p = &mut self.list[i];
        p.free.give(offset - p.offset, len);
        p.used -= len;
    }

    /// Once a present: pieces that have been empty for long give their memory back, all but the first.
    pub(super) fn rest(&mut self, m: &'static Metal, now: Instant) {
        if !self.rests {
            return;
        }
        for p in &mut self.list[1..] {
            match &p.stage {
                Stage::In(None) if p.used == 0 => p.stage = Stage::In(Some(now)),
                Stage::In(Some(since)) if now.duration_since(*since) >= EMPTY => {
                    m.rest(p.handle, p.at, p.size as usize, Rest::Leave);
                    p.stage = Stage::Left(now);
                    self.gone += 1;
                }
                Stage::Left(since) if now.duration_since(*since) >= UNWIRED => {
                    let done = Arc::new(AtomicBool::new(false));
                    let (handle, at, size, said) = (p.handle, p.at, p.size as usize, done.clone());
                    // Some milliseconds, so not on the thread that presents.
                    let started = std::thread::Builder::new().name("silica-pool-rest".into()).spawn(move || {
                        m.rest(handle, at, size, Rest::HandBack);
                        said.store(true, Ordering::Release);
                    });
                    if started.is_err() {
                        // Its pages stay as they are until it is used again.
                        done.store(true, Ordering::Release);
                    }
                    p.stage = Stage::Handing(done);
                }
                Stage::Handing(done) if done.load(Ordering::Acquire) => p.stage = Stage::Away,
                _ => {}
            }
        }
    }

    /// The pieces that are resident, and their bytes.
    pub(super) fn resident(&self) -> (usize, u64) {
        self.list.iter().filter(|p| matches!(p.stage, Stage::In(_))).fold((0, 0), |(n, bytes), p| (n + 1, bytes + p.size))
    }

    /// The memory at `offset`, for a test that reads a copy.
    #[cfg(test)]
    pub(super) fn at(&self, offset: u64, len: u64) -> *const u8 {
        let p = &self.list[self.piece_of(offset).expect("a piece's")];
        assert!(offset + len <= p.offset + p.size);
        (p.at + (offset - p.offset) as usize) as *const u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metal::Stream;

    const M: u64 = 1 << 20;

    #[test]
    fn a_pool_is_cut_into_equal_pieces_and_a_large_one() {
        let s = sizes(512 * M, 16 * M);
        assert_eq!((s.len(), s[0], s[28], s.iter().sum::<u64>()), (29, 16 * M, 64 * M, 512 * M));
        assert_eq!(sizes(256 * M, 0), [256 * M]);
        assert_eq!(sizes(64 * M, 16 * M), [64 * M]);
    }

    #[test]
    fn near_buffers_are_picked_from_several_sets() {
        const G: u64 = 1 << 30;
        let sizes = [16 * M, 16 * M, 64 * M];
        assert_eq!(window(&[vec![G, 2 * G, 3 * G]], &sizes), Some(vec![0, 0, 0]));
        // The large one lies 15 GiB off, then near the second set's.
        let far = vec![G, 2 * G, 16 * G];
        assert_eq!(window(std::slice::from_ref(&far), &sizes), None);
        assert_eq!(window(&[far.clone(), vec![17 * G, 18 * G, 19 * G]], &sizes), Some(vec![1, 1, 0]));
        // One that would end at the offset of all ones is too far.
        assert_eq!(window(&[vec![0, 16 * M, 4 * G - 64 * M - 1]], &sizes), None);
        assert_eq!(window(&[vec![0, 16 * M, 4 * G - 64 * M - 2]], &sizes), Some(vec![0, 0, 0]));
    }

    /// Copies fill piece after piece, a piece with none left gives its memory back and is used again at the same offset;
    /// what the GPU and the CPU write to it is read by the other each time.
    #[test]
    fn an_empty_piece_gives_its_memory_back_and_returns() {
        let Some(m) = crate::metal::metal() else {
            println!("SKIPPED an_empty_piece_gives_its_memory_back_and_returns: no Metal bridge");
            return;
        };
        let mut pool = Pieces::new(m, 16 * M, M).expect("the pool");
        assert_eq!((pool.list.len(), pool.resident()), (13, (0, 0)));
        let words = |t: &Taken, len: u64| unsafe { std::slice::from_raw_parts_mut(t.at.cast::<u32>(), len as usize / 4) };
        // The GPU copies `from` to `to`, whose words are other ones before.
        let copied = |from: &Taken, to: &Taken, len: u64, seed: u32| {
            words(from, len).iter_mut().enumerate().for_each(|(i, w)| *w = i as u32 * 7 + seed);
            words(to, len).fill(1);
            let mut s = Stream::default();
            s.copy(from.buffer, to.buffer, len);
            let serial = m.submit(&mut s).expect("submitted");
            assert!(m.wait(serial, Duration::from_secs(10)) >= serial);
            words(to, len).iter().enumerate().all(|(i, &w)| w == i as u32 * 7 + seed)
        };
        let half = M / 2;
        let taken: Vec<Taken> = (0..6).map(|_| pool.take(m, half).expect("room")).collect();
        assert_eq!((pool.resident(), pool.made), ((3, 3 * M), 3));
        // Larger than a piece: the large one's; more than that: nowhere.
        let large = pool.take(m, 3 * M).expect("the large piece");
        assert_eq!(pool.resident(), (4, 7 * M));
        assert!(pool.take(m, 5 * M).is_none());
        assert!(copied(&taken[0], &taken[5], half, 11) && copied(&taken[5], &large, half, 12));
        // The third piece and the large one empty; the first two keep theirs.
        for t in [&taken[4], &taken[5]] {
            pool.give(t.offset, half);
        }
        pool.give(large.offset, 3 * M);
        let start = Instant::now();
        let mut later = |pool: &mut Pieces, s: u64| pool.rest(m, start + Duration::from_secs(s));
        later(&mut pool, 0);
        later(&mut pool, 9);
        assert_eq!(pool.resident(), (4, 7 * M));
        later(&mut pool, 10);
        assert_eq!((pool.resident(), pool.gone), ((2, 2 * M), 2));
        // One that has only left is taken first.
        let again = pool.take(m, M).expect("room");
        assert_eq!((again.offset, pool.resident()), (taken[4].offset, (3, 3 * M)));
        assert!(copied(&taken[1], &again, half, 13));
        pool.give(again.offset, M);
        later(&mut pool, 20);
        later(&mut pool, 30);
        // macOS unwires them in its own time.
        std::thread::sleep(Duration::from_secs(3));
        later(&mut pool, 33);
        let handed = |pool: &Pieces| pool.list.iter().filter(|p| matches!(&p.stage, Stage::Handing(d) if d.load(Ordering::Acquire))).count();
        for _ in 0..200 {
            if handed(&pool) == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        later(&mut pool, 34);
        assert!(pool.list[2..].iter().all(|p| matches!(p.stage, Stage::Away)), "both gave their pages back");
        let again = pool.take(m, M).expect("room");
        assert_eq!(again.offset, taken[4].offset, "at the same offset");
        assert!(copied(&taken[2], &again, half, 14) && copied(&again, &taken[0], half, 15));
        assert_eq!(m.errors(), 0);
    }
}
