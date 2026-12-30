//! The crossing between a title's x86-64 code and our ARM64 code, over Apple's CrossArchitecture.framework.
//!
//! - x86-64 code calls a Rust function by its plain address. The framework asks whether an address is the host's;
//!   ours are. [`host_fn!`] in the function's body lists an adapter for it, which moves the arguments from the Windows
//!   x64 convention (`rcx rdx r8 r9`, `xmm0`-`xmm3`, the stack) to Apple's and the result back.
//!   A generic function cannot have one, as a `static` knows nothing of its types: it goes to the section
//!   `__TEXT,__silica_any` and may only take integers and pointers.
//! - Rust calls x86-64 code through [`TitleFn`], never by a bare function pointer.
//! - Each thread that does either has a [`Cpu`]: the framework's context, a stack for x86-64 code, and the TEB as `gs`.
//! - What x86-64 code does wrong comes to [`on_exception`]'s function with that code's registers, after it was left;
//!   [`Cpu::resume`] goes on anywhere on its stack, over the calls of ours in between.
//!
//! The framework's interface is not documented. What is used here was read from the one of GPTK 4.0 beta 4 (its SHA-256
//! is [`FRAMEWORK_SHA256`]) and holds for that one.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod abi;
mod cpu;
mod fault;
mod framework;
mod locked;

pub use abi::{Args, Incoming, TitleFn, give, ours};
pub use cpu::{Behind, Cpu, Entry, Registers, callable, crossings, cpus, done, short, stack_bounds, unresolved, want_stack};
pub use fault::{Cause, Dispatch, Exception, Fault, Hook, add_fault_hook, on_exception, remove_fault_hook};
pub use framework::{invalidate, is_ours, start};

pub const FRAMEWORK_SHA256: &str = "124d02333d0f2dc4c282f6791e7dd0561fd3bd3101ebbdd2863866ba86efe0c9";

/// Lists the adapter of a function x86-64 code may call. The first statement of its body:
/// `host_fn!(name(u32, *mut u8) -> i32);`
///
/// The comment in the `asm!` names the function. Without it LLVM merges functions of equal code: `fn(usize) -> usize`
/// that gives its argument back and `fn()` that does nothing are both a bare `ret` on ARM64. They would share one address
/// with two adapters, of which only one is right.
#[macro_export]
macro_rules! host_fn {
    (@list $($f:ident)::+, $adapter:ident) => {
        const _: () = {
            #[used]
            #[unsafe(link_section = "__DATA,__silica_host")]
            static ENTRY: $crate::Entry = $crate::Entry { function: $($f)::+ as *const (), adapter: $adapter };
        };
        // SAFETY: a comment, no instruction.
        #[allow(unused_unsafe)]
        unsafe {
            ::core::arch::asm!(concat!("// ", module_path!(), " ", stringify!($($f)::+)), options(nomem, nostack, preserves_flags));
        }
    };
    ($($f:ident)::+($($a:ty),* $(,)?) -> !) => {
        #[allow(unused_mut, unused_variables, unused_unsafe)]
        unsafe extern "C" fn silica_adapter(cpu: *mut $crate::Cpu) {
            // SAFETY: called for a call of `$f` by x86-64 code, whose arguments are its own.
            unsafe {
                let mut args = $crate::Incoming::new(cpu);
                $($f)::+($(args.next::<$a>()),*)
            }
        }
        $crate::host_fn!(@list $($f)::+, silica_adapter);
    };
    ($($f:ident)::+($($a:ty),* $(,)?) -> $r:ty) => {
        #[allow(unused_mut, unused_variables, unused_unsafe)]
        unsafe extern "C" fn silica_adapter(cpu: *mut $crate::Cpu) {
            // SAFETY: as above.
            unsafe {
                let mut args = $crate::Incoming::new(cpu);
                let place = args.place::<$r>();
                let result: $r = $($f)::+($(args.next::<$a>()),*);
                $crate::give::<$r>(result, place, cpu);
            }
        }
        $crate::host_fn!(@list $($f)::+, silica_adapter);
    };
    ($($f:ident)::+($($a:ty),* $(,)?)) => { $crate::host_fn!($($f)::+($($a),*) -> ()); };
}
