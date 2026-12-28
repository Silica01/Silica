//! `silica-mac run <game.exe> [--bridge <dir>]`: the title without Wine
//! (stage 5 of docs/without-wine.md). As `map`, then as the Windows
//! runner's `run` (apps/silica/src/run.rs): the HLE's drives, title and
//! caches, the game's DLLs attached, and the executable's entry on a thread
//! of the title's; AppKit keeps the main thread and the window the Metal
//! bridge draws into.

use std::path::{Path, PathBuf};

use crate::{host, image, map, native, teb};

/// The title's main thread: a console title's main thread has 1 MiB of
/// stack reserved by its image; ours is larger, as Wine's committed stack is.
const MAIN_STACK: usize = 64 << 20;

/// The console the title sees (`--console`), Series X without it as under
/// Wine. On a Series S the title draws its interface on a 3840x2160 plane of
/// its own, shown scaled over the world's (the play script's two switches);
/// on a Series X straight into the output, where its fixed sizes, meant for
/// 3840x2160, come out three times too large at 1280x720.
pub fn console(name: Option<&str>) -> anyhow::Result<()> {
    use silica_hle::console::{Console, set};
    match name {
        None | Some("series-x") => set(Console::SeriesX),
        Some("series-s") => {
            set(Console::SeriesS);
            for (name, value) in [("SILICA_PRESENT_PLANE", "0"), ("SILICA_PRESENT_COMPOSITE", "1")] {
                if std::env::var_os(name).is_none() {
                    // SAFETY: the program's start; no other thread runs yet.
                    unsafe { std::env::set_var(name, value) };
                }
            }
        }
        Some(other) => anyhow::bail!("--console {other}: expected series-x or series-s"),
    }
    Ok(())
}

pub fn run(exe: PathBuf, wide: Option<PathBuf>, bridge: PathBuf) -> ! {
    crate::ahead::metal_defaults(&bridge);
    native::app(Box::new(move || match start(&exe, wide.as_deref()) {
        Ok(code) => {
            println!("title exited with {code}");
            code as i32
        }
        Err(e) => {
            eprintln!("silica-mac run: {e:#}");
            2
        }
    }))
}

/// The title's id, its folders and the console's fixed drives.
pub fn know_title(loaded: &map::Loaded, cfg: &silica_core::Config) -> anyhow::Result<()> {
    let manifest = std::fs::read_to_string(loaded.dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = silica_hle::runtime::Title::from_manifest(&manifest);
    let storage = cfg.data_subdir(&format!("{:08X}/storage", title.id))?;
    println!("title          {:08X}, storage {} ({} MB)", title.id, storage.display(), title.storage_bytes >> 20);
    // The console's fixed drives: the package as `G:`, temporary files `T:`.
    silica_hle::modules::files::mount_at('G', &loaded.dir);
    let temp = cfg.data_subdir(&format!("{:08X}/temp", title.id))?;
    silica_hle::modules::files::mount_at('T', &temp);
    silica_hle::runtime::set_title(silica_hle::runtime::Title { storage, ..title });
    Ok(())
}

/// `SILICA_END_AFTER=<seconds>` (tests): ends the program that long after the title's entry, as its own exit does.
fn end_after() {
    let Some(seconds) = std::env::var("SILICA_END_AFTER").ok().and_then(|s| s.trim().parse::<u64>().ok()) else { return };
    let _ = std::thread::Builder::new().name("end after".into()).spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(seconds));
        let [taken, missed] = [&host::audio::TAKEN, &host::audio::MISSED].map(|n| n.load(std::sync::atomic::Ordering::Relaxed));
        println!("ended by SILICA_END_AFTER={seconds}; sound: {taken} frames played, {missed} of them silence in a playing stream");
        silica_hle::modules::gameinput::shutdown();
        std::process::exit(0)
    });
}

