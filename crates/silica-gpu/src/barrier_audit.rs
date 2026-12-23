//! mac: `SILICA_METAL_BARRIER_AUDIT=1`, a measuring switch (off by default, changes nothing it renders).
//!
//! A Metal barrier between dispatches waits for every dispatch before it; the title's D3D12 barrier names the
//! resources it is about. This audit asks, for each of the title's dispatch-to-dispatch barriers, whether any
//! dispatch between it and the next such barrier (or the list's end) can reach one of the resources it names. If
//! none can, the barrier only made the GPU wait.
//!
//! What a dispatch can reach comes from the console program's own list of the descriptors it reads
//! (`silica_shader::UsedResource`: table slot and offset, or a root view), resolved through the list's root
//! arguments at the dispatch. A program that also reads title memory at addresses it computes may reach any
//! buffer; one that takes descriptors from the heap at computed indices, a descriptor array, or a view of memory
//! without a resource object may reach anything. Such reaches are counted apart ("unknown"), so the share of
//! barriers proven unneeded is a lower bound.
//!
//! Every 5 s it also lists the twelve programs with the most barriers after one of their dispatches: how many, how
//! many of those have a dispatch of the same program next, and the same verdicts per program.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("SILICA_METAL_BARRIER_AUDIT");
        if on {
            tracing::info!("SILICA_METAL_BARRIER_AUDIT=1: the title's dispatch barriers are checked against what the next dispatches can reach (measuring only)");
        }
        on
    })
}

/// What one compute program can reach, from its console descriptor list.
#[derive(Debug, Default)]
pub(crate) struct Program {
    /// Table descriptors: root parameter slot and dword offset in the table.
    tables: Vec<(u8, u32)>,
    /// Root views (buffer addresses): root parameter slots.
    roots: Vec<u8>,
    /// Reads title memory at computed addresses: any buffer.
    any_buffer: bool,
    /// Heap at computed indices: anything.
    any: bool,
    /// The program's hash, for the per-program counts.
    hash: Arc<str>,
}

static PROGRAMS: OnceLock<RwLock<HashMap<String, Arc<Program>>>> = OnceLock::new();

fn programs() -> &'static RwLock<HashMap<String, Arc<Program>>> {
    PROGRAMS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// What a compute program can reach, made once from its translation.
pub(crate) fn note_program(hash: &str, used: &[silica_shader::UsedResource], memory: bool, heap: bool) -> Arc<Program> {
    use silica_shader::{ResourceType, RootType};
    let mut p = Program { any_buffer: memory, any: heap, hash: hash.into(), ..Default::default() };
    for u in used {
        if matches!(u.kind, ResourceType::Sampler) {
            continue;
        }
        match u.root {
            // `stride` is the view's element stride (4 for a texture, 0 for a CBV), not an array.
            RootType::Table => p.tables.push((u.slot, u.table_offset_dwords)),
            RootType::Descriptor => p.roots.push(u.slot),
            RootType::ResourceHeap => p.any = true,
            _ => {}
        }
    }
    // Why a program reaches anything, logged for the first programs.
    static LOGGED: AtomicU64 = AtomicU64::new(0);
    if LOGGED.fetch_add(1, Ordering::Relaxed) < 8 {
        let kinds: Vec<String> = used
            .iter()
            .map(|u| format!("{:?}/{:?}/slot{}/off{}/lb{}/stride{}/dw{}", u.kind, u.root, u.slot, u.table_offset_dwords, u.lower_bound, u.stride, u.dwords))
            .collect();
        tracing::info!(hash, memory, heap, any = p.any, tables = p.tables.len(), roots = p.roots.len(), used = ?kinds, "metal barrier audit: program");
    }
    let p = Arc::new(p);
    programs().write().unwrap_or_else(|e| e.into_inner()).insert(hash.to_string(), p.clone());
    p
}

pub(crate) fn program(hash: &str) -> Option<Arc<Program>> {
    programs().read().unwrap_or_else(|e| e.into_inner()).get(hash).cloned()
}

/// Something a dispatch reaches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Reach {
    /// A resource object (a view of it).
    Resource(usize),
    /// Bytes at a title address (a root view, a constant view): start and length (0: unknown length).
    Bytes(u64, u64),
    AnyBuffer,
    Any,
}

