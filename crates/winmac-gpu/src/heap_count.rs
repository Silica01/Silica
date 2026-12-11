//! mac (from mtl4 06f385eb, e2c0daee): a global allocator that only counts the bytes Rust code holds in
//! the game's (Wine) process (the binary's `heap-count` feature installs
//! it and logs [`BYTES`] every 30 s; a memory census for finding what keeps growing).
//! Live bytes are split by size class, and blocks of [`SITE_MIN`] or more
//! carry the call stack that made them (in a header before the block), so
//! the log names the largest owners as return addresses (image offsets,
//! for `llvm-symbolizer` on winmac.exe).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Bytes [`HeapCount`] has handed out and not taken back.
pub static BYTES: AtomicU64 = AtomicU64::new(0);

/// Size classes: block sizes up to 2^k bytes (class 0: up to 1 byte).
const CLASSES: usize = 48;
/// Live bytes per size class.
static CLASS_BYTES: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
/// Live blocks per size class.
static CLASS_BLOCKS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];

/// Blocks this large or larger carry their call site (512 bytes: the small
/// blocks' owners, ~0.3 GB of 4-64 KiB and ~0.12 GB of 0.5-1 KiB blocks in
/// a city drive; a 16-byte header each and a stack walk per allocation, a
/// measuring build only).
const SITE_MIN: usize = 512;
/// Return addresses kept per site.
const FRAMES: usize = 12;
/// Site table size (open addressing; full table: blocks go to slot 0).
const SITES: usize = 32768;

struct Site {
    key: AtomicU64,
    frames: [AtomicU64; FRAMES],
    bytes: AtomicU64,
    blocks: AtomicU64,
}

static TABLE: [Site; SITES] = [const {
    Site {
        key: AtomicU64::new(0),
        frames: [const { AtomicU64::new(0) }; FRAMES],
        bytes: AtomicU64::new(0),
        blocks: AtomicU64::new(0),
    }
}; SITES];

fn class(size: usize) -> usize {
    (usize::BITS - size.saturating_sub(1).leading_zeros()).min(CLASSES as u32 - 1) as usize
}

fn took(size: usize) {
    BYTES.fetch_add(size as u64, Relaxed);
    let c = class(size);
    CLASS_BYTES[c].fetch_add(size as u64, Relaxed);
    CLASS_BLOCKS[c].fetch_add(1, Relaxed);
}

fn gave(size: usize) {
    BYTES.fetch_sub(size as u64, Relaxed);
    let c = class(size);
    CLASS_BYTES[c].fetch_sub(size as u64, Relaxed);
    CLASS_BLOCKS[c].fetch_sub(1, Relaxed);
}

/// The header before a sited block: room for the site index, keeping the
/// caller's alignment.
fn header(layout: Layout) -> usize {
    layout.align().max(16)
}

fn full(layout: Layout, size: usize) -> Layout {
    // SAFETY: the alignment is the caller's (a power of two); the size can
    // only overflow for blocks no allocator would hand out.
    unsafe { Layout::from_size_align_unchecked(size + header(layout), layout.align()) }
}

/// The calling stack's site index (claimed in [`TABLE`] if new).
fn site_here() -> usize {
    let mut frames = [std::ptr::null_mut::<std::ffi::c_void>(); FRAMES];
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
        // SAFETY: fills at most `frames.len()` return addresses; no allocation.
        unsafe { RtlCaptureStackBackTrace(2, FRAMES as u32, frames.as_mut_ptr(), std::ptr::null_mut()) };
    }
    let mut key: u64 = 0xcbf2_9ce4_8422_2325;
    for f in frames {
        key = (key ^ f as u64).wrapping_mul(0x100_0000_01b3);
    }
    let key = key | 1;
    let mut i = (key as usize) % SITES;
    for _ in 0..64 {
        let site = &TABLE[i];
        match site.key.compare_exchange(0, key, Relaxed, Relaxed) {
            Ok(_) => {
                for (slot, f) in site.frames.iter().zip(frames) {
                    slot.store(f as u64, Relaxed);
                }
                return i;
            }
            Err(k) if k == key => return i,
            Err(_) => i = (i + 1) % SITES,
        }
    }
    0
}

/// Counts a sited block in and writes its site into the header.
///
/// # Safety
/// `base` is a block of [`full`]`(layout, size)`.
unsafe fn site_in(base: *mut u8, layout: Layout, size: usize) -> *mut u8 {
    let site = site_here();
    TABLE[site].bytes.fetch_add(size as u64, Relaxed);
    TABLE[site].blocks.fetch_add(1, Relaxed);
    // SAFETY: the header lies inside the block, 8-aligned (header >= 16).
    unsafe {
        let p = base.add(header(layout));
        p.sub(8).cast::<u64>().write(site as u64);
        p
    }
}

