//! The Metal backend's switches, and the pre-build of the title's shaders and pipelines. Of the launcher's parts these
//! need nothing of the title's code, so the ARM64 build has them already (docs/without-wine.md).

use std::path::{Path, PathBuf};

/// What Silica turns on by itself under Wine, where it knows it is on a Mac's
/// GPU by Wine's own exports (`silica_gpu`'s `under_wine`). There is no Wine
/// to ask here and the GPU is the same one: 32-lane waves for wave64 programs,
/// 64-bit image atomics under locks, Metal's mesh output limit. Without them
/// programs are translated for a GPU this is not. A value already set wins.
const MAC_GPU_DEFAULTS: [(&str, &str); 10] = [
    ("SILICA_NARROW_WAVES", "1"),
    ("SILICA_ATOMIC_LOCKS", "1"),
    ("SILICA_ATOMIC_LOCK_WRITERS", "1"),
    ("SILICA_BIAS_AS_GRADIENTS", "1"),
    ("SILICA_EARLY_DEPTH", "1"),
    ("SILICA_LINK_MESH_OUTPUTS", "1"),
    ("SILICA_MERGE_MESH_ROWS", "8"),
    ("SILICA_MESH_OVER_LIMIT", "0"),
    ("SILICA_INDIRECT_WIDE", "1"),
    ("SILICA_QUICK_SYNC", "1"),
];

/// The switches every use of the Metal backend here starts from.
pub(crate) fn metal_defaults(bridge: &Path) {
    // The Metal backend through the bridge loaded directly. SILICA_METAL_HOST=1 runs it in the arm64 host, which has
    // no Metal 4 command path.
    // SAFETY: set before any other thread starts.
    unsafe {
        if std::env::var_os("SILICA_GPU").is_none() {
            std::env::set_var("SILICA_GPU", "metal");
        }
        if std::env::var_os("SILICA_METAL_SO").is_none() {
            std::env::set_var("SILICA_METAL_SO", bridge.join(if cfg!(target_arch = "aarch64") { "aarch64-unix" } else { "x86_64-unix" }).join("silica_metal.so"));
        }
        for (name, value) in MAC_GPU_DEFAULTS {
            if std::env::var_os(name).is_none() {
                std::env::set_var(name, value);
            }
        }
    }
}

/// The title's shaders translated and its pipelines made ahead of a run, by the code and for the caches the run uses.
/// No title is mapped and no window opened.
pub fn prebuild(pack: PathBuf, jobs: Option<usize>, bridge: PathBuf) -> anyhow::Result<()> {
    metal_defaults(&bridge);
    silica_core::logging::init("info");
    anyhow::ensure!(pack.exists(), "no shader pack at {}", pack.display());
    crate::warm::warm(vec![pack], jobs, true)
}
