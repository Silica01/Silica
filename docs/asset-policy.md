# Asset policy

Silica is a compatibility layer. It does not contain the title it runs, and
the repository never carries the title's files.

## Never committed

* game files of any kind: packages, archives, textures, models, audio, video,
  shader containers or bytecode taken from the title;
* executables and libraries, the title's or anyone else's (`.exe`, `.dll`,
  PDBs, static libraries, installers);
* memory dumps, crash dumps, GPU captures and replay captures;
* logs, screenshots or traces that carry game data (buffer contents, decoded
  strings, asset names in bulk).

You supply your own legally obtained copy of the title. Silica reads it from
`game_dir` in `silica.toml` and writes derived data to `cache_dir`; both live
outside the repository.

## The exception

The repository ships one data file and no shaders made from a title's programs.

* `crates/silica-formats/src/bcpack-tables.bin`: the BCPack texture format's
  constant tables. Nothing decodes without them and they cannot be derived.
  `SILICA_BCPACK_TABLES=<file>` reads another copy instead.
* `shaders/replace/` holds the replacement-shader format
  (`shaders/replace/README.md`), a heap layout include and five compute
  shaders written for Silica (GPL-3.0-or-later). The folder is exempt
  from the static checks so that replacement HLSL a user writes for their own
  use can be built from it (`<hash>.<stage>.hlsl`, with optional `.interface`
  and `.views` files). Nothing taken from the title goes in it.

## Enforcement

`cargo xtask policy` checks every tracked file and every untracked file that
is not ignored; `cargo xtask policy --staged` checks what is staged, and
`cargo xtask install-hooks` makes every commit run it. A file passes only if
its extension or name is on the allowlist, it is at most 512 KiB, it is text,
it holds no long hex or base64 runs and it starts with none of the signatures
of executables, shader containers, textures, media or archives. The two
exceptions above are listed with their reasons in `xtask/src/policy.rs`;
`shaders/replace/` is exempt as a directory because some replacement programs
are larger than 512 KiB.

A few places have a rule of their own, each named in `xtask/src/policy.rs`:

* `third-party/` holds unchanged releases of libdeflate 1.27 and Opus 1.5.2: their C sources and licence files pass,
  with the constant tables in them;
* our own x86-64 assembly (`src/x86/*.s`) and the two files `tools/macos/x86-blobs.sh` assembles from it;
* PNG pictures in `docs/images/`, when they really are PNG files;
* `tools/macos/metal-bridge.sh`, up to 1 MiB.

The signatures of executables, shader containers, textures, media and archives are refused there too.
