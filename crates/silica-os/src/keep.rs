//! `SILICA_KEEP_HOT_MB=N` (off unless set): memory that macOS packs and unpacks again and again stays in memory, N MiB at most.
//!
//! In a drive of 3.5 minutes ~1 GiB came back eight times or more, most of it whole pieces of megabytes (28 Dec). A thread
//! looks at the process's own memory every ten seconds. A piece whose pages were packed at one look and there at the next,
//! on average once in the last few looks, is held (`mlock`) for two minutes; then it has to show again that it is in use.

use crate::mach::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};

const PIECE: usize = 1 << 20;
const PAGES: usize = PIECE / crate::mem::PAGE;
const EVERY: Duration = Duration::from_secs(10);
/// So many looks a piece is held.
const HOLD: u32 = 12;
/// IOAccelerator: Metal's own memory, which the GPU holds itself.
const TAG_GPU: u32 = 100;
/// The entry over the first 4 GiB (`mem::hold_low`).
const TAG_LOW: u32 = 250;
const PRESENT: i32 = 1;
const PAGED_OUT: i32 = 16;

unsafe extern "C" {
    fn mach_vm_page_range_query(task: mach_port_t, at: u64, size: u64, out: u64, count: *mut u64) -> kern_return_t;
    fn mlock(at: *const c_void, size: usize) -> i32;
    fn munlock(at: *const c_void, size: usize) -> i32;
    fn pthread_set_qos_class_self_np(class: u32, relative: i32) -> i32;
}

#[derive(Default)]
struct Piece {
    /// The pages packed at the last look.
    packed: [u64; PAGES / 64],
    /// Pages that came back, of late.
    back: u32,
    held: u32,
    look: u32,
}

impl Piece {
    /// Takes in the state of its pages; how many came back since the last look.
    fn look(&mut self, seen: &[i32]) -> u32 {
        let mut came = 0;
        for (i, s) in seen.iter().enumerate() {
            let (word, bit) = (i / 64, 1u64 << (i % 64));
            if s & PAGED_OUT != 0 {
                self.packed[word] |= bit;
            } else {
                came += u32::from(s & PRESENT != 0 && self.packed[word] & bit != 0);
                self.packed[word] &= !bit;
            }
        }
        self.back = self.back * 3 / 4 + came;
        came
    }
}

/// The readable memory of the process that may be held, neighbours joined.
fn ranges() -> Vec<(usize, usize)> {
    let (mut out, mut at): (Vec<(usize, usize)>, u64) = (Vec::new(), 0);
    loop {
        let (mut size, mut depth, mut count) = (0, 64, VM_REGION_SUBMAP_SHORT_INFO_COUNT_64);
        let mut info = vm_region_submap_short_info_64::default();
        // SAFETY: out pointers of the right sizes.
        if unsafe { mach_vm_region_recurse(task(), &mut at, &mut size, &mut depth, &mut info, &mut count) } != 0 {
            return out;
        }
        let ours = info.protection & VM_PROT_READ != 0
            && info.external_pager == 0
            && !VM_MEMORY_ROSETTA.contains(&info.user_tag)
            && !matches!(info.user_tag, TAG_GPU | TAG_LOW);
        if ours {
            match out.last_mut() {
                Some(last) if last.1 == at as usize => last.1 += size as usize,
                _ => out.push((at as usize, (at + size) as usize)),
            }
        }
        at += size;
    }
}

