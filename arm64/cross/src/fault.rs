//! Faults: the signals of translated x86-64 code become an x86-64 exception with that code's registers, and those of
//! guarded memory are answered in place.
//!
//! A signal in translated code comes in the middle of the framework's work. `determine_action` says whose it is, puts the
//! registers right for the x86-64 instruction it belongs to, and `convert_to_x86_context` names that instruction, its
//! flags and the exception. The handler then has the thread leave x86-64 code as it does for a call of ours, with
//! [`crate::cpu::FAULT`] as the reason: the exception is dealt with on the thread's own stack, not in the handler.

use crate::cpu::{Cpu, SIGNAL_STACK};
use crate::framework::{self, get};
use crate::locked;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// A fault on memory, before anyone has answered it. As `silica_os::fault::Fault`.
#[derive(Clone, Copy, Debug)]
pub struct Fault {
    pub address: usize,
    /// A write (else a read).
    pub write: bool,
    /// The ARM64 instruction, ours or a translated one.
    pub pc: usize,
}
/// Answers a fault: true to try the access again. Runs in a signal handler.
pub type Hook = fn(&Fault) -> bool;
static HOOKS: [AtomicUsize; 16] = [const { AtomicUsize::new(0) }; 16];

/// Adds a hook for faults of any code, x86-64 or ours; they run in the order added. False when there are too many.
pub fn add_fault_hook(hook: Hook) -> bool {
    HOOKS.iter().any(|slot| slot.compare_exchange(0, hook as usize, Relaxed, Relaxed).is_ok())
}
pub fn remove_fault_hook(hook: Hook) {
    for slot in &HOOKS {
        let _ = slot.compare_exchange(hook as usize, 0, Relaxed, Relaxed);
    }
}

/// What x86-64 code did wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Read,
    Write,
    Execute,
    /// An access no address can be given for: not canonical, or a privileged instruction.
    Protection,
    Illegal,
    DivideByZero,
    Overflow,
    Breakpoint,
    /// A locked instruction whose operand crosses 16 bytes, and that [`crate::locked`] does not know.
    Alignment,
    Other(i32, u64),
}

/// An exception of x86-64 code; its registers are in the thread's [`Cpu`].
#[derive(Clone, Copy, Debug)]
pub struct Exception {
    pub cause: Cause,
    pub address: u64,
    /// The instruction, and the flags before it.
    pub rip: u64,
    pub rflags: u64,
}
impl Exception {
    pub(crate) const NONE: Self = Exception { cause: Cause::Illegal, address: 0, rip: 0, rflags: 0 };
}

/// Deals with an exception: gives where to go on, with the registers it leaves in the [`Cpu`].
pub type Dispatch = fn(*mut Cpu, Exception) -> u64;
static DISPATCH: OnceLock<Dispatch> = OnceLock::new();
pub fn on_exception(f: Dispatch) {
    let _ = DISPATCH.set(f);
}

/// Served by [`Cpu::run`] as a call of ours when x86-64 code was left for a fault.
pub(crate) unsafe extern "C" fn serve(cpu: *mut Cpu) {
    // SAFETY: the thread's own; the instruction that faulted.
    let e = unsafe { (*cpu).exception };
    if e.cause == Cause::Alignment {
        unsafe {
            let mut r = (*cpu).registers();
            r.rflags = e.rflags;
            if let Some(on) = locked::emulate(e.rip, e.address, &mut r) {
                (*cpu).set_registers(&r);
                (*cpu).resume = on;
                return;
            }
        }
    }
    let Some(f) = DISPATCH.get() else {
        eprintln!("silica-cross: x86-64 code faulted and nobody deals with it: {e:x?}");
        std::process::exit(4);
    };
    let resume = f(cpu, e);
    // SAFETY: as above.
    unsafe { (*cpu).resume = resume };
}

/// What `determine_action` and `convert_to_x86_context` take.
#[repr(C)]
pub struct Event {
    kind: i32,
    code: u64,
    address: u64,
    general: *mut u64,
    vector: *mut u64,
    moved: u64,
}
const BAD_ACCESS: i32 = 1;
const BAD_INSTRUCTION: i32 = 2;
const ARITHMETIC: i32 = 3;
const BREAKPOINT: i32 = 6;

