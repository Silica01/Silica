//! mac: the macOS build (the native launcher, no Wine) is built as
//! the Windows one is (silica-gpu's build.rs says why).
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && matches!(std::env::var("CARGO_CFG_TARGET_ARCH").as_deref(), Ok("x86_64" | "aarch64"))
    {
        println!("cargo:rustc-cfg=windows");
    }
}
