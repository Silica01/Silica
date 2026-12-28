//! Time: a monotonic clock in nanoseconds.

/// Nanoseconds on a monotonic clock that does not count sleep.
pub fn now_ns() -> u64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
        static FREQUENCY: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
        let f = *FREQUENCY.get_or_init(|| {
            let mut f = 0;
            // SAFETY: an out pointer.
            unsafe { QueryPerformanceFrequency(&mut f) };
            f.max(1)
        });
        let mut c = 0;
        // SAFETY: an out pointer.
        unsafe { QueryPerformanceCounter(&mut c) };
        (c as u128 * 1_000_000_000 / f as u128) as u64
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: no pointers.
        unsafe { crate::mach::clock_gettime_nsec_np(crate::mach::CLOCK_UPTIME_RAW) }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_moves_forward() {
        let a = super::now_ns();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = super::now_ns();
        assert!(b >= a + 1_000_000, "{a} {b}");
    }
}
