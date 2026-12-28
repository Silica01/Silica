//! Host pass-through must only load DLLs from System32, never from the
//! current folder (e.g. a title's folder shipping its own `msvcp140_*.dll`).

// mac: the crate's build.rs sets `windows` for the x86_64 macOS build.
#![allow(explicit_builtin_cfgs_in_flags)]
#![cfg(windows)]

use silica_hle::{HleResolver, HostPolicy};
use silica_pe::ImportSymbol;

#[test]
fn ignores_dlls_in_current_folder() {
    let name = "msvcp140_silicatest.dll";
    assert!(
        HostPolicy::default().allows(name),
        "test needs an allow-listed name"
    );
    assert!(HostPolicy::default().allows("vcruntime140_1.dll"));

    let dir = tempfile::tempdir().unwrap();
    // Any loadable DLL will do. The Windows folder is not always `C:\Windows`.
    let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    std::fs::copy(windows.join(r"System32\version.dll"), dir.path().join(name)).unwrap();
    std::env::set_current_dir(dir.path()).unwrap();

    let symbol = ImportSymbol::Name {
        hint: 0,
        name: "GetFileVersionInfoSizeW".into(),
    };
    let found = HleResolver::default().classify(name, &symbol);
    std::env::set_current_dir(env!("CARGO_MANIFEST_DIR")).unwrap();
    assert_eq!(found, None, "DLL was loaded from the current folder");
}