impl Program {
    /// What a dispatch of this program reaches with `roots` bound; `table(slot)` is a table's heap address,
    /// `view(slot)` a root view's address.
    pub(crate) fn reaches(
        &self,
        table: impl Fn(u8) -> Option<u64>,
        view: impl Fn(u8) -> Option<u64>,
        out: &mut Vec<Reach>,
    ) {
        out.clear();
        if self.any {
            out.push(Reach::Any);
            return;
        }
        if self.any_buffer {
            out.push(Reach::AnyBuffer);
        }
        for &slot in &self.roots {
            match view(slot) {
                Some(a) => out.push(Reach::Bytes(a, 0)),
                None => out.push(Reach::AnyBuffer),
            }
        }
        for &(slot, dword) in &self.tables {
            let Some(base) = table(slot) else {
                out.push(Reach::Any);
                continue;
            };
            match crate::descriptor::view(base + u64::from(dword) * 4).as_deref() {
                Some(crate::descriptor::View::Shader(r, _)) | Some(crate::descriptor::View::Unordered(r, _, _)) => {
                    out.push(Reach::Resource(*r));
                }
                Some(crate::descriptor::View::Constant(a, n)) => out.push(Reach::Bytes(*a, u64::from(*n))),
                Some(crate::descriptor::View::Placed(..)) => {
                    COUNTS[C_PLACED].fetch_add(1, Ordering::Relaxed);
                    out.push(Reach::Any);
                }
                Some(_) => {}
                // An empty slot: nothing the shader can reach there.
                None => {}
            }
        }
    }
}

/// A resource a barrier names: a texture, or a buffer with its bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Named {
    Texture(usize),
    Buffer(usize, u64, u64),
}

fn hits(n: &Named, r: &Reach) -> Option<bool> {
    // Some(true): proven to reach it; Some(false): may reach it (unknown); None: cannot.
    match (n, r) {
        (_, Reach::Any) => Some(false),
        (Named::Buffer(..), Reach::AnyBuffer) => Some(false),
        (Named::Texture(t), Reach::Resource(r)) | (Named::Buffer(t, _, _), Reach::Resource(r)) if t == r => Some(true),
        (Named::Buffer(_, start, len), Reach::Bytes(a, n)) => {
            let end = start.saturating_add(*len);
            let b_end = if *n == 0 { a.saturating_add(1) } else { a.saturating_add(*n) };
            (*a < end && *start < b_end).then_some(true)
        }
        _ => None,
    }
}

#[derive(Debug, Default)]
struct Pending {
    named: Vec<Named>,
    dispatches: u32,
    hit: bool,
    unknown: bool,
    /// The program of the list's last dispatch before the barrier, and of the first one after it.
    before: Option<Arc<str>>,
    after: Option<Arc<str>>,
}

/// A list's audit state (part of its recording).
#[derive(Debug, Default)]
pub(crate) struct ListAudit {
    pending: Option<Pending>,
    reach: Vec<Reach>,
    /// The program of the list's last dispatch (none: not noted, or no dispatch yet).
    last: Option<Arc<str>>,
}

// Per program, by the dispatch before a barrier: its dispatches, the barriers after one of them, of those needed,
// unneeded, unknown, with no dispatch before the next, and with a dispatch of the same program next.
const P_DISPATCHES: usize = 0;
const P_BARRIERS: usize = 1;
const P_NEEDED: usize = 2;
const P_UNNEEDED: usize = 3;
const P_UNKNOWN: usize = 4;
const P_NO_DISPATCH: usize = 5;
const P_SAME_NEXT: usize = 6;
static PER_PROGRAM: Mutex<Option<HashMap<Arc<str>, [u64; 7]>>> = Mutex::new(None);

fn per_program(hash: &Arc<str>, f: impl FnOnce(&mut [u64; 7])) {
    let mut m = PER_PROGRAM.lock().unwrap_or_else(|e| e.into_inner());
    f(m.get_or_insert_with(HashMap::new).entry(hash.clone()).or_default());
}

const C_BARRIERS: usize = 0;
const C_NEEDED: usize = 1;
const C_UNNEEDED: usize = 2;
const C_UNKNOWN: usize = 3;
const C_NO_DISPATCH: usize = 4;
const C_UNREAD: usize = 5;
const C_DISPATCHES: usize = 6;
const C_DISPATCH_ANY: usize = 7;
const C_DISPATCH_NO_PROGRAM: usize = 8;
const C_PLACED: usize = 9;
const C_UNNEEDED_FIRST_ONLY: usize = 10;
static COUNTS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

impl ListAudit {
    fn finish(&mut self) {
        let Some(p) = self.pending.take() else { return };
        let k = if p.dispatches == 0 {
            C_NO_DISPATCH
        } else if p.hit {
            C_NEEDED
        } else if p.unknown {
            C_UNKNOWN
        } else {
            if p.dispatches == 1 {
                COUNTS[C_UNNEEDED_FIRST_ONLY].fetch_add(1, Ordering::Relaxed);
            }
            C_UNNEEDED
        };
        COUNTS[k].fetch_add(1, Ordering::Relaxed);
        if let Some(before) = &p.before {
            let same = p.after.as_ref().is_some_and(|a| a == before);
            per_program(before, |c| {
                c[P_BARRIERS] += 1;
                c[match k {
                    C_NO_DISPATCH => P_NO_DISPATCH,
                    C_NEEDED => P_NEEDED,
                    C_UNKNOWN => P_UNKNOWN,
                    _ => P_UNNEEDED,
                }] += 1;
                c[P_SAME_NEXT] += u64::from(same);
            });
        }
    }

