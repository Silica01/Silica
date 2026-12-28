//! mac: title memory as Metal buffers, with no copy (`SILICA_GPU=metal`).
//!
//! Each committed range of GPU-visible title memory is wrapped once as a
//! shared, untracked Metal buffer over the same pages
//! (`newBufferWithBytesNoCopy`), and stays resident. Metal refuses a wrap
//! over pages that are not committed (Wine maps them with no access), so a
//! wrap covers one commit: the title's `XMemVirtualAlloc` commits, our own
//! allocations the GPU reads, and mapped physical-page views. A wrap goes
//! before its memory is released or unmapped.
//!
//! The GPU address of title address `va` is its wrap's GPU address plus its
//! offset there ([`translate`]); a range that runs past its wrap's end has
//! no single GPU address, and is counted ([`crossings`]). Shaders that read
//! memory at addresses they compute find its wrap through the page table
//! (`super::pages`), which wraps enter as they come and go.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

use super::Handle;

/// One wrapped range.
#[derive(Debug)]
pub(crate) struct Wrap {
    pub(crate) len: usize,
    pub(crate) handle: Handle,
    /// Byte offset of this wrap's start within `handle` (0 for standalone
    /// wraps, non-zero for mapped views backed by a physical-section buffer).
    pub(crate) base_offset: usize,
    pub(crate) gpu: u64,
    /// Its id in the page tables (none: they had no room).
    pub(crate) id: Option<u32>,
    /// Unique wrap instance id (used by `descriptor::metal::USES` and `TYPED`
    /// so unmapping one mapped view of a shared section invalidates only that
    /// view's heap slots and typed views).
    pub(crate) wrap_id: u64,
    /// True if this wrap owns `handle` and must bury it on unwrap; false for
    /// views/virtual spans sharing a `PhysicalHeap` backing buffer.
    pub(crate) owned: bool,
    /// True once `translate` or `span` handed out this wrap to GPU work.
    pub(crate) touched: AtomicBool,
    /// mac (`SILICA_METAL_LAZY_RESIDENCY`): true while this wrap's buffer
    /// is not resident: a step of a large commit that nothing has used yet.
    pub(crate) lazy: AtomicBool,
    /// mac (`SILICA_METAL_ONE_ADDRESS`, [`one_wrap`]): set in a wrap made in the place of several, and in what is left of
    /// those: what was there before, for when a part of it is released.
    pub(crate) cut: Option<Cut>,
}

/// What [`one_wrap`] found where a wrap lies now.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cut {
    /// The slices of physical sections its buffer lies over.
    under: Vec<Under>,
    /// Where the wraps of the title's own memory began that begin in it, and their bytes: a commit is released by its start.
    began: Vec<(usize, usize)>,
}

impl Cut {
    /// What of it lies in `[from, to)`.
    fn part(&self, from: usize, to: usize) -> Cut {
        Cut {
            under: self.under.iter().filter_map(|s| s.part(from, to)).collect(),
            began: self.began.iter().copied().filter(|b| (from..to).contains(&b.0)).collect(),
        }
    }
}

/// A slice of a physical section under a wrap that is a buffer of its own ([`one_wrap`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Under {
    at: usize,
    len: usize,
    handle: Handle,
    base_offset: usize,
    gpu: u64,
}

impl Under {
    /// The part of it in `[from, to)`.
    fn part(&self, from: usize, to: usize) -> Option<Under> {
        let (at, end) = (self.at.max(from), (self.at + self.len).min(to));
        let off = at.wrapping_sub(self.at);
        (at < end).then(|| Under { at, len: end - at, handle: self.handle, base_offset: self.base_offset + off, gpu: self.gpu + off as u64 })
    }
}

impl Wrap {
    /// This wrap is handed to GPU work: it counts as touched, and a buffer
    /// that was left out of the residency set is resident when this
    /// returns.
    fn used(&self) {
        if !self.touched.load(Ordering::Relaxed) {
            self.touched.store(true, Ordering::Release);
        }
        if self.lazy.load(Ordering::Acquire) && !self.owned {
            // A view of a physical section made without residency
            // (`SILICA_METAL_ALIAS_LAZY`): the section's buffer is
            // resident when this returns, whichever of its views came
            // first.
            section_pages_used(self.handle, self.gpu, self.len);
            resident_now(self.handle, 0);
            self.lazy.store(false, Ordering::Release);
        } else if self.lazy.load(Ordering::Acquire) {
            // Resident first, then no longer lazy: a second thread that
            // finds the flag still set makes the same call and is back
            // only when the buffer is resident too.
            if let Some(m) = super::metal() {
                m.make_resident(self.handle);
            }
            if self.lazy.swap(false, Ordering::AcqRel) {
                LAZY[1].fetch_add(1, Ordering::Relaxed);
                LAZY[2].fetch_add(self.len as u64, Ordering::Relaxed);
            }
        }
    }
}

/// mac: `SILICA_METAL_LAZY_RESIDENCY=1` (off unless set): a commit of the
/// title's of [`LAZY_MIN`] bytes or more is wrapped as steps of [`lazy_step`]
/// bytes, each a buffer of its own that is not resident until something
/// hands it to GPU work: a lookup here ([`Wrap::used`]) or a page of it
/// named in the page tables (`super::pages`), the only ways a shader
/// reaches title memory. A page the title committed and never wrote is not
/// wired then, so it does not exist. Late in the scripted scene 1.65 of the
/// 2.97 GiB of such commits had never been written
/// (`SILICA_METAL_ZERO_SCAN`).
pub(crate) fn lazy_residency() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("SILICA_METAL_LAZY_RESIDENCY").is_ok_and(|v| v != "0"))
}

/// mac (`SILICA_METAL_ALIAS_LAZY`): the buffers of physical sections made
/// without residency (`crate::alias::MetalPhysicalHeap::new_lazy`), each
/// with its bytes and whether it has been made resident since.
static LAZY_SECTIONS: RwLock<BTreeMap<Handle, (usize, bool)>> = RwLock::new(BTreeMap::new());

/// `handle` is the buffer of a physical section of `len` bytes made without
/// residency: a view of it is wrapped as not resident ([`wrap_slice`]).
pub(crate) fn section_lazy(handle: Handle, len: usize) {
    LAZY_SECTIONS.write().unwrap_or_else(|e| e.into_inner()).insert(handle, (len, false));
}

/// The title's allocations made as many such sections: each one's bytes and its sections' buffers, for the log.
static LAZY_GROUPS: Mutex<Vec<(usize, Vec<Handle>)>> = Mutex::new(Vec::new());

/// The title asked for `len` bytes at once and got these sections.
pub(crate) fn lazy_group(len: usize, sections: Vec<Handle>) {
    LAZY_GROUPS.lock().unwrap_or_else(|e| e.into_inner()).push((len, sections));
}

/// For the alias pool's line: `<MiB>: <sections in use> of <sections>` for each such allocation.
pub(crate) fn lazy_groups() -> String {
    let groups = LAZY_GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    let sections = LAZY_SECTIONS.read().unwrap_or_else(|e| e.into_inner());
    let used = |handles: &[Handle]| handles.iter().filter(|h| sections.get(h).is_some_and(|s| s.1)).count();
    groups.iter().map(|(len, handles)| format!("{} MiB: {} of {}", len >> 20, used(handles), handles.len())).collect::<Vec<_>>().join("; ")
}

/// The section whose buffer is `handle` is gone.
pub(crate) fn section_gone(handle: Handle) {
    if LAZY_SECTIONS.read().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return;
    }
    let mut sections = LAZY_SECTIONS.write().unwrap_or_else(|e| e.into_inner());
    if sections.remove(&handle).is_some() {
        SECTION_PAGES.lock().unwrap_or_else(|e| e.into_inner()).remove(&handle);
    }
}

/// Whether `handle` is a section's buffer that is not resident yet.
pub(crate) fn section_waits(handle: Handle) -> bool {
    LAZY_SECTIONS.read().unwrap_or_else(|e| e.into_inner()).get(&handle).is_some_and(|s| !s.1)
}

/// A buffer left out of the residency set is handed to GPU work, or a page
/// of it is named in the page tables: resident when this returns. For a
/// section's buffer the bridge is asked once, not once for each of its
/// views; a second thread that finds it still waiting makes the same call
/// and is back only when the buffer is resident too.
///
/// `why`, counted for a section: 0 a lookup handed a view of it to GPU work,
/// 1 a page of it was named in the page tables.
pub(crate) fn resident_now(handle: Handle, why: usize) {
    let known = LAZY_SECTIONS.read().unwrap_or_else(|e| e.into_inner()).get(&handle).map(|s| s.1);
    if known == Some(true) {
        return;
    }
    if let Some(m) = super::metal() {
        m.make_resident(handle);
    }
    if known == Some(false)
        && let Some(s) = LAZY_SECTIONS.write().unwrap_or_else(|e| e.into_inner()).get_mut(&handle)
        && !s.1
    {
        s.1 = true;
        SECTION_WHY[why.min(1)].fetch_add(1, Ordering::Relaxed);
    }
}

/// The 64 KiB pages of sections made without residency that a view handed
/// to GPU work or named in the page tables has shown (by GPU address), keyed
/// by section handle so released sections drop their tracked pages.
static SECTION_PAGES: Mutex<BTreeMap<Handle, std::collections::BTreeSet<u64>>> = Mutex::new(BTreeMap::new());

/// A view of `len` bytes at GPU address `gpu` of the section whose buffer is
/// `handle` is used for the first time: its pages are counted.
pub(crate) fn section_pages_used(handle: Handle, gpu: u64, len: usize) {
    // Keep the section live through insertion. Otherwise section_gone can
    // remove the last pages between the membership check and the insert.
    let sections = LAZY_SECTIONS.read().unwrap_or_else(|e| e.into_inner());
    if len == 0 || !sections.contains_key(&handle) {
        return;
    }
    let mut pages = SECTION_PAGES.lock().unwrap_or_else(|e| e.into_inner());
    let entry = pages.entry(handle).or_default();
    for page in (gpu >> 16)..(gpu + len as u64).div_ceil(1 << 16) {
        entry.insert(page);
    }
}

/// Sections made resident by a lookup and by a page named ([`resident_now`]).
static SECTION_WHY: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// For the alias pool's line: the sections made resident by a lookup and
/// by a page named in the page tables; then, of the views mapped now onto
/// sections made without residency, their bytes and the bytes of those a
/// lookup has handed to GPU work; then the bytes of the distinct pages used
/// ([`SECTION_PAGES`]).
pub(crate) fn lazy_section_use() -> [u64; 5] {
    // Match the order in wrap_slice, which checks section_waits under WRAPS.
    let map = WRAPS.read().unwrap_or_else(|e| e.into_inner());
    let sections = LAZY_SECTIONS.read().unwrap_or_else(|e| e.into_inner());
    let (mut mapped, mut touched) = (0u64, 0u64);
    for w in map.values().filter(|w| !w.owned && sections.contains_key(&w.handle)) {
        mapped += w.len as u64;
        if w.touched.load(Ordering::Relaxed) {
            touched += w.len as u64;
        }
    }
    drop(map);
    // Snapshot page numbers under the locks. Count overlapping sections
    // only once, without rebuilding a tree while GPU work waits on us.
    let mut snapshot: Vec<u64> = {
        let pages = SECTION_PAGES.lock().unwrap_or_else(|e| e.into_inner());
        pages.values().flatten().copied().collect()
    };
    drop(sections);
    snapshot.sort_unstable();
    snapshot.dedup();
    let pages = snapshot.len() as u64;
    [SECTION_WHY[0].load(Ordering::Relaxed), SECTION_WHY[1].load(Ordering::Relaxed), mapped, touched, pages << 16]
}

/// (sections made without residency now, their bytes, those made resident
/// since, their bytes), for the alias pool's line (`super::poolheap`).
pub(crate) fn lazy_sections() -> [u64; 4] {
    let map = LAZY_SECTIONS.read().unwrap_or_else(|e| e.into_inner());
    let mut n = [0u64; 4];
    for &(len, resident) in map.values() {
        n[0] += 1;
        n[1] += len as u64;
        if resident {
            n[2] += 1;
            n[3] += len as u64;
        }
    }
    n
}

const LAZY_MIN: usize = 64 << 20;

/// The bytes of such a step (`SILICA_METAL_LAZY_STEP_MB`: a power of two from 1 to 32, 32 unless set). A step is wired
/// whole from its first use on, with the pages of it the title never wrote: driving, 44 steps of 32 MiB (1.4 GiB) stood
/// wired, most of them of the write-combined heap, of which the title writes a quarter.
fn lazy_step() -> usize {
    static STEP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *STEP.get_or_init(|| {
        let step = lazy_step_asked(std::env::var("SILICA_METAL_LAZY_STEP_MB").ok().as_deref());
        if step != 32 << 20 {
            tracing::info!("SILICA_METAL_LAZY_STEP_MB={}: large commits of the title's are wrapped in steps of that size", step >> 20);
        }
        step
    })
}

fn lazy_step_asked(value: Option<&str>) -> usize {
    match value.and_then(|v| v.trim().parse::<usize>().ok()) {
        Some(mb) if mb.is_power_of_two() && mb <= 32 => mb << 20,
        _ => 32 << 20,
    }
}

/// `[at, at + len)` cut where an address is a multiple of `step`: `(start, bytes)`.
fn steps_of(at: usize, len: usize, step: usize) -> impl Iterator<Item = (usize, usize)> {
    let end = at + len;
    std::iter::successors(Some(at), move |from| Some((from / step + 1) * step))
        .take_while(move |&from| from < end)
        .map(move |from| (from, ((from / step + 1) * step).min(end) - from))
}

/// Steps wrapped without residency (count), those made resident since
/// (count, bytes), and the bytes of all steps.
static LAZY: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The commits wrapped as steps: their start and whole length, for the
/// release that names only the start.
static SPLIT: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

/// (steps wrapped without residency, steps made resident since, their
/// bytes, the bytes of all steps), for the frame summary's line.
pub(crate) fn lazy_counts() -> [u64; 4] {
    std::array::from_fn(|i| LAZY[i].load(Ordering::Relaxed))
}

/// Monotonic unique id for every wrap and span instance.
static NEXT_WRAP_ID: AtomicU64 = AtomicU64::new(1);

fn next_wrap_id() -> u64 {
    NEXT_WRAP_ID.fetch_add(1, Ordering::Relaxed)
}

/// Wraps by their start.
static WRAPS: RwLock<BTreeMap<usize, Wrap>> = RwLock::new(BTreeMap::new());
/// Ranges asked for that ran past their wrap, and lookups that found none.
static CROSSINGS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
/// Bytes wrapped now, wraps Metal refused, and wrap-addition epoch (for
/// descriptor heaps to retry forgotten slots only after new memory arrives).
static WRAPPED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static WRAP_EPOCH: AtomicU64 = AtomicU64::new(0);
/// Incremented whenever any touched wrap or span is removed/replaced, or a new
/// wrap lands immediately adjacent to a touched wrap (so an existing segment's
/// resolved addresses or root-view spans could change).
static MOVE_EPOCH: AtomicU64 = AtomicU64::new(1);

/// Incremented each time a new wrap is added.
pub(crate) fn wrap_epoch() -> u64 {
    WRAP_EPOCH.load(Ordering::Acquire)
}

/// Epoch bumped only when an active mapping/span could change out from under a
/// recorded segment (letting `queue::pump` skip `stream.resolved` otherwise).
pub(crate) fn move_epoch() -> u64 {
    MOVE_EPOCH.load(Ordering::Acquire)
}

/// Where `va` is: its wrap's handle, its offset in that buffer (`offset`), its
/// offset from the wrap's start (`wrap_offset`, matching `pages::Table` pairs),
/// its GPU address, and the bytes left in the wrap from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) handle: Handle,
    pub(crate) offset: u64,
    pub(crate) wrap_offset: u64,
    pub(crate) gpu: u64,
    pub(crate) left: usize,
    /// The wrap's page-table id (`super::pages`).
    pub(crate) id: Option<u32>,
    /// Unique instance id of the wrap or span that produced this place.
    pub(crate) wrap_id: u64,
}

fn find(map: &BTreeMap<usize, Wrap>, va: usize) -> Option<Place> {
    let (&start, w) = map.range(..=va).next_back()?;
    let offset = va - start;
    (offset < w.len).then(|| {
        w.used();
        Place {
            handle: w.handle,
            offset: (w.base_offset + offset) as u64,
            wrap_offset: offset as u64,
            gpu: w.gpu + offset as u64,
            left: w.len - offset,
            id: w.id,
            wrap_id: w.wrap_id,
        }
    })
}

