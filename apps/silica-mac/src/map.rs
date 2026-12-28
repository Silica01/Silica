//! `silica-mac map <the game's executable>`: the title's image prepared,
//! mapped and patched natively, as `apps/silica/src/run.rs` does under
//! Wine, without running it. The report lines are those of the Wine run
//! (`build`, `masked stores`, `mapped at`, `clwb loops`, `clzero loops`,
//! `insertq`, `hang watchdog`, `wide stores`), so the two can be compared.
//! Then the title's imports: which have a host function natively, which
//! would go to a stub.

use crate::{host, image, teb};
use anyhow::{Context, Result};
use std::path::Path;
use silica_pe::ImportSymbol;

unsafe extern "C" {
    fn fork() -> i32;
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
}

/// The console DLLs the HLE (`silica-hle`) stands in for under Wine.
const HLE: &[&str] = &[
    "acphal.dll", "advapi32.dll", "amd_fidelityfx_loader_xbox.dll", "chad.dll", "d3d12_xs.dll", "gameinput.dll",
    "mfplat.dll", "rpcrt4.dll", "xapu.dll", "xcrdapi.dll", "xg_xs.dll", "xgameruntime.dll", "xmem.dll",
];

#[derive(Default)]
struct Tally {
    ours: usize,
    module: usize,
    /// Console imports the HLE (`silica-hle`, as it builds on macOS) answers natively.
    hle_native: usize,
    hle: usize,
    missing: Vec<String>,
    hle_missing: Vec<String>,
}

pub fn is_console(dll: &str) -> bool {
    HLE.iter().any(|h| h.eq_ignore_ascii_case(dll)) || dll.to_ascii_lowercase().starts_with("xg")
}

/// The HLE's implementation of a console import, if it has one on this build.
fn hle(dll: &str, sym: &str) -> Option<usize> {
    silica_hle::registry()
        .iter()
        .filter(|m| m.serves(dll))
        .flat_map(|m| m.exports.iter())
        .find(|e| e.name == sym)
        .map(|e| e.address)
}

fn symbol(s: &ImportSymbol) -> String {
    match s {
        ImportSymbol::Name { name, .. } => name.clone(),
        ImportSymbol::Ordinal(o) => format!("#{o}"),
    }
}

fn tally(imports: &[silica_pe::ImportModule]) -> Tally {
    let mut t = Tally::default();
    for module in imports {
        let console = is_console(&module.dll);
        for e in &module.entries {
            let sym = symbol(&e.symbol);
            if console && hle(&module.dll, &sym).is_some() {
                t.hle_native += 1;
            } else if host::resolve(&module.dll, &sym).is_some() {
                t.ours += 1;
            } else if image::by_name(&module.dll).and_then(|m| m.export(&sym)).is_some() {
                t.module += 1;
            } else if console {
                t.hle += 1;
                t.hle_missing.push(format!("{}!{sym}", module.dll.to_ascii_lowercase()));
            } else {
                t.missing.push(format!("{}!{sym}", module.dll.to_ascii_lowercase()));
            }
        }
    }
    t
}

/// Adds `dll` and the game's DLLs it imports to `order`, dependencies first, if it is in `dir`.
fn shipped(dir: &Path, dll: &str, order: &mut Vec<String>) {
    shipped_in(dir, dll, order, &mut Vec::new());
}
fn shipped_in(dir: &Path, dll: &str, order: &mut Vec<String>, visiting: &mut Vec<String>) {
    let Some(file) = std::fs::read_dir(dir).ok().and_then(|r| {
        r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.eq_ignore_ascii_case(dll))
    }) else {
        return;
    };
    if order.iter().chain(visiting.iter()).any(|o| o.eq_ignore_ascii_case(&file)) {
        return;
    }
    let Ok(bytes) = std::fs::read(dir.join(&file)) else { return };
    let Ok(info) = silica_pe::ImageInfo::parse(&bytes) else { return };
    visiting.push(file.clone());
    for m in &info.imports {
        shipped_in(dir, &m.dll, order, visiting);
    }
    visiting.pop();
    order.push(file);
}

