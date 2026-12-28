//! Maps a Windows x86-64 image: sections, base relocations, imports by name
//! through a resolver, exports, implicit TLS, `.pdata` for the unwinder, and
//! the rewrite of the image's `gs` reads into TEB thunks (crate::teb).
//!
//! Images are mapped where there is room (the loader relocates the title's
//! executable under Wine too), with 1 MiB of thunk room right after, within
//! `rel32` reach of every site.

use anyhow::{Context, Result, bail};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering::Relaxed};
use silica_os::mem::{self, Protect};

pub struct Module {
    pub name: String,
    pub base: usize,
    pub size: usize,
    pub entry: u32,
    pub pdata: (u32, u32),
    pub gs_rewritten: usize,
    pub gs_other: usize,
    pub tls_index: Option<usize>,
    /// The image's TLS callbacks, run as threads start and end (Windows
    /// runs them; the title's first makes each thread's `thread_local`s).
    /// The executable's are set from the original image (`map`): the
    /// loader's prepared copy has them cleared.
    pub tls_callbacks: std::sync::OnceLock<Vec<usize>>,
    /// A DLL whose process attach succeeded: it hears of threads.
    pub attached: AtomicBool,
    /// `DisableThreadLibraryCalls`: its DllMain hears of no threads.
    pub no_thread_calls: AtomicBool,
}

/// Every mapped module, read without a lock (by the signal handler too).
static MODULES: [AtomicPtr<Module>; 64] = [const { AtomicPtr::new(std::ptr::null_mut()) }; 64];
static COUNT: AtomicUsize = AtomicUsize::new(0);

pub fn modules() -> impl Iterator<Item = &'static Module> {
    MODULES[..COUNT.load(Relaxed)].iter().filter_map(|m| {
        let p = m.load(Relaxed);
        // SAFETY: modules are leaked, never freed.
        (!p.is_null()).then(|| unsafe { &*p })
    })
}

pub fn module_of(pc: usize) -> Option<&'static Module> {
    modules().find(|m| pc >= m.base && pc < m.base + m.size)
}

pub fn by_name(name: &str) -> Option<&'static Module> {
    modules().find(|m| m.name.eq_ignore_ascii_case(name))
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// # Safety
/// `at` is readable memory of ours.
unsafe fn rd32(at: usize) -> u32 {
    // SAFETY: the caller's readable address.
    unsafe { (at as *const u32).read_unaligned() }
}

impl Module {
    /// An exported function or variable by name; forwarders are not followed.
    pub fn export(&self, name: &str) -> Option<usize> {
        // SAFETY: the mapped headers and export directory of this image.
        unsafe {
            let b = self.base;
            let nt = b + rd32(b + 0x3c) as usize;
            let (rva, size) = (rd32(nt + 24 + 112) as usize, rd32(nt + 24 + 116) as usize);
            if rva == 0 {
                return None;
            }
            let e = b + rva;
            let n = rd32(e + 24) as usize;
            let (funcs, names, ords) = (b + rd32(e + 28) as usize, b + rd32(e + 32) as usize, b + rd32(e + 36) as usize);
            for i in 0..n {
                let s = std::ffi::CStr::from_ptr((b + rd32(names + 4 * i) as usize) as *const std::ffi::c_char);
                if s.to_bytes() != name.as_bytes() {
                    continue;
                }
                let ord = (ords as *const u16).add(i).read_unaligned() as usize;
                let f = rd32(funcs + 4 * ord) as usize;
                return (f < rva || f >= rva + size).then_some(b + f);
            }
            None
        }
    }
}

/// Where an import goes: an address, or none (then a stub that names it).
pub type Resolver<'a> = &'a dyn Fn(&str, &str) -> Option<usize>;

/// Tells the GPU layer of a DLL of the title's mapped at `base`, as the Wine
/// launcher does. It knows the ray-tracing structures' builder
/// (`XboxBvhBuilder.dll`) by its image alone and holds it back unless all of
/// its programs can run: some of them without the others write garbage bounds
/// over the title's memory (`silica_gpu::pipeline::builder`).
pub fn note_for_gpu(base: usize) {
    if let Some(m) = modules().find(|m| m.base == base) {
        silica_gpu::pipeline::note_title_dll(&m.name, m.base, m.size);
    }
}

/// Maps `path` as `name`.
pub fn load(path: &std::path::Path, name: &str, resolve: Resolver) -> Result<&'static Module> {
    let f = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    load_bytes(&f, &path.display().to_string(), name, resolve, 0)
}

