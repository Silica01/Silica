//! mac: the threads that read, hash and detile the textures of a frame's upload, and where its time goes.
//!
//! `SILICA_METAL_UPLOAD_POOL=<n>|1|alt` (off unless set): `n` threads of the upload's own (1 and `alt`: 4), promoted
//! as the upload thread is, in place of rayon's shared ones. Those are plain threads: while driving they share the
//! cores with ten storage workers and the shader translation, and the title's execute waits for the slowest of them
//! (`upload_wait_ms`, 11 ms a frame in runs 1748 and 1810). `alt` in every other frame-summary window.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Instant;

use rayon::prelude::*;

const THREADS: usize = 4;

/// Threads asked for (0: off), and whether windows alternate.
fn parse(value: &str) -> (usize, bool) {
    match value.trim() {
        "alt" => (THREADS, true),
        "1" => (THREADS, false),
        v => (v.parse().unwrap_or(0).min(16), false),
    }
}

fn mode() -> (usize, bool) {
    static MODE: OnceLock<(usize, bool)> = OnceLock::new();
    *MODE.get_or_init(|| parse(&std::env::var("SILICA_METAL_UPLOAD_POOL").unwrap_or_default()))
}

/// This window runs on rayon's shared threads (`alt`).
static SHARED_NOW: AtomicBool = AtomicBool::new(false);

fn own() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    let (threads, _) = mode();
    if threads == 0 || SHARED_NOW.load(Relaxed) {
        return None;
    }
    POOL.get_or_init(|| {
        let made = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("silica upload {i}"))
            .start_handler(|i| {
                let (ok, status, qos_rc, _) = super::bridge::promote_current_thread_qos(false);
                if i == 0 {
                    tracing::info!(ok, status, qos_rc, "metal upload pool: thread promoted (SILICA_METAL_UPLOAD_POOL)");
                }
            })
            .build();
        match made {
            Ok(pool) => Some(pool),
            Err(error) => {
                tracing::warn!(%error, "metal upload pool: could not start; rayon's threads are used");
                None
            }
        }
    })
    .as_ref()
}

/// This window's side, for a test.
#[cfg(test)]
pub(super) fn use_shared(shared: bool) {
    SHARED_NOW.store(shared, Relaxed);
}

/// Into how many parts to split `items` textures.
pub(super) fn parts(items: usize) -> usize {
    let threads = own().map_or_else(rayon::current_num_threads, rayon::ThreadPool::current_num_threads);
    items.min(threads.clamp(2, 8))
}

/// Whether the work is weighed by the bytes to look at (with the pool), not by the texture's size.
pub(super) fn weigh_bytes() -> bool {
    own().is_some()
}

/// Splits items of `weights` into `parts` of about equal weight, the heaviest first.
pub(super) fn split(weights: &[u64], parts: usize) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(weights[i]));
    let mut out = vec![Vec::new(); parts.max(1)];
    let mut loads = vec![0u64; parts.max(1)];
    for i in order {
        let best = (0..loads.len()).min_by_key(|&b| loads[b]).unwrap_or(0);
        out[best].push(i);
        // At least 1, so textures of no weight spread too.
        loads[best] = loads[best].saturating_add(weights[i].max(1));
    }
    out
}

/// `f` of every part, on the pool's threads or rayon's, timed.
pub(super) fn run<P: Send, R: Send>(parts: Vec<P>, f: impl Fn(P) -> R + Sync + Send) -> Vec<R> {
    let asked = Instant::now();
    let longest = AtomicU64::new(0);
    let timed = |p: P| {
        let begun = Instant::now();
        STARTS.fetch_add((begun - asked).as_nanos() as u64, Relaxed);
        let r = f(p);
        let ns = begun.elapsed().as_nanos() as u64;
        WORK.fetch_add(ns, Relaxed);
        longest.fetch_max(ns, Relaxed);
        r
    };
    PARTS.fetch_add(parts.len() as u64, Relaxed);
    let all = || parts.into_par_iter().map(timed).collect();
    let out = match own() {
        Some(pool) => pool.install(all),
        None => all(),
    };
    LONGEST.fetch_add(longest.into_inner(), Relaxed);
    WALL.fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
    out
}

/// `SILICA_METAL_UNTRACK_ASIDE=1` (off unless set): the write watches of textures no slot shows any more are let go on
/// a thread of their own. Each gives its pages write access back, a call into the system a page, and the title's
/// execute waited for all of them (part of `look_ms`, 2.5 ms a frame where the processor holds the frame up).
pub(super) fn aside_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("SILICA_METAL_UNTRACK_ASIDE");
        if on {
            tracing::info!("SILICA_METAL_UNTRACK_ASIDE=1: write watches of textures no longer shown are let go on a thread of their own");
        }
        on
    })
}

/// Watches handed to the thread and not let go yet: past [`WAITING_MOST`] the caller lets its own go.
static WAITING: AtomicUsize = AtomicUsize::new(0);
const WAITING_MOST: usize = 4096;

