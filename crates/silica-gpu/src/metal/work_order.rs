//! `SILICA_METAL_WORK_ORDER=<file>` (diagnostics, off unless set; Metal 4 path, with `SILICA_METAL_PIECES`): what each
//! command of some frames reads and writes, so that the longest chain of work that has to run one after the other can be
//! told from work that only does. Every command that runs on the GPU by itself (a dispatch, a pass, a copy) gets a number
//! in bits 40-63 of its header, and in bits 36-37 how the library times it; the library writes the numbers beside its times.
//!
//! Of every [`EVERY`] frames the first [`FRAMES`] are timed between barriers, as many half way at the ends of encoders
//! alone. Lines of the file, in the order the segments go to the GPU:
//!   `F <frame>`, `S` a segment, `B <the barrier's flags, or all>`,
//!   `R <n> <b buffer | v root view, whose end is its buffer's | t texture | s structures> <a> <b> <c>`: the thing `n`:
//!     title addresses from and to; a texture, its first level and the one after the last (times 65536), the same of slices;
//!   `O <number> <command> <how> <flags> <programs> <r or w and a thing> ...`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, RwLock};

use super::Handle;
use super::stream::Kind;

const EVERY: u64 = 120;
const FRAMES: u64 = 8;

/// Flags of a command: its program reads title memory at addresses it computes; takes descriptors at indices it computes;
/// traces rays; is a replacement that is given the tables; something it is given could not be told.
pub(crate) const MEMORY: u8 = 1;
pub(crate) const HEAP: u8 = 2;
pub(crate) const TRACES: u8 = 4;
pub(crate) const TABLES: u8 = 8;
pub(crate) const UNTOLD: u8 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Thing {
    Buffer(u64, u64),
    Root(u64, u64),
    /// Levels and slices: the first, and the one after the last times 65536.
    Texture(Handle, u32, u32),
    Structures,
}

pub(crate) const WHOLE: u32 = 0xffff << 16;
pub(crate) fn span(first: u32, n: u32) -> u32 {
    first.min(0xffff) | first.saturating_add(n).min(0xffff) << 16
}

struct Out {
    file: std::io::BufWriter<std::fs::File>,
    /// The numbers given in the window of frames it is of; the next one.
    known: HashMap<Thing, u32>,
    window: u64,
    next: u32,
    frame: u64,
}

fn out() -> Option<&'static Mutex<Out>> {
    static OUT: OnceLock<Option<Mutex<Out>>> = OnceLock::new();
    OUT.get_or_init(|| {
        let path = std::env::var("SILICA_METAL_WORK_ORDER").ok().filter(|p| !p.trim().is_empty())?;
        match std::fs::File::create(path.trim()) {
            Ok(f) => {
                tracing::info!("SILICA_METAL_WORK_ORDER: what the GPU's work reads and writes goes to a file");
                HOW.store(how_at(0), Relaxed);
                Some(Mutex::new(Out { file: std::io::BufWriter::with_capacity(1 << 20, f), known: HashMap::new(), window: 0, next: 1, frame: 0 }))
            }
            Err(e) => {
                tracing::warn!(%e, "SILICA_METAL_WORK_ORDER: the file would not open");
                None
            }
        }
    })
    .as_ref()
}

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| out().is_some())
}

/// How what is recorded now is timed (0: not at all, and nothing is kept).
static HOW: AtomicU32 = AtomicU32::new(0);
static FRAME: AtomicU64 = AtomicU64::new(0);
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A frame was presented.
pub(crate) fn frame(frame: u64) {
    if on() {
        FRAME.store(frame, Relaxed);
        HOW.store(how_at(frame), Relaxed);
    }
}

fn how_at(frame: u64) -> u32 {
    match frame % EVERY {
        n if n < FRAMES => 2,
        n if (EVERY / 2..EVERY / 2 + FRAMES).contains(&n) => 1,
        _ => 0,
    }
}

/// The views made of textures: the texture, its first level and slice.
static VIEWS: RwLock<Option<HashMap<Handle, (Handle, u32, u32)>>> = RwLock::new(None);
pub(crate) fn view_made(view: Handle, of: Handle, level: u32, slice: u32) {
    if on() {
        VIEWS.write().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(view, (of, level, slice));
    }
}

