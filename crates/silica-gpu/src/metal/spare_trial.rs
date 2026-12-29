//! Measuring (`SILICA_TITLE_SPARE=swap`): sends the title's background threads to the efficiency cores and back every three
//! seconds and logs what the frames of each stretch took. The order runs there and back, so that a drift cancels out.
//! `SILICA_LIST_PRIORITY=swap` does the same with the recording threads' priority (`list_priority`),
//! `SILICA_METAL_PRESENT_LATER=swap` with where the display's drawables are waited for (`present_later`).

use super::{list_priority, present_later};
use silica_os::thread::SPARE_TITLE;
use std::sync::Mutex;
use std::time::Instant;

const ORDER: [bool; 4] = [false, true, true, false];

#[derive(Clone, Copy)]
struct Sums {
    at: Instant,
    gpu_ns: u64,
    cpu_ns: u64,
    energy_nj: u64,
    fast_ns: u64,
}
struct Stretch {
    number: usize,
    changed: Instant,
    /// Taken half a second after the change: the frames under way belong to neither side.
    from: Option<Sums>,
    frames: u32,
    last: Instant,
    worst_ms: f64,
}

fn sums(at: Instant, gpu_ns: u64) -> Sums {
    #[allow(unused_mut)]
    let mut r = [0u64; 58];
    // The native version alone has macOS to ask; under Wine the figures stay 0.
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
        }
        // SAFETY: rusage_info_v6 is 464 bytes.
        unsafe { proc_pid_rusage(std::process::id() as i32, 6, r.as_mut_ptr()) };
    }
    Sums { at, gpu_ns, cpu_ns: (r[2] + r[3]) * 125 / 3, energy_nj: r[42], fast_ns: (r[38] + r[39]) * 125 / 3 }
}

pub(super) fn frame(now: Instant, gpu_ns: u64) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static NOW: Mutex<Option<Stretch>> = Mutex::new(None);
    if !*ON.get_or_init(|| list_priority::swaps() || present_later::swaps() || std::env::var("SILICA_TITLE_SPARE").is_ok_and(|v| v.trim() == "swap")) {
        return;
    }
    let mut s = NOW.lock().unwrap_or_else(|e| e.into_inner());
    let s = s.get_or_insert_with(|| Stretch { number: 0, changed: now, from: None, frames: 0, last: now, worst_ms: 0.0 });
    let Some(from) = s.from else {
        if (now - s.changed).as_millis() >= 500 {
            (s.from, s.frames, s.last, s.worst_ms) = (Some(sums(now, gpu_ns)), 0, now, 0.0);
        }
        return;
    };
    s.frames += 1;
    s.worst_ms = s.worst_ms.max((now - s.last).as_secs_f64() * 1e3);
    s.last = now;
    if (now - s.changed).as_millis() < 3000 {
        return;
    }
    let to = sums(now, gpu_ns);
    let (seconds, frames) = ((to.at - from.at).as_secs_f64(), f64::from(s.frames));
    tracing::info!(
        "spare trial: on={} frames={} frame_ms={:.2} worst_ms={:.0} gpu_ms={:.2} cpu_ms={:.1} watt={:.2} fast_ms={:.1}",
        u8::from(ORDER[s.number % ORDER.len()]),
        s.frames,
        seconds * 1e3 / frames,
        s.worst_ms,
        (to.gpu_ns - from.gpu_ns) as f64 / 1e6 / frames,
        (to.cpu_ns - from.cpu_ns) as f64 / 1e6 / frames,
        (to.energy_nj - from.energy_nj) as f64 / 1e9 / seconds,
        (to.fast_ns - from.fast_ns) as f64 / 1e6 / frames,
    );
    s.number += 1;
    if list_priority::swaps() {
        list_priority::raise(ORDER[s.number % ORDER.len()]);
    } else if present_later::swaps() {
        present_later::set(ORDER[s.number % ORDER.len()]);
    } else if let Some(set) = SPARE_TITLE.get() {
        set(ORDER[s.number % ORDER.len()]);
    }
    (s.changed, s.from) = (now, None);
}
