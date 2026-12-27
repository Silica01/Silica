//! Compiles the replacement shaders.
//!
//! The replacement shaders (`shaders/replace/`, its `README.md`) are loaded
//! by the layer from `target/shader-replace/`, compiled
//! (`silica_gpu::shader_replace`). They are compiled here so that no build
//! of the program leaves them out or behind their sources: each
//! `<16 hex>.<stage>.hlsl` into `<16 hex>.<stage>.dxil` when that is missing
//! or older than the source or than any include (`*.hlsli`, `*.h` under
//! `shaders/`); and a `.views` or `.interface` file beside a source is
//! copied beside the output. A file that fails, or is misnamed, fails the
//! build.
//!
//! Mac: the compiler is the helper DXC `SILICA_HELPER_DXC` names
//! (`tools/macos/dxc-d3dmetal.sh`, over D3DMetal's `libdxcompiler`, which
//! `DXC_LIB` names; `tools/macos/silica.sh` sets both), else the DXC of the
//! folder the FSR 4 bridge was built from. Without either nothing is
//! compiled, and `SILICA_SHADER_REPLACE` then finds only what an earlier
//! build made. Flags: `-T
//! cs_6_6` (or `ps_6_6`, `vs_6_6`, `ms_6_6`), `-E main`, `-HV 2021`, `-O3`
//! and `-DSILICA_VIEW_HEAP_SIZE=2097152u`: the Metal twin of the view heap
//! holds 2^21 entries (`silica_shader::emit::HEAP_VIEWS`), so the one
//! variant made is the wide one, written to the folder itself (no
//! 1,000,000-slot variant and no `-Od` variant are made).
//!
//! The script runs again when anything under `shaders/` changes, and when
//! the output folder does: a compiled file taken out of it (to see a fault
//! go with a replacement) is put back by the next build. A build that
//! wrote into that folder is therefore followed by one more run of the
//! script, which writes nothing.

mod icon;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    program_icon();
    replacements();
}

