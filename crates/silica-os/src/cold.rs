//! Memory of ours that is seldom looked at, in a file without a name.
//!
//! When memory runs short macOS packs ordinary memory and keeps the packed pages in memory; pages of a file it writes out
//! and drops. The title's sound heap (252 MiB) lay packed through a drive of 3.5 minutes with ~20 MiB of it in use
//! (28 Dec). Measured with 4 KiB pages: 128 MiB out in 40 ms, a page back in 0.07 ms on average, 0.15 at most.

use crate::mach::*;
use std::ffi::c_void;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// `size` bytes of zeros, aligned to a page of the processor (16 KiB); null when there is no file for them.
pub fn allocate(size: usize) -> *mut u8 {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let name = format!("silica-cold-{}-{}", std::process::id(), NUMBER.fetch_add(1, Relaxed));
    let path = std::env::temp_dir().join(name);
    let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path) else {
        return std::ptr::null_mut();
    };
    // From here on it goes with the last mapping, however this process ends.
    let _ = std::fs::remove_file(&path);
    if size == 0 || file.set_len(size as u64).is_err() {
        return std::ptr::null_mut();
    }
    // SAFETY: a new mapping at an address of the system's choice.
    let at = unsafe { mmap(std::ptr::null_mut(), size, PROT_READ | PROT_WRITE, MAP_SHARED, file.as_raw_fd(), 0) };
    if at == MAP_FAILED { std::ptr::null_mut() } else { at.cast() }
}

/// Gives back what [`allocate`] gave.
///
/// # Safety
/// `at` and `size` are those of one call of [`allocate`]; nothing uses the memory any more.
pub unsafe fn release(at: *mut u8, size: usize) {
    // SAFETY: the caller's.
    unsafe { munmap(at.cast::<c_void>(), size) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeros_that_keep_what_is_written() {
        let _serial = crate::test_lock();
        const SIZE: usize = 3 << 20;
        let (a, b) = (allocate(SIZE), allocate(SIZE));
        assert!(!a.is_null() && !b.is_null() && a != b);
        assert_eq!(a as usize % 16384, 0);
        unsafe {
            assert!((0..SIZE).all(|i| *a.add(i) == 0));
            (0..SIZE).for_each(|i| *a.add(i) = (i * 31 >> 7) as u8);
            assert!((0..SIZE).all(|i| *a.add(i) == (i * 31 >> 7) as u8 && *b.add(i) == 0));
            release(a, SIZE);
            release(b, SIZE);
        }
        let name = format!("silica-cold-{}-", std::process::id());
        let left = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().any(|f| f.file_name().to_string_lossy().starts_with(&name));
        assert!(!left, "no file stays behind");
    }
}
