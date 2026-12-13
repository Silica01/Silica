//! Translates a saved console container (`WINMAC_SHADER_SAVE`'s `<hash>.<stage>.cdxil`) offline, for
//! looking at what a translator change does to one program without running the title.
//!
//! `cargo run --release -p winmac-shader --example translate -- <in.cdxil> <out.dxil> [option ...]`
//!
//! Each option names a boolean field of `winmac_shader::emit::Options` to switch on (`fast_math`), or
//! off with a leading `-` (`-fast_math`); `game` first switches on the set the title runs with on the
//! Mac (see `GAME`), so `game -host_flush` is the title's translation without that switch.

use winmac_shader::emit::{Options, translate_with};

/// The options the title's translations were made with on the Mac (12 Dec 2026: the launcher's
/// switches and the defaults of `winmac_gpu::shader_cache::runtime_options` under Wine).
const GAME: &[&str] = &[
    "atomic_locks",
    "atomic_lock_helpers",
    "host_wave32",
    "halves_local",
    "halves_shared_lds",
    "early_depth",
    "halves_exchange",
    "halves_walk",
    "wide_loads",
    "quad_swap",
    "descriptor_as_data",
    "lds_rounds",
    "halves_whole_wave",
    "halves_coalesce",
    "fast_math",
    "native_f16",
    "halves_exec_ballot",
    "fast_flush",
    "host_flush",
];

fn set(o: &mut Options, name: &str, on: bool) -> bool {
    let field = match name {
        "view_marks" => &mut o.view_marks,
        "atomic_locks" => &mut o.atomic_locks,
        "atomic_lock_rounds" => &mut o.atomic_lock_rounds,
        "atomic_umax" => &mut o.atomic_umax,
        "bias_as_gradients" => &mut o.bias_as_gradients,
        "host_wave32" => &mut o.host_wave32,
        "narrow_waves" => &mut o.narrow_waves,
        "halves_local" => &mut o.halves_local,
        "halves_shared_lds" => &mut o.halves_shared_lds,
        "early_depth" => &mut o.early_depth,
        "atomic_lock_helpers" => &mut o.atomic_lock_helpers,
        "atomic_lock_keys" => &mut o.atomic_lock_keys,
        "lds_order" => &mut o.lds_order,
        "halves_exchange" => &mut o.halves_exchange,
        "typed_gap" => &mut o.typed_gap,
        "uav_size_level0" => &mut o.uav_size_level0,
        "min_gather_samples" => &mut o.min_gather_samples,
        "halves_walk" => &mut o.halves_walk,
        "halves_across" => &mut o.halves_across,
        "wide_loads" => &mut o.wide_loads,
        "f16_host" => &mut o.f16_host,
        "quad_swap" => &mut o.quad_swap,
        "bvh_miss" => &mut o.bvh_miss,
        "descriptor_as_data" => &mut o.descriptor_as_data,
        "lds_rounds" => &mut o.lds_rounds,
        "thread_counts" => &mut o.thread_counts,
        "halves_whole_wave" => &mut o.halves_whole_wave,
        "halves_whole_wave_no_lds" => &mut o.halves_whole_wave_no_lds,
        "code_table_loads" => &mut o.code_table_loads,
        "cross_page_reads" => &mut o.cross_page_reads,
        "halves_uniform_strict" => &mut o.halves_uniform_strict,
        "halves_order" => &mut o.halves_order,
        "halves_coalesce" => &mut o.halves_coalesce,
        "fast_math" => &mut o.fast_math,
        "limit_exits" => &mut o.limit_exits,
        "native_f16" => &mut o.native_f16,
        "halves_fast_first" => &mut o.halves_fast_first,
        "halves_exec_ballot" => &mut o.halves_exec_ballot,
        "fast_flush" => &mut o.fast_flush,
        "host_flush" => &mut o.host_flush,
        "bool_hoist" => &mut o.bool_hoist,
        "handle_local" => &mut o.handle_local,
        "loose_math" => &mut o.loose_math,
        "guard_branches" => &mut o.guard_branches,
        "paired_waves" => &mut o.paired_waves,
        "no_read_marks" => &mut o.no_read_marks,
        "no_write_marks" => &mut o.no_write_marks,
        "host_read_marks" => &mut o.host_read_marks,
        "read_marks_verify" => &mut o.read_marks_verify,
        _ => return false,
    };
    *field = on;
    true
}

