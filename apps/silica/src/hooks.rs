//! The hooks placed in the title's own code for the layer's settings: what
//! the build is `silica_game::hooks`, the detours are the loader's.
//! The title's pick of an upscaler is not detoured.

use std::sync::atomic::{AtomicUsize, Ordering};

/// `frame_settings_mgr_apply` as it was.
static SETTINGS_APPLY: AtomicUsize = AtomicUsize::new(0);
/// `frame_settings_mgr_needs_update` as it was.
static SETTINGS_ASK: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_settings_mgr_apply(manager, settings, flag)`: the
/// layer's settings go into the block (`silica_hle::settings`), then the
/// function applies it. Every reader of the settings reads them from the
/// block this makes current.
extern "system" fn settings_applied(manager: usize, settings: usize, flag: u32) -> u64 {
    // SAFETY: the title's settings block, 0x6F8 bytes, which it is about to
    // read whole on this thread.
    unsafe { silica_hle::settings::applying(settings as *mut u8) };
    // SAFETY: the function as it was, with its own arguments.
    let original: extern "system" fn(usize, usize, u32) -> u64 =
        unsafe { std::mem::transmute(SETTINGS_APPLY.load(Ordering::Acquire)) };
    original(manager, settings, flag)
}

/// In place of `frame_settings_mgr_needs_update(manager)`, the condition
/// of the update's node: a change of the layer's settings that takes
/// effect in this run goes to the manager's set first
/// (`silica_hle::settings::asking`), then the condition answers with what
/// the set left pending. One argument in rcx; `al` returned.
extern "system" fn settings_asked(manager: usize) -> u64 {
    // SAFETY: the title's settings manager, at the entry of its update's
    // condition.
    unsafe { silica_hle::settings::asking(manager) };
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(SETTINGS_ASK.load(Ordering::Acquire)) };
    original(manager)
}

/// Detours the title's settings apply and its settings manager's update
/// in the image at `base`, if it is a build we have them for: the layer's
/// settings (the settings file and the menu, `silica_hle::settings`,
/// among them the frame-rate cap of `SILICA_FRAME_RATE`) reach the title
/// at its own points. Call before the title runs, after the settings are
/// loaded.
pub fn settings(blake3_hex: &str, base: usize) {
    let Some(m) = silica_game::hooks::hooks(blake3_hex).and_then(|h| h.settings.as_ref()) else {
        tracing::warn!("hook: none for this build (frame_settings_mgr_apply): the title's settings are not changed");
        return;
    };
    let f = &m.apply;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet.
    match unsafe {
        silica_loader::detour(base + f.rva, f.entry, f.rip_relative, settings_applied as *const () as usize, &SETTINGS_APPLY)
    } {
        Ok(()) => tracing::debug!("hook: frame_settings_mgr_apply at title+{:#x} (settings)", f.rva),
        Err(e) => {
            tracing::warn!("settings: frame_settings_mgr_apply at title+{:#x} not placed: {e}; the title's settings are not changed", f.rva);
            return;
        }
    }
    let f = &m.needs_update;
    // SAFETY: as above.
    let live = match unsafe {
        silica_loader::detour(base + f.rva, f.entry, f.rip_relative, settings_asked as *const () as usize, &SETTINGS_ASK)
    } {
        Ok(()) => {
            tracing::debug!("hook: frame_settings_mgr_needs_update at title+{:#x} (settings changed while the title runs)", f.rva);
            true
        }
        Err(e) => {
            tracing::warn!("settings: frame_settings_mgr_needs_update at title+{:#x} not placed: {e}; every change waits for the next start", f.rva);
            false
        }
    };
    silica_hle::settings::hooked(m, live);
}

/// Holds the title's world LOD scale at the value the
/// `lod_scale` option asks for, in the image at `base`, if it is a build we
/// have it for (`silica_game::hooks::LodScale`). The title's LOD start-up
/// stores 1.0 into it and a subsystem init 0.0, about 40 s into a run, and
/// its per-frame consumer divides by it, so the option was lost for the
/// rest of the session. The check runs in the settings manager update's
/// condition, which the title asks every frame in the world; when that is
/// not hooked, a thread every half second instead. Nothing is written while
/// the option is at the title's own value. Call before the title runs,
/// after `settings`.
pub fn lod_scale(blake3_hex: &str, base: usize) {
    let Some(r) = silica_game::hooks::hooks(blake3_hex).and_then(|h| h.lod_scale.as_ref()) else {
        tracing::warn!("hook: none for this build (lod scale hold): the title's LOD start-up wins after it runs");
        return;
    };
    silica_hle::settings::lod_scale_at(base + r.scale);
    if silica_hle::settings::live() {
        return;
    }
    tracing::info!("settings: the update's condition is not watched: object detail distance held by a thread");
    let started = std::thread::Builder::new().name("silica-lod".to_owned()).spawn(|| {
        loop {
            silica_hle::settings::lod_scale_once();
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
    if let Err(error) = started {
        tracing::warn!("settings: object detail distance is not held, its thread did not start: {error}");
    }
}

/// `xmem_alloc_wc_256_or_break` and `xmem_free_bvh` as they were.
static BVH_ALLOC: AtomicUsize = AtomicUsize::new(0);
static BVH_FREE: AtomicUsize = AtomicUsize::new(0);

/// Beside `xmem_alloc_wc_256_or_break(size)`: the function as it was makes the block, and the
/// layer remembers it (`silica_gpu::bvh::structure_block`). The title's structure memory
/// stays the title's.
extern "system" fn bvh_alloc(size: u64) -> u64 {
    // SAFETY: the function as it was, which takes the size and returns the address.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(BVH_ALLOC.load(Ordering::Acquire)) };
    let at = original(size);
    silica_hle::bvh::structure_block(at, size);
    at
}

/// Beside `xmem_free_bvh(memory)`: the layer ends what it holds at the address
/// (`silica_gpu::bvh::structure_freed`), then the function as it was gives the memory back;
/// its `rax` is passed back.
extern "system" fn bvh_freed(memory: u64) -> u64 {
    silica_hle::bvh::structure_freed(memory);
    // SAFETY: the function as it was, which takes the address.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(BVH_FREE.load(Ordering::Acquire)) };
    original(memory)
}

/// mac (`SILICA_METAL_RT`): where the title counts its failed allocations of structure memory, for the
/// counters' line.
pub fn bvh_failures(blake3_hex: &str, base: usize) {
    if let Some(at) = silica_game::hooks::hooks(blake3_hex).and_then(|h| h.bvh_alloc_fail) {
        silica_hle::bvh::alloc_failures_at(base + at);
    }
}

/// mac (`SILICA_METAL_RT_FREE=1`): detours `xmem_alloc_wc_256_or_break`
/// and `xmem_free_bvh` in the image at `base`, both or neither (both entries compared first),
/// to observe them, and gives `silica_gpu::bvh` the structure arena's global. Call before the
/// title runs.
pub fn bvh_memory(blake3_hex: &str, base: usize) -> bool {
    let hooks = silica_game::hooks::hooks(blake3_hex);
    let (Some(alloc), Some(free), Some(arena)) = (hooks.and_then(|h| h.bvh_alloc), hooks.and_then(|h| h.bvh_free), hooks.and_then(|h| h.bvh_arena)) else {
        tracing::warn!("hook: none for this build (xmem_alloc_wc_256_or_break, xmem_free_bvh, g_mem_bvh_arena_q): SILICA_METAL_RT_FREE does nothing");
        return false;
    };
    // SAFETY: the image is mapped at `base`; each entry's bytes are read.
    let differs = [("xmem_alloc_wc_256_or_break", alloc), ("xmem_free_bvh", free)]
        .into_iter()
        .find(|(_, f)| unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } != f.entry);
    if let Some((name, f)) = differs {
        tracing::warn!("hook: {name} at title+{:#x} is not the code the table names: SILICA_METAL_RT_FREE does nothing", f.rva);
        return false;
    }
    silica_hle::bvh::arena_at(base + arena);
    if let Some(at) = hooks.and_then(|h| h.bvh_alloc_fail) {
        silica_hle::bvh::alloc_failures_at(base + at);
    }
    let placed = [
        ("xmem_alloc_wc_256_or_break", alloc, bvh_alloc as *const () as usize, &BVH_ALLOC),
        ("xmem_free_bvh", free, bvh_freed as *const () as usize, &BVH_FREE),
    ];
    for (name, f, hook, original) in placed {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`, its entry compared above, and
        // no title code runs yet. Each detour alone only observes and runs the function as it was.
        match unsafe { silica_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (Metal structures' frees)", f.rva),
            Err(e) => {
                tracing::warn!("hook: {name} at title+{:#x} not placed: {e}", f.rva);
                return false;
            }
        }
    }
    println!("metal rt       the title's structure memory's alloc and free are observed (SILICA_METAL_RT_FREE=1)");
    true
}