/// Lets `gone` go on the thread, or here where there is none or it is far behind. The textures have given them up
/// already: until they are gone, a write into their pages costs a fault and marks nothing anyone reads.
pub(super) fn let_go(gone: Vec<crate::watch::Tracked>) {
    static THREAD: OnceLock<Option<Mutex<mpsc::Sender<Vec<crate::watch::Tracked>>>>> = OnceLock::new();
    let n = gone.len();
    if n == 0 {
        return;
    }
    DETACHED.fetch_add(n as u64, Relaxed);
    let thread = THREAD.get_or_init(|| {
        let (to, from) = mpsc::channel::<Vec<crate::watch::Tracked>>();
        let run = move || {
            // It holds the watch's locks, which the title's threads wait for: as urgent as they are.
            super::bridge::promote_current_thread_qos(false);
            for gone in from {
                let n = gone.len();
                drop(gone);
                WAITING.fetch_sub(n, Relaxed);
            }
        };
        std::thread::Builder::new().name("silica untrack".into()).spawn(run).ok().map(|_| Mutex::new(to))
    });
    if WAITING.load(Relaxed) < WAITING_MOST
        && let Some(to) = thread
    {
        WAITING.fetch_add(n, Relaxed);
        let sent = to.lock().unwrap_or_else(|e| e.into_inner()).send(gone);
        if sent.is_err() {
            // The thread is gone: `send` gave them back, and they went with the error.
            WAITING.fetch_sub(n, Relaxed);
        }
    }
}

// Since the last line. Times in ns.
pub(super) static LOOK: AtomicU64 = AtomicU64::new(0);
pub(super) static TAKE: AtomicU64 = AtomicU64::new(0);
/// Of [`LOOK`]: letting the watches of textures no longer shown go, and how many.
pub(super) static DETACH: AtomicU64 = AtomicU64::new(0);
pub(super) static DETACHED: AtomicU64 = AtomicU64::new(0);
static WALL: AtomicU64 = AtomicU64::new(0);
static WORK: AtomicU64 = AtomicU64::new(0);
static LONGEST: AtomicU64 = AtomicU64::new(0);
static STARTS: AtomicU64 = AtomicU64::new(0);
static PARTS: AtomicU64 = AtomicU64::new(0);
pub(super) static FIRST: AtomicU64 = AtomicU64::new(0);
pub(super) static FIRST_BYTES: AtomicU64 = AtomicU64::new(0);
pub(super) static AGAIN: AtomicU64 = AtomicU64::new(0);
pub(super) static AGAIN_BYTES: AtomicU64 = AtomicU64::new(0);
pub(super) static AGAIN_CLEAN: AtomicU64 = AtomicU64::new(0);

/// Adds the time since `from` to `to`; now.
pub(super) fn lap(to: &AtomicU64, from: Instant) -> Instant {
    let now = Instant::now();
    to.fetch_add((now - from).as_nanos() as u64, Relaxed);
    now
}

/// At the frame summary: the window's line, whose `pool` is the side it ran on (-1: the switch is off).
pub(super) fn window_ended(frames: f64) {
    let (threads, alternates) = mode();
    let side = if threads == 0 { -1 } else { i32::from(!SHARED_NOW.load(Relaxed)) };
    let ms = |a: &AtomicU64| format!("{:.2}", a.swap(0, Relaxed) as f64 / 1e6 / frames);
    let per = |a: &AtomicU64| format!("{:.1}", a.swap(0, Relaxed) as f64 / frames);
    let mib = |a: &AtomicU64| format!("{:.2}", a.swap(0, Relaxed) as f64 / f64::from(1 << 20) / frames);
    let parts = PARTS.swap(0, Relaxed);
    let start_us = STARTS.swap(0, Relaxed) / 1000 / parts.max(1);
    tracing::info!(
        pool = side,
        look_ms = %ms(&LOOK),
        detach_ms = %ms(&DETACH),
        detached = %per(&DETACHED),
        take_ms = %ms(&TAKE),
        detile_ms = %ms(&WALL),
        longest_ms = %ms(&LONGEST),
        work_ms = %ms(&WORK),
        start_us,
        first = %per(&FIRST),
        first_mib = %mib(&FIRST_BYTES),
        again = %per(&AGAIN),
        again_mib = %mib(&AGAIN_BYTES),
        again_clean = %per(&AGAIN_CLEAN),
        "metal upload split, a frame"
    );
    if alternates {
        SHARED_NOW.fetch_xor(true, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads() {
        assert_eq!(parse(""), (0, false));
        assert_eq!(parse("0"), (0, false));
        assert_eq!(parse("1"), (THREADS, false));
        assert_eq!(parse("6"), (6, false));
        assert_eq!(parse("alt"), (THREADS, true));
    }

    #[test]
    fn every_item_lands_once_and_evenly() {
        let weights = [90, 10, 10, 10, 30, 30, 0, 0];
        let parts = split(&weights, 3);
        let mut all: Vec<usize> = parts.iter().flatten().copied().collect();
        all.sort_unstable();
        assert_eq!(all, (0..weights.len()).collect::<Vec<_>>());
        let heaviest = parts.iter().map(|p| p.iter().map(|&i| weights[i]).sum::<u64>()).max();
        assert_eq!(heaviest, Some(90));
    }
}
