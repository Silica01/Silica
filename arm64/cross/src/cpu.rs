//! A thread's x86-64 processor: the framework's context, a stack of its own for x86-64 code, and the loop that serves
//! that code's calls of our functions.

use crate::fault::{self, Exception};
use crate::framework::{
    self, General, PRIVATE_ANON, get, mmap, mprotect, munmap, pthread_mach_thread_np, pthread_self, silica_cross_enter, silica_cross_leave,
    silica_cross_serve,
};
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::{Relaxed, Release}};
use std::sync::{Mutex, OnceLock};

pub const RAX: usize = 0;
pub const RSP: usize = 4;

/// A function of ours that x86-64 code may call, and its adapter ([`crate::host_fn!`]).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Entry {
    pub function: *const (),
    pub adapter: unsafe extern "C" fn(*mut Cpu),
}
// SAFETY: addresses of code.
unsafe impl Sync for Entry {}
unsafe impl Send for Entry {}

/// How x86-64 code was left, and the modes it runs with.
#[repr(C)]
pub struct Left {
    target: u64,
    /// Not 0: a call whose return address is still to be pushed.
    push: u64,
    back: u64,
    /// 1 an address of ours, 2 a system call, 3 a fault ([`fault::serve`]).
    kind: u64,
    /// Its rounding and denormal modes (`mxcsr`), as the Mac's `FPCR`: read as it is entered, written as it is left.
    modes: u64,
    /// The thread's, for the adapters called without leaving ([`short`]).
    cpu: *mut Cpu,
}

/// What `silica_cross_boundary` reads: the lowest address, the span, then 64 places of a function and its adapter.
#[unsafe(no_mangle)]
static silica_cross_short: [AtomicUsize; 2 + 2 * SHORT] = [const { AtomicUsize::new(0) }; 2 + 2 * SHORT];
const SHORT: usize = 64;

/// The functions at these addresses are called by the short way from now on: x86-64 code is not left, no state is kept
/// for an unwinder, and they run with that code's modes: its NaNs are negative and, where it says so, numbers next to 0
/// are 0. For small functions that are called by the million, take at most four arguments, all in registers, call no
/// x86-64 code, raise nothing and give the same result with these modes. Once, after [`crate::start`].
pub fn short(functions: &[usize]) {
    assert!(functions.len() <= SHORT / 2 && silica_cross_short[1].load(Relaxed) == 0, "the short way: at most 32, once");
    let (mut low, mut high) = (usize::MAX, 0);
    for &f in functions {
        let adapter = adapter(f as u64).expect("a function with an adapter");
        // The boundary's own way to a place: bits 2 to 7, then the next free one.
        let mut i = f >> 2 & (SHORT - 1);
        while ![0, f].contains(&silica_cross_short[2 + 2 * i].load(Relaxed)) {
            i = (i + 1) & (SHORT - 1);
        }
        silica_cross_short[3 + 2 * i].store(adapter as usize, Relaxed);
        silica_cross_short[2 + 2 * i].store(f, Release);
        (low, high) = (low.min(f), high.max(f + 1));
    }
    silica_cross_short[0].store(low, Release);
    silica_cross_short[1].store(high.saturating_sub(low), Release);
}

/// The functions by address: open addressing, at most half full, so that most are found at the first look.
struct Table {
    slots: Box<[(u64, Option<unsafe extern "C" fn(*mut Cpu)>)]>,
    mask: usize,
}
static TABLE: OnceLock<Table> = OnceLock::new();

