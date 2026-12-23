//! The hooks we place in the title's own code, by build: where each
//! function is, what its first instructions are (the signature a detour
//! checks before it writes, and what it moves), and what the function
//! means to us. Offsets are for one exact executable.

/// A title function to detour.
#[derive(Debug, Clone, Copy)]
pub struct Function {
    /// Its offset in the image.
    pub rva: usize,
    /// Its first whole instructions, five bytes or more: what the detour's
    /// jump displaces. None is a relative branch or a branch's target.
    pub entry: &'static [u8],
    /// Offsets in `entry` of the 32-bit displacements of RIP-relative
    /// operands.
    pub rip_relative: &'static [usize],
}

/// The title's settings manager, through which the layer's settings
/// (`crate::settings`) reach it: at every apply of a settings block, and
/// for a change made while the game runs, by the route the title's own
/// changes take.
#[derive(Debug, Clone, Copy)]
pub struct SettingsManager {
    /// `frame_settings_mgr_apply(manager, settings, flag)`: copies a settings
    /// block (0x6F8 bytes) over the manager's current one and applies it. The
    /// only writer of the current block: the boot preset, the pending and the
    /// restart-pending blocks all go through it, the boot one before the
    /// device's frame interval and the game timer's least step are made from
    /// the frame-rate cap.
    pub apply: Function,
    /// `frame_settings_mgr_update(manager)`, the manager's vt+0x18: commits
    /// the pending block when its flag is set (`frame_settings_mgr_commit_pending`,
    /// then `apply`) and clears the flag. One argument; `al` returned.
    pub update: Function,
    /// `frame_settings_mgr_needs_update(manager) -> bool`, the manager's
    /// vt+0x20: the condition of the update's node in a job graph the title
    /// begins every frame. True while the settings file is being read or
    /// written or a pending block waits; in the world neither holds and
    /// the update is not entered.
    pub needs_update: Function,
    /// Offsets in the manager: the current block, the pending block's flag
    /// (a byte, 1 while a pending block waits for the update) and the
    /// restart-pending flag (a byte; while it is 1 the update commits
    /// nothing).
    pub current_at: usize,
    pub pending_flag_at: usize,
    pub restart_flag_at: usize,
    /// The manager's vtable slot of `frame_settings_mgr_set(manager, settings)
    /// -> bool`: nothing when the block equals the current one; else a copy
    /// of it becomes the restart-pending block when a field of the title's
    /// restart list differs (`frame_settings_needs_restart_cmp`), the pending
    /// block otherwise. The title's menu pages change a setting so: a copy
    /// of the current block, the field changed, this call.
    pub set_slot: usize,
}

/// The render size of the title's FidelityFX path and the frame reset that
/// takes a new one (`silica_hle::settings`, the upscaler's mode). The
/// title's pick of its upscaler is not detoured: the title takes the
/// FidelityFX path by itself as a Series S.
#[derive(Debug, Clone, Copy)]
pub struct UpscalerMode {
    /// `frame_upscaler_fsr_render_size(fsr, *width, *height, output width,
    /// output height)`, the FidelityFX object's render size: the output
    /// size times 0.6667 when the device class is 6, times 1.0 otherwise.
    pub render_size: Function,
    /// `frame_reset_cb_output_render_size()`, the frame reset's callback
    /// that sets the output and the render size from the current settings
    /// and the upscaler's answer: the first that makes anything again
    /// (after the one that commits the settings), called only by the
    /// reset.
    pub reset_sizes: Function,
    /// Offset in the image of `g_frame_reset_request`, the byte the
    /// title's settings set to 1 to have the frame reset run.
    pub reset_request: usize,
}

/// The title's own globals for the world LOD scale and
/// the distance made of it (`silica_hle::settings` `lod_scale_once`): the
/// scale is a f32 at +0xa15e200, reset to 1.0 by the LOD start-up
/// (+0x1df5040, `vmovups [0xa15e200], xmm0` at +0x1df504d) and to 0.0 by a
/// subsystem init (+0x5c7c855), while the `lod_scale` option wanted another
/// value for the whole session. The hold puts that value back where the
/// title's per-frame consumer divides by it. The metres global at
/// +0x6b520b0 is written only by the title's settings apply and never
/// clobbered, so the hold never writes it.
#[derive(Debug, Clone, Copy)]
pub struct LodScale {
    /// Offset in the image of the world LOD scale (a f32).
    pub scale: usize,
    /// Offset in the image of the distance made of it (a f32).
    pub metres: usize,
}

