# Translator GPU cost plan (12 Dec 2026)

## Goal

Make the translated game shaders cheaper on the GPU without changing the picture. After fullscreen, 60 Hz and
NATIVE_F16, the GPU spends about 35.6 ms per frame (A/B runs 1345–1359). Most of that time is the title's own
translated programs: in run 0245 compute was 29.4 ms per frame across 503 programs, and render was 15.2 ms.

## What the counter trace showed

The trace is `Metal System Trace` with the `silica` template (Performance Limiters), 5 s in free play.

| Counter | Mean | Reading |
|---|---|---|
| GPU bandwidth | 38 GB/s | Not memory-bound; the M5 does about 150. |
| Texture read/write limiter | 12 % / 7 % | Not texture-bound. |
| Integer and conditional limiter | 47 % | The largest ALU limiter. F32 is 22 % and F16 is 5 %. |
| Instruction throughput | limiter 48 %, utilisation 18 % | Instructions are ready but wait. |
| Compute shader launch limiter | 41 % | Many small threadgroups: 810 pipelines use 32 threads and 409 use 64. |
| Stack L1 read bandwidth | 24 GB/s | More than buffer reads (16.5 GB/s). Apple's compiler spills registers. |
| Total occupancy | 40 % | The occupancy manager's target was 55 %. |

The translator emits no `alloca`. Stack traffic therefore comes from register spills in Apple's backend. Every
register dword is an `i32` (`emit/lower.rs` header), and a value is bitcast for float math.

## Where the integer work and the registers likely come from

These are hypotheses that phase 0 has to confirm or reject.

1. **Typed buffer loads with a dynamic format** (`emit/lower/buffer.rs::typed_buffer_load`). Each load becomes a
   branch with two loads and phis, because the view's format is known only at run time.
2. **Scalar (SALU) code run per lane.** Console address math, descriptor builds and loop counters run on Apple as
   ordinary per-thread integer ops. If structurisation puts lane-dependent phis on scalar registers, the backend
   loses uniformity and keeps one copy per lane, in registers.
3. **Descriptors held live.** A buffer or image descriptor is 4–8 dwords. If the lowering keeps them as values
   from their first load to their last use, they occupy registers across the whole program.
4. **Wave64 and EXEC emulation** (`wave.rs`, `whole_wave`, `exchange`, lane masks). Ballots, cross-lane ops and
   mask arithmetic are integer work that native code would not need.
5. **Phis at joins.** Every register written on a path can get a phi at the join. In large programs this
   lengthens live ranges and drives up register pressure.

## Phase 0: measure before changing anything (1–2 sessions)

1. **Per-program cost list.** Take the top 30 programs by GPU time from a `SILICA_METAL_GPU_TIMES=2` run
   (`shprof.py`). Check them against the Instruments shader timeline. The timeline can overstate cost that
   overlaps with other work, as `ambient_gather` showed.
2. **Static census per program**, a new tool modelled on `sp3dump`, over the DXIL the translator emits. Count
   integer ops, float ops, branches, phis, typed dynamic-format loads, descriptor loads and wave-emulation ops,
   and the peak number of live values (an estimate of register pressure).
3. **Apple's view of the top programs.** Add `SILICA_METAL_CAPTURE=<frame>`, which writes one frame through
   `MTLCaptureManager` to a `.gputrace`. Xcode's GPU debugger shows per pipeline the registers, spills,
   occupancy and instruction mix. This is the only way to see spills per shader.
4. **Output:** a table in `SHADER_COST.md` with columns program | ms | int % | spills | cause (1–5). It decides the
   order of phases 1–3.

## Phase 0 results (12 Dec, runs 1418 and 1423)

**Ranking** (`SILICA_METAL_GPU_TIMES=2`, run 1418, 12 windows): compute is 26.3 ms per frame across 488
programs. The top 10 take 7.6 ms and the top 30 take 12.6 ms. Order: 34fb51b8 (1.88 ms), 8bbcbda6 (1.32),
776d835d (1.10), 922e1d0e (0.94), be6ce5d8 (0.54), 915ed81e (0.47), and then programs under 0.4 ms each.
Translations of all 10,062 programs are in `target/shader-analysis/p0/`. The top 30 are disassembled there as
`.dxil.ll` (not in git).

**Census of the top 30** (`scratchpad/census.py`):

- Integer ops are 34–46 % of instructions and float ops are about 13 %.
- Bitcasts are about 30 % of the lines; they are free.
- Estimated peak live values: 120–280 in the large programs. That matches the spills in the counter trace.

