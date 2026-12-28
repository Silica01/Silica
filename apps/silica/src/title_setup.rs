//! What both launchers do to the mapped title before it runs: `run.rs` under Wine and the native one
//! (apps/silica-mac), which takes this file and the other hooks' by path.

use anyhow::Result;

/// mac (`SILICA_METAL_RT=1`): the title's calls into the console's
/// ray-tracing structure builder (`XboxBvhBuilder.dll`) go through `silica_gpu::bvh`, which
/// calls the DLL's own function and reads the same description for a Metal structure. The
/// DLL's functions still run, and the title's structure memory's two functions
/// are not detoured. Only if all four imports are there and bound; else no import is touched.
pub(crate) fn bvh_builder(image: &silica_loader::LoadedImage) -> Result<()> {
    use silica_hle::bvh;
    const DLL: &str = "xboxbvhbuilder";
    let imports = [
        ("?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@", bvh::prebuild as *const () as usize),
        ("?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@", bvh::build as *const () as usize),
        ("?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@", bvh::rehydrate as *const () as usize),
        ("?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@", bvh::copy as *const () as usize),
    ];
    // All four first: one missing, or bound to nothing (every hook calls on), leaves every
    // slot as it was.
    let bound = |symbol: &str| image.bound_import(DLL, symbol).is_some_and(|(_, at)| at != 0);
    if let Some((missing, _)) = imports.iter().find(|(symbol, _)| !bound(symbol)) {
        tracing::warn!("hook: none for the ray-tracing structure builder: no bound import {missing}");
        return Ok(());
    }
    let mut console = [0usize; 4];
    for (slot, (symbol, entry)) in console.iter_mut().zip(imports) {
        *slot = image.hook_import(DLL, symbol, entry)?.unwrap_or(0);
        tracing::debug!("hook: {symbol} (Metal structures beside the console's)");
    }
    bvh::now_hooked(console);
    println!("metal rt       the structure builder's four calls are observed (SILICA_METAL_RT=1)");
    Ok(())
}

/// The button prompt style `SILICA_PROMPTS`, or else the menu's "Button icons", asks for (see `run`): `None` keeps the
/// title's own Xbox prompts. With `keys` the bound keys are handed to the pictures.
pub(crate) fn prompt_style() -> Option<silica_game::prompts::Style> {
    use silica_game::prompts::Style;
    let asked = std::env::var("SILICA_PROMPTS").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| {
        silica_hle::modules::gameinput::icons_asked().to_owned()
    });
    match asked.trim().to_ascii_lowercase().as_str() {
        "xbox" => None,
        "keys" | "keyboard" | "pc" => {
            silica_game::prompts::use_bound_keys(silica_hle::modules::gameinput::prompt_keys());
            Some(Style::KeyCaps)
        }
        "playstation" | "ps" | "dualsense" => Some(Style::PlayStation),
        _ => {
            // The native pad connects after the bridge is made, later than this: it is asked for, so it counts.
            let native = silica_hle::modules::gameinput::native_dualsense_requested()
                && std::env::var("SILICA_GPU").is_ok_and(|v| v.eq_ignore_ascii_case("metal"));
            // Without Wine another pad may be in already: then its own symbols, unless it is a PlayStation pad too.
            let pad = silica_hle::modules::gameinput::launcher_pads_are_playstation()
                .unwrap_or_else(|| native || silica_hle::modules::gameinput::playstation_pad_present());
            tracing::info!(
                native_dualsense = native,
                playstation_pad = pad,
                "prompts: SILICA_PROMPTS=auto picked {}",
                if pad { "PlayStation symbols" } else { "the title's own" }
            );
            pad.then_some(Style::PlayStation)
        }
    }
}
