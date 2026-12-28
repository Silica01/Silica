# Developing

How Silica is worked on. Mac details are in [docs/macos.md](docs/macos.md); the design is in [docs/architecture.md](docs/architecture.md).

## Rules the code follows

- **Assets:** no game files and no Apple SDK files in the tree ([docs/asset-policy.md](docs/asset-policy.md)). `cargo xtask policy` checks it; `cargo xtask install-hooks` runs it before every commit.
- **One fix per commit.** Mac-only changes start with `mac:`.
- **New behaviour goes behind a `SILICA_*` switch.** The code's default is off; once a switch is measured with no cost it is turned on in `tools/macos/play-main-mac.sh`, where `<SWITCH>=0` still turns it off. Mac-only changes stay in their own files or functions where possible.
- **Build from source only.** Never run prebuilt binaries from elsewhere.
- **No whole-crate `cargo fmt`.** Write new code in the surrounding style (lines up to about 115 wide).

## Build and test

```bash
./setup.sh                    # first time: Wine, D3DMetal, Silica
cargo test -p xtask -p silica-core -p silica-pe -p silica-formats -p silica-pipeline -p silica-deflate -p silica-opus -p silica-os   # tests that need no Windows calls
WINEDLLOVERRIDES="d3d12,d3d12core,dxgi=b" tools/macos/test-wine.sh --workspace --no-fail-fast   # GPU tests under Wine
sh tools/macos/metal-bridge.sh target/metal <x86_64-w64-mingw32 compiler>                       # the Metal bridge
```

Rebuild the Metal bridge after any change to `tools/macos/metal-bridge.sh`, including a field added to an argument struct: a stale bridge reads the wrong fields and input or rendering breaks.

`SILICA_DIAGNOSTICS=1 tools/macos/silica.sh ...` builds with the debugging switches (logs, frame capture).

## Measuring a change

- **Use fixed views** so runs can be compared, and name each scene apart (a standing scene and a drive differ a lot). `SILICA_KEYS=<seconds>:<key>,...` scripts key presses in the game (times count from when input comes up), for example `60:L:3.6` to swing the camera; a driven run is never compared with a standing one.
- **Count frames over a fixed window** with other apps closed. To claim a gain under 15 %, run with and without in turns (A B A B). A switch that changes shader translation rebuilds pipelines each time it flips, so test it in blocks: one warm-up run, then three of each. `SILICA_AB=<SWITCH>:<seconds>` flips a run-time switch within one run.
- **Expect a slow state** in some long runs unless the macOS settings in [docs/SLOW-RUNS.md](docs/SLOW-RUNS.md) are set. Take three runs a side and report the spread.
- **Do not build while the game boots**: background builds slow the start several times over.
- **Use frame replay for GPU changes** ([docs/replay.md](docs/replay.md), `tools/macos/replay.sh`). Recordings contain game shaders: keep them local, never commit them.
- **Look at the picture first, speed second.** A change that passes every test can still draw wrong pictures in the game.
