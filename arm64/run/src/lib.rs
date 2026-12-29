//! Takes the place of `ntdll.so` beside the signed loader, which calls `__wine_main` (docs/without-wine.md).
//!
//!   wine <CrossArchitecture> abi <abi-test.dll> [seconds]
//!   wine <CrossArchitecture> seh <seh-test.dll> [seconds]
//!   wine <CrossArchitecture> overflow <seh-test.dll>       ends with 4 and says why
//!   wine <CrossArchitecture> crt <crt-test.dll>
//!   wine <CrossArchitecture> heap -                        freed blocks of Rust's heap leave the memory
//!   wine <CrossArchitecture> map <game.exe> [--wide <list>] [--console series-x|series-s]    maps, patches and binds the
//!                                                          title and its DLLs; nothing of the title itself runs
//!   wine <CrossArchitecture> native <native-test.dll> <folder with vcruntime140.dll> [minutes]
//!   wine <CrossArchitecture> sound <sound-test.dll> [seconds]     x86-64 code plays a quiet tone as the title plays
//!   wine <CrossArchitecture> window <the Metal bridge's build folder> [seconds]
//!   wine <CrossArchitecture> prebuild <the game's shaders.rpf> [--jobs N] [--bridge <dir>]
//!   wine <CrossArchitecture> run <game.exe> [--bridge <dir>] [--wide <list>] [--console series-x|series-s]     the title
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

// The build script sets `windows` for the hooks shared with apps/silica.
#![allow(explicit_builtin_cfgs_in_flags)]

mod abi_test;
mod heap;
mod reach;
mod seh_test;
mod sound_test;
include!(concat!(env!("OUT_DIR"), "/host.rs"));

