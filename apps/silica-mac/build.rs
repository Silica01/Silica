//! silica-mac's build: on x86_64 macOS, the launcher holds the low 4 GiB
//! for the title's 32-bit memory (probe P1, a one-page `__PAGEZERO`); its
//! Cocoa side (cocoa.rs's Objective-C, compiled here with clang) is linked
//! in; `macdrv_functions` is exported for the Metal bridge's dlsym; and the
//! bridge's ABI number is read from tools/macos/metal-bridge.sh.

include!("cocoa.rs");

fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    println!("cargo:rerun-if-changed=build.rs");
    if os != "macos" {
        return;
    }
    // The hooks shared with apps/silica are the Windows ones (silica-gpu's build.rs says why).
    println!("cargo:rustc-cfg=windows");
    // Of ARM64 this program has the pre-build alone; the window is in the library the signed loader opens (arm64/run).
    if arch != "x86_64" {
        return;
    }
    println!("cargo:rustc-link-arg-bins=-Wl,-pagezero_size,0x1000");

    link_cocoa("../..", &arch, "bins");
}