/// Levels and slices of the texture a handle names, which may be a view's.
fn texture(handle: Handle, level: u32, levels: u32, slice: u32, slices: u32) -> Thing {
    let (of, l, s) = VIEWS.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|v| v.get(&handle).copied()).unwrap_or((handle, 0, 0));
    Thing::Texture(of, span(level + l, levels), span(slice + s, slices))
}

thread_local! {
    /// The numbers this thread knows, and the window of frames they are of.
    static KNOWN: std::cell::RefCell<(u64, HashMap<Thing, u32>)> = std::cell::RefCell::new(Default::default());
    /// Title memory the structure call being recorded reads ([`reads`]).
    static READS: std::cell::RefCell<Vec<(u64, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn number_of(thing: Thing) -> u32 {
    // Numbers are given anew in each window, or the title's constants would fill the maps.
    let window = FRAME.load(Relaxed) / (EVERY / 2);
    let known = KNOWN.with(|k| {
        let mut k = k.borrow_mut();
        if k.0 != window {
            *k = (window, HashMap::new());
        }
        k.1.get(&thing).copied()
    });
    if let Some(n) = known {
        return n;
    }
    let Some(out) = out() else { return 0 };
    let mut o = out.lock().unwrap_or_else(|e| e.into_inner());
    if o.window != window {
        o.window = window;
        o.known = HashMap::new();
    }
    let next = o.next;
    let n = *o.known.entry(thing).or_insert(next);
    if n == next {
        o.next += 1;
        let _ = match thing {
            Thing::Buffer(a, b) => writeln!(o.file, "R {n} b {a:x} {b:x} 0"),
            Thing::Root(a, b) => writeln!(o.file, "R {n} v {a:x} {b:x} 0"),
            Thing::Texture(h, l, s) => writeln!(o.file, "R {n} t {h:x} {l:x} {s:x}"),
            Thing::Structures => writeln!(o.file, "R {n} s 0 0 0"),
        };
    }
    drop(o);
    KNOWN.with(|k| k.borrow_mut().1.insert(thing, n));
    n
}

/// The structure call being recorded reads this title memory.
pub(crate) fn reads(at: u64, len: u64) {
    if HOW.load(Relaxed) != 0 {
        READS.with(|r| r.borrow_mut().push((at, at + len)));
    }
}

#[derive(Default)]
struct Op {
    number: u32,
    kind: u64,
    how: u32,
    flags: u8,
    /// A barrier's flags (0: a plain one).
    barrier: u64,
    who: Vec<u64>,
    uses: Vec<(u32, bool)>,
}

/// The commands of a stream.
#[derive(Default)]
pub(crate) struct Ops {
    list: Vec<Op>,
    /// What the command about to be recorded is given.
    next: Op,
    /// The open pass, and what its draws were given so far.
    open: Option<usize>,
    seen: HashSet<(u32, bool)>,
}

impl Ops {
    /// Whether what a command is given is kept.
    pub(crate) fn wants(&self) -> bool {
        HOW.load(Relaxed) != 0 || self.open.is_some()
    }

    pub(crate) fn program(&mut self, hash: &str, flags: u8) {
        let hash = u64::from_str_radix(hash, 16).unwrap_or(0);
        self.next.flags |= flags;
        if !self.next.who.contains(&hash) {
            self.next.who.push(hash);
        }
    }

    pub(crate) fn flag(&mut self, flags: u8) {
        self.next.flags |= flags;
    }

    pub(crate) fn uses(&mut self, thing: Thing, writes: bool) {
        self.next.uses.push((number_of(thing), writes));
    }

    /// Title memory a command is given that no program's descriptor names.
    pub(crate) fn title(&mut self, writes: bool, at: u64, len: u64) {
        if self.wants() && at != 0 && len != 0 {
            self.uses(Thing::Buffer(at, at + len), writes);
        }
    }

    /// As [`Ops::title`], for the command recorded last.
    pub(crate) fn title_after(&mut self, writes: bool, at: u64, len: u64) {
        if self.wants()
            && let Some(op) = self.list.last_mut()
        {
            op.uses.push((number_of(Thing::Buffer(at, at + len)), writes));
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }

    /// The commands from `from` on are one structure call's.
    pub(crate) fn structures(&mut self, from: usize) {
        let reads: Vec<u32> = READS.with(|r| std::mem::take(&mut *r.borrow_mut())).into_iter().map(|(a, b)| number_of(Thing::Buffer(a, b))).collect();
        for op in self.list.iter_mut().skip(from).filter(|op| op.number != 0) {
            op.uses.extend(reads.iter().map(|&n| (n, false)));
        }
    }

    /// A command goes into the stream: the bits its header is given.
    pub(crate) fn command(&mut self, kind: Kind, o: &[u64]) -> u64 {
        let how = HOW.load(Relaxed);
        if how == 0 && self.open.is_none() {
            if !self.next.uses.is_empty() || !self.next.who.is_empty() {
                self.next = Op::default();
            }
            return 0;
        }
        match kind {
            Kind::Barrier => {
                self.list.push(Op { kind: kind as u64, barrier: o.first().copied().unwrap_or(0), ..Default::default() });
                return 0;
            }
            Kind::EndPass => {
                self.open = None;
                return 0;
            }
            Kind::Draw | Kind::DrawIndexed | Kind::DrawMesh | Kind::DrawGeometry | Kind::ExpandRectsIndirect => {
                self.drawn();
                return 0;
            }
            Kind::Indirect if o[0] != 2 => {
                self.drawn();
                return 0;
            }
            Kind::RenderPipeline
            | Kind::Raster
            | Kind::Viewports
            | Kind::Scissors
            | Kind::BlendColor
            | Kind::StencilRef
            | Kind::Args
            | Kind::VertexBuffers
            | Kind::Drain
            | Kind::WireResolve
            | Kind::RtLane
            | Kind::RtJoin => return 0,
            _ => {}
        }
        if how == 0 {
            return 0;
        }
        let mut op = std::mem::take(&mut self.next);
        op.number = NUMBER.fetch_add(1, Relaxed) % 0xff_ffff + 1;
        (op.kind, op.how) = (kind as u64, how);
        let mut add = |thing: Thing, writes: bool| op.uses.push((number_of(thing), writes));
        let n = |v: u64| v as u32;
        match kind {
            Kind::Pass => {
                let layers = n(o[51]).max(1);
                for at in (0..8).map(|i| 5 * i).chain([40, 44]).filter(|&at| o[at] != 0) {
                    let t = texture(o[at], n(o[at + 1] & 0xffff), 1, n(o[at + 1] >> 16 & 0xffff), layers);
                    add(t, true);
                    if o[at + 2] & 0xff == 0 {
                        add(t, false);
                    }
                }
            }
            Kind::CopyTexture => {
                add(texture(o[0], n(o[2]), 1, n(o[1]), 1), false);
                add(texture(o[9], n(o[11]), 1, n(o[10]), 1), true);
            }
            Kind::Upload => add(texture(o[4], n(o[5]), 1, n(o[6]), 1), true),
            Kind::Download => add(texture(o[0], n(o[1]), 1, n(o[2]), 1), false),
            Kind::SpatialUpscale => {
                add(texture(o[0], 0, 0xffff, 0, 0xffff), false);
                add(texture(o[1], 0, 0xffff, 0, 0xffff), true);
            }
            Kind::TemporalUpscale => {
                for &h in o[..5].iter().filter(|h| **h != 0) {
                    add(texture(h, 0, 0xffff, 0, 0xffff), false);
                }
                add(texture(o[5], 0, 0xffff, 0, 0xffff), true);
            }
            Kind::SyncDepth => {
                add(texture(o[1], 0, 0xffff, 0, 0xffff), false);
                add(texture(o[2], 0, 0xffff, 0, 0xffff), true);
            }
            Kind::Ambient => {
                add(texture(o[1], 0, 0xffff, 0, 0xffff), true);
                for &h in o[2..4].iter().filter(|h| **h != 0) {
                    add(texture(h, 0, 0xffff, 0, 0xffff), false);
                }
            }
            Kind::ClearUav if o[0] != 0 => add(texture(o[1], 0, 0xffff, 0, 0xffff), true),
            Kind::BuildBottom | Kind::BuildTop | Kind::RtDecode | Kind::RtPositions | Kind::RtCopy | Kind::RtSize | Kind::RtView => {
                add(Thing::Structures, true);
            }
            _ => {}
        }
        let bits = u64::from(op.number) << 40 | u64::from(how) << 36;
        if matches!(kind, Kind::Pass) {
            self.open = Some(self.list.len());
            self.seen.clear();
        }
        self.list.push(op);
        bits
    }

    /// A draw of the open pass: what it is given is the pass's.
    fn drawn(&mut self) {
        let next = std::mem::take(&mut self.next);
        let Some(pass) = self.open.and_then(|at| self.list.get_mut(at)) else { return };
        pass.flags |= next.flags;
        for who in next.who {
            if !pass.who.contains(&who) {
                pass.who.push(who);
            }
        }
        pass.uses.extend(next.uses.into_iter().filter(|u| self.seen.insert(*u)));
    }

    /// The stream goes to the GPU, after those written before it.
    pub(crate) fn write(&self) {
        if self.list.is_empty() {
            return;
        }
        let Some(out) = out() else { return };
        let mut text = String::from("S\n");
        for op in &self.list {
            if op.number == 0 {
                let _ = match op.barrier {
                    0 => writeln!(text, "B all"),
                    f => writeln!(text, "B {f:x}"),
                };
                continue;
            }
            let _ = write!(text, "O {} {} {} {} ", op.number, op.kind, op.how, op.flags);
            if op.who.is_empty() {
                text.push('-');
            }
            for (i, who) in op.who.iter().enumerate() {
                let _ = write!(text, "{}{who:x}", if i > 0 { "," } else { "" });
            }
            for (n, writes) in &op.uses {
                let _ = write!(text, " {}{n}", if *writes { 'w' } else { 'r' });
            }
            text.push('\n');
        }
        let mut o = out.lock().unwrap_or_else(|e| e.into_inner());
        let frame = FRAME.load(Relaxed);
        if frame != o.frame {
            o.frame = frame;
            let _ = writeln!(o.file, "F {frame}");
        }
        let _ = o.file.write_all(text.as_bytes());
        // The game is ended from outside: what is in the buffer would go.
        let _ = o.file.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draws_things_are_its_passes_and_a_dispatchs_its_own() {
        assert_eq!([0, 7, 8, 59, 60, 67, 68, 119, 120].map(how_at), [2, 2, 0, 0, 1, 1, 0, 0, 2]);
        on(); // sets it, and the tests present nothing
        let was = HOW.swap(0, Relaxed);
        let mut ops = Ops::default();
        assert!(!ops.wants());
        assert_eq!(ops.command(Kind::Dispatch, &[0; 11]), 0, "not timed, no bits");
        HOW.store(2, Relaxed);
        ops.next.uses.push((5, false));
        let bits = ops.command(Kind::Dispatch, &[0; 11]);
        assert_eq!(bits >> 36 & 3, 2);
        assert_eq!((bits >> 40) as u32, ops.list[0].number);
        assert_eq!(bits & 0xf_ffff_ffff, 0, "the kind, the length and the flags stay");
        let pass = ops.command(Kind::Pass, &[0; 52]);
        ops.next.uses.extend([(6, false), (7, true)]);
        assert_eq!(ops.command(Kind::Draw, &[0; 5]), 0);
        HOW.store(0, Relaxed);
        ops.next.uses.extend([(6, false), (8, false)]);
        assert_eq!(ops.command(Kind::DrawMesh, &[0; 6]), 0, "the open pass goes on");
        ops.command(Kind::EndPass, &[]);
        assert!(!ops.wants());
        HOW.store(was, Relaxed);
        assert_eq!((pass >> 40) as u32, ops.list[1].number);
        assert_eq!(ops.list[0].uses, [(5, false)]);
        assert_eq!(ops.list[1].uses, [(6, false), (7, true), (8, false)]);
    }
}