**Where the integer ops come from:**

- **The denormal flush** (`Lower::ftz`, five ops on the bits) is about **two thirds** of all integer ops,
  weighted by GPU time.
- The **±0 fix-up** of min and max (`max_min_flushed`) is about 10 %.
- The flush is applied to the operands of min, max, med3, cube, `v_cvt_flr` and the output modifier.

**The M5 itself, tested with Metal kernels** (`scratchpad/denorm*.m`, `zeros.m`), safe and fast math alike:

- **These flush fp32 denormals to a zero of the same sign, on input and on output:** multiply, add, subtract,
  FMA, divide, sqrt, rsqrt, exp2, floor, fract, saturate and the compares. That is exactly the console's rule
  (read as zero, sign kept).
- **These do not flush:** min, max, negate, abs and a value passed through. They keep the denormal bits.
- min and max of +0 and −0 always give −0, so the ±0 fix-up stays necessary.

**Where the flushed operands come from**, for the `0x7F800000` tests in the top 30, weighted by ms:

| Source | Share |
|---|---|
| select (mostly the legacy multiply's `0 × x` select) | 34 % |
| arithmetic result (fadd, fmul, FMA, ...) | 30 % |
| load / texture | 13 % |
| phi | 9 % |
| constant | 8 % |
| saturate | 3 % |
| abs | 2 % |

## Phase 1, first step: `SILICA_HOST_FLUSH` (new, from phase 0)

Mark as flushed (`note_flushed`) the result of every operation that the M5 flushes. Then `Lower::ftz` drops its
five ops there:

- arithmetic: fadd, fsub, fmul, fdiv, FMad, FMA;
- unary ops: sqrt, rsqrt, exp, log, frc and the roundings;
- a select whose arms are both flushed;
- a phi whose incoming values are all flushed.

This is **bit-exact on the M5**, as long as the path through Apple's IR converter keeps those operations as
operations. One risk to test: the converter could turn `fsub -0, x` (our negate) into a plain `fneg`, which does
not flush. So the first thing is a test from DXIL through the IR converter to the GPU, with denormal inputs, for
every operation on the list.

Expected: about 60–70 % of the flushes fall away. That is roughly 40 % of the integer ops and about 15 % of the
instructions in the top programs. How much GPU time that saves only an A/B will show.

**Still open from phase 0:** spills per shader. That needs a Xcode GPU capture (`SILICA_METAL_CAPTURE`, not
built yet) and a look at Xcode's pipeline statistics.

## Steps 1–4 after the GPU capture (12 Dec, run 1651's counters)

The capture of submits 5–6 named the costs: 34fb51b8 20 % of the ALU work (occupancy 24 %), be6ce5d8 15 % (252
registers, the only spiller, stack traffic 101 GB/s), the integer share 62 % (be6ce5d8 73 %, f0c91b4d 76 %,
bad01f53 86 %), the launch limiter at 59–92 %. Four steps were checked, offline with
`crates/silica-shader/examples/translate.rs` (the game's options, byte-identical to its translations) and Apple's
converter (AIR counts):

- **Lane booleans made once: `SILICA_BOOL_HOIST` (steps 1 and 3).** Apple's AIR of be6ce5d8 held ~15.8k i1
  instructions of 46.5k. Guards are few (958 of 11,622 instructions); the i1 code is the structurisation's
  decision-diagram nodes, which `Lower::boolean` built again in every block that read them (the cache was per
  block). With the switch a node is built once at the end of the block that defines its last atom
  (`Bools::latest_born`) and read from there. AIR after the converter: be6ce5d8 44,199 → 41,729 instructions
  (i1 11,068 → 8,682), bad01f53 8,709 → 7,115 (i1 2,215 → 1,397); 34fb51b8 unchanged. 365 sampled programs: all
  convert, none grows, −0.6 % in total. `bool_hoist_tests.rs` (ignored, needs saved containers) runs 1,258 of the
  title's programs with and without it through the clean-up checker's interpreter: the same effects, all in SSA.
  Risk: values live longer; whether be6ce5d8's registers go up or down shows only on the GPU.
- **34fb51b8 (step 2).** No threadgroup memory, 32 threads per group. 349 of its 433 float compares are the
  legacy multiply's zero tests (214 `v_mul_legacy_f32`, 129 of them of two VGPRs). Those need both tests to stay
  exact (the sign of zero, `0 × inf`); no cheaper exact form was found. A constant operand of size ≥ 1 would
  allow `a × b + 0` (45 cases, about one instruction each): not worth it.
- **Halves machinery (step 3).** In wave64 programs, turning off `halves_walk`, `halves_whole_wave` or
  `halves_exchange` shrinks bad01f53 from 11,751 to 4,581 DXIL lines (be6ce5d8 52,418 → 42,295), but those make
  the programs exact across the console wave's halves; they stay.
- **Threadgroup merging (step 4).** A Metal microbenchmark on the M5 (`tg.m`: 140×156 groups of 8×4, as
  34fb51b8, against 2, 4 and 8 of them per group, light to heavy register use) gave at most 1–4 % (0.1 ms on
  34fb51b8). The launch limiter counter does not translate into time here: not worth the risk.

## Phase 1: cheap, local changes (by phase 0's ranking)

- **1a. Typed loads.** When a pipeline only ever sees one format class (float or integer), build it specialised:
  one load, no branch. The format class joins the pipeline key, and the dynamic path stays as the fallback.
  Before building, check how many programs and loads are affected.
- **1b. Keep scalar code uniform.** Phis on scalar registers whose conditions are uniform get no lane condition.
  Uniform values are formed from uniform sources (root data, group ID) so that Apple's compiler keeps them
  scalar.
- **1c. Rematerialise descriptors.** Load descriptors again near each use (cheap, cached reads) instead of
  holding them live, but only in programs with spills in phase 0.

## Phase 2: register pressure in the large programs

- Emit phis only for registers that are actually written on a path and read later. Check this against
  `live_edges`; part of it may already be done.
- Shorten live ranges by moving loads to their first use. Recompute cheap values (constants, address offsets)
  instead of keeping them live.
- Goal: no stack traffic in the top 10 programs.

## Phase 3: launch limiter and small dispatches (last, highest risk)

- Run consecutive dispatches of the same pipeline with no dependency between them concurrently or merged.
  `SILICA_METAL_CONCURRENT_PIPES` already exists as a test switch.
- Do not enlarge threadgroups: that changes the meaning of threadgroup memory, barriers and group IDs.

## Rules for every change

- Put each change behind its own `SILICA_*` switch (`mac_switches.rs`), with a salt in the shader cache key
  (`shader_cache.rs`). It stays off until its A/B is done.
- Add a test in `crates/silica-shader` next to the existing `*_tests.rs`. A change must not change what a
  program computes, only how.
- Measure with alternating A/B runs, 2× on and 2× off, 150 s each at the spawn (`abrun.sh`). The user then checks
  the picture by eye.
- Becomes a default only with the user's approval.

## Expected gain

Unknown until phase 0 is done. For a sense of scale: the top 10 programs took 9.0 ms per frame in run 0245. If
phases 1–2 make them 20–30 % cheaper, that is about 2–3 ms. The integer and spill share suggests more is
possible in single programs. Phase 0 also says where nothing can be gained.

## `SILICA_HANDLE_LOCAL` (13 Dec): built, slower, off

Root-addressed descriptors made in each block that reads them (index from the entry block's root dword, add and
shift per block) instead of once in the entry block (`Lower::handle`, `local_handles`, `local_index`). Offline:
textual peak of live AIR values be6ce5d8 237 -> 195, 8bbcbda6 228 -> 197 (the 25/15 texture descriptors held
through the program are gone), AIR +7 %. `bool_hoist_tests.rs` with `SILICA_CHECK_OPTION=handle_local`: 629
programs, same effects. In game, one pair measured after `pipelines_waiting` reached 0 (runs 0214/0221): on
36.2 ms GPU / 26.7 fps, off 34.5 ms / 27.9 fps. Slower; off. Fewer live descriptors did not pay for the extra
loads, so register pressure from descriptors is not the lever.

## `SILICA_LOOSE_MATH` (13 Dec): launcher default

Per program (`shader_cache.rs` `loose_math_for`, `Options::loose_math`, `Mac::loose_math`): the legacy multiply
as a plain multiply, `ftz` the identity, min/max without the signed-zero fix-up. Not exact. AIR: 8bbcbda6 and
776d835d 9,304 -> 6,108, 940c2635 6,448 -> 4,902, be6ce5d8 and 922e1d0e -10 %. Two alternating pairs at the
spawn, measured after `pipelines_waiting` reached 0: on 35.6 / 34.7 ms GPU, off 36.7 / 35.5 ms (about -1 ms),
no GPU errors, picture checked by the user. Desktop launcher default for be6ce5d8, 8bbcbda6, 776d835d,
922e1d0e, 940c2635.

## Halves walk (13 Dec 2026)

**Measured** with the phase 0 harness of `DIRECT_BACKEND_PLAN.md` (`tools/direct-p0/harness.sh`, two containers through
the converter, synthetic inputs that run the whole program: 2.1 M pixels of each output written; be6ce5d8 and
922e1d0e, game options with loose math):

| Translation | be6ce5d8 | 922e1d0e | Outputs |
|---|---|---|---|
| without `halves_walk` | −44 % | | equal |
| without `halves_whole_wave` | −44 % | | equal |
| without `halves_exchange` | −41 % | | equal |
| `halves_local`, no walk, whole wave or exchange (3 seeds) | −36 to −43 % | −42 to −46 % | equal |
| without `halves_coalesce`, `halves_exec_ballot` or `halves_local` alone | ±0.5 % | | equal |

**Why:** the walk makes every lane run all the code round a hand-over with its EXEC bit clear, so the whole program
runs predicated (`select`s on every write: ~4,200 `select i32` and ~9,000 i1 ops in be6ce5d8). The reads across the
halves that need it are few (console disassembly, `TRANSLATE_DUMP=1`):

- block 108 (twice more alike): `v_readfirstlane` + `v_cmp_eq` + `s_bcnt1`: "is this value the same in every lane",
  the choice of a fast path that computes the same;
- block 198 (and three more): `s_bcnt1 vcc` → `s_cbranch_scc0`: "does any lane need this block";
- block 356: min and max over the wave's 64 lanes (DPP, `v_permlanex16`, `v_readlane` 32 and 0), then a branch on
  their ratio;
- blocks 360 and 725: the first lane loads or sets the tile's flag (the tile is the group's: the same in both halves).

Half-local answers differ from the console's only where the two halves would decide differently (an "any lane" test
true in one half only; the min/max ratio near its threshold).

