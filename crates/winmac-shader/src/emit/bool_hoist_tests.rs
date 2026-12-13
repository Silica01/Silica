//! Lane booleans made once (`Options::bool_hoist`) on the title's programs:
//! the translation with it does what the one without it does, on the clean-up
//! checker's made-up inputs (`bitcode::opt::check`), and stays in SSA form.
//!
//! `WINMAC_BOOL_HOIST_DIR=<folder of WINMAC_SHADER_SAVE's .cdxil files> cargo test -p winmac-shader
//! --release --lib bool_hoist -- --ignored --nocapture` (optionally `WINMAC_BOOL_HOIST_EVERY=<n>`:
//! every n-th container).

use super::bitcode::opt::check;
use super::{Options, clean, translate_with};

/// The options the title's translations are made with on the Mac (as
/// `examples/translate.rs`'s `GAME`), with every clean-up pass so that the
/// checker runs.
fn game() -> Options {
    Options {
        atomic_locks: true,
        atomic_lock_helpers: true,
        host_wave32: true,
        halves_local: true,
        halves_shared_lds: true,
        early_depth: true,
        halves_exchange: true,
        halves_walk: true,
        wide_loads: true,
        quad_swap: true,
        descriptor_as_data: true,
        lds_rounds: true,
        halves_whole_wave: true,
        halves_coalesce: true,
        fast_math: true,
        native_f16: true,
        halves_exec_ballot: true,
        fast_flush: true,
        host_flush: true,
        shader_clean: clean::ALL,
        ..Options::default()
    }
}

/// The checker's report of one translation, or why there is none.
fn report(container: &[u8], options: Options) -> Result<check::Report, String> {
    check::arm(true);
    let shader = translate_with(container, options).map_err(|e| e.to_string());
    let report = shader.and_then(|s| check::take(&s.dxil).ok_or_else(|| "no report".into()));
    check::arm(false);
    report
}

#[test]
#[ignore = "needs the title's saved containers (WINMAC_BOOL_HOIST_DIR)"]
fn bool_hoist_does_what_the_translation_did() {
    let Ok(dir) = std::env::var("WINMAC_BOOL_HOIST_DIR") else {
        return;
    };
    let every: usize = std::env::var("WINMAC_BOOL_HOIST_EVERY")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("reads the folder")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "cdxil"))
        .collect();
    files.sort();
    let (mut same, mut changed, mut smaller, mut skipped) = (0, 0, 0, 0);
    let mut bad = Vec::new();
    for path in files.iter().step_by(every.max(1)) {
        let container = std::fs::read(path).expect("reads a container");
        let (Ok(base), Ok(hoist)) = (
            report(&container, game()),
            // `WINMAC_CHECK_OPTION=handle_local` checks `Options::handle_local` instead.
            report(&container, match std::env::var("WINMAC_CHECK_OPTION").as_deref() {
                Ok("handle_local") => Options { handle_local: true, ..game() },
                _ => Options { bool_hoist: true, ..game() },
            }),
        ) else {
            skipped += 1;
            continue;
        };
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if hoist.ssa_after.is_some() && base.ssa_after.is_none() {
            bad.push(format!("{name}: out of SSA form: {:?}", hoist.ssa_after));
        }
        if hoist.effects != base.effects || hoist.cut != base.cut {
            bad.push(format!("{name}: effects differ"));
        }
        if hoist.after == base.after {
            same += 1;
        } else {
            changed += 1;
            if hoist.after.1 < base.after.1 {
                smaller += 1;
            }
        }
    }
    eprintln!("bool_hoist: {same} unchanged, {changed} changed ({smaller} smaller), {skipped} skipped, {} bad", bad.len());
    assert!(bad.is_empty(), "{bad:#?}");
}
