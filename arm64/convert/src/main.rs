//! `silica-arm64-convert <tree>`: converts the packages the title's code meets, in a copy of the tree
//! (tools/macos/native-src.sh arm64-title). Never the tree itself.

use silica_arm64_convert::{Count, convert};
use std::path::Path;

/// Packages with functions for the title. `apps/silica` lends its hooks to the launcher as files and is not built.
const PACKAGES: &[&str] = &["crates/silica-gpu", "crates/silica-hle", "crates/silica-game", "crates/silica-loader", "apps/silica"];

fn main() {
    let tree = std::env::args().nth(1).expect("argument: the copy to convert");
    let tree = Path::new(&tree);
    assert!(!tree.join(".git").exists(), "{} is no copy", tree.display());
    let mut all = Count::default();
    for package in PACKAGES {
        let package = tree.join(package);
        folder(&package.join("src"), &mut all);
        let manifest = package.join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        let to = "\n[target.'cfg(all(target_os = \"macos\", target_arch = \"aarch64\"))'.dependencies]\nsilica-cross = { path = \"../../arm64/cross\" }\n";
        std::fs::write(&manifest, text + to).unwrap();
    }
    eprintln!("{} functions for the title, {} generic ones, {} types of the title's functions", all.functions, all.generic, all.types);
}

fn folder(at: &Path, all: &mut Count) {
    for entry in std::fs::read_dir(at).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            folder(&path, all);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let old = std::fs::read_to_string(&path).unwrap();
            let (new, n) = convert(&old, "system");
            if new != old {
                std::fs::write(&path, new).unwrap();
            }
            (all.functions, all.generic, all.types) = (all.functions + n.functions, all.generic + n.generic, all.types + n.types);
        }
    }
}