/// Maps an image from its file's bytes as `name`, at `at` if that is free (0: anywhere).
pub fn load_bytes(f: &[u8], what: &str, name: &str, resolve: Resolver, at: usize) -> Result<&'static Module> {
    let path = std::path::Path::new(what);
    if f.len() < 0x40 || &f[..2] != b"MZ" {
        bail!("{}: not a PE image", path.display());
    }
    let nt = u32_at(f, 0x3c) as usize;
    if &f[nt..nt + 4] != b"PE\0\0" || u16_at(f, nt + 24) != 0x20b {
        bail!("{}: not a PE32+ image", path.display());
    }
    let (fh, opt) = (nt + 4, nt + 24);
    let sections = u16_at(f, fh + 2) as usize;
    let opt_size = u16_at(f, fh + 16) as usize;
    let image_base = u64_at(f, opt + 24) as usize;
    let size = u32_at(f, opt + 56) as usize;
    let headers = u32_at(f, opt + 60) as usize;
    let align = (u32_at(f, opt + 32) as usize).max(0x1000);
    let dir = |i: usize| (u32_at(f, opt + 112 + 8 * i) as usize, u32_at(f, opt + 116 + 8 * i) as usize);
    const THUNK_ROOM: usize = 1 << 20;
    let total = (size + THUNK_ROOM).next_multiple_of(mem::GRANULE);
    let mut b = 0;
    if at != 0 {
        // SAFETY: as below, at a fixed address that is free or refused.
        b = unsafe { mem::allocate(at, total, Protect::READ_WRITE_EXECUTE) } as usize;
    }
    if b == 0 {
        // SAFETY: fresh memory of our own.
        b = unsafe { mem::allocate(0, total, Protect::READ_WRITE_EXECUTE) } as usize;
    }
    if b == 0 {
        bail!("no room for {} ({size} bytes)", path.display());
    }
    // SAFETY: copies into the fresh mapping, bounds from the headers (checked by the slices).
    unsafe {
        std::ptr::copy_nonoverlapping(f.as_ptr(), b as *mut u8, headers.min(f.len()));
        let mut s = opt + opt_size;
        let mut exec = Vec::new();
        for _ in 0..sections {
            let (vs, va, raw, ptr) =
                (u32_at(f, s + 8) as usize, u32_at(f, s + 12) as usize, u32_at(f, s + 16) as usize, u32_at(f, s + 20) as usize);
            // As Windows: the raw data up to the section's size rounded to the
            // section alignment, so padding past VirtualSize (the title's 0xcc
            // after .text, where resolution.rs puts a trampoline) is mapped too.
            let n = if vs != 0 { raw.min(vs.next_multiple_of(align)) } else { raw };
            if n != 0 {
                std::ptr::copy_nonoverlapping(f[ptr..ptr + n].as_ptr(), (b + va) as *mut u8, n);
            }
            if u32_at(f, s + 36) & 0x2000_0000 != 0 {
                exec.push((va, vs.max(n)));
            }
            s += 40;
        }
        // Base relocations.
        let delta = b.wrapping_sub(image_base);
        let (rrva, rsize) = dir(5);
        let mut off = 0;
        while off + 8 <= rsize {
            let blk = b + rrva + off;
            let (page, bsize) = (rd32(blk) as usize, rd32(blk + 4) as usize);
            if bsize < 8 {
                break;
            }
            for k in (8..bsize).step_by(2) {
                let e = (blk as *const u8).add(k).cast::<u16>().read_unaligned();
                if e >> 12 == 10 {
                    let at = (b + page + (e & 0xfff) as usize) as *mut u64;
                    at.write_unaligned(at.read_unaligned().wrapping_add(delta as u64));
                }
            }
            off += bsize;
        }
        let module = Box::leak(Box::new(Module {
            name: name.to_string(),
            base: b,
            size,
            entry: u32_at(f, opt + 16),
            pdata: (dir(3).0 as u32, dir(3).1 as u32),
            gs_rewritten: 0,
            gs_other: 0,
            tls_index: None,
            tls_callbacks: std::sync::OnceLock::new(),
            attached: AtomicBool::new(false),
            no_thread_calls: AtomicBool::new(false),
        }));
        // Imports.
        let (irva, _) = dir(1);
        let mut d = b + irva;
        while irva != 0 && rd32(d + 12) != 0 {
            let dll = cstr(b + rd32(d + 12) as usize);
            let (oft, ft) = (rd32(d) as usize, rd32(d + 16) as usize);
            let names = if oft != 0 { oft } else { ft };
            for k in 0.. {
                let v = ((b + names + 8 * k) as *const u64).read_unaligned();
                if v == 0 {
                    break;
                }
                let sym = if v >> 63 != 0 { format!("#{}", v & 0xffff) } else { cstr(b + (v & 0x7fff_ffff) as usize + 2) };
                let p = resolve(&dll, &sym)
                    .or_else(|| by_name(&dll).and_then(|m| m.export(&sym)))
                    .unwrap_or_else(|| unresolved(&dll, &sym));
                ((b + ft + 8 * k) as *mut u64).write_unaligned(p as u64);
            }
            d += 20;
        }
        // Implicit TLS: the template and the index its code reads.
        let (trva, _) = dir(9);
        if trva != 0 {
            let t = b + trva;
            let (start, end) = (((t) as *const u64).read() as usize, ((t + 8) as *const u64).read() as usize);
            let index_at = ((t + 16) as *const u64).read() as usize;
            let zero_fill = rd32(t + 32) as usize;
            let index = crate::teb::add_template(start, end, zero_fill);
            (index_at as *mut u32).write(index as u32);
            module.tls_index = Some(index);
            // AddressOfCallBacks: a null-terminated array (addresses relocated).
            let mut at = ((t + 24) as *const u64).read() as usize;
            let mut callbacks = Vec::new();
            while at != 0 && (at as *const u64).read_unaligned() != 0 {
                callbacks.push((at as *const u64).read_unaligned() as usize);
                at += 8;
            }
            if !callbacks.is_empty() {
                let _ = module.tls_callbacks.set(callbacks);
            }
        }
        // gs reads to TEB thunks.
        let mut cursor = b + size;
        for (va, len) in exec {
            let (n, other) = rewrite_gs(b + va, len.min(size - va), &mut cursor);
            module.gs_rewritten += n;
            module.gs_other += other;
        }
        let i = COUNT.fetch_add(1, Relaxed);
        MODULES[i].store(module, Relaxed);
        Ok(module)
    }
}

