//! The title's registers, exceptions and unwind data: x86-64's, whatever
//! processor our own code is built for.
//!
//! `windows-sys` gives `CONTEXT` and what goes with it the shape of the
//! target's processor, which on Windows (x86-64 and ARM64EC) is the title's.
//! The macOS builds take the same items from here: the same names, fields
//! and layout, also as ARM64.

#[cfg(windows)]
pub use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, CONTEXT_0, CONTEXT_0_0, EXCEPTION_POINTERS, EXCEPTION_RECORD, GetThreadContext,
    IMAGE_RUNTIME_FUNCTION_ENTRY, IMAGE_RUNTIME_FUNCTION_ENTRY_0, LPTOP_LEVEL_EXCEPTION_FILTER, M128A, RtlLookupFunctionEntry, RtlVirtualUnwind,
    SetUnhandledExceptionFilter, XSAVE_FORMAT,
};

#[cfg(target_os = "macos")]
pub use imp::*;

#[cfg(target_os = "macos")]
#[allow(non_snake_case, non_camel_case_types, clippy::upper_case_acronyms)]
mod imp {
    use crate::win::{BOOL, HANDLE};
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct M128A {
        pub Low: u64,
        pub High: i64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct XSAVE_FORMAT {
        pub ControlWord: u16,
        pub StatusWord: u16,
        pub TagWord: u8,
        pub Reserved1: u8,
        pub ErrorOpcode: u16,
        pub ErrorOffset: u32,
        pub ErrorSelector: u16,
        pub Reserved2: u16,
        pub DataOffset: u32,
        pub DataSelector: u16,
        pub Reserved3: u16,
        pub MxCsr: u32,
        pub MxCsr_Mask: u32,
        pub FloatRegisters: [M128A; 8],
        pub XmmRegisters: [M128A; 16],
        pub Reserved4: [u8; 96],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CONTEXT_0_0 {
        pub Header: [M128A; 2],
        pub Legacy: [M128A; 8],
        pub Xmm0: M128A,
        pub Xmm1: M128A,
        pub Xmm2: M128A,
        pub Xmm3: M128A,
        pub Xmm4: M128A,
        pub Xmm5: M128A,
        pub Xmm6: M128A,
        pub Xmm7: M128A,
        pub Xmm8: M128A,
        pub Xmm9: M128A,
        pub Xmm10: M128A,
        pub Xmm11: M128A,
        pub Xmm12: M128A,
        pub Xmm13: M128A,
        pub Xmm14: M128A,
        pub Xmm15: M128A,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub union CONTEXT_0 {
        pub FltSave: XSAVE_FORMAT,
        pub Anonymous: CONTEXT_0_0,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CONTEXT {
        pub P1Home: u64,
        pub P2Home: u64,
        pub P3Home: u64,
        pub P4Home: u64,
        pub P5Home: u64,
        pub P6Home: u64,
        pub ContextFlags: u32,
        pub MxCsr: u32,
        pub SegCs: u16,
        pub SegDs: u16,
        pub SegEs: u16,
        pub SegFs: u16,
        pub SegGs: u16,
        pub SegSs: u16,
        pub EFlags: u32,
        pub Dr0: u64,
        pub Dr1: u64,
        pub Dr2: u64,
        pub Dr3: u64,
        pub Dr6: u64,
        pub Dr7: u64,
        pub Rax: u64,
        pub Rcx: u64,
        pub Rdx: u64,
        pub Rbx: u64,
        pub Rsp: u64,
        pub Rbp: u64,
        pub Rsi: u64,
        pub Rdi: u64,
        pub R8: u64,
        pub R9: u64,
        pub R10: u64,
        pub R11: u64,
        pub R12: u64,
        pub R13: u64,
        pub R14: u64,
        pub R15: u64,
        pub Rip: u64,
        pub Anonymous: CONTEXT_0,
        pub VectorRegister: [M128A; 26],
        pub VectorControl: u64,
        pub DebugControl: u64,
        pub LastBranchToRip: u64,
        pub LastBranchFromRip: u64,
        pub LastExceptionToRip: u64,
        pub LastExceptionFromRip: u64,
    }
    const _: () = {
        assert!(size_of::<CONTEXT>() == 0x4d0);
        assert!(std::mem::offset_of!(CONTEXT, Rax) == 0x78);
        assert!(std::mem::offset_of!(CONTEXT, Rip) == 0xf8);
        assert!(std::mem::offset_of!(CONTEXT, Anonymous) == 0x100);
        assert!(std::mem::offset_of!(CONTEXT, VectorRegister) == 0x300);
        assert!(size_of::<XSAVE_FORMAT>() == 0x200 && size_of::<CONTEXT_0_0>() == 0x1a0);
    };

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct EXCEPTION_RECORD {
        pub ExceptionCode: i32,
        pub ExceptionFlags: u32,
        pub ExceptionRecord: *mut EXCEPTION_RECORD,
        pub ExceptionAddress: *mut c_void,
        pub NumberParameters: u32,
        pub ExceptionInformation: [usize; 15],
    }
    impl Default for EXCEPTION_RECORD {
        fn default() -> Self {
            // SAFETY: plain data; zeroes are valid.
            unsafe { std::mem::zeroed() }
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct EXCEPTION_POINTERS {
        pub ExceptionRecord: *mut EXCEPTION_RECORD,
        pub ContextRecord: *mut CONTEXT,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub union IMAGE_RUNTIME_FUNCTION_ENTRY_0 {
        pub UnwindInfoAddress: u32,
        pub UnwindData: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct IMAGE_RUNTIME_FUNCTION_ENTRY {
        pub BeginAddress: u32,
        pub EndAddress: u32,
        pub Anonymous: IMAGE_RUNTIME_FUNCTION_ENTRY_0,
    }
    impl Default for IMAGE_RUNTIME_FUNCTION_ENTRY {
        fn default() -> Self {
            // SAFETY: as above.
            unsafe { std::mem::zeroed() }
        }
    }

    type Vectored = Option<unsafe extern "system" fn(*mut EXCEPTION_POINTERS) -> i32>;
    pub type LPTOP_LEVEL_EXCEPTION_FILTER = Option<unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32>;

    // This crate's own (`exports.rs`), by their Windows names and types.
    #[allow(clashing_extern_declarations)]
    unsafe extern "system" {
        pub fn AddVectoredExceptionHandler(first: u32, handler: Vectored) -> *mut c_void;
        pub fn SetUnhandledExceptionFilter(filter: LPTOP_LEVEL_EXCEPTION_FILTER) -> LPTOP_LEVEL_EXCEPTION_FILTER;
        pub fn GetThreadContext(thread: HANDLE, context: *mut CONTEXT) -> BOOL;
        pub fn RtlLookupFunctionEntry(pc: u64, image: *mut u64, history: *mut c_void) -> *mut IMAGE_RUNTIME_FUNCTION_ENTRY;
        pub fn RtlVirtualUnwind(
            kind: u32,
            image: u64,
            pc: u64,
            entry: *const IMAGE_RUNTIME_FUNCTION_ENTRY,
            context: *mut CONTEXT,
            data: *mut *mut c_void,
            frame: *mut u64,
            pointers: *mut c_void,
        ) -> *const c_void;
    }
}
