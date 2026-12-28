//! macOS port: the layer's allocator of streamed memory, in place of the
//! title's pager (`SILICA_PAGER_ARENA=1`, with `SILICA_MIPS_ON_CARD`; off
//! unless set).
//!
//! **What it replaces.** The title's pager hands streamed resources
//! address ranges in two windows (A for the CPU, B for the GPU) and maps
//! pool pages under them with page-mapping calls on its own copy queue.
//! Here the pool is one section of physical pages, 3,977 MiB as a Series S,
//! that the Metal backend wraps and keeps wired whole. With this the
//! windows are one arena of ordinary title memory and no pool is made: the
//! front end replaces the pager's entry points whole (`apps/silica`
//! `pager.rs`) and they call this module. `xmem_pager_init` publishes the
//! arena as both windows, so every address the title derives from them
//! (window B to A and back) is the arena address itself; the title's own
//! windows stay reserved and idle. It can only stand with the title's mip
//! streaming replaced (`crate::mips`), which otherwise asks the pager's
//! allocator for ranges and maps pool pages under them.
//!
//! **The shapes.** As the title's pager hands them out:
//! - A chunk of over 61441 bytes gets a block of its own: 64 KiB pages, a
//!   power of two of them, aligned to the block's size, from a buddy
//!   allocator over its half's pages ([`Buddy`]); the lowest free address
//!   that fits is taken.
//! - A smaller chunk gets 4 KiB slots in a small page (one 64 KiB page of 16
//!   slots); a chunk of the CPU (a resource map's virtual chunk) and one of
//!   the GPU (a physical chunk) never share a page. The first run of free
//!   slots that fits is taken, in the lowest page that has one.
//! - A map with a page count (`small_pages`, the trim of its last virtual
//!   chunk) gives back all of that chunk but its first slots: its page
//!   becomes a small page whose first `small_pages` slots stay handed out.
//!
//! **The budget.** The title's counter `g_mem_stream_pool_used` is kept as
//! The title's pager keeps it, under the title's own lock
//! (`g_xmem_pager_lock`, through the title's lock functions): a block adds
//! its chunk's size rounded to 64 KiB at the map's success, a new small
//! page adds 64 KiB, a small page emptied takes it back. A map whose
//! estimate does not fit under `g_mem_stream_pool_budget` is refused and
//! sets `g_mem_stream_starved`; a new small page is refused when the
//! counter stands at the budget. The peak is kept.
//!
//! **Reads in flight.** The title's pager counts a block's users: a storage
//! read into a block holds it from its enqueue to its batch's poll, so a
//! block released meanwhile is not handed out again until the read is done.
//! Here a block or an emptied small page that a read the layer serves still
//! writes ([`read_enqueued`], [`read_finished`], told by the storage queue)
//! rests until it does not, and is looked at again before the next block is
//! taken.
//!
//! **Checks.** A wrong hand-out corrupts memory silently. Every hand-out is
//! taken from free space only, so two live ones cannot overlap; every
//! release is checked against what is live there (a block of that shape, or
//! slots all handed out), and one that does not match is refused and said
//! loudly ([`breach`]).
//!
//! **On Metal: the steps and the halves.** A D3D12 backend can
//! commit a block's pages at its hand-out and decommit them at its
//! release, where the card never reads the arena (its buffers there have
//! pieces of the layer's own). On Metal the GPU reads title memory in
//! place, through a Metal buffer over its pages, and a buffer per hand-out
//! would be ten thousand and more. So the arena is cut in steps of 32 MiB,
//! as `SILICA_METAL_LAZY_RESIDENCY` cuts a large commit of the title's: a
//! step is made memory whole when the first page in it is handed out, and
//! when its last page has gone back and it has stood empty for [`IDLE`] it
//! goes back to the system, on a thread of the allocator's ([`reaper`]),
//! under no lock of the title's ([`commit_step`], [`decommit_step`]). Fresh
//! pages mapped over a range are the one way pages go back here: Wine makes
//! `MEM_RESET` and `DiscardVirtualMemory` a `madvise(MADV_DONTNEED)`, which
//! on macOS under Rosetta frees nothing.
//!
//! The CPU's chunks come from the arena's lower half and the GPU's from its
//! upper half, each half with a buddy allocator of its own, not
//! one over all of it. A step of the GPU's half shows the pages of a Metal
//! buffer of its own, as the pool's pages were shown in the title's
//! windows. A step of the CPU's half is the title's own pages under a wrap
//! that is never handed to GPU work and never resident: ordinary memory,
//! not wired.
//!
//! Not here: pieces, ray-tracing structures' ends and
//! texture events at a release (this
//! line reads buffers in place and learns of a texture's end from the
//! title's release of its resource), and the automatic budget for small
//! cards.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::{self, Relaxed}};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

mod count;

/// The pager's page and a small page's slot.
pub const PAGE: usize = 64 << 10;
const SLOT: usize = 4 << 10;
/// The smallest chunk that gets a block of its own (the title's
/// `xmem_pager_alloc_resource_map`: a chunk of 0 to 61441 bytes gets slots).
const BIG: u64 = 61442;
/// Orders of the buddy allocator: blocks of 1 to 2^MAX_ORDER pages.
const MAX_ORDER: usize = 20;

/// Where the title keeps what the allocator works with: offsets resolved to
/// addresses in its image.
#[derive(Clone, Copy, Debug)]
pub struct Title {
    /// `g_xmem_pager_lock` and the title's functions that take and give
    /// it (`fn(&lock)`).
    pub lock: usize,
    pub lock_fn: usize,
    pub unlock_fn: usize,
    /// `g_mem_stream_pool_used`, `g_mem_stream_pool_budget` (eight bytes
    /// each), `g_mem_stream_starved` (a byte) and the peak of the used
    /// count (eight bytes).
    pub used: usize,
    pub budget: usize,
    pub starved: usize,
    pub peak: usize,
    /// `g_mem_stream_category_budgets`: [`CATEGORIES`] budgets of eight
    /// bytes each.
    pub categories: usize,
}

/// The title's streaming categories, each with a budget of its own.
const CATEGORIES: usize = 10;

/// Where the title keeps the allocator's lock and counters ([`install`]).
static TITLE: OnceLock<Title> = OnceLock::new();
/// The pool budget the launch asked for, in bytes; 0 for the title's own
/// ([`install`], [`lower_budget`]).
static ASKED: AtomicU64 = AtomicU64::new(0);
/// The address destinations in the arena of the storage reads enqueued and
/// not finished (`silica_hle` dstorage tells: [`read_enqueued`],
/// [`read_finished`]), and how many: with none nothing is locked.
// shortcut: a read dropped unrun (its queue closed) stays here, and a block
// it named rests for the run; the title closes no queue with reads waiting.
static READS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
static READS_NOW: AtomicUsize = AtomicUsize::new(0);

/// The storage queue took a read whose destination is `len` bytes at the
/// address `at`.
pub fn read_enqueued(at: usize, len: usize) {
    if !in_arena(at, len) {
        return;
    }
    READS.lock().unwrap_or_else(|e| e.into_inner()).push((at, len));
    READS_NOW.fetch_add(1, Relaxed);
}

/// That read has run (or failed).
pub fn read_finished(at: usize, len: usize) {
    if READS_NOW.load(Relaxed) == 0 || !in_arena(at, len) {
        return;
    }
    let mut reads = READS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = reads.iter().position(|&r| r == (at, len)) {
        reads.swap_remove(i);
        READS_NOW.fetch_sub(1, Relaxed);
    }
}

/// Whether a storage read not finished writes `[at, at + len)`.
fn in_flight(at: usize, len: usize) -> bool {
    if READS_NOW.load(Relaxed) == 0 {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    READS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|&(a, n)| a < end && at < a.saturating_add(n.max(1)))
}
/// The arena's start and length, from [`open`].
static ARENA: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
/// The length of the reservation [`open`] was given, which the title is told as its windows'
/// size (the arena is its whole 64 KiB pages).
static RESERVED: AtomicUsize = AtomicUsize::new(0);

/// Whether `[at, at + len)` lies in the arena (none before [`open`]).
pub(crate) fn in_arena(at: usize, len: usize) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    size != 0 && at >= base && at.checked_add(len).is_some_and(|end| end <= base + size)
}

/// The front end replaced the pager's entry points; `title` is where the
/// title keeps its lock and counters, `budget` the pool budget the launch
/// asked for in place of the title's ([`lower_budget`]). Call before the
/// title runs.
pub fn install(title: Title, budget: Option<u64>) {
    let _ = TITLE.set(title);
    ASKED.store(budget.unwrap_or(0), Relaxed);
    INSTALLED.store(true, Relaxed);
}

/// Whether the allocator stands in the pager's place ([`install`]).
pub fn on() -> bool {
    INSTALLED.load(Relaxed)
}
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Where the title's pool budget came from: [`BUDGET_TITLES`] until
/// [`lower_budget`] lowers it.
static BUDGET_FROM: AtomicU8 = AtomicU8::new(BUDGET_TITLES);
const BUDGET_TITLES: u8 = 0;
const BUDGET_ASKED: u8 = 1;
const BUDGET_ELASTIC: u8 = 2;

/// The baseline pool budget (after `SILICA_STREAM_BUDGET` if any) and category
/// budgets captured at [`lower_budget`], used by elastic headroom scaling.
static BUDGET_BASE: AtomicU64 = AtomicU64::new(0);
static BASE_CATEGORIES: Mutex<[u64; CATEGORIES]> = Mutex::new([0; CATEGORIES]);
static LAST_BUDGET_FRAME: AtomicU64 = AtomicU64::new(0);
/// Hand-outs refused for the budget since the start, and that count at the last elastic change: a difference is
/// a title starved since then ([`adjust_budget_for_headroom`]).
static BUDGET_REFUSALS: AtomicU64 = AtomicU64::new(0);
static BUDGET_REFUSALS_SEEN: AtomicU64 = AtomicU64::new(0);

/// [`BUDGET_FROM`] in words, for the refusal line.
fn budget_from(from: u8) -> &'static str {
    match from {
        BUDGET_ASKED => "asked for at launch",
        BUDGET_ELASTIC => "adjusted for memory headroom",
        _ => "the title's own",
    }
}

/// Captures the effective baseline pool and category budgets after launch-time
/// lowering so elastic headroom scaling can shrink and restore them cleanly.
fn record_base_budgets(t: &Title, current: u64) {
    if current == 0 {
        return;
    }
    let mut cats = [0u64; CATEGORIES];
    for (i, slot) in cats.iter_mut().enumerate() {
        let at = (t.categories + i * 8) as *const u64;
        // SAFETY: the title's category budget table in its mapped image.
        *slot = unsafe { at.read_volatile() };
    }
    *BASE_CATEGORIES.lock().unwrap_or_else(|e| e.into_inner()) = cats;
    BUDGET_BASE.store(current, Ordering::Release);
}

/// What [`elastic_step`] decides from: the title's pool budget, its baseline and the title's use of it, and the
/// device's use and target (the Metal governor's), all in bytes; `starved`: hand-outs were refused for the budget
/// since the last change.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
struct Elastic {
    current: u64,
    base: u64,
    pool_used: u64,
    used: u64,
    target: u64,
    starved: bool,
}

/// Room the budget always leaves over what the title holds (the original project 0108a21, 6b6eb3a): with the budget at
/// exactly its use (as here until 22 Dec) the title's tile heap stood full and every map was refused, the state in
/// which the crash at ntdll+0xccaa0 (a call through a garbage pointer) came in the long runs of 20-21 Dec.
const LIVE_CUSHION: u64 = 128 << 20;

/// The next pool budget, or `None` to keep it. Over the device's target it shrinks by a step, to no less than
/// half the baseline and never under what the title already holds plus [`LIVE_CUSHION`] (a budget at or under its
/// use refuses every map, and the title does not give back enough to get out of it: the world stops streaming in).
/// A budget under that floor goes back up to it at once, over the target or not. Under the target it grows back by
/// a step with room to spare, and at once while the title is starved: the target's own passes trim textures if the
/// step goes over it.
#[cfg_attr(not(windows), allow(dead_code))]
fn elastic_step(e: Elastic) -> Option<u64> {
    const SHRINK_STEP: u64 = 64 << 20;
    const GROW_STEP: u64 = 32 << 20;
    const GROW_HEADROOM: u64 = 256 << 20;
    const MIN_FLOOR: u64 = 512 << 20;
    const ALIGN: u64 = 0xFFFF;
    let live_floor = ((e.pool_used.saturating_add(LIVE_CUSHION) + ALIGN) & !ALIGN).min(e.base);
    let floor = MIN_FLOOR.min(e.base).max((e.base / 2) & !ALIGN).max(live_floor);
    let next = if e.current < live_floor {
        live_floor
    } else if e.used > e.target {
        if e.current <= floor {
            return None;
        }
        e.current.saturating_sub(SHRINK_STEP).max(floor) & !ALIGN
    } else if e.current < e.base && (e.starved || e.used.saturating_add(GROW_HEADROOM) <= e.target) {
        e.current.saturating_add(GROW_STEP).max(live_floor).min(e.base) & !ALIGN
    } else {
        return None;
    };
    (next != e.current).then_some(next)
}

/// Adjusts the title's stream pool budget elastically based on Metal governor
/// headroom so the title throttles streaming before hitting macOS working-set
/// limits, and steps back up smoothly once headroom recovers.
#[cfg(windows)]
pub(crate) fn adjust_budget_for_headroom(frame: u64, used: u64, target: u64) {
    const GROW_EVERY_FRAMES: u64 = 30;
    const SHRINK_EVERY_FRAMES: u64 = 5;

    let base = BUDGET_BASE.load(Ordering::Acquire);
    if base == 0 || target == 0 {
        return;
    }
    let Some(t) = TITLE.get() else {
        return;
    };
    let last = LAST_BUDGET_FRAME.load(Relaxed);
    let over = used > target;
    let interval = if over { SHRINK_EVERY_FRAMES } else { GROW_EVERY_FRAMES };
    if frame < last.saturating_add(interval) {
        return;
    }
    // SAFETY: the title's pool budget and its use of it, eight bytes each in its mapped image.
    let (current, pool_used) =
        unsafe { ((t.budget as *const u64).read_volatile(), (t.used as *const u64).read_volatile()) };
    let refusals = BUDGET_REFUSALS.load(Relaxed);
    let starved = refusals != BUDGET_REFUSALS_SEEN.load(Relaxed);
    let Some(next) = elastic_step(Elastic { current, base, pool_used, used, target, starved }) else {
        return;
    };
    LAST_BUDGET_FRAME.store(frame, Relaxed);
    BUDGET_REFUSALS_SEEN.store(refusals, Relaxed);
    let cats = *BASE_CATEGORIES.lock().unwrap_or_else(|e| e.into_inner());
    let _lock = Locked::take();
    for (i, &base_cat) in cats.iter().enumerate() {
        let at = (t.categories + i * 8) as *mut u64;
        let scaled = ((u128::from(base_cat) * u128::from(next) / u128::from(base)) as u64) & !0xFFFF;
        // SAFETY: the title's category budgets in its mapped image, under the pager lock.
        unsafe { at.write_volatile(scaled) };
    }
    // SAFETY: the title's pool budget in its mapped image, under the pager lock.
    unsafe { (t.budget as *mut u64).write_volatile(next) };
    if next < base {
        BUDGET_FROM.store(BUDGET_ELASTIC, Relaxed);
    } else {
        BUDGET_FROM.store(if ASKED.load(Relaxed) != 0 { BUDGET_ASKED } else { BUDGET_TITLES }, Relaxed);
    }
    if next > current {
        notify_freed(true, FreedSlots::default());
    }
}