fn cstr(at: usize) -> String {
    // SAFETY: a NUL-terminated name inside a mapped image.
    unsafe { std::ffi::CStr::from_ptr(at as *const std::ffi::c_char) }.to_string_lossy().into_owned()
}

/// Rewrites `mov r64, gs:[disp32]` (`65 48|4c 8b /r` with `[disp32]`) into
/// `call thunk` + a 4-byte nop; the thunk loads the TEB and then the field.
/// Other `gs`-prefixed forms are counted and left alone.
///
/// # Safety
/// `[at, at + len)` is mapped, writable code nothing runs yet; `cursor` has room within rel32 reach.
unsafe fn rewrite_gs(at: usize, len: usize, cursor: &mut usize) -> (usize, usize) {
    let slot = crate::teb::gs_offset();
    let (mut n, mut other) = (0, 0);
    // One thunk per register and field: 53,246 sites in the title share a few dozen.
    let mut made: std::collections::HashMap<(u8, u32), usize> = std::collections::HashMap::new();
    // SAFETY: the caller's code range.
    let text = unsafe { std::slice::from_raw_parts_mut(at as *mut u8, len) };
    let mut i = 0;
    while i + 9 <= text.len() {
        if text[i] != 0x65 {
            i += 1;
            continue;
        }
        let rex = text[i + 1];
        if rex & 0xfb == 0x48 && text[i + 2] == 0x8b && text[i + 3] & 0xc7 == 0x04 && text[i + 4] == 0x25 {
            let reg = ((text[i + 3] >> 3) & 7) | if rex & 4 != 0 { 8 } else { 0 };
            let disp = u32::from_le_bytes(text[i + 5..i + 9].try_into().unwrap());
            let start = *made.entry((reg, disp)).or_insert_with(|| {
            let r = 0x48 | if reg & 8 != 0 { 4 } else { 0 };
            let mut t = vec![0x65, r, 0x8b, 0x04 | (reg & 7) << 3, 0x25];
            t.extend_from_slice(&slot.to_le_bytes());
            t.extend_from_slice(&[r | if reg & 8 != 0 { 1 } else { 0 }, 0x8b, 0x80 | (reg & 7) << 3 | (reg & 7)]);
            if reg & 7 == 4 {
                t.push(0x24);
            }
            t.extend_from_slice(&disp.to_le_bytes());
            t.push(0xc3);
            let start = *cursor;
            // SAFETY: the thunk room after the image.
            unsafe { std::ptr::copy_nonoverlapping(t.as_ptr(), start as *mut u8, t.len()) };
            *cursor = (start + t.len()).next_multiple_of(16);
            start
            });
            let rel = (start as i64 - (at + i + 5) as i64) as i32;
            text[i] = 0xe8;
            text[i + 1..i + 5].copy_from_slice(&rel.to_le_bytes());
            text[i + 5..i + 9].copy_from_slice(&[0x0f, 0x1f, 0x40, 0x00]);
            n += 1;
            i += 9;
        } else {
            if rex & 0xf0 == 0x40 || matches!(rex, 0x8b | 0x89 | 0x0f) {
                other += 1;
            }
            i += 1;
        }
    }
    (n, other)
}