/// Where the image goes when the address is free: the Wine run's place
/// (`0x6fffed550000`), above the title's 40-bit memory.
const PLACE: usize = 0x6fff_0000_0000;

/// The mapped, patched and bound title: what `run` starts.
pub struct Loaded {
    pub base: usize,
    /// The image as the loader's hooks take it.
    pub image: silica_loader::LoadedImage,
    pub hash: String,
    pub entry: usize,
    pub dir: std::path::PathBuf,
    /// The game's DLLs, mapped, in dependency order, with their bases.
    pub dlls: Vec<(String, usize)>,
}

/// The HLE's hook of an ordinary Windows function the title must go through:
/// `VirtualFree`, which tells the Metal backend to let go of the range (its
/// wraps, physical views and write guards) before the address is used again.
/// The HLE's other hooks of such DLLs are the launcher's own (files, modules)
/// or have the platform's C convention here and cannot be bound.
pub fn title_hook(dll: &str, sym: &str) -> Option<usize> {
    (sym == "VirtualFree").then(|| hle(dll, sym)).flatten()
}

/// An import's address: the HLE's for a console DLL, ours, a mapped image's
/// export, else a stub that names it when called.
fn bind(dll: &str, sym: &str) -> usize {
    if let Some(f) = is_console(dll).then(|| hle(dll, sym)).flatten() {
        return f;
    }
    title_hook(dll, sym)
        .or_else(|| host::resolve(dll, sym))
        .or_else(|| image::by_name(dll).and_then(|m| m.export(sym)))
        // Copies tell of the descriptor records they write (`patches::heap_reports`), as under Wine.
        .map(|f| silica_gpu::heap_reports::import(sym, f))
        .unwrap_or_else(|| image::unresolved(dll, sym))
}

pub fn run(exe: &Path, wide: Option<&Path>) -> Result<()> {
    silica_core::logging::init("info");
    let loaded = load(exe, wide)?;
    // DllMain of each, in its own child: an import still missing ends the child, not this run.
    for (dll, b) in &loaded.dlls {
        let m = image::modules().find(|m| m.base == *b).expect("mapped");
        // ARM64: here, as the framework does not outlive a fork. A missing import names itself and ends the run.
        if cfg!(target_arch = "aarch64") {
            println!("DllMain        {dll}: {}", if image::attach(m) { "ok" } else { "returned FALSE" });
            continue;
        }
        // SAFETY: fork with one thread; the child only runs the DLL's entry and exits.
        let pid = unsafe { fork() };
        if pid == 0 {
            let ok = image::attach(m);
            std::process::exit(if ok { 0 } else { 1 });
        }
        let mut status = 0;
        // SAFETY: our own child.
        unsafe { waitpid(pid, &mut status, 0) };
        let code = (status >> 8) & 0xff;
        let what = if status & 0x7f != 0 {
            format!("crashed (signal {})", status & 0x7f)
        } else {
            match code {
                0 => "ok".to_string(),
                1 => "returned FALSE".to_string(),
                3 => "called an import that is still missing (named above it)".to_string(),
                c => format!("exited {c}"),
            }
        };
        println!("DllMain        {dll}: {what}");
    }
    // The hooks `run` places once the title is known; nothing of it runs here either.
    crate::start::know_title(&loaded, &silica_core::Config::load()?)?;
    crate::patches::with_title(loaded.base, loaded.image.info().size_of_image as usize, &loaded.hash);
    crate::patches::bound(&loaded.image, &loaded.hash)?;
    // The patched image, to compare two builds' patches (docs/without-wine.md). It holds the title's code.
    if let Some(to) = std::env::var_os("SILICA_MAP_DUMP") {
        let size = loaded.image.info().size_of_image as usize;
        // SAFETY: the mapped image, which no thread changes.
        std::fs::write(to, unsafe { std::slice::from_raw_parts(loaded.base as *const u8, size) })?;
    }
    println!("ready          every step before the title's entry is done");
    Ok(())
}

