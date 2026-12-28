//! Stage 2's gate (G2): the test image (tools/macos/native-test-pe.sh) runs
//! natively. Its threads use implicit and dynamic TLS, throw C++ exceptions
//! through the game's own vcruntime140.dll, take SEH faults, read files and
//! write into memory we guard; this runs it in rounds of a minute, guarding
//! the memory again before each, and reports every round.

use crate::{host, image, seh, teb};
use anyhow::{Result, bail};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use silica_os::mem::{self, Protect};

#[repr(C)]
struct Api {
    guarded: *mut u8,
    guarded_size: u64,
    file: *const std::ffi::c_char,
    file_sum: u64,
    deadline_ms: u64,
    threads: u64,
}

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
struct Stats {
    iterations: i64,
    tls_ok: i64,
    tls_bad: i64,
    cxx_ok: i64,
    cxx_bad: i64,
    seh_ok: i64,
    seh_bad: i64,
    files_ok: i64,
    files_bad: i64,
    writes: i64,
}

const GUARDED: usize = 64 << 20;
static GUARD_BASE: AtomicUsize = AtomicUsize::new(0);
static GUARD_FAULTS: AtomicU64 = AtomicU64::new(0);

/// Fault tracking as `silica-gpu`'s guards do it: a write to a guarded
/// 64 KiB block makes it writable again and counts.
fn unguard(f: &silica_os::fault::Fault) -> bool {
    let base = GUARD_BASE.load(Relaxed);
    if !f.write || f.address < base || f.address >= base + GUARDED {
        return false;
    }
    GUARD_FAULTS.fetch_add(1, Relaxed);
    let block = f.address & !(mem::GRANULE - 1);
    // SAFETY: a block of our own guarded memory.
    unsafe { mem::protect(block, mem::GRANULE, Protect::READ_WRITE) }.is_some()
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |s, &b| (s ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

pub fn run(dll: &std::path::Path, crt: &std::path::Path, minutes: f64) -> Result<()> {
    teb::current();
    seh::install();
    silica_os::fault::add(unguard);
    let resolve = |dll: &str, sym: &str| host::resolve(dll, sym);
    let v = image::load(&crt.join("vcruntime140.dll"), "VCRUNTIME140.dll", &resolve)?;
    let v1 = image::load(&crt.join("vcruntime140_1.dll"), "VCRUNTIME140_1.dll", &resolve)?;
    for m in [v, v1] {
        let ok = image::attach(m);
        println!(
            "{} at {:#x}: {} gs reads rewritten, {} other gs forms; DllMain {}",
            m.name,
            m.base,
            m.gs_rewritten,
            m.gs_other,
            if ok { "ok" } else { "FAILED" }
        );
        if !ok {
            bail!("{}'s DllMain failed", m.name);
        }
    }
    let t = image::load(dll, "native-test.dll", &resolve)?;
    println!(
        "native-test.dll at {:#x}: {} gs reads rewritten, implicit TLS index {:?}",
        t.base, t.gs_rewritten, t.tls_index
    );
    let unresolved = image::UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    println!("unresolved imports: {}", if unresolved.is_empty() { "none".into() } else { unresolved.join(" ") });
    let Some(run) = t.export("nt_run") else { bail!("the test image exports no nt_run") };
    type Run = unsafe extern "win64" fn(*const Api, *mut Stats) -> i32;
    // SAFETY: the image's export, of this signature (native-test-pe.sh).
    let run: Run = unsafe { std::mem::transmute(run) };

    // SAFETY: fresh memory of our own.
    let guarded = unsafe { mem::allocate(0, GUARDED, Protect::READ_WRITE) };
    GUARD_BASE.store(guarded as usize, Relaxed);
    let file = std::ffi::CString::new(dll.to_string_lossy().as_bytes())?;
    let file_sum = fnv(&std::fs::read(dll)?);
    let threads = std::thread::available_parallelism().map_or(8, |n| n.get()) as u64;
    let started = std::time::Instant::now();
    let total = std::time::Duration::from_secs_f64(minutes * 60.0);
    let mut all = Stats::default();
    let mut round = 0;
    while total.saturating_sub(started.elapsed()) >= std::time::Duration::from_secs(1) {
        round += 1;
        let left = total.saturating_sub(started.elapsed()).min(std::time::Duration::from_secs(60));
        // SAFETY: our own memory; the image's writes fault on it and our handler takes them.
        unsafe { mem::protect(guarded as usize, GUARDED, Protect::READ) };
        let faults_before = GUARD_FAULTS.load(Relaxed);
        let api = Api {
            guarded,
            guarded_size: GUARDED as u64,
            file: file.as_ptr(),
            file_sum,
            deadline_ms: silica_os::time::now_ns() / 1_000_000 + left.as_millis() as u64,
            threads,
        };
        let mut s = Stats::default();
        // SAFETY: the image's entry, with live arguments.
        unsafe { run(&api, &mut s) };
        let guard_faults = GUARD_FAULTS.load(Relaxed) - faults_before;
        println!(
            "round {round} ({:.0} s): {threads} threads, {} iterations; TLS {} ok {} wrong; C++ {} ok {} wrong; \
             SEH {} ok {} wrong; files {} ok {} wrong; {} guarded writes, {guard_faults} guard faults; \
             raises {}, faults {}, unwinds {}",
            started.elapsed().as_secs_f64(),
            s.iterations,
            s.tls_ok,
            s.tls_bad,
            s.cxx_ok,
            s.cxx_bad,
            s.seh_ok,
            s.seh_bad,
            s.files_ok,
            s.files_bad,
            s.writes,
            seh::RAISES.load(Relaxed),
            seh::FAULTS.load(Relaxed),
            seh::UNWINDS.load(Relaxed),
        );
        for (a, b) in [
            (&mut all.iterations, s.iterations),
            (&mut all.tls_bad, s.tls_bad),
            (&mut all.cxx_bad, s.cxx_bad),
            (&mut all.seh_bad, s.seh_bad),
            (&mut all.files_bad, s.files_bad),
            (&mut all.cxx_ok, s.cxx_ok),
        ] {
            *a += b;
        }
    }
    let wrong = all.tls_bad + all.cxx_bad + all.seh_bad + all.files_bad;
    println!(
        "G2: {:.1} min, {round} rounds, {} iterations, {} C++ throws caught, {wrong} wrong: {}",
        started.elapsed().as_secs_f64() / 60.0,
        all.iterations,
        all.cxx_ok,
        if wrong == 0 { "passed" } else { "FAILED" }
    );
    if wrong != 0 {
        bail!("{wrong} wrong results");
    }
    Ok(())
}

/// Stage 4's check (tools/macos/native-crt-test.sh): the UCRT and kernel32
/// functions of crate::host, called by a Windows image through its imports.
pub fn crt(dll: &std::path::Path) -> Result<()> {
    teb::current();
    seh::install();
    let resolve = |dll: &str, sym: &str| host::resolve(dll, sym);
    let t = image::load(dll, "crt-test.dll", &resolve)?;
    let unresolved = image::UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if !unresolved.is_empty() {
        bail!("unresolved imports: {}", unresolved.join(" "));
    }
    let Some(run) = t.export("ct_run") else { bail!("the test image exports no ct_run") };
    type Run = unsafe extern "win64" fn(*mut u8, usize) -> i32;
    // SAFETY: the image's export, of this signature (native-crt-test.sh).
    let run: Run = unsafe { std::mem::transmute(run) };
    let mut buf = vec![0u8; 1 << 16];
    // SAFETY: a buffer of the size given.
    let failed = unsafe { run(buf.as_mut_ptr(), buf.len()) };
    let text = String::from_utf8_lossy(&buf[..buf.iter().position(|&b| b == 0).unwrap_or(buf.len())]).into_owned();
    print!("{text}");
    let total = text.lines().count();
    println!("crt-test: {} of {total} checks passed", total as i32 - failed);
    if failed != 0 {
        bail!("{failed} checks failed");
    }
    Ok(())
}