/// Where title address `va` (`len` bytes from it) is now, for a recorded
/// command submitted again (`stream::Stream::resolved`): its buffer, the
/// offset in it, the GPU address, and its page-table id; memory no wrap
/// holds, our scratch. Pins the wrap if called inside [`collecting`].
pub(crate) fn resolve(va: u64, len: u64) -> (super::Handle, u64, u64, u64, Option<u32>) {
    match translate(va, len) {
        Some(p) => (p.handle, p.offset, p.wrap_offset, p.gpu, p.id),
        None => super::pages::scratch().map_or((0, 0, 0, 0, None), |(handle, gpu)| (handle, 0, 0, gpu, None)),
    }
}

/// Resolves a root SRV/UAV read through a heap pair slot (`ROOT_SRV_VIEW` /
/// `ROOT_UAV_VIEW` / `ROOT_VIEW_OFFSET`), spanning contiguous mapped wraps so
/// shaders reading past a single 64 KiB physical-page view stay in bounds.
pub(crate) fn resolve_root_view(va: u64) -> (super::Handle, u64, u64, u64, Option<u32>) {
    match translate_root_view(va) {
        Some(p) => (p.handle, p.offset, p.wrap_offset, p.gpu, p.id),
        None => super::pages::scratch().map_or((0, 0, 0, 0, None), |(handle, gpu)| (handle, 0, 0, gpu, None)),
    }
}

/// Translates `va` for a root SRV/UAV bound through a descriptor-heap pair:
/// if adjacent mapped wraps continue past `va`'s wrap (e.g. 64 KiB XMem
/// physical-page views of a larger vertex/compute buffer), spans the
/// contiguous mapped run (up to the enclosing title buffer or a 16–32 MiB
/// aligned window, stopping at any unmapped gap) and ensures the span has a
/// heap pair slot (`Place::id`).
#[track_caller]
pub(crate) fn translate_root_view(va: u64) -> Option<Place> {
    crate::pager::looked_up(va, 1, std::panic::Location::caller());
    const CHUNK: u64 = 16 << 20;
    const MAX_BUF: u64 = 32 << 20;
    let buf = crate::shadow::buffer_holding(va, 1);
    let (lo_limit, hi_limit) = match buf {
        Some((start, len)) if len <= MAX_BUF => (start as usize, start.saturating_add(len) as usize),
        Some((start, len)) => {
            let end = start.saturating_add(len);
            let lo = (va & !(CHUNK - 1)).max(start);
            let hi = lo.saturating_add(2 * CHUNK).min(end);
            (lo as usize, hi as usize)
        }
        None => {
            let lo = va & !(CHUNK - 1);
            (lo as usize, lo.saturating_add(2 * CHUNK) as usize)
        }
    };
    let va_u = va as usize;
    // mac (`SILICA_PAGER_ARENA`): in the pager's arena the window ends with the step `va` lies in, where no
    // hand-out runs from one step into the next: each step is a buffer of its own, and a window over two is a
    // third buffer of 64 MiB over both.
    let (lo_limit, hi_limit) = crate::pager::within_step(va_u, lo_limit, hi_limit);
    let map = WRAPS.read().unwrap_or_else(|e| e.into_inner());
    let (&first, w) = match map.range(..=va_u).next_back() {
        Some((s, w)) if va_u - *s < w.len => (s, w),
        _ => {
            MISSES.fetch_add(1, Ordering::Relaxed);
            note_miss();
            return None;
        }
    };
    let first_end = first + w.len;
    // Fast path: this single wrap already reaches `hi_limit`, or no adjacent
    // wrap follows it. Use its existing wrap + page-table pair directly.
    let found = if first_end >= hi_limit || !map.contains_key(&first_end) {
        find(&map, va_u)
    } else {
        // Fast path for multi-wrap root views: if an existing span with a pair
        // id already covers `va` and reaches `hi_limit` (or ends at a gap),
        // use it directly without walking hundreds of 64 KiB wraps.
        let fast_span = {
            let spans = SPANS.read().unwrap_or_else(|e| e.into_inner());
            let max_len = SPAN_MAX.load(Ordering::Relaxed) as usize;
            let lowest = va_u.saturating_sub(max_len);
            spans
                .range((lowest, 0)..=(va_u, usize::MAX))
                .rev()
                .find(|&(&(s, l), w)| {
                    s + l > va_u && w.id.is_some() && (s + l >= hi_limit || !map.contains_key(&(s + l)))
                })
                .map(|(&(s, _), w)| {
                    let offset = va_u - s;
                    Place {
                        handle: w.handle,
                        offset: (w.base_offset + offset) as u64,
                        wrap_offset: offset as u64,
                        gpu: w.gpu + offset as u64,
                        left: w.len - offset,
                        id: w.id,
                        wrap_id: w.wrap_id,
                    }
                })
        };
        if let Some(p) = fast_span {
            Some(p)
        } else {
            // Walk forward over contiguous mapped wraps up to `hi_limit`, stopping
            // cleanly at the first unmapped gap rather than failing.
            let mut run_end = first_end;
            while run_end < hi_limit {
                let Some(next) = map.get(&run_end) else { break };
                run_end += next.len;
            }
            span_for_root_view(&map, va_u, first, run_end, lo_limit).or_else(|| find(&map, va_u))
        }
    };
    if let Some(p) = found {
        collect(p.handle);
    }
    found
}

/// Finds or builds a span covering `[va, run_end)` with an allocated heap pair
/// id, extending backward to contiguous wraps down to `lo_limit` so all root
/// views in the same chunk share one span. Under `WRAPS`' read lock (`map`).
fn span_for_root_view(map: &BTreeMap<usize, Wrap>, va: usize, first: usize, run_end: usize, lo_limit: usize) -> Option<Place> {
    let place_of = |start: usize, w: &Wrap| {
        let offset = va - start;
        Place {
            handle: w.handle,
            offset: (w.base_offset + offset) as u64,
            wrap_offset: offset as u64,
            gpu: w.gpu + offset as u64,
            left: w.len - offset,
            id: w.id,
            wrap_id: w.wrap_id,
        }
    };
    let find_key = |spans: &BTreeMap<(usize, usize), Wrap>, end: usize| -> Option<(usize, usize)> {
        let max_len = SPAN_MAX.load(Ordering::Relaxed) as usize;
        if end.saturating_sub(va) > max_len {
            return None;
        }
        let lowest = end.saturating_sub(max_len);
        spans.range((lowest, 0)..=(va, usize::MAX)).rev().find(|&(&(s, l), _)| s + l >= end).map(|(&k, _)| k)
    };
    // Read fast path: existing span already covers `[va, run_end)`.
    let need_pair_upgrade = {
        let spans = SPANS.read().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = find_key(&spans, run_end) {
            let w = &spans[&key];
            if w.id.is_some() {
                return Some(place_of(key.0, w));
            }
            true
        } else {
            false
        }
    };
    if need_pair_upgrade {
        let mut spans = SPANS.write().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = find_key(&spans, run_end) {
            let w = spans.get_mut(&key).unwrap();
            if w.id.is_none() {
                w.id = super::pages::add_pair(w.gpu, w.len as u64);
            }
            return Some(place_of(key.0, w));
        }
    }
    // Extend backward to contiguous wraps down to `lo_limit` so nearby meshes
    // share one span.
    let mut run_start = first;
    while run_start > lo_limit {
        let Some((&prev_start, prev)) = map.range(..run_start).next_back() else { break };
        if prev_start + prev.len != run_start || prev_start < lo_limit {
            break;
        }
        run_start = prev_start;
    }
    let first_wrap = map.get(&run_start)?;
    first_wrap.used();
    let (first_handle, first_base, first_gpu) = (first_wrap.handle, first_wrap.base_offset, first_wrap.gpu);
    let mut same_section = true;
    let mut next_base = first_base + first_wrap.len;
    let mut cur = run_start + first_wrap.len;
    while cur < run_end {
        let Some(next) = map.get(&cur) else { break };
        next.used();
        if next.handle != first_handle || next.base_offset != next_base {
            same_section = false;
        }
        next_base = next.base_offset + next.len;
        cur += next.len;
    }
    let run_len = cur - run_start;
    if cur <= va {
        return None;
    }
    let (mut wrap, new_handle) = if same_section {
        (
            Wrap {
                len: run_len,
                handle: first_handle,
                base_offset: first_base,
                gpu: first_gpu,
                id: None,
                wrap_id: next_wrap_id(),
                owned: false,
                touched: AtomicBool::new(true),
                lazy: AtomicBool::new(false),
                cut: None,
            },
            None,
        )
    } else {
        let m = super::metal()?;
        // mac (`SILICA_PAGER_ARENA`): a span over steps, said (the first of them).
        crate::pager::span_made(va, cur - va, run_start, run_len);
        note_span_made(run_signature(map, run_start, cur), run_len);
        span_asked(va, 0, run_start, run_len);
        let made = wrap_writable(m, run_start, run_len, false)?;
        (
            Wrap {
                len: run_len,
                handle: made.handle,
                base_offset: 0,
                gpu: made.gpu,
                id: None,
                wrap_id: next_wrap_id(),
                owned: true,
                touched: AtomicBool::new(true),
                lazy: AtomicBool::new(false),
                cut: None,
            },
            Some((m, made.handle)),
        )
    };
    let existing = {
        let mut spans = SPANS.write().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = find_key(&spans, cur) {
            let w = spans.get_mut(&key).unwrap();
            if w.id.is_none() {
                w.id = super::pages::add_pair(w.gpu, w.len as u64);
            }
            Some(place_of(key.0, w))
        } else if let Some(w) = spans.get_mut(&(run_start, run_len)) {
            if w.id.is_none() {
                w.id = super::pages::add_pair(w.gpu, w.len as u64);
            }
            Some(place_of(run_start, w))
        } else {
            wrap.id = super::pages::add_pair(wrap.gpu, run_len as u64);
            SPAN_MAX.fetch_max(run_len as u64, Ordering::Relaxed);
            let p = place_of(run_start, &wrap);
            spans.insert((run_start, run_len), wrap);
            return Some(p);
        }
    };
    if let Some((m, handle)) = new_handle {
        m.release(handle);
    }
    existing
}

/// mac, diagnostics (`SILICA_METAL_HITCH_MS`): the physical pages a run of
/// wraps `[start, end)` shows, as a number: the sequence of each wrap's
/// buffer, offset in it and length. Two runs with the same number show the
/// same pages in the same order, wherever they are mapped.
fn run_signature(map: &BTreeMap<usize, Wrap>, start: usize, end: usize) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for (_, w) in map.range(start..end) {
        for word in [w.handle, w.base_offset as u64, w.len as u64] {
            h = (h ^ word).wrapping_mul(0x0000_0100_0000_01b3);
            h ^= h >> 29;
        }
    }
    h
}

/// mac, diagnostics: spans made as buffers of their own, by whether a span
/// over the same physical pages ([`run_signature`]) was made before in this
/// run: never; within 8 frames; within 120; longer ago. Calls and bytes,
/// since the last [`take_span_counts`]. Sizes how much a store of spans kept
/// by their pages would save: each one made is an allocation the residency
/// set takes in, and each one let go one it gives up.
static SPAN_SEEN: Mutex<Option<std::collections::HashMap<u64, u64>>> = Mutex::new(None);
static SPANS_MADE: [[AtomicU64; 2]; 4] = [const { [const { AtomicU64::new(0) }; 2] }; 4];

fn note_span_made(signature: u64, len: usize) {
    let frame = crate::frame::current();
    let mut seen = SPAN_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let before = seen.get_or_insert_with(Default::default).insert(signature, frame);
    let kind = match before.map(|at| frame.saturating_sub(at)) {
        None => 0,
        Some(0..=8) => 1,
        Some(9..=120) => 2,
        Some(_) => 3,
    };
    SPANS_MADE[kind][0].fetch_add(1, Ordering::Relaxed);
    SPANS_MADE[kind][1].fetch_add(len as u64, Ordering::Relaxed);
}

/// [`SPANS_MADE`], taken: `(calls, bytes)` for spans over pages never spanned
/// before, spanned within 8 frames, within 120, and longer ago.
pub(crate) fn take_span_counts() -> [(u64, u64); 4] {
    std::array::from_fn(|i| (SPANS_MADE[i][0].swap(0, Ordering::Relaxed), SPANS_MADE[i][1].swap(0, Ordering::Relaxed)))
}

/// Spans: one wrap over a run of adjacent wraps, made for ranges that cross
/// wraps (the title's GPU heaps are physical pages the runtime maps one
/// 64 KiB view at a time, each its own wrap, so a buffer there spans many;
/// Metal takes one wrap over adjacent mapped views). Keyed by `(start, len)`
/// so a longer span from the same start never orphans a shorter one;
/// released with the first of their wraps that goes. Changed under `WRAPS`'
/// lock.
static SPANS: RwLock<BTreeMap<(usize, usize), Wrap>> = RwLock::new(BTreeMap::new());
/// The longest span made: one starting further below an address cannot hold it.
static SPAN_MAX: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Default)]
struct CachedWrap {
    start: u64,
    end: u64,
    base_offset: u64,
    base_gpu: u64,
    handle: Handle,
    id: Option<u32>,
    wrap_id: u64,
}

struct WrapCache {
    active: u32,
    next: usize,
    entries: [CachedWrap; 8],
}

impl WrapCache {
    const fn new() -> Self {
        Self {
            active: 0,
            next: 0,
            entries: [CachedWrap {
                start: 0,
                end: 0,
                base_offset: 0,
                base_gpu: 0,
                handle: 0,
                id: None,
                wrap_id: 0,
            }; 8],
        }
    }
}

thread_local! {
    static WRAP_CACHE: std::cell::RefCell<WrapCache> = const { std::cell::RefCell::new(WrapCache::new()) };
}

/// `SILICA_METAL_PUMP_WRAP_CACHE=1` (off unless
/// set). A pump looks every address of a batch's commands up in the wraps,
/// each lookup taking the wraps' lock; with the switch it keeps
/// the thread's cache of the last wraps found ([`WrapCacheGuard`]) for the
/// batch, as the heap slots' sync does, under the `BUILDING` it reads anyway.
pub(crate) fn pump_wrap_cache() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("SILICA_METAL_PUMP_WRAP_CACHE");
        if on {
            tracing::info!("SILICA_METAL_PUMP_WRAP_CACHE=1: a batch of submissions resolves its addresses with the thread's wrap cache");
        }
        on
    })
}

/// Scoped guard activating the thread-local 8-entry wrap translation cache.
/// Caller MUST hold `BUILDING.read()` for the entire lifetime of this guard
/// (drop this guard before dropping `BUILDING.read()`).
pub(crate) struct WrapCacheGuard;

impl WrapCacheGuard {
    pub(crate) fn enter() -> Self {
        WRAP_CACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.active == 0 {
                c.next = 0;
                for e in &mut c.entries {
                    e.end = 0;
                }
            }
            c.active += 1;
        });
        Self
    }
}

impl Drop for WrapCacheGuard {
    fn drop(&mut self) {
        WRAP_CACHE.with(|c| {
            let mut c = c.borrow_mut();
            c.active = c.active.saturating_sub(1);
            if c.active == 0 {
                for e in &mut c.entries {
                    e.end = 0;
                }
            }
        });
    }
}

/// The first address in `[va, va + len)` no wrap
/// holds, found by walking from the wrap holding `va` to the wrap that
/// starts where it ends, and so on; `None` where wraps hold all of it.
/// Where a view of the range is cut short, this is the page a wrap must
/// arrive on for the view to be made whole.
pub(crate) fn first_gap(va: u64, len: u64) -> Option<u64> {
    let map = WRAPS.read().unwrap_or_else(|e| e.into_inner());
    let end = va.saturating_add(len);
    let mut at = va;
    while at < end {
        match map.range(..=at as usize).next_back() {
            Some((&start, w)) if (at as usize) - start < w.len => at = (start + w.len) as u64,
            _ => return Some(at),
        }
    }
    None
}

/// The place of `va`, if it is in a wrap; `len` bytes from it lie in one
/// wrap, or in a span made over the run of adjacent wraps holding them
/// (else counted in [`crossings`], and the place in the first wrap given).
/// When called inside [`collecting`], pins the returned wrap while holding
/// `WRAPS`' read lock so a concurrent `unwrap` cannot bury it first.
#[track_caller]
pub(crate) fn translate(va: u64, len: u64) -> Option<Place> {
    translate_checked(va, len).map(|(p, _)| p)
}

