//! Makes ARM64 copies of the x86-64 launcher's sources (`apps/silica-mac/src`), which stay as they are: converted as the
//! packages are (../convert), with `extern "win64"` as `extern "C"` afterwards, and
//!
//! - of the exceptions (`seh.rs`) the parts for every processor stay; `src/seh_arm64.rs` has the others,
//! - threads get their stacks and `gs` from silica-cross.
//!
//! An edit whose text is not there exactly as often as it says stops the build: the sources have moved on.

use std::path::Path;

const HOST: &[&str] = &["audio", "crt", "files", "fmt", "handles", "mod", "stdio", "stubs", "sync", "system", "threads"];

const MODULES: [&str; 10] = ["image", "teb", "seh", "test", "map", "patches", "start", "native", "vmcheck", "ahead"];

include!("../../apps/silica-mac/cocoa.rs");

fn main() {
    let here = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let here = Path::new(&here);
    let from = here.join("../../apps/silica-mac/src");
    let out = std::env::var("OUT_DIR").unwrap();
    let out = Path::new(&out);
    println!("cargo:rerun-if-changed=build.rs");
    // The hooks shared with apps/silica are the Windows ones (silica-gpu's build.rs says why).
    println!("cargo:rustc-cfg=windows");
    println!("cargo:rerun-if-changed={}", from.display());
    link_cocoa("../..", "arm64", "cdylib");
    std::fs::create_dir_all(out.join("host")).unwrap();
    let mut functions = 0;
    let files = HOST.iter().map(|h| format!("host/{h}.rs")).chain(MODULES.map(|f| format!("{f}.rs")));
    for file in files {
        let mut s = std::fs::read_to_string(from.join(&file)).unwrap();
        for &(at, first, behind) in CUTS {
            if at == file {
                let from = s.find(first).unwrap_or_else(|| panic!("{file}: not there: {first}"));
                let to = if behind.is_empty() { s.len() } else { from + s[from..].find(behind).unwrap_or_else(|| panic!("{file}: not there: {behind}")) };
                s.replace_range(from..to, "");
            }
        }
        for &(at, times, old, new) in EDITS {
            if at == file {
                let n = s.matches(old).count();
                assert!(n == times, "{file}: {n} times instead of {times}: {old}");
                s = s.replace(old, new);
            }
        }
        for (old, new) in EVERYWHERE {
            s = s.replace(old, new);
        }
        let (s, n) = silica_arm64_convert::convert(&s, "win64");
        functions += n.functions;
        let s = s.replace("extern \"win64\"", "extern \"C\"");
        // Inner documentation (`//!`) cannot stand in a file behind `#[path]` after an attribute; it can, at its top.
        let s = if file == "seh.rs" { format!("{s}\ninclude!({:?});\n", here.join("src/seh_arm64.rs")) } else { s };
        std::fs::write(out.join(&file), s).unwrap();
    }
    std::fs::write(
        out.join("host.rs"),
        std::iter::once("host/mod.rs host".to_string())
            .chain(MODULES.map(|m| format!("{m}.rs {m}")))
            .map(|m| {
                let (file, name) = m.split_once(' ').unwrap();
                format!("#[allow(dead_code, unused_imports, unused_unsafe, clippy::all)]\n#[path = {:?}]\nmod {name};\n", out.join(file))
            })
            .collect::<String>(),
    )
    .unwrap();
    println!("cargo:rustc-env=SILICA_HOST_FUNCTIONS={functions}");
}

const EVERYWHERE: &[(&str, &str)] = &[
    // The stack x86-64 code runs on, not the thread's own.
    ("silica_os::thread::stack_bounds()", "silica_cross::stack_bounds()"),
];

/// Per file: a part to leave out, from its first text up to the text behind it (nothing: the end).
const CUTS: &[(&str, &str, &str)] = &[
    // Assembly, and the catch blocks' frame.
    ("seh.rs", "std::arch::global_asm!(", "/// `RtlLookupFunctionEntry`: the function entry of `pc`"),
    // The search phase.
    ("seh.rs", "thread_local! {\n    /// The context the exception being dispatched", "/// The word at `at`, when it can be read"),
    // Raising and unwinding.
    ("seh.rs", "#[unsafe(no_mangle)]\nextern \"C\" fn silica_raise_dispatch", "/// `RtlLookupFunctionEntry` for the images."),
    // The signals.
    ("seh.rs", "/// The addresses of the assembly entries, for the import table.", "/// `SILICA_STEP_OVER=<hex offset>[,...]`"),
    ("seh.rs", "/// Installs the fault handler;", ""),
    ("test.rs", "/// Stage 4's check (tools/macos/native-crt-test.sh)", ""),
];

/// Per file: how often, the text, its replacement.
const EDITS: &[(&str, usize, &str, &str)] = &[
    // `gs` is the TEB itself here: its reads stay as they are.
    ("image.rs", 1, "rewrite_gs(b + va, len.min(size - va), &mut cursor)", "{ let _ = (va, len, &mut cursor); (0, 0) }"),
    // A thread has its TEB in `gs` as soon as it runs x86-64 code, whoever made it.
    ("start.rs", 1, "    crate::teb::for_every_thread();\n", ""),
    ("host/threads.rs", 1, "        handles::set_current_thread(h);\n        teb::current();\n", "        handles::set_current_thread(h);\n        silica_cross::want_stack(stack);\n        teb::current();\n"),
    // There is no frame of ours for catch blocks: they are called from Rust.
    (
        "seh.rs",
        1,
        "    let c = consolidate_info();
    if (c.begin..c.end).contains(&(pc as usize)) {
        return Some((&c.function, c.begin as u64));
    }
",
        "",
    ),
    (
        "seh.rs",
        1,
        "    let c = consolidate_info();
    if base == c.begin as u64 {
        return c.unwind.as_ptr();
    }
",
        "",
    ),
    ("seh.rs", 1, " || consolidate_info().begin as u64 <= pc && pc < consolidate_info().end as u64", ""),
    // Guarded memory: its faults have the ARM64 state, which silica-os does not read.
    ("test.rs", 1, "silica_os::fault::add(unguard)", "silica_cross::add_fault_hook(unguard)"),
    ("test.rs", 1, "&silica_os::fault::Fault", "&silica_cross::Fault"),
    // An import nobody provides: a marked address in place of a stub of x86-64 code.
    (
        "image.rs",
        1,
        "pub fn unresolved(dll: &str, sym: &str) -> usize {",
        "pub fn unresolved(dll: &str, sym: &str) -> usize {
    UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner()).push(format!(\"{dll}!{sym}\"));
    silica_cross::unresolved(format!(\"{dll}!{sym}\"))
}
fn unresolved_stub(dll: &str, sym: &str) -> usize {",
    ),
];
