//! macOS port: the title's statements about its streamed chunks, heard
//! (`WINMAC_FINAL_RANGES=1`, `WINMAC_STREAM_CENSUS=1`; off unless set).
//! The mechanism is `winmac_gpu::streamed` and `winmac_gpu::finals`; this
//! places the hooks they need in the title.
//!
//! Every store's place
//! function ends with `xmem_pager_writeback_ranges_if_unaliased_q(map)`, on
//! the resource's map, once the resource is built: the title's own point at
//! which the map's physical chunks are final. A chunk goes back through
//! `xmem_stream_free_single_chunk_q(address, size, is_physical)`, or, under
//! 0x801 bytes (to the tiny slab) and for a map with a page count, through
//! `xmem_resource_map_release_q(manager, map)`.
//!
//! The place function is detoured, not replaced: the title's pager runs,
//! its windows are two, and the function is left to do what it does with
//! them (nothing, by its name). The vertex copies' fills are not hooked.
//!
//! Only offsets and short byte patterns of the build are stored here
//! (docs/asset-policy.md).

use std::sync::atomic::{AtomicUsize, Ordering};

use winmac_gpu::streamed::{Release, Windows};

/// The title 1.0.2.1 for Series consoles, the build the offsets
/// below are of.
const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
/// `xmem_pager_writeback_ranges_if_unaliased_q`: the load of window A's
/// base, RIP-relative (then the compare with window B's, a short branch and
/// a return).
const PLACE: usize = 0x050F_75C0;
const PLACE_ENTRY: [u8; 7] = [0x48, 0x8B, 0x05, 0xF9, 0x64, 0xD2, 0x04];
/// `xmem_stream_free_single_chunk_q`: the frame's allocation.
const RELEASE: usize = 0x04F8_EB60;
const RELEASE_ENTRY: [u8; 7] = [0x48, 0x81, 0xEC, 0x98, 0x00, 0x00, 0x00];
/// `xmem_resource_map_release_q`: five pushes.
const RELEASE_MAP: usize = 0x04F8_EA40;
const RELEASE_MAP_ENTRY: [u8; 7] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53];
/// The pager's windows: A's base, their size, B's base.
const WINDOW_A: usize = 0x09E1_DAC0;
const WINDOW_SIZE: usize = 0x09E1_DAC8;
const WINDOW_B: usize = 0x09E1_DAD0;
/// `g_mem_stream_pool_used`, `g_mem_stream_pool_budget` and the used
/// count's peak.
const USED: usize = 0x098D_26D8;
const BUDGET: usize = 0x09C3_E060;
const PEAK: usize = 0x075D_DB98;