fn start(exe: &Path, wide: Option<&Path>) -> anyhow::Result<u32> {
    silica_core::logging::init("info");
    // Faults and raised exceptions go through our dispatcher (SEH, vectored handlers).
    crate::seh::install();
    crate::teb::for_every_thread();
    crate::seh::install_step_over();
    // The console's AMD-only instructions (monitorx, mwaitx, rdpru, clzero,
    // SSE4a) emulated as under Wine: the loader's handler, first in line.
    crate::seh::add_vectored(true, silica_loader::amd_only_handler as *const () as usize);
    // Our own crates' module lookups go to the launcher's modules.
    let _ = silica_os::win::MODULES.set(host::hook_module);
    let _ = silica_os::win::EXPORTS.set(host::hook_export);
    let _ = silica_os::exports::MODULE_PATHS.set(host::hook_path);
    let _ = silica_os::exports::KEYBOARD.set(native::keyboard());
    let _ = silica_os::exports::PADS.set(native::xinput_pads());

    if !native::open_window(1920, 1080, "Grand Theft Auto VI") {
        anyhow::bail!("no window");
    }
    native::display_awake(true);
    // The Metal backend presents to this window (the bridge's macdrv
    // functions answer handle 1 with it), and its frame answers GetWindowRect.
    silica_gpu::set_native_window(1);
    let _ = silica_os::exports::WINDOW_RECT.set(native::window_rect);
    // Handles our crates take over as files (DirectStorage's) become descriptors.
    let _ = silica_os::os_win::TAKE_HANDLE.set(host::handles::take_file);
    host::sync::share_events();
    silica_os::keep::start();
    host::threads::spare_title();

    let cfg = silica_core::Config::load()?;
    silica_hle::modules::fidelityfx::use_host_dir(cfg.fidelityfx_dir.as_deref());
    let loaded = map::load(exe, wide)?;
    silica_hle::runtime::set_main_image(loaded.base);
    silica_hle::runtime::set_image_path(loaded.base, exe);
    silica_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?);
    know_title(&loaded, &cfg)?;
    println!("console        {}", silica_hle::console::current().name());
    for (name, base) in &loaded.dlls {
        silica_hle::runtime::set_image_path(*base, &loaded.dir.join(name));
        crate::image::note_for_gpu(*base);
    }

    crate::patches::with_title(loaded.base, loaded.image.info().size_of_image as usize, &loaded.hash);
    crate::patches::bound(&loaded.image, &loaded.hash)?;
    crate::patches::watch();
    crate::vmcheck::start();

    // The title's thread: its TEB, the DLLs' process attach, then the entry.
    let dlls = loaded.dlls.clone();
    let entry = loaded.entry;
    let main = std::thread::Builder::new().name("title main".into()).stack_size(MAIN_STACK).spawn(move || {
        teb::current();
        for (name, base) in &dlls {
            let m = image::modules().find(|m| m.base == *base).expect("mapped");
            let ok = image::attach(m);
            println!("DllMain        {name}: {}", if ok { "ok" } else { "returned FALSE" });
        }
        // The executable's TLS callbacks for process attach, before its entry.
        if let Some(exe) = image::modules().find(|m| m.name.to_ascii_lowercase().ends_with(".exe")) {
            println!("tls callbacks  {} in {}", exe.tls_callbacks.get().map_or(0, Vec::len), exe.name);
            image::tls_callbacks(exe, 1);
        }
        println!("entry          {entry:#x}: the title runs");
        host::threads::title_main();
        type Entry = unsafe extern "win64" fn() -> u32;
        // SAFETY: the executable's entry point, imports bound, called as Windows calls it.
        unsafe { std::mem::transmute::<usize, Entry>(entry)() }
    })?;
    end_after();
    let code = main.join().map_err(|_| anyhow::anyhow!("the title's main thread panicked"));
    // The pad's triggers and motors are let go.
    silica_hle::modules::gameinput::shutdown();
    code
}
