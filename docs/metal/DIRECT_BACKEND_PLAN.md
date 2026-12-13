# Plan: a direct shader backend to Metal (no DXIL, no Apple IR converter)

Written 13 Dec 2026 as the brief for an agent who takes this on. Read the whole file before writing code.

## Goal

Lower GPU time a frame on the M5 (16 GB): today ~35 ms at the spawn point, launcher defaults, 1080p output with
MetalFX balanced and frame generation on. The aim is well below 30 ms, so that the title's ray tracing could
later fit at a steady 30 fps.

Success is measured only by in-game GPU ms, with A/B runs (rules below), and by a picture the user has checked.

## Today's path, and why it is slow

```
console GFX10 code (in the DXBC container's DXIL part)
  -> crates/winmac-shader: gfx10 decode -> ir -> structure -> emit/lower.rs (console semantics)
  -> our own DXIL module (emit/shader.rs, emit/bitcode.rs, opt in emit/bitcode/opt)
  -> tools/macos/metal-bridge.sh: Apple's libmetalirconverter (DXIL -> AIR, `convert_as`)
  -> MTLLibrary -> pipeline (Apple's backend compiler, MTLCompilerService)
```

What the counters say. Xcode GPU captures of a sun frame, 13 Dec, `~/Desktop/submits-3-4 Counters.csv`; the
handle-to-program map is in the run log `bench-logs/play-2026-12-13-0042.log`.

- Two compute encoders hold 66 % of the ALU work, at an occupancy of only ~30 %:
  - 578 dispatches, among them be6ce5d8 and bad01f53;
  - 12 dispatches: 2dc364df, 940c2635 and others.
- Register spills (stack traffic) occur in:
  - be6ce5d8;
  - the sun/light family 8bbcbda6 and 776d835d, whose ALU is only 16 % busy, so they wait on spills;
  - a 1120x624 pixel shader, not yet named.
- ALU utilisation is 37–45 %. 40–70 % of the instructions are integer: the emulation of console float rules,
  lane masks as i1 logic, and wave64 split over Apple's 32-lane SIMD groups.
- The converter reads every descriptor through its heap ABI. Textual live-value peaks in AIR are 195–237 in the
  large programs.

What has been tried and is not the lever. Details are in `docs/metal/SHADER_COST.md` and
`docs/metal/TRANSLATOR_PLAN.md`.

- Built and off, no gain:
  - `WINMAC_BOOL_HOIST`;
  - `WINMAC_HANDLE_LOCAL` (fewer live descriptors, but slower);
  - half rate.
- Graphics settings set to low: no gain.
- Thread-group merging: microbenchmark max 1–4 %.
- `WINMAC_LOOSE_MATH=<hash,...>` (inexact float rules in listed programs): −1.1 ms in one pair. Its picture
  check was pending at the time of writing.

## The approach: a second backend from our own module, per program

Do not write a new translator from the console ISA. All console semantics are in `emit/lower.rs` and
`emit/lower/*`, about 57k lines with ~400 tests:
- exec masks;
- wave64 halves;
- LDS ordering;
- float rules;
- descriptors and waterfalls;
- and much more.

Rewriting that is months of work and would bring back fixed bugs.

**Instead:** take the DXIL *module we build in memory* (`emit::shader`, before or after `bitcode/opt`) and emit
**Metal Shading Language** from it. Compile it with `newLibraryWithSource`, in place of the bitcode through
Apple's converter.

What this gains:
- No converter. Its descriptor heap ABI, bounds checks and generic code shapes go away.
- Our own resource model can be used. For example:
  - textures as `texture2d<float>` taken straight from an argument buffer of our own layout;
  - native `simd_*` ops for wave operations;
  - `half` where the module says f16;
  - function constants for per-pipeline facts.
- Full control over what is live where. Spills are the top cost.

Why MSL text and not AIR bitcode:
- AIR is undocumented and versioned. MSL is stable and readable, and Apple's compiler optimises it fully.
- Compile time is higher, but pipelines are cached (see the cache section).
- AIR can come later, if MSL works.