/// The nodes of a lane boolean, constants left out.
fn node_count(bools: &winmac_shader::structure::Bools, b: winmac_shader::structure::Bool) -> usize {
    let mut seen = std::collections::HashSet::new();
    let mut todo = vec![b];
    while let Some(b) = todo.pop() {
        if b == winmac_shader::structure::Bool::TRUE || b == winmac_shader::structure::Bool::FALSE || !seen.insert(b) {
            continue;
        }
        if let Some((_, lo, hi)) = bools.node(b) {
            todo.push(lo);
            todo.push(hi);
        }
    }
    seen.len()
}

/// The console program's shape, to stderr: stage, wave size, VGPRs, group size.
fn print_native(container: &[u8]) {
    let Ok(c) = winmac_shader::Container::parse(container) else {
        return;
    };
    let Some(dxil) = c.part(winmac_shader::FourCC::DXIL).or(c.part(winmac_shader::FourCC::ACCC)) else {
        return;
    };
    for p in winmac_shader::native_programs(dxil.data).unwrap_or_default() {
        let threads = match &p.io {
            winmac_shader::native::StageIo::Cs(cs) => format!(" threads {:?}", cs.threads),
            _ => String::new(),
        };
        eprintln!("{:?} wave{} vgprs {}{threads}", p.stage, if p.wave64 { 64 } else { 32 }, p.vgprs);
        // Joins in the program's SSA form: phis whose incoming values differ, by register kind.
        if let Ok((prog, st)) = winmac_shader::range::build(&p.patched_code(), p.wave64, p.vgprs) {
            if let Ok(st) = &st {
                // Vector instructions with a guard of their own, and the guards' sizes in nodes.
                let (mut guarded, mut vector, mut sizes) = (0usize, 0usize, std::collections::BTreeMap::new());
                for (b, block) in st.guards.iter().enumerate() {
                    for (i, g) in block.iter().enumerate() {
                        let _ = (b, i);
                        if let Some(g) = g {
                            guarded += 1;
                            *sizes.entry(node_count(&st.bools, *g)).or_insert(0usize) += 1;
                        }
                        vector += 1;
                    }
                }
                eprintln!("instructions {vector}, with a lane guard {guarded}; guard sizes (nodes: count) {sizes:?}");
            }
            let (mut s, mut v, mut scc) = (0, 0, 0);
            for b in &prog.blocks {
                for phi in &b.phis {
                    if phi.args.iter().all(|a| *a == phi.args[0]) {
                        continue;
                    }
                    match phi.reg {
                        winmac_shader::ir::Reg::S(_) => s += 1,
                        winmac_shader::ir::Reg::V(_) => v += 1,
                        winmac_shader::ir::Reg::Scc => scc += 1,
                    }
                }
            }
            eprintln!("blocks {} joins: sgpr {s} vgpr {v} scc {scc}", prog.blocks.len());
            // The console's own lane-mask arithmetic and compares, by mnemonic.
            let mut ops = std::collections::BTreeMap::new();
            for b in &prog.blocks {
                for i in &b.insts {
                    let t = i.machine.text(true);
                    let m = t.split_whitespace().next().unwrap_or("").to_string();
                    if m.starts_with("v_cmp") || m.starts_with("v_cndmask") || (m.starts_with("s_") && (m.ends_with("_b64") || m.ends_with("_b32")) && ["s_and", "s_or", "s_xor", "s_andn2", "s_orn2", "s_nand", "s_nor", "s_xnor", "s_not", "s_cselect", "s_mov"].iter().any(|p| m.starts_with(p))) {
                        let key = if m.starts_with("v_cmp") { "v_cmp*".to_string() } else { m };
                        *ops.entry(key).or_insert(0usize) += 1;
                    }
                }
            }
            eprintln!("mask ops {ops:?}");
            if std::env::var("TRANSLATE_DUMP").is_ok() {
                for (k, b) in prog.blocks.iter().enumerate() {
                    for i in &b.insts {
                        eprintln!("dump {k} {}", i.machine.text(p.wave64));
                    }
                }
            }
        }
    }
}

