//! The Windows x64 exception model without Windows (probe P3, in Rust):
//! `RtlLookupFunctionEntry` over `.pdata`, `RtlVirtualUnwind`,
//! `RtlCaptureContext` and `RaiseException` in assembly, the search phase,
//! `RtlUnwindEx` with termination handlers, `EXCEPTION_TARGET_UNWIND` and
//! `STATUS_UNWIND_CONSOLIDATE` (C++ catch blocks run from a consolidation
//! frame below the current stack, whose own unwind info leads to the target
//! frame), and hardware faults moved from the signal handler onto the
//! faulting thread's stack.
//!
//! Not here yet: epilogue detection in the unwinder (faults inside an
//! epilogue), collided and nested unwinds, `RtlUnwindEx` outside a dispatch.

use crate::image::{self, Module};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct Context(pub [u8; 0x4d0]);

impl Context {
    fn u64(&self, at: usize) -> u64 {
        u64::from_le_bytes(self.0[at..at + 8].try_into().unwrap())
    }
    fn set(&mut self, at: usize, v: u64) {
        self.0[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }
    pub fn rsp(&self) -> u64 {
        self.u64(0x98)
    }
    pub fn rip(&self) -> u64 {
        self.u64(0xf8)
    }
    fn gpr(&self, r: usize) -> u64 {
        self.u64(0x78 + 8 * r)
    }
    fn set_gpr(&mut self, r: usize, v: u64) {
        self.set(0x78 + 8 * r, v)
    }
    fn set_rsp(&mut self, v: u64) {
        self.set(0x98, v)
    }
    fn set_rip(&mut self, v: u64) {
        self.set(0xf8, v)
    }
    fn set_xmm(&mut self, r: usize, from: *const u8) {
        // SAFETY: the caller's 16 readable bytes.
        unsafe { std::ptr::copy_nonoverlapping(from, self.0.as_mut_ptr().add(0x1a0 + 16 * r), 16) }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Record {
    pub code: u32,
    pub flags: u32,
    pub record: u64,
    pub address: u64,
    pub count: u32,
    pub info: [u64; 15],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RuntimeFunction {
    pub begin: u32,
    pub end: u32,
    pub unwind: u32,
}

#[repr(C)]
struct Dispatcher {
    control_pc: u64,
    image_base: u64,
    function_entry: u64,
    establisher_frame: u64,
    target_ip: u64,
    context: *mut Context,
    handler: u64,
    handler_data: u64,
    history: u64,
    scope_index: u32,
    fill: u32,
}

type Handler = unsafe extern "win64" fn(*mut Record, u64, *mut Context, *mut Dispatcher) -> i32;

const EHANDLER: u32 = 1;
const UHANDLER: u32 = 2;
const CHAININFO: u8 = 4;
const NONCONTINUABLE: u32 = 1;
const UNWINDING: u32 = 2;
const EXIT_UNWIND: u32 = 4;
const TARGET_UNWIND: u32 = 0x20;
const UNWIND_CONSOLIDATE: u32 = 0x8000_0029;
pub const ACCESS_VIOLATION: u32 = 0xc000_0005;
pub const ILLEGAL_INSTRUCTION: u32 = 0xc000_001d;
pub const BREAKPOINT: u32 = 0x8000_0003;

pub static RAISES: AtomicU64 = AtomicU64::new(0);
pub static FAULTS: AtomicU64 = AtomicU64::new(0);
pub static UNWINDS: AtomicU64 = AtomicU64::new(0);

std::arch::global_asm!(
    ".text",
    // RaiseException (Win64): the caller's context, then raise_dispatch(code, flags, n, params, ctx).
    ".globl _silica_raise_stub",
    "_silica_raise_stub:",
    "subq $0x4d8, %rsp",
    "movq %rax, 0x78(%rsp)", "movq %rcx, 0x80(%rsp)", "movq %rdx, 0x88(%rsp)", "movq %rbx, 0x90(%rsp)",
    "movq %rbp, 0xa0(%rsp)", "movq %rsi, 0xa8(%rsp)", "movq %rdi, 0xb0(%rsp)", "movq %r8, 0xb8(%rsp)",
    "movq %r9, 0xc0(%rsp)", "movq %r10, 0xc8(%rsp)", "movq %r11, 0xd0(%rsp)", "movq %r12, 0xd8(%rsp)",
    "movq %r13, 0xe0(%rsp)", "movq %r14, 0xe8(%rsp)", "movq %r15, 0xf0(%rsp)",
    "leaq 0x4e0(%rsp), %rax", "movq %rax, 0x98(%rsp)",
    "movq 0x4d8(%rsp), %rax", "movq %rax, 0xf8(%rsp)",
    "movaps %xmm0, 0x1a0(%rsp)", "movaps %xmm1, 0x1b0(%rsp)", "movaps %xmm2, 0x1c0(%rsp)",
    "movaps %xmm3, 0x1d0(%rsp)", "movaps %xmm4, 0x1e0(%rsp)", "movaps %xmm5, 0x1f0(%rsp)",
    "movaps %xmm6, 0x200(%rsp)", "movaps %xmm7, 0x210(%rsp)", "movaps %xmm8, 0x220(%rsp)",
    "movaps %xmm9, 0x230(%rsp)", "movaps %xmm10, 0x240(%rsp)", "movaps %xmm11, 0x250(%rsp)",
    "movaps %xmm12, 0x260(%rsp)", "movaps %xmm13, 0x270(%rsp)", "movaps %xmm14, 0x280(%rsp)",
    "movaps %xmm15, 0x290(%rsp)",
    "stmxcsr 0x34(%rsp)", "stmxcsr 0x118(%rsp)",
    "pushfq", "popq %rax", "movl %eax, 0x44(%rsp)", "movl $0x10000f, 0x30(%rsp)",
    "movq %rcx, %rdi", "movq %rdx, %rsi", "movq %r8, %rdx", "movq %r9, %rcx", "movq %rsp, %r8",
    "call _silica_raise_dispatch",
    "movq %rsp, %rdi", "call _silica_restore_context", "ud2",
    // RtlCaptureContext (Win64, rcx = CONTEXT): the caller's registers, Rip its return address.
    ".globl _silica_capture_context",
    "_silica_capture_context:",
    "movq %rax, 0x78(%rcx)", "movq %rcx, 0x80(%rcx)", "movq %rdx, 0x88(%rcx)", "movq %rbx, 0x90(%rcx)",
    "movq %rbp, 0xa0(%rcx)", "movq %rsi, 0xa8(%rcx)", "movq %rdi, 0xb0(%rcx)", "movq %r8, 0xb8(%rcx)",
    "movq %r9, 0xc0(%rcx)", "movq %r10, 0xc8(%rcx)", "movq %r11, 0xd0(%rcx)", "movq %r12, 0xd8(%rcx)",
    "movq %r13, 0xe0(%rcx)", "movq %r14, 0xe8(%rcx)", "movq %r15, 0xf0(%rcx)",
    "leaq 8(%rsp), %rax", "movq %rax, 0x98(%rcx)", "movq (%rsp), %rax", "movq %rax, 0xf8(%rcx)",
    "movaps %xmm0, 0x1a0(%rcx)", "movaps %xmm1, 0x1b0(%rcx)", "movaps %xmm2, 0x1c0(%rcx)",
    "movaps %xmm3, 0x1d0(%rcx)", "movaps %xmm4, 0x1e0(%rcx)", "movaps %xmm5, 0x1f0(%rcx)",
    "movaps %xmm6, 0x200(%rcx)", "movaps %xmm7, 0x210(%rcx)", "movaps %xmm8, 0x220(%rcx)",
    "movaps %xmm9, 0x230(%rcx)", "movaps %xmm10, 0x240(%rcx)", "movaps %xmm11, 0x250(%rcx)",
    "movaps %xmm12, 0x260(%rcx)", "movaps %xmm13, 0x270(%rcx)", "movaps %xmm14, 0x280(%rcx)",
    "movaps %xmm15, 0x290(%rcx)",
    "stmxcsr 0x34(%rcx)", "stmxcsr 0x118(%rcx)",
    "pushfq", "popq %rax", "movl %eax, 0x44(%rcx)", "movl $0x10000f, 0x30(%rcx)",
    "movq 0x78(%rcx), %rax", "ret",
    // restore_context (SysV, rdi = CONTEXT): Rip just below the target Rsp, then ret.
    ".globl _silica_restore_context",
    "_silica_restore_context:",
    "movq 0x98(%rdi), %rax", "subq $8, %rax", "movq 0xf8(%rdi), %rcx", "movq %rcx, (%rax)",
    "movaps 0x1a0(%rdi), %xmm0", "movaps 0x1b0(%rdi), %xmm1", "movaps 0x1c0(%rdi), %xmm2",
    "movaps 0x1d0(%rdi), %xmm3", "movaps 0x1e0(%rdi), %xmm4", "movaps 0x1f0(%rdi), %xmm5",
    "movaps 0x200(%rdi), %xmm6", "movaps 0x210(%rdi), %xmm7", "movaps 0x220(%rdi), %xmm8",
    "movaps 0x230(%rdi), %xmm9", "movaps 0x240(%rdi), %xmm10", "movaps 0x250(%rdi), %xmm11",
    "movaps 0x260(%rdi), %xmm12", "movaps 0x270(%rdi), %xmm13", "movaps 0x280(%rdi), %xmm14",
    "movaps 0x290(%rdi), %xmm15", "ldmxcsr 0x34(%rdi)",
    "movq %rax, %rsp",
    "movq 0x78(%rdi), %rax", "movq 0x80(%rdi), %rcx", "movq 0x88(%rdi), %rdx", "movq 0x90(%rdi), %rbx",
    "movq 0xa0(%rdi), %rbp", "movq 0xa8(%rdi), %rsi", "movq 0xb8(%rdi), %r8", "movq 0xc0(%rdi), %r9",
    "movq 0xc8(%rdi), %r10", "movq 0xd0(%rdi), %r11", "movq 0xd8(%rdi), %r12", "movq 0xe0(%rdi), %r13",
    "movq 0xe8(%rdi), %r14", "movq 0xf0(%rdi), %r15", "movq 0xb0(%rdi), %rdi", "ret",
    // consolidate (SysV: rdi = target CONTEXT, rsi = record, rdx = callback): see the module comment.
    ".p2align 4",
    ".globl _silica_consolidate_start",
    "_silica_consolidate_start:",
    ".globl _silica_consolidate",
    "_silica_consolidate:",
    "movq %rsp, %rax", "subq $0x5e0, %rax", "andq $-16, %rax", "movq %rax, %rsp",
    "movq %rdi, %r8", "movq %rsi, %r9", "movq %rdx, %r10",
    "leaq 32(%rsp), %rdi", "movq %r8, %rsi", "movl $0x4d0, %ecx", "rep movsb",
    "movq 0xf8(%r8), %rax", "movq %rax, 0x500(%rsp)", "movq 0x98(%r8), %rax", "movq %rax, 0x518(%rsp)",
    "leaq 0x530(%rsp), %rdi", "movq %r9, %rsi", "movl $152, %ecx", "rep movsb",
    "movq 0xb0(%rsp), %rbx", "movq 0xc0(%rsp), %rbp", "movq 0xc8(%rsp), %rsi", "movq 0xd0(%rsp), %rdi",
    "movq 0xf8(%rsp), %r12", "movq 0x100(%rsp), %r13", "movq 0x108(%rsp), %r14", "movq 0x110(%rsp), %r15",
    "leaq 0x530(%rsp), %rcx", "call *%r10",
    "leaq 32(%rsp), %rdi", "movq %rax, 0xf8(%rdi)", "call _silica_restore_context", "ud2",
    ".globl _silica_consolidate_end",
    "_silica_consolidate_end:",
    options(att_syntax)
);

// The Rust names of the assembly entries.
unsafe extern "C" {
    #[link_name = "silica_raise_stub"]
    fn raise_entry();
    #[link_name = "silica_capture_context"]
    fn capture_entry();
    #[link_name = "silica_restore_context"]
    fn restore(c: *const Context) -> !;
    #[link_name = "silica_consolidate"]
    fn consolidate_entry(c: *const Context, rec: *const Record, callback: u64) -> !;
    #[link_name = "silica_consolidate_start"]
    fn consolidate_first();
    #[link_name = "silica_consolidate_end"]
    fn consolidate_last();
}

/// The consolidation frame's `.pdata` and unwind info.
struct Consolidate {
    begin: usize,
    end: usize,
    function: RuntimeFunction,
    unwind: Box<[u8]>,
}
static CONSOLIDATE: std::sync::OnceLock<Consolidate> = std::sync::OnceLock::new();

fn consolidate_info() -> &'static Consolidate {
    CONSOLIDATE.get_or_init(|| {
        let mut codes: Vec<u8> = Vec::new();
        let mut slot = |a: u8, b: u8| codes.extend_from_slice(&[a, b]);
        for r in [3u8, 5, 6, 7, 12, 13, 14, 15] {
            slot(0, 4 | r << 4); // UWOP_SAVE_NONVOL
            let off = ((32 + 0x78 + 8 * r as usize) / 8) as u16;
            let [l, h] = off.to_le_bytes();
            slot(l, h);
        }
        for x in 6u8..16 {
            slot(0, 8 | x << 4); // UWOP_SAVE_XMM128
            let off = ((32 + 0x1a0 + 16 * x as usize) / 16) as u16;
            let [l, h] = off.to_le_bytes();
            slot(l, h);
        }
        slot(0, 1); // UWOP_ALLOC_LARGE, size / 8 next
        let [l, h] = (0x500u16 / 8).to_le_bytes();
        slot(l, h);
        slot(0, 10); // UWOP_PUSH_MACHFRAME
        let n = codes.len() / 2;
        let mut unwind = vec![1u8, 0, n as u8, 0];
        unwind.extend_from_slice(&codes);
        let begin = consolidate_first as *const () as usize;
        let end = consolidate_last as *const () as usize;
        let unwind = unwind.into_boxed_slice();
        let function = RuntimeFunction { begin: 0, end: (end - begin) as u32, unwind: 0 };
        Consolidate { begin, end, function, unwind }
    })
}

/// `RtlLookupFunctionEntry`: the function entry of `pc`, and its image base.
pub fn lookup(pc: u64) -> Option<(&'static RuntimeFunction, u64)> {
    let c = consolidate_info();
    if (c.begin..c.end).contains(&(pc as usize)) {
        return Some((&c.function, c.begin as u64));
    }
    let m: &Module = image::module_of(pc as usize)?;
    let n = m.pdata.1 as usize / 12;
    // SAFETY: the image's own `.pdata`, sorted by begin address.
    let table = unsafe { std::slice::from_raw_parts((m.base + m.pdata.0 as usize) as *const RuntimeFunction, n) };
    let rva = (pc - m.base as u64) as u32;
    let i = table.partition_point(|f| f.end <= rva);
    table.get(i).filter(|f| f.begin <= rva).map(|f| (f, m.base as u64))
}

/// The unwind info of a function (the consolidation frame's is not in an image).
fn unwind_info(base: u64, f: &RuntimeFunction) -> *const u8 {
    let c = consolidate_info();
    if base == c.begin as u64 {
        return c.unwind.as_ptr();
    }
    (base + f.unwind as u64) as *const u8
}

fn in_pe_world(pc: u64) -> bool {
    image::module_of(pc as usize).is_some() || consolidate_info().begin as u64 <= pc && pc < consolidate_info().end as u64
}

fn slots(op: u8, info: u8) -> usize {
    match op {
        1 => if info != 0 { 3 } else { 2 },
        4 | 6 | 8 => 2,
        5 | 7 | 9 => 3,
        _ => 1,
    }
}

/// `RtlVirtualUnwind`: unwinds `c` one frame; the frame's handler if it has one of `kind`.
///
/// # Safety
/// `f` belongs to the image at `base`; `c`'s stack is readable.
pub unsafe fn virtual_unwind(kind: u32, base: u64, pc: u64, f: &RuntimeFunction, c: &mut Context) -> (Option<(u64, u64)>, u64) {
    let mut f = *f;
    let mut frame = c.rsp();
    let mut frame_out = frame;
    let mut prolog_offset;
    let mut machframe = false;
    let mut primary: *const u8 = std::ptr::null();
    // SAFETY: reads of the unwound thread's stack, which is mapped.
    let rd = |a: u64| unsafe { (a as *const u64).read_unaligned() };
    // SAFETY: unwind info and stack reads inside the image and the thread's stack.
    unsafe {
        loop {
            if f.unwind & 1 != 0 {
                f = *((base + (f.unwind & !1) as u64) as *const RuntimeFunction);
            }
            let info = unwind_info(base, &f);
            if primary.is_null() {
                primary = info;
            }
            let count = *info.add(2) as usize;
            let (freg, foff) = ((*info.add(3) & 15) as usize, (*info.add(3) >> 4) as u64);
            if freg != 0 {
                frame = c.gpr(freg).wrapping_sub(16 * foff);
                frame_out = frame;
            }
            let start = base + f.begin as u64;
            prolog_offset = if pc >= start && pc < start + *info.add(1) as u64 { pc - start } else { u64::MAX };
            let codes = info.add(4);
            let mut i = 0;
            while i < count {
                let (at, opbyte) = (*codes.add(2 * i), *codes.add(2 * i + 1));
                let (op, oi) = (opbyte & 15, opbyte >> 4);
                let step = slots(op, oi);
                if prolog_offset < at as u64 {
                    i += step;
                    continue;
                }
                let s16 = || (codes.add(2 * i + 2) as *const u16).read_unaligned() as u64;
                let s32 = || (codes.add(2 * i + 2) as *const u32).read_unaligned() as u64;
                match op {
                    0 => {
                        c.set_gpr(oi as usize, rd(c.rsp()));
                        c.set_rsp(c.rsp() + 8);
                    }
                    1 => c.set_rsp(c.rsp() + if oi != 0 { s32() } else { 8 * s16() }),
                    2 => c.set_rsp(c.rsp() + 8 * (oi as u64 + 1)),
                    3 => {
                        c.set_rsp(frame);
                        frame_out = frame;
                    }
                    4 => c.set_gpr(oi as usize, rd(frame + 8 * s16())),
                    5 => c.set_gpr(oi as usize, rd(frame + s32())),
                    8 => c.set_xmm(oi as usize, (frame + 16 * s16()) as *const u8),
                    9 => c.set_xmm(oi as usize, (frame + s32()) as *const u8),
                    10 => {
                        if oi != 0 {
                            c.set_rsp(c.rsp() + 8);
                        }
                        let rip = rd(c.rsp());
                        let rsp = rd(c.rsp() + 24);
                        c.set_rip(rip);
                        c.set_rsp(rsp);
                        machframe = true;
                    }
                    _ => {}
                }
                i += step;
            }
            if *info >> 3 & CHAININFO == 0 {
                break;
            }
            f = *(codes.add(2 * ((count + 1) & !1)) as *const RuntimeFunction);
        }
        if !machframe {
            c.set_rip(rd(c.rsp()));
            c.set_rsp(c.rsp() + 8);
        }
        let flags = (*primary >> 3) as u32;
        if flags & kind == 0 || prolog_offset != u64::MAX {
            return (None, frame_out);
        }
        let h = primary.add(4 + 2 * ((*primary.add(2) as usize + 1) & !1));
        let handler = base + (h as *const u32).read_unaligned() as u64;
        (Some((handler, h as u64 + 4)), frame_out)
    }
}

/// A vectored handler. Ours (`native`) come from the crates built for macOS,
/// where `extern "system"` is the SysV convention; the images' are `win64`.
#[derive(Clone, Copy)]
struct Vectored {
    id: usize,
    f: usize,
    native: bool,
    first: bool,
}
impl Vectored {
    const NONE: Self = Self { id: 0, f: 0, native: false, first: false };
    /// Ours that asked to be first: the fault's signal handler runs them
    /// itself, for faults in our own code too (as Windows does), and the
    /// kernel gives back every register (the upper halves of the `ymm`s too,
    /// which a [`Context`] does not hold).
    fn in_signal(&self) -> bool {
        self.native && self.first
    }
    /// Runs it: true when it said to continue execution.
    ///
    /// # Safety
    /// `rec` and `ctx` describe an exception raised on this thread.
    unsafe fn run(&self, rec: *mut Record, ctx: *mut Context) -> bool {
        let mut pointers = [rec as usize, ctx as usize];
        type Image = unsafe extern "win64" fn(*mut [usize; 2]) -> i32;
        type Ours = unsafe extern "C" fn(*mut [usize; 2]) -> i32;
        // SAFETY: a PVECTORED_EXCEPTION_HANDLER of the noted convention, with EXCEPTION_POINTERS.
        let r = unsafe {
            if self.native {
                std::mem::transmute::<usize, Ours>(self.f)(&mut pointers)
            } else {
                std::mem::transmute::<usize, Image>(self.f)(&mut pointers)
            }
        };
        r == -1
    }
}

/// The vectored exception handlers, in order.
static VECTORED: std::sync::Mutex<Vec<Vectored>> = std::sync::Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(0x5eed_0000);

fn add(first: bool, f: usize, native: bool) -> usize {
    let id = NEXT_ID.fetch_add(16, Relaxed) as usize;
    let mut v = VECTORED.lock().unwrap_or_else(|e| e.into_inner());
    let h = Vectored { id, f, native, first };
    if first { v.insert(0, h) } else { v.push(h) }
    id
}
/// AddVectoredExceptionHandler of the images (`win64`): its registration handle.
pub fn add_vectored(first: bool, f: usize) -> usize {
    add(first, f, false)
}
/// AddVectoredExceptionHandler of our own crates (SysV here).
pub fn add_native(first: bool, f: usize) -> usize {
    add(first, f, true)
}
/// RemoveVectoredExceptionHandler.
pub fn remove_vectored(id: usize) -> bool {
    let mut v = VECTORED.lock().unwrap_or_else(|e| e.into_inner());
    let n = v.len();
    v.retain(|h| h.id != id);
    v.len() != n
}

/// The handlers now, without allocating (a fault may come from anywhere).
fn vectored() -> ([Vectored; 16], usize) {
    let mut all = [Vectored::NONE; 16];
    let v = VECTORED.lock().unwrap_or_else(|e| e.into_inner());
    let n = v.len().min(all.len());
    all[..n].copy_from_slice(&v[..n]);
    (all, n)
}

thread_local! {
    /// The context the exception being dispatched on this thread was raised in.
    static ACTIVE: std::cell::Cell<*mut Context> = const { std::cell::Cell::new(std::ptr::null_mut()) };
}

/// Runs the search phase: true when a handler said to continue execution.
///
/// # Safety
/// `rec` and `ctx` describe an exception raised on this thread.
pub unsafe fn dispatch(rec: *mut Record, ctx: *mut Context) -> bool {
    // SAFETY: as the caller's.
    unsafe { dispatch_after(rec, ctx, false) }
}

/// [`dispatch`]; `signalled`: the signal handler ran its handlers already
/// ([`Vectored::in_signal`]).
unsafe fn dispatch_after(rec: *mut Record, ctx: *mut Context, signalled: bool) -> bool {
    // Vectored handlers first, as Windows runs them: -1 continues execution.
    let (handlers, n) = vectored();
    for h in &handlers[..n] {
        // SAFETY: the caller's record and context.
        if !(signalled && h.in_signal()) && unsafe { h.run(rec, ctx) } {
            return true;
        }
    }
    let previous = ACTIVE.with(|a| a.replace(ctx));
    // SAFETY: the caller's context.
    let mut c = unsafe { *ctx };
    let mut result = false;
    for _ in 0..1024 {
        let pc = c.rip();
        let Some((f, base)) = lookup(pc) else {
            if !in_pe_world(pc) {
                break;
            }
            // A leaf: its return address is on top of the stack.
            // SAFETY: the thread's stack.
            c.set_rip(unsafe { (c.rsp() as *const u64).read_unaligned() });
            c.set_rsp(c.rsp() + 8);
            continue;
        };
        // SAFETY: the frame's own unwind info.
        let (handler, frame) = unsafe { virtual_unwind(EHANDLER, base, pc, f, &mut c) };
        let Some((handler, data)) = handler else { continue };
        let mut d = Dispatcher {
            control_pc: pc,
            image_base: base,
            function_entry: f as *const _ as u64,
            establisher_frame: frame,
            target_ip: 0,
            context: &mut c,
            handler,
            handler_data: data,
            history: 0,
            scope_index: 0,
            fill: 0,
        };
        // SAFETY: the image's language handler, called as Windows calls it.
        let h: Handler = unsafe { std::mem::transmute(handler) };
        // SAFETY: as above, with the exception's record and context.
        if unsafe { h(rec, frame, ctx, &mut d) } == 0 {
            result = true;
            break;
        }
    }
    ACTIVE.with(|a| a.set(previous));
    result
}

/// The word at `at`, when it can be read (for the reports: they follow
/// whatever the registers hold).
fn peek(at: usize) -> Option<usize> {
    use silica_os::mem::{Protect, State, query};
    if at & 7 != 0 || !(0x1000..0x7fff_ffff_f000).contains(&at) {
        return None;
    }
    let q = query(at)?;
    // SAFETY: a mapped, readable and aligned word.
    (matches!(q.state, State::Committed) && q.protect.0 != Protect::NONE.0).then(|| unsafe { *(at as *const usize) })
}

/// `SILICA_NOWINE_WAITS=1`: a line for a wait of the title's that ran into
/// its time limit of about a second, with the title's code on the stack: a
/// frame that takes a second is most often a wake-up that never came. At
/// most four lines a place.
pub fn wait_timed_out(what: &str, ms: u32) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static SEEN: std::sync::Mutex<Vec<(usize, u32)>> = std::sync::Mutex::new(Vec::new());
    if !(500..=2000).contains(&ms) || !*ON.get_or_init(|| std::env::var("SILICA_NOWINE_WAITS").is_ok_and(|v| v == "1")) {
        return;
    }
    let here = 0usize;
    let from = &raw const here as usize & !7;
    let mut callers = Vec::new();
    for i in 0..400 {
        let Some(v) = peek(from + 8 * i) else { break };
        if let Some(m) = image::module_of(v) {
            callers.push((v, format!("{}+{:#x}", m.name.trim_end_matches(".exe"), v - m.base)));
        }
    }
    let place = callers.first().map_or(0, |c| c.0);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let i = seen.iter().position(|s| s.0 == place).unwrap_or_else(|| {
        seen.push((place, 0));
        seen.len() - 1
    });
    seen[i].1 += 1;
    if seen[i].1 <= 4 {
        let names: Vec<_> = callers.iter().take(14).map(|c| c.1.as_str()).collect();
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() % 86400);
        eprintln!(
            "silica-mac: wait timed out {:02}:{:02}:{:02} {what} {ms} ms, thread {}: {}",
            time / 3600, time / 60 % 60, time % 60, silica_os::thread::current_id(), names.join(" ")
        );
    }
}

fn unhandled(rec: &Record, ctx: &Context) -> ! {
    let at = ctx.rip() as usize;
    let place = image::module_of(at).map_or_else(|| "?".to_string(), |m| format!("{}+{:#x}", m.name, at - m.base));
    eprintln!(
        "silica-mac: unhandled exception {:#x} at {at:#x} ({place}), info {:x?}, rsp {:#x}",
        rec.code,
        &rec.info[..rec.count as usize],
        ctx.rsp()
    );
    let sp = ctx.rsp() as usize;
    let mut seen = Vec::new();
    for i in 0..512 {
        let Some(v) = peek(sp + 8 * i) else { break };
        if let Some(m) = image::module_of(v) {
            seen.push(format!("{}+{:#x}", m.name.trim_end_matches(".exe"), v - m.base));
        }
    }
    eprintln!("silica-mac:   on the stack: {}", seen.join(" "));
    // The registers (Windows' order), and text at those that point into memory.
    const NAMES: [&str; 16] = ["rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15"];
    let regs: Vec<String> = (0..16).map(|r| format!("{}={:#x}", NAMES[r], ctx.gpr(r))).collect();
    eprintln!("silica-mac:   {}", regs.join(" "));
    for r in [1, 2, 3, 6, 7] {
        let p = ctx.gpr(r) as usize;
        if silica_os::mem::query(p).is_some_and(|q| matches!(q.state, silica_os::mem::State::Committed) && q.protect.0 != silica_os::mem::Protect::NONE.0) {
            // SAFETY: a readable page; at most 48 bytes, within it.
            let n = 48.min(0x1000 - (p & 0xfff));
            let bytes = unsafe { std::slice::from_raw_parts(p as *const u8, n) };
            let text: String = bytes.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
            eprintln!("silica-mac:   [{}] {text}", NAMES[r]);
        }
    }
    // The words at every register that points into readable memory: an empty
    // page and a misplaced one look the same as text.
    for r in (0..16).filter(|&r| r != 4) {
        let p = ctx.gpr(r) as usize & !7;
        let words: Vec<String> = (0..16).map_while(|i| peek(p.wrapping_add(8 * i))).map(|w| format!("{w:x}")).collect();
        if !words.is_empty() {
            eprintln!("silica-mac:   {}: {}", NAMES[r], words.join(" "));
        }
    }
    std::process::exit(4);
}

#[unsafe(no_mangle)]
extern "C" fn silica_raise_dispatch(code: u32, flags: u32, n: u32, params: *const u64, ctx: *mut Context) {
    RAISES.fetch_add(1, Relaxed);
    // SAFETY: the context raise_stub built.
    let address = unsafe { (*ctx).rip() };
    let mut rec = Record { code, flags: flags & NONCONTINUABLE, record: 0, address, count: n.min(15), info: [0; 15] };
    for i in 0..rec.count as usize {
        // SAFETY: the caller's `n` parameters.
        rec.info[i] = unsafe { *params.add(i) };
    }
    // SAFETY: an exception raised on this thread.
    if !unsafe { dispatch(&mut rec, ctx) } {
        // SAFETY: as above.
        unhandled(&rec, unsafe { &*ctx });
    }
}

/// `RtlUnwindEx`.
pub unsafe extern "win64" fn unwind_ex(end_frame: u64, target_ip: u64, rec: *mut Record, retval: u64, _orig: *mut Context, _history: u64) {
    UNWINDS.fetch_add(1, Relaxed);
    let mut local = Record { code: 0xc000_0027, flags: 0, record: 0, address: 0, count: 0, info: [0; 15] };
    let rec = if rec.is_null() { &mut local as *mut Record } else { rec };
    let active = ACTIVE.with(|a| a.get());
    if active.is_null() {
        eprintln!("silica-mac: RtlUnwindEx outside a dispatch is not supported yet");
        std::process::exit(5);
    }
    // SAFETY: the record and the context of the exception being dispatched.
    unsafe {
        (*rec).flags |= UNWINDING | if end_frame == 0 { EXIT_UNWIND } else { 0 };
        let mut c = *active;
        for _ in 0..1024 {
            let pc = c.rip();
            let Some((f, base)) = lookup(pc) else {
                if !in_pe_world(pc) {
                    eprintln!("silica-mac: an unwind left the PE images before its target");
                    std::process::exit(6);
                }
                c.set_rip((c.rsp() as *const u64).read_unaligned());
                c.set_rsp(c.rsp() + 8);
                continue;
            };
            let mut next = c;
            let (handler, frame) = virtual_unwind(UHANDLER, base, pc, f, &mut next);
            if end_frame != 0 && frame > end_frame {
                eprintln!("silica-mac: an unwind passed its target frame");
                std::process::exit(6);
            }
            if frame == end_frame {
                (*rec).flags |= TARGET_UNWIND;
            }
            if let Some((handler, data)) = handler {
                let mut d = Dispatcher {
                    control_pc: pc,
                    image_base: base,
                    function_entry: f as *const _ as u64,
                    establisher_frame: frame,
                    target_ip,
                    context: &mut c,
                    handler,
                    handler_data: data,
                    history: 0,
                    scope_index: 0,
                    fill: 0,
                };
                let h: Handler = std::mem::transmute(handler);
                h(rec, frame, &mut c, &mut d);
            }
            if frame == end_frame {
                break;
            }
            c = next;
        }
        (*rec).flags &= !(UNWINDING | TARGET_UNWIND);
        c.set_gpr(0, retval);
        c.set_rip(target_ip);
        if (*rec).code == UNWIND_CONSOLIDATE && (*rec).count >= 1 {
            consolidate_entry(&c, rec, (*rec).info[0]);
        }
        restore(&c);
    }
}

/// `RtlUnwind`.
pub unsafe extern "win64" fn unwind(frame: u64, ip: u64, rec: *mut Record, retval: u64) {
    let mut c = Context([0; 0x4d0]);
    // SAFETY: as `unwind_ex`.
    unsafe { unwind_ex(frame, ip, rec, retval, &mut c, 0) }
}

/// `RtlLookupFunctionEntry` for the images.
pub unsafe extern "win64" fn lookup_function_entry(pc: u64, base: *mut u64, _history: u64) -> *const RuntimeFunction {
    match lookup(pc) {
        Some((f, b)) => {
            // SAFETY: the caller's out pointer.
            unsafe { *base = b };
            f
        }
        None => {
            // SAFETY: as above.
            unsafe { *base = 0 };
            std::ptr::null()
        }
    }
}

/// `RtlVirtualUnwind` for the images.
pub unsafe extern "win64" fn virtual_unwind_export(
    kind: u32,
    base: u64,
    pc: u64,
    f: *const RuntimeFunction,
    c: *mut Context,
    data: *mut u64,
    frame: *mut u64,
    _pointers: u64,
) -> u64 {
    // SAFETY: the caller's function entry, context and out pointers.
    unsafe {
        let (h, fr) = virtual_unwind(kind, base, pc, &*f, &mut *c);
        *frame = fr;
        match h {
            Some((h, d)) => {
                *data = d;
                h
            }
            None => 0,
        }
    }
}

/// `RtlPcToFileHeader`.
pub unsafe extern "win64" fn pc_to_file_header(pc: u64, base: *mut u64) -> u64 {
    let b = image::module_of(pc as usize).map_or(0, |m| m.base as u64);
    // SAFETY: the caller's out pointer.
    unsafe { *base = b };
    b
}

/// The addresses of the assembly entries, for the import table.
pub fn raise_exception() -> usize {
    raise_entry as *const () as usize
}
pub fn capture() -> usize {
    capture_entry as *const () as usize
}

// Faults: the signal handler moves the exception onto the faulting thread's stack.
extern "C" fn fault_entry(rec: *mut Record, ctx: *mut Context) {
    // SAFETY: the record and context the signal handler built on this stack.
    unsafe {
        if dispatch_after(rec, ctx, true) {
            restore(ctx);
        }
        unhandled(&*rec, &*ctx);
    }
}

#[repr(C)]
struct SigAction {
    handler: usize,
    mask: u32,
    flags: i32,
}
#[repr(C)]
struct SigInfo {
    signo: i32,
    errno: i32,
    code: i32,
    pid: i32,
    uid: u32,
    status: i32,
    addr: usize,
}
#[repr(C)]
struct ThreadState {
    g: [u64; 16], // rax rbx rcx rdx rdi rsi rbp rsp r8-r15
    rip: u64,
    rflags: u64,
    cs: u64,
    fs: u64,
    gs: u64,
}
#[repr(C)]
struct MContext {
    trapno: u16,
    cpu: u16,
    err: u32,
    faultvaddr: u64,
    ss: ThreadState,
    fs: [u8; 524],
}
#[repr(C)]
struct UContext {
    onstack: i32,
    sigmask: u32,
    stack: [usize; 3],
    link: usize,
    mcsize: usize,
    mcontext: *mut MContext,
}
#[repr(C)]
struct DlInfo {
    fname: *const std::ffi::c_char,
    fbase: usize,
    sname: *const std::ffi::c_char,
    saddr: usize,
}
unsafe extern "C" {
    fn sigaction(sig: i32, act: *const SigAction, old: *mut SigAction) -> i32;
    fn dladdr(addr: usize, info: *mut DlInfo) -> i32;
}

thread_local! {
    /// This thread is writing the report of a fault outside the images.
    static REPORTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The name of a code address: an image's offset, or one of our symbols.
fn place(at: usize) -> String {
    if let Some(m) = image::module_of(at) {
        return format!("{}+{:#x}", m.name, at - m.base);
    }
    // SAFETY: plain data, filled in by the call; dladdr takes any address.
    unsafe {
        let mut dl: DlInfo = std::mem::zeroed();
        if dladdr(at, &mut dl) != 0 && !dl.sname.is_null() {
            format!("{}+{:#x}", std::ffi::CStr::from_ptr(dl.sname).to_string_lossy(), at - dl.saddr)
        } else {
            format!("{at:#x}")
        }
    }
}

/// Reports a fault in code outside the images that no handler took.
fn report_outside(ss: &ThreadState, address: usize) {
    // A fault while reporting: the process ends with the default action.
    if REPORTING.with(|r| r.replace(true)) {
        return;
    }
    eprintln!("silica-mac: fault outside the PE images at {:#x} ({}), address {address:#x}", ss.rip, place(ss.rip as usize));
    // The callers, by frame pointer (our code keeps them on macOS),
    // as symbols or title image offsets.
    let mut fp = ss.g[6] as usize;
    for _ in 0..24 {
        let (Some(next), Some(ret)) = (peek(fp), peek(fp.wrapping_add(8))) else { break };
        eprintln!("silica-mac:   from {}", place(ret));
        if next <= fp {
            break;
        }
        fp = next;
    }
    // Title code keeps no frame pointers: addresses into the images on
    // the stack, which include its return addresses.
    let sp = ss.g[7] as usize;
    let mut seen = Vec::new();
    for i in 0..512 {
        let Some(v) = peek(sp + 8 * i) else { break };
        if let Some(m) = image::module_of(v) {
            seen.push(format!("{}+{:#x}", m.name.trim_end_matches(".exe"), v - m.base));
        }
    }
    eprintln!("silica-mac:   on the stack: {}", seen.join(" "));
}

/// The order of Windows' general registers (rax rcx rdx rbx rsp rbp rsi rdi
/// r8-r15) in [`ThreadState::g`].
const WIN_ORDER: [usize; 16] = [0, 2, 3, 1, 7, 6, 5, 4, 8, 9, 10, 11, 12, 13, 14, 15];

/// The exception of a signal, as Windows would describe it.
fn describe(sig: i32, address: u64, m: &MContext) -> (Record, Context) {
    let ss = &m.ss;
    let mut c = Context([0; 0x4d0]);
    for (i, g) in WIN_ORDER.into_iter().enumerate() {
        c.set_gpr(i, ss.g[g]);
    }
    c.set_rip(ss.rip);
    c.0[0x44..0x48].copy_from_slice(&(ss.rflags as u32).to_le_bytes());
    c.0[0x30..0x34].copy_from_slice(&0x10000fu32.to_le_bytes());
    c.0[0x34..0x38].copy_from_slice(&m.fs[32..36]);
    for x in 0..16 {
        c.set_xmm(x, m.fs[168 + 16 * x..].as_ptr());
    }
    // SIGILL: an illegal instruction (the console's AMD-only ones are
    // emulated by a vectored handler, as under Wine); else an access violation.
    let (code, count) = match sig {
        4 => (ILLEGAL_INSTRUCTION, 0),
        5 => (BREAKPOINT, 1),
        _ => (ACCESS_VIOLATION, 2),
    };
    let mut info = [0; 15];
    if count == 2 {
        info[0] = u64::from(m.err & 2 != 0);
        info[1] = address;
    }
    (Record { code, flags: 0, record: 0, address: ss.rip, count, info }, c)
}

extern "C" fn on_signal(sig: i32, info: *mut SigInfo, uc: *mut UContext) {
    // SAFETY: the kernel's signal information and context.
    unsafe {
        let m = &mut *(*uc).mcontext;
        let address = (*info).addr;
        let inside = in_pe_world(m.ss.rip);
        // SIGTRAP: an `int3` (titles assert with it); Windows reports it at the
        // instruction, so the context's rip goes back over it.
        if inside && sig == 5 && m.ss.rip > 0 && *((m.ss.rip - 1) as *const u8) == 0xcc {
            m.ss.rip -= 1;
        }
        let (mut rec, mut c) = describe(sig, address as u64, m);
        // Our own handlers first ([`Vectored::in_signal`]): the guards of
        // silica-gpu take most faults, and return from here.
        if !REPORTING.with(|r| r.get()) {
            let (handlers, n) = vectored();
            for h in handlers[..n].iter().filter(|h| h.in_signal()) {
                if h.run(&mut rec, &mut c) {
                    for (i, g) in WIN_ORDER.into_iter().enumerate() {
                        m.ss.g[g] = c.gpr(i);
                    }
                    m.ss.rip = c.rip();
                    m.ss.rflags = u64::from(u32::from_le_bytes(c.0[0x44..0x48].try_into().unwrap()));
                    return;
                }
            }
        }
        if !inside {
            report_outside(&m.ss, address);
            let dfl = SigAction { handler: 0, mask: 0, flags: 0 };
            sigaction(sig, &dfl, std::ptr::null_mut());
            return;
        }
        FAULTS.fetch_add(1, Relaxed);
        let ss = &mut m.ss;
        let sp = (ss.g[7] - 0x100 - size_of::<Context>() as u64 - size_of::<Record>() as u64) & !15;
        let at = sp as *mut Context;
        let rec_at = (sp + size_of::<Context>() as u64) as *mut Record;
        at.write(c);
        rec_at.write(rec);
        ss.g[7] = sp - 8;
        ss.g[4] = rec_at as u64; // rdi
        ss.g[5] = at as u64; // rsi
        ss.rip = fault_entry as *const () as u64;
    }
}

/// `SILICA_STEP_OVER=<hex offset>[,...]`, offsets into the executable, as
/// the loader takes them under Wine: the title's `int3` there is stepped
/// over and the thread goes on behind it (a "soft" assert whose code skips
/// the work it guards). Off unless set; each step is logged once per place.
static STEP_OVER: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();

unsafe extern "win64" fn step_over(pointers: *mut [usize; 2]) -> i32 {
    // SAFETY: the dispatcher's record and context.
    let (rec, ctx) = unsafe { (&*((*pointers)[0] as *const Record), &mut *((*pointers)[1] as *mut Context)) };
    if rec.code != BREAKPOINT {
        return 0;
    }
    let Some(exe) = image::modules().find(|m| m.name.to_ascii_lowercase().ends_with(".exe")) else { return 0 };
    let at = (ctx.rip() as usize).wrapping_sub(exe.base);
    if !STEP_OVER.get().is_some_and(|l| l.contains(&at)) {
        return 0;
    }
    static SEEN: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&at) {
        eprintln!("silica-mac: stepped over the title's int3 at +{at:#x} (SILICA_STEP_OVER)");
        seen.push(at);
    }
    ctx.set_rip(ctx.rip() + 1);
    -1
}

/// Registers [`step_over`] when `SILICA_STEP_OVER` lists places.
pub fn install_step_over() {
    let list: Vec<usize> = std::env::var("SILICA_STEP_OVER")
        .unwrap_or_default()
        .split(',')
        .filter_map(|s| usize::from_str_radix(s.trim().trim_start_matches("0x").trim_start_matches('+'), 16).ok())
        .collect();
    if !list.is_empty() {
        let _ = STEP_OVER.set(list);
        add_vectored(false, step_over as *const () as usize);
    }
}

/// Installs the fault handler; install `silica_os::fault` handlers after it, so they run first.
pub fn install() {
    let act = SigAction { handler: on_signal as *const () as usize, mask: 0, flags: 0x40 | 0x10 }; // SA_SIGINFO | SA_NODEFER
    for sig in [4, 5, 10, 11] {
        // SAFETY: our handler for faults in the images.
        unsafe { sigaction(sig, &act, std::ptr::null_mut()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use silica_os::mem::{self, Protect};

    static GUARDED: AtomicUsize = AtomicUsize::new(0);
    static TAKEN: AtomicUsize = AtomicUsize::new(0);

    /// As silica-gpu's `on_write`: opens the block a write faulted on.
    unsafe extern "C" fn open(pointers: *mut [usize; 2]) -> i32 {
        // SAFETY: the dispatcher's record.
        let rec = unsafe { &*((*pointers)[0] as *const Record) };
        let base = GUARDED.load(Relaxed);
        let at = rec.info[1] as usize;
        if rec.code != ACCESS_VIOLATION || rec.info[0] != 1 || !(base..base + mem::GRANULE).contains(&at) {
            return 0;
        }
        TAKEN.fetch_add(1, Relaxed);
        // SAFETY: the test's own block.
        unsafe { mem::protect(base, mem::GRANULE, Protect::READ_WRITE) };
        -1
    }

    #[test]
    fn our_own_handler_takes_a_write_of_our_own_code() {
        install();
        // SAFETY: a block of the test's own, guarded and written once.
        unsafe {
            let a = mem::allocate(0, mem::GRANULE, Protect::READ_WRITE);
            GUARDED.store(a as usize, Relaxed);
            let id = add_native(true, open as *const () as usize);
            mem::protect(a as usize, mem::GRANULE, Protect::READ);
            std::ptr::write_volatile(a.add(8), 7);
            assert_eq!((TAKEN.load(Relaxed), *a.add(8)), (1, 7));
            assert!(remove_vectored(id));
            mem::release(a as usize, mem::GRANULE);
        }
    }

    #[test]
    fn the_reports_read_only_what_is_mapped() {
        let word = 0x1234usize;
        assert_eq!(peek(&word as *const usize as usize), Some(0x1234));
        assert_eq!(peek(0), None);
        assert_eq!(peek(0x37e1_ba0f_48d1_2950), None);
    }
}
