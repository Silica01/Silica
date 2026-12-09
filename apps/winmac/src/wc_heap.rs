//! macOS port: the title's write-combined heap committed as it is used
//! (`WINMAC_WC_HEAP_DEMAND=1`; off unless set). The mechanism is
//! `winmac_gpu::wcdemand`; this places the hook it needs in the title.
//!
//! Every allocation of the heap ends in one entry of its allocator's class,
//! `xmem_extheap_alloc_vfn(allocator, size, align) -> address` (0 when no
//! range fits), which the ray-tracing structure arena's allocator shares:
//! the heap's is told by its object's address. The free is not hooked:
//! nothing is given back (`wcdemand`), so the alloc alone is hooked. The
//! heap keeps its size.
//!
//! Only offsets and short byte patterns of the build are stored here
//! (docs/asset-policy.md).

use std::sync::atomic::{AtomicUsize, Ordering};

/// The title 1.0.2.1 for Series consoles, the build the offsets
/// below are of.
const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
/// `g_mem_wc_heap_allocator`, the heap's allocator object.
const ALLOCATOR: usize = 0x071C_2808;
/// `xmem_extheap_alloc_vfn`: four pushes and the frame's allocation.
const ALLOC: usize = 0x0221_A620;
const ALLOC_ENTRY: [u8; 9] = [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28];

/// `xmem_extheap_alloc_vfn` as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// In place of `xmem_extheap_alloc_vfn(allocator, size, align)`: the
/// function as it was, then what it handed out is committed if the
/// allocator is the write-combined heap's.
extern "system" fn alloc(allocator: u64, size: u64, align: u64) -> u64 {
    // SAFETY: the function as it was, with its arguments.
    let original: extern "system" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
    let at = original(allocator, size, align);
    winmac_gpu::wcdemand::allocated(allocator as usize, at as usize, size as usize);
    at
}

/// Has the title in the image at `base` commit its write-combined heap as
/// it allocates from it, if asked and if it is the build the offsets are
/// of. Call after the recording threads' patch and before the title runs.
pub fn on_demand(blake3_hex: &str, base: usize) {
    if !std::env::var(winmac_gpu::wcdemand::SWITCH).is_ok_and(|v| v != "0") {
        return;
    }
    if blake3_hex != BUILD {
        println!("wc heap        not on demand: not the build it was written for");
        return;
    }
    // SAFETY: the image is mapped at `base` and the entry is inside its code.
    if unsafe { std::slice::from_raw_parts((base + ALLOC) as *const u8, ALLOC_ENTRY.len()) } != ALLOC_ENTRY {
        println!("wc heap        not on demand: the allocator's entry is not the code expected");
        return;
    }
    // SAFETY: the entry's first nine bytes are whole instructions (four
    // pushes and `sub rsp`) no branch targets and with no relative operand,
    // compared above; the hook has the entry's signature and nothing of the
    // title runs yet.
    match unsafe { winmac_loader::detour(base + ALLOC, &ALLOC_ENTRY, &[], alloc as *const () as usize, &ORIGINAL) } {
        Ok(()) => {
            winmac_gpu::wcdemand::arm(base + ALLOCATOR);
            println!("wc heap        on demand: reserved, committed in steps as the title allocates from it");
        }
        Err(e) => println!("wc heap        not on demand: {e}"),
    }
}