**Switch:** `SILICA_HALVES_LOCAL_FOR=<hash,...>` (`crates/silica-gpu/src/shader_cache.rs`, `halves_local_for`): the
programs listed get `halves_local` and no exchange, walk or whole-wave code. Keyed like the global settings (the
options are part of `translation_build`). Off unless set.

**Game A/B** (13 Dec, two alternating pairs, `SILICA_METAL_GPU_TIMES=2`, `tools/direct-p0/gputimes.py`; runs 0633/0639
and 0646/0651): be6ce5d8 615 → 254 and 594 → 107 µs a dispatch, 922e1d0e 977 → 269 and 941 → 390 µs. At the spawn
(night) the two ran in only 2–3 of ~24 five-second windows, so the frame's GPU time did not move (54.7 / 54.7 ms in the
second pair). No GPU errors; the user found the picture normal (night). Desktop launcher default since 13 Dec
(`SILICA_HALVES_LOCAL_FOR=be6ce5d8,922e1d0e`); a daytime check is still to do.

**More wave64 programs (13 Dec).** Of the top 40 compute programs (run 0646), ten wave64 ones translate smaller
without the walk offline (`translate` with `game`). But the game leaves out the walk's LDS part except for the programs
`SILICA_HALVES_WHOLE_WAVE_LDS` lists, so fd465200, a25ed0e3 and bdf438d5 are already without it there: the switch
left their containers unchanged (same FNV). Game pair 1502/1506 with d3e5b737, fd465200, a25ed0e3, bdf438d5 and
2561af95 added: 2561af95 4.4 → 2.2 µs a dispatch, but d3e5b737's pipeline (made, no error) was then never dispatched
(~87 dispatches a window before): most likely 2561af95's half-local counts feed d3e5b737's indirect dispatch. Not
taken. Harness: 2f03a2df half-local differs (16 of 179k values, deterministic otherwise); bad01f53 and 71883e40
differ run to run already (atomics), so the harness cannot judge them; 55679a05 and 17af15c4 write nothing on
synthetic inputs. To compare offline what the game runs, translate with the game's LDS list in mind.

