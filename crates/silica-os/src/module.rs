//! Host libraries: loading one and finding a symbol in it (a Windows DLL by
//! `LoadLibraryW`/`GetProcAddress`; a macOS library by `dlopen`/`dlsym`).

use std::ffi::{CString, c_void};

/// A loaded host library. Never unloaded.
#[derive(Clone, Copy, Debug)]
pub struct Library(*mut c_void);

// SAFETY: a module handle is process-wide.
unsafe impl Send for Library {}
// SAFETY: as above.
unsafe impl Sync for Library {}

impl Library {
    /// Loads `path` (a name the platform's loader searches for, or a path).
    pub fn open(path: &str) -> Option<Library> {
        #[cfg(windows)]
        {
            let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
            // SAFETY: a NUL-terminated name.
            let h = unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide.as_ptr()) };
            (!h.is_null()).then_some(Library(h))
        }
        #[cfg(target_os = "macos")]
        {
            let c = CString::new(path).ok()?;
            // SAFETY: a NUL-terminated path.
            let h = unsafe { crate::mach::dlopen(c.as_ptr(), crate::mach::RTLD_NOW) };
            (!h.is_null()).then_some(Library(h))
        }
    }

    /// The address of `name` in the library, if it exports it.
    pub fn symbol(self, name: &str) -> Option<*const c_void> {
        let c = CString::new(name).ok()?;
        #[cfg(windows)]
        {
            // SAFETY: a live module and a NUL-terminated name.
            let f = unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(self.0, c.as_ptr().cast()) };
            f.map(|f| f as *const c_void)
        }
        #[cfg(target_os = "macos")]
        {
            // SAFETY: a live handle and a NUL-terminated name.
            let f = unsafe { crate::mach::dlsym(self.0, c.as_ptr()) };
            (!f.is_null()).then_some(f.cast_const())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Library;

    #[test]
    fn the_platforms_c_library_has_strlen() {
        let name = if cfg!(windows) { "ucrtbase.dll" } else { "/usr/lib/libSystem.B.dylib" };
        let lib = Library::open(name).expect("the C library");
        assert!(lib.symbol("strlen").is_some());
        assert!(lib.symbol("no_such_function_here").is_none());
    }
}
