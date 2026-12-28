//! Repository maintenance. Run with `cargo xtask <command>`.

mod policy;
#[path = "../../apps/silica/replacements.rs"]
mod replacements;
mod wide_stores;

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "xtask")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Enforce the asset policy: the repository holds only small text files
    /// we wrote. Checks tracked and untracked-but-not-ignored files.
    Policy {
        /// Check only what is staged for commit (used by the pre-commit hook).
        #[arg(long)]
        staged: bool,
    },
    /// Point git at .githooks/ so every commit runs the policy check.
    InstallHooks,
    /// List the title's 256-bit stores for `SILICA_PATCH_WIDE` (macOS):
    /// `cargo xtask wide-stores <cached title image> > wide-sites.txt`.
    WideStores {
        /// The mapped title image in Silica's cache (`images/silica-image-<hash>.dll`).
        image: PathBuf,
    },
    /// Compile the replacement shaders into target/shader-replace, as the build of the program for Wine does.
    Replacements,
}

fn main() -> Result<()> {
    let root = workspace_root();
    match Cli::parse().command {
        Cmd::Policy { staged } => policy::run(&root, staged),
        Cmd::WideStores { image } => wide_stores::run(&image),
        Cmd::Replacements => {
            replacements::compile_all(&root);
            Ok(())
        }
        Cmd::InstallHooks => {
            let status = Command::new("git")
                .args(["config", "core.hooksPath", ".githooks"])
                .current_dir(&root)
                .status()
                .context("running git")?;
            anyhow::ensure!(
                status.success(),
                "git config failed (is this a git repository?)"
            );
            println!("hooks installed");
            Ok(())
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace")
        .into()
}