/// Like [`translate`], also reporting whether the returned `Place` is a single
/// contiguous wrap (safe to range-cache for smaller sub-ranges while
/// `move_epoch` is unchanged) rather than a multi-wrap span.
#[track_caller]
pub(crate) fn translate_checked(va: u64, len: u64) -> Option<(Place, bool)> {
    crate::pager::looked_up(va, len, std::panic::Location::caller());
    if va == 0 {
        MISSES.fetch_add(1, Ordering::Relaxed);
        note_miss();
        return None;
    }
    if let Some(hit) = WRAP_CACHE.with(|c| {
        let c = c.borrow();
        if c.active == 0 {
            return None;
        }
        let end_need = va.checked_add(len.max(1))?;
        // `active`: the caller holds `BUILDING` for reading.
        if let Some(h) = super::places::held(va, end_need) {
            let d = va - h.start;
            return Some(Place {
                handle: h.handle,
                offset: h.base_offset + d,
                wrap_offset: d,
                gpu: h.base_gpu + d,
                left: (h.end - va) as usize,
                id: h.id,
                wrap_id: h.wrap_id,
            });
        }
        for e in &c.entries {
            if e.end != 0 && va >= e.start && end_need <= e.end {
                let d = va - e.start;
                return Some(Place {
                    handle: e.handle,
                    offset: e.base_offset + d,
                    wrap_offset: d,
                    gpu: e.base_gpu + d,
                    left: (e.end - va) as usize,
                    id: e.id,
                    wrap_id: e.wrap_id,
                });
            }
        }
        None
    }) {
        collect(hit.handle);
        return Some((hit, true));
    }
    let map = WRAPS.read().unwrap_or_else(|e| e.into_inner());
    let place = find(&map, va as usize);
    let mut is_single = true;
    let found = match place {
        Some(p) if (p.left as u64) < len => match span(&map, va as usize, len as usize) {
            Some(span) => {
                is_single = false;
                Some(span)
            }
            None => {
                CROSSINGS.fetch_add(1, Ordering::Relaxed);
                note_miss();
                place
            }
        },
        None => {
            MISSES.fetch_add(1, Ordering::Relaxed);
            note_miss();
            None
        }
        other => other,
    };
    if let Some(p) = found {
        collect(p.handle);
        if is_single && (p.left as u64) >= len && p.wrap_offset <= va && p.wrap_offset <= p.offset && p.wrap_offset <= p.gpu {
            WRAP_CACHE.with(|c| {
                let mut c = c.borrow_mut();
                if c.active > 0 {
                    let start = va - p.wrap_offset;
                    let end = va.saturating_add(p.left as u64);
                    let (base_offset, base_gpu) = (p.offset - p.wrap_offset, p.gpu - p.wrap_offset);
                    super::places::keep_held(va, &super::places::Held { start, end, base_offset, base_gpu, handle: p.handle, id: p.id, wrap_id: p.wrap_id });
                    let idx = c.next;
                    c.entries[idx] = CachedWrap {
                        start,
                        end,
                        base_offset: p.offset - p.wrap_offset,
                        base_gpu: p.gpu - p.wrap_offset,
                        handle: p.handle,
                        id: p.id,
                        wrap_id: p.wrap_id,
                    };
                    c.next = (idx + 1) & 7;
                }
            });
        }
    }
    found.map(|p| (p, is_single))
}

/// A span holding `[va, va + len)`: one made already, else one made now
/// over the run of adjacent wraps from the one holding `va` (`None` where a
/// gap breaks the run, or Metal refuses it). Under `WRAPS`' lock (`map`).
fn span(map: &BTreeMap<usize, Wrap>, va: usize, len: usize) -> Option<Place> {
    let end = va.checked_add(len)?;
    let find_span = |spans: &BTreeMap<(usize, usize), Wrap>| -> Option<Place> {
        let max_len = SPAN_MAX.load(Ordering::Relaxed) as usize;
        if len > max_len {
            return None;
        }
        let lowest = end.saturating_sub(max_len);
        let (&(start, _), w) = spans.range((lowest, 0)..=(va, usize::MAX)).rev().find(|&(&(s, l), _)| s + l >= end)?;
        let offset = va - start;
        Some(Place {
            handle: w.handle,
            offset: (w.base_offset + offset) as u64,
            wrap_offset: offset as u64,
            gpu: w.gpu + offset as u64,
            left: w.len - offset,
            id: w.id,
            wrap_id: w.wrap_id,
        })
    };
    {
        let spans = SPANS.read().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = find_span(&spans) {
            return Some(p);
        }
    }
    // The run: wraps each starting where the last ended, up to `end`.
    let (&first, w) = map.range(..=va).next_back()?;
    w.used();
    let first_handle = w.handle;
    let first_base = w.base_offset;
    let first_gpu = w.gpu;
    let mut same_section = true;
    let mut next_base = w.base_offset + w.len;
    let mut run_end = first + w.len;
    while run_end < end {
        match map.get(&run_end) {
            Some(next) => {
                next.used();
                if next.handle != first_handle || next.base_offset != next_base {
                    same_section = false;
                }
                next_base = next.base_offset + next.len;
                run_end += next.len;
            }
            None => return None,
        }
    }
    let run_len = run_end - first;
    // Fast path: all views in the run are consecutive slices of the same
    // physical-section MTLBuffer. Record a virtual span (zero Metal wrap, zero
    // residency churn) so unmapping any constituent view still invalidates
    // slots/typed views made from it.
    let (wrap, new_handle) = if same_section {
        (
            Wrap {
                len: run_len,
                handle: first_handle,
                base_offset: first_base,
                gpu: first_gpu,
                id: None,
                wrap_id: next_wrap_id(),
                owned: false,
                touched: AtomicBool::new(true),
                lazy: AtomicBool::new(false),
                cut: None,
            },
            None,
        )
    } else {
        let m = super::metal()?;
        // mac (`SILICA_PAGER_ARENA`): a span over steps of the pager's arena, said (the first of them).
        crate::pager::span_made(va, len, first, run_len);
        note_span_made(run_signature(map, first, run_end), run_len);
        span_asked(va, len, first, run_len);
        let made = wrap_writable(m, first, run_len, false)?;
        (
            Wrap {
                len: run_len,
                handle: made.handle,
                base_offset: 0,
                gpu: made.gpu,
                id: None,
                wrap_id: next_wrap_id(),
                owned: true,
                touched: AtomicBool::new(true),
                lazy: AtomicBool::new(false),
                cut: None,
            },
            Some((m, made.handle)),
        )
    };
    let (w_handle, w_base, w_gpu, w_len, w_wrap_id) = (wrap.handle, wrap.base_offset, wrap.gpu, wrap.len, wrap.wrap_id);
    let existing = {
        let mut spans = SPANS.write().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = find_span(&spans) {
            Some(p)
        } else if let Some(w) = spans.get(&(first, run_len)) {
            let offset = va - first;
            Some(Place {
                handle: w.handle,
                offset: (w.base_offset + offset) as u64,
                wrap_offset: offset as u64,
                gpu: w.gpu + offset as u64,
                left: w.len - offset,
                id: None,
                wrap_id: w.wrap_id,
            })
        } else {
            SPAN_MAX.fetch_max(run_len as u64, Ordering::Relaxed);
            spans.insert((first, run_len), wrap);
            None
        }
    };
    if let Some(p) = existing {
        // Another thread raced and inserted a covering span first; nobody
        // has seen `made.handle` yet, so release it immediately.
        if let Some((m, handle)) = new_handle {
            m.release(handle);
        }
        return Some(p);
    }
    let offset = va - first;
    Some(Place {
        handle: w_handle,
        offset: (w_base + offset) as u64,
        wrap_offset: offset as u64,
        gpu: w_gpu + offset as u64,
        left: w_len - offset,
        id: None,
        wrap_id: w_wrap_id,
    })
}

/// `SILICA_METAL_WRAP_FAST=1` (off unless set). A
/// wrap that overlaps none there is releases and changes no wrap, so it does
/// not need [`BUILDING`] for writing: it is added under the wraps' own lock.
/// Every wrap took `BUILDING` for writing, and every heap slot built on a
/// recording thread takes it for reading: while the world streams in (300
/// wraps a second) each recording thread stood 7 ms of a 49 ms frame waiting
/// to read it in `MetalHeap::sync_changed`, a third of the time it had work.
/// A slot that looked for the wrap just before it was added and missed is
/// made again by `wraps_arrived`, or by its own look at the wraps' epoch
/// after it noted the miss.
fn wrap_fast() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("SILICA_METAL_WRAP_FAST");
        if on {
            tracing::info!("SILICA_METAL_WRAP_FAST=1: a wrap that overlaps no other is added without the slot builders' lock");
        }
        on
    })
}

/// Whether a wrap of `map` holds a byte of `[at, at + len)`.
fn has_overlap(map: &BTreeMap<usize, Wrap>, at: usize, len: usize) -> bool {
    let end = at.saturating_add(len);
    map.range(at..end).next().is_some() || map.range(..at).next_back().is_some_and(|(&start, w)| start + w.len > at)
}

/// Registers a mapped physical-page view `[at, at + len)` backed by slice
/// `base_offset..base_offset + len` of an already-resident shared Metal buffer
/// `handle` (`gpu` is the slice's GPU address). No `newBufferWithBytesNoCopy`
/// call and no residency-set mutation occur.
pub(crate) fn wrap_slice(at: usize, len: usize, handle: Handle, base_offset: usize, gpu: u64) {
    if super::metal().is_none() || len == 0 || handle == 0 {
        return;
    }
    let mut fast = wrap_fast();
    loop {
        // mac: without the slot builders' lock while the range overlaps no wrap ([`wrap_fast`]).
        let _building = (!fast).then(|| BUILDING.write().unwrap_or_else(|e| e.into_inner()));
        let mut map = WRAPS.write().unwrap_or_else(|e| e.into_inner());
        if map
            .get(&at)
            .is_some_and(|w| w.len == len && w.handle == handle && w.base_offset == base_offset && w.gpu == gpu)
            || under_one(&map, Under { at, len, handle, base_offset, gpu })
        {
            return;
        }
        if fast && has_overlap(&map, at, len) {
            // Wraps to release: with the lock, from the start.
            fast = false;
            continue;
        }
        let removed = if fast { Removed::default() } else { remove_in(&mut map, at, len) };
        if !removed.is_empty() {
            drop(map);
            drop(_building);
            finish_removed(removed);
            continue;
        }
        let adj_touched = map.range(..at).next_back().is_some_and(|(&s, w)| s + w.len == at && w.touched.load(Ordering::Acquire))
            || map.get(&at.saturating_add(len)).is_some_and(|w| w.touched.load(Ordering::Acquire));
        // mac (`SILICA_METAL_ALIAS_LAZY`): a view of a section whose buffer is not resident yet.
        let lazy = section_waits(handle);
        let id = super::pages::added(at as u64, len as u64, gpu, lazy.then_some(handle));
        map.insert(
            at,
            Wrap {
                len,
                handle,
                base_offset,
                gpu,
                id,
                wrap_id: next_wrap_id(),
                owned: false,
                touched: AtomicBool::new(false),
                lazy: AtomicBool::new(lazy),
                cut: None,
            },
        );
        WRAPPED.fetch_add(len as u64, Ordering::Relaxed);
        WRAP_EPOCH.fetch_add(1, Ordering::Release);
        if adj_touched {
            MOVE_EPOCH.fetch_add(1, Ordering::AcqRel);
        }
        WRAPS_MADE[4][0].fetch_add(1, Ordering::Relaxed);
        WRAPS_MADE[4][1].fetch_add(len as u64, Ordering::Relaxed);
        drop(map);
        drop(_building);
        crate::descriptor::metal::wraps_arrived(at as u64, len as u64);
        return;
    }
}

/// mac, diagnostics: wraps made that are buffers of their own (each one an
/// allocation added to the residency set), by who asked: the title's commits
/// (`crate::title_memory_committed`), mapped views of physical pages that
/// are not slices of a Metal-backed section (`crate::physical_runs::mapped`),
/// the lists' own memory, others; calls and bytes, since the last
/// [`take_wrap_counts`]. And the mapped views that are slices (no allocation).
static WRAPS_MADE: [[AtomicU64; 2]; 5] = [const { [const { AtomicU64::new(0) }; 2] }; 5];

/// [`WRAPS_MADE`], taken: `(calls, bytes)` for commits, mapped views, lists,
/// others and slices.
pub(crate) fn take_wrap_counts() -> [(u64, u64); 5] {
    std::array::from_fn(|i| (WRAPS_MADE[i][0].swap(0, Ordering::Relaxed), WRAPS_MADE[i][1].swap(0, Ordering::Relaxed)))
}

/// Wraps `len` bytes of committed memory at `at` (page-aligned), unless a
/// wrap already starts there with that length. Ranges overlapping older
/// wraps replace them (the memory was released and committed again).
#[track_caller]
pub(crate) fn wrap(at: usize, len: usize) {
    let Some(m) = super::metal() else { return };
    if len == 0 {
        return;
    }
    let asked = std::panic::Location::caller().file();
    let who = if asked.ends_with("lib.rs") {
        0
    } else if asked.ends_with("physical_runs.rs") {
        1
    } else if asked.contains("list") {
        2
    } else {
        3
    };
    // mac: a large commit of the title's as steps that are resident once
    // used (`lazy_residency`).
    if who == 0 && len >= LAZY_MIN && lazy_residency() {
        wrap_in_steps(m, at, len, who, lazy_step());
        return;
    }
    wrap_range(m, at, len, who, false);
}

/// A large commit, `len` bytes at `at`, as buffers of their own of `step` bytes that wait for their first use.
fn wrap_in_steps(m: &super::Metal, at: usize, len: usize, who: usize, step: usize) {
    SPLIT.lock().unwrap_or_else(|e| e.into_inner()).insert(at, len);
    for (from, bytes) in steps_of(at, len, step) {
        wrap_range(m, from, bytes, who, true);
    }
}

/// mac (`SILICA_PAGER_ARENA`, `crate::pager`): a step of the pager's arena,
/// committed just now, wrapped; with `lazy` as a step of a large commit is:
/// not resident until used, where `SILICA_METAL_LAZY_RESIDENCY` is on.
pub(crate) fn wrap_step(at: usize, len: usize, lazy: bool) {
    let Some(m) = super::metal() else { return };
    wrap_range(m, at, len, 0, lazy && lazy_residency());
}

/// mac (`crate::pager`): whether the wrap that starts at `at` is one, and
/// its buffer still not resident (nothing has handed it to GPU work).
pub(crate) fn step_waits(at: usize) -> bool {
    WRAPS.read().unwrap_or_else(|e| e.into_inner()).get(&at).is_some_and(|w| w.lazy.load(Ordering::Acquire))
}

/// mac (`crate::pager`, a count): whether a lookup handed a wrap that starts in `[at, at + len)` to GPU work.
pub(crate) fn touched_in(at: usize, len: usize) -> bool {
    let map = WRAPS.read().unwrap_or_else(|e| e.into_inner());
    map.range(at..at + len).any(|(_, w)| w.touched.load(Ordering::Relaxed))
}

/// [`wrap`]'s one range; `lazy`: its buffer is not resident until used.
fn wrap_range(m: &super::Metal, at: usize, len: usize, who: usize, lazy: bool) {
    let mut fast = wrap_fast();
    loop {
        // mac: without the slot builders' lock while the range overlaps no wrap ([`wrap_fast`]).
        let _building = (!fast).then(|| BUILDING.write().unwrap_or_else(|e| e.into_inner()));
        let mut map = WRAPS.write().unwrap_or_else(|e| e.into_inner());
        if map.get(&at).is_some_and(|w| w.len == len) || cut_up(&map, at, len) {
            return;
        }
        if fast && has_overlap(&map, at, len) {
            // Wraps to release: with the lock, from the start.
            fast = false;
            continue;
        }
        // Remove any overlapping wraps before waiting for the GPU so no new
        // submission or heap mirror can pick them up while we drain.
        let removed = if fast { Removed::default() } else { remove_in(&mut map, at, len) };
        if !removed.is_empty() {
            drop(map);
            drop(_building);
            finish_removed(removed);
            continue;
        }
        let wrapped = match wrap_writable(m, at, len, lazy) {
            Some(w) => {
                let adj_touched = map.range(..at).next_back().is_some_and(|(&s, prev)| s + prev.len == at && prev.touched.load(Ordering::Acquire))
                    || map.get(&at.saturating_add(len)).is_some_and(|next| next.touched.load(Ordering::Acquire));
                if lazy {
                    LAZY[0].fetch_add(1, Ordering::Relaxed);
                    LAZY[3].fetch_add(len as u64, Ordering::Relaxed);
                }
                let id = super::pages::added(at as u64, len as u64, w.gpu, lazy.then_some(w.handle));
                map.insert(
                    at,
                    Wrap {
                        len,
                        handle: w.handle,
                        base_offset: 0,
                        gpu: w.gpu,
                        id,
                        wrap_id: next_wrap_id(),
                        owned: true,
                        touched: AtomicBool::new(false),
                        lazy: AtomicBool::new(lazy),
                        cut: None,
                    },
                );
                WRAPPED.fetch_add(len as u64, Ordering::Relaxed);
                WRAP_EPOCH.fetch_add(1, Ordering::Release);
                if adj_touched {
                    MOVE_EPOCH.fetch_add(1, Ordering::AcqRel);
                }
                WRAPS_MADE[who][0].fetch_add(1, Ordering::Relaxed);
                WRAPS_MADE[who][1].fetch_add(len as u64, Ordering::Relaxed);
                true
            }
            None => {
                if REFUSED.fetch_add(1, Ordering::Relaxed) == 0 {
                    tracing::warn!(at = format_args!("{at:#x}"), len, "metal: title memory could not be wrapped");
                }
                false
            }
        };
        drop(map);
        drop(_building);
        if wrapped {
            crate::descriptor::metal::wraps_arrived(at as u64, len as u64);
        }
        return;
    }
}