/// `xmem_pager_alloc_resource_map(cmds, map) -> bool` (four pushes) and
/// `xmem_pager_free_resource_map(cmds, map)` (three pushes): every hand-out
/// of the pager's and every return to it (only heard here, for the
/// census).
const ALLOC_MAP: usize = 0x0014_C640;
const ALLOC_MAP_ENTRY: [u8; 5] = [0x41, 0x56, 0x56, 0x57, 0x53];
const FREE_MAP: usize = 0x04F8_ED40;
const FREE_MAP_ENTRY: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
static ALLOC_MAP_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static FREE_MAP_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// Every chunk of a resource map: (destination, size, whether physical).
///
/// # Safety
/// As [`physical_chunks`].
unsafe fn all_chunks(map: *const u8) -> Vec<(usize, usize, bool)> {
    // SAFETY: by the contract, the header and the chunks it counts.
    unsafe {
        let (virtuals, physicals) = (usize::from(map.read()), usize::from(map.add(1).read()));
        (0..virtuals + physicals)
            .map(|i| {
                let chunk = map.add(16 + 24 * i).cast::<u64>();
                (chunk.add(1).read_unaligned() as usize, chunk.add(2).read_unaligned() as usize, i >= virtuals)
            })
            .collect()
    }
}

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`: the function as
/// it was, then the census is told what it handed out.
extern "system" fn map_allocated(cmds: usize, map: *const u8) -> u64 {
    // SAFETY: the function as it was, two arguments.
    let original: extern "system" fn(usize, *const u8) -> u64 =
        unsafe { std::mem::transmute(ALLOC_MAP_ORIGINAL.load(Ordering::Acquire)) };
    let done = original(cmds, map);
    // A bool, in the low byte of its register.
    if done & 0xff != 0 {
        // SAFETY: the map the title passed, alive for this call, its
        // destinations written by the function.
        winmac_gpu::streamed::handed_out(&unsafe { all_chunks(map) });
    }
    done
}

/// In place of `xmem_pager_free_resource_map(cmds, map)`: the census is
/// told what goes back, then the function as it was. With a page count at
/// +2 the last virtual chunk keeps its first slots: it stays counted.
extern "system" fn map_freed(cmds: usize, map: *const u8) -> u64 {
    // SAFETY: the map the title passed, alive for this call.
    let (kept, virtuals, chunks) =
        unsafe { (map.add(2).cast::<u16>().read_unaligned() != 0, usize::from(map.read()), all_chunks(map)) };
    let gone: Vec<usize> = chunks
        .iter()
        .enumerate()
        .filter(|&(i, _)| !(kept && virtuals != 0 && i == virtuals - 1))
        .map(|(_, c)| c.0)
        .collect();
    winmac_gpu::streamed::taken_back(&gone);
    // SAFETY: the function as it was, two arguments.
    let original: extern "system" fn(usize, *const u8) -> u64 =
        unsafe { std::mem::transmute(FREE_MAP_ORIGINAL.load(Ordering::Acquire)) };
    original(cmds, map)
}

/// The title's functions as they were, and the image's base.
static PLACE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RELEASE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RELEASE_MAP_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The pager's windows as the title's globals hold them now.
fn pager_windows() -> Windows {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the title's globals, eight bytes each, in its mapped image
    // (the base was stored before any detour could run).
    let read = |rva: usize| unsafe { ((base + rva) as *const usize).read_volatile() };
    Windows { cpu: read(WINDOW_A), size: read(WINDOW_SIZE), gpu: read(WINDOW_B) }
}

/// The physical chunks of a resource map as the title lays it out: counts
/// of virtual and physical chunks at +0 and +1, chunks of 24 bytes
/// `{source, destination, size}` from +16, the physical ones after the
/// virtual ones; (destination, size) of each.
///
/// # Safety
/// `map` is a resource map the title passed to one of its functions, alive
/// for the call.
unsafe fn physical_chunks(map: *const u8) -> Vec<(usize, usize)> {
    // SAFETY: by the contract, the header and the chunks it counts.
    unsafe {
        let (virtuals, physicals) = (usize::from(map.read()), usize::from(map.add(1).read()));
        (virtuals..virtuals + physicals)
            .map(|i| {
                let chunk = map.add(16 + 24 * i).cast::<u64>();
                (chunk.add(1).read_unaligned() as usize, chunk.add(2).read_unaligned() as usize)
            })
            .collect()
    }
}

/// In place of `xmem_pager_writeback_ranges_if_unaliased_q(map)`: the map's
/// physical chunks are final, then the function as it was. What it leaves
/// in the register is passed on as it comes.
extern "system" fn chunks_placed(map: *const u8) -> u64 {
    // SAFETY: the map the title passed, alive for this call.
    let chunks = unsafe { physical_chunks(map) };
    winmac_gpu::streamed::placed(pager_windows(), &chunks);
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(*const u8) -> u64 =
        unsafe { std::mem::transmute(PLACE_ORIGINAL.load(Ordering::Acquire)) };
    original(map)
}

/// In place of `xmem_stream_free_single_chunk_q(address, size,
/// is_physical)`: a physical chunk stops being final, then the function
/// gives it back (from then on it can be handed out again).
extern "system" fn chunk_released(address: u64, size: u64, is_physical: u64) -> u64 {
    // SAFETY: the function as it was, three arguments.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(RELEASE_ORIGINAL.load(Ordering::Acquire)) };
    // A byte, in the low byte of its register.
    if is_physical & 0xff != 0 {
        winmac_gpu::streamed::released(pager_windows(), address as usize, size as usize, Release::Chunk);
    }
    original(address, size, is_physical)
}

/// In place of `xmem_resource_map_release_q(manager, map)`: the map's
/// physical chunks that go back other than through
/// `xmem_stream_free_single_chunk_q` (under 0x801 bytes, to the tiny slab;
/// all of a map with a page count at +2) stop being final, then the
/// function releases the map.
extern "system" fn map_released(manager: usize, map: *const u8) -> u64 {
    // SAFETY: the function as it was, two arguments.
    let original: extern "system" fn(usize, *const u8) -> u64 =
        unsafe { std::mem::transmute(RELEASE_MAP_ORIGINAL.load(Ordering::Acquire)) };
    // SAFETY: the map the title passed, alive for this call.
    let (whole, chunks) = unsafe { (map.add(2).cast::<u16>().read_unaligned() != 0, physical_chunks(map)) };
    let windows = pager_windows();
    for (address, size) in chunks {
        if address != 0 && (whole || size < 0x801) {
            winmac_gpu::streamed::released(windows, address, size, Release::InMap);
        }
    }
    original(manager, map)
}

/// Detours the streaming pager's placement and releases of chunks in the
/// image at `base`, if asked and if it is the build the offsets are of.
/// `arena`: the pager's entry points are replaced (`crate::pager`), so the
/// census does not detour them. Call before the title runs, after that.
pub fn hear(blake3_hex: &str, base: usize, arena: bool) {
    let on = |name: &str| std::env::var(name).is_ok_and(|v| v != "0");
    if !on(winmac_gpu::finals::SWITCH) && !on(winmac_gpu::streamed::CENSUS_SWITCH) {
        return;
    }
    if blake3_hex != BUILD {
        println!("stream chunks  not heard: not the build the hooks were written for");
        return;
    }
    let entries: [(&str, usize, &[u8]); 3] = [
        ("xmem_stream_free_single_chunk_q", RELEASE, &RELEASE_ENTRY),
        ("xmem_resource_map_release_q", RELEASE_MAP, &RELEASE_MAP_ENTRY),
        ("xmem_pager_writeback_ranges_if_unaliased_q", PLACE, &PLACE_ENTRY),
    ];
    // All or none: every entry is compared before the first is written.
    for (name, rva, entry) in entries {
        // SAFETY: the image is mapped at `base` and the entry is inside its code.
        if unsafe { std::slice::from_raw_parts((base + rva) as *const u8, entry.len()) } != entry {
            println!("stream chunks  not heard: {name} is not the code expected");
            return;
        }
    }
    BASE.store(base, Ordering::Relaxed);
    // The releases first: a placement detoured without them would leave
    // ranges final after their release.
    let detours: [(&str, usize, &[u8], &[usize], usize, &AtomicUsize); 3] = [
        (entries[0].0, RELEASE, &RELEASE_ENTRY, &[], chunk_released as *const () as usize, &RELEASE_ORIGINAL),
        (entries[1].0, RELEASE_MAP, &RELEASE_MAP_ENTRY, &[], map_released as *const () as usize, &RELEASE_MAP_ORIGINAL),
        (entries[2].0, PLACE, &PLACE_ENTRY, &[3], chunks_placed as *const () as usize, &PLACE_ORIGINAL),
    ];
    for (name, rva, entry, rip_relative, hook, original) in detours {
        // SAFETY: each entry's bytes are whole instructions no branch
        // targets (from the build's disassembly), compared
        // above; the place function's one RIP-relative operand is named;
        // the hooks have the entries' signatures and nothing of the title
        // runs yet.
        if let Err(e) = unsafe { winmac_loader::detour(base + rva, entry, rip_relative, hook, original) } {
            println!("stream chunks  not heard: {name}: {e}; no streamed chunk is final");
            return;
        }
    }
    // The census alone: every hand-out and return of the pager's.
    if on(winmac_gpu::streamed::CENSUS_SWITCH) && !arena {
        let heard: [(&str, usize, &[u8], usize, &AtomicUsize); 2] = [
            ("xmem_pager_free_resource_map", FREE_MAP, &FREE_MAP_ENTRY, map_freed as *const () as usize, &FREE_MAP_ORIGINAL),
            ("xmem_pager_alloc_resource_map", ALLOC_MAP, &ALLOC_MAP_ENTRY, map_allocated as *const () as usize, &ALLOC_MAP_ORIGINAL),
        ];
        for (name, rva, entry, hook, original) in heard {
            // SAFETY: as above: pushes with no relative operand that no
            // branch targets, compared by the detour before it writes.
            if let Err(e) = unsafe { winmac_loader::detour(base + rva, entry, &[], hook, original) } {
                println!("stream chunks  {name} not heard: {e}; the census has no chunks");
                break;
            }
        }
    }
    winmac_gpu::streamed::arm(winmac_gpu::streamed::Title { used: base + USED, budget: base + BUDGET, peak: base + PEAK });
    println!(
        "stream chunks  heard: placements and releases of the title's streamed chunks{}{}",
        if on(winmac_gpu::finals::SWITCH) { "; textures in placed chunks get no write tracker (WINMAC_FINAL_RANGES)" } else { "" },
        if on(winmac_gpu::streamed::CENSUS_SWITCH) { "; the pool's census is logged (WINMAC_STREAM_CENSUS)" } else { "" }
    );
}