/// Links the launcher's icon into the program (`icon.rs`).
fn program_icon() {
    const ICON: &str = "../../docs/images/app-icon.png";
    println!("cargo:rerun-if-changed=icon.rs");
    println!("cargo:rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let png = std::fs::read(ICON).expect("docs/images/app-icon.png");
    let out = Path::new(&std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("icon.res");
    std::fs::write(&out, icon::resource(&png)).expect("icon.res");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// A replacement's stage names and dxc's target profiles.
const STAGES: [(&str, &str); 4] = [("compute", "cs_6_6"), ("pixel", "ps_6_6"), ("vertex", "vs_6_6"), ("mesh", "ms_6_6")];

/// The view heap's size the replacements are compiled for.
const HEAP_SIZE: u32 = 2_097_152;

/// The target profile of a file named `<16 hex>.<stage>` (without its
/// extension); `None` for any other name.
fn profile(name: &str) -> Option<&'static str> {
    let (hash, stage) = name.split_once('.')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    STAGES.iter().find(|(s, _)| *s == stage).map(|(_, p)| *p)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The newest include under `dir`, by modification time.
fn newest_include(dir: &Path, newest: &mut Option<SystemTime>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            newest_include(&path, newest);
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("hlsli" | "h")) {
            *newest = (*newest).max(modified(&path));
        }
    }
}

/// One file compiled; written beside the output and renamed, so a reader
/// never sees half a file, and on failure the old output stays.
fn compile(dxc: &Path, from: &Path, to: &Path, profile: &str) -> Result<(), String> {
    let part = to.with_extension("dxil.part");
    let run = Command::new(dxc)
        .args(["-T", profile, "-E", "main", "-Fo"])
        .arg(&part)
        .arg(from)
        .args(["-HV", "2021", "-O3"])
        .arg(format!("-DSILICA_VIEW_HEAP_SIZE={HEAP_SIZE}u"))
        .output()
        .map_err(|e| format!("dxc ({}) did not start: {e}; name the compiler in SILICA_HELPER_DXC", dxc.display()))?;
    if !run.status.success() {
        return Err(format!("{}:\n{}", from.display(), String::from_utf8_lossy(&run.stderr)));
    }
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
}

fn parallel_jobs() -> usize {
    if let Ok(val) = std::env::var("SILICA_DXC_JOBS")
        && let Ok(n) = val.trim().parse::<usize>()
    {
        return n.clamp(1, 16);
    }
    std::thread::available_parallelism().map_or(2, |n| n.get().min(4))
}

/// The DXC in the folder the FSR 4 bridge was built from, which the bridge's
/// build notes beside it.
fn fsr4_dxc(repo: &Path) -> Option<PathBuf> {
    let note = repo.join("target").join("metal-arm64-fsr4").join("fsr4-root");
    println!("cargo:rerun-if-changed={}", note.display());
    let root = std::fs::read_to_string(note).ok()?;
    let dxc = Path::new(root.trim()).join("tools").join("bin").join("dxc");
    dxc.is_file().then_some(dxc)
}

fn replacements() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let shaders = repo.join("shaders");
    let sources = shaders.join("replace");
    let out = repo.join("target").join("shader-replace");
    println!("cargo:rerun-if-changed={}", shaders.display());
    println!("cargo:rerun-if-changed={}", out.display());
    println!("cargo:rerun-if-env-changed=SILICA_HELPER_DXC");
    println!("cargo:rerun-if-env-changed=DXC_LIB");
    println!("cargo:rerun-if-env-changed=SILICA_DXC_JOBS");
    // Mac: the helper DXC, or the one the FSR 4 bridge was built with; without either nothing is compiled.
    let named = std::env::var_os("SILICA_HELPER_DXC").filter(|d| !d.is_empty()).map(PathBuf::from);
    let Some(compiler) = named.or_else(|| fsr4_dxc(&repo)) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&sources) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    files.sort();
    std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    let mut include = None;
    newest_include(&shaders, &mut include);
    let mut failed: Vec<String> = Vec::new();
    let mut jobs: Vec<(&Path, PathBuf, &'static str)> = Vec::new();
    for path in &files {
        let (Some(name), Some(kind)) =
            (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str()))
        else {
            continue;
        };
        if !matches!(kind, "hlsl" | "views" | "interface") {
            continue;
        }
        let Some(profile) = profile(name) else {
            failed.push(format!("{}: not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}", path.display()));
            continue;
        };
        let from = modified(path);
        if kind != "hlsl" {
            let to = out.join(format!("{name}.{kind}"));
            if modified(&to) < from
                && let Err(e) = std::fs::copy(path, &to)
            {
                failed.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        let to = out.join(format!("{name}.dxil"));
        if modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
            continue;
        }
        jobs.push((path.as_path(), to, profile));
    }
    if !jobs.is_empty() {
        // Keep large compute shaders (e.g. >150 KiB such as 191ecaed66eea3b1)
        // serialized so peak compiler RAM never stacks across parallel workers.
        const HEAVY_SHADER_BYTES: u64 = 150 * 1024;
        let (serial_jobs, parallel_jobs_list): (Vec<_>, Vec<_>) = jobs
            .into_iter()
            .partition(|(from, _, _)| std::fs::metadata(from).is_ok_and(|m| m.len() > HEAVY_SHADER_BYTES));
        for (from, to, profile) in serial_jobs {
            if let Err(e) = compile(&compiler, from, &to, profile) {
                failed.push(e);
            }
        }
        if !parallel_jobs_list.is_empty() {
            let workers = parallel_jobs().min(parallel_jobs_list.len());
            let next = AtomicUsize::new(0);
            let compile_failed = Mutex::new(Vec::new());
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| {
                        loop {
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&(from, ref to, profile)) = parallel_jobs_list.get(index) else {
                                break;
                            };
                            if let Err(e) = compile(&compiler, from, to, profile) {
                                compile_failed.lock().unwrap().push((index, e));
                            }
                        }
                    });
                }
            });
            let mut compile_failed = compile_failed.into_inner().unwrap();
            compile_failed.sort_by_key(|(index, _)| *index);
            failed.extend(compile_failed.into_iter().map(|(_, e)| e));
        }
    }
    assert!(failed.is_empty(), "replacement shaders:\n{}", failed.join("\n"));
}