/// Releases every wrap that overlaps `[at, at + len)` (`len` 0: the wrap
/// starting at `at`). Before the memory is released or unmapped.
///
/// The GPU runs behind the title: work submitted before the title unmaps
/// memory may not have run yet, and it reaches the memory's physical pages
/// through the wrap, which the title may map elsewhere next for its own
/// data. So everything submitted runs first. On the D3D12 path such writes
/// land in copies of title memory instead.
/// Wraps `[at, at + len)` of title memory for the GPU with every page
/// temporarily writable so Metal maps the pages read-write in the GPU MMU
/// even when the write watch currently guards them read-only.
fn wrap_writable(m: &super::Metal, at: usize, len: usize, lazy: bool) -> Option<super::Wrapped> {
    // The watch opens its own blocks and guards none here until the buffer is made. They were opened and put back below as any
    // other read-only page: a block that a write fault opened in between was read-only again while the watch held it for open,
    // so the title's next write there was nobody's and ended the game (27 December 2026).
    let _open = crate::watch::kept_open(at, len);
    with_others_writable(at, len, || if lazy { m.wrap_deferred(at as *const u8, len) } else { m.wrap(at as *const u8, len) })
}

/// `make` with the read-only pages of `[at, at + len)` writable, and their protection put back after.
fn with_others_writable<T>(at: usize, len: usize, make: impl FnOnce() -> T) -> T {
    use silica_os::win::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualProtect, VirtualQuery,
    };
    let end = at.saturating_add(len);
    let mut changed = Vec::new();
    let mut here = at;
    while here < end {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a query of our own address space.
        if unsafe { VirtualQuery(here as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        let region_end = (info.BaseAddress as usize + info.RegionSize).min(end);
        if info.State == MEM_COMMIT && info.Protect != PAGE_READWRITE && info.Protect != PAGE_EXECUTE_READWRITE {
            let mut old = 0;
            // SAFETY: committed title memory, given its protection back below.
            if unsafe { VirtualProtect(here as *const _, region_end - here, PAGE_READWRITE, &mut old) } != 0 {
                changed.push((here, region_end - here, old));
            }
        }
        here = region_end.max(here + 1);
    }
    let made = make();
    for (from, bytes, old) in changed {
        let mut was = 0;
        // SAFETY: as above.
        unsafe { VirtualProtect(from as *const _, bytes, old, &mut was) };
        // Any CPU write that landed while the page was temporarily read-write
        // did not fault into `watch`; mark trackers over the range dirty.
        crate::watch::notify_written(from, bytes);
    }
    made
}

fn slice_wrap(s: &Under, id: Option<u32>, lazy: bool) -> Wrap {
    Wrap {
        len: s.len,
        handle: s.handle,
        base_offset: s.base_offset,
        gpu: s.gpu,
        id,
        wrap_id: next_wrap_id(),
        owned: false,
        touched: AtomicBool::new(false),
        lazy: AtomicBool::new(lazy),
        cut: None,
    }
}

/// A buffer of its own over the title's `[from, end)`, as a wrap that holds `[from, to)`: `end` is where the last page does.
fn own_wrap(m: &super::Metal, from: usize, to: usize, end: usize, touched: bool, cut: Cut) -> Option<Wrap> {
    let lazy = lazy_residency();
    let w = wrap_writable(m, from, end - from, lazy)?;
    if lazy {
        LAZY[0].fetch_add(1, Ordering::Relaxed);
        LAZY[3].fetch_add((end - from) as u64, Ordering::Relaxed);
    }
    Some(Wrap {
        len: to - from,
        handle: w.handle,
        base_offset: 0,
        gpu: w.gpu,
        id: super::pages::added(from as u64, (end - from) as u64, w.gpu, lazy.then_some(w.handle)),
        wrap_id: next_wrap_id(),
        owned: true,
        touched: AtomicBool::new(touched),
        lazy: AtomicBool::new(lazy),
        cut: Some(cut),
    })
}

/// `[from, to)` stays when the rest of the wrap over it that [`one_wrap`] made is released: the slices under it are wrapped
/// as such again, and the title's own memory between them as a buffer of its own.
fn wrap_again(map: &mut BTreeMap<usize, Wrap>, from: usize, to: usize, cut: &Cut, touched: bool) {
    let mut own = Vec::new();
    let mut here = from;
    for s in &cut.under {
        own.push((here, s.at));
        here = s.at + s.len;
        let lazy = section_waits(s.handle);
        let id = super::pages::added(s.at as u64, s.len as u64, s.gpu, lazy.then_some(s.handle));
        map.insert(s.at, Wrap { touched: AtomicBool::new(touched), ..slice_wrap(s, id, lazy) });
        WRAPPED.fetch_add(s.len as u64, Ordering::Relaxed);
    }
    own.push((here, to));
    for (from, to) in own.into_iter().filter(|(from, to)| from < to) {
        // To the end of its last page, as far as there is memory: the next wrap begins where this one ends.
        let end = to.next_multiple_of(64 << 10).min(map.get(&to).map_or(to, |next| to + next.len));
        let Some(w) = super::metal().and_then(|m| own_wrap(m, from, to, end, touched, cut.part(from, to))) else {
            tracing::warn!("metal one address: {from:#x}+{:#x} could not be wrapped again", to - from);
            continue;
        };
        map.insert(from, w);
        WRAPPED.fetch_add((to - from) as u64, Ordering::Relaxed);
    }
    WRAP_EPOCH.fetch_add(1, Ordering::Release);
}

/// Whether slice `s` lies under a wrap made in the place of several ([`one_wrap`]), as it is.
fn under_one(map: &BTreeMap<usize, Wrap>, s: Under) -> bool {
    let holder = map.range(..=s.at).next_back().filter(|(start, w)| **start + w.len > s.at);
    holder.and_then(|(_, w)| w.cut.as_ref()).is_some_and(|c| c.under.iter().any(|u| u.part(s.at, s.at + s.len) == Some(s)))
}

/// Whether `[at, at + len)` was wrapped and [`one_wrap`] has made room in it since: wraps hold all of it.
fn cut_up(map: &BTreeMap<usize, Wrap>, at: usize, len: usize) -> bool {
    let first = map.range(..=at).next_back().filter(|(start, w)| **start + w.len > at);
    let Some((mut here, mut cut)) = first.map(|(start, _)| (*start, false)) else { return false };
    while here < at + len {
        let Some(w) = map.get(&here) else { return false };
        cut |= w.cut.is_some();
        here += w.len;
    }
    cut
}

/// How [`one_wrap`] found a range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum One {
    /// One wrap holds it, or slices of a section that follow each other: it has one address.
    Already,
    /// Not all of it is wrapped.
    NotAll,
    /// It has a wrap of its own now: from, bytes, how many wraps held it before, and whether they were slices of sections.
    Made(usize, usize, usize, bool),
    /// It is left as it was: too long, or Metal refused the buffer.
    Left,
}

/// The wraps that hold `[lo, hi)` as (start, end), or how else it is held.
fn holders(map: &BTreeMap<usize, Wrap>, lo: usize, hi: usize) -> Result<Vec<(usize, usize)>, One> {
    let Some((&first, w)) = map.range(..=lo).next_back().filter(|(start, w)| **start + w.len > lo) else {
        return Err(One::NotAll);
    };
    let (mut run, mut end, mut follow, mut next) = (vec![(first, first + w.len)], first + w.len, !w.owned, w.base_offset + w.len);
    while end < hi {
        let Some(n) = map.get(&end) else { return Err(One::NotAll) };
        follow &= !n.owned && n.handle == w.handle && n.base_offset == next;
        next = n.base_offset + n.len;
        run.push((end, end + n.len));
        end += n.len;
    }
    if run.len() == 1 || follow { Err(One::Already) } else { Ok(run) }
}

/// mac (`SILICA_METAL_ONE_ADDRESS`, [`super::one_address`]): a title buffer `[from, to)` is held by one wrap when this
/// returns, so the GPU reaches it under one address. Where several held it they make room for one of its own: those inside it
/// go, the first ends where it begins, the last begins where it ends, and both stay parts of the buffers they were. What was
/// made from them (heap slots, typed views, page table entries) is made again from the wraps there are now; work in flight
/// keeps the old ones until it is done.
///
/// `slices_only`: buffers of their own are left as they are.
pub(crate) fn one_wrap(from: usize, to: usize, slices_only: bool) -> One {
    const PAGE: usize = 64 << 10;
    /// A buffer longer than the first does not move the edges, and nothing longer than the second is made.
    const MOST: [usize; 2] = [64 << 20, super::one_address::MOST as usize];
    let Some(m) = super::metal() else { return One::Left };
    if from < PAGE || to <= from {
        return One::Already;
    }
    let look = holders(&WRAPS.read().unwrap_or_else(|e| e.into_inner()), from, to);
    if let Err(how) = look {
        return how;
    }
    // The page tables go by 64 KiB pages, so it begins with one. No other buffer of the title's is cut by the new edges: the
    // range grows until none lies over one.
    let (mut lo, mut hi) = (from & !(PAGE - 1), to.next_multiple_of(256));
    for _ in 0..16 {
        let was = (lo, hi);
        for edge in [lo, hi] {
            if let Some((start, len)) = crate::shadow::buffer_holding(edge as u64 - 1, 2).filter(|b| b.1 as usize <= MOST[0]) {
                lo = lo.min(start as usize & !(PAGE - 1));
                hi = hi.max(((start + len) as usize).next_multiple_of(256));
            }
        }
        if (lo, hi) == was {
            break;
        }
    }
    let mut removed = Removed::default();
    let made = {
        let _building = BUILDING.write().unwrap_or_else(|e| e.into_inner());
        let mut map = WRAPS.write().unwrap_or_else(|e| e.into_inner());
        let run = match holders(&map, lo, hi) {
            Ok(run) => run,
            // The range that grew may reach memory that is not there: the buffer itself is, then.
            Err(One::NotAll) => {
                (lo, hi) = (from & !(PAGE - 1), to.next_multiple_of(256));
                match holders(&map, lo, hi) {
                    Ok(run) => run,
                    Err(how) => return how,
                }
            }
            Err(how) => return how,
        };
        let (first, last) = (run[0], run[run.len() - 1]);
        let (mut was, mut touched) = (Cut::default(), false);
        for (start, _) in &run {
            let w = &map[start];
            touched |= w.touched.load(Ordering::Acquire);
            match &w.cut {
                Some(c) => {
                    was.under.extend(&c.under);
                    was.began.extend(&c.began);
                }
                None if w.owned => was.began.push((*start, w.len)),
                None => was.under.push(Under { at: *start, len: w.len, handle: w.handle, base_offset: w.base_offset, gpu: w.gpu }),
            }
        }
        let slices = was.under.iter().map(|s| s.len).sum::<usize>() == last.1 - first.0;
        if slices {
            // Physical pages are mapped whole.
            hi = hi.next_multiple_of(PAGE).min(last.1);
        } else if slices_only {
            return One::Left;
        }
        let end = hi.next_multiple_of(PAGE).min(last.1);
        if end - lo > MOST[1] {
            return One::Left;
        }
        let Some(one) = own_wrap(m, lo, hi, end, touched, was.part(lo, hi)) else { return One::Left };
        let id = one.id;
        remove_spans_in(&[(lo, hi - lo)], &mut removed, true);
        let old: Vec<(usize, Wrap)> = run.iter().filter_map(|&(start, _)| Some((start, map.remove(&start)?))).collect();
        map.insert(lo, one);
        // What is left of the first and the last.
        let mut kept = Vec::new();
        for (start, from, to) in [(first.0, first.0, lo), (last.0, hi, last.1)] {
            let Some((_, w)) = old.iter().find(|(at, _)| *at == start).filter(|_| from < to) else { continue };
            let (off, lazy) = (from - start, w.lazy.load(Ordering::Acquire));
            let gpu = w.gpu + off as u64;
            let id = super::pages::added(from as u64, (to - from) as u64, gpu, lazy.then_some(w.handle));
            kept.push(w.handle);
            map.insert(
                from,
                Wrap {
                    len: to - from,
                    handle: w.handle,
                    base_offset: w.base_offset + off,
                    gpu,
                    id,
                    wrap_id: next_wrap_id(),
                    owned: w.owned,
                    touched: AtomicBool::new(w.touched.load(Ordering::Acquire)),
                    lazy: AtomicBool::new(lazy),
                    cut: w.owned.then(|| was.part(from, to)),
                },
            );
        }
        // The old wraps' pages go straight to the ones that hold them now: no shader finds one without.
        for (start, w) in old {
            if let Some(old_id) = w.id {
                let new = |from: u64, to: u64| {
                    let inside = (from as usize) < end && (to as usize) > lo;
                    if inside { id.map(|id| (id, PAGE as u32)) } else { most_of(&map, from as usize, to as usize) }
                };
                super::pages::moved(old_id, start as u64, w.len as u64, new);
                removed.moved.push(old_id);
            }
            removed.views.extend(crate::descriptor::metal::wrap_moved(w.wrap_id));
            if w.owned && !kept.contains(&w.handle) {
                removed.wraps.push(w);
            }
        }
        removed.any_unmapped = true;
        removed.needs_wait = true;
        WRAP_EPOCH.fetch_add(1, Ordering::Release);
        MOVE_EPOCH.fetch_add(1, Ordering::AcqRel);
        One::Made(lo, hi - lo, run.len(), slices)
    };
    // The ids go once the GPU is through with what may name them, the objects some frames on.
    let _ = finish_deferred(removed);
    crate::descriptor::metal::wraps_arrived(lo as u64, (hi - lo) as u64);
    made
}

/// Taken shared while a heap slot is built from title memory (the wrap
/// found, its texture buffer made or reused, the slot noted as made from
/// it: `descriptor::metal`), and exclusively before wraps are released, so
/// that a release cannot fall between those steps. One did: it left a slot
/// with a texture buffer whose buffer had left the residency set, and the
/// GPU faulted on it (deterministic per run, never alone in a test).
pub(crate) static BUILDING: RwLock<()> = RwLock::new(());

/// Metal objects over title memory that went (wraps, spans, their texture
/// buffers), with the frame they went in: lists the title recorded before
/// and submits after may still name them (copies, root views, vertex and
/// index buffers, indirect arguments take their GPU addresses when
/// recorded), so they are released only a few frames on, once the GPU has
/// run everything submitted by then.
static GRAVE: Mutex<VecDeque<(u64, Gone)>> = Mutex::new(VecDeque::new());

/// What [`GRAVE`] keeps: a Metal object, or memory of ours to free.
enum Gone {
    Object(super::Handle),
    Memory(usize),
}

/// Frames a gone object waits before its release.
const GRAVE_FRAMES: u64 = 4;

/// Releases `handle` once no list may still name it ([`GRAVE`]).
pub(crate) fn bury(handle: super::Handle) {
    // Named by a recorded segment or in-flight submission: released once none does.
    {
        let mut state = PIN_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let state = state.get_or_insert_with(PinState::default);
        if state.counts.contains_key(&handle) {
            state.buried.insert(handle);
            return;
        }
    }
    GRAVE.lock().unwrap_or_else(|e| e.into_inner()).push_back((crate::frame::current(), Gone::Object(handle)));
}

