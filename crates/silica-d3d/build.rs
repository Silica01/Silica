//! mac: off Windows, generates the D3D12, DXGI and few Win32 items
//! silica-gpu and silica-shader name (filter.txt) with Microsoft's
//! windows-bindgen, from the metadata it carries, into OUT_DIR. On Windows
//! the crate is the `windows` crate itself and nothing is generated.
//!
//! A name newly used goes into filter.txt (`Namespace.Name`, one a line);
//! `tools/macos/d3d-bindings.sh` adds the names the two crates use.

fn main() {
    println!("cargo:rerun-if-changed=filter.txt");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        return;
    }
    #[cfg(not(windows))]
    generate();
}

#[cfg(not(windows))]
fn generate() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let raw = out.join("raw.rs");
    let filter = std::fs::read_to_string("filter.txt").expect("filter.txt");
    let mut args: Vec<String> = vec!["--out".into(), raw.display().to_string(), "--no-comment".into(), "--filter".into()];
    args.extend(filter.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from));
    // Warnings (a method skipped for a type not named) are no failure: the
    // file is written. A name bindgen does not know is.
    let _ = windows_bindgen::bindgen(args);
    let text = std::fs::read_to_string(&raw).expect("windows-bindgen wrote nothing: a name in filter.txt it does not know?");
    // windows-core keeps its string and handle helpers Windows-only; ours stand in.
    let mut text = text;
    // Its leading `#![allow(...)]` cannot be included; the module allows warnings.
    if text.starts_with("#![") {
        let end = text.find(")]").map_or(0, |i| i + 2);
        text.replace_range(..end, "");
    }
    for name in ["PCSTR", "PCWSTR", "PSTR", "PWSTR", "BSTR", "Free", "ScopedHeap"] {
        text = text.replace(&format!("windows_core::{name}"), &format!("crate::core::{name}"));
    }
    text = text.replace("windows_core::w!", "crate::w!").replace("windows_core::s!", "crate::s!");
    std::fs::write(out.join("bindings.rs"), text).unwrap();
}
