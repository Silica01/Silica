//! Write and read faults on our own guarded memory: the handlers of fault
//! tracking (`silica-gpu`'s guards, the loader's store patches) without the
//! platform's exception model.
//!
//! Windows: one vectored handler, first in the list, that runs ours on
//! access violations. macOS: a `SIGSEGV`/`SIGBUS` handler that runs ours and
//! otherwise hands the signal to what was installed before (path B's
//! exception dispatcher, or the default: a crash). Under Rosetta the x86
//! page-fault error code tells writes from reads (probe P4); on ARM64 the
//! exception syndrome does.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

/// A fault on memory.
#[derive(Clone, Copy, Debug)]
pub struct Fault {
    /// The address the access touched.
    pub address: usize,
    /// A write (else a read or an instruction fetch).
    pub write: bool,
    /// The faulting instruction.
    pub pc: usize,
}

/// A handler: true when it took the fault (the access is then retried).
pub type Handler = fn(&Fault) -> bool;

const MAX: usize = 16;
static HANDLERS: [AtomicUsize; MAX] = [const { AtomicUsize::new(0) }; MAX];
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Adds `handler`; handlers run in the order added. False when the table is full.
pub fn add(handler: Handler) -> bool {
    install();
    for slot in &HANDLERS {
        if slot.compare_exchange(0, handler as usize, Relaxed, Relaxed).is_ok() {
            return true;
        }
    }
    false
}

/// Takes `handler` out again.
pub fn remove(handler: Handler) {
    for slot in &HANDLERS {
        let _ = slot.compare_exchange(handler as usize, 0, Relaxed, Relaxed);
    }
}

fn run(fault: &Fault) -> bool {
    HANDLERS.iter().any(|slot| match slot.load(Relaxed) {
        0 => false,
        f => {
            // SAFETY: only `Handler`s are stored.
            let handler: Handler = unsafe { std::mem::transmute::<usize, Handler>(f) };
            handler(fault)
        }
    })
}

#[cfg(windows)]
fn install() {
    use windows_sys::Win32::Foundation::EXCEPTION_ACCESS_VIOLATION;
    use windows_sys::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS};
    unsafe extern "system" fn on_exception(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let (record, context) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
        if record.ExceptionCode != EXCEPTION_ACCESS_VIOLATION || record.NumberParameters < 2 {
            return 0;
        }
        let fault = Fault {
            address: record.ExceptionInformation[1],
            write: record.ExceptionInformation[0] == 1,
            pc: context.Rip as usize,
        };
        if run(&fault) { -1 } else { 0 }
    }
    if !INSTALLED.swap(true, Relaxed) {
        // SAFETY: the handler only reads the exception and runs ours.
        unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };
    }
}

#[cfg(target_os = "macos")]
static PREVIOUS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
#[cfg(target_os = "macos")]
static PREVIOUS_FLAGS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

#[cfg(target_os = "macos")]
fn install() {
    use crate::mach::*;
    extern "C" fn on_signal(sig: i32, info: *mut siginfo_t, uc: *mut ucontext_t) {
        // SAFETY: the kernel passes the signal's information and context.
        #[cfg(target_arch = "x86_64")]
        let (address, write, pc) = unsafe {
            let m = &*(*uc).mcontext;
            ((*info).addr as usize, m.es.err & 2 != 0, m.ss.rip as usize)
        };
        // SAFETY: as above. A data abort (class 0x24 or 0x25) says in WnR whether it was a write.
        #[cfg(target_arch = "aarch64")]
        let (address, write, pc) = unsafe {
            let m = &*(*uc).mcontext;
            ((*info).addr as usize, matches!(m.esr >> 26, 0x24 | 0x25) && m.esr & 1 << 6 != 0, m.pc as usize)
        };
        let fault = Fault { address, write, pc };
        if run(&fault) {
            return;
        }
        let i = usize::from(sig == SIGBUS);
        let previous = PREVIOUS[i].load(Relaxed);
        match previous {
            // SIG_DFL or SIG_IGN: the default, by faulting again with it.
            0 | 1 => {
                let act = sigaction_t { handler: 0, mask: 0, flags: 0 };
                // SAFETY: restores the default action for this signal.
                unsafe { sigaction(sig, &act, std::ptr::null_mut()) };
            }
            f if PREVIOUS_FLAGS[i].load(Relaxed) as i32 & SA_SIGINFO != 0 => {
                // SAFETY: what was installed before, called as it asked to be.
                let f: extern "C" fn(i32, *mut siginfo_t, *mut ucontext_t) = unsafe { std::mem::transmute(f) };
                f(sig, info, uc);
            }
            f => {
                // SAFETY: as above, a plain handler.
                let f: extern "C" fn(i32) = unsafe { std::mem::transmute(f) };
                f(sig);
            }
        }
    }
    if INSTALLED.swap(true, Relaxed) {
        return;
    }
    let act = sigaction_t { handler: on_signal as *const () as usize, mask: 0, flags: SA_SIGINFO | SA_NODEFER | SA_ONSTACK };
    for (i, sig) in [SIGSEGV, SIGBUS].into_iter().enumerate() {
        let mut old = sigaction_t { handler: 0, mask: 0, flags: 0 };
        // SAFETY: a handler that only runs ours and chains to the old one.
        unsafe { sigaction(sig, &act, &mut old) };
        PREVIOUS[i].store(old.handler, Relaxed);
        PREVIOUS_FLAGS[i].store(old.flags as usize, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::{self, Protect};
    use std::sync::atomic::AtomicUsize;

    static BASE: AtomicUsize = AtomicUsize::new(0);
    static TAKEN: AtomicUsize = AtomicUsize::new(0);

    fn unguard(f: &Fault) -> bool {
        let base = BASE.load(Relaxed);
        if !f.write || f.address < base || f.address >= base + 4 * mem::GRANULE {
            return false;
        }
        TAKEN.fetch_add(1, Relaxed);
        let block = f.address & !(mem::GRANULE - 1);
        // SAFETY: our own guarded block.
        unsafe { mem::protect(block, mem::GRANULE, Protect::READ_WRITE) }.is_some()
    }

    #[test]
    fn a_write_to_a_guarded_block_is_taken_and_resumes() {
        let _serial = crate::test_lock();
        unsafe {
            let a = mem::allocate(0, 4 * mem::GRANULE, Protect::READ_WRITE);
            BASE.store(a as usize, Relaxed);
            assert!(add(unguard));
            mem::protect(a as usize, 4 * mem::GRANULE, Protect::READ);
            for k in 0..4 {
                std::ptr::write_volatile(a.add(k * mem::GRANULE + 8), k as u8 + 1);
            }
            remove(unguard);
            assert_eq!(TAKEN.load(Relaxed), 4);
            for k in 0..4 {
                assert_eq!(*a.add(k * mem::GRANULE + 8), k as u8 + 1);
            }
            mem::release(a as usize, 4 * mem::GRANULE);
        }
    }
}