**Per program, opt-in:** `WINMAC_DIRECT=<hash>[,<hash>...]`, like `WINMAC_LOOSE_MATH`
(`crates/winmac-gpu/src/shader_cache.rs`, `loose_math_for`). Every other program stays on the DXIL path. The
top ~10 compute programs are about a third of the compute time, so the backend never has to cover all ~10,000
programs.

## Phases (each ends with a gate; stop if the gate fails)

### Phase 0: is the gain real? (1–3 days, no backend code)

1. Pick 8bbcbda6008eaa37. It spills, it is the sun cost, and it has 13.8k DXIL lines.
2. Its translation is in `target/shader-analysis/p0/8bbcbda6008eaa37.compute.dxil(.ll)`. Make it again with
   `target/release/examples/translate <cdxil> <out> game`.
3. Write its MSL by hand, guided by the `.ll`: the same algorithm, but with our own simple binding (below).
4. Build a standalone Metal harness, a small Objective-C program with GPU timestamps.
   - It runs the converter's version (the converter's metallib, as the bridge makes it) and the MSL version on the same synthetic
     inputs.
   - Compare outputs and time with GPU timestamps.
5. **Gate:** the MSL version is ≥ 25 % faster on the GPU with equal outputs. If it is not, the direct backend
   will not pay; report that and stop.

### Phase 1: binding contract (the hard part, design first)

The host binds the converter's ABI today. Before generating code, write down exactly what a direct program
receives:

- **Top-level argument buffer**, bound at buffer index 2 (`setBuffer:tlab ... atIndex:2` in
  `metal-bridge.sh`).
  - Root constants and user data, as `emit/root.rs` and `emit/host.rs` lay them out.
  - Descriptor tables as offsets into the heaps.
- **Resource heap and sampler heap.**
  - Entries in the converter's runtime format: `IRDescriptorTableEntry` (gpuVA, textureViewID, metadata),
    24 bytes, see Apple's `metal_irconverter_runtime.h`.
  - Heap sizes are 1,000,000 or 2,097,152 slots (`shaders/replace/view_heap_layout.hlsli`).
  - In MSL these can be read as a `device` struct array. A texture entry's `textureViewID` becomes a
    `texture2d<...>` through `MTLResourceID` in an argument buffer.
  - Confirm how the bridge writes them (`list/metal.rs`, `metal/texture.rs`, `descriptor/`).
- **Thread group size, LDS, and the wave64 halves exchange memory.** These are already threadgroup memory in
  the module.
- **Gate:** a hand-written MSL compute kernel bound by the *unchanged* host reads a real heap texture and a
  root constant correctly in the game. Prove this with the `WINMAC_SHADER_REPLACE` mechanism
  (`crates/winmac-gpu/src/shader_replace.rs`). Note that this mechanism takes HLSL→DXIL today, so a small
  extension is needed to load a `.metal` instead.

### Phase 2: the MSL emitter for compute (2–4 weeks)

- **New module:** `crates/winmac-shader/src/emit/msl.rs` (or `crates/winmac-msl`). Input is our module as it
  stands after `bitcode/opt`. Output is MSL text plus a small reflection: thread group size and the bindings
  used.
- **Cover what the top programs use, nothing more.**
  - Arithmetic and casts, phis, branches.
  - `dx.op` calls: buffer loads and stores, texture loads, samples, gathers, stores.
  - Wave ops, barriers, atomics.
  - `createHandleFromHeap`, `annotateHandle`.
  - Let the census (count `dx.op` calls in the `.ll` disassemblies) list the ops in the top 10 programs first.
- **Control flow:**
  - Our module is structured after `structure.rs`, so emit `if` and `loop` from the region tree where
    possible.
  - Fall back to a `switch`-in-loop state machine only where needed.
- **Host side:**
  - In `metal-bridge.sh`, a `make_pipeline` variant that takes MSL source (`newLibraryWithSource:` with
    `MTLCompileOptions` fastMath off, `preserveInvariance` as needed).
  - The pipeline cache key gets the MSL text's hash.
- **Gate 2a (exactness, offline):** for each listed program, the MSL path gives the same outputs as the DXIL
  path on the M5. Run both on recorded or synthetic inputs in a harness; bit-exact except where documented.
  - Reuse the interpreter checker idea (`emit/bitcode/opt/check.rs`, `bool_hoist_tests.rs`) for the module
    side.
