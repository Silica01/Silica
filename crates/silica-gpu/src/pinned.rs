//! mac (`SILICA_PIN_TABLES=1`, off unless set): tables of ours that nearly every frame reads all over are kept in
//! memory (`VirtualLock`, `mlock` in Wine). When the computer runs short macOS packs whatever was not touched for a
//! moment, and these were unpacked again right after: in 4.2 s of the drive of 27 Dec ~160 MiB for 21 MiB of the slot
//! tables, by the threads that write descriptors.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("SILICA_PIN_TABLES"))
}

static PINNED: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn mlock(at: *const std::ffi::c_void, bytes: usize) -> i32;
    fn munlock(at: *const std::ffi::c_void, bytes: usize) -> i32;
}

/// Keeps `[at, at + bytes)`, memory of ours, from being packed until [`unpin`] or until it is freed.
pub(crate) fn pin(at: usize, bytes: usize) {
    if bytes == 0 || !on() {
        return;
    }
    #[cfg(all(windows, not(target_os = "macos")))]
    {
        use windows_sys::Win32::{Foundation::GetLastError, System::Memory::VirtualLock};
        // SAFETY: committed memory of ours; nothing of it changes.
        if unsafe { VirtualLock(at as *const _, bytes) } == 0 {
            // SAFETY: plain query.
            let error = unsafe { GetLastError() };
            tracing::warn!(mb = bytes >> 20, error, "SILICA_PIN_TABLES: a table could not be kept in memory");
            return;
        }
    }
    // Without Wine: what its VirtualLock does.
    #[cfg(target_os = "macos")]
    // SAFETY: committed memory of ours; nothing of it changes.
    if unsafe { mlock(at as *const _, bytes) } != 0 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(mb = bytes >> 20, %error, "SILICA_PIN_TABLES: a table could not be kept in memory");
        return;
    }
    let all = PINNED.fetch_add(bytes as u64, Relaxed) + bytes as u64;
    tracing::info!(kb = bytes >> 10, all_mb = all >> 20, "SILICA_PIN_TABLES: a table is kept in memory");
}

/// Before memory given to [`pin`] is freed.
pub(crate) fn unpin(at: usize, bytes: usize) {
    if bytes == 0 || !on() {
        return;
    }
    #[cfg(all(windows, not(target_os = "macos")))]
    {
        use windows_sys::Win32::System::Memory::VirtualUnlock;
        // SAFETY: as in `pin`; failing harmlessly if it was not kept.
        if unsafe { VirtualUnlock(at as *const _, bytes) } == 0 {
            return;
        }
    }
    #[cfg(target_os = "macos")]
    // SAFETY: as in `pin`; failing harmlessly if it was not kept.
    if unsafe { munlock(at as *const _, bytes) } != 0 {
        return;
    }
    PINNED.fetch_sub(bytes as u64, Relaxed);
}