## Guard branches (13 Dec 2026): exact, but no gain through the converter

`bitcode/opt/guards.rs` (`Options::guard_branches`, clean bit `GUARDS`): work whose result only lane-guarded selects of one
guard keep (`reg = select g, new, old`) moves behind a branch on `g`; selects of one guard in a row share the branch and
become joins. Exact: `guarded_work_moves_behind_its_guard` (SSA check and the interpreter on every seed), and every
harness run below gave equal outputs.

| Program (harness, through the converter) | Moved | GPU time |
|---|---|---|
| be6ce5d8 (walked) | 12,975 instructions, 2,077 branches | −3 % |
| 2f03a2df | 1,834 | +3.4 % |
| d3e5b737 | 3,280 | ±0 |
| bad01f53, 71883e40 | 1,134, 4,117 | +2.4 %, +1 % |

The branches survive the converter (be6ce5d8's AIR: 1,833 conditional branches instead of 378). The same idea on the MSL
path (`tools/direct-p0/ll2msl.py --guards`, where a moved value may serve several branches through a variable) gave
be6ce5d8 −15 % and 922e1d0e −18 % against the converter, but that path is not what the game runs. Not switched on
(`shader_cache.rs` leaves it `false`); kept for the MSL path and as a recorded result.

## Ports from the srt54558 MacBox GDK fork (13 Dec 2026, all off until an A/B)

- **`SILICA_PAIRED_WAVES=1`** (`emit/lower/paired.rs`, `lockstep.rs`; MacBox commits 5bc9f7e, 976a74e, a651e22, the
  VGPR cap of 06ba398, the shared uniform phis of f5a47d9, the walk-first order of ea0f700): a console wave64 runs in
  one 32-lane host wave, each host thread carrying lanes `n` and `n + 32`; exact, no barriers or hand-overs. Harness:
  be6ce5d8 and 922e1d0e paired were exact but 1.8–2× slower than walked (two lanes a thread, twice the registers), as
  MacBox found too: there it is now only the fallback where the walk cannot lower a program, and programs of more than
  64 VGPRs (`SILICA_PAIRED_MAX_VGPRS`) are not paired. Same here. With the switch off every translation is
  byte-identical to before (checked on five programs); 400 tests pass. Not taken: MacBox's synthetic-site check (no
  `sites` module here) and its phi CSE in the clean-up's REUSE (that runs only with `shader_clean`).
