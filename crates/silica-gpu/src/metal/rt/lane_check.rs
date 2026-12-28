//! A diagnostic of `SILICA_MTL4_RT_LANE` (to be taken out once it is answered): could a compute program read on the GPU
//! what is written beside the list in title memory, a compacted size or the title's copy of it? It would have to wait.
//! Looked at are the first [`LOOKS`] dispatches after the first such size.

use super::*;

const LOOKS: u64 = 200_000;
/// Dispatches looked at, those with a view over such a range, those whose memory cannot be told from their views.
static SEEN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static NAMED: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

pub(crate) fn looks() -> bool {
    crate::mac_switches::metal_rt_lane() && BESIDE_N.load(Ordering::Relaxed) != 0 && SEEN[0].load(Ordering::Relaxed) < LOOKS
}

/// A dispatch of the program `hash` and the title memory its views span; `None`: cannot be told.
pub(crate) fn look(hash: &str, views: Option<&[(u64, u64)]>) {
    SEEN[0].fetch_add(1, Ordering::Relaxed);
    let Some(views) = views else {
        SEEN[2].fetch_add(1, Ordering::Relaxed);
        return;
    };
    let Some(&(from, to)) = views.iter().find(|&&(from, to)| beside_in(from, to - from)) else { return };
    SEEN[1].fetch_add(1, Ordering::Relaxed);
    let mut named = NAMED.lock().unwrap_or_else(|e| e.into_inner());
    match named.iter_mut().find(|n| n.0 == hash) {
        Some(n) => n.1 += 1,
        None => {
            tracing::info!(hash, "metal rt: lane check: a view from {from:#x} to {to:#x} is over a size written beside the list");
            named.push((hash.to_owned(), 1));
        }
    }
}

pub(crate) fn tell() {
    static TOLD: AtomicU64 = AtomicU64::new(0);
    let [looked, over, untold] = [0, 1, 2].map(|k: usize| SEEN[k].load(Ordering::Relaxed));
    if looked != 0 && TOLD.swap(looked, Ordering::Relaxed) != looked {
        let named = NAMED.lock().unwrap_or_else(|e| e.into_inner());
        tracing::info!("metal rt: lane check: {looked} dispatches, {over} with a view over a size written beside the list {named:?}, {untold} whose memory cannot be told");
    }
}
