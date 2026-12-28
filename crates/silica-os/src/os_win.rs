//! `std::os::windows`'s file and string items, for our crates built as the
//! Windows ones on x86_64 macOS (see silica-gpu's build.rs). On Windows,
//! std's own; on macOS, std's Unix side: a file's handle is its descriptor,
//! which silica-os's file functions take.

#[cfg(windows)]
pub use std::os::windows::{
    ffi::{OsStrExt, OsStringExt},
    fs::{FileExt, OpenOptionsExt},
    io::{AsRawHandle, FromRawHandle, IntoRawHandle, RawHandle},
};

#[cfg(not(windows))]
pub use imp::*;

#[cfg(not(windows))]
mod imp {
    use std::ffi::{OsStr, OsString};
    use std::fs::{File, OpenOptions};
    use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};

    pub type RawHandle = *mut std::ffi::c_void;

    pub trait AsRawHandle {
        fn as_raw_handle(&self) -> RawHandle;
    }
    impl AsRawHandle for File {
        fn as_raw_handle(&self) -> RawHandle {
            self.as_raw_fd() as isize as RawHandle
        }
    }
    /// The native launcher's file handles (pointers into its handle table,
    /// at 0x20000 and above; descriptors are small): takes one over and
    /// gives its own descriptor, as Windows hands over the handle.
    pub static TAKE_HANDLE: std::sync::OnceLock<fn(usize) -> Option<i32>> = std::sync::OnceLock::new();

    pub trait FromRawHandle {
        /// # Safety
        /// An open descriptor this takes over.
        unsafe fn from_raw_handle(handle: RawHandle) -> Self;
    }
    impl FromRawHandle for File {
        unsafe fn from_raw_handle(handle: RawHandle) -> Self {
            let fd = match TAKE_HANDLE.get() {
                Some(take) if handle as usize >= 0x2_0000 => take(handle as usize).unwrap_or(-1),
                _ => handle as isize as i32,
            };
            // SAFETY: the caller's open descriptor, or the one taken over for its handle.
            unsafe { File::from_raw_fd(fd) }
        }
    }
    pub trait IntoRawHandle {
        fn into_raw_handle(self) -> RawHandle;
    }
    impl IntoRawHandle for File {
        fn into_raw_handle(self) -> RawHandle {
            self.into_raw_fd() as isize as RawHandle
        }
    }

    pub trait FileExt {
        fn seek_read(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize>;
        fn seek_write(&self, buf: &[u8], offset: u64) -> std::io::Result<usize>;
    }
    impl FileExt for File {
        fn seek_read(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
            std::os::unix::fs::FileExt::read_at(self, buf, offset)
        }
        fn seek_write(&self, buf: &[u8], offset: u64) -> std::io::Result<usize> {
            std::os::unix::fs::FileExt::write_at(self, buf, offset)
        }
    }

    /// Windows' open flags have no meaning here: sharing is always allowed,
    /// and the access, attribute and flag words are taken and ignored.
    pub trait OpenOptionsExt {
        fn access_mode(&mut self, access: u32) -> &mut Self;
        fn share_mode(&mut self, share: u32) -> &mut Self;
        fn custom_flags(&mut self, flags: u32) -> &mut Self;
        fn attributes(&mut self, attributes: u32) -> &mut Self;
        fn security_qos_flags(&mut self, flags: u32) -> &mut Self;
    }
    impl OpenOptionsExt for OpenOptions {
        fn access_mode(&mut self, _: u32) -> &mut Self {
            self
        }
        fn share_mode(&mut self, _: u32) -> &mut Self {
            self
        }
        fn custom_flags(&mut self, _: u32) -> &mut Self {
            self
        }
        fn attributes(&mut self, _: u32) -> &mut Self {
            self
        }
        fn security_qos_flags(&mut self, _: u32) -> &mut Self {
            self
        }
    }

    pub trait OsStrExt {
        fn encode_wide(&self) -> std::vec::IntoIter<u16>;
    }
    impl OsStrExt for OsStr {
        fn encode_wide(&self) -> std::vec::IntoIter<u16> {
            self.to_string_lossy().encode_utf16().collect::<Vec<_>>().into_iter()
        }
    }
    pub trait OsStringExt {
        fn from_wide(wide: &[u16]) -> Self;
    }
    impl OsStringExt for OsString {
        fn from_wide(wide: &[u16]) -> Self {
            OsString::from(String::from_utf16_lossy(wide))
        }
    }
}