/// The FidelityFX object's render size as it was.
static FSR_RENDER_SIZE: AtomicUsize = AtomicUsize::new(0);
/// The frame reset's callback that sets the sizes, as it was.
static RESET_SIZES: AtomicUsize = AtomicUsize::new(0);
/// `frame_post_frame_token` as it was.
static POST_FRAME_TOKEN: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_reset_cb_output_render_size()`: what the settings ask
/// of the render size is taken (`silica_hle::settings::scale`
/// `resetting`), then the function itself, which asks the upscaler's
/// render size, as does every callback of the reset after it.
extern "system" fn reset_sizes() {
    silica_hle::settings::scale::resetting();
    // SAFETY: what the detour stored before this could be reached: the
    // function as it was, which takes nothing and returns nothing.
    let original: extern "system" fn() = unsafe { std::mem::transmute(RESET_SIZES.load(Ordering::Acquire)) };
    original()
}

/// In place of `frame_upscaler_fsr_render_size`: the function itself, then,
/// where the settings ask for one, a render size of ours over its results:
/// the part of the output size asked for, on the title's grid
/// (`silica_hle::settings::scale` `render_size`). With nothing asked the
/// title's own stands (0.6667 of the output as a Series S).
extern "system" fn fsr_render_size(fsr: usize, width: *mut i32, height: *mut i32, out_width: i32, out_height: i32) -> i32 {
    type Original = extern "system" fn(usize, *mut i32, *mut i32, i32, i32) -> i32;
    // SAFETY: what the detour stored before this could be reached: the
    // function as it was.
    let original: Original = unsafe { std::mem::transmute(FSR_RENDER_SIZE.load(Ordering::Acquire)) };
    let result = original(fsr, width, height, out_width, out_height);
    // SAFETY: the two results the title's function has just written.
    let own = unsafe { (width.read(), height.read()) };
    match silica_hle::settings::scale::render_size(out_width, out_height, own) {
        Some((w, h)) => {
            // SAFETY: as above.
            unsafe {
                width.write(w);
                height.write(h);
            }
            h
        }
        None => result,
    }
}

/// In place of `frame_post_frame_token(token)`, which the render thread
/// calls as it begins a frame: a change of the render size not yet taken
/// asks for the title's frame reset (`silica_hle::settings::scale`
/// `render_frame_begins`), then the function, which posts the item the
/// submit thread runs.
extern "system" fn frame_token_posting(token: u64) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(POST_FRAME_TOKEN.load(Ordering::Acquire)) };
    silica_hle::settings::scale::render_frame_begins();
    original(token)
}

/// Detours the render size of the title's FidelityFX path in the image at
/// `base`, the frame reset's callback that sets the sizes and the render
/// thread's posting of a frame's token, if it is a build we have them for:
/// the settings' upscaler mode is then the render size, and a change of it
/// is taken while the title runs (without the last two, at the next
/// start). Call before the title runs, after the settings are loaded.
pub fn upscaler_mode(blake3_hex: &str, base: usize) {
    let hooks = silica_game::hooks::hooks(blake3_hex);
    let Some(mode) = hooks.and_then(|h| h.upscaler_mode.as_ref()) else {
        tracing::warn!("hook: none for this build (frame_upscaler_fsr_render_size): the settings' upscaler mode is not used");
        return;
    };
    let f = &mode.render_size;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe { silica_loader::detour(base + f.rva, f.entry, f.rip_relative, fsr_render_size as *const () as usize, &FSR_RENDER_SIZE) } {
        Ok(()) => {
            silica_hle::settings::scale::size_hooked();
            tracing::debug!("hook: frame_upscaler_fsr_render_size at title+{:#x} (the settings' part of the output size)", f.rva);
        }
        Err(e) => {
            tracing::warn!("upscaler: frame_upscaler_fsr_render_size at title+{:#x} not placed: {e}; the settings' upscaler mode is not used", f.rva);
            return;
        }
    }
    // The frame reset and the render thread's frame begin: a change of the
    // settings while the title runs needs both, the start neither.
    let f = &mode.reset_sizes;
    // SAFETY: as above.
    match unsafe { silica_loader::detour(base + f.rva, f.entry, f.rip_relative, reset_sizes as *const () as usize, &RESET_SIZES) } {
        Ok(()) => {
            silica_hle::settings::scale::reset_hooked(base + mode.reset_request);
            tracing::debug!("hook: frame_reset_cb_output_render_size at title+{:#x} (the render size taken at the title's frame reset)", f.rva);
        }
        Err(e) => {
            tracing::warn!("upscaler: frame_reset_cb_output_render_size at title+{:#x} not placed: {e}; a change of the upscaler mode waits for the next start", f.rva);
            return;
        }
    }
    let Some(f) = hooks.and_then(|h| h.post_frame_token.as_ref()) else {
        tracing::warn!("hook: none for this build (frame_post_frame_token): a change of the upscaler mode waits for the next start");
        return;
    };
    // SAFETY: as above.
    match unsafe { silica_loader::detour(base + f.rva, f.entry, f.rip_relative, frame_token_posting as *const () as usize, &POST_FRAME_TOKEN) } {
        Ok(()) => {
            silica_hle::settings::scale::render_thread_hooked();
            tracing::debug!("hook: frame_post_frame_token at title+{:#x} (the render thread's frame begin)", f.rva);
        }
        Err(e) => tracing::warn!("upscaler: frame_post_frame_token at title+{:#x} not placed: {e}; a change of the upscaler mode waits for the next start", f.rva),
    }
}

// Population density (crowd and traffic options; `silica_hle::population`), ported from vodka
// (skuza-oss/vodka v0.5.5, `apps/larp/src/hooks.rs`, larpcity #2563; GPL-3.0-or-later).

/// The getters as they were.
static ORIG_PED_DESIRED_SCALE: AtomicUsize = AtomicUsize::new(0);
static ORIG_PED_DENSITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_PED_SCENARIO_DENSITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_VEHICLE_DENSITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_VEHICLE_PARKED_DENSITY: AtomicUsize = AtomicUsize::new(0);

/// The multipliers the detours read (f32 bits), kept by `silica_hle::population`.
static HOOK_CROWD_CAP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1.0_f32.to_bits());
static HOOK_CROWD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1.0_f32.to_bits());
static HOOK_TRAFFIC: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1.0_f32.to_bits());

/// A detour that calls the getter as it was and multiplies its `xmm0` by `$scale`. The flags are
/// kept as they were; the stack stays 16-byte aligned for the call (8 at entry, + 8 + 0x20).
#[cfg(target_arch = "x86_64")]
macro_rules! pop_density_hook {
    ($name:ident, $orig:ident, $scale:ident) => {
        #[unsafe(naked)]
        extern "C" fn $name() {
            core::arch::naked_asm!(
                "pushfq",
                "sub rsp, 0x20",
                "call qword ptr [rip + {orig}]",
                "vmulss xmm0, xmm0, dword ptr [rip + {scale}]",
                "add rsp, 0x20",
                "popfq",
                "ret",
                orig = sym $orig,
                scale = sym $scale,
            )
        }
    };
}

#[cfg(target_arch = "x86_64")]
pop_density_hook!(ped_desired_scale_hook, ORIG_PED_DESIRED_SCALE, HOOK_CROWD_CAP);
#[cfg(target_arch = "x86_64")]
pop_density_hook!(ped_density_hook, ORIG_PED_DENSITY, HOOK_CROWD);
#[cfg(target_arch = "x86_64")]
pop_density_hook!(ped_scenario_density_hook, ORIG_PED_SCENARIO_DENSITY, HOOK_CROWD);
#[cfg(target_arch = "x86_64")]
pop_density_hook!(vehicle_density_hook, ORIG_VEHICLE_DENSITY, HOOK_TRAFFIC);
#[cfg(target_arch = "x86_64")]
pop_density_hook!(vehicle_parked_density_hook, ORIG_VEHICLE_PARKED_DENSITY, HOOK_TRAFFIC);

/// The five detours' addresses, in the order of the macro uses above.
#[cfg(target_arch = "x86_64")]
fn pop_density_hook_addrs() -> [usize; 5] {
    [
        ped_desired_scale_hook as *const () as usize,
        ped_density_hook as *const () as usize,
        ped_scenario_density_hook as *const () as usize,
        vehicle_density_hook as *const () as usize,
        vehicle_parked_density_hook as *const () as usize,
    ]
}

/// arm64ec (native ARM64 Wine): the title's callers are x86-64 code, and arm64ec builds no x86-64
/// naked functions, so the same five detours are written as x86-64 bytes into executable memory
/// (the approach of the original project f788711): `pushfq; sub rsp, 0x20; mov rax, &orig; call [rax];
/// mov rax, &scale; mulss xmm0, [rax]; add rsp, 0x20; popfq; ret`.
#[cfg(not(target_arch = "x86_64"))]
fn pop_density_hook_addrs() -> [usize; 5] {
    use std::sync::OnceLock;
    use std::sync::atomic::AtomicU32;
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const PAGE_READWRITE: u32 = 0x04;
    const PAGE_EXECUTE_READ: u32 = 0x20;
    #[link(name = "kernel32")]
    unsafe extern "system" /* host */ {
        fn VirtualAlloc(addr: *const core::ffi::c_void, size: usize, ty: u32, prot: u32) -> *mut core::ffi::c_void;
        fn VirtualProtect(addr: *const core::ffi::c_void, size: usize, prot: u32, old: *mut u32) -> i32;
    }
    const STRIDE: usize = 64;
    static SLAB: OnceLock<usize> = OnceLock::new();
    let base = *SLAB.get_or_init(|| {
        let pairs: [(&AtomicUsize, &AtomicU32); 5] = [
            (&ORIG_PED_DESIRED_SCALE, &HOOK_CROWD_CAP),
            (&ORIG_PED_DENSITY, &HOOK_CROWD),
            (&ORIG_PED_SCENARIO_DENSITY, &HOOK_CROWD),
            (&ORIG_VEHICLE_DENSITY, &HOOK_TRAFFIC),
            (&ORIG_VEHICLE_PARKED_DENSITY, &HOOK_TRAFFIC),
        ];
        let size = pairs.len() * STRIDE;
        // SAFETY: a private slab for five 64-byte stubs, written, then made executable and read-only.
        unsafe {
            let mem = VirtualAlloc(std::ptr::null(), size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as *mut u8;
            assert!(!mem.is_null(), "VirtualAlloc failed for the population density stubs");
            for (i, &(orig, scale)) in pairs.iter().enumerate() {
                let mut stub = [0xCCu8; STRIDE];
                stub[0..5].copy_from_slice(&[0x9C, 0x48, 0x83, 0xEC, 0x20]);
                stub[5..7].copy_from_slice(&[0x48, 0xB8]);
                stub[7..15].copy_from_slice(&(orig as *const AtomicUsize as u64).to_le_bytes());
                stub[15..17].copy_from_slice(&[0xFF, 0x10]);
                stub[17..19].copy_from_slice(&[0x48, 0xB8]);
                stub[19..27].copy_from_slice(&(scale as *const AtomicU32 as u64).to_le_bytes());
                stub[27..31].copy_from_slice(&[0xF3, 0x0F, 0x59, 0x00]);
                stub[31..37].copy_from_slice(&[0x48, 0x83, 0xC4, 0x20, 0x9D, 0xC3]);
                std::ptr::copy_nonoverlapping(stub.as_ptr(), mem.add(i * STRIDE), STRIDE);
            }
            let mut old = 0;
            VirtualProtect(mem.cast(), size, PAGE_EXECUTE_READ, &mut old);
            mem as usize
        }
    });
    [base, base + STRIDE, base + 2 * STRIDE, base + 3 * STRIDE, base + 4 * STRIDE]
}

/// Detours the title's population density getters in the image at `base`, so the crowd and
/// traffic density options scale spawns live. A group whose detours are not all placed stays at
/// 100 %. Call before the title runs.
pub fn population(blake3_hex: &str, base: usize) {
    let Some(p) = silica_game::hooks::hooks(blake3_hex).and_then(|h| h.population.as_ref()) else {
        tracing::warn!("hook: none for this build (population): the crowd and traffic density options do nothing");
        silica_hle::population::mark_hooked(false, false);
        return;
    };
    let place = |name: &str, f: &silica_game::hooks::Function, hook: usize, slot: &AtomicUsize| -> bool {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`, its prologues
        // checked by `detour`, and no title code runs yet.
        match unsafe { silica_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, slot) } {
            Ok(()) => {
                tracing::debug!("hook: {name} at title+{:#x} (population)", f.rva);
                true
            }
            Err(e) => {
                tracing::warn!("hook: {name} at title+{:#x} not placed: {e} (population)", f.rva);
                false
            }
        }
    };
    let hook_addrs = pop_density_hook_addrs();
    let crowd = [
        ("ped desired scale", &p.ped_desired_scale, hook_addrs[0], &ORIG_PED_DESIRED_SCALE),
        ("ped density", &p.ped_density, hook_addrs[1], &ORIG_PED_DENSITY),
        ("ped scenario density", &p.ped_scenario_density, hook_addrs[2], &ORIG_PED_SCENARIO_DENSITY),
    ];
    let traffic = [
        ("vehicle density", &p.vehicle_density, hook_addrs[3], &ORIG_VEHICLE_DENSITY),
        ("vehicle parked density", &p.vehicle_parked_density, hook_addrs[4], &ORIG_VEHICLE_PARKED_DENSITY),
    ];
    let crowd_placed = crowd.iter().take_while(|&&(n, f, h, o)| place(n, f, h, o)).count();
    let traffic_placed = traffic.iter().take_while(|&&(n, f, h, o)| place(n, f, h, o)).count();
    let (crowd_ok, traffic_ok) = (crowd_placed == crowd.len(), traffic_placed == traffic.len());
    if !crowd_ok {
        tracing::warn!("hook: crowd population hooks incomplete ({crowd_placed} of {}); crowd density stays at 100 %", crowd.len());
    }
    if !traffic_ok {
        tracing::warn!("hook: traffic population hooks incomplete ({traffic_placed} of {}); traffic density stays at 100 %", traffic.len());
    }
    tracing::info!(crowd_ok, traffic_ok, "hook: population density getters");
    silica_hle::population::mark_hooked(crowd_ok, traffic_ok);
    silica_hle::population::set_hook_targets(&HOOK_CROWD_CAP, &HOOK_CROWD, &HOOK_TRAFFIC);
}

// The title's fence wait (from vodka, `apps/larp/src/hooks.rs`, larpcity #4477; GPL-3.0-or-later): a value
// already reached, or reached within a short spin, returns at once, with no event and no wineserver call.
// Anything else takes the title's own wait, which asks our fence (`completed`, `SetEventOnCompletion`) and so
// still lets held work run and settles unwaited submissions: vodka's WaitOnAddress wait is left out for that.

static FENCE_WAIT_ORIG: AtomicUsize = AtomicUsize::new(0);
static FENCE_DEFAULT_COMPARE: AtomicUsize = AtomicUsize::new(0);
/// Waits answered at once, after the spin, and by the title's own wait.
static FENCE_FAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FENCE_SPIN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FENCE_SLOW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Detours the title's fence wait in the image at `base`, unless `SILICA_FENCE_WAIT=0`. Call
/// before the title runs.
pub fn fence_wait(blake3_hex: &str, base: usize) {
    if std::env::var("SILICA_FENCE_WAIT").is_ok_and(|v| matches!(v.trim(), "0" | "off" | "no")) {
        return;
    }
    let Some(hook) = silica_game::hooks::hooks(blake3_hex).and_then(|h| h.fence_wait) else {
        tracing::debug!("hook: none for this build (fence wait)");
        return;
    };
    FENCE_DEFAULT_COMPARE.store(base + hook.default_compare, Ordering::Relaxed);
    let f = hook.wait;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, its prologue
    // checked by `detour`, and no title code runs yet.
    match unsafe { silica_loader::detour(base + f.rva, f.entry, f.rip_relative, fence_wait_detour as *const () as usize, &FENCE_WAIT_ORIG) } {
        Ok(()) => {
            tracing::info!("hook: title fence wait answers reached values itself (SILICA_FENCE_WAIT=0 to leave it)");
            let _ = std::thread::Builder::new().name("silica fence waits".into()).spawn(report_fence_waits);
        }
        Err(e) => tracing::warn!("hook: title fence wait at title+{:#x} not placed: {e}", f.rva),
    }
}

#[repr(C)]
struct FenceDesc {
    context: usize,
    compare: usize,
}

/// Whether a 56-bit fence count `observed` has reached `expected`, as the title compares.
fn fence_reached(observed: u64, expected: u64) -> bool {
    observed.wrapping_sub(expected) & 0x0080_0000_0000_0000 == 0
}

/// Every 5 s: the fence waits answered at once, after the spin, and by the title's own wait.
fn report_fence_waits() {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(5));
        let [fast, spin, slow] = [&FENCE_FAST, &FENCE_SPIN, &FENCE_SLOW].map(|c| c.swap(0, Ordering::Relaxed));
        if fast + spin + slow != 0 {
            tracing::info!(fast, spin, slow, "hook: title fence waits in 5 s (answered at once, after the spin, by its own wait)");
        }
    }
}

extern "system" fn fence_wait_detour(obj: *const std::ffi::c_void, expected: u64, desc: *const FenceDesc, mode: u8) {
    let slow = || {
        FENCE_SLOW.fetch_add(1, Ordering::Relaxed);
        type Original = extern "system" fn(*const std::ffi::c_void, u64, *const FenceDesc, u8);
        // SAFETY: `detour` saved the original, of this signature.
        let original: Original = unsafe { std::mem::transmute(FENCE_WAIT_ORIG.load(Ordering::Acquire)) };
        original(obj, expected, desc, mode);
    };
    if obj.is_null() || desc.is_null() {
        return slow();
    }
    // SAFETY: the title passes a live descriptor for this call.
    let desc = unsafe { &*desc };
    if desc.context != 0 || desc.compare != FENCE_DEFAULT_COMPARE.load(Ordering::Relaxed) {
        return slow();
    }
    type Address = extern "system" fn(*const std::ffi::c_void) -> u64;
    // SAFETY: the title's live fence object, its GetGPUVirtualAddress at slot 12 (0x60): ours,
    // the address of its value.
    let address: Address = unsafe { std::mem::transmute(*(*obj.cast::<*const usize>()).add(12)) };
    let at = address(obj);
    if at == 0 || at & 7 != 0 {
        return slow();
    }
    // SAFETY: the fence's aligned value, live while the title waits on it.
    let value = unsafe { &*(at as *const std::sync::atomic::AtomicU64) };
    for spin in 0..=64 {
        let observed = value.load(Ordering::Acquire);
        if observed == u64::MAX {
            break;
        }
        if fence_reached(observed, expected) {
            if spin == 0 { &FENCE_FAST } else { &FENCE_SPIN }.fetch_add(1, Ordering::Relaxed);
            return;
        }
        std::hint::spin_loop();
    }
    slow()
}