/// The title's hooks, the same files as under Wine and under Rosetta.
macro_rules! hooks {
    ($($file:literal $name:ident)*) => { $(#[allow(dead_code)] #[path = $file] mod $name;)* };
}
hooks! {
    "../../../apps/silica/src/handle_table.rs" handle_table
    "../../../apps/silica/src/hooks.rs" hooks
    "../../../apps/silica/src/mips.rs" mips
    "../../../apps/silica/src/pad_map.rs" pad_map
    "../../../apps/silica/src/pager.rs" pager
    "../../../apps/silica/src/prebuild.rs" prebuild
    "../../../apps/silica/src/shader.rs" shader
    "../../../apps/silica/src/streamed.rs" streamed
    "../../../apps/silica/src/subrender.rs" subrender
    "../../../apps/silica/src/title_setup.rs" title_setup
    "../../../apps/silica/src/vehicle_notch.rs" vehicle_notch
    "../../../apps/silica/src/warm.rs" warm
    "../../../apps/silica/src/wc_heap.rs" wc_heap
}
pub(crate) use shader::default_paths;

use anyhow::{Context, Result, anyhow, bail};
use std::ffi::{CStr, c_char, c_int};
use std::path::Path;

/// # Safety
/// The loader's call: `argc` strings in `argv`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wine_main(argc: c_int, argv: *const *const c_char) {
    // SAFETY: the caller's strings.
    let args: Vec<String> =
        (0..argc as usize).map(|i| unsafe { CStr::from_ptr(*argv.add(i)) }.to_string_lossy().into_owned()).collect();
    // SAFETY: the loader's arguments, and it starts no threads.
    let pages = unsafe { silica_os::mem::small_pages(argv) }.map_err(|e| anyhow!(e));
    // SAFETY: nothing of ours is there; no other thread runs.
    if pages.is_ok() && !unsafe { silica_os::mem::hold_low() } {
        eprintln!("silica-arm64: the loader's first 4 GiB cannot be taken; a title that wants memory there will stop");
    }
    std::process::exit(match pages.and_then(|()| run(&args[1..])) {
        Ok(failed) => i32::from(failed != 0),
        Err(e) => {
            eprintln!("silica-arm64: {e:#}");
            2
        }
    });
}

fn run(args: &[String]) -> Result<i32> {
    let [framework, what, image, rest @ ..] = args else { bail!("arguments: FRAMEWORK abi|seh|overflow|crt|native|map|sound|window|prebuild|run FILE") };
    silica_cross::start(Path::new(framework), || teb::current() as usize).map_err(|e| anyhow!(e))?;
    // The loader's patches change code the framework may have translated.
    let _ = silica_os::mem::CODE_CHANGED.set(reach::changed);
    // The C library's functions of floats, which the title calls some three million times a second. 28 Dec: every float
    // through each, and 1.3 billion pairs through those of two, gives the same with x86-64 code's modes, but for NaNs'
    // bits and numbers next to 0 (which are 0 where the title asks for that).
    if what != "abi" && std::env::var("SILICA_CROSS_SHORT").as_deref() != Ok("0") {
        const FLOATS: [&str; 16] = [
            "sinf", "cosf", "tanf", "expf", "exp2f", "logf", "log2f", "log10f", "acosf", "asinf", "atanf", "sinhf", "sqrtf", "fmodf",
            "atan2f", "powf",
        ];
        silica_cross::short(&FLOATS.map(|f| host::resolve("ucrtbase.dll", f).expect("a function of ours")));
    }
    println!("{} host functions of apps/silica-mac carried over", env!("SILICA_HOST_FUNCTIONS"));
    seh::install();
    let value = |flag: &str| rest.iter().position(|a| a == flag).and_then(|i| rest.get(i + 1));
    let bridge = value("--bridge").map_or("target/metal-arm64", String::as_str);
    match what.as_str() {
        "abi" => abi_test::run(Path::new(image), rest.first().map_or(Ok(2.0), |s| s.parse())?),
        "seh" => seh_test::run(Path::new(image), rest.first().map_or(Ok(2.0), |s| s.parse())?),
        "overflow" => seh_test::overflow(Path::new(image)),
        "crt" => crt(Path::new(image)),
        "heap" => heap::test(),
        "sound" => sound_test::run(Path::new(image), rest.first().map_or(Ok(2.0), |s| s.parse())?),
        "window" => native::window_test(Path::new(image), rest.first().map_or(Ok(5.0), |s| s.parse())?),
        "prebuild" => {
            let jobs = value("--jobs").map(|n| n.parse::<std::num::NonZeroUsize>()).transpose()?;
            ahead::prebuild(image.into(), jobs.map(std::num::NonZeroUsize::get), bridge.into()).map(|()| 0)
        }
        "run" => {
            start::console(value("--console").map(String::as_str))?;
            start::run(image.into(), value("--wide").map(Into::into), bridge.into())
        }
        "map" => {
            start::console(value("--console").map(String::as_str))?;
            map::run(Path::new(image), value("--wide").map(Path::new))?;
            reach::check().map(|()| 0)
        }
        "native" => {
            let [runtime, rest @ ..] = rest else { bail!("arguments: FRAMEWORK native IMAGE FOLDER [MINUTES]") };
            test::run(Path::new(image), Path::new(runtime), rest.first().map_or(Ok(1.0), |s| s.parse())?).map(|()| 0)
        }
        _ => bail!("{what}: not a test"),
    }
}

/// The image of tools/macos/native-crt-test.sh: Windows code that checks the UCRT and kernel32 functions.
fn crt(path: &Path) -> Result<i32> {
    let m = image::load(path, "crt-test.dll", &|dll, sym| host::resolve(dll, sym))?;
    let missing = image::UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    println!("unresolved imports: {}", if missing.is_empty() { "none".into() } else { missing.join(" ") });
    let f = m.export("ct_run").context("the image exports no ct_run")?;
    let mut text = vec![0u8; 1 << 16];
    // SAFETY: the image's export, of this signature.
    let failed = unsafe { silica_cross::TitleFn::<(*mut u8, usize), i32>::at(f).call((text.as_mut_ptr(), text.len())) };
    let text = CStr::from_bytes_until_nul(&text)?.to_string_lossy().into_owned();
    println!("{text}{} checks, {failed} failed", text.lines().count());
    Ok(failed)
}
