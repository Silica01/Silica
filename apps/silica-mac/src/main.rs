//! `silica-mac`: path B's launcher (docs/without-wine.md). An
//! x86_64 macOS program, run under Rosetta, that maps Windows x86-64
//! images itself and runs them without Wine: its own PE mapper, a TEB per
//! thread behind rewritten `gs` reads, implicit TLS, the Windows x64
//! exception model (unwinder and dispatcher), write-fault tracking by
//! signal, and the host functions the images import.
//!
//!   silica-mac test <test.dll> --crt <dir with vcruntime140.dll> [--minutes N]
//!
//! runs the stage 2 test image (`tools/macos/native-test-pe.sh` builds it)
//! for N minutes (default 1) and reports what it did.
//!
//!   silica-mac map <the game's executable> [--wide <site list>]
//!
//! prepares, maps and patches the title's image as the Wine run does,
//! without running it, and reports the same lines (crate::map).
//!
//!   silica-mac prebuild <the game's shaders.rpf> [--jobs N] [--bridge <dir>]
//!
//! translates the title's shaders and makes its pipelines ahead of a run
//! (`silica translate --cache --pipelines` under Wine). With the run's
//! switches, as they are part of what a pipeline is known by.

#![allow(explicit_builtin_cfgs_in_flags)]

// The title's hooks, the same files as under Wine (apps/silica).
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/handle_table.rs"]
mod handle_table;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/hooks.rs"]
mod hooks;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/mips.rs"]
mod mips;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/pad_map.rs"]
mod pad_map;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/pager.rs"]
mod pager;
#[cfg(target_os = "macos")]
#[path = "../../silica/src/prebuild.rs"]
mod prebuild;
#[cfg(target_os = "macos")]
// Its survey command is apps/silica's alone.
#[allow(dead_code)]
#[path = "../../silica/src/shader.rs"]
mod shader;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/streamed.rs"]
mod streamed;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/subrender.rs"]
mod subrender;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/title_setup.rs"]
mod title_setup;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/vehicle_notch.rs"]
mod vehicle_notch;
#[cfg(target_os = "macos")]
#[path = "../../silica/src/warm.rs"]
mod warm;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[path = "../../silica/src/wc_heap.rs"]
mod wc_heap;

#[cfg(target_os = "macos")]
pub(crate) use shader::default_paths;

#[cfg(target_os = "macos")]
mod ahead;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod host;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod image;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod map;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod native;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod patches;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod seh;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod start;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod teb;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod test;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod vmcheck;

#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
fn main() -> anyhow::Result<()> {
    // Vectored handlers our own crates add (silica-gpu) go to our dispatcher.
    let _ = silica_os::exports::VECTORED.set((seh::add_native, seh::remove_vectored));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    match args.first().map(String::as_str) {
        Some("test") => {
            let dll = args.get(1).ok_or_else(|| anyhow::anyhow!("test needs the test image"))?;
            let crt = value("--crt").ok_or_else(|| anyhow::anyhow!("test needs --crt <the game's folder>"))?;
            let minutes: f64 = value("--minutes").map_or(Ok(1.0), |m| m.parse())?;
            test::run(std::path::Path::new(dll), std::path::Path::new(&crt), minutes)
        }
        Some("crt-test") => {
            let dll = args.get(1).ok_or_else(|| anyhow::anyhow!("crt-test needs the test image"))?;
            test::crt(std::path::Path::new(dll))
        }
        Some("window-test") => {
            let dir = args.get(1).ok_or_else(|| anyhow::anyhow!("window-test needs the bridge's build folder"))?;
            let seconds: f64 = value("--seconds").map_or(Ok(8.0), |m| m.parse())?;
            native::window_test(std::path::Path::new(dir), seconds)
        }
        Some("run") => {
            let exe = args.get(1).ok_or_else(|| anyhow::anyhow!("run needs the game's executable"))?;
            let bridge = value("--bridge").unwrap_or_else(|| "target/native-metal".into());
            start::console(value("--console").as_deref())?;
            start::run(exe.into(), value("--wide").map(Into::into), bridge.into())
        }
        Some("prebuild") => {
            let pack = args.get(1).ok_or_else(|| anyhow::anyhow!("prebuild needs the game's shaders.rpf"))?;
            let bridge = value("--bridge").unwrap_or_else(|| "target/native-metal".into());
            let jobs = value("--jobs").map(|n| n.parse::<std::num::NonZeroUsize>()).transpose()?;
            ahead::prebuild(pack.into(), jobs.map(std::num::NonZeroUsize::get), bridge.into())
        }
        Some("map") => {
            let exe = args.get(1).ok_or_else(|| anyhow::anyhow!("map needs the game's executable"))?;
            start::console(value("--console").as_deref())?;
            map::run(std::path::Path::new(exe), value("--wide").as_deref().map(std::path::Path::new))
        }
        _ => {
            eprintln!("usage: silica-mac test <test.dll> --crt <dir> [--minutes N] | crt-test <crt-test.dll> | window-test <bridge dir> [--seconds N] | map <game.exe> [--console series-x|series-s] [--wide <list>] | prebuild <shaders.rpf> [--jobs N] [--bridge <dir>] | run <game.exe> [--console series-x|series-s] [--bridge <dir>] [--wide <list>]");
            std::process::exit(2);
        }
    }
}

/// ARM64: so far what needs none of the title's code (docs/without-wine.md). It has macOS' own 16 KiB pages: only
/// the signed loader can have x86-64's (`silica_os::mem::small_pages`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    match args.first().map(String::as_str) {
        Some("prebuild") => {
            let pack = args.get(1).ok_or_else(|| anyhow::anyhow!("prebuild needs the game's shaders.rpf"))?;
            let bridge = value("--bridge").unwrap_or_else(|| "target/metal-arm64".into());
            let jobs = value("--jobs").map(|n| n.parse::<std::num::NonZeroUsize>()).transpose()?;
            ahead::prebuild(pack.into(), jobs.map(std::num::NonZeroUsize::get), bridge.into())
        }
        _ => {
            eprintln!("usage: silica-mac prebuild <shaders.rpf> [--jobs N] [--bridge <dir>] (the ARM64 build runs no title yet)");
            std::process::exit(2);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("silica-mac is the macOS launcher: cargo run -p silica-mac --target x86_64-apple-darwin");
    std::process::exit(2);
}
