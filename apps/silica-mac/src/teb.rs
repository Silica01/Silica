//! A TEB per thread, reached through rewritten `gs` reads (probe P2,
//! variant B): the image's `mov r64, gs:[disp]` loads call thunks that read
//! the TEB pointer from a pthread key's TSD slot, `gs:[key * 8]`, so `gs`
//! stays libsystem's. The TEB holds what Windows code reads: the stack
//! bounds, itself, the ids, the implicit-TLS array, the last error and the
//! `TlsAlloc` slots.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::OnceLock;

unsafe extern "C" {
    fn pthread_key_create(key: *mut usize, destructor: Option<extern "C" fn(*mut c_void)>) -> i32;
    fn pthread_setspecific(key: usize, value: *const c_void) -> i32;
    fn pthread_getspecific(key: usize) -> *mut c_void;
    fn pthread_introspection_hook_install(hook: Hook) -> Option<Hook>;
}

type Hook = extern "C" fn(event: u32, thread: usize, addr: *mut c_void, size: usize);
static PREVIOUS_HOOK: OnceLock<Option<Hook>> = OnceLock::new();

extern "C" fn on_thread_event(event: u32, thread: usize, addr: *mut c_void, size: usize) {
    // PTHREAD_INTROSPECTION_THREAD_START, run on the new thread before its routine.
    if event == 2 {
        current();
    }
    if let Some(Some(previous)) = PREVIOUS_HOOK.get() {
        previous(event, thread, addr, size);
    }
}

/// Gives every thread started from now on a TEB as it starts, as Windows
/// does: threads of ours (the HLE's, the GPU's) call title code too, and
/// its `gs` reads found no TEB there.
pub fn for_every_thread() {
    PREVIOUS_HOOK.get_or_init(|| {
        // SAFETY: a hook that only makes this thread's TEB, chained to the one before.
        unsafe { pthread_introspection_hook_install(on_thread_event) }
    });
}

pub const STACK_BASE: usize = 0x08;
pub const STACK_LIMIT: usize = 0x10;
pub const SELF: usize = 0x30;
pub const PROCESS_ID: usize = 0x40;
pub const THREAD_ID: usize = 0x48;
pub const TLS_POINTER: usize = 0x58;
pub const LAST_ERROR: usize = 0x68;
pub const TLS_SLOTS: usize = 0x1480;
pub const SLOTS: usize = 64;
const SIZE: usize = 0x2000;
/// Implicit-TLS indices: one per image with a TLS directory.
const TLS_IMAGES: usize = 64;

static KEY: OnceLock<usize> = OnceLock::new();

/// The pthread key whose slot holds the TEB pointer.
pub fn key() -> usize {
    *KEY.get_or_init(|| {
        let mut k = 0;
        // SAFETY: an out pointer; no destructor (TEBs live as long as the process).
        assert_eq!(unsafe { pthread_key_create(&mut k, None) }, 0);
        k
    })
}

/// The `gs` displacement of the TEB pointer.
pub fn gs_offset() -> u32 {
    (key() * 8) as u32
}

/// An image's implicit-TLS template: raw data `[start, end)`, then `zero_fill` zeros.
#[derive(Clone, Copy)]
pub struct Template {
    pub index: usize,
    pub start: usize,
    pub end: usize,
    pub zero_fill: usize,
}

static TEMPLATES: Mutex<Vec<Template>> = Mutex::new(Vec::new());

/// Adds an image's template and gives its index (what `_tls_index` holds).
pub fn add_template(start: usize, end: usize, zero_fill: usize) -> usize {
    let mut t = TEMPLATES.lock().unwrap_or_else(|e| e.into_inner());
    let index = t.len();
    t.push(Template { index, start, end, zero_fill });
    // Threads already running get the new image's block too.
    for teb in TEBS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: a live TEB of ours.
        unsafe { fill_tls(*teb as *mut u8, &t[index..]) };
    }
    index
}

/// Every TEB made, for images loaded later.
static TEBS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// # Safety
/// `teb` is a live TEB of ours.
unsafe fn fill_tls(teb: *mut u8, templates: &[Template]) {
    // SAFETY: inside the TEB and its TLS array (TLS_IMAGES entries).
    unsafe {
        let array = *(teb.add(TLS_POINTER) as *const *mut usize);
        for t in templates {
            let size = t.end - t.start + t.zero_fill;
            let block = std::alloc::alloc_zeroed(std::alloc::Layout::from_size_align(size.max(16), 16).unwrap());
            std::ptr::copy_nonoverlapping(t.start as *const u8, block, t.end - t.start);
            *array.add(t.index) = block as usize;
        }
    }
}

/// The calling thread's TEB, made the first time.
pub fn current() -> *mut u8 {
    // SAFETY: our key's slot holds null or a TEB of ours.
    let teb = unsafe { pthread_getspecific(key()) } as *mut u8;
    if !teb.is_null() {
        return teb;
    }
    attach()
}

/// Makes the calling thread's TEB.
fn attach() -> *mut u8 {
    let layout = std::alloc::Layout::from_size_align(SIZE, 16).unwrap();
    // SAFETY: a fresh zeroed block, never freed.
    let teb = unsafe { std::alloc::alloc_zeroed(layout) };
    let (low, high) = silica_os::thread::stack_bounds();
    let array =
        // SAFETY: as above.
        unsafe { std::alloc::alloc_zeroed(std::alloc::Layout::from_size_align(TLS_IMAGES * 8, 16).unwrap()) };
    // SAFETY: fields inside the block.
    unsafe {
        let w = |at: usize, v: usize| *(teb.add(at) as *mut usize) = v;
        w(STACK_BASE, high);
        w(STACK_LIMIT, low);
        w(SELF, teb as usize);
        w(PROCESS_ID, std::process::id() as usize);
        w(THREAD_ID, silica_os::thread::current_id() as usize);
        w(TLS_POINTER, array as usize);
        let t = TEMPLATES.lock().unwrap_or_else(|e| e.into_inner()).clone();
        fill_tls(teb, &t);
        pthread_setspecific(key(), teb.cast());
    }
    TEBS.lock().unwrap_or_else(|e| e.into_inner()).push(teb as usize);
    teb
}

/// A field of the calling thread's TEB.
pub fn field(at: usize) -> *mut usize {
    // SAFETY: inside the TEB.
    unsafe { current().add(at) as *mut usize }
}

#[cfg(test)]
mod tests {
    /// The hooks shared with the Wine launcher find this thread's TLS array.
    #[test]
    fn the_loader_reads_the_native_tls_array() {
        let teb = super::current();
        silica_loader::native_tls::set(super::gs_offset(), 0);
        // SAFETY: a field of our TEB.
        assert_eq!(silica_loader::tls_array(), unsafe { *(teb.add(super::TLS_POINTER) as *const usize) });
        assert_eq!(std::thread::spawn(|| (super::current() as usize, silica_loader::tls_array())).join().map(|(t, a)| {
            // SAFETY: a TEB is never freed.
            a == unsafe { *((t + super::TLS_POINTER) as *const usize) }
        }).ok(), Some(true));
    }
}
