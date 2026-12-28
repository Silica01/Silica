// The ARM64 half of the exceptions: included at the end of the copy of apps/silica-mac/src/seh.rs that build.rs makes,
// which keeps the records, the unwinder, the vectored handlers and the reports. Here is what was assembly and signals:
// raising, faults, the search and the unwinding, over runs of x86-64 code that began in functions of ours.

use silica_cross::{Behind, Cause, Cpu, Exception, Registers, TitleFn, host_fn};

pub const INT_DIVIDE_BY_ZERO: u32 = 0xc000_0094;
pub const INT_OVERFLOW: u32 = 0xc000_0095;
pub const STACK_OVERFLOW: u32 = 0xc000_00fd;
pub const DATATYPE_MISALIGNMENT: u32 = 0x8000_0002;
/// Frames looked at before the stack is taken for damaged.
const FRAMES: usize = 1 << 16;

/// What an unwinder goes on with behind a handler or a catch block, in place of the dispatcher's own frames.
struct Frame {
    context: *const Context,
    /// The scopes of its function that are done: an unwind that a termination handler starts goes on behind it.
    scope: *const u32,
}
static ALL_SCOPES: u32 = 0;

impl Context {
    fn of(r: &Registers) -> Self {
        let mut c = Context([0; 0x4d0]);
        r.general.iter().enumerate().for_each(|(i, &v)| c.set_gpr(i, v));
        r.vector.iter().enumerate().for_each(|(i, v)| c.set_xmm(i, v.as_ptr().cast()));
        c.word(0x30, 0x10_000f);
        c.word(0x34, r.mxcsr);
        c.word(0x118, r.mxcsr);
        c.word(0x44, r.rflags as u32);
        c
    }
    fn word(&mut self, at: usize, v: u32) {
        self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn registers(&self) -> Registers {
        let u32_at = |at: usize| u32::from_le_bytes(self.0[at..at + 4].try_into().unwrap());
        Registers {
            general: std::array::from_fn(|i| self.gpr(i)),
            vector: std::array::from_fn(|i| [self.u64(0x1a0 + 16 * i), self.u64(0x1a8 + 16 * i)]),
            rflags: u64::from(u32_at(0x44)),
            mxcsr: u32_at(0x34),
        }
    }
    /// The registers of the x86-64 code that has just called a function of ours, as after its return.
    fn of_caller(cpu: *const Cpu) -> Self {
        // SAFETY: the calling thread's; its return address is on the stack.
        let mut c = Context::of(&unsafe { (*cpu).registers() });
        c.set_rip(unsafe { (c.rsp() as *const u64).read_unaligned() });
        c.set_rsp(c.rsp() + 8);
        c
    }
}

/// The frame of an exception. After a call to where no code is, only the return address says where it came from.
fn first(c: &mut Context) {
    if c.rip() != silica_cross::done() && !in_pe_world(c.rip()) {
        // SAFETY: the thread's stack; the call has put the address there.
        c.set_rip(unsafe { (c.rsp() as *const u64).read_unaligned() });
        c.set_rsp(c.rsp() + 8);
    }
}

/// Past what is no x86-64 function: a leaf's return address, or the start of a run of x86-64 code, behind which is the
/// code that called us. The scopes that are done of the next frame; `None` at the end of the stack.
fn step(cpu: *const Cpu, c: &mut Context) -> Option<u32> {
    let pc = c.rip();
    if in_pe_world(pc) {
        // SAFETY: the thread's stack: a leaf's return address is on top.
        c.set_rip(unsafe { (c.rsp() as *const u64).read_unaligned() });
        c.set_rsp(c.rsp() + 8);
        return Some(0);
    }
    if pc != silica_cross::done() {
        return None;
    }
    // SAFETY: the calling thread's; what is behind a run is alive as long as the run.
    unsafe {
        match (*cpu).behind(c.rsp()) {
            Behind::Call(at) => {
                c.set_rip((at as *const u64).read_unaligned());
                c.set_rsp(at + 8);
                Some(0)
            }
            Behind::Given(frame) => {
                let frame = &*(frame as *const Frame);
                *c = *frame.context;
                first(c);
                Some(*frame.scope)
            }
            Behind::Nothing => None,
        }
    }
}

fn dispatcher(pc: u64, base: u64, f: &RuntimeFunction, frame: u64, c: *mut Context, (handler, data): (u64, u64), scope: u32) -> Dispatcher {
    Dispatcher {
        control_pc: pc,
        image_base: base,
        function_entry: f as *const _ as u64,
        establisher_frame: frame,
        target_ip: 0,
        context: c,
        handler,
        handler_data: data,
        history: 0,
        scope_index: scope,
        fill: 0,
    }
}

/// Runs the search phase: true when a handler said to continue execution.
///
/// # Safety
/// `rec` and `ctx` describe an exception raised on this thread, whose registers were `ctx`.
pub unsafe fn dispatch(rec: *mut Record, ctx: *mut Context) -> bool {
    let cpu = Cpu::current();
    let behind = Frame { context: ctx, scope: &ALL_SCOPES };
    let behind = (&raw const behind).cast();
    let (handlers, n) = vectored();
    // SAFETY: the caller's record and context; the images' handlers, called as Windows calls them.
    unsafe {
        for h in &handlers[..n] {
            if Cpu::with_behind(cpu, behind, || h.run(rec, ctx)) {
                return true;
            }
        }
        let mut c = *ctx;
        first(&mut c);
        let mut scope = 0;
        for _ in 0..FRAMES {
            let pc = c.rip();
            let Some((f, base)) = lookup(pc) else {
                match step(cpu, &mut c) {
                    Some(s) => scope = s,
                    None => return false,
                }
                continue;
            };
            let (handler, frame) = virtual_unwind(EHANDLER, base, pc, f, &mut c);
            let done = std::mem::take(&mut scope);
            let Some(handler) = handler else { continue };
            let mut d = dispatcher(pc, base, f, frame, &mut c, handler, done);
            let h = Handler::at(handler.0 as usize);
            if Cpu::with_behind(cpu, behind, || h.call((rec, frame, ctx, &raw mut d))) == 0 {
                return true;
            }
        }
    }
    false
}

/// Goes on with x86-64 code as `c` has it.
unsafe fn restore(cpu: *mut Cpu, c: &Context) -> ! {
    // SAFETY: the caller's context, of this thread's stack.
    unsafe {
        (*cpu).set_registers(&c.registers());
        Cpu::resume(cpu, c.rip())
    }
}

/// `RaiseException`.
pub unsafe extern "C" fn raise(code: u32, flags: u32, n: u32, params: *const u64) {
    host_fn!(raise(u32, u32, u32, *const u64));
    RAISES.fetch_add(1, Relaxed);
    let cpu = Cpu::current();
    let mut ctx = Context::of_caller(cpu);
    let count = if params.is_null() { 0 } else { n.min(15) };
    let mut rec = Record { code, flags: flags & NONCONTINUABLE, record: 0, address: ctx.rip(), count, info: [0; 15] };
    for i in 0..count as usize {
        // SAFETY: the caller's `n` parameters.
        rec.info[i] = unsafe { *params.add(i) };
    }
    // SAFETY: an exception raised on this thread.
    unsafe {
        if !dispatch(&mut rec, &mut ctx) {
            unhandled(&rec, &ctx);
        }
        restore(cpu, &ctx)
    }
}

/// `RtlCaptureContext`: the caller's registers, its return address as `rip`.
pub unsafe extern "C" fn capture_context(out: *mut Context) {
    host_fn!(capture_context(*mut Context));
    // SAFETY: the caller's buffer.
    unsafe { *out = Context::of_caller(Cpu::current()) };
}

/// `RtlUnwindEx`: from its caller up to the frame `end_frame`, with the termination handlers of the frames between, then
/// on at `target_ip` there. The frames of the dispatcher that called the caller's handler are ours and are passed over.
pub unsafe extern "C" fn unwind_ex(end_frame: u64, target_ip: u64, rec: *mut Record, retval: u64, _orig: *mut Context, _history: u64) {
    host_fn!(unwind_ex(u64, u64, *mut Record, u64, *mut Context, u64));
    UNWINDS.fetch_add(1, Relaxed);
    let cpu = Cpu::current();
    let mut c = Context::of_caller(cpu);
    let mut local = Record { code: 0xc000_0027, flags: 0, record: 0, address: c.rip(), count: 0, info: [0; 15] };
    let rec = if rec.is_null() { &mut local as *mut Record } else { rec };
    // SAFETY: the caller's record; the frames of this thread's stack, and their images' handlers.
    unsafe {
        (*rec).flags |= UNWINDING | if end_frame == 0 { EXIT_UNWIND } else { 0 };
        let mut scope = 0;
        let mut found = false;
        for _ in 0..FRAMES {
            let pc = c.rip();
            let Some((f, base)) = lookup(pc) else {
                match step(cpu, &mut c) {
                    Some(s) => scope = s,
                    None => break,
                }
                continue;
            };
            let mut next = c;
            let (handler, frame) = virtual_unwind(UHANDLER, base, pc, f, &mut next);
            let done = std::mem::take(&mut scope);
            if end_frame != 0 && frame > end_frame {
                break;
            }
            if frame == end_frame {
                (*rec).flags |= TARGET_UNWIND;
            }
            if let Some(handler) = handler {
                let mut d = dispatcher(pc, base, f, frame, &mut c, handler, done);
                d.target_ip = target_ip;
                let behind = Frame { context: &c, scope: &raw const d.scope_index };
                let h = Handler::at(handler.0 as usize);
                let (c, d) = (&raw mut c, &raw mut d);
                Cpu::with_behind(cpu, (&raw const behind).cast(), || h.call((rec, frame, c, d)));
            }
            if frame == end_frame {
                found = true;
                break;
            }
            c = next;
        }
        if !found {
            eprintln!("silica-arm64: an unwind did not find its target frame {end_frame:#x}: it ended at {}, rsp {:#x}", place(c.rip()), c.rsp());
            std::process::exit(6);
        }
        (*rec).flags &= !(UNWINDING | TARGET_UNWIND);
        c.set_gpr(0, retval);
        c.set_rip(target_ip);
        if (*rec).code == UNWIND_CONSOLIDATE && (*rec).count >= 1 {
            // A C++ catch block, called by the function in the record. It runs below everything there is, because the
            // thrown object lies in the frame that threw; to an unwinder it is called by the target frame.
            let rsp = (*cpu).registers().general[4];
            let mut r = c.registers();
            r.general[4] = rsp;
            (*cpu).set_registers(&r);
            let behind = Frame { context: &c, scope: &ALL_SCOPES };
            let callback = TitleFn::<(*mut Record,), u64>::at((*rec).info[0] as usize);
            let on = Cpu::with_behind(cpu, (&raw const behind).cast(), || callback.call((rec,)));
            c.set_rip(on);
        }
        restore(cpu, &c)
    }
}

/// `RtlUnwind`.
pub unsafe extern "C" fn unwind(frame: u64, ip: u64, rec: *mut Record, retval: u64) {
    host_fn!(unwind(u64, u64, *mut Record, u64));
    // SAFETY: as `unwind_ex`, with this function's caller as its own.
    unsafe { unwind_ex(frame, ip, rec, retval, std::ptr::null_mut(), 0) }
}

/// The addresses of the two, for the import table.
pub fn raise_exception() -> usize {
    raise as *const () as usize
}
pub fn capture() -> usize {
    capture_context as *const () as usize
}

fn place(at: u64) -> String {
    image::module_of(at as usize).map_or_else(|| format!("{at:#x}"), |m| format!("{}+{:#x}", m.name, at as usize - m.base))
}

/// The exception as Windows describes it.
fn describe(e: &Exception) -> (u32, u32, [u64; 2]) {
    match e.cause {
        Cause::Read => (ACCESS_VIOLATION, 2, [0, e.address]),
        Cause::Write => (ACCESS_VIOLATION, 2, [1, e.address]),
        Cause::Execute => (ACCESS_VIOLATION, 2, [8, e.address]),
        Cause::Protection => (ACCESS_VIOLATION, 2, [0, u64::MAX]),
        Cause::Illegal => (ILLEGAL_INSTRUCTION, 0, [0; 2]),
        Cause::DivideByZero => (INT_DIVIDE_BY_ZERO, 0, [0; 2]),
        Cause::Overflow => (INT_OVERFLOW, 0, [0; 2]),
        Cause::Breakpoint => (BREAKPOINT, 1, [0; 2]),
        Cause::Alignment => (DATATYPE_MISALIGNMENT, 0, [0; 2]),
        Cause::Other(kind, code) => {
            eprintln!("silica-arm64: an exception of a kind not known, {kind} {code:#x}, at {}", place(e.rip));
            (ILLEGAL_INSTRUCTION, 0, [0; 2])
        }
    }
}

fn on_exception(cpu: *mut Cpu, mut e: Exception) -> u64 {
    FAULTS.fetch_add(1, Relaxed);
    // An `int3`: Windows reports it at the instruction, whichever side of it the processor stopped on.
    // SAFETY: x86-64 code that has just run.
    if e.cause == Cause::Breakpoint && unsafe { *(e.rip as *const u8) != 0xcc && *((e.rip - 1) as *const u8) == 0xcc } {
        e.rip -= 1;
    }
    let (code, count, info) = describe(&e);
    let mut rec = Record { code, flags: 0, record: 0, address: e.rip, count, info: [0; 15] };
    rec.info[..2].copy_from_slice(&info);
    // SAFETY: the thread's own registers, of the code that faulted.
    unsafe {
        let mut ctx = Context::of(&(*cpu).registers());
        ctx.set_rip(e.rip);
        ctx.word(0x44, e.rflags as u32);
        // The page below its stack: a handler would find no room either.
        let low = silica_cross::stack_bounds().0 as u64;
        if (low - 0x4000..low).contains(&e.address) && matches!(e.cause, Cause::Read | Cause::Write) {
            rec.code = STACK_OVERFLOW;
            unhandled(&rec, &ctx);
        }
        if !dispatch(&mut rec, &mut ctx) {
            unhandled(&rec, &ctx);
        }
        (*cpu).set_registers(&ctx.registers());
        ctx.rip()
    }
}

/// The handlers our own crates asked to have first (silica-gpu's guarded memory), in the signal's handler: for faults of
/// x86-64 code and of ours alike, as stage 1 runs them. The record is all they read; its address is an ARM64 one.
fn in_signal(f: &silica_cross::Fault) -> bool {
    let (handlers, n) = vectored();
    let mut rec = Record { code: ACCESS_VIOLATION, flags: 0, record: 0, address: f.pc as u64, count: 2, info: [0; 15] };
    rec.info[..2].copy_from_slice(&[u64::from(f.write), f.address as u64]);
    let mut ctx = Context([0; 0x4d0]);
    // SAFETY: handlers of ours, with a record of the fault this thread has just had.
    handlers[..n].iter().filter(|h| h.in_signal()).any(|h| unsafe { h.run(&mut rec, &mut ctx) })
}

/// Takes the exceptions of x86-64 code, and lets our own crates add their handlers.
pub fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        silica_cross::on_exception(on_exception);
        silica_cross::add_fault_hook(in_signal);
        let _ = silica_os::exports::VECTORED.set((add_native, remove_vectored));
    });
}
