//! Rust's heap: mimalloc, which gives freed pages back to macOS.
//!
//! In a process with 4 KiB pages, as the title's code needs, macOS takes `MADV_FREE_REUSABLE` for done and does nothing
//! (macOS 27, 28 Dec: 16 MiB held before and after). Its own malloc and mimalloc both give memory back that way, so a freed
//! block stayed in memory, or packed, for good. `MADV_FREE` works there: macOS drops such pages in place of packing them.

use std::ffi::{c_int, c_void};

#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// What mimalloc's C source calls as `madvise` (tools/macos/arm64-lib.sh).
///
/// # Safety
/// As `madvise`.
#[unsafe(no_mangle)]
unsafe extern "C" fn silica_madvise(at: *mut c_void, size: usize, advice: c_int) -> c_int {
    const MADV_FREE: c_int = 5;
    const MADV_FREE_REUSABLE: c_int = 7;
    const MADV_FREE_REUSE: c_int = 8;
    unsafe extern "C" {
        fn madvise(at: *mut c_void, size: usize, advice: c_int) -> c_int;
        fn getpagesize() -> c_int;
    }
    // SAFETY: no arguments.
    let small = unsafe { getpagesize() } == 4096;
    let advice = match advice {
        // Pages given back with MADV_FREE need no word before they are used again.
        MADV_FREE_REUSE if small => return 0,
        MADV_FREE_REUSABLE if small => MADV_FREE,
        other => other,
    };
    // SAFETY: the caller's.
    unsafe { madvise(at, size, advice) }
}

/// Fills and frees 256 MiB in blocks of 64 KiB and counts how much of it macOS still holds: 1 if more than a quarter.
pub fn test() -> anyhow::Result<i32> {
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn mach_vm_page_range_query(task: u32, at: u64, size: u64, out: u64, count: *mut u64) -> c_int;
    }
    const BLOCK: usize = 64 << 10;
    const PRESENT: i32 = 1;
    const PAGED_OUT: i32 = 16;
    const DIRTY: i32 = 8;
    let held = |at: &[usize]| {
        at.iter().filter(|&&at| {
            let (mut state, mut count) = (0i32, 1u64);
            // SAFETY: a question about one page, with room for one answer.
            let e = unsafe { mach_vm_page_range_query(mach_task_self_, at as u64 & !4095, 4096, &raw mut state as u64, &mut count) };
            e == 0 && (state & PAGED_OUT != 0 || state & (PRESENT | DIRTY) == PRESENT | DIRTY)
        }).count() * BLOCK >> 20
    };
    let blocks: Vec<Vec<u8>> = (0..4096).map(|_| vec![1u8; BLOCK]).collect();
    // The middle of each block: its first page may hold the allocator's own notes.
    let at: Vec<usize> = blocks.iter().map(|b| b.as_ptr() as usize + BLOCK / 2).collect();
    let full = held(&at);
    drop(blocks);
    // mimalloc gives pages back a second after they were freed, when it is next at work.
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(std::hint::black_box(vec![1u8; 4 << 20]));
    }
    let left = held(&at);
    // SAFETY: no arguments.
    println!("heap: {full} MiB held, {left} MiB of it 3 s after all was freed; {}", if left * 4 <= full { "ok" } else { "NOT given back" });
    Ok(i32::from(full < 200 || left * 4 > full))
}