    /// The title's barrier call: `named` when it was read and holds a dispatch-to-dispatch barrier; `drains`
    /// when the barrier the stream gets waits for dispatches (ends the window of the one before).
    pub(crate) fn barrier(&mut self, named: Option<Vec<Named>>, drains: bool, unread: bool) {
        if unread {
            COUNTS[C_UNREAD].fetch_add(1, Ordering::Relaxed);
        }
        if drains || named.is_some() || unread {
            self.finish();
        }
        if let Some(named) = named {
            COUNTS[C_BARRIERS].fetch_add(1, Ordering::Relaxed);
            self.pending = Some(Pending { named, before: self.last.clone(), ..Default::default() });
        }
        report();
    }

    /// A compute dispatch of `program` (none: not noted) with the list's roots.
    pub(crate) fn dispatch(&mut self, program: Option<&Program>, table: impl Fn(u8) -> Option<u64>, view: impl Fn(u8) -> Option<u64>) {
        COUNTS[C_DISPATCHES].fetch_add(1, Ordering::Relaxed);
        let mut reach = std::mem::take(&mut self.reach);
        match program {
            Some(p) => p.reaches(table, view, &mut reach),
            None => {
                COUNTS[C_DISPATCH_NO_PROGRAM].fetch_add(1, Ordering::Relaxed);
                reach.clear();
                reach.push(Reach::Any);
            }
        }
        if reach.contains(&Reach::Any) {
            COUNTS[C_DISPATCH_ANY].fetch_add(1, Ordering::Relaxed);
        }
        self.last = program.map(|p| p.hash.clone());
        if let Some(h) = &self.last {
            per_program(h, |c| c[P_DISPATCHES] += 1);
        }
        if let Some(p) = self.pending.as_mut() {
            if p.dispatches == 0 {
                p.after = self.last.clone();
            }
            p.dispatches += 1;
            if !p.hit {
                for n in &p.named {
                    for r in &reach {
                        match hits(n, r) {
                            Some(true) => p.hit = true,
                            Some(false) => p.unknown = true,
                            None => {}
                        }
                    }
                }
            }
        }
        self.reach = reach;
    }

    /// The list closes: the encoder's end waits for everything.
    pub(crate) fn close(&mut self) {
        self.finish();
        self.last = None;
    }
}

/// The twelve programs with the most barriers after one of their dispatches (5 s), with what reached them.
fn report_programs() {
    let Some(m) = PER_PROGRAM.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let mut rows: Vec<_> = m.into_iter().filter(|(_, c)| c[P_BARRIERS] > 0).collect();
    rows.sort_by_key(|(_, c)| std::cmp::Reverse(c[P_BARRIERS]));
    for (hash, c) in rows.into_iter().take(12) {
        let (any, any_buffer) = program(&hash).map_or((true, true), |p| (p.any, p.any_buffer));
        tracing::info!(
            hash = &*hash,
            dispatches = c[P_DISPATCHES],
            barriers_after = c[P_BARRIERS],
            same_program_next = c[P_SAME_NEXT],
            needed = c[P_NEEDED],
            unneeded = c[P_UNNEEDED],
            unknown = c[P_UNKNOWN],
            no_dispatch_after = c[P_NO_DISPATCH],
            reaches_any = any,
            reaches_any_buffer = any_buffer,
            "metal barrier audit by program (5 s): the title's barriers after a dispatch of it"
        );
    }
}

fn report() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    let due = last.is_none_or(|t| now.duration_since(t).as_secs() >= 5);
    if !due {
        return;
    }
    let first = last.is_none();
    *last = Some(now);
    drop(last);
    let c: [u64; 11] = std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed));
    if first {
        PER_PROGRAM.lock().unwrap_or_else(|e| e.into_inner()).take();
        return;
    }
    report_programs();
    tracing::info!(
        barriers = c[C_BARRIERS],
        needed = c[C_NEEDED],
        unneeded = c[C_UNNEEDED],
        unneeded_one_dispatch = c[C_UNNEEDED_FIRST_ONLY],
        unknown = c[C_UNKNOWN],
        no_dispatch_after = c[C_NO_DISPATCH],
        unread_calls = c[C_UNREAD],
        dispatches = c[C_DISPATCHES],
        dispatches_reach_any = c[C_DISPATCH_ANY],
        dispatches_no_program = c[C_DISPATCH_NO_PROGRAM],
        placed_views = c[C_PLACED],
        "metal barrier audit (5 s, SILICA_METAL_BARRIER_AUDIT): the title's dispatch-to-dispatch barriers, whether a dispatch before the next one reaches what they name"
    );
}