- **`SILICA_METAL_REQ_TPG=1`, `SILICA_METAL_FWD_PROGRESS=weak|simd`, `SILICA_METAL_CONTENTION_RELIEF=none`**
  (`metal-bridge.sh`): compute pipelines made with `requiredThreadsPerThreadgroup` (the reflection's thread group),
  mesh pipelines with `requiredThreadsPerMeshThreadgroup`, and the macOS 27 compute hints.
- **`SILICA_METAL_DIRECT_INDIRECT_COMPUTE=3`**: like `2`, but the encoder is ended only after a barrier the title
  asked for, not at pipeline changes (`2` was 11 ms slower a frame with `SERIAL_COMPUTE=direct`, runs 1710/1717).
- **Not ported:** `WAVE_PLAN` (per-resource compute barrier planner: needs every dispatch's read/write set, which
  heap-indexed programs, the rule in this title, leave unknown) and `MTL4_COMPILER` (Metal 4 compiler and archive: a
  rewrite of the pipeline cache; load times, not frame time).

**A/B of the ports** (13 Dec, two alternating pairs, launcher defaults both sides, no GPU_TIMES; runs 1738/1745 and
1756/1803; on = `REQ_TPG=1 FWD_PROGRESS=weak CONTENTION_RELIEF=none DIRECT_INDIRECT_COMPUTE=3 PAIRED_WAVES=1`):
off 41.4 / 42.2 ms GPU, 22.8 / 20.8 fps; on 42.0 / 40.7 ms, 20.9 / 22.3 fps. The pairs disagree, inside the noise; no
GPU errors, no hangs, picture normal. Not made defaults: all stay off.

## M5 package (13 Dec 2026): desktop launcher defaults

`SILICA_METAL_SERIAL_COMPUTE=direct`, `SILICA_METAL_TBDR=1`, `SILICA_METAL_TEXTURE_BARRIERS=1`, `SILICA_LINK_MESH_OVER=0`
(every mesh/pixel pair linked, outputs the pixel shader never reads left out), measured together: two alternating pairs
without GPU_TIMES (runs 1607-1628), GPU 43.0 / 43.0 -> 42.2 / 41.7 ms, fps 21.2 / 22.0 -> 22.7 / 22.7, no GPU errors,
picture checked by the user. `DIRECT_INDIRECT_COMPUTE=2` on top was 11 ms slower (runs 1710/1717).

Findings behind the next steps: `SILICA_METAL_GPU_TIMES=2` per-program times include waiting (3811b073: 30 µs alone in
the harness, 870 µs a dispatch in the log); `LOOSE_MATH` on the next seven top programs gave 0-5.5 % offline, so shader
ALU work is not the M5's limit here; the `GPU_TIMES=4` timeline (run 1635) shows submissions where most encoders are
indirect dispatches that run no groups (446 of 578), with gaps of ~1.8 ms around them.
