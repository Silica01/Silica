//! mac: the told slots made ahead on the native Metal path
//! (`WINMAC_METAL_HSYNC_AHEAD`, on by default; needs `WINMAC_HEAP_REPORTS=1`).
//! Taken from the mtl4 fork (`victory-gpu`, 3bfff89e).
//!
//! The heap sync before an execute makes the slots the title's patched
//! stores told of since the last one ([`super::reports::take`]). Most come
//! from the title's recording threads while its submit thread waits for the
//! title's order: the marks pile up and one execute makes them all, on the
//! chain from the lists to the GPU.
//!
//! With the switch a thread of ours (`winmac hsync ahead`) takes the marks
//! every [`PERIOD`] and makes their slots while the title records, in small
//! batches, so the sync before the execute finds fewer. A slot may be made
//! then: the title's store wrote its record before it set the mark (a record
//! whose mark comes later is found by the next taking), and a slot made
//! ahead is made by the same code as before, only sooner, under the same
//! stripe locks and key compare.
//!
//! The sync before an execute holds [`ROUND`] while it runs. A round in
//! progress sees [`WANTED`] and stops after its batch; the slots it took and
//! did not make are told again (`reports::put_back`), so the sync takes them.
//!
//! Forms: on (unset, `1`); `0` off; `alt` in every other frame-summary
//! window (~5 s), so one run gives both sides (the summary's `hsync_ahead`).
//!
//! Measured in mtl4 with `alt` (2026-12-05, street, 1080p): the sync before
//! executes -4.3 ms a frame, the frame -7.2 ms, +1.9 fps (medians), the GPU
//! the same. Here (2026-12-10, 1080p balanced, M5 16 GB, 11 on windows
//! against their neighbours): the sync before executes 9.8 -> 4.6 ms a
//! frame, the frame -4.8 ms, +1 fps (medians), the GPU the same.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Held by a round and by the sync before an execute.
static ROUND: Mutex<()> = Mutex::new(());
/// Syncs before an execute waiting for [`ROUND`]: a round stops at its next batch.
static WANTED: AtomicUsize = AtomicUsize::new(0);
/// Whether rounds run now (`alt` turns it over at each frame summary).
static NOW: AtomicBool = AtomicBool::new(false);
/// 0 off, 1 always, 2 alternating.
static MODE: AtomicU8 = AtomicU8::new(u8::MAX);

/// Between the end of a round and the next taking.
const PERIOD: Duration = Duration::from_micros(500);
/// Slots a round makes before it looks at [`WANTED`] again.
pub(crate) const BATCH: u32 = 240;

/// rounds, slots handed to the making, round ns, syncs that waited, their
/// wait ns, syncs before an execute, their ns.
static C: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

fn mode() -> u8 {
    let m = MODE.load(Relaxed);
    if m != u8::MAX {
        return m;
    }
    static ONCE: OnceLock<u8> = OnceLock::new();
    *ONCE.get_or_init(|| {
        let v = std::env::var("WINMAC_METAL_HSYNC_AHEAD").unwrap_or_default();
        let m = match v.trim() {
            "0" => 0,
            "alt" => 2,
            _ => 1,
        };
        let m = if crate::metal::on() { m } else { 0 };
        if m != 0 {
            NOW.store(true, Relaxed);
            tracing::info!(
                mode = %v,
                "metal: WINMAC_METAL_HSYNC_AHEAD: a thread makes the told slots ahead of the execute"
            );
        }
        MODE.store(m, Relaxed);
        m
    })
}

/// Whether the switch is on at all.
pub(crate) fn on() -> bool {
    mode() != 0
}

/// The sync before an execute: waits for a round in progress to stop, and
/// holds rounds off until dropped; starts the thread the first time. Its
/// time is counted for the frame summary.
pub(crate) struct Hold {
    _guard: MutexGuard<'static, ()>,
    since: Instant,
}

impl Drop for Hold {
    fn drop(&mut self) {
        C[5].fetch_add(1, Relaxed);
        C[6].fetch_add(self.since.elapsed().as_nanos() as u64, Relaxed);
    }
}

pub(crate) fn hold() -> Option<Hold> {
    if !on() {
        return None;
    }
    start();
    let since = Instant::now();
    WANTED.fetch_add(1, Relaxed);
    let guard = match ROUND.try_lock() {
        Ok(g) => g,
        Err(_) => {
            let t = Instant::now();
            let g = ROUND.lock().unwrap_or_else(|e| e.into_inner());
            C[3].fetch_add(1, Relaxed);
            C[4].fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
            g
        }
    };
    WANTED.fetch_sub(1, Relaxed);
    Some(Hold { _guard: guard, since })
}

fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("winmac hsync ahead".into()).spawn(|| {
            // `WINMAC_METAL_HSYNC_QOS=1` (off unless set): this thread promoted as the submit thread is with
            // `WINMAC_METAL_SUBMIT_QOS`, so its rounds keep up while driving (13 Dec, run 2320: 77k slots a frame in
            // 14 ms of rounds, and the sync before executes still 4.9 ms a frame).
            if std::env::var("WINMAC_METAL_HSYNC_QOS").is_ok_and(|v| v.trim() == "1") {
                let (ok, status, qos_rc, _) = crate::metal::bridge::promote_current_thread_qos(false);
                tracing::info!(ok, status, qos_rc, "metal hsync ahead thread promoted (WINMAC_METAL_HSYNC_QOS=1)");
            }
            loop {
                std::thread::sleep(PERIOD);
                if !NOW.load(Relaxed) || WANTED.load(Relaxed) != 0 {
                    continue;
                }
                let Ok(_round) = ROUND.try_lock() else { continue };
                let t = Instant::now();
                let handed = super::sync_told_ahead(&|| WANTED.load(Relaxed) != 0);
                C[0].fetch_add(1, Relaxed);
                C[1].fetch_add(handed, Relaxed);
                C[2].fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
            }
        });
    });
}

/// At the frame summary: whether the window just ended ran with rounds
/// (`1`) or not (`0`), `-1` with the switch off; `alt` turns it over. Also
/// the window's counts per frame: rounds, slots made ahead, round ms, syncs
/// that waited for a round, their wait ms, and the syncs before an execute
/// in ms (both sides of `alt`).
pub(crate) fn window_ended(frames: f64) -> (i32, [f64; 6]) {
    let c: [u64; 7] = std::array::from_fn(|i| C[i].swap(0, Relaxed));
    let per = |v: u64| v as f64 / frames.max(1.0);
    let counts = [per(c[0]), per(c[1]), per(c[2]) / 1e6, per(c[3]), per(c[4]) / 1e6, per(c[6]) / 1e6];
    let m = mode();
    if m == 0 {
        return (-1, counts);
    }
    let was = NOW.load(Relaxed);
    if m == 2 {
        NOW.store(!was, Relaxed);
    }
    (i32::from(was), counts)
}
