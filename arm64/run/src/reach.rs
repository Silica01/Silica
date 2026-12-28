//! Which functions of ours the loaded title can reach by an address it holds, and whether each has an adapter: checked
//! before it runs, as a call to one without ends the run (docs/without-wine.md).
//!
//! It sees what is in the images (import tables, tables a patch filled) and in the code Silica placed for the title. It
//! does not see what Silica gives the title later: objects' method tables, callbacks.

use crate::{host, image, map};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::ffi::{CStr, c_char};
use std::sync::Mutex;

/// The code Silica changed or placed, as it told the framework.
static CODE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// For [`silica_os::mem::CODE_CHANGED`].
pub fn changed(at: usize, size: usize) {
    silica_cross::invalidate(at, size);
    if size != 0 {
        CODE.lock().unwrap_or_else(|e| e.into_inner()).push((at, size));
    }
}

/// The function of our library that starts at `at`. Data, and numbers that only look like an address inside our code, are
/// none.
fn function(at: usize) -> Option<String> {
    #[repr(C)]
    struct Info {
        file: *const c_char,
        base: usize,
        name: *const c_char,
        start: usize,
    }
    unsafe extern "C" {
        fn dladdr(at: usize, info: *mut Info) -> i32;
        fn getsectiondata(header: usize, segment: *const c_char, section: *const c_char, size: *mut usize) -> usize;
    }
    let mut i = Info { file: std::ptr::null(), base: 0, name: std::ptr::null(), start: 0 };
    let mut size = 0;
    // SAFETY: the out pointers; the names it gives live as long as the library.
    unsafe {
        if dladdr(at, &mut i) == 0 || i.name.is_null() || i.start != at {
            return None;
        }
        let code = getsectiondata(i.base, c"__TEXT".as_ptr(), c"__text".as_ptr(), &mut size);
        (at.wrapping_sub(code) < size).then(|| CStr::from_ptr(i.name).to_string_lossy().into_owned())
    }
}

/// Our addresses in `size` bytes at `at`, at every `step`-th byte, and where each is. Memory that cannot be read is left out.
fn ours(at: usize, size: usize, step: usize, all: &mut BTreeMap<usize, usize>) {
    let (mut p, end) = (at, at + size);
    while p < end {
        let Some(r) = silica_os::mem::query(p) else { return };
        let to = (r.base + r.size).min(end);
        if r.protect.0 & 1 != 0 {
            // SAFETY: readable, and nothing of the title runs that could change it.
            all.extend((p..to.saturating_sub(7)).step_by(step).map(|q| (unsafe { (q as *const usize).read_unaligned() }, q)).filter(|v| silica_cross::is_ours(v.0 as u64)));
        }
        p = to.max(p + 1);
    }
}

pub fn check() -> Result<()> {
    let dir = host::GAME_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone().context("no title is mapped")?;
    let mut images = BTreeMap::new();
    for m in image::modules() {
        let mut found = BTreeMap::new();
        ours(m.base, m.size, 8, &mut found);
        // A number of the file's own is no address of ours, however much it looks like one.
        let file = std::fs::read(dir.join(&m.name))?;
        let info = silica_pe::ImageInfo::parse(&file)?;
        found.retain(|value, at| {
            let raw = info.rva_to_file_offset((*at - m.base) as u32).map(|r| r as usize);
            raw.and_then(|r| file.get(r..r + 8)).is_none_or(|b| b != value.to_le_bytes())
        });
        images.extend(found);
    }
    let mut code = BTreeMap::new();
    for &(at, size) in CODE.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        ours(at, size, 1, &mut code);
    }
    let hle: BTreeMap<usize, usize> =
        silica_hle::registry().iter().filter(|m| m.dlls.iter().any(|d| map::is_console(d))).flat_map(|m| m.exports.iter()).map(|e| (e.address, 0)).collect();
    let mut bare = 0;
    for (what, all) in [("the images", &images), ("placed code", &code), ("the console's functions", &hle)] {
        let (with, without): (Vec<usize>, Vec<usize>) = all.keys().partition(|&&a| silica_cross::callable(a));
        // Were the library without symbols, no missing one would be seen either.
        ensure!(with.iter().any(|&a| function(a).is_some()), "our functions cannot be told from data in {what}");
        let without: Vec<_> = without.into_iter().filter_map(|a| Some(format!("{} at {:#x}", function(a)?, all[&a]))).collect();
        println!("reachable      {:>4} functions of ours from {what}, {} more without an adapter", with.len(), without.len());
        for f in &without {
            println!("               {f}");
        }
        bare += without.len();
    }
    ensure!(bare == 0, "{bare} functions the title can reach have no adapter");
    Ok(())
}