/// Counts a sited block out; gives back the block's base.
///
/// # Safety
/// `p` came from [`site_in`] with this layout and size.
unsafe fn site_out(p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
    // SAFETY: as written by `site_in`.
    let site = unsafe { p.sub(8).cast::<u64>().read() } as usize;
    TABLE[site].bytes.fetch_sub(size as u64, Relaxed);
    TABLE[site].blocks.fetch_sub(1, Relaxed);
    // SAFETY: the header is in front of `p`.
    unsafe { p.sub(header(layout)) }
}

pub struct HeapCount;

// SAFETY: every block comes from the system allocator; sited blocks are
// larger by a header that keeps the caller's alignment.
unsafe impl GlobalAlloc for HeapCount {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() >= SITE_MIN {
            // SAFETY: a larger layout of the same alignment.
            let base = unsafe { System.alloc(full(layout, layout.size())) };
            if base.is_null() {
                return base;
            }
            took(layout.size());
            // SAFETY: just allocated with that layout.
            return unsafe { site_in(base, layout, layout.size()) };
        }
        // SAFETY: the caller's layout, passed on.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            took(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if layout.size() >= SITE_MIN {
            // SAFETY: as in `alloc`.
            let base = unsafe { System.alloc_zeroed(full(layout, layout.size())) };
            if base.is_null() {
                return base;
            }
            took(layout.size());
            // SAFETY: as in `alloc`.
            return unsafe { site_in(base, layout, layout.size()) };
        }
        // SAFETY: as above.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            took(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        gave(layout.size());
        if layout.size() >= SITE_MIN {
            // SAFETY: a sited block of this layout.
            unsafe { System.dealloc(site_out(p, layout, layout.size()), full(layout, layout.size())) };
            return;
        }
        // SAFETY: a block this allocator handed out with this layout.
        unsafe { System.dealloc(p, layout) }
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let old = layout.size();
        if old < SITE_MIN && size < SITE_MIN {
            // SAFETY: as above.
            let q = unsafe { System.realloc(p, layout, size) };
            if !q.is_null() {
                gave(old);
                took(size);
            }
            return q;
        }
        // Into, out of or between sited sizes: a new block and a copy, so
        // the new size is counted at the calling site.
        // SAFETY: the caller's alignment with the new size (checked by the caller).
        let new = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        // SAFETY: a valid layout.
        let q = unsafe { self.alloc(new) };
        if !q.is_null() {
            // SAFETY: both blocks hold at least the smaller size.
            unsafe {
                std::ptr::copy_nonoverlapping(p, q, old.min(size));
                self.dealloc(p, layout);
            }
        }
        q
    }
}

/// Logs [`BYTES`], the large size classes and the largest sites every 30 s
/// on a thread of its own.
pub fn log_every_30_s() {
    println!("heap count     on: the Rust heap's bytes every 30 s");
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        // SAFETY: the executable's own handle.
        let base = unsafe { GetModuleHandleW(std::ptr::null()) } as u64;
        println!("heap sites     image_base=0x{base:x}");
    }
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(30));
        println!("heap count     rust_heap_mib={}", BYTES.load(Relaxed) >> 20);
        // Classes holding at least 8 MiB: "<=size:MiB/blocks".
        let mut line = String::new();
        for c in 0..CLASSES {
            let bytes = CLASS_BYTES[c].load(Relaxed);
            if bytes >= 8 << 20 {
                let blocks = CLASS_BLOCKS[c].load(Relaxed);
                line.push_str(&format!(" <={}:{}/{}", 1u64 << c, bytes >> 20, blocks));
            }
        }
        println!("heap classes  {line}");
        let mut top: Vec<(u64, usize)> =
            (0..SITES).map(|i| (TABLE[i].bytes.load(Relaxed), i)).filter(|&(b, _)| b >= 2 << 20).collect();
        top.sort_unstable_by(|a, b| b.cmp(a));
        for (bytes, i) in top.into_iter().take(60) {
            let frames: Vec<String> =
                TABLE[i].frames.iter().map(|f| format!("{:x}", f.load(Relaxed))).collect();
            println!(
                "heap site      mib={} blocks={} frames={}",
                bytes >> 20,
                TABLE[i].blocks.load(Relaxed),
                frames.join(",")
            );
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn classes() {
        assert_eq!(super::class(0), 0);
        assert_eq!(super::class(1), 0);
        assert_eq!(super::class(2), 1);
        assert_eq!(super::class(3), 2);
        assert_eq!(super::class(4096), 12);
        assert_eq!(super::class(4097), 13);
    }
}