/// The hooks of one build of the title.
#[derive(Debug, Clone, Copy)]
pub struct Hooks {
    /// BLAKE3 of the original executable, hex.
    pub blake3: &'static str,
    pub settings: Option<SettingsManager>,
    /// The title's world LOD scale and the metres global beside it, which
    /// the `lod_scale` option holds (`apps/silica` `hooks.rs` `lod_scale`).
    pub lod_scale: Option<LodScale>,
    pub upscaler_mode: Option<UpscalerMode>,
    /// `frame_post_frame_token(token)`: the render thread, at the start of
    /// each of its frames (`frame_new_gpu_frame_q`, its one caller), posts
    /// the frame's token item to the submit thread. `token` is 0 for a
    /// frame whose record has none: the submit thread then runs the item as
    /// `WaitFrameEventX(origin)`. A record that has its token passes it,
    /// and the item makes no device call.
    pub post_frame_token: Option<Function>,
    /// `xmem_alloc_wc_256_or_break(size) -> address`: a
    /// block of ray-tracing structure memory from the write-combined heap. Its callers: the
    /// structure arena's block, each top level's block, the cube's and the quad's. Detoured
    /// with `bvh_free`, or neither is.
    pub bvh_alloc: Option<Function>,
    /// `xmem_free_bvh(memory)`: gives the memory of a ray-tracing structure back (to the
    /// structure arena when the arena's owns entry says it holds it, else to the
    /// write-combined heap); every caller delays it past the GPU's last use.
    pub bvh_free: Option<Function>,
    /// Offset in the image of `g_mem_bvh_arena_q`: the ray-tracing structure arena, an
    /// allocator object (null before it is made and after the device's end) whose vtable entry
    /// +0x48 takes (this, address) and returns, under a lock of the title's, the size of the
    /// range it handed out there, 0 for an address it did not hand out, and entry +0xC0 (this,
    /// address) whether the address lies in its block (`silica_gpu::bvh`).
    pub bvh_arena: Option<usize>,
    /// Offset in the image of `g_mem_bvh_alloc_fail_count_q`: two qwords counting the title's
    /// failed allocations of structure memory.
    pub bvh_alloc_fail: Option<usize>,
    /// The population density getters (`silica_hle::population`), for the
    /// crowd and traffic density options.
    pub population: Option<Population>,
    /// The title's fence wait (`apps/silica` `hooks::fence_wait`).
    pub fence_wait: Option<FenceWait>,
}

const HOOKS: &[Hooks] = &[Hooks {
    // Series 1.0.2.1 (`crate::KNOWN_BUILDS`).
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    settings: Some(SettingsManager {
        apply: Function {
            rva: 0x1D7_0C40,
            // push r15, r14, r13, r12, rsi, rdi, rbp, rbx.
            entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53],
            rip_relative: &[],
        },
        // push rsi; sub rsp, 20h.
        update: Function { rva: 0xCA_B420, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        // mov edx, [rcx+840h]; mov al, 1.
        needs_update: Function { rva: 0x4F_6C90, entry: &[0x8B, 0x91, 0x40, 0x08, 0x00, 0x00, 0xB0, 0x01], rip_relative: &[] },
        current_at: 0x848,
        pending_flag_at: 0x2488,
        restart_flag_at: 0x248B,
        set_slot: 0x40,
    }),
    // The world LOD scale (a f32, reset to 1.0 at +0x1df504d and zeroed at
    // +0x5c7c855) and the metres global it is made into, never clobbered.
    lod_scale: Some(LodScale { scale: 0x0A15_E200, metres: 0x06B5_20B0 }),
    upscaler_mode: Some(UpscalerMode {
        render_size: Function {
            rva: 0x28E_F680,
            // push r14, rsi, rdi, rbx.
            entry: &[0x41, 0x56, 0x56, 0x57, 0x53],
            rip_relative: &[],
        },
        reset_sizes: Function {
            rva: 0x261_92A0,
            // push rsi; sub rsp, 0x210.
            entry: &[0x56, 0x48, 0x81, 0xEC, 0x10, 0x02, 0x00, 0x00],
            rip_relative: &[],
        },
        reset_request: 0x75D_E420,
    }),
    // `sub rsp, 58h`, `mov rax, cs:g_frame_index`.
    post_frame_token: Some(Function {
        rva: 0x248_44D0,
        entry: &[0x48, 0x83, 0xEC, 0x58, 0x48, 0x8B, 0x05, 0x2D, 0x9E, 0x86, 0x04],
        rip_relative: &[7],
    }),
    // sub rsp, 28h; mov dl, 1.
    bvh_alloc: Some(Function { rva: 0x56A_BF90, entry: &[0x48, 0x83, 0xEC, 0x28, 0xB2, 0x01], rip_relative: &[] }),
    // A push and the frame's allocation.
    bvh_free: Some(Function { rva: 0xBF_AFB0, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] }),
    bvh_arena: Some(0x842_0808),
    bvh_alloc_fail: Some(0x840_DB20),
    // From vodka (skuza-oss/vodka v0.5.5, larpcity #4477), for this build:
    // pushes of r15 to rbx, then sub rsp, 58h.
    fence_wait: Some(FenceWait {
        wait: Function {
            rva: 0x4FB_0AD0,
            entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x58],
            rip_relative: &[],
        },
        default_compare: 0x10_A330,
    }),
    // From vodka (skuza-oss/vodka v0.5.5, larpcity #2563), for this build.
    population: Some(Population {
        // sub rsp, 48h; vmovaps [rsp+30h], xmm7.
        ped_desired_scale: Function {
            rva: 0x4_0580,
            entry: &[0x48, 0x83, 0xEC, 0x48, 0xC5, 0xF8, 0x29, 0x7C, 0x24, 0x30],
            rip_relative: &[],
        },
        // vmovss xmm0, [rip+disp32]: a leaf returning the multiplier in xmm0.
        ped_density: Function { rva: 0x4ED_4F00, entry: &[0xC5, 0xFA, 0x10, 0x05, 0x78, 0x09, 0xF0, 0x01], rip_relative: &[4] },
        ped_scenario_density: Function {
            rva: 0xE_9F40,
            entry: &[0xC5, 0xFA, 0x10, 0x05, 0x3C, 0xB9, 0xCE, 0x06],
            rip_relative: &[4],
        },
        vehicle_density: Function {
            rva: 0x513_F300,
            entry: &[0xC5, 0xFA, 0x10, 0x05, 0x0C, 0x8A, 0x36, 0x05],
            rip_relative: &[4],
        },
        vehicle_parked_density: Function {
            rva: 0x4F5_66A0,
            entry: &[0xC5, 0xFA, 0x10, 0x05, 0x78, 0x16, 0x55, 0x05],
            rip_relative: &[4],
        },
    }),
}];