/// Maps, patches and binds the executable and the game's DLLs; runs nothing of them.
pub fn load(exe: &Path, wide: Option<&Path>) -> Result<Loaded> {
    let original = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let prepared = silica_loader::prepare(&original)?;
    let hash = prepared.original_hash.to_hex();
    let known = silica_game::identify(&hash);
    match known {
        Some(b) => println!("build          {} ({hash})", b.label),
        None => println!("build          unknown ({hash})"),
    }
    let masked = silica_loader::masked::masked_stores(&prepared.info, &original);
    println!("masked stores  {}", silica_loader::masked::summary(&masked));

    // The executable first: its implicit TLS gets index 0, as an exe's under
    // Windows, so its `gs:[0x58]` loads need no redirect (tls.rs does that
    // under Wine, where the image is mapped as a DLL).
    teb::current();
    let resolve = |_: &str, _: &str| None;
    let name = exe.file_name().map_or("title.exe".into(), |n| n.to_string_lossy().into_owned());
    let m = image::load_bytes(&prepared.bytes, &exe.display().to_string(), &name, &resolve, PLACE)?;
    let base = m.base;
    if let Some(tls) = &prepared.info.tls {
        let _ = m.tls_callbacks.set(tls.callback_rvas.iter().map(|&r| base + r as usize).collect());
    }
    // Where the hooks shared with Wine find the title's thread data.
    #[cfg(target_arch = "x86_64")]
    silica_loader::native_tls::set(teb::gs_offset(), m.tls_index.unwrap_or(0) as u32);
    #[cfg(target_arch = "aarch64")]
    silica_loader::native_tls::set(|| teb::current() as usize, m.tls_index.unwrap_or(0) as u32);
    println!("mapped at      {base:#x} (preferred {:#x})", prepared.info.image_base);
    println!(
        "gs reads       {} rewritten to TEB thunks, {} other gs forms left; implicit TLS index {:?}",
        m.gs_rewritten, m.gs_other, m.tls_index
    );

    // Before any other patch of the title's code (run.rs says why).
    crate::subrender::recording_threads(&hash, base);
    println!("clwb loops     {} made NOPs", silica_loader::nop_clwb_loops(base as u64, &prepared.info));
    if let Some(b) = known {
        let n = silica_loader::translate_clear_loops(base, &prepared.info, b.clear_line_loops);
        println!("clzero loops   {n} translated to ordinary stores");
        let n = silica_loader::translate_insertq(base, &prepared.info, b.insertq_sites);
        println!("insertq        {n} of {} translated to SSE2", b.insertq_sites.len());
        for p in b.hang_watchdog {
            if silica_loader::patch_code(base as u64, p.rva, p.original, p.replacement) {
                println!("hang watchdog  off at +{:#x}", p.rva);
            } else {
                println!("hang watchdog  left on: unexpected bytes at +{:#x}", p.rva);
            }
        }
    }
    // The masked stores and the eight plain 256-bit ones of 1.0.2.1 (run.rs); the play script's `all` means both here,
    // where the title always runs under Rosetta.
    let mut which = std::env::var("SILICA_PATCH_MASKED").ok().filter(|w| w != "all");
    if which.is_none() && hash.as_str() == "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93" {
        which = Some("all,1e09b31,1e09b37,259509f,25950a5,1e759f0,1e759f7,1e759fe,1e75a05".into());
    }
    if let Some(which) = silica_loader::masked::choice(which, true) {
        let wanted = silica_loader::masked::wanted_from(Some(&which));
        let n = silica_loader::masked::patch(base as u64, &prepared.info, &original, &wanted);
        println!("masked stores  {n} patched to plain stores");
    }
    if let Some(list) = wide {
        let (n, refused) = silica_loader::wide::patch(base as u64, list);
        println!("wide stores    {n} split into 128-bit halves ({refused} refused)");
    }
    crate::patches::apply(base as u64, prepared.info.size_of_image, &hash);

    // The game's own DLLs the executable imports, mapped natively, their dependencies first.
    let dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
    *host::GAME_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir.clone());
    host::note_path(base, &exe.display().to_string());
    let mut order = Vec::new();
    for module in &prepared.info.imports {
        shipped(&dir, &module.dll, &mut order);
    }
    let mut report = Vec::new();
    for name in &order {
        let path = dir.join(name);
        let bytes = std::fs::read(&path)?;
        let info = silica_pe::ImageInfo::parse(&bytes)?;
        let tally = tally(&info.imports);
        let m = image::load(&path, name, &|d, s| Some(bind(d, s)))?;
        host::note_path(m.base, &path.display().to_string());
        report.push((name.clone(), m.base, tally));
    }

    // The executable's imports, bound as the DLLs' were: ours, then the mapped DLLs' exports, else a stub.
    let tally_exe = tally(&prepared.info.imports);
    for module in &prepared.info.imports {
        for e in &module.entries {
            let sym = symbol(&e.symbol);
            let slot = (base + e.iat_slot_rva as usize) as *mut u64;
            let f = bind(&module.dll, &sym);
            // SAFETY: the IAT slot inside the mapped image.
            unsafe { slot.write_unaligned(f as u64) };
        }
    }
    println!(
        "imports        {:>4} ours, {:>4} from the game's DLLs, console: {:>3} HLE natively, {:>3} HLE missing; {:>3} missing: {name}",
        tally_exe.ours, tally_exe.module, tally_exe.hle_native, tally_exe.hle, tally_exe.missing.len()
    );
    for (dll, _, t) in &report {
        println!(
            "               {:>4} ours, {:>4} from the game's DLLs, console: {:>3} HLE natively, {:>3} HLE missing; {:>3} missing: {dll}",
            t.ours, t.module, t.hle_native, t.hle, t.missing.len()
        );
    }
    let mut console: Vec<String> = tally_exe.hle_missing.clone();
    for (_, _, t) in &report {
        console.extend(t.hle_missing.iter().cloned());
    }
    console.sort();
    console.dedup();
    if !console.is_empty() {
        println!("HLE missing    {}", console.join(" "));
    }
    let mut missing: Vec<String> = tally_exe.missing.clone();
    for (_, _, t) in &report {
        missing.extend(t.missing.iter().cloned());
    }
    missing.sort();
    missing.dedup();
    if !missing.is_empty() {
        println!("missing        {}", missing.join(" "));
    }

    // The original header's: `prepare` clears it (Wine maps the image as a DLL).
    let entry = base + silica_pe::ImageInfo::parse(&original)?.entry_rva as usize;
    // SAFETY: mapped above, for as long as the process runs.
    let image = unsafe { silica_loader::LoadedImage::mapped_at(base, exe.to_path_buf(), prepared.info.clone()) };
    Ok(Loaded { base, image, hash: hash.as_str().to_owned(), entry, dir, dlls: report.into_iter().map(|(n, b, _)| (n, b)).collect() })
}

#[cfg(test)]
mod tests {
    /// The title's `VirtualFree` is the HLE's, under every name it is imported
    /// by, and the launcher's plain one is not what it gets.
    #[test]
    fn the_title_frees_memory_through_the_hle() {
        let plain = crate::host::resolve("kernel32.dll", "VirtualFree").expect("ours");
        for dll in ["KERNEL32.dll", "kernelbase.dll", "api-ms-win-core-memory-l1-1-0.dll"] {
            let hook = super::title_hook(dll, "VirtualFree").expect("the HLE's");
            assert_ne!(hook, plain, "{dll}");
            assert_eq!(super::bind(dll, "VirtualFree"), hook, "{dll}");
        }
        assert_eq!(super::title_hook("kernel32.dll", "VirtualAlloc"), None);
    }
}