/// A stub for an import nobody provides: it names the import and exits when called.
pub fn unresolved(dll: &str, sym: &str) -> usize {
    static AREA: AtomicUsize = AtomicUsize::new(0);
    static USED: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn report(what: *const std::ffi::c_char) -> ! {
        // SAFETY: a leaked NUL-terminated label.
        let s = unsafe { std::ffi::CStr::from_ptr(what) };
        eprintln!("silica-mac: an unresolved import was called: {}", s.to_string_lossy());
        std::process::exit(3);
    }
    if AREA.load(Relaxed) == 0 {
        // SAFETY: fresh memory of our own.
        AREA.store(unsafe { mem::allocate(0, 1 << 20, Protect::READ_WRITE_EXECUTE) } as usize, Relaxed);
    }
    UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner()).push(format!("{dll}!{sym}"));
    let label = std::ffi::CString::new(format!("{dll}!{sym}")).unwrap().into_raw() as u64;
    let at = AREA.load(Relaxed) + USED.fetch_add(32, Relaxed);
    let mut code = vec![0x48, 0x83, 0xe4, 0xf0, 0x48, 0xbf];
    code.extend_from_slice(&label.to_le_bytes());
    code.extend_from_slice(&[0x48, 0xb8]);
    code.extend_from_slice(&(report as *const () as u64).to_le_bytes());
    code.extend_from_slice(&[0xff, 0xd0]);
    // SAFETY: a free 32-byte slot of the stub area.
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len()) };
    at
}

/// Imports that went to [`unresolved`] stubs.
pub static UNRESOLVED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

type DllMain = unsafe extern "win64" fn(usize, u32, usize) -> i32;

/// Runs an image's TLS callbacks for `reason` (1 process attach, 2 thread
/// attach, 3 thread detach), as the Windows loader does.
pub fn tls_callbacks(m: &Module, reason: u32) {
    for &f in m.tls_callbacks.get().map_or(&[][..], |c| &c[..]) {
        // SAFETY: the image's own PIMAGE_TLS_CALLBACK, called as Windows calls it.
        unsafe { std::mem::transmute::<usize, DllMain>(f)(m.base, reason, 0) };
    }
}

/// Runs a DLL's TLS callbacks and entry point for process attach. True if
/// it has none or it succeeded.
pub fn attach(m: &Module) -> bool {
    tls_callbacks(m, 1);
    if m.entry == 0 {
        m.attached.store(true, Relaxed);
        return true;
    }
    // SAFETY: the image's own entry point, called as Windows calls it.
    let f: DllMain = unsafe { std::mem::transmute(m.base + m.entry as usize) };
    // SAFETY: as above.
    let ok = unsafe { f(m.base, 1, 0) != 0 };
    m.attached.store(ok, Relaxed);
    ok
}

/// A thread of the title's starts (`attach`) or ends: every image's TLS
/// callbacks and the attached DLLs' entry points hear of it, in load order
/// as it starts and in reverse as it ends, as on Windows.
pub fn thread_notify(attach: bool) {
    let reason = if attach { 2 } else { 3 };
    let mut all: Vec<&Module> = modules().collect();
    if !attach {
        all.reverse();
    }
    for m in all {
        tls_callbacks(m, reason);
        let dll = !m.name.to_ascii_lowercase().ends_with(".exe");
        if dll && m.entry != 0 && m.attached.load(Relaxed) && !m.no_thread_calls.load(Relaxed) {
            // SAFETY: as in `attach`.
            let f: DllMain = unsafe { std::mem::transmute(m.base + m.entry as usize) };
            // SAFETY: as above.
            unsafe { f(m.base, reason, 0) };
        }
    }
}
