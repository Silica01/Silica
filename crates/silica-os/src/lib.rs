//! The host operations Silica needs, not the Win32 API: memory, code
//! patching, write faults, threads, host libraries and time.
//!
//! One implementation for Windows (the build that runs under Wine today) and
//! one for macOS (without Wine: `x86_64-apple-darwin` under Rosetta, path B
//! of `docs/without-wine.md`, and `aarch64-apple-darwin`,
//! `docs/without-wine.md`). Code that calls these instead of `windows_sys`
//! runs on both.

#[cfg(target_os = "macos")]
pub mod cold;
pub mod fault;
#[cfg(target_os = "macos")]
pub mod keep;
pub mod mem;
pub mod os_win;
pub mod module;
pub mod thread;
pub mod time;
pub mod win;
pub mod x64;

#[cfg(target_os = "macos")]
mod mach;
// mac: Win32 functions by their Windows names, for our own crates built as
// the Windows ones on macOS (silica-gpu, silica-shader).
#[cfg(target_os = "macos")]
pub mod exports;

/// Tests that change page protections run one at a time. Run side by side
/// under Rosetta (one patching and running code on a fresh page, another
/// changing protections), about one run in five ended in a SIGBUS nobody
/// raised on purpose; not yet understood.
#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