/// The budget the launch asked for (`SILICA_STREAM_BUDGET`) takes the place
/// of the title's, with the category budgets lowered in its ratio (as
/// `silica_loader::stream_budget` does at the title's own pager init, which
/// is not run here). Called from [`open`]: the title's init calls the
/// pager's init right after it has set the budgets, and no hand-out comes
/// before it. Only lower: one at or above the title's leaves the title's.
fn lower_budget() {
    let t = title();
    // SAFETY: the title's pool budget, eight bytes in its mapped image.
    let own = unsafe { (t.budget as *const u64).read_volatile() };
    let asked = ASKED.load(Relaxed) & !0xFFFF;
    if asked == 0 {
        record_base_budgets(t, own);
        return;
    }
    if own == 0 || asked >= own {
        tracing::warn!(
            asked_mb = asked >> 20,
            title_mb = own >> 20,
            "streamed memory: the budget asked for (SILICA_STREAM_BUDGET) is not below the title's, which stays"
        );
        record_base_budgets(t, own);
        return;
    }
    for i in 0..CATEGORIES {
        let at = (t.categories + i * 8) as *mut u64;
        // SAFETY: the title's ten budgets, eight bytes each, in its mapped
        // image; its init thread is in the pager's init and nothing reads
        // them before a hand-out.
        unsafe { at.write_volatile(((u128::from(at.read_volatile()) * u128::from(asked) / u128::from(own)) as u64) & !0xFFFF) };
    }
    // SAFETY: the title's pool budget, as above.
    unsafe { (t.budget as *mut u64).write_volatile(asked) };
    BUDGET_FROM.store(BUDGET_ASKED, Relaxed);
    record_base_budgets(t, asked);
    tracing::info!(
        "streamed memory: the title's pool budget lowered from {} MB to {} MB (SILICA_STREAM_BUDGET), its category \
         budgets in the same ratio",
        own >> 20,
        asked >> 20
    );
}

/// The arena `[base, base + len)` was reserved (in place of
/// `xmem_pager_init`): hand-outs come from it from now on.
///
/// mac: `direct`: the reservation is one the runtime committed whole for
/// Metal buffers' pages to be shown in; then the GPU's half shows such
/// buffers ([`commit_step`]). Else it is only reserved, and every step is
/// The title's own pages committed and wrapped.
///
/// mac: `window_b`: a second reservation of the same kind and size, which
/// The title is told as its GPU window (0: none, the arena is both
/// windows). A step of the GPU's half then shows its Metal
/// buffer at both addresses, as the pool's pages were shown in both
/// windows. With one window for both the title runs in a mode this line
/// had never run it in (its code tests whether the windows are one in more
/// places than the replaced functions), and it went to a black screen again
/// and again.
pub fn open(base: usize, len: usize, direct: bool, window_b: usize) {
    DIRECT.store(direct, Relaxed);
    WINDOW_B.store(if direct { window_b } else { 0 }, Relaxed);
    let pages = (len / PAGE) as u32;
    STEP_PAGES.store(step_asked(std::env::var("SILICA_ARENA_STEP_MB").ok().as_deref()), Relaxed);
    RESERVED.store(len, Relaxed);
    ARENA[0].store(base, Relaxed);
    ARENA[1].store(pages as usize * PAGE, Relaxed);
    *state() = Some(State::new(base, pages));
    lower_budget();
    if let Err(e) = std::thread::Builder::new().name("silica pager steps".into()).spawn(reaper) {
        tracing::error!(%e, "streamed memory: no thread to give the arena's empty steps back; they stay committed");
    }
    tracing::info!(
        base = format_args!("{base:#x}"),
        len = format_args!("{:#x}", pages as usize * PAGE),
        direct,
        step_mib = step_pages() as usize * PAGE >> 20,
        lazy = lazy(),
        "streamed memory: the layer's allocator serves the pager's hand-outs from this arena (both of the pager's \
         windows; SILICA_PAGER_ARENA), the CPU's chunks from its lower half, the GPU's from its upper; no pool is made"
    );
}

/// The arena of `len` bytes could not be reserved: the pager's windows
/// stay unset (said).
pub fn not_reserved(len: usize) {
    tracing::error!(
        len = format_args!("{len:#x}"),
        "streamed memory: the arena could not be reserved; the pager's windows stay unset"
    );
}

fn title() -> &'static Title {
    TITLE.get().expect("the allocator is installed before the title runs")
}

/// The title's lock, held while this lives.
struct Locked(&'static Title);

impl Locked {
    fn take() -> Locked {
        Locked::of(title())
    }

    /// The lock of `t`, taken (none where it names no lock function: tests).
    fn of(t: &'static Title) -> Locked {
        if t.lock_fn != 0 {
            // SAFETY: the title's lock function on its lock, as its pager calls it.
            let lock: extern "system" fn(usize) = unsafe { std::mem::transmute(t.lock_fn) };
            lock(t.lock);
        }
        Locked(t)
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        if self.0.unlock_fn != 0 {
            // SAFETY: as above.
            let unlock: extern "system" fn(usize) = unsafe { std::mem::transmute(self.0.unlock_fn) };
            unlock(self.0.lock);
        }
    }
}

impl Locked {
    fn used(&self) -> u64 {
        // SAFETY: the title's counter, eight bytes in its image; written
        // under the lock this holds.
        unsafe { (self.0.used as *const u64).read_volatile() }
    }
    fn set_used(&self, v: u64) {
        // SAFETY: as above.
        unsafe { (self.0.used as *mut u64).write_volatile(v) }
    }
    fn budget(&self) -> u64 {
        // SAFETY: as above.
        unsafe { (self.0.budget as *const u64).read_volatile() }
    }
    fn starve(&self) {
        // SAFETY: the title's flag, a byte in its image.
        unsafe { (self.0.starved as *mut u8).write_volatile(1) }
    }
    fn peak(&self) {
        let used = self.used();
        // SAFETY: the title's peak, eight bytes in its image.
        unsafe {
            let peak = self.0.peak as *mut u64;
            if peak.read_volatile() < used {
                peak.write_volatile(used);
            }
        }
    }
}

/// What a block was handed out for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A resource map's virtual chunk: the CPU's.
    Cpu,
    /// A physical chunk: the GPU's.
    Gpu,
}

#[derive(Clone, Copy, Debug)]
struct Block {
    order: u8,
    kind: Kind,
    /// Its first pages that are committed: its chunk's.
    committed: u32,
}

/// A small page: whether it holds GPU chunks, and which of its 16 slots are
/// handed out.
#[derive(Clone, Copy, Debug)]
struct Small {
    gpu: bool,
    used: u16,
}

/// The longest run of free slots in a small page's bitmap: its start and
/// length.
fn longest_free(used: u16) -> (u32, u32) {
    let (mut best, mut at, mut run) = ((0, 0), 0, 0);
    for slot in 0..16 {
        if used >> slot & 1 == 0 {
            if run == 0 {
                at = slot;
            }
            run += 1;
            if run > best.1 {
                best = (at, run);
            }
        } else {
            run = 0;
        }
    }
    best
}

/// The first run of `n` free slots in a small page's bitmap.
fn first_fit(used: u16, n: u32) -> Option<u32> {
    let mask = ((1u32 << n) - 1) as u16;
    (0..=16 - n).find(|&slot| used & (mask << slot) == 0)
}

/// The buddy allocator over the arena's pages: free blocks by order, each
/// at a page aligned to its size.
struct Buddy {
    free: Vec<BTreeSet<u32>>,
}

impl Buddy {
    fn new(pages: u32) -> Buddy {
        let mut free = vec![BTreeSet::new(); MAX_ORDER + 1];
        let mut at = 0u32;
        while at < pages {
            let order = (0..=MAX_ORDER as u32)
                .rev()
                .find(|&k| at % (1 << k) == 0 && at as u64 + (1u64 << k) <= pages as u64)
                .unwrap_or(0);
            free[order as usize].insert(at);
            at += 1 << order;
        }
        Buddy { free }
    }

    /// A block of 2^`order` pages: the lowest free one that fits.
    fn take(&mut self, order: usize) -> Option<u32> {
        let (mut k, at) =
            (order..=MAX_ORDER).filter_map(|k| Some((k, *self.free[k].first()?))).min_by_key(|&(_, at)| at)?;
        self.free[k].remove(&at);
        while k > order {
            k -= 1;
            self.free[k].insert(at + (1 << k));
        }
        Some(at)
    }

    fn give(&mut self, mut at: u32, mut order: usize) {
        while order < MAX_ORDER {
            let buddy = at ^ (1 << order);
            if !self.free[order].remove(&buddy) {
                break;
            }
            at = at.min(buddy);
            order += 1;
        }
        self.free[order].insert(at);
    }
}

/// The order of the block for `bytes`: the power of two of pages that holds
/// them.
fn order_for(bytes: u64) -> usize {
    let pages = bytes.div_ceil(PAGE as u64).max(1);
    pages.next_power_of_two().trailing_zeros() as usize
}

fn round64k(bytes: u64) -> u64 {
    bytes.wrapping_add(0xFFFF) & !0xFFFF
}

/// mac: the pages of a step, the grain the arena is committed in ([`Piece`]): `SILICA_ARENA_STEP_MB`, a power of two from
/// 1 to 32, 2 unless set. A step stays in memory whole while one page of it is handed out. In a 32 MiB step 170 to 390
/// MiB of the GPU's half stood empty while driving, which steps of 4 MiB give back, and 260 to 520 with 2.
static STEP_PAGES: AtomicU32 = AtomicU32::new(STEP_DEFAULT);
const STEP_DEFAULT: u32 = ((2 << 20) / PAGE) as u32;

fn step_pages() -> u32 {
    STEP_PAGES.load(Relaxed)
}

/// `SILICA_ARENA_STEP_MB` as pages; what is no power of two from 1 to 32 is the default.
fn step_asked(value: Option<&str>) -> u32 {
    match value.and_then(|v| v.trim().parse::<u32>().ok()) {
        Some(mb) if mb.is_power_of_two() && mb <= 32 => mb * ((1 << 20) / PAGE) as u32,
        _ => STEP_DEFAULT,
    }
}

/// mac: whether a piece of the GPU's half stays out of the GPU's memory until something hands it to GPU work
/// (`SILICA_ARENA_LAZY`, on unless 0). The processor copies the title's textures, so the originals are never read there:
/// macOS may compress or swap them.
fn lazy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("SILICA_ARENA_LAZY").map_or(true, |v| v.trim() != "0"))
}

/// The addresses at which the title's windows show what lies at `at`: itself, and its place in the other window.
pub(crate) fn shown_at(at: usize) -> [Option<usize>; 2] {
    let (base, size, b) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed), WINDOW_B.load(Relaxed));
    let other = if in_arena(at, 1) {
        in_window_b(at)
    } else if b != 0 && (b..b + size).contains(&at) {
        Some(base + (at - b))
    } else {
        None
    };
    [Some(at), other]
}

/// mac: how long a step stands with no page handed out before it goes back
/// to the system ([`tick`]).
const IDLE: std::time::Duration = std::time::Duration::from_secs(2);

/// mac: how many empty steps stay committed instead of going back to the
/// system after [`IDLE`] (`SILICA_ARENA_KEEP` in MB, default 256, 0 for
/// none; as vodka's `LARP_ARENA_KEEP`). Driving gave steps back and
/// committed them again within seconds, a commit costing up to ~30 ms on
/// the allocating thread.
fn keep_steps() -> usize {
    static STEPS: OnceLock<usize> = OnceLock::new();
    *STEPS.get_or_init(|| {
        // The tests count every step that goes back.
        let default = if cfg!(test) { 0 } else { 256 };
        let mb: usize = std::env::var("SILICA_ARENA_KEEP").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default);
        let steps = mb.min(1 << 20).saturating_mul(1 << 20) / (step_pages() as usize * PAGE);
        if steps > 0 {
            tracing::info!("streamed memory: up to {steps} empty steps ({mb} MB) stay committed (SILICA_ARENA_KEEP=0 for none)");
        }
        steps
    })
}

/// mac: `SILICA_ARENA_TAILS=1` (off unless set): blocks of up to 2 MiB and small pages share pieces of 2 MiB page by page
/// ([`Shared`]). In the buddy allocator a block is a power of two of pages, so a chunk of 1.1 MiB keeps 0.9 MiB from
/// everyone, and in the GPU's half those stay in memory with their step.
fn tails_asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// mac: the 2 MiB pieces (a step's, if that is smaller) blocks share, by their first page, with the pages handed out in
/// each. A block still starts at a multiple of its power of two, and takes its chunk's pages only. The fullest piece it
/// fits in is taken, so that the emptier ones run empty and go back, and a new one of the buddy allocator's only if none
/// has room. In a simulation with sizes like the game's textures the holes went from 240-374 to 169-260 MiB by that; with
/// the lowest piece in its place by 11 to 14 MiB only. In a drive: about 490 to 400.
#[derive(Default)]
struct Shared {
    used: BTreeMap<u32, u32>,
}

impl Shared {
    fn bits(pages: u32) -> u32 {
        u32::MAX >> (32 - pages)
    }

    /// Where `pages` pages (1 to 32) at a multiple of 2^`order` fit in a piece of `size` pages.
    fn fit(used: u32, size: u32, order: usize, pages: u32) -> Option<u32> {
        (0..size).step_by(1 << order).find(|&at| used & Self::bits(pages) << at == 0)
    }

    fn take(&mut self, size: u32, order: usize, pages: u32) -> Option<u32> {
        let room = |(&first, &used): (&u32, &u32)| Some((first, used.count_ones(), Self::fit(used, size, order, pages)?));
        // Of equally full ones the lowest.
        let (first, _, at) = self.used.iter().filter_map(room).max_by_key(|&(first, full, _)| (full, std::cmp::Reverse(first)))?;
        self.used.entry(first).and_modify(|used| *used |= Self::bits(pages) << at);
        Some(first + at)
    }

    /// The pages go back; true if the piece from `first` is empty by that, and gone from here.
    fn give(&mut self, first: u32, page: u32, pages: u32) -> bool {
        let Some(used) = self.used.get_mut(&first) else { return false };
        *used &= !(Self::bits(pages) << (page - first));
        let empty = *used == 0;
        if empty {
            self.used.remove(&first);
        }
        empty
    }
}

/// mac: a run of steps committed at once, which has one buffer. A block of more than a step has a piece of its own of
/// just the steps its committed pages lie in, so that nothing handed out lies across two buffers; smaller ones share
/// pieces of one step.
#[derive(Clone, Copy)]
struct Piece {
    steps: u32,
    /// Its pages handed out (or resting).
    live: u32,
    decommitting: bool,
    /// Since when it has had none handed out.
    idle: Option<std::time::Instant>,
}

struct State {
    base: usize,
    pages: u32,
    /// mac: the first page of the GPU's half; the CPU's is `[0, half)`.
    half: u32,
    /// The halves' allocators (CPU, GPU), each over its own pages from 0.
    buddy: [Buddy; 2],
    /// mac: the pages of a step ([`step_pages`] when the arena was opened).
    grain: u32,
    /// mac: whether blocks share pieces page by page ([`tails_asked`]), and the shared ones of the halves (CPU, GPU).
    tails: bool,
    shared: [Shared; 2],
    /// mac: what is committed, by its first step.
    pieces: BTreeMap<u32, Piece>,
    /// mac: how a step is committed and wrapped, and unwrapped and
    /// decommitted ([`commit_step`], [`decommit_step`]; tests count instead).
    committer: fn(usize, usize, bool) -> bool,
    decommitter: fn(usize, usize) -> bool,
    /// mac: whether an empty piece (by its address; true: of the GPU's half) can go back at once, with no wait for the GPU.
    replaceable: fn(usize, bool) -> bool,
    /// Live blocks by first page.
    blocks: BTreeMap<u32, Block>,
    /// Small pages by page, and per class (CPU 0, GPU 1) and longest free
    /// run (1 to 16) the pages that have it.
    small: BTreeMap<u32, Small>,
    runs: [[BTreeSet<u32>; 17]; 2],
    /// Blocks given back while a storage read still wrote them (first
    /// page, order and committed pages): free again once it does not
    /// ([`State::settle`]).
    resting: Vec<(u32, usize, u32)>,
    /// What is handed out, by the allocator's own count: blocks of chunks
    /// (their chunks' bytes rounded to 64 KiB), small pages (64 KiB each).
    counted: u64,
}