fn place(at: u64) -> usize {
    ((at >> 2).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as usize
}

pub fn list(entries: &[Entry]) -> Result<(), String> {
    let size = (entries.len() * 2 + 1).next_power_of_two();
    let mut slots = vec![(0u64, None); size].into_boxed_slice();
    for e in entries {
        let at = e.function as u64;
        let mut i = place(at) & (size - 1);
        while slots[i].0 != 0 {
            if slots[i].0 == at {
                return Err(format!("two functions share the address {at:#x}: their adapters cannot be told apart"));
            }
            i = (i + 1) & (size - 1);
        }
        slots[i] = (at, Some(e.adapter));
    }
    let _ = TABLE.set(Table { slots, mask: size - 1 });
    Ok(())
}

fn adapter(at: u64) -> Option<unsafe extern "C" fn(*mut Cpu)> {
    let t = TABLE.get()?;
    let mut i = place(at) & t.mask;
    loop {
        match t.slots[i] {
            (0, _) => return None,
            (a, f) if a == at => return f,
            _ => i = (i + 1) & t.mask,
        }
    }
}

/// Whether x86-64 code may call `at`, an address of our library: it has an adapter, or needs none of its own.
pub fn callable(at: usize) -> bool {
    adapter(at as u64).is_some() || framework::is_any(at as u64)
}

/// Addresses nobody can touch, that mean something when x86-64 code goes there: the first is the return from a call of
/// ours, the others are imports without a function.
const MARKS: usize = 1 << 20;
static MARKED: AtomicUsize = AtomicUsize::new(0);
static UNRESOLVED: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn marks() -> (usize, usize) {
    if MARKED.load(Relaxed) == 0 {
        // SAFETY: fresh address space without access.
        MARKED.store(unsafe { mmap(std::ptr::null_mut(), MARKS, 0, PRIVATE_ANON, -1, 0) } as usize, Relaxed);
    }
    (MARKED.load(Relaxed), MARKS)
}

/// An address for an import nobody provides: a call of it names `what` and ends the program.
pub fn unresolved(what: String) -> usize {
    let mut all = UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner());
    all.push(what);
    assert!(all.len() < MARKS / 16, "too many unresolved imports");
    marks().0 + 16 * all.len()
}

static TEB: OnceLock<fn() -> usize> = OnceLock::new();
pub fn set_teb(f: fn() -> usize) {
    let _ = TEB.set(f);
}

/// A thread's stack for x86-64 code, at least; untouched pages take no memory.
const STACK: usize = 8 << 20;
const GUARD: usize = 0x4000;
/// The stack its signals run on, above that one.
pub(crate) const SIGNAL_STACK: usize = 64 << 10;
/// Where it is, and its size.
struct Stack(usize, usize);
impl Drop for Stack {
    fn drop(&mut self) {
        // SAFETY: the thread ends: no x86-64 code of its runs any more, and its signals leave this memory first.
        unsafe {
            fault::signal_stack(0);
            munmap(self.0 as *mut _, self.1 + SIGNAL_STACK)
        };
    }
}

/// One run of x86-64 code: from a call of ours to its return. A function of ours that x86-64 code called may start
/// another; all of a thread's lie on one x86-64 stack, the newest lowest.
struct Activation {
    before: *mut Activation,
    /// The stack pointer as it began: its frames are below, those of the ones before it above.
    entry: u64,
    /// The stack pointer of the x86-64 code that waits for it, at that code's return address.
    waiting: u64,
    /// Not null: what is behind it in place of that code ([`Cpu::behind`]).
    behind: *const u8,
    /// Where it was as it called one of our functions, for [`Cpu::resume`].
    saved: [u64; 21],
}

/// What an unwinder finds behind the return from a run of x86-64 code.
pub enum Behind {
    /// x86-64 code that called a function of ours: the address of its return address.
    Call(u64),
    /// What [`Cpu::with_behind`] was given.
    Given(*const u8),
    /// Nothing: the thread's first.
    Nothing,
}

/// The registers of x86-64 code: `rax rcx rdx rbx rsp rbp rsi rdi r8` to `r15`, `xmm0` to `xmm15`.
#[derive(Clone, Copy)]
pub struct Registers {
    pub general: [u64; 16],
    pub vector: [[u64; 2]; 16],
    pub rflags: u64,
    pub mxcsr: u32,
}

pub struct Cpu {
    pub(crate) context: *mut u8,
    pub(crate) thread: u32,
    general: *mut u64,
    vector: *mut u64,
    modes: u64,
    /// The newest.
    activation: *mut Activation,
    /// The next one's.
    behind: *const u8,
    /// Where x86-64 code goes on after an exception.
    pub(crate) resume: u64,
    pub(crate) exception: Exception,
    /// The function [`any`] is to call.
    any: u64,
}
static CPUS: AtomicUsize = AtomicUsize::new(0);
static CROSSINGS: AtomicU64 = AtomicU64::new(0);

/// Threads that have one now.
pub fn cpus() -> usize {
    CPUS.load(Relaxed)
}
/// Calls of our functions by x86-64 code, of the threads that have ended.
pub fn crossings() -> u64 {
    CROSSINGS.load(Relaxed)
}