- **Gate 2b (game):** an A/B with `WINMAC_DIRECT=` the top 5 against off. It must show a gain beyond noise,
  have no GPU errors, and the user must accept the picture.

### Phase 3: make the gain bigger (where phase 2 shows the cost)

- Lane masks as `simd_ballot` and `simd_vote` instead of i1 chains, where a console wave maps to one SIMD
  group.
- `half` arithmetic where the module carries f16.
- An optional relaxed-float mode per program (as `LOOSE_MATH`).
- Descriptors read once at their use, through Metal's `texture2d` handles.
- Function constants for per-pipeline facts: formats, strides, user-data values that never change.
- Look at the counters again (Xcode capture, below) after each step.

### Phase 4: pixel and mesh (only if compute paid)

- The spilling 1120x624 pixel shader and the mesh shaders (216–252 registers) are the render side's top cost.
- Name the pixel shader first: render encoders need the pipeline handles in their labels.
- Stage I/O, mesh payloads and interpolation must match `emit/lower/mesh.rs` and `io.rs`.

## How to measure (rules that cost a day to learn)

**Never run** the game while the other session's mtl4/`victory.exe` runs: check with
`pgrep -fl 'victory|winmac.exe run'`. Stop only processes you started.

**A/B runs:** `tools/macos/ab-run.sh warm VAR=val ...`.
- It starts the launcher unattended (`WINMAC_KEYS=menu:Enter`).
- It waits until `pipelines_waiting` < 5, then measures 150 s and closes the game.
- Evaluate the last 24 frame summaries with no pipelines waiting (median `gpu_ms`).
- Alternate on and off. Single pairs have ±1–2 ms noise, so use two pairs for a decision.

**Shader rebuilds:**
- Any change to `crates/winmac-shader` changes `winmac_shader::SOURCE_HASH`, so every program is translated
  again.
- Apple's per-app pipeline cache for CrossOver (`<DARWIN_USER_CACHE_DIR>com.codeweavers.CrossOver.wineloader/com.apple.metal`)
  holds only ~2 GB, about one full pipeline set. Alternating variants evicts each other, and every start then
  recompiles for minutes.
- Measure only after `pipelines_waiting` is 0.
- The bridge's own archive (`WINMAC_METAL_CACHE=<folder>`) caches the IR. Its `pipelines.metallib` finds mesh
  pipelines but almost no compute pipelines, for a reason still unknown. Per-kind counters are logged at each
  save ("binary archive by kind").

**GPU capture:**
- Start the game with
  `WINMAC_METAL_CAPTURE_AT=999999999 WINMAC_METAL_CAPTURE_TRIGGER=<file>`.
- Writing `list` to the file logs the GPU ms of each submit. Writing `a-b` captures submits a..b to
  `~/Desktop/submits-a-b.gputrace` (~7 GB).
- In Xcode, profile the trace and export the counters CSV.
- Encoder labels carry pipeline handles; the run log maps handles to program hashes ("pipeline made").

**Builds:**
- `cargo build --release -p winmac --target x86_64-pc-windows-gnullvm` (game).
- `tools/macos/metal-bridge.sh target/metal x86_64-w64-mingw32-clang` (bridge).
- `cargo test -p winmac-shader --release --lib` (398 tests).

**Rules for every change:**
- Put it behind its own `WINMAC_*` switch, salted in the shader cache key.
- Keep it off until its A/B is done.
- Code, comments and docs in English.
- Do not commit without the user's OK.

## Risks

- The heap ABI (phase 1) is where this can stall. Do not write the emitter before the phase 1 gate passes.
- Apple's MSL compile times: thousands of programs are fine only because the backend is per program. Keep it
  opt-in.
- Exactness: the DXIL path is exact by construction and tested; the MSL path must earn that with phase 2a.
  Wrong light or black areas are the typical failure and are only seen in the game.
- The gain is an estimate (3–6 ms for the top programs) until phase 0 measures it.

## Deliverables per phase

- A section appended to this file: what was built, the numbers, and the gate's result.
- Switches documented where they are read (`mac_switches.rs` or `shader_cache.rs`).
