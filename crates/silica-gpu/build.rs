use std::{env, path::PathBuf, process::Command};

// Only a build with SILICA_HELPER_DXC set runs the compiler. CI never sets it,
// so the DXC path is not built or tested there: it is checked by hand with the
// ignored test `hardware_uses_precompiled_clamp` (see docs/macos.md).
fn main() {
    // mac: the macOS build (the native launcher, no Wine) is built as
    // the Windows one is: its Windows-only code (the D3D12 host the Metal
    // backend shares modules with, Win32 calls) compiles against
    // silica-d3d's generated D3D12 items and windows-sys's declarations,
    // which the launcher's silica-os answers. Keeps the sources as upstream's.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && matches!(env::var("CARGO_CFG_TARGET_ARCH").as_deref(), Ok("x86_64" | "aarch64"))
    {
        println!("cargo:rustc-cfg=windows");
        // `#[link(name = "kernel32")]` and `"ntdll"` blocks name libraries
        // macOS lacks: empty ones stand in, silica-os defines the functions.
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        let obj = out.join("empty.o");
        let arch = if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") { "arm64" } else { "x86_64" };
        let made = Command::new("clang")
            .args(["-arch", arch, "-c", "-x", "c", "/dev/null", "-o"])
            .arg(&obj)
            .status()
            .is_ok_and(|s| s.success());
        assert!(made, "clang made no empty object");
        for lib in ["kernel32", "ntdll"] {
            let a = out.join(format!("lib{lib}.a"));
            let _ = std::fs::remove_file(&a);
            let made = Command::new("ar").arg("rcs").arg(&a).arg(&obj).status().is_ok_and(|s| s.success());
            assert!(made, "ar made no lib{lib}.a");
        }
        println!("cargo:rustc-link-search=native={}", out.display());
    }
    println!("cargo:rustc-check-cfg=cfg(silica_dxc_clamp)");
    println!("cargo:rustc-check-cfg=cfg(silica_dxc_metal)");
    println!("cargo:rerun-if-env-changed=SILICA_HELPER_DXC");
    println!("cargo:rerun-if-env-changed=DXC_EXE");
    println!("cargo:rerun-if-changed=src/indirect-clamp.hlsl");
    // mac: the macOS build runs the Metal tests too.
    let mac = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && matches!(env::var("CARGO_CFG_TARGET_ARCH").as_deref(), Ok("x86_64" | "aarch64"));
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") && !mac {
        return;
    }
    let Some(compiler) = env::var_os("SILICA_HELPER_DXC") else {
        return;
    };
    let compiler = PathBuf::from(compiler);
    if compiler.is_file() {
        println!("cargo:rerun-if-changed={}", compiler.display());
    }
    if let Some(exe) = env::var_os("DXC_EXE") {
        println!("cargo:rerun-if-changed={}", PathBuf::from(exe).display());
    }
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let compile = |profile: &str, entry: &str, src: &std::path::Path, dst: &str| {
        let status = Command::new(&compiler)
            .args(["-T", profile, "-E", entry, "-Fo"])
            .arg(out_dir.join(dst))
            .arg(src)
            .status()
            .expect("start the configured DXC compiler");
        assert!(status.success(), "DXC failed for {} ({entry})", src.display());
    };
    for (src, dst) in [
        ("src/metal/binding-test.hlsl", "metal-binding.dxil"),
        ("src/metal/pages-test.hlsl", "metal-pages.dxil"),
        ("src/metal/typed-test.hlsl", "metal-typed.dxil"),
        ("src/metal/kind-test.hlsl", "metal-kind.dxil"),
        ("src/metal/oob-write-test.hlsl", "metal-oob-write.dxil"),
        ("src/metal/bounds-test.hlsl", "metal-bounds.dxil"),
        ("src/metal/root-view-test.hlsl", "metal-root-view.dxil"),
        ("src/metal/count-test.hlsl", "metal-count.dxil"),
        ("src/metal/indirect-producer-test.hlsl", "metal-indirect-producer.dxil"),
    ] {
        println!("cargo:rerun-if-changed={src}");
        compile("cs_6_6", "main", std::path::Path::new(src), dst);
    }
    // A program bound as a replacement shader is (`src/shader_replace.rs`), with the flags the
    // replacements' build gives (`apps/silica/build.rs`) and their heap layout's include.
    println!("cargo:rerun-if-changed=../../shaders/replace/view_heap_layout.hlsli");
    for (src, dst) in [
        ("src/metal/replace-test.hlsl", "metal-replace.dxil"),
        ("src/metal/replace-typed-test.hlsl", "metal-replace-typed.dxil"),
        ("src/metal/replace-rt-test.hlsl", "metal-replace-rt.dxil"),
    ] {
        println!("cargo:rerun-if-changed={src}");
        let status = Command::new(&compiler)
            .args(["-T", "cs_6_6", "-E", "main", "-Fo"])
            .arg(out_dir.join(dst))
            .args([src, "-HV", "2021", "-O3", "-DSILICA_VIEW_HEAP_SIZE=2097152u"])
            .status()
            .expect("start the configured DXC compiler");
        assert!(status.success(), "DXC failed for {src}");
    }
    let bare_source = out_dir.join("binding-test-bare.hlsl");
    let source = std::fs::read_to_string("src/metal/binding-test.hlsl").expect("read binding-test.hlsl");
    std::fs::write(&bare_source, format!("#define BARE 1\n{source}")).expect("write binding-test-bare.hlsl");
    compile("cs_6_6", "main", &bare_source, "metal-binding-bare.dxil");
    println!("cargo:rerun-if-changed=src/metal/draw-test.hlsl");
    for (profile, entry, dst) in [
        ("vs_6_6", "vs_main", "metal-draw-vs.dxil"),
        ("ps_6_6", "ps_main", "metal-draw-ps.dxil"),
        ("ms_6_6", "ms_main", "metal-draw-ms.dxil"),
        ("vs_6_6", "vs_rect", "metal-draw-rect.dxil"),
        ("ps_6_6", "ps_dual", "metal-draw-dual.dxil"),
        ("vs_6_6", "vs_input", "metal-draw-input.dxil"),
    ] {
        compile(profile, entry, std::path::Path::new("src/metal/draw-test.hlsl"), dst);
    }
    println!("cargo:rustc-cfg=silica_dxc_metal");
    compile("cs_6_0", "main", std::path::Path::new("src/indirect-clamp.hlsl"), "indirect-clamp.dxil");
    println!("cargo:rustc-cfg=silica_dxc_clamp");
}