/// Releases a texture buffer view over title memory once no list may still name it.
pub(crate) fn bury_view(handle: super::Handle) {
    bury(handle);
}

/// Releases a wrap or span once no list may still name it.
fn bury_wrap(w: &Wrap) {
    bury(w.handle);
}

/// Frees memory of ours at `at` (a `VirtualAlloc`) once no list may still
/// read it, as [`bury`] releases objects.
pub(crate) fn bury_memory(at: *mut u8) {
    GRAVE.lock().unwrap_or_else(|e| e.into_inner()).push_back((crate::frame::current(), Gone::Memory(at as usize)));
}

/// Objects lists or in-flight submissions still name, under one lock so
/// `bury`, `Pins::drop` and `reap` cannot race between pin counts and the
/// buried set.
#[derive(Default)]
struct PinState {
    counts: crate::quick::Map<super::Handle, u32>,
    buried: crate::quick::Set<super::Handle>,
}

static PIN_STATE: Mutex<Option<PinState>> = Mutex::new(None);

/// The objects one recorded segment or in-flight submission names (wraps
/// and spans), each pinned once until dropped.
#[derive(Default)]
pub(crate) struct Pins {
    handles: crate::quick::Set<super::Handle>,
    /// True if any `translate` / `translate_root_view` missed or crossed a gap
    /// during this `collecting` scope.
    pub(crate) had_miss: bool,
}

impl Pins {
    /// Merges pins already acquired in `other` into `self`, releasing
    /// duplicate pin counts.
    pub(crate) fn extend_from(&mut self, mut other: Pins) {
        self.had_miss |= other.had_miss;
        if other.handles.is_empty() {
            return;
        }
        let mut duplicates = Vec::new();
        for h in other.handles.drain() {
            if !self.handles.insert(h) {
                duplicates.push(h);
            }
        }
        if !duplicates.is_empty() {
            unpin_handles(duplicates);
        }
    }
}

fn unpin_handles(handles: impl IntoIterator<Item = super::Handle>) {
    let mut to_grave = Vec::new();
    {
        let mut state = PIN_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let state = state.get_or_insert_with(PinState::default);
        for h in handles {
            if let Some(n) = state.counts.get_mut(&h) {
                *n -= 1;
                if *n == 0 {
                    state.counts.remove(&h);
                    if state.buried.remove(&h) {
                        to_grave.push(h);
                    }
                }
            }
        }
    }
    if to_grave.is_empty() {
        return;
    }
    let frame = crate::frame::current();
    let mut grave = GRAVE.lock().unwrap_or_else(|e| e.into_inner());
    for h in to_grave {
        grave.push_back((frame, Gone::Object(h)));
    }
}

impl Drop for Pins {
    fn drop(&mut self) {
        if !self.handles.is_empty() {
            unpin_handles(self.handles.drain());
        }
    }
}

