//! x86-64 code placed at run time: what arm64ec builds (native ARM64 Wine)
//! use where the x86-64 builds have `global_asm!`, since Rust builds no
//! x86-64 code for arm64ec. The title is x86-64 code and calls such
//! routines as its own; a call from them into Rust goes through the Rust
//! function's entry thunk, as the title's calls of our exports do.
//!
//! The bytes come from `tools/macos/x86-blobs.sh` and hold no relocations:
//! each absolute address is a 64-bit placeholder (`0x0BADC0DE........`),
//! written over here.

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The offsets of each placeholder of `values` in `code`, which must hold
/// every one of them exactly once.
pub fn placeholder_offsets(code: &[u8], values: &[(u64, u64)]) -> Result<Vec<usize>, String> {
    values
        .iter()
        .map(|&(placeholder, _)| {
            let bytes = placeholder.to_le_bytes();
            let mut at = code.windows(8).enumerate().filter(|(_, w)| *w == bytes).map(|(i, _)| i);
            match (at.next(), at.next()) {
                (Some(i), None) => Ok(i),
                (None, _) => Err(format!("placeholder {placeholder:#x} missing")),
                (Some(_), Some(_)) => Err(format!("placeholder {placeholder:#x} more than once")),
            }
        })
        .collect()
}

/// Copies `code` into executable memory of its own, each placeholder of
/// `values` (placeholder, value) replaced by its value. Returns the copy's
/// address; it stays for the life of the process.
///
/// # Safety
/// `code` is position-independent x86-64 code that is safe to run with the
/// values written in.
pub unsafe fn place_x86(code: &[u8], values: &[(u64, u64)]) -> Result<usize, String> {
    let offsets = placeholder_offsets(code, values)?;
    // SAFETY: a fresh allocation of ours, written, then made executable.
    unsafe {
        let base = VirtualAlloc(std::ptr::null(), code.len(), MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as usize;
        if base == 0 {
            return Err(format!("no memory for {} bytes of x86-64 code", code.len()));
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), base as *mut u8, code.len());
        for (&at, &(_, value)) in offsets.iter().zip(values) {
            ((base + at) as *mut u64).write_unaligned(value);
        }
        let mut was = 0u32;
        if VirtualProtect(base as *const _, code.len(), PAGE_EXECUTE_READ, &mut was) == 0 {
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
            return Err("x86-64 code not made executable".into());
        }
        FlushInstructionCache(GetCurrentProcess(), base as *const _, code.len());
        Ok(base)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_found_once_each() {
        let mut code = vec![0x90u8; 40];
        code[3..11].copy_from_slice(&0x0BAD_C0DE_0000_0001u64.to_le_bytes());
        code[20..28].copy_from_slice(&0x0BAD_C0DE_0000_0002u64.to_le_bytes());
        assert_eq!(placeholder_offsets(&code, &[(0x0BAD_C0DE_0000_0002, 0), (0x0BAD_C0DE_0000_0001, 0)]).unwrap(), [20, 3]);
        assert!(placeholder_offsets(&code, &[(0x0BAD_C0DE_0000_0003, 0)]).is_err());
        code[30..38].copy_from_slice(&0x0BAD_C0DE_0000_0001u64.to_le_bytes());
        assert!(placeholder_offsets(&code, &[(0x0BAD_C0DE_0000_0001, 0)]).is_err());
    }

    #[test]
    fn the_generated_routines_hold_their_placeholders_once() {
        use crate::x86::{after_blob, replay_blob};
        let after: Vec<(u64, u64)> = (1..=2).map(|i| (0x0BAD_C0DE_0A00_0000 + i, 0)).collect();
        placeholder_offsets(&after_blob::CODE, &after).unwrap();
        let replay: Vec<(u64, u64)> = (1..=6).map(|i| (0x0BAD_C0DE_0B00_0000 + i, 0)).collect();
        placeholder_offsets(&replay_blob::CODE, &replay).unwrap();
    }

    /// The thunk of `call_after` as arm64ec places it, run here on x86-64:
    /// the function runs with the title's arguments and its result comes
    /// back, the `after` hook in between.
    #[test]
    fn placed_after_thunk_runs_on_x86_64() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SEEN: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn enter(site: usize, back: usize, first: usize) -> usize {
            assert_eq!(site, 7);
            assert_ne!(back, 0);
            SEEN.store(first, Ordering::SeqCst);
            callee as *const () as usize
        }
        static BACK: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn leave() -> usize {
            SEEN.fetch_add(1000, Ordering::SeqCst);
            BACK.load(Ordering::SeqCst)
        }
        extern "C" fn callee(a: usize, b: usize, c: usize, d: usize) -> usize {
            a * 1000 + b * 100 + c * 10 + d
        }
        // A caller that loads r11 with the site and calls the thunk, the way a stub would:
        // `mov r11, 7; mov rax, thunk; call rax; ret` (rcx..r9 untouched).
        let thunk = unsafe {
            place_x86(&crate::x86::after_blob::CODE, &[(0x0BAD_C0DE_0A00_0001, enter as *const () as u64), (0x0BAD_C0DE_0A00_0002, leave as *const () as u64)]).unwrap()
        } + crate::x86::after_blob::AFTER_THUNK;
        let mut stub = vec![0x49, 0xC7, 0xC3, 7, 0, 0, 0, 0x48, 0xB8];
        stub.extend((thunk as u64).to_le_bytes());
        let call_at = stub.len();
        stub.extend([0xFF, 0xD0, 0xC3]);
        let stub = unsafe { place_x86(&stub, &[]).unwrap() };
        BACK.store(stub + call_at + 2, Ordering::SeqCst);
        let f: extern "C" fn(usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute(stub) };
        assert_eq!(f(1, 2, 3, 4), 1234);
        assert_eq!(SEEN.load(Ordering::SeqCst), 1001);
    }
}
