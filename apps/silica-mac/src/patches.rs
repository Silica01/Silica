//! The title patches the play script asks for by `SILICA_*` switch, applied
//! as the Wine launcher does (apps/silica/src/run.rs) and reported with the
//! same lines, in its order. The patches are silica-loader's and the hooks
//! apps/silica's own files (main.rs); each checks the bytes it replaces.
//! Left out: the hitch stacks, the pool watch and the profile, which are off
//! unless asked for.

use silica_hle::console::{Console, current};
use silica_loader::LoadedImage;
use silica_loader::stream_budget;
use silica_loader::{map_budget, map_evict, probe_guard, srl_slice, time_step, upscaler_patch};

fn switch(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Patches the image mapped at `base`, `size` bytes of the build `hash`,
/// before anything of it runs.
pub fn apply(base: u64, size: u32, hash: &str) {
    let at = base as usize;
    heap_reports(at, size as usize);
    if switch("SILICA_GUARD_LOOKUP").as_deref() == Some("1") {
        match probe_guard::patch(base) {
            Ok(()) => println!("lookup guard   on: the lookup at +0x50eb750 gives up when its key is absent"),
            Err(why) => println!("lookup guard   not applied: {why}"),
        }
    }
    if let Some(k) = map_budget::wanted(switch(map_budget::SWITCH).as_deref()) {
        match map_budget::patch(base, k) {
            Ok(()) => println!("map budget     on: {} to {} us a frame for placing map pieces (the title's limits times {k})", 250 * k, 1250 * k),
            Err(why) => println!("map budget     not applied: {why}"),
        }
    }
    crate::wc_heap::on_demand(hash, at);
    if let Some(stage) = switch(crate::mips::SWITCH).and_then(|v| v.trim().parse::<u32>().ok()).filter(|&s| s > 0) {
        match crate::mips::install(hash, at, stage) {
            Ok(()) => println!("mips on card   on: the title's mip streaming is replaced, streamed levels live on the GPU only"),
            Err(why) => println!("mips on card   not applied: {why}"),
        }
    }
    let budget = stream_budget::wanted(switch(stream_budget::SWITCH).as_deref());
    let arena = crate::pager::asked()
        && match crate::pager::install(hash, at, budget) {
            Ok(()) => {
                println!("pager arena    on: the title's stream pool is not made; its pager hands out an arena committed in steps of 32 MiB");
                true
            }
            Err(why) => {
                println!("pager arena    not applied: {why}");
                false
            }
        };
    crate::streamed::hear(hash, at, arena);
    if let Some(bytes) = budget.filter(|_| !arena) {
        let smaller_pool = switch(stream_budget::POOL_SWITCH).is_some_and(|v| v != "0");
        match stream_budget::patch(base, bytes, smaller_pool) {
            Ok(()) => println!("stream budget  on: {} MB where the title's own is higher", bytes >> 20),
            Err(why) => println!("stream budget  not applied: {why}"),
        }
    }
    if let Some(k) = srl_slice::wanted(switch(srl_slice::SWITCH).as_deref()) {
        match srl_slice::patch(base, k) {
            Ok(us) => println!("request slice  on: {us} us a frame for a time-sliced request list (the title's 500; asked for times {k}, took times {})", us / 500),
            Err(why) => println!("request slice  not applied: {why}"),
        }
    }
    if let Some(seconds) = time_step::wanted(switch(time_step::SWITCH).as_deref()) {
        match time_step::patch(base, seconds) {
            Ok(step) => println!("time step      on: the title's clamped timers step up to {step} s a frame (the title's 1/15 s; asked for {seconds})"),
            Err(why) => println!("time step      not applied: {why}"),
        }
    }
    if map_evict::wanted(switch(map_evict::SWITCH).as_deref()) {
        match map_evict::patch(base) {
            Ok(()) => println!("map evict      on: pieces let go of, 1.5 km from the player for 10 s, go while the building pool is half full"),
            Err(why) => println!("map evict      not applied: {why}"),
        }
    }
    // What depends on the console the title sees (`--console`).
    let series_s = matches!(current(), Console::SeriesS);
    let fidelityfx = silica_hle::registry().iter().any(|m| m.serves("amd_fidelityfx_loader_xbox.dll"));
    if let Some(line) = upscaler_patch::at_start(series_s, switch(upscaler_patch::SWITCH).as_deref(), hash, fidelityfx, base, size) {
        println!("upscaler       {line}");
    }
}

/// The title's stores of descriptor records tell the layer the slots they
/// write; without it every heap sync searches the written pages itself.
/// Its memcpy and memmove tell too (`map::bind`).
fn heap_reports(base: usize, size: usize) {
    use silica_gpu::heap_reports as reports;
    use silica_loader::descriptor_sites::{MARKS_LEN, SITES, SWITCH, apply};
    const _: () = assert!(MARKS_LEN == reports::MARKS_LEN);
    if !reports::wanted() {
        return;
    }
    // SAFETY: the mapped title image, which stays mapped; nothing of it has run, and the cells are a static.
    let done = unsafe { apply(base, size, reports::marks_address(), &SITES) };
    match done {
        Ok(n) => println!("heap reports   on ({SWITCH}): {n} of {} descriptor record stores of the title tell the layer their slots", SITES.len()),
        Err(why) => println!("heap reports   the title's descriptor record stores are not patched: {why}; heap syncs look at the written pages"),
    }
    reports::hooked(base, size, done.unwrap_or(0), SITES.len());
}

/// What needs the title's id and folders (`silica_hle::runtime::set_title`): the settings file with its hooks, the
/// output size, and the hooks run.rs places once those are known. Nothing of the title has run.
pub fn with_title(base: usize, size: usize, hash: &str) {
    silica_hle::vehicle_seat::install(hash, base);
    if silica_hle::modules::gameinput::pc_keymap_enabled() {
        // SAFETY: the mapped title image, which stays mapped; no title thread runs yet.
        unsafe { silica_hle::play_hooks::install(hash, base) };
    }
    // SAFETY: the mapped title image, which stays mapped; no title thread runs yet.
    unsafe { crate::handle_table::install(base) };
    crate::hooks::fence_wait(hash, base);
    // The sound output kept open over short stalls. SAFETY: as above.
    unsafe { silica_hle::modules::audio::steady::install(hash, base) };
    // SAFETY: as above.
    unsafe { silica_loader::title_fixes::install(base, size) };
    if switch("SILICA_SETTINGS_MENU").is_some_and(|v| !v.is_empty() && v != "0") {
        let file = silica_hle::runtime::title().settings_file();
        let row = std::fs::read_to_string(&file).ok().and_then(|text| {
            text.lines().find_map(|l| l.trim().strip_prefix("resolution")?.trim_start().strip_prefix('=').map(|v| v.trim().to_owned()))
        });
        silica_hle::settings::load(file, true);
        crate::hooks::settings(hash, base);
        crate::hooks::lod_scale(hash, base);
        crate::hooks::population(hash, base);
        crate::hooks::upscaler_mode(hash, base);
        let asked = switch("SILICA_RESOLUTION").or(row);
        if let Some((w, h)) = asked.as_deref().and_then(silica_loader::resolution::parse_output) {
            // The Series S profile's back buffers hold 1920x1080 at most (run.rs).
            if !matches!(current(), Console::SeriesS) || w * h <= 1920 * 1080 {
                silica_loader::resolution::settings_ask((w, h));
                println!("resolution     the settings' {w}x{h} is used");
            } else {
                println!("resolution     the settings' {w}x{h} is not used: the Series S profile's back buffers hold 1920x1080 at most");
            }
        }
    }
    // SAFETY: as above.
    unsafe { silica_loader::resolution::apply_asked(base, size) };
}

/// The hooks of the title's imports and calls, once those are bound and before it runs.
pub fn bound(image: &LoadedImage, hash: &str) -> anyhow::Result<()> {
    // SAFETY: bound, before any title thread starts; each checks the code it replaces.
    unsafe { crate::vehicle_notch::install(image) };
    let gestures = switch("SILICA_DUALSENSE_MAP").as_deref() == Some("1") && silica_hle::modules::gameinput::native_dualsense_requested();
    if gestures || silica_hle::modules::gameinput::pc_keymap_enabled() {
        // SAFETY: as above.
        match unsafe { crate::pad_map::install(image, gestures) } {
            Ok(()) => println!("map            the mouse{} moves it", if gestures { " and the DualSense's touchpad" } else { "" }),
            Err(e) => println!("map            neither the mouse nor a touchpad moves it ({e})"),
        }
    }
    if silica_hle::bvh::wanted() {
        crate::title_setup::bvh_builder(image)?;
        crate::hooks::bvh_failures(hash, image.base());
        if silica_hle::bvh::frees_wanted() {
            crate::hooks::bvh_memory(hash, image.base());
        }
    }
    if let Some(build) = silica_game::identify(hash)
        && let Some(style) = crate::title_setup::prompt_style()
    {
        // SAFETY: as above.
        match unsafe { silica_game::prompts::hook::install(image, build.key_prompts, style) } {
            Ok(()) => println!("prompts        {style:?}: hook placed"),
            Err(refused) => println!("prompts        {style:?}: {refused}"),
        }
    }
    silica_hle::modules::gameinput::install_dualsense_triggers();
    Ok(())
}

/// The threads that go with the patches, once the title may run.
pub fn watch() {
    if switch("SILICA_GUARD_LOOKUP").as_deref() == Some("1") {
        probe_guard::watch();
    }
}