/// Settles resting blocks in place, keeping the vector's allocation for later waits.
fn settle_resting(
    resting: &mut Vec<(u32, usize, u32)>,
    mut written: impl FnMut(u32, usize, u32) -> bool,
    mut release: impl FnMut(u32, usize, u32),
) {
    let mut i = 0;
    while i < resting.len() {
        let (page, order, committed) = resting[i];
        if written(page, order, committed) {
            i += 1;
        } else {
            // Resting ranges are independent; their order does not affect release.
            resting.swap_remove(i);
            release(page, order, committed);
        }
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn new(base: usize, pages: u32) -> State {
        // The halves meet on a step's edge.
        let grain = step_pages();
        let half = (pages / 2) / grain * grain;
        State {
            base,
            pages,
            half,
            buddy: [Buddy::new(half), Buddy::new(pages - half)],
            grain,
            tails: tails_asked(std::env::var("SILICA_ARENA_TAILS").ok().as_deref()),
            shared: Default::default(),
            pieces: BTreeMap::new(),
            committer: commit_step,
            decommitter: decommit_step,
            replaceable,
            blocks: BTreeMap::new(),
            small: BTreeMap::new(),
            runs: std::array::from_fn(|_| std::array::from_fn(|_| BTreeSet::new())),
            resting: Vec::new(),
            counted: 0,
        }
    }

    /// A block of 2^`order` pages of the half (the GPU's or the CPU's): the
    /// lowest free one that fits.
    fn take(&mut self, order: usize, gpu: bool) -> Option<u32> {
        let at = self.buddy[usize::from(gpu)].take(order)?;
        Some(if gpu { at + self.half } else { at })
    }

    /// The block at `page` goes back to its half's free ones.
    fn free(&mut self, page: u32, order: usize) {
        if page >= self.half {
            self.buddy[1].give(page - self.half, order);
        } else {
            self.buddy[0].give(page, order);
        }
    }

    /// The pages of a shared piece, which lies in one step.
    fn shared_pages(&self) -> u32 {
        self.grain.min(32)
    }

    fn shares(&self, order: usize) -> bool {
        self.tails && 1u32 << order <= self.shared_pages()
    }

    /// The pages a block of 2^`order` pages keeps from others: its chunk's `committed` ones in a shared piece, else all.
    fn held(&self, order: usize, committed: u32) -> u32 {
        if self.shares(order) { committed } else { 1 << order }
    }

    /// Room for a block of 2^`order` pages with a chunk of `committed`: in a shared piece, or one of its own.
    fn take_room(&mut self, order: usize, committed: u32, gpu: bool) -> Option<u32> {
        if !self.shares(order) {
            return self.take(order, gpu);
        }
        let size = self.shared_pages();
        if let Some(page) = self.shared[usize::from(gpu)].take(size, order, committed) {
            return Some(page);
        }
        let first = self.take(size.trailing_zeros() as usize, gpu)?;
        self.shared[usize::from(gpu)].used.insert(first, Shared::bits(committed));
        Some(first)
    }

    /// The room of such a block goes back.
    fn free_room(&mut self, page: u32, order: usize, committed: u32) {
        if !self.shares(order) {
            return self.free(page, order);
        }
        // The halves meet on a step's edge, so a piece starts at a multiple of its pages in both.
        let first = page / self.shared_pages() * self.shared_pages();
        if self.shared[usize::from(page >= self.half)].give(first, page, committed) {
            self.free(first, self.shared_pages().trailing_zeros() as usize);
        }
    }

    fn address(&self, page: u32) -> usize {
        self.base + page as usize * PAGE
    }

    /// The arena page of `address`, if it lies in the arena.
    fn page_of(&self, address: usize) -> Option<u32> {
        let off = address.checked_sub(self.base)?;
        let page = (off / PAGE) as u32;
        (page < self.pages).then_some(page)
    }

    /// Whether a storage read still writes one of the `pages` pages from
    /// `page`. Asks the scheduler's destination index with the allocator's
    /// lock held: counted, with its time.
    fn written_at(base: usize, page: u32, pages: u32) -> bool {
        add(IN_FLIGHT_ASKS, 1);
        in_flight(base + page as usize * PAGE, pages as usize * PAGE)
    }

    /// A block nothing holds any more, its first `committed` pages
    /// committed, goes back to the free ones and its pages to the system,
    /// unless a storage read still writes it: then it rests as it is.
    fn give(&mut self, page: u32, order: usize, committed: u32) {
        let held = self.held(order, committed);
        if Self::written_at(self.base, page, held) {
            self.resting.push((page, order, committed));
            add(RESTED, 1);
        } else {
            self.decommit(page, committed);
            self.free_room(page, order, committed);
        }
    }

    /// The resting blocks whose reads are done go back to the free ones.
    fn settle(&mut self) {
        if self.resting.is_empty() {
            return;
        }
        let base = self.base;
        let mut resting = std::mem::take(&mut self.resting);
        let mut done = Vec::new();
        let written = |page, order, committed| Self::written_at(base, page, self.held(order, committed));
        settle_resting(&mut resting, written, |page, order, committed| done.push((page, order, committed)));
        self.resting = resting;
        for (page, order, committed) in done {
            self.decommit(page, committed);
            self.free_room(page, order, committed);
        }
    }

    /// The range of `steps` steps from `first` in the arena.
    fn piece_range(&self, first: u32, steps: u32) -> (usize, usize) {
        let from = first as usize * self.grain as usize * PAGE;
        (self.base + from, (steps as usize * self.grain as usize * PAGE).min(self.pages as usize * PAGE - from))
    }

    /// The pieces the steps `[from, to)` touch, by their first step.
    fn pieces_in(&self, from: u32, to: u32) -> Vec<(u32, Piece)> {
        let before = self.pieces.range(..from).next_back().filter(|&(&first, p)| first + p.steps > from);
        before.into_iter().chain(self.pieces.range(from..to)).map(|(&first, &p)| (first, p)).collect()
    }

    /// The pieces `pages` pages from `page` lie in, with the pages of each.
    fn pieces_of(&self, page: u32, pages: u32) -> Vec<(u32, u32)> {
        let end = page + pages;
        self.pieces_in(page / self.grain, end.div_ceil(self.grain))
            .into_iter()
            .map(|(first, p)| (first, ((first + p.steps) * self.grain).min(end) - (first * self.grain).max(page)))
            .collect()
    }

    /// A piece that is not committed yet: `steps` steps from `first`, with nothing handed out. False if the host refused.
    fn add_piece(&mut self, first: u32, steps: u32) -> bool {
        let (at, len) = self.piece_range(first, steps);
        if !(self.committer)(at, len, first * self.grain >= self.half) {
            return false;
        }
        self.pieces.insert(first, Piece { steps, live: 0, decommitting: false, idle: Some(std::time::Instant::now()) });
        IDLE_PIECES.fetch_add(1, Relaxed);
        note_piece(first, steps, true);
        add(COMMITS, u64::from(steps));
        COMMITTED.fetch_add(len as u64, Relaxed);
        true
    }

    /// The piece at `first` went back to the system.
    fn drop_piece(&mut self, first: u32) {
        let Some(p) = self.pieces.remove(&first) else { return };
        note_piece(first, p.steps, false);
        add(DECOMMITS, u64::from(p.steps));
        COMMITTED.fetch_sub(self.piece_range(first, p.steps).1 as u64, Relaxed);
    }

    /// Counts `pages` pages from `page`, which a hand-out takes from the
    /// free ones, as handed out, the steps they lie in committed as one piece
    /// (mac: not the pages themselves); false if the host
    /// refused, and then nothing is counted.
    fn commit(&mut self, page: u32, pages: u32) -> bool {
        let (from, to) = (page / self.grain, (page + pages).div_ceil(self.grain));
        let there = self.pieces_in(from, to);
        if there.iter().any(|(_, p)| p.decommitting) {
            return false;
        }
        // One in use that holds them all, or an empty one of just these steps, stays as it is.
        let fits = |&(first, p): &(u32, Piece)| {
            if p.live != 0 { first <= from && first + p.steps >= to } else { first == from && p.steps == to - from }
        };
        if !(there.len() == 1 && fits(&there[0])) {
            // Empty ones of another size go back first. What cannot keeps its buffer, and the rest gets some of its own:
            // the hand-out then lies across the edges between them ([`CROSSING`]).
            for &(first, p) in there.iter().filter(|(_, p)| p.live == 0) {
                let (at, len) = self.piece_range(first, p.steps);
                if (self.replaceable)(at, first * self.grain >= self.half) && (self.decommitter)(at, len) {
                    IDLE_PIECES.fetch_sub(1, Relaxed);
                    self.drop_piece(first);
                }
            }
            let mut next = from;
            for (first, p) in self.pieces_in(from, to) {
                if first > next && !self.add_piece(next, first - next) {
                    return false;
                }
                next = first + p.steps;
            }
            if next < to && !self.add_piece(next, to - next) {
                return false;
            }
        }
        count::handed_out(page, pages);
        for (i, (first, n)) in self.pieces_of(page, pages).into_iter().enumerate() {
            if let Some(p) = self.pieces.get_mut(&first) {
                if p.live == 0 && p.idle.take().is_some() {
                    IDLE_PIECES.fetch_sub(1, Relaxed);
                }
                p.live += n;
            }
            if i > 0 && let Some(c) = CROSSING.get(first as usize) {
                c.fetch_add(1, Relaxed);
            }
        }
        true
    }

    /// The `pages` pages from `page`, of a block that goes back to the free
    /// ones, are handed out no more; a step left with none stands idle from
    /// now, and goes back to the system after [`IDLE`] ([`reaper`]).
    fn decommit(&mut self, page: u32, pages: u32) {
        for (i, (first, n)) in self.pieces_of(page, pages).into_iter().enumerate() {
            if let Some(p) = self.pieces.get_mut(&first) {
                p.live = p.live.saturating_sub(n);
                if p.live == 0 && p.idle.is_none() {
                    p.idle = Some(std::time::Instant::now());
                    IDLE_PIECES.fetch_add(1, Relaxed);
                }
            }
            if i > 0 && let Some(c) = CROSSING.get(first as usize) {
                c.fetch_sub(1, Relaxed);
            }
        }
    }

    /// Marks up to `most` idle pieces as going back and returns their `(first step, at, len)`
    /// plus the decommitter, so that the caller can invoke `VirtualFree` /
    /// Metal unwrap outside the pager lock. The longest idle go first, but
    /// [`keep_steps`] empty steps stay committed for the next hand-outs.
    fn collect_reap(&mut self, before: std::time::Instant, most: usize) -> (Vec<(u32, usize, usize)>, fn(usize, usize) -> bool) {
        let empty = self.pieces.iter().filter(|(_, p)| !p.decommitting && p.live == 0);
        let mut left: usize = empty.clone().map(|(_, p)| p.steps as usize).sum();
        let mut idle: Vec<(std::time::Instant, u32, u32)> =
            empty.filter_map(|(&first, p)| Some((p.idle.filter(|&since| since <= before)?, first, p.steps))).collect();
        idle.sort_unstable();
        let mut due = Vec::new();
        for (_, first, steps) in idle {
            if due.len() == most || left <= keep_steps() {
                break;
            }
            if left - (steps as usize) < keep_steps() {
                continue;
            }
            left -= steps as usize;
            if let Some(p) = self.pieces.get_mut(&first) {
                p.decommitting = true;
                p.idle = None;
                IDLE_PIECES.fetch_sub(1, Relaxed);
            }
            let (at, len) = self.piece_range(first, steps);
            due.push((first, at, len));
        }
        (due, self.decommitter)
    }

    /// Finalizes pieces whose off-lock decommit completed.
    fn finish_reap(&mut self, results: &[(u32, bool)]) -> usize {
        let mut gone = 0;
        for &(first, ok) in results {
            if ok {
                self.drop_piece(first);
                gone += 1;
            } else if let Some(p) = self.pieces.get_mut(&first) {
                // Refused (said): stays committed and is not asked again.
                p.decommitting = false;
            }
        }
        gone
    }

    /// Gives the pieces with no page handed out since before `before` back
    /// to the system: unwrapped, then decommitted. How many went.
    #[cfg(test)]
    fn reap(&mut self, before: std::time::Instant) -> usize {
        let (due, decommitter) = self.collect_reap(before, usize::MAX);
        let results: Vec<(u32, bool)> = due.into_iter().map(|(first, at, len)| (first, decommitter(at, len))).collect();
        self.finish_reap(&results)
    }

    /// A block that holds `bytes`, handed out as `kind`: it counts `bytes`
    /// (a multiple of 64 KiB).
    fn block(&mut self, bytes: u64, kind: Kind) -> Option<usize> {
        let order = order_for(bytes);
        self.settle();
        let committed = (round64k(bytes) / PAGE as u64) as u32;
        let Some(page) = self.take_room(order, committed, kind == Kind::Gpu) else {
            refuse(REFUSED_ROOM, round64k(bytes));
            return None;
        };
        if !self.commit(page, committed) {
            self.free_room(page, order, committed);
            refuse(REFUSED_ROOM, round64k(bytes));
            return None;
        }
        self.blocks.insert(page, Block { order: order as u8, kind, committed });
        self.counted += round64k(bytes);
        Some(self.address(page))
    }

    /// Gives back the block at `address` that was handed out as `kind` for
    /// `bytes`: its bytes counted, or None (said) if no such block is live.
    fn unblock(&mut self, address: usize, bytes: u64, kind: Kind, what: &str) -> Option<Block> {
        let page = self.page_of(address).filter(|&p| self.address(p) == address);
        let Some((page, b)) = page.and_then(|p| Some((p, *self.blocks.get(&p)?))) else {
            breach(format_args!("{what}: {address:#x}+{bytes:#x} is no block handed out; nothing is given back"));
            return None;
        };
        if b.kind != kind || (PAGE << b.order) < round64k(bytes) as usize {
            breach(format_args!(
                "{what}: {address:#x}+{bytes:#x} does not match the block handed out there ({:?}, {:#x} bytes); \
                 nothing is given back",
                b.kind,
                PAGE << b.order
            ));
            return None;
        }
        self.blocks.remove(&page);
        self.give(page, b.order as usize, b.committed);
        self.counted = self.counted.saturating_sub(round64k(bytes));
        // The Metal ray-tracing structures named in the block end (`SILICA_METAL_RT_FREE`).
        crate::metal::rt::released(address, self.held(b.order as usize, b.committed) as usize * PAGE);
        Some(b)
    }

    fn index(&mut self, page: u32, s: Small, on: bool) {
        let run = if s.used == u16::MAX { 0 } else { longest_free(s.used).1 } as usize;
        if run == 0 {
            return;
        }
        let set = &mut self.runs[usize::from(s.gpu)][run];
        if on {
            set.insert(page);
        } else {
            set.remove(&page);
        }
    }

    fn set_small(&mut self, page: u32, s: Small) {
        if let Some(old) = self.small.insert(page, s) {
            self.index(page, old, false);
        }
        self.index(page, s, true);
    }

    /// `n` slots (1 to 16) in a small page of the class, from an existing
    /// page if one has them; a new page adds 64 KiB to the title's count,
    /// unless it stands at the budget.
    fn slots(&mut self, t: &Locked, n: u32, gpu: bool) -> Option<usize> {
        if n <= 15 {
            let found = (n as usize..=16)
                .filter_map(|run| self.runs[usize::from(gpu)][run].first().copied())
                .min();
            if let Some(page) = found {
                let mut s = self.small[&page];
                let slot = first_fit(s.used, n).expect("a page indexed by its longest free run has it");
                s.used |= (((1u32 << n) - 1) as u16) << slot;
                self.set_small(page, s);
                return Some(self.address(page) + slot as usize * SLOT);
            }
        }
        let asked = u64::from(n) * SLOT as u64;
        if t.used() == t.budget() {
            refuse(REFUSED_BUDGET, asked);
            return None;
        }
        self.settle();
        let Some(page) = self.take_room(0, 1, gpu) else {
            refuse(REFUSED_ROOM, asked);
            return None;
        };
        if !self.commit(page, 1) {
            self.free_room(page, 0, 1);
            refuse(REFUSED_ROOM, asked);
            return None;
        }
        t.set_used(t.used() + PAGE as u64);
        self.counted += PAGE as u64;
        self.set_small(page, Small { gpu, used: ((1u32 << n) - 1) as u16 });
        add(SMALL_PAGES, 1);
        Some(self.address(page))
    }

    /// Gives back `n` slots from `address` (the title's
    /// `xmem_pager_free_small`): a page handed out as a one-page block
    /// becomes a small page first, all of its slots handed out; a small page
    /// emptied goes back, and takes 64 KiB from the title's count.
    fn unslot(&mut self, t: &Locked, address: usize, n: u32, what: &str) -> (bool, Option<(bool, u32)>) {
        let Some(page) = self.page_of(address) else {
            breach(format_args!("{what}: {address:#x} is outside the arena; nothing is given back"));
            return (false, None);
        };
        let slot = ((address - self.address(page)) / SLOT) as u32;
        if n == 0 || slot + n > 16 || address % SLOT != 0 {
            breach(format_args!(
                "{what}: {n} slots from {address:#x} do not lie in one small page; nothing is given back"
            ));
            return (false, None);
        }
        if !self.small.contains_key(&page) {
            match self.blocks.get(&page) {
                Some(b) if b.order == 0 => {
                    let gpu = b.kind == Kind::Gpu;
                    self.blocks.remove(&page);
                    // Its 64 KiB stay counted, as the small page's.
                    self.set_small(page, Small { gpu, used: u16::MAX });
                    add(MADE_SMALL, 1);
                }
                _ => {
                    breach(format_args!(
                        "{what}: {n} slots from {address:#x}, a page that is no small page; nothing is given back"
                    ));
                    return (false, None);
                }
            }
        }
        let mut s = self.small[&page];
        let mask = (((1u32 << n) - 1) as u16) << slot;
        if s.used & mask != mask {
            breach(format_args!(
                "{what}: {n} slots from {address:#x}, of which some were not handed out (page {:#06x}); nothing is \
                 given back",
                s.used
            ));
            return (false, None);
        }
        s.used &= !mask;
        // The Metal ray-tracing structures named in the slots end (`SILICA_METAL_RT_FREE`).
        crate::metal::rt::released(address, (n as usize) << 12);
        if s.used != 0 {
            let run = longest_free(s.used).1;
            let gpu = s.gpu;
            self.set_small(page, s);
            return (false, Some((gpu, run)));
        }
        self.index(page, self.small[&page], false);
        self.small.remove(&page);
        self.give(page, 0, 1);
        t.set_used(t.used().wrapping_sub(PAGE as u64));
        self.counted = self.counted.saturating_sub(PAGE as u64);
        add(SMALL_EMPTIED, 1);
        (true, None)
    }
}

/// A chunk of a resource map, 24 bytes from +16: `{source, destination,
/// size}`; the virtual chunks first.
///
/// # Safety
/// `map` is a live resource map with at least `i + 1` chunks.
unsafe fn chunk(map: *mut u8, i: usize) -> *mut u64 {
    // SAFETY: by the contract.
    unsafe { map.add(16 + 24 * i).cast::<u64>() }
}

const MAX_REUSABLE_SLOTS: usize = 15;
const REFUSAL_KINDS: usize = 1 + 2 * MAX_REUSABLE_SLOTS;

struct FreeSignal<const N: usize> {
    generations: [AtomicU64; N],
    waiters: [AtomicUsize; N],
    wait: (Mutex<()>, Condvar),
}

impl<const N: usize> FreeSignal<N> {
    const fn new() -> Self {
        Self {
            generations: [const { AtomicU64::new(0) }; N],
            waiters: [const { AtomicUsize::new(0) }; N],
            wait: (Mutex::new(()), Condvar::new()),
        }
    }

    fn epoch(&self, idx: usize) -> u64 {
        self.generations[idx].load(Ordering::Acquire)
    }

    fn notify_up_to(&self, count: usize) {
        let limit = count.min(N);
        let mut any_waiters = false;
        for i in 0..limit {
            self.generations[i].fetch_add(1, Ordering::SeqCst);
            if self.waiters[i].load(Ordering::SeqCst) != 0 {
                any_waiters = true;
            }
        }
        if any_waiters {
            let _guard = self.wait.0.lock().unwrap_or_else(|e| e.into_inner());
            self.wait.1.notify_all();
        }
    }

    fn wait_timeout(&self, idx: usize, epoch: u64, backoff: Duration) {
        let guard = self.wait.0.lock().unwrap_or_else(|e| e.into_inner());
        self.waiters[idx].fetch_add(1, Ordering::SeqCst);
        if self.generations[idx].load(Ordering::SeqCst) == epoch {
            let (_guard, _) = self
                .wait
                .1
                .wait_timeout_while(guard, backoff, |_| {
                    self.generations[idx].load(Ordering::Acquire) == epoch
                })
                .unwrap_or_else(|e| e.into_inner());
        }
        self.waiters[idx].fetch_sub(1, Ordering::Release);
    }
}

static BUDGET_FREE: FreeSignal<1> = FreeSignal::new();
static CPU_SLOT_FREE: FreeSignal<MAX_REUSABLE_SLOTS> = FreeSignal::new();
static GPU_SLOT_FREE: FreeSignal<MAX_REUSABLE_SLOTS> = FreeSignal::new();

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RefusalKind {
    Budget,
    CpuSlots(u32),
    GpuSlots(u32),
}

impl RefusalKind {
    fn for_failed_chunk(size: u64, gpu: bool) -> Self {
        if size >= BIG {
            return Self::Budget;
        }
        let slots = slots_for(size);
        if slots > MAX_REUSABLE_SLOTS as u32 {
            return Self::Budget;
        }
        if gpu { Self::GpuSlots(slots) } else { Self::CpuSlots(slots) }
    }

    fn slot_index(n: u32) -> usize {
        (n as usize).saturating_sub(1).min(MAX_REUSABLE_SLOTS - 1)
    }

    fn spin_index(self) -> usize {
        match self {
            Self::Budget => 0,
            Self::CpuSlots(n) => 1 + Self::slot_index(n),
            Self::GpuSlots(n) => 1 + MAX_REUSABLE_SLOTS + Self::slot_index(n),
        }
    }

    fn epoch(self) -> u64 {
        match self {
            Self::Budget => BUDGET_FREE.epoch(0),
            Self::CpuSlots(n) => CPU_SLOT_FREE.epoch(Self::slot_index(n)),
            Self::GpuSlots(n) => GPU_SLOT_FREE.epoch(Self::slot_index(n)),
        }
    }

    fn wait_timeout(self, epoch: u64, backoff: Duration) {
        match self {
            Self::Budget => BUDGET_FREE.wait_timeout(0, epoch, backoff),
            Self::CpuSlots(n) => CPU_SLOT_FREE.wait_timeout(Self::slot_index(n), epoch, backoff),
            Self::GpuSlots(n) => GPU_SLOT_FREE.wait_timeout(Self::slot_index(n), epoch, backoff),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct FreedSlots {
    cpu_run: u32,
    gpu_run: u32,
}

impl FreedSlots {
    fn record(&mut self, freed: Option<(bool, u32)>) {
        if let Some((gpu, run)) = freed {
            if gpu {
                self.gpu_run = self.gpu_run.max(run);
            } else {
                self.cpu_run = self.cpu_run.max(run);
            }
        }
    }
}

fn notify_freed(freed_budget: bool, freed_slots: FreedSlots) {
    if freed_budget {
        BUDGET_FREE.notify_up_to(1);
        CPU_SLOT_FREE.notify_up_to(MAX_REUSABLE_SLOTS);
        GPU_SLOT_FREE.notify_up_to(MAX_REUSABLE_SLOTS);
    } else {
        if freed_slots.cpu_run != 0 {
            CPU_SLOT_FREE.notify_up_to(freed_slots.cpu_run as usize);
        }
        if freed_slots.gpu_run != 0 {
            GPU_SLOT_FREE.notify_up_to(freed_slots.gpu_run as usize);
        }
    }
}

const REFUSAL_SPIN_THRESHOLD: u32 = 16;
const REFUSAL_YIELD_THRESHOLD: u32 = 64;

#[derive(Debug, PartialEq, Eq)]
enum RefusalBackoff {
    Spin,
    Yield,
    Sleep(Duration),
}

fn refusal_backoff(streak: u32) -> RefusalBackoff {
    match streak {
        ..=REFUSAL_SPIN_THRESHOLD => RefusalBackoff::Spin,
        ..=REFUSAL_YIELD_THRESHOLD => RefusalBackoff::Yield,
        _ => RefusalBackoff::Sleep(Duration::from_millis(1)),
    }
}

#[derive(Clone, Copy, Default)]
struct RefusalSpin {
    epoch: u64,
    streak: u32,
}

thread_local! {
    static REFUSAL_SPIN: std::cell::RefCell<[RefusalSpin; REFUSAL_KINDS]> = const {
        std::cell::RefCell::new([RefusalSpin { epoch: 0, streak: 0 }; REFUSAL_KINDS])
    };
    static REFUSAL_SPIN_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn reset_refusal_spin() {
    if REFUSAL_SPIN_ACTIVE.replace(false) {
        REFUSAL_SPIN.with(|cell| {
            for spin in cell.borrow_mut().iter_mut() {
                spin.streak = 0;
            }
        });
    }
}

/// Counts one refusal of `kind` against this thread's streak at `epoch`.
fn note_refusal(kind: RefusalKind, epoch: u64) -> u32 {
    let idx = kind.spin_index();
    let streak = REFUSAL_SPIN.with(|cell| {
        let mut spins = cell.borrow_mut();
        let spin = &mut spins[idx];
        if spin.streak == 0 || spin.epoch != epoch {
            spin.epoch = epoch;
            spin.streak = 1;
        } else {
            spin.streak = spin.streak.saturating_add(1);
        }
        spin.streak
    });
    REFUSAL_SPIN_ACTIVE.set(true);
    streak
}

/// Graded backoff after repeated refusals: brief spin, then yield, then timed
/// `Condvar` wait woken immediately when matching memory or slots are freed.
/// Called after both pager locks are released.
fn backoff_refusal(kind: RefusalKind) {
    let epoch = kind.epoch();
    match refusal_backoff(note_refusal(kind, epoch)) {
        RefusalBackoff::Spin => {}
        RefusalBackoff::Yield => std::thread::yield_now(),
        RefusalBackoff::Sleep(duration) => kind.wait_timeout(epoch, duration),
    }
}

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`: every chunk of
/// the map gets its memory (the destination of each written in the map,
/// the map's base the first chunk's), or none does. True if they did.
///
/// # Safety
/// `map` is the title's resource map (`virtual_count` at +0,
/// `physical_count` at +1, the base at +8, the chunks from +16), alive and
/// the caller's for the call.
pub unsafe fn alloc_map(map: *mut u8) -> bool {
    // SAFETY: by the contract.
    match unsafe { alloc_map_locked(map, Locked::take()) } {
        Ok(()) => {
            reset_refusal_spin();
            true
        }
        Err(kind) => {
            backoff_refusal(kind);
            false
        }
    }
}

/// [`alloc_map`] with the title's lock taken.
unsafe fn alloc_map_locked(map: *mut u8, t: Locked) -> Result<(), RefusalKind> {
    // SAFETY: the map's header and chunks, by the contract.
    let (virtuals, physicals) = unsafe { (usize::from(map.read()), usize::from(map.add(1).read())) };
    let count = virtuals + physicals;
    // SAFETY: as above.
    let size = |i: usize| unsafe { chunk(map, i).add(2).read_unaligned() };
    // The title's estimate before any hand-out: blocks by their 64 KiB, the
    // slots of the small chunks (4 KiB each, summed in 32 bits) by the 64
    // KiB pages they would fill together.
    let (mut slots, mut blocks) = (0u32, 0u64);
    for i in 0..count {
        let s = size(i);
        if s.wrapping_add(4095) < 0x10000 {
            slots = slots.wrapping_add((s.wrapping_add(4095) & 0xF000) as u32);
        } else {
            blocks = blocks.wrapping_add(round64k(s));
        }
    }
    let total = blocks.wrapping_add(u64::from(slots.wrapping_add(0xFFFF) & 0xFFFF_0000));
    if t.used().wrapping_add(total) > t.budget() {
        t.starve();
        refuse(REFUSED_BUDGET, total);
        return Err(RefusalKind::Budget);
    }
    let mut g = state();
    let Some(st) = g.as_mut() else {
        breach(format_args!("a resource map's hand-out before the arena was opened; it is refused"));
        return Err(RefusalKind::Budget);
    };
    let mut done = 0;
    let mut refused_kind = RefusalKind::Budget;
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        let at = if s < BIG {
            st.slots(&t, slots_for(s), gpu)
        } else {
            st.block(round64k(s), if gpu { Kind::Gpu } else { Kind::Cpu })
        };
        let Some(at) = at else {
            refused_kind = RefusalKind::for_failed_chunk(s, gpu);
            break;
        };
        // SAFETY: as above.
        unsafe { chunk(map, i).add(1).write_unaligned(at as u64) };
        done += 1;
    }
    if done < count {
        // What was handed out goes back, the last first; the title's count
        // keeps only what its small pages did.
        for i in (0..done).rev() {
            let s = size(i);
            // SAFETY: as above.
            let at = unsafe { chunk(map, i).add(1).read_unaligned() } as usize;
            if s < BIG {
                let _ = st.unslot(&t, at, slots_for(s), "a refused map's hand-out back");
            } else {
                let kind = if i >= virtuals { Kind::Gpu } else { Kind::Cpu };
                let _ = st.unblock(at, round64k(s), kind, "a refused map's hand-out back");
            }
        }
        add(REFUSED_MAPS, 1);
        return Err(refused_kind);
    }
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        if s >= BIG {
            t.set_used(t.used().wrapping_add(round64k(s)));
            add(if gpu { BLOCKS_GPU } else { BLOCKS_CPU }, 1);
        } else {
            add(if gpu { SLOTS_GPU } else { SLOTS_CPU }, 1);
        }
    }
    t.peak();
    // SAFETY: as above; the title's map takes its first chunk's address as
    // its base (whatever +24 holds when the map is empty).
    unsafe { map.add(8).cast::<u64>().write_unaligned(map.add(24).cast::<u64>().read_unaligned()) };
    Ok(())
}

/// The slots of a small chunk of `size` bytes; a chunk of no bytes takes
/// one, so that its address is its own.
fn slots_for(size: u64) -> u32 {
    (size.wrapping_add(4095) >> 12).clamp(1, 16) as u32
}

/// In place of `xmem_pager_free_resource_map(cmds, map)`: the map's chunks
/// go back, but with a page count at +2 (`small_pages`) the last virtual
/// chunk keeps its first `small_pages` slots (as a small page), and the
/// title's loop then walks one chunk fewer from the first.
///
/// # Safety
/// As [`alloc_map`].
pub unsafe fn free_map(map: *mut u8) {
    // SAFETY: by the contract.
    let (freed_budget, freed_slots) = unsafe { free_map_locked(map, Locked::take()) };
    notify_freed(freed_budget, freed_slots);
}

/// [`free_map`] with the title's lock taken.
unsafe fn free_map_locked(map: *mut u8, t: Locked) -> (bool, FreedSlots) {
    // SAFETY: the map's header, by the contract.
    let (mut virtuals, physicals, kept) =
        unsafe { (usize::from(map.read()), usize::from(map.add(1).read()), map.add(2).cast::<u16>().read_unaligned()) };
    // SAFETY: the map's chunks.
    let field = |i: usize, f: usize| unsafe { chunk(map, i).add(f).read_unaligned() };
    let mut g = state();
    let Some(st) = g.as_mut() else {
        breach(format_args!("a resource map's release before the arena was opened; nothing is given back"));
        return (false, FreedSlots::default());
    };
    let mut freed_budget = false;
    let mut freed_slots = FreedSlots::default();
    // The first physical chunk, as the header says.
    let first_physical = virtuals;
    if kept != 0 && virtuals != 0 {
        let i = virtuals - 1;
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        let (b, s) = trim(st, &t, at, size, kept);
        freed_budget |= b;
        freed_slots.record(s);
        virtuals -= 1;
    } else if kept != 0 {
        breach(format_args!("a map with a page count and no virtual chunk; the count is not read"));
    }
    if kept != 0 && physicals != 0 {
        breach(format_args!(
            "a map with a page count and {physicals} physical chunks: the title's release walks its chunks from the \
             first to one before the last, as here"
        ));
    }
    for i in 0..virtuals + physicals {
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        let gpu = i >= first_physical;
        if size < BIG {
            let (b, s) = st.unslot(&t, at, slots_for(size), "a map's small chunk");
            freed_budget |= b;
            freed_slots.record(s);
            add(if gpu { FREED_SLOTS_GPU } else { FREED_SLOTS_CPU }, 1);
            continue;
        }
        let bytes = round64k(size);
        if st.unblock(at, bytes, if gpu { Kind::Gpu } else { Kind::Cpu }, "a map's chunk").is_none() {
            continue;
        }
        t.set_used(t.used().wrapping_sub(bytes));
        freed_budget = true;
        add(if gpu { FREED_GPU } else { FREED_CPU }, 1);
    }
    (freed_budget, freed_slots)
}

/// The trim of the chunk at `at`, `size` bytes, to its first `kept` slots
/// (the title's release of a map with a page count): the 64 KiB pages past
/// the kept slots' go back (and leave the title's count), and the kept
/// slots' last page becomes a small page whose slots past them go back.
fn trim(st: &mut State, t: &Locked, at: usize, size: u64, kept: u16) -> (bool, Option<(bool, u32)>) {
    add(TRIMS, 1);
    let keep = (u64::from(kept) << 12).wrapping_add(0xFFFF) & 0x1FFF_0000;
    let gone = (size.wrapping_add(4095) & !0xFFFF).wrapping_sub(keep);
    if size >= BIG {
        let Some(page) = st.page_of(at).filter(|&p| st.address(p) == at) else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return (false, None);
        };
        let Some(b) = st.blocks.get(&page).copied() else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return (false, None);
        };
        if b.order != 0 || gone != 0 {
            // The title's trim writer trims chunks of at most 64 KiB, which
            // are one page.
            breach(format_args!(
                "a trim of {at:#x}+{size:#x} to {kept} slots, a block of {} pages: not a shape the title makes; the \
                 chunk is kept whole",
                1u32 << b.order
            ));
            return (false, None);
        }
        if kept & 0xF != 0 {
            return st.unslot(t, at + (usize::from(kept) << 12), 16 - u32::from(kept & 0xF), "a trim");
        }
        return (false, None);
    }
    // A chunk of slots: the slots past the kept ones go back. Under 61441
    // bytes the title's own arithmetic would also give back a range of
    // pages that is not there (its 64 KiB rounding of the size is 0 and of
    // the kept slots is not).
    if gone != 0 {
        breach(format_args!(
            "a trim of the small chunk {at:#x}+{size:#x} to {kept} slots, which the title's release would mishandle; \
             its slots past those go back"
        ));
    }
    let n = slots_for(size);
    if u32::from(kept) < n {
        return st.unslot(t, at + (usize::from(kept) << 12), n - u32::from(kept), "a trim of a small chunk");
    }
    (false, None)
}

/// Something the allocator was asked that does not match what it holds:
/// said loudly (the first [`SAID`] of them), counted for the report.
fn breach(what: std::fmt::Arguments) {
    const SAID: u64 = 64;
    let n = BREACHES.fetch_add(1, Relaxed);
    if n < SAID {
        tracing::error!("streamed memory: {what} (an invariant of the allocator broken; {} so far)", n + 1);
    } else if n == SAID {
        tracing::error!("streamed memory: further broken invariants are counted in the report only");
    }
}

// Per-frame counts.
const BLOCKS_CPU: usize = 0;
const BLOCKS_GPU: usize = 1;
const SLOTS_CPU: usize = 2;
const SLOTS_GPU: usize = 3;
const FREED_CPU: usize = 5;
const FREED_GPU: usize = 6;
const FREED_SLOTS_CPU: usize = 7;
const FREED_SLOTS_GPU: usize = 8;
const SMALL_PAGES: usize = 10;
const SMALL_EMPTIED: usize = 11;
const MADE_SMALL: usize = 12;
const TRIMS: usize = 13;
const REFUSED_BUDGET: usize = 14;
const REFUSED_MAPS: usize = 15;
const REFUSED_ROOM: usize = 16;
const RESTED: usize = 21;
const COMMITS: usize = 22;
const DECOMMITS: usize = 23;
/// Nanoseconds in the system's commits and decommits.
const SYSTEM_NS: usize = 24;
/// Asks whether a storage read writes a block ([`State::written`]).
const IN_FLIGHT_ASKS: usize = 25;
/// The bytes asked for by the hand-outs refused for the budget and for room
/// (a refused map's estimate; a refused chunk's blocks or slots).
const REFUSED_BUDGET_BYTES: usize = 27;
const REFUSED_ROOM_BYTES: usize = 28;
const COUNTS: usize = 29;

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
static BREACHES: AtomicU64 = AtomicU64::new(0);
/// Bytes of the arena committed now.
static COMMITTED: AtomicU64 = AtomicU64::new(0);

fn add(i: usize, n: u64) {
    FRAME[i].fetch_add(n, Relaxed);
}

/// A hand-out of `bytes` refused for the reason `i` ([`REFUSED_BUDGET`] or
/// [`REFUSED_ROOM`]): counted, and its bytes summed.
fn refuse(i: usize, bytes: u64) {
    if i == REFUSED_BUDGET {
        BUDGET_REFUSALS.fetch_add(1, Relaxed);
    }
    add(i, 1);
    add(if i == REFUSED_BUDGET { REFUSED_BUDGET_BYTES } else { REFUSED_ROOM_BYTES }, bytes);
}

/// The shortest time between two INFO lines of refused hand-outs.
const REFUSALS_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Hand-outs refused for the title's budget and for room in the arena: how
/// many, and the bytes they asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Refused {
    budget: u64,
    budget_bytes: u64,
    room: u64,
    room_bytes: u64,
}

/// Hand-outs refused since the last INFO line about them, so a pool held at
/// its budget shows in the log of every build (the frame line below is DEBUG
/// only) without a line each frame.
struct Refusals {
    /// When the last line was said; `None` before the first.
    said: Option<std::time::Instant>,
    sum: Refused,
}

impl Refusals {
    const fn new() -> Self {
        Self {
            said: None,
            sum: Refused { budget: 0, budget_bytes: 0, room: 0, room_bytes: 0 },
        }
    }

    /// Adds the refusals of one report. Returns the refusals to say now and
    /// the time since the last line (`None` for the first), at most once a
    /// [`REFUSALS_EVERY`]; the sums start again from zero once said.
    fn note(
        &mut self,
        now: std::time::Instant,
        r: Refused,
    ) -> Option<(Refused, Option<std::time::Duration>)> {
        let sum = &mut self.sum;
        // Saturating: a garbage estimate must not panic a debug build.
        sum.budget = sum.budget.saturating_add(r.budget);
        sum.budget_bytes = sum.budget_bytes.saturating_add(r.budget_bytes);
        sum.room = sum.room.saturating_add(r.room);
        sum.room_bytes = sum.room_bytes.saturating_add(r.room_bytes);
        if sum.budget == 0 && sum.room == 0 {
            return None;
        }
        let since = self.said.map(|s| now.saturating_duration_since(s));
        if since.is_some_and(|d| d < REFUSALS_EVERY) {
            return None;
        }
        self.said = Some(now);
        Some((std::mem::take(&mut self.sum), since))
    }

    /// Whether refusals are summed but not said yet.
    fn held(&self) -> bool {
        self.sum != Refused::default()
    }
}

/// Whether a report must take [`REFUSALS`]' lock: it has refusals (or their
/// bytes) to add, or some are held for a later line.
fn must_note(r: Refused, held: bool) -> bool {
    held || r != Refused::default()
}

/// The INFO line of the refusals `r` said `since` the last (`None`: since
/// the start), with the title's pool's use and budget in bytes and where
/// the budget came from ([`budget_from`]).
fn refusals_line(
    r: Refused,
    since: Option<std::time::Duration>,
    used: u64,
    budget: u64,
    from: &str,
) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let since = since.map_or_else(
        || "since the start".to_owned(),
        |d| format!("in the last {} s", d.as_secs()),
    );
    let refusals = if r.budget == 1 { "refusal" } else { "refusals" };
    format!(
        "streamed memory: {} {refusals} of {:.1} MB in all for the title's budget and {} of {:.1} MB \
         for room in the arena {since} (in use {:.1} MB of a {:.1} MB budget, {from}); while \
         refused, the title may show lower-detail or missing streamed models and textures",
        r.budget,
        mb(r.budget_bytes),
        r.room,
        mb(r.room_bytes),
        mb(used),
        mb(budget),
    )
}

static REFUSALS: Mutex<Refusals> = Mutex::new(Refusals::new());
/// [`Refusals::held`] as of the last report, so a report with nothing
/// refused and nothing held skips the lock.
static REFUSALS_HELD: AtomicBool = AtomicBool::new(false);

/// The title's streamed pool's use and budget, in bytes.
fn title_use() -> (u64, u64) {
    let t = title();
    // SAFETY: the title's counters, eight bytes each in its image; read
    // without its lock, for the log.
    unsafe {
        (
            (t.used as *const u64).read_volatile(),
            (t.budget as *const u64).read_volatile(),
        )
    }
}

/// The allocator's frame line, in every build, beside the line of changes
/// of title memory's mapping (`crate::host`).
pub(crate) fn line(frames: f64) {
    if ARENA[1].load(Relaxed) == 0 {
        return;
    }
    let n: [u64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed));
    let c: [f64; COUNTS] = n.map(|n| n as f64 / frames);
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let refused = Refused {
        budget: n[REFUSED_BUDGET],
        budget_bytes: n[REFUSED_BUDGET_BYTES],
        room: n[REFUSED_ROOM],
        room_bytes: n[REFUSED_ROOM_BYTES],
    };
    let said = if must_note(refused, REFUSALS_HELD.load(Relaxed)) {
        let mut r = REFUSALS.lock().unwrap_or_else(|e| e.into_inner());
        let said = r.note(std::time::Instant::now(), refused);
        REFUSALS_HELD.store(r.held(), Relaxed);
        said
    } else {
        None
    };
    if let Some((r, since)) = said {
        let (used, budget) = title_use();
        let from = budget_from(BUDGET_FROM.load(Relaxed));
        tracing::info!("{}", refusals_line(r, since, used, budget, from));
    }
    // Not waited for: the thread that gives steps back holds the lock while it waits for the GPU.
    let Ok(g) = STATE.try_lock() else { return };
    let (counted, resting, now) = g.as_ref().map_or((0, 0, [[0usize; 4]; 2]), |s| {
        // By half: pieces, their MiB, the MiB of empty ones, the MiB not in the GPU's memory.
        let mut now = [[0usize; 4]; 2];
        for (&first, p) in &s.pieces {
            let gpu = first * s.grain >= s.half;
            let (at, len) = s.piece_range(first, p.steps);
            let half = &mut now[usize::from(gpu)];
            half[0] += 1;
            half[1] += len >> 20;
            half[2] += if p.live == 0 { len >> 20 } else { 0 };
            half[3] += if waits(at, gpu) { len >> 20 } else { 0 };
        }
        (s.counted, s.resting.len(), now)
    });
    static LINES: AtomicU32 = AtomicU32::new(0);
    let held = (count::on() && LINES.fetch_add(1, Relaxed) % 6 == 5).then(|| g.as_ref().map(count::take)).flatten();
    drop(g);
    if let Some(mut held) = held {
        crate::metal::texture::levels_in_memory(|from, to, copied| held.level(from, to, copied));
        count::say(&held);
    }
    let (used, budget) = title_use();
    tracing::info!(
        "streamed memory per frame (the layer's allocator, SILICA_PAGER_ARENA): handed out {:.1} CPU blocks, {:.1} GPU \
         blocks, {:.1} CPU slot runs, {:.1} GPU slot runs ({:.1} new small pages); given back {:.1} CPU blocks, {:.1} GPU \
         blocks, {:.1} CPU slot runs, {:.1} GPU slot runs ({:.1} small pages emptied, {:.2} trims, {:.2} blocks made \
         small pages); refused {:.2} for the budget, {:.2} maps undone, {:.2} for room in the arena; blocks given back \
         under a read {:.2} (resting now {}, {:.1} asks whether a read writes a block); now in use {:.1} MB by its \
         count, {:.1} MB by the title's (g_mem_stream_pool_used, budget {:.1} MB); committed \
         now in steps of {} MiB: the CPU's half {} MiB in {} pieces ({} MiB empty, {} not in the GPU's memory), the GPU's \
         half {} MiB in {} pieces ({} MiB empty, {} not in the GPU's memory), {:.0} MB in all; \
         since the last line {} steps committed and {} given back, {:.1} ms in the system's and the bridge's calls; \
         broken invariants since the start {}",
        c[BLOCKS_CPU],
        c[BLOCKS_GPU],
        c[SLOTS_CPU],
        c[SLOTS_GPU],
        c[SMALL_PAGES],
        c[FREED_CPU],
        c[FREED_GPU],
        c[FREED_SLOTS_CPU],
        c[FREED_SLOTS_GPU],
        c[SMALL_EMPTIED],
        c[TRIMS],
        c[MADE_SMALL],
        c[REFUSED_BUDGET],
        c[REFUSED_MAPS],
        c[REFUSED_ROOM],
        c[RESTED],
        resting,
        c[IN_FLIGHT_ASKS],
        mb(counted),
        mb(used),
        mb(budget),
        step_pages() as usize * PAGE >> 20,
        now[0][1],
        now[0][0],
        now[0][2],
        now[0][3],
        now[1][1],
        now[1][0],
        now[1][2],
        now[1][3],
        mb(COMMITTED.load(Relaxed)),
        n[COMMITS],
        n[DECOMMITS],
        n[SYSTEM_NS] as f64 / 1e6,
        BREACHES.load(Relaxed),
    );
}

/// mac: by the step a piece begins at, the hand-outs standing now that begin in the piece before it and lie across that
/// edge. None do as long as empty pieces can go back at once ([`State::commit`]).
static CROSSING: [AtomicU32; EDGES] = [const { AtomicU32::new(0) }; EDGES];
/// mac: by step, the piece that holds it: its first step and its steps; 0 for none ([`within_step`], with no lock).
static PIECE_AT: [AtomicU64; EDGES] = [const { AtomicU64::new(0) }; EDGES];
/// The steps there are entries for: an arena of 64 GiB in steps of 2 MiB.
const EDGES: usize = 1 << 15;

/// Notes in [`PIECE_AT`] that the piece of `steps` steps from `first` is there, or is gone.
fn note_piece(first: u32, steps: u32, there: bool) {
    let piece = if there { u64::from(first) << 32 | u64::from(steps) } else { 0 };
    for at in PIECE_AT.iter().skip(first as usize).take(steps as usize) {
        at.store(piece, Relaxed);
    }
}

/// mac: the window `[lo, hi)` the Metal backend would look for wraps in
/// around the address `at` of a view whose length it does not know
/// (`crate::metal::memory::translate_root_view`), cut to the piece `at` lies
/// in: for an address in the arena, at each of the piece's two edges that no
/// hand-out lies across. Otherwise as it came. The pieces are buffers of their own, wrapped
/// side by side, and a window that ran over two had a third buffer made
/// over both (steps of 32 MiB then): 64 MiB each, made and released as the wraps changed, which
/// the GPU's driver answered by unwiring and wiring gigabytes (the picture
/// went black or white, and command buffers faulted).
pub(crate) fn within_step(at: usize, lo: usize, hi: usize) -> (usize, usize) {
    let (mut base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    // An address in the GPU window is cut the same way, there.
    let b = WINDOW_B.load(Relaxed);
    if b != 0 && at >= b && at - b < size {
        base = b;
    }
    if size == 0 || at < base || at - base >= size {
        return (lo, hi);
    }
    let step = step_pages() as usize * PAGE;
    let i = (at - base) / step;
    let Some(piece) = PIECE_AT.get(i).map(|p| p.load(Relaxed)) else { return (lo, hi) };
    let (first, end) = if piece == 0 { (i, i + 1) } else { ((piece >> 32) as usize, (piece >> 32) as usize + piece as u32 as usize) };
    let clean = |edge: usize| CROSSING.get(edge).is_none_or(|c| c.load(Relaxed) == 0);
    (
        if clean(first) { lo.max(base + first * step) } else { lo },
        if clean(end) { hi.min(base + end * step) } else { hi },
    )
}

/// mac (diagnostics): the Metal backend makes a buffer over the run of
/// wraps `[first, first + run)` for a range of `len` bytes at `at` that one
/// wrap does not hold. In the arena that is a range across a step's edge:
/// the first 48 are said, with what the allocator handed out there.
pub(crate) fn span_made(at: usize, len: usize, first: usize, run: usize) {
    static SAID: AtomicUsize = AtomicUsize::new(0);
    // Outside the arena only the large ones.
    let least = if in_arena(at, 1) { 2 * step_pages() as usize * PAGE } else { 32 << 20 };
    if ARENA[1].load(Relaxed) == 0 || run < least || SAID.fetch_add(1, Relaxed) >= 48 {
        return;
    }
    if !in_arena(at, 1) {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            len = format_args!("{len:#x}"),
            run = format_args!("{first:#x}+{run:#x}"),
            "streamed memory: a buffer of 32 MiB or more made over a run of wraps outside the arena"
        );
        return;
    }
    // Not waited for: the caller holds the wraps' lock, which a hand-out
    // takes with the allocator's held.
    let Ok(g) = STATE.try_lock() else { return };
    let (held, gpu_half) = g.as_ref().map_or_else(|| (String::new(), false), |s| {
        let Some(page) = s.page_of(at) else { return ("no page".into(), false) };
        let held = if let Some(small) = s.small.get(&page) {
            format!("a small page (GPU {}, slots {:#06x})", small.gpu, small.used)
        } else {
            match s.blocks.range(..=page).next_back() {
                Some((&p, b)) if page - p < 1 << b.order => format!(
                    "a block of {:?} at {:#x}, {} pages of which {} are its chunk's",
                    b.kind,
                    s.address(p),
                    1u32 << b.order,
                    b.committed
                ),
                _ => "nothing handed out (free, or resting)".into(),
            }
        };
        (held, page >= s.half)
    });
    drop(g);
    tracing::warn!(
        at = format_args!("{at:#x}"),
        len = format_args!("{len:#x}"),
        run = format_args!("{first:#x}+{run:#x}"),
        gpu_half,
        "streamed memory: a range that runs over a step's edge of the arena got a buffer of its own over the pieces it lies in; \
         at its start lies {held}"
    );
}

/// mac: pieces standing idle now ([`State::decommit`]): with none [`reaper`]
/// takes no lock.
static IDLE_PIECES: AtomicUsize = AtomicUsize::new(0);

/// mac: the thread that gives steps back: twice a second, the steps that
/// have stood empty for [`IDLE`] go back to the system. A thread of its own,
/// under no lock of the title's: the unwrap waits for the GPU's work that
/// names the step, and on the presenting thread that wait never ended (the
/// work it waited for is submitted by that thread). The allocator's lock is
/// held meanwhile, so a hand-out waits for it; the frame line does not
/// ([`line`]).
fn reaper() {
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if IDLE_PIECES.load(Relaxed) == 0 {
            continue;
        }
        let Some(before) = std::time::Instant::now().checked_sub(IDLE) else { continue };
        // A few at a time: a hand-out that comes to lie in one of them meanwhile is refused.
        loop {
            let started = std::time::Instant::now();
            let batch = state().as_mut().map(|s| s.collect_reap(before, 8));
            let Some((due, decommitter)) = batch.filter(|(due, _)| !due.is_empty()) else { break };
            let results: Vec<(u32, bool)> = due.into_iter().map(|(first, at, len)| (first, decommitter(at, len))).collect();
            let gone = state().as_mut().map_or(0, |s| s.finish_reap(&results));
            add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
            if gone == 0 {
                break;
            }
        }
    }
}

/// mac: whether the arena is a reservation the runtime committed whole for
/// Metal buffers' pages to be shown in (`silica_hle` xmem's direct
/// reservation, as the title's own windows are; [`open`]).
static DIRECT: AtomicBool = AtomicBool::new(false);
/// mac: the title's GPU window where it is a reservation of its own
/// ([`open`]); 0 where the arena is both windows.
static WINDOW_B: AtomicUsize = AtomicUsize::new(0);

/// mac: where the step at `at` is shown in the GPU window, if that is a
/// reservation of its own.
fn in_window_b(at: usize) -> Option<usize> {
    let b = WINDOW_B.load(Relaxed);
    (b != 0).then(|| b + (at - ARENA[0].load(Relaxed)))
}

/// mac: the Metal buffers whose pages the committed steps of the GPU's half
/// show, by the step's address.
static HEAPS: Mutex<BTreeMap<usize, crate::alias::MetalPhysicalHeap>> = Mutex::new(BTreeMap::new());

/// mac: whether the empty piece at `at` can go back with no wait for the GPU: one of Metal's own buffers, which live until
/// the GPU's work is past them, or one of the title's pages that no GPU work was ever handed.
fn replaceable(at: usize, gpu: bool) -> bool {
    (gpu && DIRECT.load(Relaxed)) || crate::metal::memory::step_waits(at)
}

/// Whether `SILICA_ARENA_COUNT=1` counts what the arena holds.
pub(crate) fn counts() -> bool {
    count::on()
}

/// A lookup of `len` bytes at `va` for GPU work, by `who`: counted if it lies in the arena (`SILICA_ARENA_COUNT=1`).
#[inline]
pub(crate) fn looked_up(va: u64, len: u64, who: &'static std::panic::Location<'static>) {
    if count::on() {
        count::looked_up(va as usize, len as usize, who);
    }
}

/// A heap slot gets a buffer view of `len` bytes at `va`; `again`: the slot's wrap went before (`SILICA_ARENA_COUNT=1`).
#[inline]
pub(crate) fn viewed(va: u64, len: u64, again: bool) {
    if count::on() {
        count::viewed(va as usize, len as usize, again);
    }
}

/// mac (diagnostics): why the piece `[at, at + len)` of the GPU's half is in the GPU's memory.
fn why_resident(at: usize, len: usize) -> count::Why {
    let views = [Some(at), in_window_b(at)];
    let any = |f: fn(usize, usize) -> bool| views.into_iter().flatten().any(|at| f(at, len));
    if waits(at, true) {
        count::Why::Not
    } else if any(crate::metal::memory::touched_in) {
        count::Why::LookedUp
    } else if any(crate::metal::pages::asked) {
        count::Why::Asked
    } else {
        count::Why::NamedBefore
    }
}

/// mac (diagnostics): whether the piece at `at` is not in the GPU's memory: nothing has handed it to GPU work yet.
fn waits(at: usize, gpu: bool) -> bool {
    if gpu && let Some(heap) = HEAPS.lock().unwrap_or_else(|e| e.into_inner()).get(&at) {
        return crate::metal::memory::section_waits(heap.slice(0).0);
    }
    crate::metal::memory::step_waits(at)
}

/// mac: makes the piece `[at, at + len)` of the arena memory the title and
/// the GPU can use; false if the host refused (said).
///
/// One of the GPU's half (`gpu`), in a direct reservation: a Metal buffer of
/// the piece's size is made, resident from the first GPU work that is handed
/// it ([`lazy`]) for its life, and its pages are shown
/// in the step, as the pool's pages were shown in the title's windows; the
/// GPU reads the buffer, not a wrap of the title's pages. (As first built
/// every step was the title's own committed pages under a wrap. With 1.5
/// GiB of such wraps for the GPU's half, macOS took them out of memory for
/// seconds at a time in every run, 3.3 GiB at once, and the picture was
/// black meanwhile.)
///
/// One of the CPU's half: its pages committed (they are, in a direct
/// reservation) and wrapped, not resident until something hands it to GPU
/// work, which most never are.
fn commit_step(at: usize, len: usize, gpu: bool) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};
    let started = std::time::Instant::now();
    let direct = DIRECT.load(Relaxed);
    if gpu && direct {
        use crate::alias::MetalPhysicalHeap;
        let Some(heap) = (if lazy() { MetalPhysicalHeap::new_lazy(len) } else { MetalPhysicalHeap::new_own(len) }) else {
            tracing::error!(len, "streamed memory: no Metal buffer for a step of the arena; the hand-out is refused");
            return false;
        };
        // SAFETY: the step lies in the arena's reservation, which is ours and committed, and nothing is handed
        // out in it; the buffer lives in `HEAPS` while its pages are shown.
        if !unsafe { heap.alias_view(at, 0, len) } {
            tracing::error!(
                at = format_args!("{at:#x}"),
                "streamed memory: a Metal buffer's pages could not be shown in a step of the arena; the hand-out is \
                 refused"
            );
            return false;
        }
        crate::watch::title_memory_remapped(at, len);
        let (handle, offset, gpu_at) = heap.slice(0);
        crate::metal::memory::wrap_slice(at, len, handle, offset, gpu_at);
        // The same pages in the GPU window, and the write watch told that each is shown twice.
        if let Some(b) = in_window_b(at) {
            // SAFETY: as above, in the second reservation.
            if !unsafe { heap.alias_view(b, 0, len) } {
                tracing::error!(
                    at = format_args!("{b:#x}"),
                    "streamed memory: a Metal buffer's pages could not be shown in the GPU window; the hand-out is refused"
                );
                let _ = crate::metal::memory::unwrap_deferred(at, len);
                // SAFETY: the step shown just above, ours.
                unsafe { crate::alias::metal_detach_view(at, len) };
                return false;
            }
            crate::watch::title_memory_remapped(b, len);
            crate::metal::memory::wrap_slice(b, len, handle, offset, gpu_at);
            let twice: Vec<(usize, Vec<usize>)> = (0..len / PAGE).map(|i| (b + i * PAGE, vec![at + i * PAGE])).collect();
            crate::watch::title_memory_aliased_many(&twice);
        }
        if counts() {
            count::fresh(at, len);
            crate::metal::pages::fresh(at, len);
            in_window_b(at).into_iter().for_each(|b| crate::metal::pages::fresh(b, len));
        }
        HEAPS.lock().unwrap_or_else(|e| e.into_inner()).insert(at, heap);
        add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
        return true;
    }
    if !direct {
        // SAFETY: inside the arena's reservation, which is ours.
        let done = unsafe { VirtualAlloc(at as *const _, len, MEM_COMMIT, PAGE_READWRITE) };
        if done.is_null() {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "streamed memory: the host refused to commit a step of the arena; the hand-out is refused"
            );
            return false;
        }
    }
    crate::metal::memory::wrap_step(at, len, !gpu);
    add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
    true
}

/// mac: the step `[at, at + len)`, in which nothing is handed out and no
/// storage read writes, goes back to the system. One that shows a Metal
/// buffer's pages: no new GPU work finds it from now, fresh pages take its
/// place in the reservation, and the buffer is released once the GPU's work
/// is past it. One of the title's own pages: its wrap goes (after the GPU's
/// work that names it), then its pages. False if the host refused (said):
/// it stays as it is.
fn decommit_step(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
    let heap = HEAPS.lock().unwrap_or_else(|e| e.into_inner()).remove(&at);
    if heap.is_some() {
        let _ = crate::metal::memory::unwrap_deferred(at, len);
        if let Some(b) = in_window_b(at) {
            let _ = crate::metal::memory::unwrap_deferred(b, len);
            crate::watch::title_memory_remapped(b, len);
            // SAFETY: the step's place in the second reservation, ours.
            unsafe { crate::alias::metal_detach_view(b, len) };
        }
    } else {
        crate::metal_memory_unmapping(at, len);
    }
    crate::watch::title_memory_remapped(at, len);
    let done = if DIRECT.load(Relaxed) {
        // SAFETY: a step of the arena's committed reservation that nothing is handed out in.
        unsafe { crate::alias::metal_detach_view(at, len) }
    } else {
        // SAFETY: as above, of the arena's reservation.
        unsafe { VirtualFree(at as *mut _, len, MEM_DECOMMIT) != 0 }
    };
    drop(heap);
    if !done {
        tracing::error!(
            at = format_args!("{at:#x}"),
            len = format_args!("{len:#x}"),
            "streamed memory: the host refused to give a step of the arena back; it stays committed"
        );
    }
    done
}

#[cfg(test)]
mod elastic_tests {
    use super::{Elastic, elastic_step};

    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;

    fn at(current: u64, pool_used: u64, used: u64, starved: bool) -> Option<u64> {
        elastic_step(Elastic { current, base: 4 * GIB, pool_used, used, target: 12 * GIB, starved })
    }

    #[test]
    fn over_the_target_it_shrinks_but_keeps_room_over_the_titles_use() {
        assert_eq!(at(4 * GIB, GIB, 13 * GIB, false), Some(4 * GIB - 64 * MIB));
        // The title holds 3.5 GiB: the budget stops 128 MiB above it, not at the half.
        assert_eq!(at(4 * GIB, 3 * GIB + 512 * MIB, 13 * GIB, false), Some(3 * GIB + 640 * MIB));
        assert_eq!(at(3 * GIB + 640 * MIB, 3 * GIB + 512 * MIB, 13 * GIB, false), None);
        // Down to half the baseline at most.
        assert_eq!(at(2 * GIB, 0, 13 * GIB, false), None);
    }

    #[test]
    fn a_budget_at_the_titles_use_goes_back_up_to_the_cushion_at_once() {
        // Over the target as well: a full heap is worse than the governor's trims.
        assert_eq!(at(3 * GIB, 3 * GIB, 13 * GIB, false), Some(3 * GIB + 128 * MIB));
        assert_eq!(at(2 * GIB, 3 * GIB, 12 * GIB - 50 * MIB, true), Some(3 * GIB + 128 * MIB));
        // Never past the baseline.
        assert_eq!(at(4 * GIB, 4 * GIB, 13 * GIB, false), None);
    }

    #[test]
    fn a_starved_title_gets_room_back_without_the_headroom() {
        // 50 MiB under the target: no growth for a title that is not short.
        assert_eq!(at(2 * GIB, GIB, 12 * GIB - 50 * MIB, false), None);
        assert_eq!(at(3 * GIB + 128 * MIB, 3 * GIB, 12 * GIB - 50 * MIB, true), Some(3 * GIB + 160 * MIB));
        // Never past the baseline; with room to spare it grows as before.
        assert_eq!(at(4 * GIB, 4 * GIB, 11 * GIB, true), None);
        assert_eq!(at(2 * GIB, GIB, 11 * GIB, false), Some(2 * GIB + 32 * MIB));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The allocator's state is the process's: the tests that use it take turns.
    static TURN: Mutex<()> = Mutex::new(());
    static STEPS_COMMITTED: AtomicUsize = AtomicUsize::new(0);
    static STEPS_GONE: AtomicUsize = AtomicUsize::new(0);

    /// What the tests' committer made and the decommitter has not taken back: address and length.
    static THERE: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());
    const MIB: usize = 1 << 20;

    fn counted_commit(at: usize, len: usize, _: bool) -> bool {
        STEPS_COMMITTED.fetch_add(1, Relaxed);
        let mut there = THERE.lock().unwrap_or_else(|e| e.into_inner());
        assert!(there.range(..at + len).next_back().is_none_or(|(&a, &l)| a + l <= at), "{at:#x}+{len:#x} is there already");
        there.insert(at, len);
        true
    }

    fn counted_decommit(at: usize, len: usize) -> bool {
        STEPS_GONE.fetch_add(1, Relaxed);
        assert_eq!(THERE.lock().unwrap_or_else(|e| e.into_inner()).remove(&at), Some(len), "only what is there goes back");
        true
    }

    fn there(from: usize) -> Vec<(usize, usize)> {
        let there = THERE.lock().unwrap_or_else(|e| e.into_inner());
        there.range(from..).map(|(&at, &len)| ((at - from) / MIB, len / MIB)).collect()
    }

    /// An arena of 1 GiB at an address nothing is read at, its steps counted
    /// instead of committed, and a title whose counters are ours, with a
    /// budget of `budget` bytes and no lock.
    fn arena(budget: u64) -> (&'static Title, usize) {
        const BASE: usize = 0x70_0000_0000;
        let counters: &'static mut [u64; 3] = Box::leak(Box::new([0, budget, 0]));
        let starved: &'static mut u8 = Box::leak(Box::new(0));
        let at = counters.as_mut_ptr() as usize;
        let title: &'static Title = Box::leak(Box::new(Title {
            lock: 0,
            lock_fn: 0,
            unlock_fn: 0,
            used: at,
            budget: at + 8,
            starved: starved as *mut u8 as usize,
            peak: at + 16,
            categories: 0,
        }));
        let mut st = State::new(BASE, (1 << 30) / PAGE as u32);
        (st.committer, st.decommitter, st.replaceable) = (counted_commit, counted_decommit, |_, _| true);
        ARENA[0].store(BASE, Relaxed);
        ARENA[1].store(1 << 30, Relaxed);
        *state() = Some(st);
        IDLE_PIECES.store(0, Relaxed);
        CROSSING.iter().for_each(|c| c.store(0, Relaxed));
        PIECE_AT.iter().for_each(|c| c.store(0, Relaxed));
        THERE.lock().unwrap_or_else(|e| e.into_inner()).clear();
        STEPS_COMMITTED.store(0, Relaxed);
        STEPS_GONE.store(0, Relaxed);
        (title, BASE)
    }

    /// A resource map of the title's shape: the chunks' sizes, the virtual
    /// ones first.
    fn map(virtuals: &[u64], physicals: &[u64]) -> Vec<u8> {
        let mut m = vec![0u8; 16 + 24 * (virtuals.len() + physicals.len())];
        m[0] = virtuals.len() as u8;
        m[1] = physicals.len() as u8;
        for (i, size) in virtuals.iter().chain(physicals).enumerate() {
            m[16 + 24 * i + 16..16 + 24 * i + 24].copy_from_slice(&size.to_le_bytes());
        }
        m
    }

    fn destination(m: &[u8], i: usize) -> usize {
        u64::from_le_bytes(m[16 + 24 * i + 8..16 + 24 * i + 16].try_into().unwrap()) as usize
    }

    fn used(t: &Title) -> u64 {
        // SAFETY: the test's own counter.
        unsafe { (t.used as *const u64).read() }
    }

    /// mac: the CPU's chunks come from the lower half and the GPU's from the
    /// upper, a step is committed when its first page is handed out, and the
    /// title's count is kept as its pager keeps it.
    #[test]
    fn chunks_come_from_their_halves_and_commit_their_steps() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (title, base) = arena(64 << 20);
        let half = base + (512 << 20);
        // A virtual block of 100 KiB and a small one; a physical block of 40 MiB and a small one.
        let mut m = map(&[100 << 10, 5000], &[40 << 20, 9000]);
        // SAFETY: a map of the title's shape, ours.
        assert!(unsafe { alloc_map_locked(m.as_mut_ptr(), Locked::of(title)) }.is_ok());
        let at: Vec<usize> = (0..4).map(|i| destination(&m, i)).collect();
        assert!(at[0] >= base && at[0] < half && at[1] >= base && at[1] < half, "the CPU's chunks in the lower half");
        assert!(at[2] >= half && at[3] >= half, "the GPU's chunks in the upper half");
        assert_eq!(at[2], half, "the lowest free block that fits");
        // The 40 MiB block is one piece: a window in it is cut at the piece's two ends, wherever in it the address lies.
        assert_eq!(within_step(half + 100, half - 8 * MIB, half + 48 * MIB), (half, half + 40 * MIB));
        assert_eq!(within_step(half + 33 * MIB, half - 8 * MIB, half + 48 * MIB), (half, half + 40 * MIB));
        assert_eq!(destination(&m, 0), u64::from_le_bytes(m[8..16].try_into().unwrap()) as usize, "the map's base");
        // Blocks by their 64 KiB, a small page each for the two classes.
        assert_eq!(used(title), (128 << 10) + (40 << 20) + 2 * (64 << 10));
        // One piece for the CPU's two; for the GPU's the block's 40 of its 64 MiB, and the small page's step after the block.
        assert_eq!(there(base), [(0, 2), (512, 40), (512 + 64, 2)]);
        // Given back: the count goes to nothing and every step stands idle.
        // SAFETY: as above.
        unsafe { free_map_locked(m.as_mut_ptr(), Locked::of(title)) };
        assert_eq!(used(title), 0);
        assert_eq!(IDLE_PIECES.load(Relaxed), 3);
        let now = std::time::Instant::now();
        let st_reaped = |before| state().as_mut().unwrap().reap(before);
        assert_eq!(st_reaped(now - Duration::from_secs(3600)), 0, "not before they have stood idle");
        assert_eq!(st_reaped(now + Duration::from_secs(1)), 3);
        assert_eq!((there(base), IDLE_PIECES.load(Relaxed)), (vec![], 0));
        assert_eq!(BREACHES.load(Relaxed), 0);
        *state() = None;
        ARENA[1].store(0, Relaxed);
    }

    /// An empty piece of another size makes way for the hand-out's own at once; where it cannot, it keeps its buffer, the
    /// rest gets one, and no window is cut at the edge the hand-out lies across.
    #[test]
    fn an_empty_piece_of_another_size_makes_way() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (title, base) = arena(64 << 20);
        let half = base + (512 << 20);
        // SAFETY: maps of the title's shape, ours.
        let take = |bytes: usize| {
            let mut m = map(&[], &[bytes as u64]);
            assert!(unsafe { alloc_map_locked(m.as_mut_ptr(), Locked::of(title)) }.is_ok());
            assert_eq!(destination(&m, 0), half);
            m
        };
        let give = |mut m: Vec<u8>| unsafe { free_map_locked(m.as_mut_ptr(), Locked::of(title)) };
        let m = take(8 * MIB);
        assert_eq!(there(half), [(0, 8)]);
        give(m);
        let m = take(3 * MIB);
        assert_eq!((there(half), IDLE_PIECES.load(Relaxed)), (vec![(0, 4)], 0), "8 MiB went, 3 lie in 4");
        give(m);
        let m = take(4 * MIB);
        assert_eq!((there(half), STEPS_COMMITTED.load(Relaxed)), (vec![(0, 4)], 2), "of the same steps: it stays");
        give(m);
        state().as_mut().unwrap().replaceable = |_, _| false;
        let m = take(16 * MIB);
        assert_eq!(there(half), [(0, 4), (4, 12)]);
        assert_eq!(within_step(half + MIB, half - MIB, half + 32 * MIB), (half, half + 32 * MIB));
        assert_eq!(within_step(half + 5 * MIB, half - MIB, half + 32 * MIB), (half - MIB, half + 16 * MIB));
        give(m);
        assert_eq!(IDLE_PIECES.load(Relaxed), 2);
        assert_eq!(within_step(half + MIB, half - MIB, half + 32 * MIB), (half, half + 4 * MIB), "nothing lies across now");
        // One that goes back right now is not handed out of.
        let (due, _) = state().as_mut().unwrap().collect_reap(Instant::now() + Duration::from_secs(1), 1);
        assert_eq!(due, [(256, half, 4 * MIB)]);
        let mut m = map(&[], &[MIB as u64]);
        // SAFETY: as above.
        assert!(unsafe { alloc_map_locked(m.as_mut_ptr(), Locked::of(title)) }.is_err());
        assert_eq!(state().as_mut().unwrap().finish_reap(&[(256, counted_decommit(half, 4 * MIB))]), 1);
        give(take(MIB));
        assert_eq!(BREACHES.load(Relaxed), 0);
        *state() = None;
        ARENA[1].store(0, Relaxed);
    }

    /// Thousands of hand-outs of all sizes in a random order: every one lies in one piece, pieces never overlap, a window
    /// around it holds it whole, and what is empty goes back to the last step.
    #[test]
    fn every_hand_out_lies_in_one_piece() {
        hand_outs_at_random(false);
    }

    /// The same with the blocks' tails handed out.
    #[test]
    fn every_hand_out_lies_in_one_piece_with_tails() {
        hand_outs_at_random(true);
    }

    fn hand_outs_at_random(tails: bool) {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (title, base) = arena(400 << 20);
        state().as_mut().unwrap().tails = tails;
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut held: Vec<(Vec<u8>, [usize; 2])> = Vec::new();
        for turn in 0..6000 {
            if held.len() > 40 && random(5) < 3 || held.len() > 200 {
                let (mut m, _) = held.swap_remove(random(held.len() as u64) as usize);
                // SAFETY: maps of the title's shape, ours.
                unsafe { free_map_locked(m.as_mut_ptr(), Locked::of(title)) };
            } else {
                // From 1 KiB to 20 MiB, the small ones far more often.
                let mut size = || {
                    let more = 4 << 20 >> random(12);
                    (1024 << random(15)) + random(more)
                };
                let sizes = [size(), size()];
                let mut m = map(&sizes[..1], &sizes[1..]);
                // SAFETY: as above.
                if unsafe { alloc_map_locked(m.as_mut_ptr(), Locked::of(title)) }.is_ok() {
                    held.push((m, sizes.map(|s| s as usize)));
                }
            }
            if turn % 7 == 0 {
                state().as_mut().unwrap().reap(Instant::now() + Duration::from_secs(1));
            }
            if turn % 50 == 0 {
                let there = THERE.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let mut all: Vec<(usize, usize)> =
                    held.iter().flat_map(|(m, sizes)| [(destination(m, 0), sizes[0]), (destination(m, 1), sizes[1])]).collect();
                all.sort_unstable();
                assert!(all.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0), "no two hand-outs overlap");
                for (m, sizes) in &held {
                    for (i, &len) in sizes.iter().enumerate() {
                        let at = destination(m, i);
                        let (&piece, &size) = there.range(..=at).next_back().expect("committed");
                        assert!(at + len <= piece + size, "{at:#x}+{len:#x} in {piece:#x}+{size:#x}");
                        for inside in [at, at + len / 2, at + len - 1] {
                            assert_eq!(within_step(inside, 0, usize::MAX), (piece, piece + size));
                        }
                    }
                }
                let committed: usize = there.values().sum();
                let st = state();
                assert_eq!(st.as_ref().unwrap().pieces.values().map(|p| p.steps as usize * 2 * MIB).sum::<usize>(), committed);
            }
        }
        assert!(held.len() > 20 && CROSSING.iter().all(|c| c.load(Relaxed) == 0));
        for (mut m, _) in held {
            // SAFETY: as above.
            unsafe { free_map_locked(m.as_mut_ptr(), Locked::of(title)) };
        }
        state().as_mut().unwrap().reap(Instant::now() + Duration::from_secs(1));
        assert_eq!((there(base), used(title), IDLE_PIECES.load(Relaxed)), (vec![], 0, 0));
        let whole = |pages| Buddy::new(pages).free;
        assert!(state().as_ref().unwrap().buddy.iter().all(|b| b.free == whole(8192)), "all of it is free in the largest blocks");
        assert!(state().as_ref().unwrap().shared.iter().all(|s| s.used.is_empty()));
        assert!(PIECE_AT.iter().all(|p| p.load(Relaxed) == 0));
        assert_eq!(BREACHES.load(Relaxed), 0);
        *state() = None;
        ARENA[1].store(0, Relaxed);
    }

    /// With tails a chunk of 1.1 MiB leaves the rest of its 2 MiB to others; without them the next one takes a new step.
    /// A block over a step keeps its tail. What was handed out in a tail stays when the block goes.
    #[test]
    fn the_tail_of_a_block_is_handed_out() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        for tails in [false, true] {
            let (title, base) = arena(64 << 20);
            state().as_mut().unwrap().tails = tails;
            let half = base + (512 << 20);
            // SAFETY: maps of the title's shape, ours.
            let take = |bytes: usize| {
                let mut m = map(&[], &[bytes as u64]);
                assert!(unsafe { alloc_map_locked(m.as_mut_ptr(), Locked::of(title)) }.is_ok());
                let at = (destination(&m, 0) - half) / 1024;
                (m, at)
            };
            let give = |(mut m, _): (Vec<u8>, usize)| unsafe { free_map_locked(m.as_mut_ptr(), Locked::of(title)) };
            let first = take(1100 << 10);
            let second = take(512 << 10);
            let small = take(5000);
            assert_eq!((first.1, second.1, small.1), if tails { (0, 1536, 1152) } else { (0, 2048, 2560) });
            assert_eq!(there(half), if tails { vec![(0, 2)] } else { vec![(0, 2), (2, 2)] });
            // 5 MiB in 6: the rest of the third step stays the block's.
            let large = take(5 << 20);
            assert_eq!(large.1, 8 << 10);
            let after = take(1 << 20);
            assert!(after.1 < 8 << 10, "not in the large block's last step: {}", after.1);
            give(first);
            give(large);
            assert_eq!(used(title), (512 << 10) + (64 << 10) + (1 << 20));
            // The first one's place is free again and takes one of its size, though others lie in the rest of it.
            let again = take(1100 << 10);
            assert_eq!(again.1, 0);
            // The first step holds 27 pages now, the one after it 16: what fits in both goes to the fuller one.
            let last = take(200 << 10);
            assert_eq!(last.1, if tails { 1280 } else { 2816 });
            for m in [second, small, after, again, last] {
                give(m);
            }
            assert_eq!((used(title), BREACHES.load(Relaxed)), (0, 0));
            *state() = None;
            ARENA[1].store(0, Relaxed);
        }
    }

    /// A new piece is out of the GPU's memory until something asks for a page of it; where a window was named before, that
    /// window alone brings it in, all of it, and `asked` tells the two apart.
    #[test]
    fn a_window_named_before_brings_a_new_piece_in() {
        use crate::metal::memory::section_waits;
        use crate::metal::pages::{asked, name_holding, shown};
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        if crate::metal::metal().filter(|_| crate::alias::metal_physical_heaps()).is_none() || !lazy() {
            println!("SKIPPED a_window_named_before_brings_a_new_piece_in: no Metal bridge");
            return;
        }
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        const SIZE: usize = 128 * MIB;
        let (title, _) = arena(64 << 20);
        // SAFETY: fresh memory, never given back.
        let base = unsafe { VirtualAlloc(std::ptr::null(), SIZE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert!(base != 0);
        DIRECT.store(true, Relaxed);
        ARENA[0].store(base, Relaxed);
        ARENA[1].store(SIZE, Relaxed);
        *state() = Some(State::new(base, (SIZE / PAGE) as u32));
        let half = base + SIZE / 2;
        // SAFETY: maps of the title's shape, ours.
        let take = || {
            let mut m = map(&[], &[2 * MIB as u64]);
            assert!(unsafe { alloc_map_locked(m.as_mut_ptr(), Locked::of(title)) }.is_ok());
            assert_eq!(destination(&m, 0), half);
            m
        };
        let give = |mut m: Vec<u8>| {
            unsafe { free_map_locked(m.as_mut_ptr(), Locked::of(title)) };
            assert_eq!(state().as_mut().unwrap().reap(Instant::now() + Duration::from_secs(1)), 1);
        };
        let there = || {
            let heaps = HEAPS.lock().unwrap_or_else(|e| e.into_inner());
            !section_waits(heaps.get(&half).expect("a piece").slice(0).0)
        };
        let first = take();
        assert_eq!((there(), shown(half)), (false, false));
        name_holding((half + 5000) as u64, 16);
        assert_eq!((there(), shown(half), shown(half + 2 * MIB - 1)), (true, true, true));
        give(first);
        assert!(!shown(half));
        let second = take();
        assert_eq!((there(), shown(half), shown(half + MIB)), (true, true, true));
        assert!(!asked(half, 2 * MIB), "nothing has asked for this memory");
        give(second);
        assert_eq!(BREACHES.load(Relaxed), 0);
        *state() = None;
        DIRECT.store(false, Relaxed);
        ARENA[1].store(0, Relaxed);
    }

    /// With Metal's own buffers in a real reservation: a piece is out of the GPU's memory until a lookup hands it to GPU
    /// work, the GPU reads what the processor wrote there, also when the piece is given back and its place handed out
    /// again before that work ran, and the next one there starts with zeros.
    #[test]
    fn a_piece_is_the_gpus_from_its_first_use_and_until_its_work_is_done() {
        use crate::metal::memory::{section_waits, translate, wrap};
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let name = "a_piece_is_the_gpus_from_its_first_use_and_until_its_work_is_done";
        let Some(m) = crate::metal::metal().filter(|_| crate::alias::metal_physical_heaps()) else {
            println!("SKIPPED {name}: no Metal bridge");
            return;
        };
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        const SIZE: usize = 128 * MIB;
        let (title, _) = arena(64 << 20);
        // SAFETY: fresh memory, never given back: the arena, and what the GPU copies to.
        let fresh = |len| unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        let (base, out) = (fresh(SIZE), fresh(8 * MIB));
        assert!(base != 0 && out != 0);
        wrap(out, 8 * MIB);
        // `SILICA_ARENA_STEP_MB` 1, 2 and 4 can be tried here.
        STEP_PAGES.store(step_asked(std::env::var("SILICA_ARENA_STEP_MB").ok().as_deref()), Relaxed);
        DIRECT.store(true, Relaxed);
        ARENA[0].store(base, Relaxed);
        ARENA[1].store(SIZE, Relaxed);
        *state() = Some(State::new(base, (SIZE / PAGE) as u32));
        let half = base + SIZE / 2;
        let handle = |at: usize| HEAPS.lock().unwrap_or_else(|e| e.into_inner()).get(&at).expect("a piece").slice(0).0;
        // SAFETY: handed out, or the test's own, and used by nothing else.
        let words = |at: usize, len: usize| unsafe { std::slice::from_raw_parts_mut(at as *mut u32, len / 4) };
        for round in 0..24u32 {
            // By turns a block of 5 MiB (a piece of three steps) and one of 1 MiB (of one), at the same place.
            let len = if round % 2 == 0 { 5 * MIB } else { MIB };
            let mut held = map(&[], &[len as u64]);
            // SAFETY: a map of the title's shape, ours.
            assert!(unsafe { alloc_map_locked(held.as_mut_ptr(), Locked::of(title)) }.is_ok());
            assert_eq!(destination(&held, 0), half);
            assert!(words(half, len).iter().all(|&w| w == 0), "zeros at first, round {round}");
            words(half, len).iter_mut().enumerate().for_each(|(i, w)| *w = (i as u32).wrapping_mul(0x9e37_79b9) ^ round);
            let buffer = handle(half);
            assert_eq!(section_waits(buffer), lazy(), "nothing has handed it to the GPU");
            let from = translate(half as u64, len as u64).expect("wrapped");
            assert!(from.left >= len && !section_waits(buffer), "one buffer holds it, and it is the GPU's now");
            let to = translate(out as u64, len as u64).expect("wrapped");
            let mut s = crate::metal::Stream::default();
            s.copy((from.handle, from.offset), (to.handle, to.offset), len as u64);
            let serial = m.submit(&mut s).expect("submitted");
            // Given back at once: the next round's block takes its place while the copy may still run.
            // SAFETY: as above.
            unsafe { free_map_locked(held.as_mut_ptr(), Locked::of(title)) };
            let mut next = map(&[], &[(if round % 2 == 0 { MIB } else { 5 * MIB }) as u64]);
            // SAFETY: as above.
            assert!(unsafe { alloc_map_locked(next.as_mut_ptr(), Locked::of(title)) }.is_ok());
            assert_ne!(handle(half), buffer, "another piece");
            assert!(m.wait(serial, Duration::from_secs(10)) >= serial);
            let right = words(out, len).iter().enumerate().all(|(i, &w)| w == (i as u32).wrapping_mul(0x9e37_79b9) ^ round);
            assert!(right, "the GPU read the piece as it was, round {round}");
            // SAFETY: as above.
            unsafe { free_map_locked(next.as_mut_ptr(), Locked::of(title)) };
            state().as_mut().unwrap().reap(Instant::now() + Duration::from_secs(1));
        }
        assert!(HEAPS.lock().unwrap_or_else(|e| e.into_inner()).is_empty(), "all went back");
        // The CPU's half shows the title's own pages. A piece the GPU was handed does not make way at once: a larger
        // block then lies in two, and the GPU still reads it whole.
        for (round, len) in [(1u32, 5 * MIB), (2, MIB), (3, 8 * MIB), (4, 2 * MIB), (5, 7 * MIB)] {
            let mut held = map(&[len as u64], &[]);
            // SAFETY: a map of the title's shape, ours.
            assert!(unsafe { alloc_map_locked(held.as_mut_ptr(), Locked::of(title)) }.is_ok());
            assert_eq!(destination(&held, 0), base);
            words(base, len).iter_mut().enumerate().for_each(|(i, w)| *w = (i as u32).wrapping_mul(0x9e37_79b9) ^ round);
            let from = translate(base as u64, len as u64).expect("wrapped");
            assert!(from.left >= len, "one buffer over all of it, round {round}");
            let to = translate(out as u64, len as u64).expect("wrapped");
            let mut s = crate::metal::Stream::default();
            s.copy((from.handle, from.offset), (to.handle, to.offset), len as u64);
            let serial = m.submit(&mut s).expect("submitted");
            assert!(m.wait(serial, Duration::from_secs(10)) >= serial);
            let right = words(out, len).iter().enumerate().all(|(i, &w)| w == (i as u32).wrapping_mul(0x9e37_79b9) ^ round);
            assert!(right, "the GPU read the CPU's block, round {round}");
            // SAFETY: as above.
            unsafe { free_map_locked(held.as_mut_ptr(), Locked::of(title)) };
        }
        state().as_mut().unwrap().reap(Instant::now() + Duration::from_secs(1));
        assert!(state().as_ref().unwrap().pieces.is_empty() && CROSSING.iter().all(|c| c.load(Relaxed) == 0));
        assert_eq!(BREACHES.load(Relaxed), 0);
        *state() = None;
        DIRECT.store(false, Relaxed);
        STEP_PAGES.store(STEP_DEFAULT, Relaxed);
        ARENA[1].store(0, Relaxed);
    }

    #[test]
    fn a_step_is_a_power_of_two_up_to_32_mib() {
        assert_eq!([None, Some("1"), Some(" 4 "), Some("32")].map(step_asked), [32, 16, 64, 512]);
        assert_eq!([Some("0"), Some("3"), Some("64"), Some("x")].map(step_asked), [STEP_DEFAULT; 4]);
    }

    /// A step handed out of again before it went back stays, a map over the
    /// budget is refused whole, and a block a storage read still writes
    /// rests until the read is done.
    #[test]
    fn a_step_in_use_again_stays_and_a_block_under_a_read_rests() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (title, base) = arena(8 << 20);
        let half = base + (512 << 20);
        let mut a = map(&[], &[1 << 20]);
        // SAFETY: maps of the title's shape, ours.
        unsafe {
            assert!(alloc_map_locked(a.as_mut_ptr(), Locked::of(title)).is_ok());
            free_map_locked(a.as_mut_ptr(), Locked::of(title));
        }
        assert_eq!(IDLE_PIECES.load(Relaxed), 1);
        let mut b = map(&[], &[2 << 20]);
        // SAFETY: as above.
        assert!(unsafe { alloc_map_locked(b.as_mut_ptr(), Locked::of(title)) }.is_ok());
        assert_eq!((destination(&b, 0), IDLE_PIECES.load(Relaxed), STEPS_COMMITTED.load(Relaxed)), (half, 0, 1));
        // No hand-out lies across a step's edge: a window around an address in the arena ends with its step.
        assert_eq!(within_step(half + 100, half - (8 << 20), half + (48 << 20)), (half, half + 2 * MIB));
        assert_eq!(within_step(base - 1, 0, usize::MAX), (0, usize::MAX), "outside the arena as it came");
        assert_eq!(state().as_mut().unwrap().reap(std::time::Instant::now() + Duration::from_secs(60)), 0);
        // Over the budget: refused, the title told, nothing handed out.
        let mut over = map(&[4 << 20], &[4 << 20]);
        // SAFETY: as above.
        assert!(unsafe { alloc_map_locked(over.as_mut_ptr(), Locked::of(title)) }.is_err());
        // SAFETY: the test's own flag.
        assert_eq!(unsafe { (title.starved as *const u8).read() }, 1);
        assert_eq!(used(title), 2 << 20);
        // A read into the block, not finished: given back, it rests.
        read_enqueued(half + 4096, 65536);
        // SAFETY: as above.
        unsafe { free_map_locked(b.as_mut_ptr(), Locked::of(title)) };
        assert_eq!(used(title), 0, "The title's count leaves at the release");
        let mut c = map(&[], &[2 << 20]);
        // SAFETY: as above.
        assert!(unsafe { alloc_map_locked(c.as_mut_ptr(), Locked::of(title)) }.is_ok());
        assert_ne!(destination(&c, 0), half, "not handed out again under the read");
        read_finished(half + 4096, 65536);
        let mut d = map(&[], &[2 << 20]);
        // SAFETY: as above.
        assert!(unsafe { alloc_map_locked(d.as_mut_ptr(), Locked::of(title)) }.is_ok());
        assert_eq!(destination(&d, 0), half, "free again once the read is done");
        assert_eq!(BREACHES.load(Relaxed), 0);
        *state() = None;
        ARENA[1].store(0, Relaxed);
    }

    fn refused(budget: u64, budget_bytes: u64, room: u64, room_bytes: u64) -> Refused {
        Refused { budget, budget_bytes, room, room_bytes }
    }

    #[test]
    fn settling_resting_entries_reuses_capacity_while_reads_remain_in_flight() {
        let mut resting = Vec::with_capacity(8);
        resting.extend([(1u32, 0usize, 1u32), (2, 0, 1), (3, 0, 1), (4, 0, 1)]);
        let capacity = resting.capacity();
        let mut released = [0u32; 2];
        let mut released_count = 0;

        settle_resting(
            &mut resting,
            |page, _, _| page % 2 == 0,
            |page, _, _| {
                released[released_count] = page;
                released_count += 1;
            },
        );

        released.sort_unstable();
        assert_eq!(released, [1, 3]);
        assert_eq!(resting.len(), 2);
        assert!(resting.iter().all(|(page, _, _)| page % 2 == 0));
        assert_eq!(resting.capacity(), capacity);

        for _ in 0..32 {
            settle_resting(
                &mut resting,
                |_, _, _| true,
                |_, _, _| panic!("in-flight entries must remain"),
            );
            assert_eq!(resting.capacity(), capacity);
        }
    }

    #[test]
    fn refusals_quiet_until_a_hand_out_is_refused() {
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert_eq!(r.note(t0, Refused::default()), None);
        assert_eq!(r.note(t0 + Duration::from_secs(600), Refused::default()), None);
    }

    #[test]
    fn first_refusal_said_at_once_then_at_most_once_a_period() {
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert_eq!(
            r.note(t0, refused(3, 3 << 20, 1, 64 << 10)),
            Some((refused(3, 3 << 20, 1, 64 << 10), None))
        );
        // Within the period: counted and summed, not said.
        assert_eq!(
            r.note(t0 + Duration::from_secs(1), refused(5, 5 << 20, 0, 0)),
            None
        );
        assert_eq!(
            r.note(
                t0 + REFUSALS_EVERY - Duration::from_millis(1),
                refused(2, 8 << 10, 4, 4 << 20)
            ),
            None
        );
        // At the period: the sums since the last line, per reason, and the time since it.
        assert_eq!(
            r.note(t0 + REFUSALS_EVERY, Refused::default()),
            Some((refused(7, (5 << 20) + (8 << 10), 4, 4 << 20), Some(REFUSALS_EVERY)))
        );
        // Counts and bytes start again from zero.
        assert_eq!(r.note(t0 + 3 * REFUSALS_EVERY, Refused::default()), None);
        assert_eq!(
            r.note(t0 + 3 * REFUSALS_EVERY, refused(0, 0, 2, 128 << 10)),
            Some((refused(0, 0, 2, 128 << 10), Some(2 * REFUSALS_EVERY)))
        );
    }

    #[test]
    fn refusals_line_says_the_bytes_refused_per_reason() {
        let line = refusals_line(
            refused(12, 48 << 20, 3, 1_258_291),
            Some(REFUSALS_EVERY),
            1998 << 20,
            2000 << 20,
            budget_from(BUDGET_ASKED),
        );
        assert_eq!(
            line,
            "streamed memory: 12 refusals of 48.0 MB in all for the title's budget and 3 of 1.2 MB \
             for room in the arena in the last 60 s (in use 1998.0 MB of a 2000.0 MB budget, \
             asked for at launch); while refused, the title may show lower-detail or \
             missing streamed models and textures"
        );
        let first = refusals_line(
            refused(1, 64 << 10, 0, 0),
            None,
            0,
            0,
            budget_from(BUDGET_TITLES),
        );
        assert!(first.contains(
            "1 refusal of 0.1 MB in all for the title's budget and 0 of 0.0 MB for room in the \
             arena since the start (in use 0.0 MB of a 0.0 MB budget, the title's own)"
        ));
        assert_eq!(budget_from(BUDGET_ASKED), "asked for at launch");
    }

    #[test]
    fn the_lock_is_taken_only_with_refusals_new_or_held() {
        assert!(!must_note(Refused::default(), false));
        assert!(must_note(Refused::default(), true));
        assert!(must_note(refused(0, 0, 1, 0), false));
        // Bytes swapped in the report after their count still go in.
        assert!(must_note(refused(0, 64 << 10, 0, 0), false));
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert!(!r.held());
        assert!(r.note(t0, refused(1, 1, 0, 0)).is_some());
        assert!(!r.held());
        assert_eq!(r.note(t0, refused(0, 0, 1, 1)), None);
        assert!(r.held());
        assert!(r.note(t0 + REFUSALS_EVERY, Refused::default()).is_some());
        assert!(!r.held());
    }

    #[test]
    fn refusal_sums_saturate() {
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert!(r.note(t0, refused(1, 1, 0, 0)).is_some());
        assert_eq!(r.note(t0, refused(1, u64::MAX, 0, 0)), None);
        assert_eq!(
            r.note(t0 + REFUSALS_EVERY, Refused::default()),
            Some((refused(1, u64::MAX, 0, 0), Some(REFUSALS_EVERY)))
        );
    }

    #[test]
    fn refusal_spin_grades_spin_yield_sleep_and_resets_on_epoch_or_success() {
        reset_refusal_spin();
        let kind = RefusalKind::Budget;
        let epoch = 42;
        for _ in 0..REFUSAL_SPIN_THRESHOLD {
            assert_eq!(refusal_backoff(note_refusal(kind, epoch)), RefusalBackoff::Spin);
        }
        for _ in REFUSAL_SPIN_THRESHOLD..REFUSAL_YIELD_THRESHOLD {
            assert_eq!(refusal_backoff(note_refusal(kind, epoch)), RefusalBackoff::Yield);
        }
        assert!(matches!(refusal_backoff(note_refusal(kind, epoch)), RefusalBackoff::Sleep(_)));
        // A release advancing the epoch resets the streak.
        assert_eq!(refusal_backoff(note_refusal(kind, epoch + 1)), RefusalBackoff::Spin);
        // A successful allocation resets the streak too.
        reset_refusal_spin();
        assert_eq!(refusal_backoff(note_refusal(kind, epoch + 1)), RefusalBackoff::Spin);
        reset_refusal_spin();
    }
}