/// What `convert_to_x86_context` fills in. Its registers are the ones the handler leaves in place, so only these count.
#[repr(C)]
struct X86 {
    kind: i32,
    code: u64,
    address: u64,
    general: [u64; 16],
    rip: u64,
    rflags: u64,
    rest: [u8; 0x380],
}
const _: () = assert!(std::mem::offset_of!(X86, rip) == 0x98 && size_of::<X86>() == 0x428);

pub const SIGILL: i32 = 4;
pub const SIGTRAP: i32 = 5;
pub const SIGFPE: i32 = 8;
pub const SIGBUS: i32 = 10;
pub const SIGSEGV: i32 = 11;
const SIGNALS: [i32; 5] = [SIGILL, SIGTRAP, SIGFPE, SIGBUS, SIGSEGV];

#[repr(C)]
#[derive(Clone, Copy)]
struct SigAction {
    handler: usize,
    mask: u32,
    flags: i32,
}
#[repr(C)]
struct SigStack {
    at: usize,
    size: usize,
    flags: i32,
}
unsafe extern "C" {
    fn sigaction(signal: i32, new: *const SigAction, old: *mut SigAction) -> i32;
    fn sigaltstack(new: *const SigStack, old: *mut SigStack) -> i32;
    fn silica_cross_fault();
}
static PREVIOUS: OnceLock<[SigAction; SIGNALS.len()]> = OnceLock::new();

/// The calling thread's signals run on `[at, at + SIGNAL_STACK)`; 0 for the thread's own stack again.
///
/// # Safety
/// The memory stays until this is called with 0.
pub(crate) unsafe fn signal_stack(at: usize) {
    const SS_DISABLE: i32 = 4;
    let s = SigStack { at, size: SIGNAL_STACK, flags: if at == 0 { SS_DISABLE } else { 0 } };
    // SAFETY: the caller's memory.
    unsafe { sigaltstack(&s, std::ptr::null_mut()) };
}

pub(crate) fn handle() {
    PREVIOUS.get_or_init(|| {
        SIGNALS.map(|s| {
            let mut old = SigAction { handler: 0, mask: 0, flags: 0 };
            // SAFETY: reads the action there is.
            unsafe { sigaction(s, std::ptr::null(), &mut old) };
            old
        })
    });
    // SA_SIGINFO, SA_ONSTACK: translated code runs with its context's address as stack pointer.
    let ours = SigAction { handler: on_signal as *const () as usize, mask: 0, flags: 0x40 | 1 };
    for s in SIGNALS {
        // SAFETY: a handler of this signature.
        unsafe { sigaction(s, &ours, std::ptr::null_mut()) };
    }
}

// Words of the thread's state behind `uc_mcontext`: the exception's (far, esr), x0..x30, sp, pc, then the vector state.
const X: usize = 2;
const SP: usize = X + 31;
const PC: usize = X + 32;
const VECTOR: usize = 0x120 / 8;

/// The memory access `esr` describes (a data abort): whether it wrote, whether it was not aligned.
fn data_abort(esr: u32) -> Option<(bool, bool)> {
    matches!(esr >> 26, 0x24 | 0x25).then_some((esr & 1 << 6 != 0, esr & 0x3f == 0x21))
}

extern "C" fn on_signal(signal: i32, info: *const u8, context: *mut u8) {
    // SAFETY: the system's records: `si_addr`, the thread's state behind `uc_mcontext`; our own context of the framework.
    unsafe {
        let state = *(context.add(48) as *const *mut u64);
        let esr = *state.add(1) as u32;
        let abort = if matches!(signal, SIGSEGV | SIGBUS) { data_abort(esr) } else { None };
        let address = if abort.is_some() { *state } else { *(info.add(24) as *const u64) };
        if let Some((write, false)) = abort {
            let fault = Fault { address: address as usize, write, pc: *state.add(PC) as usize };
            for slot in &HOOKS {
                let f = slot.load(Relaxed);
                // SAFETY: only `Hook`s are stored.
                if f != 0 && std::mem::transmute::<usize, Hook>(f)(&fault) {
                    return;
                }
            }
        }
        let cpu = Cpu::now();
        if !cpu.is_null() && in_x86(&mut *cpu, signal, abort, address, state) {
            return;
        }
        outside(signal, address, state, cpu);
        let i = SIGNALS.iter().position(|&s| s == signal).unwrap_or(0);
        sigaction(signal, &PREVIOUS.get().expect("set before the handler")[i], std::ptr::null_mut());
    }
}