/// Frees a thread's processor as the thread ends.
struct Owner(*mut Cpu);
impl Drop for Owner {
    fn drop(&mut self) {
        CURRENT.with(|c| c.set(std::ptr::null_mut()));
        CPUS.fetch_sub(1, Relaxed);
        CROSSINGS.fetch_add(SERVED.with(Cell::get), Relaxed);
        // SAFETY: made by `attach`; nothing of this thread uses it any more.
        unsafe {
            let cpu = Box::from_raw(self.0);
            (get().free_context)(cpu.thread, cpu.context);
        }
    }
}

thread_local! {
    static CURRENT: Cell<*mut Cpu> = const { Cell::new(std::ptr::null_mut()) };
    static SERVED: Cell<u64> = const { Cell::new(0) };
    static WANTED: Cell<usize> = const { Cell::new(0) };
    static STACK_OF: std::cell::OnceCell<Stack> = const { std::cell::OnceCell::new() };
    static OWNER: std::cell::OnceCell<Owner> = const { std::cell::OnceCell::new() };
}

/// The calling thread's x86-64 code is to have `size` bytes of stack: before its first use, and only for more than usual.
pub fn want_stack(size: usize) {
    WANTED.with(|w| w.set(size));
}

/// The calling thread's stack for x86-64 code, lowest and one past the highest address: what its TEB names.
pub fn stack_bounds() -> (usize, usize) {
    let (low, size) = STACK_OF.with(|s| {
        let s = s.get_or_init(|| {
            let size = WANTED.with(Cell::get).next_multiple_of(1 << 20).max(STACK);
            // SAFETY: fresh memory; its lowest page is taken away, so that an overflow faults.
            unsafe {
                let at = mmap(std::ptr::null_mut(), size + SIGNAL_STACK, 3, PRIVATE_ANON, -1, 0);
                assert!(at as isize != -1, "no memory for a stack of x86-64 code");
                mprotect(at, GUARD, 0);
                fault::signal_stack(at as usize + size);
                Stack(at as usize, size)
            }
        });
        (s.0, s.1)
    });
    (low + GUARD, low + size)
}

impl Cpu {
    /// The calling thread's, null when it has none.
    pub(crate) fn now() -> *mut Cpu {
        CURRENT.with(Cell::get)
    }

    /// The calling thread's, made at its first use.
    pub fn current() -> *mut Cpu {
        let cpu = CURRENT.with(Cell::get);
        if cpu.is_null() { Self::attach() } else { cpu }
    }

    #[cold]
    fn attach() -> *mut Cpu {
        let f = get();
        let (_, high) = stack_bounds();
        let teb = TEB.get().map_or(0, |t| t()) as u64;
        // SAFETY: the framework's own steps for a new thread, in its order.
        let cpu = unsafe {
            let refused = (f.thread_mode)(1);
            assert!(refused == 0, "macOS refuses this thread the x86-64 mode ({refused})");
            let thread = pthread_mach_thread_np(pthread_self());
            let context = (f.create_context)(thread);
            assert!(!context.is_null(), "no context for x86-64 code");
            let mut registers = [0; 16];
            registers[RSP] = high as u64 - 0x100;
            let state = General {
                registers,
                rflags: 0x202,
                selectors: [0x0b, 0x03, 0x0b, 0x0b],
                unknown: 0,
                fs_base: 0,
                gs_base: teb,
                spare: [0; 4],
            };
            (f.set_general)(context, &state);
            // What the framework sets itself: x86's rules for NaN where the processor has them (a flag of the context).
            let modes = if *context.add(0xf6) & 2 != 0 { 6 } else { 0 };
            Box::into_raw(Box::new(Cpu {
                context,
                thread,
                general: (f.general)(context),
                vector: (f.vector)(context),
                modes,
                activation: std::ptr::null_mut(),
                behind: std::ptr::null(),
                resume: 0,
                exception: Exception::NONE,
                any: 0,
            }))
        };
        CPUS.fetch_add(1, Relaxed);
        CURRENT.with(|c| c.set(cpu));
        OWNER.with(|o| {
            let _ = o.set(Owner(cpu));
        });
        cpu
    }

    /// `rax rcx rdx rbx rsp rbp rsi rdi r8` to `r15`.
    pub fn general(&self) -> *mut u64 {
        self.general
    }
    /// `xmm<n>`, as two halves.
    pub fn vector(&self, n: usize) -> *mut u64 {
        // SAFETY: 16 registers of 16 bytes in the context.
        unsafe { self.vector.add(2 * n) }
    }