/// The title's fence wait, `(fence, value, desc, mode)`, and its default
/// comparison helper, which `desc` names for a plain "reached" test.
#[derive(Debug, Clone, Copy)]
pub struct FenceWait {
    pub wait: Function,
    /// RVA of the default comparison function.
    pub default_compare: usize,
}

/// The title's population density getters (`silica_hle::population`), each
/// returning an `f32` multiplier in `xmm0` that a detour scales on return.
#[derive(Debug, Clone, Copy)]
pub struct Population {
    /// `CPedPopulation`'s desired active ped count fraction (0 to 1).
    pub ped_desired_scale: Function,
    /// `CPedPopulation`'s ambient ped density multiplier.
    pub ped_density: Function,
    /// `CPedPopulation`'s scenario ped density multiplier.
    pub ped_scenario_density: Function,
    /// `CVehiclePopulation`'s road vehicle density multiplier.
    pub vehicle_density: Function,
    /// `CVehiclePopulation`'s parked vehicle density multiplier.
    pub vehicle_parked_density: Function,
}

/// The hooks of the build with this BLAKE3 hash, if we have any for it.
pub fn hooks(blake3_hex: &str) -> Option<&'static Hooks> {
    HOOKS.iter().find(|h| h.blake3.eq_ignore_ascii_case(blake3_hex))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two globals are where the title keeps them,
    /// the scale its LOD start-up resets and the metres its apply makes.
    #[test]
    fn the_lod_globals_are_where_the_title_keeps_them() {
        let r = hooks(crate::KNOWN_BUILDS[0].blake3).and_then(|h| h.lod_scale).expect("the build's entry");
        assert_eq!(r.scale, 0x0a15_e200);
        assert_eq!(r.metres, 0x06b5_20b0);
    }

    #[test]
    fn the_known_build_has_the_settings_managers_hooks() {
        for build in crate::KNOWN_BUILDS {
            let hooks = hooks(build.blake3).expect("hooks for a known build");
            let m = hooks.settings.expect("its settings manager");
            for f in [m.apply, m.update, m.needs_update] {
                assert!(f.entry.len() >= 5, "a detour's jump needs five bytes");
            }
            assert!(m.current_at + crate::settings::BLOCK_SIZE <= m.pending_flag_at);
            let u = hooks.upscaler_mode.expect("its upscaler's render size");
            let post = hooks.post_frame_token.expect("its render thread's frame begin");
            let (alloc, free) = (hooks.bvh_alloc.expect("its structure memory's alloc"), hooks.bvh_free.expect("and free"));
            assert!(hooks.bvh_arena.is_some());
            for f in [u.render_size, u.reset_sizes, post, alloc, free] {
                assert!(f.entry.len() >= 5, "a detour's jump needs five bytes");
                assert!(f.rip_relative.iter().all(|&at| at + 4 <= f.entry.len()));
            }
        }
        assert!(hooks("00").is_none());
    }
}