thread_local! {
    /// Wraps `translate` pinned while a list records or resolves (`collecting`).
    static SINK: std::cell::RefCell<Option<Pins>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f`, returning with its result the wraps and spans `translate`
/// found and pinned meanwhile on this thread.
pub(crate) fn collecting<R>(f: impl FnOnce() -> R) -> (R, Pins) {
    let mut pins = Pins::default();
    let r = collecting_into(&mut pins, f);
    (r, pins)
}

/// Runs `f`, pinning wraps and spans `translate` finds directly into `pins`
/// so handles already pinned by the current segment skip `PIN_STATE` entirely.
pub(crate) fn collecting_into<R>(pins: &mut Pins, f: impl FnOnce() -> R) -> R {
    struct Guard<'a> {
        dst: &'a mut Pins,
        outer: Option<Pins>,
    }
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            if let Some(p) = SINK.with(|s| std::mem::replace(&mut *s.borrow_mut(), self.outer.take())) {
                *self.dst = p;
            }
        }
    }
    let taken = std::mem::take(pins);
    let outer = SINK.with(|s| s.borrow_mut().replace(taken));
    let _guard = Guard { dst: pins, outer };
    f()
}

fn note_miss() {
    SINK.with(|s| {
        if let Some(pins) = s.borrow_mut().as_mut() {
            pins.had_miss = true;
        }
    });
}

/// mac: pins `handle` as [`translate`] does when it finds it (a slot written from a kept buffer entry, which skips
/// the lookup).
pub(crate) fn pin(handle: super::Handle) {
    collect(handle);
}

fn collect(handle: super::Handle) {
    SINK.with(|s| {
        if let Some(pins) = s.borrow_mut().as_mut()
            && pins.handles.insert(handle)
        {
            let mut state = PIN_STATE.lock().unwrap_or_else(|e| e.into_inner());
            let state = state.get_or_insert_with(PinState::default);
            *state.counts.entry(handle).or_default() += 1;
        }
    });
}

/// Each present's frame and the serial submitted by then, oldest first.
static PRESENTS: Mutex<VecDeque<(u64, u64)>> = Mutex::new(VecDeque::new());

/// Page-table ids removed from unmapped wraps whose GPU work has not yet
/// completed: freed once their submission token has finished on the GPU so no
/// in-flight shader can read a reused pair slot.
static DEFERRED_IDS: Mutex<VecDeque<(u64, Vec<u32>)>> = Mutex::new(VecDeque::new());
/// mac: ids whose pairs still say where the memory is, as only another wrap holds it now ([`one_wrap`]): cleared and freed
/// likewise.
static MOVED_IDS: Mutex<VecDeque<(u64, Vec<u32>)>> = Mutex::new(VecDeque::new());

fn drain_deferred_ids() {
    super::queue::advance_finished_tokens();
    let mut ready = Vec::new();
    {
        let mut q = DEFERRED_IDS.lock().unwrap_or_else(|e| e.into_inner());
        while q.front().is_some_and(|(token, _)| super::queue::token_finished(*token)) {
            if let Some((_, ids)) = q.pop_front() {
                ready.extend(ids);
            }
        }
    }
    {
        let mut q = MOVED_IDS.lock().unwrap_or_else(|e| e.into_inner());
        while q.front().is_some_and(|(token, _)| super::queue::token_finished(*token)) {
            if let Some((_, ids)) = q.pop_front() {
                ready.extend(ids.into_iter().filter(|&id| super::pages::unmap_pair(id)));
            }
        }
    }
    if !ready.is_empty() {
        super::pages::free_ids(&ready);
    }
}

/// The newest frame all of whose submitted work the GPU has run, as [`reap`]
/// last found it (0 before any has).
static FINISHED: AtomicU64 = AtomicU64::new(0);

/// The newest frame all of whose submitted work the GPU has run: what was
/// submitted in it or before it (an upload, say) has been done, and any list
/// that has not run yet was submitted after it.
pub(crate) fn finished_frame() -> u64 {
    FINISHED.load(Ordering::Relaxed)
}

/// Once a frame: releases what went [`GRAVE_FRAMES`] frames or more before
/// a frame whose submitted work the GPU has run (it runs frames behind:
/// waiting for all of it to be done, the grave never emptied).
pub(crate) fn reap(frame: u64, last_serial: u64) {
    super::two_addresses::frame(frame);
    super::work_order::frame(frame);
    super::rt::lane_frame();
    // mac (`SILICA_METAL_GOVERNOR`): the device's memory, looked at once a frame; past its target the pass runs
    // without waiting for its turn.
    let for_target = super::governor::look(frame);
    if (frame.is_multiple_of(15) || for_target) && frame > 0 {
        super::texture::evict_unused(frame);
    }
    let Some(m) = super::metal() else { return };
    let done = m.completed();
    drain_deferred_ids();
    // The newest present whose work has all run.
    let mut finished = None;
    {
        let mut presents = PRESENTS.lock().unwrap_or_else(|e| e.into_inner());
        presents.push_back((frame, last_serial));
        while presents.front().is_some_and(|&(_, serial)| serial <= done) {
            finished = presents.pop_front().map(|(f, _)| f);
        }
    }
    let Some(finished) = finished else { return };
    FINISHED.store(finished, Ordering::Relaxed);
    let mut popped = Vec::new();
    {
        let mut grave = GRAVE.lock().unwrap_or_else(|e| e.into_inner());
        while grave.front().is_some_and(|&(at, _)| at + GRAVE_FRAMES <= finished) {
            if let Some((_, item)) = grave.pop_front() {
                popped.push(item);
            }
        }
    }
    if popped.is_empty() {
        return;
    }
    let mut objects = Vec::new();
    let mut memories = Vec::new();
    for item in popped {
        match item {
            Gone::Object(h) => objects.push(h),
            Gone::Memory(at) => memories.push(at),
        }
    }
    // Never release a handle that is still pinned; move it to `buried` so
    // it returns to the grave once its last pin drops.
    if !objects.is_empty() {
        let mut state = PIN_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let state = state.get_or_insert_with(PinState::default);
        objects.retain(|&h| {
            if state.counts.contains_key(&h) {
                state.buried.insert(h);
                false
            } else {
                true
            }
        });
    }
    for handle in objects {
        m.release(handle);
    }
    for at in memories {
        // SAFETY: memory of ours, no longer read.
        unsafe { silica_os::win::VirtualFree(at as *mut _, 0, silica_os::win::MEM_RELEASE) };
    }
}

/// Waits for the GPU to finish the work submitted so far, however long it
/// takes: the title reuses unmapped pages for its own data, so work still
/// to run there would write over it. Stops early only once the GPU has failed
/// a command buffer since it began (a queue in an error state may not move).
fn wait_for_gpu() {
    wait_for_serial(super::queue::pending_token());
}

/// Waits until the GPU has finished submission token `token` (with the same
/// error-state bailout as [`wait_for_gpu`]).
pub(crate) fn wait_for_serial(token: u64) {
    let Some(serial) = super::queue::serial_for_token(token) else { return };
    let Some(m) = super::metal() else { return };
    if m.completed() >= serial {
        super::queue::advance_finished_tokens();
        return;
    }
    let (started, errors) = (std::time::Instant::now(), m.errors());
    while m.completed() < serial {
        if m.errors() > 0 {
            // Once Metal enters an error state, encodeSignalEvent does not fire
            // on ignored command buffers even though completion handlers still
            // advance `m.completed()`. Avoid stalling 2 s per unmap.
            std::thread::sleep(std::time::Duration::from_millis(1));
            if m.errors() != errors || started.elapsed() > std::time::Duration::from_millis(200) {
                break;
            }
            continue;
        }
        if m.wait(serial, std::time::Duration::from_secs(2)) >= serial {
            break;
        }
        if m.errors() != errors {
            break;
        }
        // A submission that never finishes holds this thread, and with it
        // The title, for good and without a word: say so while waiting.
        let waited = started.elapsed().as_secs();
        if waited >= 4 && waited % 10 < 2 {
            tracing::warn!(
                serial,
                completed = m.completed(),
                seconds = waited,
                "metal: an unmapping is still waiting for the GPU to finish a submission"
            );
        }
    }
    super::queue::advance_finished_tokens();
    let waited = started.elapsed();
    if waited > std::time::Duration::from_secs(2) {
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 10 {
            tracing::warn!(ms = waited.as_secs_f64() * 1e3, "metal: an unmapping waited over 2 s for the GPU");
        }
    }
}

#[derive(Default)]
struct Removed {
    any_unmapped: bool,
    /// True if any removed wrap or span was ever handed out via `translate`
    /// or exposed in a page table, so in-flight GPU work may still access its
    /// physical pages or page-table id.
    needs_wait: bool,
    wraps: Vec<Wrap>,
    ids: Vec<u32>,
    views: Vec<Handle>,
    /// mac: ranges wrapped again, as the wrap over them went for a part of it ([`wrap_again`]).
    back: Vec<(usize, usize)>,
    /// mac: ids of wraps whose memory other wraps hold now ([`MOVED_IDS`]).
    moved: Vec<u32>,
}

impl Removed {
    fn is_empty(&self) -> bool {
        !self.any_unmapped && self.wraps.is_empty() && self.ids.is_empty() && self.views.is_empty()
    }
}

/// mac: GPU waits on unmapping title memory, for the frame summary: (waits,
/// ns waited). In a 2026-12-04 city run on a 24 GB M5 Pro there were none.
static UNMAP_WAITS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// (waits, ms waited) since the last call.
pub(crate) fn take_unmap_waits() -> (u64, f64) {
    (UNMAP_WAITS[0].swap(0, Ordering::Relaxed), UNMAP_WAITS[1].swap(0, Ordering::Relaxed) as f64 / 1e6)
}

fn finish_removed(removed: Removed) {
    for &(at, len) in &removed.back {
        crate::descriptor::metal::wraps_arrived(at as u64, len as u64);
    }
    // Wait for every command buffer submitted before removal only when a
    // removed wrap/span was ever exposed to GPU work (`translate` or page table).
    // Wraps that were never referenced by the GPU (e.g. CPU-detiled textures
    // and unused streaming pages) cannot be touched by in-flight commands.
    if removed.needs_wait {
        let started = std::time::Instant::now();
        wait_for_gpu();
        UNMAP_WAITS[0].fetch_add(1, Ordering::Relaxed);
        UNMAP_WAITS[1].fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
    super::pages::free_ids(&removed.ids);
    for v in removed.views {
        bury_view(v);
    }
    for w in &removed.wraps {
        bury_wrap(w);
    }
}

pub(crate) fn unwrap(at: usize, len: usize) {
    if super::metal().is_none() {
        return;
    }
    let removed = {
        let _building = BUILDING.write().unwrap_or_else(|e| e.into_inner());
        let mut map = WRAPS.write().unwrap_or_else(|e| e.into_inner());
        let len = if len == 0 { whole(&map, at) } else { len };
        remove_in(&mut map, at, len)
    };
    if !removed.is_empty() {
        // The title gives the pages to other data once its unmapping returns:
        // remove first so no newly submitted work can resolve them, then drain
        // everything already submitted before returning.
        finish_removed(removed);
    }
}

/// Unmaps a physical-section-backed view without draining the GPU pipeline:
/// its backing `MetalPhysicalHeap` buffer stays live and resident until freed,
/// page-table ids are deferred until in-flight work finishes, and the caller
/// records the returned serial so any later reuse of the same physical page
/// waits only if that serial is still running.
pub(crate) fn unwrap_deferred(at: usize, len: usize) -> Option<u64> {
    super::metal()?;
    let removed = {
        let _building = BUILDING.write().unwrap_or_else(|e| e.into_inner());
        let mut map = WRAPS.write().unwrap_or_else(|e| e.into_inner());
        let len = if len == 0 { whole(&map, at) } else { len };
        remove_in(&mut map, at, len)
    };
    finish_deferred(removed)
}

/// `SILICA_METAL_UNMAP_BATCH=1` (off unless set). An
/// `XMemUnmap` over many physical-page views (the title's GPU heaps are mapped
/// one 64 KiB view at a time) released each view by itself, taking
/// [`BUILDING`], the wraps and the spans for writing once a view; every heap
/// slot built on a recording thread and every submission reads `BUILDING`.
/// With the switch the views of one unmap are joined into runs and released
/// in one hold of the three ([`unwrap_deferred_batch`]).
pub(crate) fn unmap_batch() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("SILICA_METAL_UNMAP_BATCH");
        if on {
            tracing::info!("SILICA_METAL_UNMAP_BATCH=1: the views of one unmap are released in one hold of the slot builders' lock");
        }
        on
    })
}

/// The ranges `(start, length)` sorted and joined where they touch or
/// overlap; a length of 0 counts as 1.
fn coalesce_ranges(ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut intervals: Vec<(usize, usize)> = ranges
        .iter()
        .filter_map(|&(at, len)| {
            let end = at.saturating_add(len.max(1));
            (end > at).then_some((at, end))
        })
        .collect();
    intervals.sort_unstable_by_key(|&(s, _)| s);
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(intervals.len());
    for (s, e) in intervals {
        match merged.last_mut() {
            Some((_, last_e)) if s <= *last_e => *last_e = (*last_e).max(e),
            _ => merged.push((s, e)),
        }
    }
    merged.into_iter().map(|(s, e)| (s, e - s)).collect()
}

/// [`unwrap_deferred`] of every range of `ranges` (each with its length) in
/// one hold of `BUILDING`, the wraps and the spans: the serial to wait for
/// if any of them needs one.
pub(crate) fn unwrap_deferred_batch(ranges: &[(usize, usize)]) -> Option<u64> {
    if let [(at, len)] = *ranges {
        return unwrap_deferred(at, len);
    }
    if ranges.is_empty() {
        return None;
    }
    super::metal()?;
    let runs = coalesce_ranges(ranges);
    let removed = {
        let _building = BUILDING.write().unwrap_or_else(|e| e.into_inner());
        let mut map = WRAPS.write().unwrap_or_else(|e| e.into_inner());
        remove_ranges_in(&mut map, &runs)
    };
    finish_deferred(removed)
}

/// What [`unwrap_deferred`] does with what it took out, outside the locks:
/// the serial to wait for, if in-flight GPU work may still use any of it.
fn finish_deferred(removed: Removed) -> Option<u64> {
    if removed.is_empty() {
        return None;
    }
    for &(at, len) in &removed.back {
        crate::descriptor::metal::wraps_arrived(at as u64, len as u64);
    }
    if !removed.moved.is_empty() {
        MOVED_IDS.lock().unwrap_or_else(|e| e.into_inner()).push_back((super::queue::pending_token(), removed.moved));
    }
    let wait_token = if removed.needs_wait {
        // Lock-free FIFO token: never stalls the streaming thread on `flush_submits()`.
        let token = super::queue::pending_token();
        if super::queue::token_finished(token) {
            super::pages::free_ids(&removed.ids);
            None
        } else {
            if !removed.ids.is_empty() {
                DEFERRED_IDS.lock().unwrap_or_else(|e| e.into_inner()).push_back((token, removed.ids));
            }
            Some(token)
        }
    } else {
        super::pages::free_ids(&removed.ids);
        None
    };
    for v in removed.views {
        bury_view(v);
    }
    for w in &removed.wraps {
        bury_wrap(w);
    }
    wait_token
}

/// What a release that names only the start `at` releases: the commit
/// wrapped as steps that began there (which is forgotten), else the wrap
/// starting there.
fn whole(map: &BTreeMap<usize, Wrap>, at: usize) -> usize {
    if let Some(len) = SPLIT.lock().unwrap_or_else(|e| e.into_inner()).remove(&at) {
        return len;
    }
    // mac ([`one_wrap`]): the wrap that began there may be one with others now, or shorter.
    let holder = map.range(..=at).next_back().filter(|(start, w)| **start + w.len > at);
    let began = holder.and_then(|(_, w)| w.cut.as_ref()?.began.iter().find(|b| b.0 == at));
    began.map(|b| b.1).or_else(|| map.get(&at).map(|w| w.len)).unwrap_or(1)
}

fn remove_in(map: &mut BTreeMap<usize, Wrap>, at: usize, len: usize) -> Removed {
    remove_ranges_in(map, &[(at, len)])
}

/// The spans over any of `ranges` go; `moved`: the memory under them stays, and work in flight may still go by them.
fn remove_spans_in(ranges: &[(usize, usize)], removed: &mut Removed, moved: bool) {
    let mut spans = SPANS.write().unwrap_or_else(|e| e.into_inner());
    for &(at, len) in ranges {
        let end = at.saturating_add(len.max(1));
        let over: Vec<(usize, usize)> = spans.range(..(end, 0)).filter(|&(&(s, l), _)| s + l > at).map(|(&k, _)| k).collect();
        for key in over {
            if let Some(w) = spans.remove(&key) {
                removed.any_unmapped = true;
                removed.needs_wait = true;
                if moved {
                    removed.moved.extend(w.id);
                    removed.views.extend(crate::descriptor::metal::wrap_moved(w.wrap_id));
                } else {
                    if let Some(id) = w.id
                        && super::pages::unmap_pair(id)
                    {
                        removed.ids.push(id);
                    }
                    removed.views.extend(crate::descriptor::metal::wrap_gone(w.wrap_id));
                }
                if w.owned {
                    removed.wraps.push(w);
                }
            }
        }
    }
}

/// [`remove_in`] of every range `(start, length)` of `ranges`, in their
/// order, the spans' lock taken once.
fn remove_ranges_in(map: &mut BTreeMap<usize, Wrap>, ranges: &[(usize, usize)]) -> Removed {
    let mut removed = Removed::default();
    // Spans over any of it go first (with their typed views).
    remove_spans_in(ranges, &mut removed, false);
    for &(at, len) in ranges {
        // Wraps never overlap: walking back from the end, the ones that reach
        // past `at` come first, and the first that ends before it ends the run.
        let end = at.saturating_add(len);
        let overlapping: Vec<usize> =
            map.range(..end).rev().take_while(|&(&start, w)| start + w.len > at).map(|(&start, _)| start).collect();
        for start in overlapping {
            if let Some(w) = map.remove(&start) {
                removed.any_unmapped = true;
                let mut exposed = false;
                if let Some(id) = w.id {
                    let left = &*map;
                    let (live, was_exposed) =
                        super::pages::unmap(id, start as u64, w.len as u64, |lo, hi| most_of(left, lo as usize, hi as usize));
                    if live {
                        removed.ids.push(id);
                    }
                    exposed = was_exposed;
                }
                let views = crate::descriptor::metal::wrap_gone(w.wrap_id);
                let touched = w.touched.load(Ordering::Acquire);
                if touched || exposed || !views.is_empty() {
                    removed.needs_wait = true;
                }
                removed.views.extend(views);
                let w_len = w.len;
                // mac ([`one_wrap`]): what of it stays is wrapped again.
                if let Some(cut) = &w.cut {
                    for (from, to) in [(start, at), (end, start + w.len)] {
                        if from < to {
                            wrap_again(map, from, to, &cut.part(from, to), touched);
                            removed.back.push((from, to - from));
                        }
                    }
                }
                if w.owned {
                    removed.wraps.push(w);
                }
                WRAPPED.fetch_sub(w_len as u64, Ordering::Relaxed);
            }
        }
    }
    if removed.needs_wait {
        MOVE_EPOCH.fetch_add(1, Ordering::AcqRel);
    }
    removed
}

/// The wrap holding most of `[lo, hi)`: its page-table id and the bytes it
/// holds there.
fn most_of(map: &BTreeMap<usize, Wrap>, lo: usize, hi: usize) -> Option<(u32, u32)> {
    map.range(..hi)
        .rev()
        .take_while(|&(&start, w)| start + w.len > lo)
        .filter_map(|(&start, w)| Some((w.id?, ((start + w.len).min(hi) - start.max(lo)) as u32)))
        .max_by_key(|&(_, bytes)| bytes)
}

/// (bytes wrapped now, wraps, wraps refused, ranges past their wrap,
/// lookups outside every wrap) so far.
/// mac: objects waiting for release, for the frame summary: (pinned by a
/// list or submission, gone but still pinned, in the grave). Buried or grave
/// counts that only grow mean objects are never released.
pub(crate) fn held() -> (usize, usize, usize) {
    let (pinned, buried) = PIN_STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or((0, 0), |s| (s.counts.len(), s.buried.len()));
    (pinned, buried, GRAVE.lock().unwrap_or_else(|e| e.into_inner()).len())
}

/// mac: what is wrapped now, as (count, bytes): buffers of their own over
/// title memory, slices of a physical section's buffer, and spans that are
/// buffers of their own over views of sections (the same pages a second
/// time). For the line `SILICA_METAL_HITCH_MS` adds to the frame summary.
pub(crate) fn wrapped_by_kind() -> [(usize, usize); 4] {
    let mut kinds = [(0, 0); 4];
    for w in WRAPS.read().unwrap_or_else(|e| e.into_inner()).values() {
        let kind = usize::from(!w.owned);
        kinds[kind] = (kinds[kind].0 + 1, kinds[kind].1 + w.len);
    }
    for w in SPANS.read().unwrap_or_else(|e| e.into_inner()).values() {
        let kind = if w.owned { 2 } else { 3 };
        kinds[kind] = (kinds[kind].0 + 1, kinds[kind].1 + w.len);
    }
    kinds
}

/// mac, diagnostics (`SILICA_METAL_TWO_ADDRESSES`): the spans that are buffers of their own, so the same memory a second
/// time, by what they lie over: wraps that are buffers of their own, then slices of sections. `<count>/<MiB>` and the
/// first four of each.
pub(crate) fn spans_over() -> [String; 2] {
    let map = WRAPS.read().unwrap_or_else(|e| e.into_inner());
    let mut over = [const { Vec::new() }; 2];
    for (&(at, len), _) in SPANS.read().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, w)| w.owned) {
        over[usize::from(map.range(at..at + len).any(|(_, w)| !w.owned))].push((at, len));
    }
    over.map(|spans| {
        let first: Vec<String> = spans.iter().take(4).map(|(at, len)| format!("{at:#x}+{} KiB", len >> 10)).collect();
        format!("{}/{} {}", spans.len(), spans.iter().map(|s| s.1).sum::<usize>() >> 20, first.join(" "))
    })
}

/// mac, diagnostics (`SILICA_METAL_TWO_ADDRESSES`): the title's addresses whose memory the GPU can be given under more than
/// one, in order and joined: under a span that is a buffer of its own, or physical pages under a wrap made in the place of
/// several that other title addresses show too. `None` where nothing has changed since the last call.
pub(crate) fn reached_twice() -> Option<Vec<(u64, u64)>> {
    const PAGE: usize = 64 << 10;
    static LAST: Mutex<(u64, usize)> = Mutex::new((0, 0));
    let map = WRAPS.read().unwrap_or_else(|e| e.into_inner());
    let spans: Vec<(usize, usize)> =
        SPANS.read().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, w)| w.owned).map(|(&k, _)| k).collect();
    let now = (WRAP_EPOCH.load(Ordering::Acquire), spans.len());
    if std::mem::replace(&mut *LAST.lock().unwrap_or_else(|e| e.into_inner()), now) == now {
        return None;
    }
    // The physical pages of a wrap by title address: (address, page).
    let pages = |start: usize, w: &Wrap| -> Vec<(usize, u64)> {
        let own = [Under { at: start, len: w.len, handle: w.handle, base_offset: w.base_offset, gpu: w.gpu }];
        let slices = if w.owned { w.cut.as_ref().map_or(&[][..], |c| &c.under) } else { &own[..] };
        slices.iter().flat_map(|s| (0..s.len).step_by(PAGE).map(|off| (s.at + off, s.gpu + off as u64))).collect()
    };
    let mut shown: crate::quick::Map<u64, u32> = crate::quick::Map::default();
    for (&start, w) in map.iter() {
        for (_, page) in pages(start, w) {
            *shown.entry(page).or_default() += 1;
        }
    }
    let mut twice: crate::quick::Set<u64> = crate::quick::Set::default();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (at, len) in spans {
        for (&start, w) in map.range(at..at + len) {
            let pages = pages(start, w);
            if pages.is_empty() {
                out.push((start as u64, (start + w.len) as u64));
            }
            twice.extend(pages.iter().map(|p| p.1));
        }
    }
    for (&start, w) in map.iter().filter(|(_, w)| w.owned && w.cut.is_some()) {
        twice.extend(pages(start, w).iter().map(|p| p.1).filter(|page| shown.get(page).is_some_and(|n| *n > 1)));
    }
    if !twice.is_empty() {
        for (&start, w) in map.iter() {
            out.extend(pages(start, w).iter().filter(|p| twice.contains(&p.1)).map(|p| (p.0 as u64, (p.0 + PAGE) as u64)));
        }
    }
    out.sort_unstable();
    out.dedup_by(|next, last| {
        let joins = next.0 <= last.1;
        if joins {
            last.1 = last.1.max(next.1);
        }
        joins
    });
    Some(out)
}

/// mac, diagnostics (`SILICA_METAL_TWO_ADDRESSES`): the memory of `[from, to)` by where it really is, as (bytes from `from`,
/// how many, where): the same bytes are at the same place whichever title address shows them and whichever buffer they are
/// reached through.
pub(crate) fn real_places(from: u64, to: u64) -> Vec<(u64, u64, u64)> {
    /// Memory that is no section's is where the title has it, apart from the sections' addresses.
    const TITLE: u64 = 1 << 62;
    let map = WRAPS.read().unwrap_or_else(|e| e.into_inner());
    let (lo, hi) = (from as usize, to as usize);
    let mut out: Vec<(u64, u64, u64)> = Vec::new();
    let mut put = |at: usize, len: usize, place: u64| match out.last_mut() {
        Some((off, n, last)) if *off + *n == (at - lo) as u64 && *last + *n == place => *n += len as u64,
        _ => out.push(((at - lo) as u64, len as u64, place)),
    };
    let first = map.range(..=lo).next_back().map_or(lo, |(start, _)| *start);
    for (&start, w) in map.range(first..hi) {
        let (at, end) = (start.max(lo), (start + w.len).min(hi));
        if at >= end {
            continue;
        }
        match &w.cut {
            None if !w.owned => put(at, end - at, w.gpu + (at - start) as u64),
            Some(c) if !c.under.is_empty() => c.under.iter().filter_map(|s| s.part(at, end)).for_each(|s| put(s.at, s.len, s.gpu)),
            _ => put(at, end - at, TITLE + at as u64),
        }
    }
    out
}

/// What the spans made since the last [`spans_told`] were made for: the address, the bytes asked for (0: a root view, which
/// names none), and the span.
static ASKED: Mutex<Vec<(usize, usize, usize, usize)>> = Mutex::new(Vec::new());

fn span_asked(va: usize, len: usize, start: usize, run: usize) {
    if super::two_addresses::on() {
        ASKED.lock().unwrap_or_else(|e| e.into_inner()).push((va, len, start, run));
    }
}

/// mac, diagnostics (`SILICA_METAL_TWO_ADDRESSES`): each span that is a buffer of its own, once: what it lies over, how
/// the physical pages under it follow each other, and how many of them other title addresses show too.
pub(crate) fn spans_told() {
    static TOLD: Mutex<std::collections::BTreeSet<(usize, usize)>> = Mutex::new(std::collections::BTreeSet::new());
    const PAGE: usize = 64 << 10;
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    let mut lines = Vec::new();
    {
        let map = WRAPS.read().unwrap_or_else(|e| e.into_inner());
        let spans = SPANS.read().unwrap_or_else(|e| e.into_inner());
        let new: Vec<(usize, usize)> = spans.iter().filter(|(k, w)| w.owned && !told.contains(k)).map(|(&k, _)| k).collect();
        if new.is_empty() {
            return;
        }
        let mut shown: std::collections::HashMap<(Handle, usize), u32> = std::collections::HashMap::new();
        for w in map.values().filter(|w| !w.owned) {
            for offset in (w.base_offset..w.base_offset + w.len).step_by(PAGE) {
                *shown.entry((w.handle, offset)).or_default() += 1;
            }
        }
        for (at, len) in new {
            told.insert((at, len));
            let mut wraps = 0;
            // Runs of physical pages: the buffer, its first page there, the pages, and the step from one to the next.
            let mut runs: Vec<(Handle, usize, usize, isize)> = Vec::new();
            let mut elsewhere = 0;
            for (_, w) in map.range(at..at + len) {
                wraps += 1;
                if w.owned {
                    runs.push((w.handle, 0, w.len / PAGE, 1));
                    continue;
                }
                for offset in (w.base_offset..w.base_offset + w.len).step_by(PAGE) {
                    elsewhere += usize::from(shown.get(&(w.handle, offset)).is_some_and(|n| *n > 1));
                    let page = offset / PAGE;
                    match runs.last_mut() {
                        Some((h, first, n, step)) if *h == w.handle && *n == 1 && page.abs_diff(*first) == 1 => {
                            (*n, *step) = (2, page as isize - *first as isize);
                        }
                        Some((h, first, n, step)) if *h == w.handle && page as isize == *first as isize + *step * *n as isize => *n += 1,
                        _ => runs.push((w.handle, page, 1, 1)),
                    }
                }
            }
            let mut buffers: Vec<Handle> = runs.iter().map(|r| r.0).collect();
            buffers.sort_unstable();
            buffers.dedup();
            let which = |h: Handle| buffers.binary_search(&h).unwrap_or(0);
            let text: Vec<String> = runs.iter().take(40).map(|(h, first, n, step)| format!("{}:{first}{}{n}", which(*h), if *step < 0 { "-" } else { "+" })).collect();
            lines.push((at, len, wraps, buffers.len(), runs.len(), elsewhere, text.join(" ")));
        }
    }
    let asked = std::mem::take(&mut *ASKED.lock().unwrap_or_else(|e| e.into_inner()));
    for (at, len, wraps, buffers, runs, elsewhere, text) in lines {
        let by = match asked.iter().find(|a| (a.2, a.3) == (at, len)) {
            Some((va, 0, ..)) => format!("a root view at {va:#x}"),
            Some((va, n, ..)) => format!("a range {va:#x}+{n:#x}"),
            None => "not known".to_owned(),
        };
        let holder = crate::shadow::buffer_holding(at as u64, 1).map_or("none".to_owned(), |(start, len)| format!("{start:#x}+{len:#x}"));
        tracing::info!(
            "metal two addresses: a span {at:#x}+{len:#x} over {wraps} wraps of {buffers} buffers, {runs} runs of pages, {elsewhere} pages shown elsewhere too; made for {by}; the title's buffer at its start: {holder}; runs (buffer:first page and count): {text}"
        );
    }
}

/// mac: the title memory wrapped as buffers of their own, (address, bytes).
pub(crate) fn own_ranges() -> Vec<(usize, usize)> {
    WRAPS.read().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, w)| w.owned).map(|(&at, w)| (at, w.len)).collect()
}

/// mac, diagnostics (`SILICA_METAL_ZERO_SCAN=1`, off unless set): once, late
/// in a run, how much of the title memory that is wired for the GPU has
/// never been written: 16 KiB pages that are all zero, in the physical
/// sections and in the wraps that are buffers of their own. Both are wired
/// whole, touched or not. Read through the kernel, on a thread of its own.
pub(crate) fn zero_scan(frame: u64) {
    static DONE: AtomicBool = AtomicBool::new(false);
    if frame < 2500 || std::env::var_os("SILICA_METAL_ZERO_SCAN").is_none() || DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    let sections = crate::alias::metal_physical_ranges();
    let own = own_ranges();
    let _ = std::thread::Builder::new().name("silica zero scan".into()).spawn(move || {
        const HOST_PAGE: usize = 16 << 10;
        let count = |ranges: &[(usize, usize)]| {
            let mut page = vec![0u8; HOST_PAGE];
            let (mut pages, mut zero, mut unread) = (0u64, 0u64, 0u64);
            for &(at, len) in ranges {
                for offset in (0..len).step_by(HOST_PAGE) {
                    pages += 1;
                    if !crate::host::read_into((at + offset) as *const u8, &mut page) {
                        unread += 1;
                    } else if page.iter().all(|&b| b == 0) {
                        zero += 1;
                    }
                }
            }
            (pages, zero, unread)
        };
        let mib = |pages: u64| pages * HOST_PAGE as u64 >> 20;
        for (name, ranges) in [("the physical sections", &sections), ("wraps that are buffers of their own", &own)] {
            let began = std::time::Instant::now();
            let (pages, zero, unread) = count(ranges);
            tracing::info!(
                frame,
                ranges = ranges.len(),
                mib = mib(pages),
                zero_mib = mib(zero),
                unread_mib = mib(unread),
                seconds = format_args!("{:.1}", began.elapsed().as_secs_f64()),
                "metal zero scan (SILICA_METAL_ZERO_SCAN): pages that are all zero in {name}"
            );
        }
        // The larger wraps one by one: which commits are mostly untouched.
        let mut large: Vec<(usize, usize)> = own.iter().copied().filter(|&(_, len)| len >= 64 << 20).collect();
        large.sort_by_key(|&(_, len)| std::cmp::Reverse(len));
        for (at, len) in large.into_iter().take(12) {
            let (pages, zero, unread) = count(&[(at, len)]);
            // Where the written pages lie: MiB written in each 32 MiB of the wrap.
            let map: Vec<String> = (0..len)
                .step_by(32 << 20)
                .map(|offset| {
                    let (pages, zero, unread) = count(&[(at + offset, (len - offset).min(32 << 20))]);
                    mib(pages - zero - unread).to_string()
                })
                .collect();
            tracing::info!(
                at = format_args!("{at:#x}"),
                mib = mib(pages),
                zero_mib = mib(zero),
                unread_mib = mib(unread),
                written_by_32_mib = map.join(" "),
                "metal zero scan: one wrap of its own"
            );
        }
        for &(at, len) in &sections {
            let map: Vec<String> = (0..len)
                .step_by(32 << 20)
                .map(|offset| {
                    let (pages, zero, unread) = count(&[(at + offset, (len - offset).min(32 << 20))]);
                    mib(pages - zero - unread).to_string()
                })
                .collect();
            tracing::info!(mib = len >> 20, written_by_32_mib = map.join(" "), "metal zero scan: one physical section");
        }
    });
}

/// `SILICA_METAL_LARGE_MB=<n>` (diagnostics): from how many bytes on a section of the title's physical memory is named.
pub(crate) fn large_from() -> Option<usize> {
    static FROM: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *FROM.get_or_init(|| std::env::var("SILICA_METAL_LARGE_MB").ok()?.trim().parse::<usize>().ok().filter(|&mb| mb > 0).map(|mb| mb << 20))
}

/// `SILICA_METAL_LARGE_MB`: twice in a run, a minute or so apart, what each large section holds: how much of it is
/// mapped, how much of that a lookup has handed to GPU work, how much was ever written (16 KiB pages that are not all
/// zero, by 16 MiB), and at the second look how much has changed since the first.
pub(crate) fn large_scan(frame: u64) {
    static LOOKS: AtomicU64 = AtomicU64::new(0);
    static SUMS: Mutex<BTreeMap<usize, Vec<u64>>> = Mutex::new(BTreeMap::new());
    const AT: [u64; 2] = [2800, 4300];
    const HOST_PAGE: usize = 16 << 10;
    if large_from().is_none() {
        return;
    }
    let look = LOOKS.load(Ordering::Relaxed);
    if AT.get(look as usize).is_none_or(|&at| frame < at) {
        return;
    }
    LOOKS.store(look + 1, Ordering::Relaxed);
    let _ = std::thread::Builder::new().name("silica large scan".into()).spawn(move || {
        for (handle, at, len) in crate::alias::metal_physical_large() {
            let (mut mapped, mut touched) = (0usize, 0usize);
            for w in WRAPS.read().unwrap_or_else(|e| e.into_inner()).values().filter(|w| !w.owned && w.handle == handle) {
                mapped += w.len;
                touched += if w.touched.load(Ordering::Relaxed) { w.len } else { 0 };
            }
            let mut page = vec![0u8; HOST_PAGE];
            let sums: Vec<u64> = (0..len)
                .step_by(HOST_PAGE)
                .map(|offset| if crate::host::read_into((at + offset) as *const u8, &mut page) { page_sum(&page) } else { 0 })
                .collect();
            let mib = |pages: usize| pages * HOST_PAGE >> 20;
            let written: Vec<String> = sums.chunks((16 << 20) / HOST_PAGE).map(|c| mib(c.iter().filter(|&&s| s != 0).count()).to_string()).collect();
            let mut before = SUMS.lock().unwrap_or_else(|e| e.into_inner());
            let changed = before.get(&at).map(|b| mib(b.iter().zip(&sums).filter(|(a, b)| a != b).count()));
            tracing::info!(
                frame,
                at = format_args!("{at:#x}"),
                mib = len >> 20,
                mapped_mib = mapped >> 20,
                handed_to_gpu_mib = touched >> 20,
                written_mib = mib(sums.iter().filter(|&&s| s != 0).count()),
                changed_mib = ?changed,
                written_by_16_mib = written.join(" "),
                "metal large section"
            );
            before.insert(at, sums);
        }
    });
}

/// 0 for a page that is all zero, else a sum of its words that is not 0 and tells most changes.
fn page_sum(page: &[u8]) -> u64 {
    let words = page.chunks_exact(8).map(|w| u64::from_le_bytes(w.try_into().unwrap_or_default()));
    let (any, sum) = words.fold((0, 0u64), |(any, sum), w| (any | w, (sum.rotate_left(5) ^ w).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
    if any == 0 { 0 } else { sum.max(1) }
}

pub(crate) fn counts() -> (u64, usize, u64, u64, u64) {
    let wraps = WRAPS.read().unwrap_or_else(|e| e.into_inner()).len();
    (
        WRAPPED.load(Ordering::Relaxed),
        wraps,
        REFUSED.load(Ordering::Relaxed),
        CROSSINGS.load(Ordering::Relaxed),
        MISSES.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_allocation_counts_its_sections_in_use() {
        let handles: Vec<Handle> = (0..4).map(|k| 0xFFFF_0000_0000 + k).collect();
        for &h in &handles[..3] {
            section_lazy(h, 1 << 20);
        }
        LAZY_SECTIONS.write().unwrap().get_mut(&handles[1]).unwrap().1 = true;
        lazy_group(777 << 20, handles.clone());
        assert!(lazy_groups().contains("777 MiB: 1 of 4"));
        handles.iter().for_each(|&h| section_gone(h));
        assert!(lazy_groups().contains("777 MiB: 0 of 4"));
    }

    #[test]
    fn a_page_sum_is_zero_only_for_zeros_and_tells_a_change() {
        let mut page = vec![0u8; 16 << 10];
        assert_eq!(page_sum(&page), 0);
        page[9000] = 1;
        let one = page_sum(&page);
        page[9000] = 2;
        assert!(one != 0 && page_sum(&page) != 0 && page_sum(&page) != one);
    }

    fn map(wraps: &[(usize, usize, u64)]) -> BTreeMap<usize, Wrap> {
        wraps
            .iter()
            .map(|&(at, len, gpu)| {
                (
                    at,
                    Wrap {
                        len,
                        handle: at as u64,
                        base_offset: 0,
                        gpu,
                        id: Some(at as u32 >> 16),
                        wrap_id: at as u64,
                        owned: true,
                        touched: AtomicBool::new(false),
                        lazy: AtomicBool::new(false),
                        cut: None,
                    },
                )
            })
            .collect()
    }

    /// The views of one unmap are joined into runs.
    #[test]
    fn a_large_commit_is_cut_at_multiples_of_the_step() {
        const M: usize = 1 << 20;
        let cut = |at, len, step| steps_of(at, len, step).collect::<Vec<_>>();
        assert_eq!(cut(8 * M, 8 * M, 4 * M), [(8 * M, 4 * M), (12 * M, 4 * M)]);
        // One that begins and ends inside a step.
        assert_eq!(cut(6 * M, 7 * M, 4 * M), [(6 * M, 2 * M), (8 * M, 4 * M), (12 * M, M)]);
        assert_eq!(cut(5 * M, M, 4 * M), [(5 * M, M)]);
        assert_eq!(cut(5 * M, 0, 4 * M), []);
        for (value, mb) in [(None, 32), (Some("4"), 4), (Some(" 1 "), 1), (Some("32"), 32), (Some("0"), 32), (Some("3"), 32), (Some("64"), 32), (Some("x"), 32)] {
            assert_eq!(lazy_step_asked(value), mb * M, "{value:?}");
        }
    }

    /// The GPU reads a range over the edges of small steps whole, by a length and as a root view that has none, only the
    /// steps it was handed leave their wait, and a release that names the start alone takes all of them.
    #[test]
    fn the_gpu_reads_over_the_edges_of_small_steps() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        const M: usize = 1 << 20;
        let Some(m) = crate::metal::metal() else {
            println!("SKIPPED the_gpu_reads_over_the_edges_of_small_steps: no Metal bridge");
            return;
        };
        // SAFETY: fresh memory of the test's own, released at its end.
        let fresh = |len| unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        let (all, out) = (fresh(136 * M), fresh(16 * M));
        assert!(all != 0 && out != 0);
        // From the middle of a step.
        let at = all.next_multiple_of(32 * M) + 2 * M;
        let words = |at: usize, len: usize| unsafe { std::slice::from_raw_parts_mut(at as *mut u32, len / 4) };
        let value = |i: usize| (i as u32).wrapping_mul(0x9e37_79b9) ^ 0x51;
        words(at, 96 * M).iter_mut().enumerate().for_each(|(i, w)| *w = value(i));
        wrap(out, 16 * M);
        wrap_in_steps(m, at, 96 * M, 0, 4 * M);
        let starts: Vec<usize> = steps_of(at, 96 * M, 4 * M).map(|(from, _)| from).collect();
        let used = || starts.iter().filter(|&&s| !step_waits(s)).map(|s| (s - at) / M).collect::<Vec<_>>();
        assert_eq!((starts.len(), used()), (25, vec![]));
        let copied = |from: Place, skip: usize, len: usize| {
            let to = translate(out as u64, len as u64).expect("wrapped");
            words(out, len).fill(0);
            let mut s = crate::metal::Stream::default();
            s.copy((from.handle, from.offset), (to.handle, to.offset), len as u64);
            let serial = m.submit(&mut s).expect("submitted");
            assert!(m.wait(serial, std::time::Duration::from_secs(10)) >= serial);
            words(out, len).iter().enumerate().all(|(i, &w)| w == value(i + skip / 4))
        };
        // A small one inside a step: that step alone.
        let place = translate((at + 41 * M) as u64, 64).expect("wrapped");
        assert!(copied(place, 41 * M, 64));
        assert_eq!(used(), [38]);
        // 9 MiB from 1 MiB before an edge: three steps.
        let place = translate((at + 9 * M) as u64, 9 * M as u64).expect("wrapped");
        assert!(place.left >= 9 * M && copied(place, 9 * M, 9 * M));
        assert_eq!(used(), [6, 10, 14, 38]);
        // A view with no length from just before an edge reads on.
        let place = translate_root_view((at + 66 * M - 4096) as u64).expect("wrapped");
        assert!(place.left >= 8 * M && copied(place, 66 * M - 4096, 8 * M));
        assert_eq!(m.errors(), 0);
        unwrap(at, 0);
        assert!(starts.iter().all(|&s| translate(s as u64, 1).is_none()), "all of them went");
        unwrap(out, 0);
        // SAFETY: the test's own, no longer used.
        unsafe {
            VirtualFree(all as *mut _, 0, MEM_RELEASE);
            VirtualFree(out as *mut _, 0, MEM_RELEASE);
        }
    }

    #[test]
    fn ranges_that_touch_or_overlap_are_joined() {
        let out = coalesce_ranges(&[
            (0x3_0000, 0x1_0000),
            (0x1_0000, 0x1_0000),
            (0x2_0000, 0x1_0000),
            (0x8_0000, 0x2_0000),
            (0x9_0000, 0x2_0000),
        ]);
        assert_eq!(out, vec![(0x1_0000, 0x3_0000), (0x8_0000, 0x3_0000)]);
        assert_eq!(coalesce_ranges(&[(0x5_0000, 0)]), vec![(0x5_0000, 1)], "a length of 0 counts as 1");
        assert_eq!(coalesce_ranges(&[(usize::MAX, 0x1_0000)]), vec![], "nothing past the address space");
        assert!(coalesce_ranges(&[]).is_empty());
    }

    #[test]
    fn an_address_finds_its_wrap_its_offset_and_what_is_left() {
        let m = map(&[(0x1_0000, 0x2_0000, 0x9000_0000), (0x5_0000, 0x1_0000, 0x7000_0000)]);
        assert_eq!(
            find(&m, 0x1_8000),
            Some(Place {
                handle: 0x1_0000,
                offset: 0x8000,
                wrap_offset: 0x8000,
                gpu: 0x9000_8000,
                left: 0x1_8000,
                id: Some(1),
                wrap_id: 0x1_0000,
            })
        );
        assert_eq!(find(&m, 0x5_0000).map(|p| p.gpu), Some(0x7000_0000));
        assert_eq!(find(&m, 0x3_0000), None, "past the first wrap's end");
        assert_eq!(find(&m, 0x8000), None, "before every wrap");
    }

    #[test]
    fn a_page_goes_to_the_wrap_holding_most_of_it() {
        let m = map(&[(0x1_0000, 0x1_8000, 0), (0x2_c000, 0x4000, 0), (0x3_0000, 0x1_0000, 0)]);
        assert_eq!(most_of(&m, 0x2_0000, 0x3_0000), Some((0x1, 0x8000)), "32 KiB of the page beats 16 KiB");
        assert_eq!(most_of(&m, 0x3_0000, 0x4_0000), Some((0x3, 0x1_0000)));
        assert_eq!(most_of(&m, 0x5_0000, 0x6_0000), None);
    }

    #[test]
    fn a_longer_span_from_the_same_start_does_not_orphan_the_shorter_one() {
        let name = "a_longer_span_from_the_same_start_does_not_orphan_the_shorter_one";
        if super::super::metal().is_none() {
            println!("SKIPPED {name}: no Metal bridge");
            return;
        }
        use silica_os::win::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        // SAFETY: three contiguous 64 KiB pages we wrap separately.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 3 << 16, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for k in 0..3 {
            wrap(base + (k << 16), 1 << 16);
        }
        let short = translate(base as u64, 2 << 16).expect("2-page span");
        let long = translate(base as u64, 3 << 16).expect("3-page span");
        assert_ne!(short.handle, long.handle, "longer range made a second span");
        {
            let spans = SPANS.read().unwrap_or_else(|e| e.into_inner());
            assert!(spans.contains_key(&(base, 2 << 16)), "shorter span stays tracked");
            assert!(spans.contains_key(&(base, 3 << 16)), "longer span is tracked");
        }
        unwrap(base, 3 << 16);
        {
            let spans = SPANS.read().unwrap_or_else(|e| e.into_inner());
            assert!(!spans.contains_key(&(base, 2 << 16)), "shorter span removed on unwrap");
            assert!(!spans.contains_key(&(base, 3 << 16)), "longer span removed on unwrap");
        }
        // SAFETY: ours, no longer used.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    /// A write fault that opens a block while a buffer is made over it leaves the block open, and the write is seen.
    #[test]
    fn a_block_that_a_write_opens_while_a_buffer_is_made_stays_open() {
        use crate::watch::{self, tests::fault_taken};
        const P: usize = 64 << 10;
        let base = watch::tests::pool(2);
        let t = watch::track(base, 2 * P, true).expect("a pool is tracked");
        let guarded = |at: usize| watch::page_state(at / P).0;
        for kept in [false, true] {
            t.take(base, base + 2 * P);
            assert!(guarded(base) && guarded(base + P), "kept open: {kept}");
            {
                let _open = kept.then(|| watch::kept_open(base, 2 * P).expect("something is guarded"));
                // The write was made just before; its fault is taken only now.
                with_others_writable(base, 2 * P, || assert!(fault_taken(base)));
            }
            assert!(!guarded(base), "the watch holds it for open, kept open: {kept}");
            // Without the watch the block is read-only by now, and the next write is nobody's.
            assert_eq!(fault_taken(base), kept);
            if !kept {
                // As it was before: guarded by the watch's own means, then opened by a write.
                t.take(base, base + P);
            }
            // SAFETY: the pool is this test's.
            unsafe { (base as *mut u32).write_volatile(7) };
            assert!(t.take(base, base + P).contains(&(base, base + P)), "the write is seen, kept open: {kept}");
        }
        drop(t);
    }

    /// The same with real faults: one thread writes all the while others guard the memory and make buffers over it.
    #[test]
    fn a_thread_writes_on_while_buffers_are_made_over_its_memory() {
        use crate::watch;
        const P: usize = 64 << 10;
        let base = watch::tests::pool(4);
        let t = watch::track(base, 4 * P, true).expect("a pool is tracked");
        let (stop, writes) = (AtomicBool::new(false), AtomicU64::new(0));
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let n = writes.fetch_add(1, Ordering::Relaxed);
                    // SAFETY: the pool is this test's.
                    unsafe { ((base + n as usize % 4 * P) as *mut u32).write_volatile(n as u32) };
                }
            });
            for _ in 0..2000 {
                t.take(base, base + 4 * P);
                let _open = watch::kept_open(base, 4 * P);
                with_others_writable(base, 4 * P, || {
                    let from = std::time::Instant::now();
                    while from.elapsed() < std::time::Duration::from_micros(20) {}
                });
            }
            stop.store(true, Ordering::Relaxed);
        });
        assert!(writes.load(Ordering::Relaxed) > 2000);
        drop(t);
    }

    /// Copies `len` bytes of title memory at `va` by the GPU, through what `translate` gives, and returns them.
    fn gpu_reads(va: usize, len: usize) -> Vec<u8> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let m = super::super::metal().expect("Metal");
        let size = len.next_multiple_of(64 << 10);
        // SAFETY: a fresh allocation of ours.
        let to = unsafe { VirtualAlloc(std::ptr::null(), size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        wrap(to, size);
        let (from, into) = (translate(va as u64, len as u64).expect("wrapped"), translate(to as u64, len as u64).expect("wrapped"));
        assert!(from.left >= len, "{:#x} left of {len:#x}", from.left);
        let mut s = super::super::Stream::default();
        s.copy((from.handle, from.offset), (into.handle, into.offset), len as u64);
        let serial = m.submit(&mut s).expect("submit");
        assert!(m.wait(serial, std::time::Duration::from_secs(5)) >= serial);
        // SAFETY: ours; the GPU is through.
        let out = unsafe { std::slice::from_raw_parts(to as *const u8, len) }.to_vec();
        unwrap(to, size);
        // SAFETY: as above.
        unsafe { VirtualFree(to as *mut _, 0, MEM_RELEASE) };
        out
    }

    #[test]
    fn a_buffer_over_the_edge_of_two_wraps_gets_one_of_its_own() {
        let name = "a_buffer_over_the_edge_of_two_wraps_gets_one_of_its_own";
        if super::super::metal().is_none() {
            println!("SKIPPED {name}: no Metal bridge");
            return;
        }
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        const P: usize = 64 << 10;
        // SAFETY: eight pages of ours, each 256 bytes told apart, and one that is never wrapped: behind the eight could lie
        // another test's memory.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 9 * P, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for at in (0..8 * P).step_by(4) {
            // SAFETY: inside them.
            unsafe { ((base + at) as *mut u32).write_volatile(at as u32 >> 8) };
        }
        let there = |at: usize, len: usize| -> Vec<u8> { (at..at + len).step_by(4).flat_map(|b| (b as u32 >> 8).to_le_bytes()).collect() };
        wrap(base, 4 * P);
        wrap(base + 4 * P, 4 * P);
        let place = |at: usize, len: usize| translate((base + at) as u64, len as u64).expect("wrapped");
        let (first, last) = (place(0, P), place(4 * P, P));
        // From the third page into the sixth, whose rest is another's.
        let (from, to) = (3 * P, 5 * P + 0x3500);
        assert_eq!(one_wrap(base + from, base + to, true), One::Left, "buffers of their own are left when asked to");
        assert_eq!(one_wrap(base + P, base + 2 * P, false), One::Already);
        assert_eq!(one_wrap(base + from, base + 9 * P, false), One::NotAll);
        assert_eq!(one_wrap(base + from, base + to, false), One::Made(base + from, to - from, 2, false));
        let whole = place(from, to - from);
        assert!(whole.handle != first.handle && whole.handle != last.handle);
        for at in [from, 4 * P - 0x100, 4 * P, 5 * P, to - 0x100] {
            let part = place(at, 0x100);
            assert_eq!((part.handle, part.gpu), (whole.handle, whole.gpu + (at - from) as u64), "one address for {at:#x}");
            assert_eq!(part.wrap_offset, (at - from) as u64);
        }
        // Those around it keep their buffers and addresses.
        let (before, after) = (place(3 * P - 0x100, 0x100), place(to, 0x100));
        assert_eq!((before.handle, before.gpu), (first.handle, first.gpu + (3 * P - 0x100) as u64));
        assert_eq!((after.handle, after.gpu, after.wrap_offset), (last.handle, last.gpu + (to - 4 * P) as u64, 0));
        assert_eq!(gpu_reads(base + from, to - from), there(from, to - from));
        assert_eq!(gpu_reads(base, 3 * P), there(0, 3 * P));
        assert_eq!(gpu_reads(base + to, 8 * P - to), there(to, 8 * P - to));
        assert_eq!(one_wrap(base + from, base + to, false), One::Already, "once is enough");
        // The same commits again change nothing.
        wrap(base, 4 * P);
        assert_eq!(place(from, to - from).wrap_id, whole.wrap_id, "a commit wrapped before is left with the room made in it");
        // A later buffer over one of its edges gets its own in turn.
        assert_eq!(one_wrap(base + 5 * P, base + 6 * P, false), One::Made(base + 5 * P, P, 2, false));
        assert_eq!(place(from, 2 * P).handle, whole.handle, "what is left of the first stays where it was");
        assert_eq!(gpu_reads(base + 5 * P, P), there(5 * P, P));
        let gone = |from: usize, to: usize| (from..to).step_by(P / 2).all(|at| translate((base + at) as u64, 4).is_none());
        unwrap(base, 8 * P);
        assert!(gone(0, 8 * P));
        // One of the two commits is released by its start: all of it goes, and nothing of the other.
        for second in [false, true] {
            wrap(base, 4 * P);
            wrap(base + 4 * P, 4 * P);
            assert_eq!(one_wrap(base + from, base + to, false), One::Made(base + from, to - from, 2, false));
            let (freed, left) = if second { ((4 * P, 8 * P), (0, 4 * P)) } else { ((0, 4 * P), (4 * P, 8 * P)) };
            unwrap(base + freed.0, 0);
            assert!(gone(freed.0, freed.1), "all of the commit released, second: {second}");
            assert!((left.0..left.1).step_by(0x100).all(|at| translate((base + at) as u64, 0x100).is_some()), "second: {second}");
            assert_eq!(gpu_reads(base + left.0, left.1 - left.0), there(left.0, left.1 - left.0), "second: {second}");
            unwrap(base + left.0, 0);
            assert!(gone(0, 8 * P), "the other one too, second: {second}");
        }
        // SAFETY: ours, no longer used.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    #[test]
    fn a_buffer_over_scattered_pages_gets_one_of_its_own_until_one_goes() {
        let name = "a_buffer_over_scattered_pages_gets_one_of_its_own_until_one_goes";
        if super::super::metal().is_none() || !crate::watch::wine_darwin() {
            println!("SKIPPED {name}: no Metal bridge");
            return;
        }
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        const P: usize = 64 << 10;
        let heap = crate::alias::MetalPhysicalHeap::new(6 * P).expect("MetalPhysicalHeap");
        // SAFETY: fresh pages to show `heap`'s at.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 4 * P, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let shows = [4usize, 5, 0, 1];
        let slice = |k: usize| {
            let (handle, offset, gpu) = heap.slice(shows[k] * P);
            wrap_slice(base + k * P, P, handle, offset, gpu);
        };
        for (k, page) in shows.iter().enumerate() {
            // SAFETY: our view, and `heap` outlives it.
            assert!(unsafe { heap.alias_view(base + k * P, page * P, P) });
            slice(k);
            // SAFETY: inside it.
            unsafe { std::slice::from_raw_parts_mut((base + k * P) as *mut u8, P) }.fill(0x10 + k as u8);
        }
        let section = |k: usize| heap.slice(shows[k] * P).2;
        let place = |k: usize, n: usize| translate((base + k * P) as u64, (n * P) as u64).expect("wrapped");
        assert_eq!(one_wrap(base, base + 2 * P, true), One::Already, "pages that follow each other");
        assert_eq!(one_wrap(base, base + 4 * P, true), One::Made(base, 4 * P, 4, true));
        let whole = place(0, 4);
        assert!((0..4).all(|k| place(k, 1).gpu == whole.gpu + (k * P) as u64 && place(k, 1).gpu != section(k)));
        let bytes: Vec<u8> = (0..4).flat_map(|k| vec![0x10 + k; P]).collect();
        assert_eq!(gpu_reads(base, 4 * P), bytes);
        assert_eq!(
            real_places(base as u64, (base + 4 * P) as u64),
            [(0, 2 * P as u64, section(0)), (2 * P as u64, 2 * P as u64, section(2))],
            "where the pages really are"
        );
        slice(1);
        assert_eq!(place(0, 4).wrap_id, whole.wrap_id, "the same page mapped there again changes nothing");
        // The second page goes: the others are views of their section again.
        unwrap(base + P, P);
        assert!(translate((base + P) as u64, 4).is_none());
        assert!([0usize, 2, 3].iter().all(|&k| place(k, 1).gpu == section(k)));
        assert_eq!(one_wrap(base, base + 4 * P, true), One::NotAll);
        slice(1);
        assert!(matches!(one_wrap(base, base + 4 * P, true), One::Made(..)), "and all of them one again with it");
        assert_eq!(gpu_reads(base, 4 * P), bytes);
        unwrap(base, 4 * P);
        assert!((0..4).all(|k| translate((base + k * P) as u64, 4).is_none()));
        drop(heap);
        // SAFETY: ours, no longer used.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    #[test]
    fn metal_physical_heap_remaps_slices_coalesces_virtual_spans_and_isolates_unmaps() {
        let name = "metal_physical_heap_remaps_slices_coalesces_virtual_spans_and_isolates_unmaps";
        let Some(m) = super::super::metal() else {
            println!("SKIPPED {name}: no Metal bridge");
            return;
        };
        if !crate::watch::rosetta() {
            println!("SKIPPED {name}: requires Rosetta mach_vm_remap");
            return;
        }
        use silica_os::win::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        const PAGE: usize = 64 << 10;
        let heap = crate::alias::MetalPhysicalHeap::new(4 * PAGE).expect("MetalPhysicalHeap");
        // SAFETY: fresh 4-page VA range to remap onto `heap`.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 4 * PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        // SAFETY: fresh output buffer to receive GPU blit.
        let dst = unsafe { VirtualAlloc(std::ptr::null(), 4 * PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(dst, 0);
        wrap(dst, 4 * PAGE);

        for k in 0..4 {
            // SAFETY: `base + k * PAGE` is our committed view, `heap` outlives it.
            assert!(unsafe { heap.alias_view(base + k * PAGE, k * PAGE, PAGE) }, "alias_view page {k}");
            let (handle, off, gpu) = heap.slice(k * PAGE);
            wrap_slice(base + k * PAGE, PAGE, handle, off, gpu);
            // Write distinct sentinel into each page through title VA.
            // SAFETY: inside `base`.
            unsafe { ((base + k * PAGE) as *mut u32).write_volatile(0xa500_0000 | k as u32) };
        }

        // Translating across all 4 contiguous slices of one section must coalesce
        // into a virtual span without creating a new Metal buffer wrap.
        let whole = translate(base as u64, (4 * PAGE) as u64).expect("coalesced virtual span");
        assert!(
            SPANS.read().unwrap().get(&(base, 4 * PAGE)).is_some_and(|w| !w.owned),
            "virtual span must not create an owned Metal span"
        );
        let (sec_handle, _, sec_gpu) = heap.slice(0);
        assert_eq!(whole.handle, sec_handle);
        assert_eq!(whole.offset, 0);
        assert_eq!(whole.gpu, sec_gpu);
        assert_eq!(whole.left, 4 * PAGE);

        // GPU blit from the coalesced virtual span must see CPU writes across all 4 pages.
        let dst_place = translate(dst as u64, (4 * PAGE) as u64).expect("dst wrap");
        let mut s = super::super::Stream::default();
        s.copy((whole.handle, whole.offset), (dst_place.handle, dst_place.offset), (4 * PAGE) as u64);
        let serial = m.submit(&mut s).expect("submit blit");
        assert!(m.wait(serial, std::time::Duration::from_secs(5)) >= serial);
        for k in 0..4 {
            // SAFETY: inside `dst`, GPU finished.
            let got = unsafe { ((dst + k * PAGE) as *const u32).read_volatile() };
            assert_eq!(got, 0xa500_0000 | k as u32, "page {k} GPU readback mismatch");
        }

        // Unmapping page 0 must remove page 0 and the virtual span, while leaving
        // page 1..3 intact and still readable on the GPU.
        let p1_before = translate((base + PAGE) as u64, PAGE as u64).expect("page 1 before");
        unwrap(base, PAGE);
        assert!(translate(base as u64, PAGE as u64).is_none(), "page 0 unmapped");
        let p1_after = translate((base + PAGE) as u64, PAGE as u64).expect("page 1 stays mapped");
        assert_eq!(p1_after.wrap_id, p1_before.wrap_id, "page 1 wrap_id preserved");
        assert_eq!(p1_after.offset, PAGE as u64);
        assert_eq!(p1_after.wrap_offset, 0, "slice wrap_offset is relative to slice start, not section");

        // Detaching page 0 via `metal_detach_view` replaces it with zeroed private
        // pages without disturbing the backing Metal heap or sibling page 1.
        // SAFETY: `base..base + PAGE` is inside our committed allocation.
        assert!(unsafe { crate::alias::metal_detach_view(base, PAGE) }, "metal_detach_view");
        // SAFETY: `base`, `base + PAGE`, and `heap.cpu_address()` are live readable memory.
        unsafe {
            assert_eq!((base as *const u32).read_volatile(), 0, "detached page is zeroed");
            (base as *mut u32).write_volatile(0xdead_beef);
            assert_eq!((heap.cpu_address() as *const u32).read_volatile(), 0xa500_0000, "heap isolated after detach");
            assert_eq!(((base + PAGE) as *const u32).read_volatile(), 0xa500_0001, "sibling page still aliased");
        }

        unwrap(base + PAGE, 3 * PAGE);
        unwrap(dst, 4 * PAGE);
        drop(heap);
        // SAFETY: ours, no longer used.
        unsafe {
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
            VirtualFree(dst as *mut _, 0, MEM_RELEASE);
        }
    }
}