    /// Runs the function at `rip` until it returns: its arguments are in place, the free 32 bytes at `rsp`. Calls it
    /// makes of our functions are served here, and those may come back in: each has then left x86-64 code. `waiting`:
    /// the stack pointer before the arguments.
    ///
    /// # Safety
    /// As [`crate::TitleFn::call`].
    pub(crate) unsafe fn run(cpu: *mut Cpu, mut rip: u64, waiting: u64) {
        let done = done();
        // SAFETY: the thread's own stack and context.
        unsafe {
            let (thread, context) = ((*cpu).thread, (*cpu).context);
            let rsp = (*cpu).general.add(RSP);
            let push = |rsp: *mut u64, v: u64| {
                *rsp -= 8;
                *(*rsp as *mut u64) = v;
            };
            let mut activation = Activation {
                before: (*cpu).activation,
                entry: *rsp,
                waiting,
                behind: std::mem::replace(&mut (*cpu).behind, std::ptr::null()),
                saved: [0; 21],
            };
            let activation = &raw mut activation;
            (*cpu).activation = activation;
            push(rsp, done);
            loop {
                if !framework::is_host(rip) {
                    let mut left = Left { target: 0, push: 0, back: 0, kind: 0, modes: (*cpu).modes, cpu };
                    silica_cross_enter(thread, context, rip, &mut left);
                    (*cpu).modes = left.modes;
                    match left.kind {
                        1 => {
                            rip = left.target;
                            if left.push != 0 {
                                push(rsp, left.back);
                            }
                        }
                        // Returned or left from deeper ([`Cpu::resume`]): both go on where `resume` says.
                        3 => {
                            silica_cross_serve(fault::serve, cpu, &raw mut (*activation).saved);
                            rip = (*cpu).resume;
                            continue;
                        }
                        _ => {
                            eprintln!("silica-cross: x86-64 code made a system call: {:#x} {:#x} {:#x}", left.target, left.push, left.back);
                            std::process::abort();
                        }
                    }
                }
                if rip == done {
                    (*cpu).activation = (*activation).before;
                    (*cpu).behind = (*activation).behind;
                    return;
                }
                // An address of ours, called or jumped to: its return address is on the stack.
                let f = match adapter(rip) {
                    Some(f) => f,
                    None if framework::is_any(rip) => {
                        (*cpu).any = rip;
                        any
                    }
                    None => not_ours(rip, *(*rsp as *const u64)),
                };
                SERVED.with(|s| s.set(s.get() + 1));
                if silica_cross_serve(f, cpu, &raw mut (*activation).saved) != 0 {
                    rip = (*cpu).resume;
                    continue;
                }
                rip = *(*rsp as *const u64);
                *rsp += 8;
            }
        }
    }

    /// Calls `f`; behind the x86-64 code it runs directly an unwinder finds `behind`.
    ///
    /// # Safety
    /// `cpu` is the calling thread's; no reference to it is held over the call.
    pub unsafe fn with_behind<R>(cpu: *mut Cpu, behind: *const u8, f: impl FnOnce() -> R) -> R {
        // SAFETY: the thread's own.
        unsafe {
            let before = std::mem::replace(&mut (*cpu).behind, behind);
            let result = f();
            (*cpu).behind = before;
            result
        }
    }

    /// What is behind the return address [`done`], which an unwinder has taken off the stack; `rsp` is behind it.
    pub fn behind(&self, rsp: u64) -> Behind {
        let mut a = self.activation;
        // SAFETY: the runs of this thread that have not returned.
        unsafe {
            while !a.is_null() {
                if (*a).entry == rsp {
                    return match ((*a).behind.is_null(), (*a).before.is_null()) {
                        (false, _) => Behind::Given((*a).behind),
                        (true, false) => Behind::Call((*a).waiting),
                        (true, true) => Behind::Nothing,
                    };
                }
                a = (*a).before;
            }
        }
        Behind::Nothing
    }

