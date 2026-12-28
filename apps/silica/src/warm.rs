//! The warm-up: the title's shaders translated, and its pipelines made (`prebuild`), before a run. Its own file, as the
//! native launcher (apps/silica-mac) does it by the same code.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;

use crate::shader::{MAX_FILE, sources};

/// The warm-up (`--cache`): every distinct container found goes through
/// the shader cache `run` reads (`<cache>/shaders`, decision 0003), by the
/// same code, so a run finds it translated or refused. With `pipelines`,
/// then the shader pack's pipelines go into the pipeline library
/// (`prebuild`).
pub fn warm(paths: Vec<PathBuf>, jobs: Option<usize>, pipelines: bool) -> Result<()> {
    let paths = crate::default_paths(paths)?;
    let shaders = silica_core::Config::load()?.cache_subdir("shaders")?;
    let Some(dir) = silica_gpu::shader_cache::use_shader_cache(shaders.clone()) else {
        anyhow::bail!("no shader cache in {}", shaders.display());
    };
    let threads = thread_count(jobs);
    // The pre-build's key listing (diagnostics) translates nothing.
    if pipelines && std::env::var_os("SILICA_PREBUILD_KEYS").is_some() {
        return crate::prebuild::run(&paths, threads);
    }
    let started = std::time::Instant::now();
    let seen = Mutex::new(HashSet::new());
    // Containers already cached, translated now, refused now.
    let counts = [const { AtomicUsize::new(0) }; 3];
    for root in &paths {
        for entry in walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
        {
            if !entry.file_type().is_file() || entry.metadata().map_or(0, |m| m.len()) > MAX_FILE {
                continue;
            }
            let Ok(data) = std::fs::read(entry.path()) else {
                continue;
            };
            let jobs = sources(&data);
            let next = AtomicUsize::new(0);
            std::thread::scope(|s| {
                let workers: Vec<_> = (0..threads.min(jobs.len()))
                    .map(|_| {
                        s.spawn(|| {
                            while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                                let Some(bytes) = job.bytes() else { continue };
                                // As the title passes it: the container's own size
                                // (a raw source runs on to the end of the file).
                                let size = bytes.get(0x18..0x1c).map_or(0, |b| {
                                    u32::from_le_bytes(b.try_into().expect("4")) as usize
                                });
                                let container = &bytes[..size.min(bytes.len())];
                                let hash = blake3::hash(container);
                                if !lock(&seen).insert(hash) {
                                    continue;
                                }
                                let one = std::time::Instant::now();
                                let (done, cached) =
                                    silica_gpu::shader_cache::host_shader(container);
                                let k = if cached {
                                    0
                                } else if done.is_ok() {
                                    1
                                } else {
                                    2
                                };
                                counts[k].fetch_add(1, Ordering::Relaxed);
                                tracing::debug!(
                                    hash = %&hash.to_hex()[..16],
                                    ms = one.elapsed().as_millis() as u64,
                                    cached,
                                    ok = done.is_ok(),
                                    "warm-up"
                                );
                            }
                        })
                    })
                    .collect();
                let [c, t, r] = &counts;
                report(
                    entry.path(),
                    jobs.len(),
                    "containers",
                    &next,
                    started,
                    &workers,
                    || {
                        let n = |a: &AtomicUsize| a.load(Ordering::Relaxed);
                        format!(
                            "; all files so far: {} cached, {} translated, {} refused",
                            n(c),
                            n(t),
                            n(r)
                        )
                    },
                );
            });
        }
    }
    let [cached, translated, refused] = counts.map(AtomicUsize::into_inner);
    let bytes: u64 = walkdir::WalkDir::new(&dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum();
    println!("cache        {} ({} MB)", dir.display(), bytes >> 20);
    println!(
        "containers   {} in {:.1} s: {cached} already cached, {translated} translated, {refused} refused",
        cached + translated + refused,
        started.elapsed().as_secs_f64()
    );
    if pipelines {
        crate::prebuild::run(&paths, threads)?;
    }
    Ok(())
}

/// Shows on stderr how far `workers` are through `file`'s `jobs` (`next`
/// hands them out) until they finish: on a terminal one line rewritten
/// every second, else a line every 10 s; then the file's last line.
pub(crate) fn report<T>(
    file: &Path,
    jobs: usize,
    what: &str,
    next: &AtomicUsize,
    started: std::time::Instant,
    workers: &[std::thread::ScopedJoinHandle<'_, T>],
    extra: impl Fn() -> String,
) {
    use std::io::IsTerminal;
    if workers.is_empty() {
        return;
    }
    let terminal = std::io::stderr().is_terminal();
    // The launcher's progress (tools/macos/game-launcher) reads the lines from a file: once a second there.
    let quick = terminal || std::env::var_os("SILICA_PREWARM").is_some();
    let every = std::time::Duration::from_secs(if quick { 1 } else { 10 });
    let line = || {
        // `next` counts jobs handed out; a worker still running holds one.
        let busy = workers.iter().filter(|w| !w.is_finished()).count();
        let taken = next.load(Ordering::Relaxed).min(jobs);
        let done = taken.saturating_sub(busy);
        format!(
            "{}: {done} of {jobs} {what} ({}%), {:.0} s{}",
            file.display(),
            done * 100 / jobs.max(1),
            started.elapsed().as_secs_f64(),
            extra()
        )
    };
    let mut shown = std::time::Instant::now();
    while !workers.iter().all(|w| w.is_finished()) {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if shown.elapsed() >= every {
            shown = std::time::Instant::now();
            if terminal {
                eprint!("\r{}", line());
            } else {
                eprintln!("{}", line());
            }
        }
    }
    eprintln!("{}{}", if terminal { "\r" } else { "" }, line());
}

/// The worker threads to use: `--jobs`, else one per core.
pub(crate) fn thread_count(jobs: Option<usize>) -> usize {
    jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