/// Starts the thread if the switch asks for it.
pub fn start() {
    let most = std::env::var("SILICA_KEEP_HOT_MB").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
    if most == 0 {
        return;
    }
    let run = move || {
        // SAFETY: this thread's own class (utility: the efficiency cores first).
        unsafe { pthread_set_qos_class_self_np(0x11, 0) };
        let (mut pieces, mut held, mut look): (HashMap<usize, Piece>, usize, u32) = (HashMap::new(), 0, 0);
        loop {
            std::thread::sleep(EVERY);
            let began = Instant::now();
            look += 1;
            let mut came = 0u64;
            let mut hot = Vec::new();
            for (from, to) in ranges() {
                for at in (from.next_multiple_of(PIECE)..to).step_by(PIECE).take_while(|at| at + PIECE <= to) {
                    let (mut seen, mut count) = ([0i32; PAGES], PAGES as u64);
                    // SAFETY: a question about the process's memory, with room for the answers.
                    let e = unsafe { mach_vm_page_range_query(task(), at as u64, PIECE as u64, seen.as_mut_ptr() as u64, &mut count) };
                    if e != 0 || seen.iter().all(|s| s & (PRESENT | PAGED_OUT) == 0) {
                        continue;
                    }
                    let piece = pieces.entry(at).or_default();
                    piece.look = look;
                    if piece.held > 0 {
                        continue;
                    }
                    came += u64::from(piece.look(&seen));
                    if piece.back as usize >= PAGES {
                        hot.push((piece.back, at));
                    }
                }
            }
            // Gone memory took its lock along; the count follows here. Held long enough: once more like any other.
            let mut let_go = 0;
            pieces.retain(|&at, p| {
                let gone = p.look != look;
                if p.held > 0 && (gone || look - p.held >= HOLD) {
                    if !gone {
                        // SAFETY: takes back what this thread did; nothing of the contents changes.
                        unsafe { munlock(at as *const c_void, PIECE) };
                    }
                    (held, let_go) = (held - 1, let_go + 1);
                    *p = Piece { look, ..Piece::default() };
                }
                !gone
            });
            hot.sort_unstable_by(|a, b| b.cmp(a));
            let (found, mut new) = (hot.len(), 0);
            for (_, at) in hot.into_iter().take(most.saturating_sub(held)) {
                // SAFETY: memory of this process; if it is gone by now the call fails.
                if unsafe { mlock(at as *const c_void, PIECE) } == 0 {
                    pieces.entry(at).or_default().held = look;
                    (held, new) = (held + 1, new + 1);
                }
            }
            tracing::info!(
                held_mib = held, new, let_go, hot = found, back_mib = came * crate::mem::PAGE as u64 >> 20, looked_at = pieces.len(),
                ms = began.elapsed().as_millis() as u64, "SILICA_KEEP_HOT_MB: memory that keeps coming back is held"
            );
        }
    };
    if let Err(e) = std::thread::Builder::new().name("silica-keep".into()).spawn(run) {
        tracing::warn!(%e, "SILICA_KEEP_HOT_MB: no thread for it");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pages_that_were_packed_come_back() {
        let _serial = crate::test_lock();
        let mut p = Piece::default();
        let (there, away) = ([PRESENT; PAGES], [PAGED_OUT; PAGES]);
        assert_eq!(p.look(&there), 0, "there from the start");
        assert_eq!(p.look(&away), 0);
        assert_eq!(p.look(&there), PAGES as u32);
        assert_eq!(p.look(&there), 0, "counted once");
        assert_eq!(p.back as usize, PAGES * 3 / 4, "and fades");
        let mut half = there;
        half[..PAGES / 2].fill(PAGED_OUT);
        p.look(&half);
        p.look(&[0; PAGES]);
        assert_eq!(p.look(&there), 0, "given back in between: new pages, not returned ones");
    }

    #[test]
    fn a_held_piece_is_found_among_the_ranges() {
        let _serial = crate::test_lock();
        let at = crate::mem::GRANULE;
        // SAFETY: memory of this test's own.
        unsafe {
            let a = crate::mem::allocate(0, 4 * PIECE, crate::mem::Protect::READ_WRITE);
            let whole = (a as usize).next_multiple_of(PIECE);
            assert!(ranges().iter().any(|r| r.0 <= whole && r.1 >= whole + PIECE));
            assert_eq!(mlock(whole as *const c_void, PIECE), 0);
            assert!(crate::mem::protect(whole, at, crate::mem::Protect::READ).is_some(), "a guard on it still works");
            assert_eq!(munlock(whole as *const c_void, PIECE), 0);
            assert!(crate::mem::release(a as usize, 4 * PIECE));
        }
    }
}
