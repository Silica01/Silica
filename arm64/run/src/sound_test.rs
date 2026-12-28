//! `sound`: x86-64 code plays a quiet tone the way the title plays, through the COM objects of `host/audio.rs`, whose
//! methods it finds in their tables: no import and no address check sees these. Then once more while x86-64 code keeps
//! every processor busy. What the device had to fill with silence is counted.

use crate::{host, image};
use anyhow::{Context, Result, bail};
use silica_cross::TitleFn;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Instant;

pub fn run(path: &std::path::Path, seconds: f64) -> Result<i32> {
    let m = image::load(path, "sound-test.dll", &|dll, sym| host::resolve(dll, sym))?;
    let missing = image::UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if !missing.is_empty() {
        bail!("unresolved imports: {}", missing.join(" "));
    }
    let play = m.export("s_play").context("the image exports no s_play")?;
    let spin = m.export("s_spin").context("the image exports no s_spin")?;
    let (busy, processors) = (AtomicU32::new(1), std::thread::available_parallelism()?.get());
    let mut failed = 0;
    for (what, threads) in [("alone", 0), ("with every processor busy", processors)] {
        busy.store(1, Relaxed);
        let updates = (seconds * 100.0) as u32;
        let before = (host::audio::TAKEN.load(Relaxed), host::audio::MISSED.load(Relaxed));
        let (step, took) = std::thread::scope(|s| {
            for _ in 0..threads {
                // SAFETY: the image's export, of this signature; the word outlives the scope's threads.
                s.spawn(|| unsafe { TitleFn::<(*const u32,), ()>::at(spin).call((busy.as_ptr().cast_const(),)) });
            }
            let started = Instant::now();
            // SAFETY: the image's export, of this signature.
            let step = s.spawn(move || unsafe { TitleFn::<(u32,), i32>::at(play).call((updates,)) }).join();
            busy.store(0, Relaxed);
            (step.unwrap_or(-1), started.elapsed().as_secs_f64())
        });
        let taken = host::audio::TAKEN.load(Relaxed) - before.0;
        let missed = host::audio::MISSED.load(Relaxed) - before.1;
        // The stream's 10 ms updates have to go at the device's pace: neither at once nor late.
        let ok = step == 0 && taken > 0 && (took - seconds).abs() < 0.25 * seconds + 0.2 && missed * 100 < taken;
        failed += i32::from(!ok);
        println!(
            "{} {what}: {updates} updates of 10 ms in {took:.2} s, the device took {taken} frames, {missed} of them missing{}",
            if ok { "ok  " } else { "FAIL" },
            if step == 0 { String::new() } else { format!("; stopped at step {step}") }
        );
    }
    Ok(failed)
}
