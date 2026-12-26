//! `SILICA_METAL_RT_KEEP_INDICES_MB=<MiB>` (off unless set, 1 to 1024; needs `SILICA_METAL_RT=1`): the index lists an
//! update of a bottom level reads are decoded once and kept, instead of at every update. D3D12 lets an update move
//! vertices, never change indices, and driving through the city 83 of 100 bottom level builds are updates: 100 to 130
//! passes a frame wrote what they had written the frame before.
//!
//! A list is kept from a structure's second update in a row, in a pool of the size asked for; without room the list is
//! decoded as before. It is decoded anew every [`LOOKS_AGAIN`] updates, so that one decoded while the title's memory
//! was away does not stay, and goes with the structure's next full build.

use super::*;

/// What tells a geometry's index list from another: its address, format, triangles, vertices, whether its halves are
/// swapped, and its bytes.
type Key = [u64; 6];

/// Updates one decoding serves at most.
const LOOKS_AGAIN: u32 = 32;

struct Lists {
    buffer: crate::metal::pages::Ours,
    state: Mutex<State>,
}

struct State {
    free: Runs,
    used: u64,
    most: u64,
    /// Lists let go of, with the frame: their bytes are free once the GPU has run past it, as a position copy's are.
    resting: Vec<(u64, u64, u64)>,
}

/// Since the last line: geometries whose list was there already, lists decoded to be kept, updates that found no room.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn mb() -> u64 {
    static MB: OnceLock<u64> = OnceLock::new();
    *MB.get_or_init(|| {
        let mb = std::env::var("SILICA_METAL_RT_KEEP_INDICES_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|mb| (1..=1024).contains(mb)).unwrap_or(0);
        if crate::mac_switches::metal_rt() { mb } else { 0 }
    })
}

fn lists() -> Option<&'static Lists> {
    static LISTS: OnceLock<Option<Lists>> = OnceLock::new();
    let mb = if test_switch(32) { 1 } else { mb() };
    if mb == 0 {
        return None;
    }
    LISTS
        .get_or_init(|| {
            let size = mb << 20;
            let made = crate::metal::pages::Ours::new(size as usize)
                .map(|buffer| Lists { buffer, state: Mutex::new(State { free: Runs(BTreeMap::from([(0, size)])), used: 0, most: 0, resting: Vec::new() }) });
            match &made {
                Some(_) => tracing::info!("SILICA_METAL_RT_KEEP_INDICES_MB={mb}: the index lists of updated bottom levels are decoded once and kept"),
                None => tracing::warn!("SILICA_METAL_RT_KEEP_INDICES_MB={mb}: the pool could not be made; every update decodes its indices"),
            }
            made
        })
        .as_ref()
}

/// A bottom level's index lists, decoded: a place in the pool a geometry (`None`: it needs no pass).
pub(crate) struct Kept {
    at: u64,
    len: u64,
    geometries: Vec<(Key, Option<u64>)>,
    /// The list that decodes them went to the queue: what is submitted from then on reads them decoded.
    ready: std::sync::atomic::AtomicBool,
    uses: std::sync::atomic::AtomicU32,
}

impl Drop for Kept {
    fn drop(&mut self) {
        let Some(l) = lists() else { return };
        l.state.lock().unwrap_or_else(|e| e.into_inner()).resting.push((crate::frame::current(), self.at, self.len));
    }
}

impl Kept {
    pub(super) fn handed_over(&self) {
        self.ready.store(true, Ordering::Release);
    }

    /// Where geometry `i`'s decoded indices are.
    pub(super) fn place(&self, i: usize) -> Option<(Handle, u64)> {
        let at = self.geometries.get(i)?.1?;
        Some((lists()?.buffer.handle(), self.at + at))
    }
}

/// What a build does about its indices.
#[derive(Default)]
pub(super) struct Plan {
    /// Its geometries read these; `None`: decoded into the call's buffer.
    pub(super) lists: Option<Arc<Kept>>,
    /// They are to be decoded on this list first.
    pub(super) decode: bool,
    /// What the structure's record goes on with.
    pub(super) carried: Option<Arc<Kept>>,
}

fn key(g: &Geometry) -> Key {
    let d = &g.described;
    [d.ib, u64::from(d.index_format), u64::from(g.triangles()), u64::from(d.vertices), u64::from(d.swap), g.index_len]
}

/// The plan for `job`, whose place `standing` is built at now.
pub(super) fn plan(job: &Job, standing: Option<&Built>) -> Plan {
    let Some(l) = lists() else { return Plan::default() };
    // From the second update in a row of a structure that can be refitted.
    let Some(s) = standing.filter(|s| !job.top && job.flags & 0x20 != 0 && !s.top && !s.empty && !s.shared && s.usage & 1 != 0 && s.updates > 0) else {
        return Plan::default();
    };
    if let Some(k) = &s.indices
        && k.geometries.iter().map(|g| g.0).eq(job.geometries.iter().map(key))
        && k.uses.fetch_add(1, Ordering::Relaxed) < LOOKS_AGAIN
    {
        let ready = k.ready.load(Ordering::Acquire);
        if ready {
            COUNTS[0].fetch_add(k.geometries.iter().filter(|g| g.1.is_some()).count() as u64, Ordering::Relaxed);
        }
        return Plan { lists: ready.then(|| k.clone()), decode: false, carried: Some(k.clone()) };
    }
    let mut len = 0;
    let geometries: Vec<_> = job
        .geometries
        .iter()
        .map(|g| {
            let bytes = index_bytes(g);
            let at = (bytes > 0).then_some(len);
            len += bytes;
            (key(g), at)
        })
        .collect();
    if len == 0 {
        return Plan::default();
    }
    let at = {
        let mut s = l.state.lock().unwrap_or_else(|e| e.into_inner());
        let finished = crate::metal::memory::finished_frame();
        let State { free, used, resting, .. } = &mut *s;
        resting.retain(|&(frame, at, len)| {
            let rests = frame + RESTING_FRAMES > finished;
            if !rests {
                free.give(at, len);
                *used -= len;
            }
            rests
        });
        let Some(at) = s.free.take(len) else {
            COUNTS[2].fetch_add(1, Ordering::Relaxed);
            return Plan::default();
        };
        s.used += len;
        s.most = s.most.max(s.used);
        at
    };
    COUNTS[1].fetch_add(1, Ordering::Relaxed);
    // The first turn is a part of the others, by the address, so that structures made together are not decoded together.
    let uses = (job.dest >> 8) as u32 % (LOOKS_AGAIN / 2);
    let lists = Arc::new(Kept { at, len, geometries, ready: Default::default(), uses: uses.into() });
    Plan { lists: Some(lists.clone()), decode: true, carried: Some(lists) }
}

/// The counts since the last line, for the log.
pub(super) fn tell() {
    let Some(l) = lists() else { return };
    let [there, decoded, no_room] = std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed));
    let (used, most) = {
        let s = l.state.lock().unwrap_or_else(|e| e.into_inner());
        (s.used, s.most)
    };
    tracing::info!(
        "metal rt: kept index lists: {there} geometries read theirs without a pass, {decoded} structures' decoded to be kept, {no_room} found no room; {:.1} MiB held, {:.1} at most (SILICA_METAL_RT_KEEP_INDICES_MB)",
        used as f64 / 1048576.0,
        most as f64 / 1048576.0
    );
}

/// Geometries served without a pass and lists decoded to be kept, for a test.
#[cfg(test)]
pub(crate) fn counts_for_test() -> [u64; 2] {
    std::array::from_fn(|i| COUNTS[i].load(Ordering::Relaxed))
}
