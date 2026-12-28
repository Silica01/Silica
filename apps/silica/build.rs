//! Links the program's icon and compiles the replacement shaders (`replacements.rs`).

mod icon;
mod replacements;

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=replacements.rs");
    program_icon();
    replacements::compile_all(&Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."));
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