    /// Goes on with x86-64 code at `rip`, with the registers set ([`Cpu::set_registers`]). The runs whose frames all lie
    /// below `rsp` are over: our functions among them do not return, and nothing of theirs is dropped.
    ///
    /// # Safety
    /// In a function of ours that x86-64 code of this thread called, directly or not, or in a [`crate::Dispatch`]; `rsp` and
    /// `rip` belong to a run that has not returned.
    pub unsafe fn resume(cpu: *mut Cpu, rip: u64) -> ! {
        // SAFETY: the caller's contract: each of these runs waits in `silica_cross_serve`.
        unsafe {
            let rsp = *(*cpu).general.add(RSP);
            let mut a = (*cpu).activation;
            while (*a).entry <= rsp && !(*a).before.is_null() {
                a = (*a).before;
            }
            (*cpu).activation = a;
            (*cpu).behind = std::ptr::null();
            (*cpu).resume = rip;
            silica_cross_leave(&raw const (*a).saved)
        }
    }

    /// Runs of x86-64 code of the calling thread that have not returned.
    pub fn depth() -> usize {
        let cpu = Cpu::now();
        // SAFETY: the thread's own.
        std::iter::successors((!cpu.is_null()).then(|| unsafe { (*cpu).activation }), |&a| (!a.is_null()).then(|| unsafe { (*a).before }))
            .filter(|a| !a.is_null())
            .count()
    }

    /// The return address on the stack, in a function of ours that x86-64 code called; 0 when there is none.
    pub fn caller(&self) -> u64 {
        // SAFETY: the thread's own registers and, within its bounds, its stack.
        unsafe {
            let rsp = *self.general.add(RSP) as usize;
            let (low, high) = stack_bounds();
            if (low..high - 8).contains(&rsp) { *(rsp as *const u64) } else { 0 }
        }
    }

    /// The registers as x86-64 code left them.
    pub fn registers(&self) -> Registers {
        // SAFETY: the context's registers.
        unsafe {
            let mut state: General = std::mem::zeroed();
            (get().read_general)(self.context, &mut state);
            Registers { general: state.registers, vector: *self.vector.cast(), rflags: state.rflags, mxcsr: self.mxcsr() }
        }
    }

    /// # Safety
    /// x86-64 code goes on with them.
    pub unsafe fn set_registers(&mut self, r: &Registers) {
        // SAFETY: the context's registers; what is not among them stays.
        unsafe {
            let mut state: General = std::mem::zeroed();
            (get().read_general)(self.context, &mut state);
            state.registers = r.general;
            state.rflags = r.rflags;
            (get().set_general)(self.context, &state);
            *self.vector.cast() = r.vector;
        }
        self.set_mxcsr(r.mxcsr);
    }

    // The two registers' bits: rounding (x86's 1 is down and 2 up, ARM's the other way round), results and operands
    // flushed to zero. Bits 1 and 2 of the FPCR are the rest of x86's rules, where the processor has them.
    fn mxcsr(&self) -> u32 {
        let m = self.modes as u32;
        let rounding = (m >> 23 & 1) | (m >> 22 & 1) << 1;
        0x1f80 | rounding << 13 | (m >> 24 & 1) << 15 | (m & 1) << 6
    }
    fn set_mxcsr(&mut self, v: u32) {
        let rounding = (v >> 14 & 1) | (v >> 13 & 1) << 1;
        let mut m = self.modes as u32 & !(3 << 22 | 1 << 24 | 1);
        m |= rounding << 22 | (v >> 15 & 1) << 24;
        if m & 2 != 0 {
            m |= v >> 6 & 1;
        }
        self.modes = u64::from(m);
    }
}

/// The return address of a run of x86-64 code: ours, and no code.
pub fn done() -> u64 {
    marks().0 as u64
}

/// The adapter of the functions with integer arguments alone.
unsafe extern "C" fn any(cpu: *mut Cpu) {
    // SAFETY: called for a call of the function noted right before.
    unsafe { crate::abi::integers((*cpu).any, cpu) }
}

/// x86-64 code called an address without an adapter: says which, and ends.
#[cold]
fn not_ours(at: u64, back: u64) -> ! {
    let (from, size) = marks();
    let i = (at as usize).wrapping_sub(from);
    if i < size {
        let all = UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner());
        let what = all.get((i / 16).wrapping_sub(1)).cloned().unwrap_or_else(|| format!("{at:#x}"));
        eprintln!("silica-cross: an unresolved import was called: {what} (from {back:#x})");
    } else {
        eprintln!("silica-cross: x86-64 code called {at:#x} of ours, {}, which has no adapter (from {back:#x})", crate::framework::name(at as usize));
    }
    std::process::exit(3);
}
