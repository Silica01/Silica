//! The calling thread: its id and the bounds of its stack.

/// Sends the title's background threads to the efficiency cores, or lets them run anywhere again (the native launcher's).
pub static SPARE_TITLE: std::sync::OnceLock<fn(bool)> = std::sync::OnceLock::new();

/// The calling thread's id (Windows' thread id; the Mach port name on macOS).
pub fn current_id() -> u64 {
    #[cfg(windows)]
    {
        // SAFETY: no arguments, no failure.
        u64::from(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() })
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: the calling thread's own handle.
        u64::from(unsafe { crate::mach::pthread_mach_thread_np(crate::mach::pthread_self()) })
    }
}

/// The calling thread's stack: its lowest and one past its highest address.
pub fn stack_bounds() -> (usize, usize) {
    #[cfg(windows)]
    {
        let (mut low, mut high) = (0usize, 0usize);
        // SAFETY: two out pointers.
        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high) };
        (low, high)
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: the calling thread's own handle.
        unsafe {
            let t = crate::mach::pthread_self();
            let high = crate::mach::pthread_get_stackaddr_np(t) as usize;
            (high - crate::mach::pthread_get_stacksize_np(t), high)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_stack_holds_a_local() {
        let local = 0u8;
        let (low, high) = super::stack_bounds();
        let at = &raw const local as usize;
        assert!(low < at && at < high, "{low:#x} {at:#x} {high:#x}");
        assert_ne!(super::current_id(), 0);
    }
}