/// Takes a signal of translated code: true when the thread may go on, there or in [`serve`].
///
/// # Safety
/// In the signal's handler, with its thread's state.
unsafe fn in_x86(cpu: &mut Cpu, signal: i32, abort: Option<(bool, bool)>, address: u64, state: *mut u64) -> bool {
    // SAFETY: the caller's state; the context as the framework lays it out.
    unsafe {
        let words = cpu.context as *mut u64;
        // The framework predicts returns with a stack of 1,024 addresses for each thread (`x21`, its lowest and highest
        // entry at 0x130 and 0x138). A deeper call runs into its guard page: the predictions are dropped, as the
        // framework itself does with a stack it does not make larger.
        let (low, high) = (*words.add(0x130 / 8), *words.add(0x138 / 8));
        if (low - 0x1000..low).contains(&address) && *state.add(X + 21) == address + 16 {
            *state.add(X + 21) = high;
            return true;
        }
        let unaligned = abort.is_some_and(|a| a.1);
        let (kind, code, address) = match signal {
            SIGILL => (BAD_INSTRUCTION, 1, address),
            SIGTRAP => (BREAKPOINT, 1, *state.add(PC)),
            SIGFPE => (ARITHMETIC, 0, 0),
            SIGBUS => (BAD_ACCESS, if unaligned { 0x101 } else { 2 }, address),
            _ => (BAD_ACCESS, 1, address),
        };
        let mut event = Event { kind, code, address, general: state.add(X), vector: state.add(VECTOR), moved: 0 };
        let f = get();
        match (f.determine_action)(cpu.thread, cpu.context, &mut event) {
            1 => {}
            2 | 3 => return true,
            _ => return false,
        }
        let mut x86: X86 = std::mem::zeroed();
        (f.convert_to_x86)(cpu.thread, cpu.context, &event, (&raw mut x86).cast());
        cpu.exception = Exception {
            cause: match (x86.kind, x86.code) {
                (BAD_ACCESS, 0xd) => Cause::Protection,
                (BAD_ACCESS, _) if unaligned => Cause::Alignment,
                (BAD_ACCESS, _) => match abort {
                    Some((true, _)) => Cause::Write,
                    Some(_) => Cause::Read,
                    None => Cause::Execute,
                },
                (BAD_INSTRUCTION, _) => Cause::Illegal,
                (ARITHMETIC, 1) => Cause::DivideByZero,
                (ARITHMETIC, 2) => Cause::Overflow,
                (BREAKPOINT, _) => Cause::Breakpoint,
                (kind, code) => Cause::Other(kind, code),
            },
            address: x86.address,
            rip: x86.rip,
            rflags: x86.rflags,
        };
        // Out of x86-64 code, as the framework does it itself for a function of ours: the stack pointer `x86_call` was
        // entered with, `x18` as it was, the mark at 0x2d4 cleared. The x86-64 registers are still in theirs.
        *state.add(X + 16) = x86.rip;
        *state.add(X + 18) = *words.add(0x168 / 8);
        *state.add(SP) = *words.add(0x160 / 8);
        *state.add(PC) = silica_cross_fault as *const () as u64;
        *words.add(0x180 / 8) = 0;
        *cpu.context.add(0x2d4) = 0;
        true
    }
}

/// A fault of our own code that nobody answered: says where, before the program ends with it.
unsafe fn outside(signal: i32, address: u64, state: *const u64, cpu: *mut Cpu) {
    // SAFETY: the caller's state.
    unsafe {
        let (pc, back) = (*state.add(PC), *state.add(X + 30));
        eprintln!(
            "silica-cross: signal {signal} outside x86-64 code at {} (from {}), address {address:#x}",
            framework::name(pc as usize),
            framework::name(back as usize)
        );
        if !cpu.is_null() {
            eprintln!("silica-cross:   the last function x86-64 code called returns to {:#x}", (*cpu).caller());
        }
    }
}
