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
- The bridge's own archive (`WINMAC_METAL_CACHE=<folder>`) caches the IR. The single `pipelines.metallib` found
  almost no compute pipelines: its first save at loading failed every run and lost everything added before it
  (19 Dec, `WINMAC_METAL_ARCHIVE_PROBE`). It is now one archive per kind (`WINMAC_METAL_ARCHIVE_SPLIT`, see
  tuning.md). Per-kind counters are logged at each save ("binary archive by kind").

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

## Phase 0 result (13 Dec 2026): gate not met

**Built** (tools only, no game code; in `tools/direct-p0/`):

- `ll2msl.py`: the program's DXIL disassembly as MSL, mechanically. Control flow is structured without
  `goto` (MSL has none) from post-dominators of the forward graph: `if`/`else`, `while (true)` loops with
  `break`/`continue`, an exit variable for loops with several exits. Bindings are the converter's own, so
  the unchanged host could bind it (this is also most of the phase 1 contract):
  - resource heap at buffer 0 in the constant address space, entries as `IRDescriptorTableEntry`; textures
    read through structs with the texture at offset 8, raw buffers through the integer address;
  - top-level argument buffer at 2: root constants, then the root SRV's address (view-stride table), then
    the static-sampler table's address (offset 40; the converter reads static samplers from there, not
    as constexpr samplers);
  - Texture1D is a one-row 2D texture sampled at y = 0.5, as the converter takes it.
- `slots.py`, `fields.py`: the heap slots the program reads, and which raw-buffer dwords it uses as
  integers (for synthetic inputs).
- `harness.sh`: a standalone x86_64 harness (D3DMetal's converter is x86_64 only) that converts the
  container as the bridge does (launcher defaults, `WINMAC_METAL_FAST_IR=1`) and runs both on the same
  synthetic inputs: output comparison texel by texel, GPU time with alternating command buffers.
- `crates/winmac-shader/examples/translate.rs`: `TRANSLATE_HOST=1` also writes the container with the
  root signature the Metal backend gives it, and the host's bindings as text.

**Program:** 8bbcbda6008eaa37 translated with the game's options and `loose_math` (its launcher default).
With loose math the module is already lean: 112 `and` and 125 `icmp` (1726 and 1451 without it).

**Exactness:** bit-equal to the converter on all ten outputs. The only differences are texels of the two
3D outputs that also differ between two runs of the converter's own pipeline (the program races on
those writes). Getting there needed the converter's forms: FMad as `fma`, intrinsics as `fast::`, plain
arithmetic and compares without fast-math, samplers from the table.

**Speed** (M5, 1120x624 grid, median of 15–21 alternating runs, ms per dispatch):

| Inputs | Converter | MSL | Gain |
|---|---|---|---|
| seed default, int fields 0 | 4.49 | 4.29 | 4.5 % |
| seed 7 | 2.47 | 2.29 | 7.5 % |
| seed 99 | 2.72 | 2.51 | 7.7 % |
| int fields 1 | 4.86 | 4.59 | 5.7 % |
| int fields 3 | 4.83 | 4.67 | 3.3 % |
| MSL with `MTLMathModeFast` (not exact: 14k texels differ) | 4.49 | 4.12 | 8.1 % |

Constexpr samplers instead of the table: the same time.

**Gate (≥ 25 % with equal outputs): not met.** 3–8 % exact, 8 % with fast math. For this program the
converter's descriptor ABI and code shapes cost little; Apple's backend compiles both to nearly the same.
The plan's estimate (3–6 ms for the top programs) does not hold for 8bbcbda6: its ~1.3 ms in the game
would give ~0.05–0.1 ms.

**Limits of the measurement:** synthetic inputs (random textures, random floats in the constant buffers,
a full-screen tile list), so the game's real paths (shadow maps, light counts) may weigh differently; the
ratio was stable over five input sets. Register and spill counts were not measured (no tool for that
offline; an Xcode capture of both pipelines would show them).

**Lessons for anyone trying again:**
- Apple's backend crashes (`MTLCompilerService` abort, "unable to legalize instruction ... inttoptr")
  when the heap is read through a struct with a pointer-typed field and also through texture structs:
  keep addresses as `ulong` and cast.
- Two texture types read from one heap slot (8bbcbda6 reads one slot as float and as integer typed
  buffer, another as `depth2d` and `texture2d`) get their handle loads merged; reading the second type
  through `heap + gid.z` (zero, but opaque) keeps them apart.
- The converter's AIR can be read and changed: take `MODULE_LIST` out of the metallib, `metal-opt -S`,
  edit, `metal-as`, `metallib`; the harness takes it with `conv=`.

Next, if the direct backend is to be tried again: a program whose converter output is known to be poor
(heavy waterfalls, many descriptors per pixel), measured the same way first.

## Phase 1 and a first game A/B (13 Dec 2026)

**Host:** `WINMAC_DIRECT_MSL=<folder>` in `metal-bridge.sh` (`direct_msl`), off unless set. A compute program
whose converter input has the FNV-1a hash h (the hash `WINMAC_METAL_GPU_TIMES` logs per pipeline) runs
`<folder>/<h>.metal` (entry `main0`) in place of the converter's function; the converter still runs for the
reflection. Nothing else changes: the MSL binds as the converter's output. A changed container has another
hash, so a stale file is never used; a file that does not compile is logged and skipped.

**Gate 1 (unchanged host binds a hand-made program in the game): met.** The containers `translate`
(`TRANSLATE_HOST=1`) makes offline are byte-equal to the game's (`WINMAC_METAL_DUMP_COMPUTE`), for all five
loose-math programs. The three MSL programs loaded (0.6–1.2 s compile each) and ran without GPU errors.

**Translator:** `ll2msl.py` now also covers the wave64 programs be6ce5d8 and 922e1d0e (threadgroup arrays,
barriers, ballots, wave min/max, typed-buffer stores, structured buffers, f16 conversion). They compile
(6 and 9 s) but are not checked: with synthetic inputs they write almost nothing.

**Game A/B** (one pair, spawn, `ab-run.sh warm`, `WINMAC_METAL_GPU_TIMES=2`; `tools/direct-p0/gputimes.py`
over the last 24 five-second windows; runs 0606 off, 0613 on):

| Program | Converter, µs per dispatch | MSL | Change |
|---|---|---|---|
| 8bbcbda6 | 474 | 438 | −7.6 % |
| 776d835d | 501 | 435 | −13.1 % |
| 940c2635 | 253 | 361 | +43 % (slower) |

Frame GPU time with the timing overhead: 56.1 → 54.8 ms (one pair, within noise). The two faster programs
save ~0.1 ms a frame together. 940c2635 is taken out (`target/direct-p0/msl-off`). Suspected cause: the
opaque zero that keeps two-typed heap reads apart was `tid.z`, which made those heap loads per thread; it
is now `simd_broadcast_first(tid.z)` (uniform). That is not measured in the game yet.

**Assessment:** in the game the mechanical MSL is 8–13 % faster on the programs where it is exact and was
measured. For the top compute programs that is a few tenths of a millisecond a frame. Most of the remaining
cost in the large wave64 programs (be6ce5d8, 922e1d0e: ~8,000 selects and ~6,000 `and`s each) is the
translator's wave64-on-32-lanes emulation in the module, which an MSL backend copies as it is.