/// `TRANSLATE_HOST=1`, for a compute program: `<out>.rs.dxil`, the container with the root signature the
/// Metal backend gives it (`winmac_gpu::pipeline::layout`'s order: user data, root CBVs, SRVs, UAVs, the
/// memory tables, static samplers), and `<out>.host.txt`, what the host binds. For the direct-backend
/// harness (docs/metal/DIRECT_BACKEND_PLAN.md, phase 0), which converts the first as the bridge does.
fn write_host(output: &str, shader: &winmac_shader::emit::HostShader) {
    use winmac_shader::emit::root::{Param, ParamKind, RootLayout, RootSampler, Visibility, with_root_signature};
    use winmac_shader::emit::{MEMORY_SPACE, ROOT_CBV_SPACE, SAMPLER_SPACE, USER_DATA_SPACE};
    let mut params = Vec::new();
    let mut push = |kind, register, space| params.push(Param { kind, register, space, visibility: Visibility::All });
    let dwords = shader.user_data_dwords();
    if dwords > 0 {
        push(ParamKind::Constants { dwords }, 0, USER_DATA_SPACE);
    }
    for (slots, kind) in [(&shader.root_cbvs, ParamKind::Cbv), (&shader.root_srvs, ParamKind::Srv), (&shader.root_uavs, ParamKind::Uav)] {
        for &slot in slots {
            push(kind, u32::from(slot), ROOT_CBV_SPACE);
        }
    }
    for (used, kind, register) in [
        (shader.memory, ParamKind::Srv, 0),
        (shader.memory_writes, ParamKind::Uav, 0),
        (shader.view_addresses, ParamKind::Srv, 1),
    ] {
        if used {
            push(kind, register, MEMORY_SPACE);
        }
    }
    let samplers = shader
        .static_samplers
        .iter()
        .enumerate()
        .map(|(n, s)| RootSampler {
            sampler: *s,
            filter: s.filter_for_host(true),
            register: n as u32,
            space: SAMPLER_SPACE,
            visibility: Visibility::All,
        })
        .collect();
    let layout = RootLayout { params, samplers, flags: RootLayout::flags_for(true) };
    let container = with_root_signature(&shader.dxil, &layout.serialize()).expect("takes the root signature");
    std::fs::write(format!("{output}.rs.dxil"), container).expect("writes the container");
    let text = format!(
        "params: {:?}\nuser_data: {:?}\nsamplers: {:?}\nstatic_samplers: {:?}\nroot_srv_bytes: {:?}\nheap: {} heap_writes: {} view_marks: {}\n",
        layout.params,
        shader.user_data,
        shader.samplers,
        shader.static_samplers,
        shader.root_srv_bytes,
        shader.heap,
        shader.heap_writes,
        shader.view_marks
    );
    std::fs::write(format!("{output}.host.txt"), text).expect("writes the host text");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, switches @ ..] = args.as_slice() else {
        eprintln!("usage: translate <in.cdxil> <out.dxil> [game] [option | -option ...]");
        std::process::exit(2);
    };
    let mut options = Options::default();
    for s in switches {
        if s == "game" {
            for g in GAME {
                set(&mut options, g, true);
            }
        } else if !set(&mut options, s.trim_start_matches('-'), !s.starts_with('-')) {
            eprintln!("no boolean option {s}");
            std::process::exit(2);
        }
    }
    let container = std::fs::read(input).expect("reads the container");
    print_native(&container);
    match translate_with(&container, options) {
        Ok(shader) => {
            std::fs::write(output, &shader.dxil).expect("writes the translation");
            if std::env::var("TRANSLATE_HOST").is_ok() {
                write_host(output, &shader);
            }
        }
        Err(e) => {
            eprintln!("not translated: {e}");
            std::process::exit(1);
        }
    }
}
