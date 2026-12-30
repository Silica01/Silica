# Silica on macOS

This is the reference for running Silica on Apple Silicon Macs: how the pieces fit, setup, controls, the patches applied to Wine, what D3DMetal, Metal and Rosetta 2 do differently from a Windows PC and how Silica works around it, and the switches that change that behaviour.

Related pages:

- [tuning.md](tuning.md): the launchers, the F10 settings menu, ray-traced lighting, memory settings by Mac size.
- [SLOW-RUNS.md](SLOW-RUNS.md): runs that slow down partway (the wire limit and App Nap).
- [REPRODUCE.md](REPRODUCE.md): the exact setup behind the published frame rates.
- [metal/](metal/): the design and measurements of the native Metal backend.

## How Silica runs on a Mac

- Silica is built for Windows (`x86_64-pc-windows-gnullvm`) and runs under CrossOver's Wine, built from CodeWeavers' published source. Rosetta 2 runs the x86-64 code of both Silica and the title, including AVX2.
- Direct3D 12 reaches the GPU one of two ways:
  - **Apple's D3DMetal** (from the Game Porting Toolkit), which turns desktop Direct3D 12 into Metal. This is the default of `tools/macos/play-main-mac.sh`.
  - **The native Metal backend** (`SILICA_GPU=metal`): a bridge inside the Wine process that hands title memory to Metal without copies and encodes the title's work itself. `tools/macos/repro-native.sh` and `tools/macos/play-logged.sh` start it. Its design is in [metal/](metal/).
- DXMT cannot be used, because it covers Direct3D 11 only.

The target is `x86_64-pc-windows-gnullvm`, not `x86_64-pc-windows-gnu`: on `windows-gnu` Rust keeps its thread-locals in OS TLS slots, and Silica's loader only saves and restores static TLS, so std aborts when a thread starts. Homebrew has no llvm-mingw, so `tools/macos/gnullvm-cc.sh` links with Homebrew clang and lld against Homebrew's mingw-w64 runtime.

The workspace also builds natively on macOS (aarch64), for development. The Windows-only parts are gated with `cfg(windows)` and small stubs stand in for them: the text entry dialog is cancelled, a relaunch request stops the process, and the `translate` command reports that it needs Windows. A native build runs the tests of the portable code (formats, shader recompiler, PE analysis and most of the HLE layer); it cannot run a title, because the loader maps a Windows PE image into the process and calls Windows APIs. A few tests read their own test binary as a PE file or use Windows paths, so they are ignored there.

## Setup

Run `./setup.sh` from the top of the repository (the requirements are in the [README](../README.md#requirements)). It checks the Mac, installs the Homebrew tools, builds checksum-verified x86_64 GMP, Nettle, GnuTLS, FreeType and SDL2, builds CrossOver Wine into `target/wine-cx` (`tools/macos/build-crossover-wine.sh`), adds D3DMetal from the Game Porting Toolkit `.dmg` in your Downloads folder, and builds Silica. The only manual step is downloading the toolkit from Apple. The first run takes about an hour and needs about 15 GB; later runs skip finished steps.

Wine built with a macOS 27 SDK used to crash on macOS 26 at its first start, in `server_pipe`: configure found `pipe2`, which only macOS 27 exports (of the 33 functions Wine's configure checks for, it is the only one that macOS 27 has and the macOS 26.5 SDK lacks). `build-crossover-wine.sh` tells configure that `pipe2` is missing, so Wine falls back to `pipe` and `fcntl`. A Wine that crashes this way has to be built again: remove `target/crossover/build` and `target/wine-cx`, then run `./setup.sh`.

### What `tools/macos/silica.sh` does

Every launcher ends in `tools/macos/silica.sh`, which takes `silica.exe`'s arguments (`config`, `gpu-check`, `run --execute <exe>`, ...). It:

- uses `target/wine-cx/bin/wine` unless `WINE` is set, and stops if D3DMetal is not installed in that Wine;
- builds a minimal DXC front end over the `libdxcompiler.dylib` that D3DMetal ships (`tools/macos/dxc-d3dmetal.sh`) and sets `SILICA_HELPER_DXC` to it, unless you set it yourself (see "The indirect argument clamp" below);
- signs Wine's loader ad hoc if it has no valid signature, because macOS services that check their caller, such as the Neural Engine behind MetalFX temporal upscaling, refuse an unsigned process; an unsigned loader leaves MetalFX on its spatial scaler;
- builds `silica.exe` (with the `diagnostics` feature when `SILICA_DIAGNOSTICS=1`);
- applies a switch set from `tools/macos/sets/<name>.txt` when `SILICA_SET=<name>` is given (a variable already set wins over the set);
- uses `target/wineprefix-play` unless `WINEPREFIX` is set, sets `WINEDLLOVERRIDES` so Wine loads D3DMetal's `d3d12`, `d3d12core` and `dxgi`, and sets `ROSETTA_ADVERTISE_AVX=1` so Rosetta reports AVX and AVX2 to the title.

`tools/macos/silica.sh gpu-check` needs no game files: it runs the renderer's own D3D12 device and feature checks, prints the result for each feature (`query failed` for a query that failed) and exits successfully when the device reports both mesh shaders and shader model 6.6.

### The launchers

- `tools/macos/play-main-mac.sh <exe> [silica arguments]` sets the launcher's defaults and runs `silica.sh run`. Each default has a comment in the script saying what it does and what it measured; any switch you set before running it wins. With `SILICA_GPU=metal` it also sets the native Metal defaults and reads `tools/macos/rays.sh` (ray-traced lighting) unless `RAYS=0`.
- `tools/macos/repro-native.sh <exe>` sets `SILICA_GPU=metal`, a 1280x720 output, the bridge built by `tools/macos/metal-bridge.sh` into `target/metal`, and the Series S profile (`SILICA_CONSOLE=series-x` for Series X), then calls `play-main-mac.sh`.
- `tools/macos/bench-native.sh` and `tools/macos/score-bench.sh` time a run; see [REPRODUCE.md](REPRODUCE.md).

[tuning.md](tuning.md) says which launcher to pick and what each setting trades.

### D3DMetal 4.0 beta 3 or newer

Use the D3DMetal of Game Porting Toolkit 4.0 beta 3 or newer, not the D3DMetal 3.0 bundled with CrossOver 26.2 and 26.3:

- With D3DMetal 3.0 the title can stop about seven seconds in at its own assert at `+0x1dac734`, in a subsystem checked during start-up; with 4.0 beta 3 the same executable and profile reached the world. 4.0 beta 3 is not the only factor, though: the same assert has also been seen with 4.0 beta 3 on both profiles, so something else in a setup decides it too.
- D3DMetal 3.0 names the adapter `VirtualApple @ 2.50GHz` and refuses an empty pipeline library blob. Silica asks for an empty library with a null pointer, so host pipelines are kept across runs on 3.0 too.
- D3DMetal 3.0 returns zeros when a 24-bit depth texture (`R24G8_TYPELESS` or `D24_UNORM_S8_UINT`) is filled by a copy or copied out, while a clear reads back correctly in a shader. 32-bit depth works. 4.0 beta 3 does not have this problem, and `a_depth_texture_written_through_unordered_views_reads_as_depth` passes there. The test stays as it is on 3.0 so the failure remains visible.

The older GPTK cask (Wine 7.7 with the D3DMetal of GPTK 1.1) gives a working D3D12 device and passes the shader tests, but its Wine is too old for the rest of Silica: the console memory tests (xmem and DirectStorage) and the display test fail on it, and it lacks `WSAConnectByNameA`. A stock Wine 11 passes those, but D3DMetal crashes in `libsystem_pthread` on it, because D3DMetal needs Apple's or CrossOver's patched Wine. CrossOver's Wine built from source, with D3DMetal copied in, is the combination that works.

### Tests under Wine

```sh
WINEDLLOVERRIDES="d3d12,d3d12core,dxgi=b" tools/macos/test-wine.sh --workspace --no-fail-fast
```

`test-wine.sh` builds for `x86_64-pc-windows-gnullvm` and runs the tests under this checkout's Wine (`target/wine-cx`) unless `WINE` names another. The override makes Wine load D3DMetal's `d3d12`, `d3d12core` and `dxgi`, which the GPU tests need. The xtask policy test starts git from inside Wine, so run `cargo xtask policy` natively instead. Wine lacks three network exports (`WSAConnectByList`, `GetAddrInfoExA` and `WinHttpGetProxySettingsEx`), and Silica fails those calls cleanly. Build-script regression checks for controller support (no controller or Wine build needed): `zsh tools/macos/tests/controller-build.sh`.

## Controls

Pads come from XInput (host slots 0 to 3). While no pad is connected, the keyboard and the mouse drive one stand-in pad; with a pad connected they play on beside it, as part of the first one. Both only while the title's window has focus (`crates/silica-hle/src/modules/gameinput.rs`). The F10 settings menu has a Controls page that changes the mouse, trackpad and keyboard options in play ([tuning.md](tuning.md)).

### PC layout (`SILICA_KEYMAP=pc`, set by the launcher)

Click the window to capture the mouse; F8 or Option+Esc gives the cursor back. On a Force Touch trackpad the click's pressure sets throttle and brake (`SILICA_TRACKPAD_PRESSURE`), and W / S are throttle and brake while driving (`SILICA_KEYBOARD_DRIVING`).

Every key can be changed in the F10 menu, page Keys ([tuning.md](tuning.md)). At first:

| Key | On foot | Driving | Flying |
|---|---|---|---|
| W / A / S / D | Walk | Throttle, steer, brake | Throttle, roll, brake |
| Left Shift / Left Ctrl | Sprint / crouch | Lean forward / back | Nose down / up |
| Left Option | Walk slowly | | |
| Space | Jump | Handbrake | |
| T | A pad's X | | |
| C / B / X | Crouch / dive / other shoulder | X: a pad's X | X: a pad's X |
| Q / E | Cover / interact | E: interact | Turn the nose |
| G | Quick throw | | Landing gear |
| N / H | | Horn / headlights | |
| F, R, Tab, V, Z | Vehicle, reload, weapon wheel, map, look behind | the same | the same |
| Left / right button | Fire / aim | Throttle and brake by pressure, or fire and aim with trackpad pressure off | Right / left trigger |
| Side button 4 | Focus | the same | the same |
| Mouse wheel | Draw the weapon or put it away | the same | the same |
| I J K L | Camera | the same | the same |
| Right Option, held | The mouse is the right stick | the same | the same |
| U / O, held | Left / right trigger part way; 7 8 and 9 0 change it | the same | the same |
| F5 | | The keys on foot, and back | the same |
| Arrow keys, Esc or P, Enter, Backspace | D-pad, pause, A, B | the same | the same |

The mouse turns the camera through the title's own look input; sprint, jump, crouch and reload on foot and the extra keys set its own actions, whatever control scheme is picked in the title (`crates/silica-hle/src/play_hooks.rs`, build 1.0.2.1); everything else goes through the stand-in pad (`gameinput_mapper.rs`).

### Legacy layout (`SILICA_KEYMAP=legacy`, or no `SILICA_KEYMAP`)

Scripted key presses (`SILICA_KEYS`) always use this table.

| Key | Pad input |
|---|---|
| W / S | Left stick up / down |
| A / D | Left stick left / right |
| I / K | Right stick up / down |
| J / L | Right stick left / right |
| Z | Left trigger |
| C | Right trigger |
| Enter | A |
| Backspace | B |
| X | X |
| Y | Y |
| Arrow keys | D-pad up, down, left, right |
| Q | Left shoulder |
| E | Right shoulder |
| F | Left stick click |
| H | Right stick click |
| Esc | Menu |
| Tab | View |

### Game controllers

Without Wine (macOS 27) Silica reads every pad macOS knows as a gamepad through Apple's GameController: Xbox, DualShock 4 and others, up to four, wired or over Bluetooth. A DualSense is read by the Metal bridge as before. Nothing has to be installed. While the keyboard was used first, the title says once that the controller was disconnected when a pad takes over: press a button on the pad. The log has a line `silica: pad 0 connected: <name>` for each. The rest of this section is about Wine.

Run `./setup.sh` again to add controller support to an older install, then reconnect the controller and restart the title. Setup builds checksum-verified x86_64 SDL2 2.32.10 (controller, joystick and haptic support, without audio, video or rendering) and rebuilds Wine's HID bus. No game files or saves need to change.

Wine's HID bus delegates gamepads to SDL; building it with `--without-sdl` can leave even an Xbox pad invisible to XInput. SDL supplies the controller mappings and macOS GameController support. A controller must first be recognized by macOS. The keyboard stand-in above remains available when no pad is connected.

Tested: a wired Xbox 360 adapter (045e:028e) on an M1 Max (buttons, D-pad diagonals, sticks, triggers, rumble and menu input) and a wireless Xbox controller. The launcher sets `SILICA_PAD_RUMBLE=0`; `SILICA_PAD_RUMBLE=1` turns rumble on. An Xbox One S or Elite 2 controller that connects over Bluetooth LE but gives the title no input may need the optional `SILICA_WINE_XBOX_BLE=1` build (see the switch reference).

PlayStation pads (Sony, vendor 054C) need one registry value in the title's Wine prefix as well. For a DualShock 4 or DualSense, Wine's HID bus prefers the raw HID device over SDL's (`is_dualshock4_gamepad` and `is_dualsense_gamepad` in `dlls/winebus.sys`), and the raw device is not a gamepad to XInput, so the pad stays invisible even with SDL. Tell the bus to leave the pad to SDL, with the title not running:

```sh
WINEPREFIX=<the title's prefix> target/wine-cx/bin/wine reg add \
  "HKLM\System\CurrentControlSet\Services\winebus" /v DisableHidraw /t REG_DWORD /d 1 /f
```

`tools/macos/silica.sh` uses `target/wineprefix-play` unless `WINEPREFIX` is set. `DisableHidraw` turns the raw HID bus off for every device. The narrower choice, not tested, is the DWORD value `Hidraw` = 0 in the key `HKLM\System\CurrentControlSet\Services\winebus\Devices\054C/09CC` (one pad model; `Devices\054C` covers every Sony device). Undo with `wine reg delete "HKLM\System\CurrentControlSet\Services\winebus" /v DisableHidraw /f`.

With `DisableHidraw` = 1 and SDL2 2.32.10 in Wine's HID bus, a DualShock 4 (054C:09CC) shows `creating non-hidraw device 054c:09cc` in a `WINEDEBUG=+hid` trace, is connected in XInput slot 0 on the USB cable, and moves the player character and the camera in play over Bluetooth. A DualSense (054C:0CE6) works the same way on an M4 Max. Rumble on PlayStation pads is not tested.

The build stamp includes SDL2, so setup upgrades existing installs once. Wine's configure must find SDL2 or the build stops. The shared library is installed with `install` rather than overwritten in place, so Rosetta does not keep an old cached code signature.

## CrossOver's Wine is patched

`tools/macos/build-crossover-wine.sh` applies the patches in `tools/macos/patches` to CrossOver's source.

### `wineserver-view-tree.patch`: memory views in a tree

Wine's server keeps a process's memory views in a list and walks the list on every map and unmap request (WineHQ bug 60868). The patch also keeps them in a red-black tree by base address, so those requests take O(log n). The protocol is unchanged. On an M5 Pro with 20,000 live views, a remap pair took 105 to 124 µs on CrossOver's server and 30 to 32 µs on the patched one (six rounds each), and the whole Wine test suite passed with the patched server.

### `ntdll-skip-host-mappings.patch`: thread stacks past host mappings

To find room for a new thread's stack, Wine's `try_map_free_area` tries an address and, if something is mapped there already, moves on by one 64 KiB granule. Memory that the host maps outside Wine, such as Metal's, looks free to Wine, so the search stepped through gigabytes of it one granule at a time with `virtual_mutex` held, and every page fault, `VirtualQuery`, `VirtualProtect` and `GetWriteWatch` of the other threads waited for that lock. On an M3 Max with the Series S profile each thread the title made took about 2.5 s, and the intro ran at 0.1 fps with frames of 7.6 s; stack dumps showed one thread in `NtCreateThreadEx` → `virtual_alloc_thread_stack` → `map_view` → `try_map_free_area` → `mach_vm_map` and the others waiting for `virtual_mutex`.

With the patch, a failed address asks `mach_vm_region` for the mapping in the way and moves past it. Every address it skips overlaps that mapping, so no free area is missed. The same intro runs at 20 to 30 fps, and the longest wait for the lock fell from 2.5 to 7 s to 27 ms. World frames with the Series X profile are unchanged: the title does not make threads there at that rate.

`SILICA_WINE_ADDR=1` (off by default, not measured on a Mac) avoids those scans on an unpatched Wine as well: under Wine `xmem::low_guards` leaves 2.75 GiB of bottom-up slack below 4 GiB (keeping the top ~1 GiB below 4 GiB reserved for 32-bit `XMemVirtualAlloc` requests; `SILICA_LOW_GUARDS=0` disables the low-address guards), and DirectStorage's whole-section and fallback `xmem` views ask for addresses at or above 2 TiB through `MapViewOfFile3`.

### `coreaudio-follow-default-output.patch`: sound follows the default output

CrossOver's `winecoreaudio.drv` opens each playback stream on the output device that was the default when the stream started (`kAudioUnitSubType_HALOutput` pinned to that `AudioDeviceID`). Plugging in or taking out EarPods, connecting AirPods, or picking another output in Control Center then leaves the title playing to the old device, or to none, until it is restarted. With the patch a playback stream opened on the default device uses `kAudioUnitSubType_DefaultOutput`, which CoreAudio moves to the new default device and resamples on its own; the stream's latency, stream and volume queries ask the unit which device it is on now. A stream opened on a device that is not the default stays on that device. `SILICA_AUDIO_FOLLOW_DEFAULT=0` gives the pinned behaviour back.

The title's sound reaches macOS's screen recorder (`screencapture -v -A` and ScreenCaptureKit, in a whole-display capture and in a capture of the title's app alone) when **Include System Audio** is ticked in the Options menu of Cmd+Shift+5. ScreenCaptureKit lists the title as an app named `wine` with no bundle identifier, so a recorder that offers apps to pick by bundle identifier (OBS's per-application audio, for one) may not offer it: record the whole display's audio there instead.

### Rebuilding after a patch changes

`./setup.sh` compares a stamp of the patches with `target/wine-cx/.silica-patches`. A Wine built before a patch was added or changed, or before SDL2 support, gets only its server, `ntdll.so` (ntdll's Unix library), `winebus.so` (the HID bus) and `winecoreaudio.so` (the CoreAudio driver) rebuilt and installed, which takes a few minutes, because `make install` would put Wine's own DLLs back over D3DMetal's, and D3DMetal replaces none of those four. A patch that changes anything outside `server/`, `dlls/ntdll/unix/` and `dlls/winecoreaudio.drv/coreaudio.c` needs a new Wine: remove `target/wine-cx` and run `./setup.sh` again.

`tools/macos/patches-optional` holds patches applied only on request (`SILICA_WINE_XBOX_BLE=1`, below).

## D3DMetal: differences and workarounds

### Run-time HLSL under Wine

Under Wine, `D3DCompile` is Wine's HLSL compiler (vkd3d-shader). In CrossOver 26.3's Wine it differs from Microsoft's compilers in four ways that matter here:

- It ignores `[RootSignature]` (warning W5302) and writes no root signature into the bytecode, so `CreateRootSignature` on that bytecode fails with `E_FAIL`. Run-time compute shaders are built with `compute::pipeline` in `silica-gpu`, which serializes the root signature itself.
- `RWByteAddressBuffer` has no `Load`, and `RWStructuredBuffer` stores are not implemented. The depth converter in `twin.rs` reads its scratch buffer through a structured view and writes it through a raw one.
- Shader model 5.1 resource arrays are not implemented, bounded or unbounded (`E_NOTIMPL`), and `NonUniformResourceIndex` is not defined. So `lists_share_a_table_and_copies_keep_their_views` and the memory test skip under Wine. Embedding FXC's bytes instead is ruled out by the repository's policy check, which refuses long runs of embedded hex outside `shaders/replace/` ([asset-policy.md](asset-policy.md)).
- It still compiles plain `cs_5_1` shaders, and D3DMetal runs their bytecode.

### The indirect argument clamp

The argument clamp (`silica-gpu/src/indirect.rs`) has a 64-thread form that neither CrossOver's `d3dcompiler` (E5005 on `RWByteAddressBuffer.Load`) nor any `dxcompiler.dll` under Wine can build. Without a DXC, Silica falls back to a one-thread form (`WORDS_SOURCE`) that reads its buffers through structured views and charges every record in a single thread, with the same results. `tools/macos/silica.sh` builds the 64-thread form at build time with the DXC that D3DMetal ships, which signs its output.

With a DXC of your own, set `SILICA_HELPER_DXC` to a native DXC executable, or use the Wine wrapper with an x64 Microsoft DXC distribution. The compiled shader stays in Cargo's build output:

```sh
export DXC_WINE="$WINE"
export DXC_EXE="/absolute/path/to/dxc.exe"
export SILICA_HELPER_DXC="$PWD/tools/macos/dxc-wine.sh"
cargo build --locked --target x86_64-pc-windows-gnullvm -p silica
tools/macos/test-wine.sh -p silica-gpu --lib hardware_uses_precompiled_clamp -- --ignored
```

Keep the compiler and its companion DLLs together. DXC signs its output (the digest in the container header and the digest in the `HASH` part, which D3DMetal uses to find compiled shaders) only when `dxil.dll` sits next to `dxc.exe`. Without it both digests are zero, and zero digests make unrelated shaders run each other's code (next section). The runtime therefore checks the compiled clamp when it loads it, sets both digests from the program if they are zero, and logs when it had to. The ignored test runs the precompiled clamp and the runtime-compiled one on the same records and compares every word they write. On success the runtime logs `argument clamp: using precompiled 64-thread shader`. Without a configured compiler, or if the device rejects the compiled shader, the runtime compilation paths remain.

### D3DMetal's shader cache needs unique shader hashes

D3DMetal keeps a compiled-shader cache for each executable, in `$(getconf DARWIN_USER_CACHE_DIR)d3dm/<exe name>/shaders.cache`. It finds shaders by the DXIL container's shader hash (the `HASH` part), apparently together with the shader's length: two shaders collide only when their lengths match. With the same hash in every container, two different shaders of the same length share a cache entry and the one compiled second runs the first one's code, on every later run too, since the cache is on disk. In the tests this showed as `v_min_f32` and `v_min3_f32` returning +0 where the console gives -0 (each minimum shader is the same length as the maximum built just before it), and `v_cmp_class_f16_matches_rdna2` failing whenever the max/min test ran before it.

`container::shader_hash` writes the MD5 of the program into the `HASH` part. Cache entries written under an all-zero hash are never looked up again, so old caches need no cleaning.

### Formats

- D3DMetal has no Metal format for `R10G10B10_XR_BIAS_A2_UNORM`. It refuses any castable format list that names it, and creating a texture in that format stops the process in Metal's validation.
- It also refuses any list that names the packed formats `R8G8_B8G8_UNORM` and `G8R8_G8B8_UNORM` (68 and 69). Without castable formats, each format of one memory needs its own host texture, and a run on a 16 GB Mac grew to 6.9 GB of host textures and ran out of GPU memory.
- `castable` leaves all three out, so textures of one memory share one host texture. D3DMetal 4.0 beta 3 takes all 96 lists `castable` makes, checked by creating each format's texture with its list.
- D3DMetal rounds float depth down when it stores 24-bit depth (a clear to 0.5 stores 8388607, not 8388608), where Windows GPUs round to nearest. Apple GPUs have no 24-bit depth format, so D3DMetal keeps it as 32-bit float. The depth test clears to 0.75, where both roundings agree.

### R32G32B32 typed buffer views

D3DMetal 4.0 beta 3 reports support for `R32G32B32_FLOAT`, `_UINT` and `_SINT` typed buffer SRVs, but reads them as `R32G32`: later elements shift and z is zero. Under Wine, Silica backs these views with a cached 16-byte-element copy of the source shadow (`widened.rs`). The copy keeps the title's 12-byte stride and supplies a format-correct w (`1.0f` bits for FLOAT, integer `1` for UINT and SINT). It refreshes with the source shadow, and views of the same range and w share one copy.

This is a separate host copy, so a buffer or UAV barrier also records a GPU widening copy for the live cached views that overlap UAV writes before it. The copy reads the shadow the UAV wrote, so raw aliases also reach an off-element SRV's exact copy; heap-indexed writes use the ranges their views can reach. A view made after the barrier is brought current before its first read. Widened buffers have explicit host states and return to common when the list closes. Only overlapping views are copied, and the title must still issue the normal UAV barrier between a write and a read.

For UAVs, D3DMetal 3.0 (CrossOver 26.3, M1, macOS 27.0.1) answers `CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT)` for the three formats with `Support1=0x3`, typed UAV support included, but `CreateUnorderedAccessView` then logs `VK_ERROR_FORMAT_NOT_SUPPORTED` and aborts in Metal's `MTLPixelFormatInvalid` alignment assertion before it returns. `CreateUnorderedAccessView` returns `void`, so no result check after the call can prevent this. Under Wine, `buffer_uav` refuses typed three-channel 32-bit UAVs before creation: its caller installs the null `R32_UINT` buffer UAV, keeps no host resource and leaves the write mark clear. Raw and structured views are unchanged. On native hosts the code checks typed-UAV format support and device health before and after creation, and a removed device is rejected without a kept descriptor or mark. The guard also applies on D3DMetal 4.0, where it has not been measured; do not narrow it without measuring.

### Other differences found by the tests

The tests skip only the affected checks under Wine, so the rest of each test still runs.

- **64-bit image atomics.** D3DMetal reports `AtomicInt64OnTypedResourceSupported` and `AtomicInt64OnDescriptorHeapResourceSupported`, but its 64-bit atomics leave every texel at zero (`image_atomics_of_64_bits`). The title's alpha prepasses use them. Under Wine the translator emulates them; see "64-bit atomics through locks" below.
- **Sample bias in compute programs.** D3DMetal ignores the bias of a sample in a compute shader: a bias of 1 reads level 1 where the console reads level 2. Under Wine the translator runs those samples as gradient samples with the quad gradients scaled by `2^bias` (`Options::bias_as_gradients`; `SILICA_BIAS_AS_GRADIENTS=0` or `1` overrides). Pixel shaders keep the plain biased sample. On the native Metal backend, `SILICA_METAL_NATIVE_SAMPLES=1` leaves biased compute samples to Apple's converter instead, since the gradient rewrite's fine derivatives are wrong where compute threads are not quads and across a cube's faces.
- **Depth bounds.** D3DMetal reports `DepthBoundsTestSupported` and does not apply the test (Metal has none). Under Wine `Host::depth_bounds_supported` is false, so pipelines are made without bounds and one warning says so.
- **Marked write shaders.** Wine's HLSL compiler cannot build the shader of the `marked_subpage_uav_*` and `marked_unaligned_root_uav_*` tests (an interlocked write into a byte address buffer), so they skip under Wine.
- **Root signature blobs.** D3DMetal accepts a truncated root signature blob and crashes on garbage, where Windows returns `E_INVALIDARG`, so `malformed_blobs_are_rejected_by_the_host` skips under Wine.
- **Pipeline library blobs.** D3DMetal accepts any pipeline library bytes, so the cache file carries a mark and a checksum that Silica checks itself.
- **Uploads into title memory.** VirtualQuery cannot see D3DMetal's mappings under Wine, so an upload queued as a copy into title memory was skipped. It is queued as a fill of the list's upload memory instead.
- **Hard links.** `a_kept_blob_past_the_link_limit_is_copied` needs NTFS's limit of 1024 links to a file. APFS has no such limit, so the test skips where the 1025th link succeeds.
- **Gather positions.** D3DMetal's gather rounds the position as the console does, but from u × size taken in f32, where the console takes the exact product. It starts a texel over on all 12 lanes of `gathers_at_a_level_match_the_hardware` where the two products fall on either side of a texel's threshold. Silica's gathers at a level follow the console, but its level-0 gathers are the host's own, so the test accepts either result.
- **Size queries on writable images.** D3DMetal answers the undefined level DXC writes for a size query on a writable image with a size of 0. In the shadow min/max program `07f451a14b13fecb` that gives one flat value and 16x16-tile edges on sun shadows; `SILICA_UAV_SIZE_LEVEL0` (set by the launcher for that program) asks for level 0 instead.
- **`WriteBufferImmediate`** writes nothing, and GPU timestamps read 0.

### 64-bit atomics through locks

On the native Metal backend `SILICA_ATOMIC_LOCKS=rest` (set by the launcher on M3 and later) keeps the locks only for what Metal cannot do: a 64-bit maximum or minimum whose old value nothing reads, all the title's hair uses, is Metal's own texture atomic. The texture must be made with `MTLTextureUsageShaderAtomic` and as RG32Uint: without the flag every one of 300 test pictures was wrong on an M5, with it all were right, in 0.05 ms where locks took 0.39 ms. `SILICA_ATOMIC_LOCKS=1` puts every lock back. What follows is about the locks.

Under Wine the translator emulates 64-bit image atomics (`Options::atomic_locks`, the module notes' "Atomic locks"; `SILICA_ATOMIC_LOCKS=0` or `1` overrides, `rest` is below): the lanes of a wave take turns in a loop over lane indices, and in its turn a lane takes a 32-bit lock word, reads the texel, writes the result and frees the lock.

Two simpler forms fail under D3DMetal: lanes of one wave spinning on each other's locks never finish, and `WaveIsFirstLane` and `WaveReadLaneFirst` inside a divergent loop return other lanes' values.

The spin is bounded, so a lock nobody frees can never hang the GPU: 2^22 tries in compute and mesh shaders, which macOS never ends for running long, and 65536 in pixel shaders, whose draws macOS ends after about 50 ms. A lane past the bound goes on without the lock and can lose its update (65536 tries in compute under heavy contention lost adds in 2 of 100 runs of 2,048 groups adding into one texel). A shader the GPU ends while one of its lanes holds a lock never frees it, so after a submission the GPU ended Silica frees every lock. D3DMetal can also end one command buffer (macOS ends a compute command buffer of about 500 ms when WindowServer needs the GPU) while the submission still reaches its end; then nothing frees the locks unless `SILICA_FREE_LOCKS=1`, which frees them after every submission in which lanes gave up (off by default; a 5-second `free locks` line counts give-ups and lock words found taken). Each lane that gives up adds one to a count after the lock words, and Silica logs `lanes gave up waiting for a 64-bit atomic's lock` with the total, so a run shows whether the bound is ever reached.

Taking turns alone cost about 6 s of a 7.4 s world frame on an M2 Pro, almost all of it in the alpha prepasses' 64-bit `umax`. **Rounds**, on by default wherever the locks are (`SILICA_ATOMIC_LOCK_ROUNDS=0` goes back to the turns alone), make every lane of a wave first try its lock once in each of four rounds, all at once, so lanes whose locks differ do not wait for each other; only lanes still not done take turns, and a wave whose lanes all finished skips the turns. No lane waits on a lock inside a round, so lanes of one wave still never wait for each other's locks. A wave's 64-bit `umax` on distinct texels takes 29 µs in turns and 6 µs in rounds on an M5 Pro (`atomic_lock_rounds_timing`, ignored, run under Wine). In the title the rounds took a world frame from 7.9 to 2.5 s on an M2 Max, from 5.29 to 0.71 s on an M4 Pro and from 2.9 to 0.88 s on a 16 GB M4, and the GPU resets and queue recoveries seen with turns stopped. In pixel programs the rounds leave helper lanes out: their atomics are discarded, so they could never take a lock, and in their turn they would spin to the bound.

`SILICA_ATOMIC_UMAX=1` (opt-in, only with the rounds) uses what the prepasses' one operation is: a glc-clear `umax` needs no old value and the maximum is associative, so the wave first folds each texel's lanes to their maximum key, in registers, and one representative per group runs the rounds and the turns. A wave whose lanes meet on one texel locks once instead of 32 times. A glc-set `umax` reads its old value, so it keeps the general form. The result is exact: the representative applies the group's maximum key, which equals every member's contribution in any order. The cost was never lanes waiting on locks but the serialized sections themselves, which the reduction cuts at every shape, ties included.

### Host view heaps are filled with other threads' submissions held off

Under Wine on D3DMetal, a list that one thread submits while another thread fills a new host view heap can lose its views: its shaders' writes are dropped and its reads give zeros, whatever heap the list binds. Each host view heap has 2,359,296 slots, and `HostHeap::fill_null` makes every one null with 36 copies of 65,536 null views, which takes 30 to 50 ms on an M5 Pro.

A texture that a dispatch wrote in that time read back as zeros, through the copy engine too, and in fresh lists, with fresh pipelines or with the views made again. It took writes again by itself 31 to 49 ms later, once the fills had ended. Skipping the fill, or holding submissions off while a heap is made and filled, stopped it; holding them off only while its upload buffers were made did not. A standalone D3D12 program (16 threads writing and reading textures while 3 or 4 others made and filled heaps of the same size) did not reproduce it, so something else Silica does is needed as well.

So `Host::quiet` holds the submission lock while a view heap is made and filled (`HostHeap::new`, and the first `Heap::host` of a title view heap, which also writes the views queued before it). The fill waits for the submission running then, and the next submission waits for the fill, once per view heap. Elsewhere than Wine nothing is held. In 100 runs of the `silica-gpu` library tests, the four texture tests this hit failed 62 times before and not once after.

Buffers are still open: `root_views_reach_their_copy_and_read_zeros_past_it` and the two `heap_views_` tests fail in a few runs in a hundred, with or without the change. In a failed `root_views` run the source's host copy held the title's values while the output stayed zero, when run again at once, 100 ms later and with its view written again.

### Metal ends long draws, and can stop the queue

On macOS 27 with D3DMetal 4.0 beta 3, a draw whose every pixel runs long is ended about 50 ms in. D3DMetal logs `Caused GPU Hang Error (00000003:kIOGPUCommandBufferCallbackErrorHang)`, and the draw writes no pixels. The fence still completes, and `GetDeviceRemovedReason` still returns `S_OK`. The time is per pixel, not per draw: a 512x256 draw of 700 ms and a 4096x256 draw of 2 s ran whole, while a 512x256 draw of 1 s was ended. A compute dispatch was never ended, even one of 29 s.

After its second end, a queue ignores everything submitted to it, presents included (7 of 7 runs; a first end never did it). D3DMetal logs `Ignored (for causing prior/excessive GPU errors) (00000004:kIOGPUCommandBufferCallbackErrorSubmissionsIgnored)`. Its fence still completes, so a run carries on with nothing drawn and the window frozen. A new queue on the same device runs work again, and so does a new swap chain for the same window on the new queue.

So every submission ends with a small list that copies the submission's number into read-back memory (`Mark` in `silica-gpu/src/host.rs`; a copy, since `WriteBufferImmediate` writes nothing). When a submission did not run as far as its mark, it was ended, and what it drew is missing. Silica logs that, then submits the mark alone. If that does not run either, a new queue replaces the old one, and the next present makes its swap chain on it. If the new queue does not run work either, the run ends with a host GPU failure. `work_goes_on_after_macos_stops_the_queue` (ignored, run under Wine on a Mac) shows the whole sequence.

The same recovery covers GPU page faults (`gpuEvent-wine` reports with `MMU interrupt`, signature 675, as opposed to lockups with signature 579): in one run the queue was replaced 8 times in 1 min 44 s, each new queue ran work, and the picture kept updating. The warning names both causes.

### Deferred UAV-to-SRV transitions

On D3DMetal 4.0 beta 3, a test writing and then reading a 3D texture returned some zero texels when both command lists and the consumer's transition prelude were submitted in one native call. `SILICA_GPU_SPLIT_UAV_SRV_PRELUDE=1` starts a separate native queue call at a deferred UAV-to-SRV prelude when earlier work is already in the batch. The calls use the same queue and share one final fence wait. Each native call still has a completion mark, so an incomplete earlier call reaches the queue recovery above. `SILICA_GPU_TIMING=1` already submits each list separately and takes precedence.

### Indirect dispatches wider than 65,535 groups

The title's tile passes are indirect dispatches of one group per 8x4 tile of the picture: 67,440 and 47,760 groups for its two tile classes in one frame at 2560x1440. The console runs dispatches that wide. Cutting every dispatch to D3D12's limit of 65,535 groups in x left the last tiles of such a pass, the lowest of the picture, unrun. On D3DMetal 4.0 beta 3 an indirect dispatch sent as it is runs every one of its groups at 65,536, 67,440, 131,072 and 2^20 groups wide, so under Wine the argument clamp lets dispatches up to 2^20 groups wide in x run whole (`indirect::widest`; `SILICA_INDIRECT_WIDE=0` or `1` overrides); 2^20 groups in all still bound a dispatch, and other hosts keep 65,535. `a_wide_tile_pass_runs_every_group_the_host_runs` fails if a later D3DMetal stops running them.

### Mesh pipelines over 32 KiB hang the queue

A submission that holds the title's indirect mesh draws can never complete ("still waiting for the host GPU" without end), right after a title card on the way into the world, when it holds mesh pipelines whose outputs exceed Metal's 32 KiB.

Two counts of a mesh shader's outputs disagree. `MeshOutputs::bytes` counts four bytes per declared component. The layout Metal allocates puts clip and cull distances first, then the position, then each other output aligned to its own size, the same for primitives, times the declared maxima. For build 1.0.2.1 the packed count puts every world mesh shader at or under 32,768 bytes, while the aligned layout puts about 20 of them at 34,816 to 38,400, and those are the pipelines in the submission that hangs.

Under Wine, linking mesh and pixel outputs is on by default, and a mesh pipeline that is still over 32 KiB after it, by either count, is refused: its draws are dropped and the queue keeps running (20 to 25 pipelines per run). `SILICA_LINK_MESH_OUTPUTS=0` turns linking off and `SILICA_MESH_OVER_LIMIT=1` makes over-limit pipelines anyway.

### Presented planes

On Series S the title presents two planes: plane 0 is a 1920x1080 overlay and plane 1 the 3840x2160 picture. The window shows the plane whose first resource has the most pixels, and `SILICA_PRESENT_PLANE=<n>` picks another one. With `SILICA_PRESENT_COMPOSITE=1` the other plane is also blended over the shown one by a compute pass (`silica-gpu/src/composite.rs`), scaled to it and using its alpha as straight alpha. Both are off by default; the launcher sets `SILICA_PRESENT_PLANE=0` and `SILICA_PRESENT_COMPOSITE=1` for the Series S profile, so the world's plane is shown with the subtitles drawn over it.

`SILICA_PRESENT_MAX=1280x720` caps the host presentation pass and DXGI swap chain at 720p. Smaller pictures keep their size. The cap preserves the aspect ratio and applies after the title's rendering and upscaling.

### Host textures on Macs with 8 or 16 GB

Host textures fed from title memory are given up when the title has not used them for two minutes, or, past 90 % of the card's memory budget, least recently used first (`silica_gpu::resource::evict_unused`). On a Mac that budget does little, as measured with D3DMetal 4.0 beta 3 on an M5 Pro with 48 GB:

- `QueryVideoMemoryInfo` gives a budget of about four fifths of the Mac's memory (40,201 MB of 51,540 MB), the same for local and non-local memory, and `D3D12_FEATURE_ARCHITECTURE` says the adapter is not UMA. Its use follows Silica's textures, heaps and buffers exactly.
- The title's own memory shares that memory but is not in the budget. On an 8 GB Mac the textures alone filled memory into swap long before 90 % of the budget.
- Memory freed through D3DMetal stays with the process. Released heaps and released committed buffers leave the process's physical footprint (`footprint -p`) where it was, 20 seconds later too, and `ID3D12Device::Evict` does not lower it. New resources reuse that memory first. So the process holds the most GPU memory it ever used, and giving textures up helps only before that peak.

`SILICA_GPU_BUDGET_MB=<MB>` sets the budget host textures are kept under, in place of the device's. `SILICA_RAM_LOW` and `SILICA_RAM_FREE` give textures up by the computer's free memory instead (switch reference). A diagnostics build logs `host textures given up: N (M MB); made again after being given up: ...`, so a run shows whether the pass gives textures up and whether it gives up ones still in use. `SILICA_SET=16gb` sets the switches used on 16 GB Macs. None of this section applies to the native Metal backend, which has no host textures: there the set turns on `SILICA_METAL_GOVERNOR=1` (native Metal memory, below).

### Title buffers on D3DMetal's pages

Under Rosetta with D3DMetal, memory the title commits read-write with `XMemVirtualAlloc`, in whole 64 KiB pages, can be pointed at the pages of a D3DMetal buffer with `mach_vm_remap` (`SILICA_ALIAS_BUFFERS=1`, set by the launcher). The GPU then reads and writes the title's own memory, so those buffers need no host copy, no copy-back after a submission that wrote them, and no refresh before one. A probe at start-up falls back to the copies if the remap does not work. It needs `SILICA_COPY_ORDER=split` (refused otherwise, with a line that says why; also set by the launcher): title copies are made on the CPU before the GPU runs the submission, and in aliased memory only the split's cuts keep them behind the commands recorded before them. GPU writes into aliased memory mark the other trackers without opening their write guards, memory the title frees or decommits and commits again is pointed back at its buffer, and the frame line counts what took the zero-copy path against the copy path.

Such a buffer is one host buffer of the region's length, which can exceed 512 MiB. Root views are raw views from a copy's first byte, and D3DMetal returns zeros for raw loads past a view's end, so under Wine raw views hold up to 2 GiB instead of D3D12's 2^27 elements (512 MiB). `SILICA_RAW_VIEWS_512MIB=1` keeps the D3D12 size.

### CPU-visible tiles in reserved buffers

With D3DMetal 4.0 beta 3, a reserved buffer stays at one GPU address as its four 64 KiB tiles are mapped and remapped ([Direct3D 12 tile mapping](https://learn.microsoft.com/en-us/windows/win32/api/d3d12/nf-d3d12-id3d12commandqueue-updatetilemappings)). The probe reads all four CPU-written tiles on the GPU, checks that a GPU write reaches the remapped tile's CPU memory, and verifies that a tile mapped to NULL reads as zeros. The host reports tiled resources tier 2. Its file-mapping heap API (`OpenExistingHeapFromAddress*`) returns `E_NOTIMPL` at 64 KiB, 4 MiB and 256 MiB, and null tile mappings are ignored. A separate 6.10 GiB heap and reserved buffer also work: readback matched four sampled tiles, including the last two in the heap, and a GPU write reached the final tile's CPU mapping.

```sh
tools/macos/test-wine.sh -p silica-gpu --lib inplace_probe_6_remap_cpu_visible_tiles -- --ignored --test-threads=1
```

The diagnostics switch `SILICA_PHYSICAL_TILES=1` lets XMem use CPU-visible D3D12 heaps for physical page allocations on Rosetta. Wine supplies its usual placeholder views, and the mapped view and DirectStorage share the heap's bytes. The XMem test checks page aliases, remapping, unmapping and DirectStorage writes, and the GPU probe checks both directions of a copy through an aliased Windows view, including after that view is unmapped. It wires about 7.5 GB, too much for a 24 GB Mac ([metal/ARCHITECTURE.md](metal/ARCHITECTURE.md)).

## Rosetta 2

### Stores into protected pages

Silica protects title memory (guarded blocks in `silica-gpu/src/watch.rs`, and `MEM_WRITE_WATCH` memory, which Wine emulates with page protection) to see which title GPU memory changed. Without that, host copies of title memory take it whole every time, 55 to 129 GB per world frame. Rosetta cannot resume every store that faults on such a page: it stops with `rosetta error: unexpectedly need to EmulateForward on a synchronous exception` and the process hangs. It seems to have written the first lanes before the fault and cannot finish the instruction afterwards.

Measured with a native x86-64 test that stores against a no-access page (the whole store inside it or starting before it, from code translated ahead of time and at run time):

- Plain stores of every width (`mov`, `movups`, `vmovups`, `vmovdqu`, `vmovntdq`, `movnti`, `vmovq`, `vpextrq`, `vextractf128`), adjacent pairs of them, `rep stosb`, `rep movsq` and locked atomics resume when they fault, with one exception: a plain 32-byte `vmovups`, `vmovdqu` or `vmovaps` that begins in a writable page and faults in the next one stops Rosetta (seen on macOS 26 and 27). The same store wholly inside one page resumes.
- Every AVX masked store (`vpmaskmovd`, `vpmaskmovq`, `vmaskmovps` and `vmaskmovpd`, at 128 and 256 bits) stops Rosetta when it starts before the page, and resumes when it is wholly inside it or its lanes in the page are masked off.
- `vcvtps2ph` to memory stops Rosetta even wholly inside the page.

So under Rosetta, which `silica_gpu::fault_tracking` detects as Wine on Darwin, fault tracking is off unless `SILICA_FAULT_TRACKING=1` (set by the launcher), and the stores Rosetta cannot resume are patched at load time. `SILICA_FAULT_TRACKING=0` turns tracking off anywhere. `silica` prints `fault tracking on` or `off` at start-up, with the variable that turns it on when it is off under Rosetta.

**Masked stores.** Build 1.0.2.1 holds 1130 masked stores (789 `vpmaskmovd`, 160 `vpmaskmovq`, 180 `vmaskmovps` and 1 `vmaskmovpd`), which `silica` reports at start-up. `SILICA_PATCH_MASKED=all` (or a comma list of hex RVAs) rewrites each one at load time as a jump to a small trampoline that does the same stores one lane at a time with plain `mov`s (`silica-loader/src/masked.rs`). The scan and the patch also cover `vcvtps2ph`, `vextractf128` and `vextracti128` stores, which are redone into the stack and then copied out with plain `mov`s. Whenever tracking runs under Rosetta and `SILICA_PATCH_MASKED` is unset, `all` is the default; `none` turns the patch off. The scan reads bytes, so a rare false match could be patched with `all`; naming RVAs avoids that. With the masked stores patched, copies during loading fell from 158.7 MB to 0.7 MB per frame and frames from 125.7 ms to 38.3 ms, and runs on an M2 Pro and an M5 Pro lasted 6 to 35 minutes copying 100 to 200 MB per frame with no Rosetta stop.

A listed RVA that the scan did not find is decoded as an unaligned 256-bit store (`vmovups`, `vmovupd` or `vmovdqu`) and redone the same way. `all` and RVAs can be given together, as in `SILICA_PATCH_MASKED=all,1e09b31,1e09b37`. A listed RVA that is neither kind is left alone with a warning, and so is a store shorter than the 5-byte jump.

**Plain 256-bit stores.** Build 1.0.2.1 has 119,296 plain 256-bit stores. `cargo xtask wide-stores <image> > wide-sites.txt` lists all of them from the mapped title image in the cache (`<cache_dir>/images/silica-image-<hash>.dll`) with `llvm-objdump`, in about two minutes, as offsets and lengths only. With `SILICA_PATCH_WIDE=<list>`, `silica-loader/src/wide.rs` turns each into a jump to a trampoline that writes the low half with the same store at 128 bits and the high half with `vextractf128 [m+16], ymm, 1`. A store of four bytes has no room for the jump: its site takes in the instructions next to it that can be moved (copied, RIP-relative ones with their displacement redone, conditional jumps re-encoded), never across a branch target. For 1.0.2.1 that is 117,413 sites, with 35 four-byte stores left that have nothing movable beside them. Every site's bytes are checked before it is patched; one that does not match is left alone and counted.

### The `clwb` write-back loops

The title has eight loops that write cache lines back with `clwb`, which faults under Rosetta and costs an exception each time. Under Rosetta (the same check that decides fault tracking), `silica` turns the `clwb` of each loop into a NOP when it loads the image. It patches only when it finds exactly eight loops, and logs the number it found otherwise. `SILICA_NOP_CLWB=0` leaves the loops alone and `SILICA_NOP_CLWB=1` patches them where Rosetta is not detected. `clzero` and the SSE4a `insertq` also cost an exception each time under Rosetta. For known builds, `SILICA_NATIVE_CLEAR_LOOPS=1` translates the title's `clzero` loops to ordinary stores and `SILICA_NATIVE_SSE4A=1` translates its `insertq` sites to SSE2 at load time (both set by `repro-native.sh`); `SILICA_REWRITE_TRAPS=1` (set by the launcher on native Metal) rewrites any other AMD-only instruction where it first traps.

### Stacks during a freeze

When every thread stops logging, `SILICA_STACKS` can print nothing, not even its first line: printing takes the stderr lock and allocates, and the thread snapshot goes through Wine, so a thread stuck while it holds one of those locks stops the dump too. With `SILICA_STACKS_FILE=<path>` as well (in a build with `SILICA_DIAGNOSTICS=1`), the dumps go to that file instead. The module table is written at start-up, and each dump writes a marker line before each step and raw addresses for each frame, with no allocation and no stderr lock. Where the file stops shows which step blocked.

## Lighting stand-ins

On the native Metal backend the launcher runs the title's own ray-traced lighting on the Mac GPU's ray-tracing hardware (`tools/macos/rays.sh`; [tuning.md](tuning.md)), and the stand-ins below are off. With `RAYS=0`, or on the D3DMetal path, where nothing builds the title's acceleration structures, rays that would light the scene never hit, and these passes stand in for the light they would have brought. The launcher sets `SILICA_AMBIENT=estimate` with `SILICA_AMBIENT_FLOOR=0.1`, `SILICA_AMBIENT_REFLECT_FLOOR=0.15` and `SILICA_AMBIENT_SKY=0.36,0.01,0.4`, `SILICA_ALPHA_LIGHT=0` and `SILICA_RAY_SKIP=activate,shadow` (switch reference).

All of them find the title's programs by the names in their shader containers and its images by fixed places in their tables, so they only fit this title's shader build. They change no shader translation and no cached pipeline: turning them on or off leaves both caches warm.

### The constant ambient light: `SILICA_AMBIENT=1`

The title lights what the sun does not reach with probes it fills by tracing rays. Right after the program that resolves those probes (`CS_ScreenProbes_TemporalResolve_*`), a compute pass of Silica's own (`silica-gpu/src/ambient.rs`) replaces that program's output with an ambient light: the same everywhere in a frame, darker in creases and under objects (worked out from the depth image). By default its level and colour follow the sky dome the title draws for its reflections. After the title's last reflection pass (`CS_UpdateHistory`), a second pass of the same shader holds reflections to half of that light.

Silica logs one line at start when the switch is on, one line for each program it found by name, and one line the first time each part runs (`ambient light: the first image it writes`, `ambient light follows the sky dome`, `reflections held to the ambient light`). `no ambient light: ...` says why a pass did not run.

| Variable | Effect |
| --- | --- |
| `SILICA_AMBIENT=1` | Turns the stand-in on. Unset, empty, `0` and `off` leave the title's own output. |
| `SILICA_AMBIENT_SKY=off` or `gain,least,power` | `off` keeps a constant level. Otherwise the level is `gain * mean^power + least` of the sky dome's mean (0.36, 0.05, 0.4). |
| `SILICA_AMBIENT_LEVEL=<level>` | The constant level (0.6), used while the light does not follow the sky. |
| `SILICA_AMBIENT_TINT=r,g,b` | The constant light's colour (1, 0.98, 0.94). |
| `SILICA_AMBIENT_SHADE=s,r,n,t` | The shading: strength (1; 0 for none), radius in metres (0.6), near plane (0.1), tangent of half the vertical field of view (0.45). |
| `SILICA_AMBIENT_REFLECT=<part>` | The most a reflection may hold, as a part of the light (0.5). 0 leaves reflections alone. |
| `SILICA_AMBIENT_FILE=<file>` | Diagnostics builds: the file is read twice a second, to tune a running title. `gain least [power] [s r n t]` follows the sky; `level r g b [s r n t [part [least]]]` sets a constant light. |

The pass is compiled at run time, so under Wine its shader keeps to what Wine's compiler takes ("Run-time HLSL under Wine" above): its root signature is built in code, and the image sizes are constants, because Wine's compiler has no `GetDimensions` on unordered views (`RWTexture2D`).

### The estimate: `SILICA_AMBIENT=estimate`

`SILICA_AMBIENT=estimate` (or `estimate:<share>`) turns on another stand-in in the same place (`silica-gpu/src/ambient_estimate.rs`). The constant one gives the whole picture one light; the estimate works the light out from the frame, so it follows the hour, the room and its lamps by itself:

- The title keeps the light its visible surfaces send out, for its own screen traces (`CS_CacheScreenSpaceRadiance`, an R11G11B10 image of half the picture's size). Right after that program, in the same host list, Silica averages the image in 64x36 cells of a buffer of its own, and moves a slow mean of all cells toward this frame's.
- Right after the program that resolves the screen probes, in the next frame, Silica places the cells in space by the depth image the resolve reads. At 160x90 points of the picture it sums the cells' light, each cell weighted by the share of the point's surroundings it covers, as a mean and a direction per colour. Every texel of the resolve's light image then gets what lies between the four points around it (those at its own depth first), turned by its normal, a fifth of it the slow mean, darker in creases.
- After the title's last reflection pass, reflections are held to a part of that light, as with the constant stand-in.

It assumes that what is not on screen sends out what is on screen. It has no occlusion but the creases'. Where little light is on screen it has nothing to spread: a room lit only by its own bounce (the windows off screen, no lamp, no patch of sun) settles at black, because each frame's light is the walls' colour times the last frame's, and a night street stays black. So no texel gets less than a floor: a share of the constant stand-in's light, worked out once a frame from the same sky dome.

| Variable | Effect |
| --- | --- |
| `SILICA_AMBIENT=estimate` or `estimate:<share>` | Turns the estimate on, with that share of it (1). A share that is not a number above 0 counts as 1. |
| `SILICA_AMBIENT_SETTLE=<ms>[,<jump>[,<fresh s>]]` | How the slow mean settles: by a time constant in milliseconds, a change by more than `jump` times at once (unset: `250,3`). `0`: 0.04 of the way a frame, which is about 8 s at 3 frames a second. |
| `SILICA_AMBIENT_FLOOR=<share>` | The least any texel gets, as a share of the constant stand-in's light (0.3; the launcher sets 0.1). With the sky followed that is `share * gain * mean^power + least`: the sky's part cut to the share, the least level (the night's) whole; `SILICA_AMBIENT_SKY`, `_LEVEL` and `_TINT` say what that light is. 0: no floor. 1: never darker than the constant stand-in. |
| `SILICA_AMBIENT_LEFT=<multiple>` | How much of what the title's resolve left counts: up to that many times the estimate's luminance, and the larger of the two is written. Unset or 0: the estimate replaces it. With it, `fresh` seconds after a jump the leftover counts for no more than the estimate. |
| `SILICA_AMBIENT_AIR=<multiple>` | Bounds what the air scatters by that multiple of the light around, right after `CS_AccumulateLocalLightInscatteringVolume`. Unset or 0: the title's own. Without rays the air of a room is lit by the sky's light. |
| `SILICA_AMBIENT_SHADE=s,r,n,t` | The shading in creases, as above. |
| `SILICA_AMBIENT_MIX=<mean part>,<turn>,<least>,<most>` | How a texel's light is put together: the part of it that is the slow mean of the whole picture (0.2), how strongly its normal turns it toward where the light comes from (1.2), and the least and most it may be as multiples of the mean around it (0.2 and 2.5). The sky's cells lie far away along the view, so a surface that faces the camera has the sky behind it: a larger mean part or a smaller turn gives it more of the sky. |
| `SILICA_AMBIENT_REFLECT=<part>` | The most a reflection may hold, as a part of the light around the point seen there (0.5). 0 leaves reflections alone. |
| `SILICA_AMBIENT_PROBE=<n>` | Leaves the estimate's passes out in turn, each step for `n` frame lines, to measure what each costs on the GPU (below). |

`SILICA_AMBIENT_SKY`, `_LEVEL`, `_TINT` and `_FILE` belong to the constant stand-in; with the estimate they only say what the floor is a share of. `SILICA_AMBIENT_LEFT` is no floor: it bounds what the title's resolve left by a multiple of the estimate, so where the estimate is next to nothing it keeps next to nothing.

Silica logs one line at start (`SILICA_AMBIENT=estimate: ...`), one line for each program it found by name, and one line the first time each part runs (`ambient estimate: the first light it keeps`, `the first image it writes`, `reflections held to the light around`, `the first volume of air it bounds`). With every frame line it logs what the estimate is:

```
ambient estimate (SILICA_AMBIENT=estimate): the light around (slow mean) is 0.2000 0.1000 0.0500, luminance 0.1177; the picture's 160x90 points hold a luminance of 0.3000 on average (least 0.0100, most 2.0000); the floor (SILICA_AMBIENT_FLOOR=0.3) is 0.2500, and 60% of the points are under it; texels are written about 0.3100 (the share 1 of the estimate, or the floor; the constant stand-in writes its level); 1.0 keepings, 2.0 raisings, 1.0 holds of reflections and 0.0 bounds of the air/frame
```

The number after `texels are written about` is what to compare with the constant stand-in's level. The share of the points under the floor says how much of the picture is the floor's flat light: nearly all of it in a room with nothing lit on screen, little where the estimate has light to work with. `nothing kept yet` means the title has not run `CS_CacheScreenSpaceRadiance`: until it does, the title's own light stays.

Under Wine the passes' shader keeps to what Wine's compiler takes. Besides what the constant stand-in's shader avoids, it does not store through `RWStructuredBuffer` (each buffer is read through a structured view and written through a raw one, as the depth converter does), and it has one `main` per pass, chosen by a `#define`. It reads the R11G11B10 image through a shader resource view of its own, because Metal has no R11G11B10 texture that one view reads and writes. The air's pass does read and write the R11G11B10 volume through one unordered view, as the title's own program just before it does.

Per frame it adds two small dispatches after `CS_CacheScreenSpaceRadiance` (2,304 and 1 threads), three after each resolve (2,304 threads, 14,400 threads that each walk the 2,304 cells, and one thread per texel of the light image), and one per texel of the reflection image. The constant stand-in adds one per resolve and one for the reflections.

To find what the estimate costs on the GPU in a scene, `SILICA_AMBIENT_PROBE=<n>` leaves its passes out in turn, each step for `n` frame lines: nothing, the gather, the creases' shade, the reflections' hold, the keeping, the raising, every pass. The estimate's line ends with the step the frame line above it was measured with (`probe (SILICA_AMBIENT_PROBE) step 1 of 7: these frames were recorded without the gather ...`), so one run gives the frame line's GPU time with and without each part. The picture changes with the steps. Each pass is also named among its list's pipelines (`[ambient estimate: gather]` and so on), so a `slow host submission` or `slow host list` line says when a slow list holds one. In a diagnostics build with `SILICA_GPU_TIMING=1` and `SILICA_D3D12_DRED=1`, a slow list also logs `slow list commands by kind`, since GPU timestamps read 0 under D3DMetal.

## Switch reference

Each switch is read from the environment when the title starts. "Default" is the built-in behaviour; `tools/macos/play-main-mac.sh` sets many of these differently, and each of its lines has a comment saying why. The launcher's value is noted where it differs. Switches covered in the sections above (`SILICA_PATCH_MASKED`, `SILICA_FAULT_TRACKING`, `SILICA_ALIAS_BUFFERS`, the ambient switches and others) are not repeated here unless they need more than was said there. [tuning.md](tuning.md) covers the picture, input and memory settings most people change.

### Memory, storage and loading

| Switch | What it does |
| --- | --- |
| `SILICA_SET=<name>` | `tools/macos/silica.sh` sets the switches listed in `tools/macos/sets/<name>.txt` (one `NAME=value` a line) before it starts the title, and prints the values that apply. A variable already set in the environment wins over the set. `16gb` holds the switches 16 GB Macs need for the world (fault tracking, the hang watchdog off, earlier texture eviction, shader containers on disk). |
| `SILICA_NO_HANG_WATCHDOG=1` | Turns off the title's hang watchdog. Once a second it crashes the title on purpose when a thread's heartbeat is too old or the main thread has not finished a frame for 30 checks, and a world load from slow storage outlasts that. Only in build 1.0.2.1, and only where the original bytes match. |
| `SILICA_DSTORAGE_WORKERS=<n>` | Reads with `n` workers (1 to 256) instead of one per core, for storage with a long wait per read such as a network share. |
| `SILICA_READ_STATS=1` | Logs the requests and bytes read from each file, every 30 seconds, for the 30 most read. It shows which files a slow share serves most, so you can copy those to fast local storage. |
| `SILICA_EVICT_HEAP_UAV=1` | D3DMetal host only (nothing reads it with `SILICA_GPU=metal`). Lets textures viewed for unordered access in shader-visible heaps be given up until a shader writes through a heap, then made again. About 1.5 GB on an 8 GB Mac. |
| `SILICA_SPILL_SHADERS=1` | Keeps shader containers on disk until they are translated. The title passes tens of thousands of containers and draws with a few hundred, and holding them all took about 700 MB of an 8 GB Mac. |
| `SILICA_RAM_LOW=<share>`, `SILICA_RAM_FREE=<share>` | D3DMetal host only (nothing reads them with `SILICA_GPU=metal`; there `SILICA_METAL_GOVERNOR=1` gives unused textures up). Set when host textures are given up for the computer's free memory, each as a share of its memory from 0 to 0.5: below `SILICA_RAM_LOW` free (0.10 by default), until `SILICA_RAM_FREE` is (0.15, or 0.05 above a `SILICA_RAM_LOW` set alone). On a 24 GB Mac macOS was already compressing about 800 MB a second with 14 % free, and 0.20 and 0.26 brought the wired peak from 13.9 to 12.9 GB and a world frame from 516 to about 490 ms, with more textures given up and made again. |
| `SILICA_RELEASE_COPIES=1`, `=host[:<low GB>[:<free GB>]]` | Off unless set. Gives up host copies of title memory that no view or list asked for in 60 frames. `1`: with the host textures, while Wine counts less than `SILICA_RAM_LOW` free. Wine counts free plus inactive pages, which does not fall as macOS compresses and swaps (about 7 GB "free" on a 48 GB Mac with 0.1 GB really free and 7.4 GB in the compressor). `host`: while macOS counts less than `low` GB available (15 by default) until `free` (`low` + 2) is, by `kern.memorystatus_level` (what `memory_pressure` prints as the free percentage); textures keep Wine's count. Either writes a line every 5 s: the copies and MB given up, copies made again, what the copies that may go hold, and the memory by both counts with the compressor and swap. `host:0` gives nothing up and only writes the line. |
| `SILICA_GPU_BUDGET_MB=<MB>` | Sets the budget host textures are kept under, in place of the device's (see "Host textures on Macs with 8 or 16 GB"). |
| `SILICA_STREAM_BUDGET=<MB>` | Lowers the title's own budget for streamed textures and geometry to that many MB, with its ten category budgets in the same ratio, so the title drops texture detail itself to fit (`silica-loader/src/stream_budget.rs`). The title's own is 3977 MB as a Series S and 6236 MB as a Series X; a number at or above it changes nothing, and one too low makes textures load and drop in turn. Only in build 1.0.2.1, where the original bytes match. On native Metal, 2000 measured about 3 fps slower with no memory saved, because Metal textures are allocated whole whatever the title has streamed in. |
| `SILICA_WC_HEAP_DEMAND=1` | Off. The title's write-combined heap (1,277 MiB as a Series S) is only reserved, and committed in steps of 32 MiB as the title's allocator hands ranges out (a detour of its alloc entry, build 1.0.2.1 only). Saves about 93 MiB: the title allocates all over the heap and writes a quarter of it. |
| `SILICA_STREAM_WATCH=<seconds>` | Diagnostics for a load that never ends. The title loads by waiting, in a `Sleep` loop, until none of its streaming engine's 49 modules has a request pending (`+0x1e10090`). When one request never finishes, the title stops there with nothing in the log: no host call pending and DirectStorage idle. A thread then logs, every that many seconds, the modules that still have requests and the totals, read only, and only in build 1.0.2.1, whose getter it checks first. A `ReadFile` the host fails is logged too (the first few and then at each power of two), with the protection of the destination's pages, since the title retries some reads for good. |

### Native Metal: memory and residency

| Switch | What it does |
| --- | --- |
| `SILICA_METAL_BUDGET_GB=<n>` | Above this the device gives empty Metal heaps back at once. The launcher sets 45 % of the Mac's memory on Macs with 32 GB or less, with `SILICA_METAL_MEMLOG=1` (memory logged every 5 s). |
| `SILICA_METAL_GOVERNOR=1` | Off unless set; the `16gb` set turns it on. The device's allocated size is looked at once a frame against a target of fifteen sixteenths of the working set macOS recommends (11.10 of 11.84 GiB on a 16 GB Mac). Past it, textures no heap slot shows go after 30 frames, empty heaps are given back at once, and the settings menu refuses a change that resets the frame with less than 1.5 GiB of room (`SILICA_METAL_RESET_ROOM_MB`). `SILICA_METAL_GOVERNOR_GB=<n>` names a lower budget. One line a minute (`metal memory governor:`) says the use and how much of it is outside the residency set: title memory wrapped and not used by GPU work yet, which is counted and which no pass can free (3.1 of 11.2 GiB on a 16 GB M5 Air, so the use stays past the target there). |
| `SILICA_METAL_TEX_MIP_DROP=<0..3>` | Leaves out the finest levels of large textures. The launcher sets 0 on Macs with 32 GB or less: with the two finest levels left out, characters' skin showed coloured noise where the title copies skin parts into textures missing those levels. |
| `SILICA_METAL_TEX_VIEW_LEVELS=1` | **Experimental, off.** A sampled 2D texture is made from the first level its views show, not whole. The title shows a streamed texture whose finest levels are not loaded from the first level that is, and made whole such a texture took 64 times what could be seen of it. With every level kept: texture heaps 1.6 to 1.7 GiB and a device peak of 12.8 GiB against 2.4 GiB and 13.8 GiB with `MIP_DROP=2`, at the same frame rate. The picture is right standing still and a little garbled in motion. |
| `SILICA_METAL_LAZY_RESIDENCY=1` | Launcher: on. A title commit of 64 MiB or more is wrapped as steps of 32 MiB that are resident only once something uses them (a lookup of an address in a step, or a page of it named in the page tables). A step nothing uses is not wired, so pages the title never wrote do not exist: 36 to 37 of 93 steps resident and 1.6 GiB less wired (14.1 to 14.3 against 15.9 GiB) in a scripted scene. A step is resident before anything can reach it. `0` turns it off. |
| `SILICA_METAL_LAZY_STEP_MB=<1..32>` | The size of those steps, a power of two, cut at its multiples; 32 unless set, 4 from the start script. A step is wired whole from its first use on, with the pages the title never wrote: while driving on a 16 GB Mac 44 steps of 32 MiB (1.4 GiB) stood wired. Smaller ones wire less and make more buffers: with 4 MiB 0.6 to 0.9 GiB less was wired in a drive (27 Dec). The line `metal lazy residency` says how many steps there are and how much of them is resident. |
| `SILICA_PIN_TABLES=1` | Start script: on. The tables with a word per descriptor slot and the shapes of the title's views (about 50 MiB) are locked in memory (`VirtualLock`, `mlock` in Wine). Every descriptor write touches them, and when memory ran short macOS packed and unpacked them again and again: 173 MiB read back in 4 s by the two functions that use them most, 7.5 MiB with it, while all of it together fell to 39 %. `0` leaves them to macOS. |
| `SILICA_WATCH_QUIET=<0, 1 or 2>` | Start script: `1`. A write announced to the write watch (DirectStorage announces each piece it streams) takes the locks of its 4 MiB stripes only where a block is guarded or another thread holds a stripe. `2` turns it on and off every three log windows and says in `watch quiet` which it was, for a comparison within one drive: 2.6 ms less waiting for locks a frame, all threads together (27 Dec). `0`: always locked. |
| `SILICA_METAL_RT_POSITIONS_PIECE_MB=<MiB>` | The pool of the ray tracing's triangle positions (`SILICA_METAL_RT_POSITIONS_MB`) in pieces of this size and one four times as large, all made at the start with no memory behind them: a piece is resident while copies are in it, and 10 s after the last has gone its pages go back to macOS. 0, as unless set: one block, wired whole. The line `positions' pool` says how many pieces are resident. |
| `SILICA_METAL_ALIAS_LAZY=1` | The physical pages of the title's alias pool as sections of 1 MiB, each resident only once a view of it is handed to GPU work or named in the page tables; 0, as unless set: one buffer of the whole pool, wired whole. Not for playing: a range over two sections gets a second GPU address, and what the GPU writes under one address is not seen under the other (27 Dec: wrong index lists in the ray tracing, and the GPU hung in the first scene of a new story). The line `alias pool lazy` counts all sections made so (the pager's too) and those in use. |
| `SILICA_METAL_PHYSICAL_LAZY_MB=<MiB>` | As `SILICA_METAL_ALIAS_LAZY`, for every other piece of physical memory of that size and more the title asks for at once; 0, as unless set: one buffer each, wired whole. The line `alias pool lazy` ends with the sections in use of each. |
| `SILICA_METAL_TEX_HEAP_MB=<MiB>` | The size of the heaps the textures that are no render targets lie in, 4 to 64, 16 unless set; a larger texture gets a heap of its own size. A heap goes back to macOS when its last texture is gone, so smaller ones hold less empty room, and there are more of them. The line `by kind` says their number, size and what is used (`tex heaps`). |
| `SILICA_METAL_RESIDENCY_DETACH=1` | Launcher: on. The residency set is not attached to the command queue and is asked to be resident after each of its commits instead. Attached, every submission requires the whole set, and macOS's GPU driver, which adds that to what is wired, tries to free memory at every submission once the set passes half its limit (8.9 GiB on a 24 GB Mac); when it can, it unwires 8 to 12 GiB and wires them again, 100 to 240 ms. Detached, runs had none of those stalls and 18 to 21 frames over 100 ms in place of 140; 0.4 to 1.7 GiB more stays wired. `0` turns it off. |
| `SILICA_METAL_RESIDENCY_KEEP=<1 or ms>` | Asks for the residency set to be resident again after each commit, and every so many ms. Launcher: 250, which `SILICA_PAGER_ARENA` needs (without it macOS dropped 3 GiB of the residency set for seconds, with a black picture meanwhile). |
| `SILICA_METAL_COMMIT_LOG=1` | Diagnostics, with `SILICA_METAL_HITCH_MS`: a line for every commit of the residency set, every submission (its kernel and GPU times) and every bridge call of 5 ms or more, in one clock. It is how the 100 to 240 ms stalls above were traced to macOS's GPU driver freeing 8 to 12 GiB of wired memory in a submission's prepare step and wiring it again (above about 9 GiB wired; `sysctl iogpu.disable_wired_collector=1` does not stop it). |
| `SILICA_METAL_LARGE_MB=<MiB>` | Diagnostics: a line for each Metal buffer, heap and texture of that size and more with who made it (`large block`), for each such piece of physical memory the title asks for with who asked (`large physical pages asked for`), and twice in a run what those hold: mapped, used by the GPU, ever written, changed since the first look (`metal large section`). |
| `SILICA_METAL_ZERO_SCAN=1` | Diagnostics: once, late in a run, how much of the title memory wired for the GPU was never written (pages that are all zero), with a map by 32 MiB of each large range (2.2 of 7.6 GiB in a scripted scene). With `SILICA_METAL_HITCH_MS` the frame summary also gets what is wrapped now, by kind. |

The launcher's other native Metal memory defaults (`SILICA_MIPS_ON_CARD`, `SILICA_METAL_ALIAS_SHARE`, `SILICA_PAGER_ARENA`, `SILICA_METAL_TARGET_EVICT`, `SILICA_METAL_SHADOW_SLABS` and others) are described line by line in `tools/macos/play-main-mac.sh`; residency on 16 GB Macs is measured in [metal/RESIDENCY_16GB.md](metal/RESIDENCY_16GB.md).

### Native Metal: frame time and diagnostics

| Switch | What it does |
| --- | --- |
| `SILICA_SUBRENDER_WORKERS=<6 to 8>` | Gives the title that many recording threads for its render phases instead of its five (build 1.0.2.1 only; it turns the title's async compute off). Launcher: 8 on native Metal. On a 24 GB M5 Pro, in two interleaved pairs: 25.9 against 24.3 fps mean in the world, 60 and 75 % of the 5 s windows at 25 fps or more against 31 %. |
| `SILICA_METAL_PRESENT_LATER=1` | The submit thread does not wait for the display's next drawables: it sends the copies of the title's picture and goes on with the next frame's work; the present thread asks for the drawables, draws and shows them. Needs `SILICA_MTL4_PRESENT_QUEUE=1`. The title still waits until they are there, so it gets no further ahead. `swap` changes it every three seconds and logs both sides (`spare trial:`). The start script turns it on without Wine |
| `SILICA_LIST_PRIORITY=1` | The title's recording threads (of the usual priority) go before its job workers, which the title places higher. `swap` changes it every three seconds and logs both sides (`spare trial:`). The start script turns it on without Wine |
| `SILICA_FRAME_WAITS=1` | Diagnostics: counts the title's `Sleep` and wait calls by the place in the title that made them (calls, milliseconds a second, the longest, the threads), in a line every 5 s. Where a call asked for a time limit the line adds the milliseconds asked for and the longest a call ran past its limit (a late wake). It shows which of the title's threads stands waiting for which: with five recording threads, the render thread waited 38 ms of a 58 ms frame for them. |
| `SILICA_METAL_HITCH_MS=<n>`, `SILICA_METAL_HITCH_STACKS=<n>` | Diagnostics for stutter: a line for every frame longer than `n` ms with what stood in it (waits for the change tracking's lock, the bridge's submit, the GPU's time, uploads, pipelines made), and with the second every thread's stack while a frame is overdue, at most that many times. With the first set, a title that stops for good also gets every thread's stack written after 5 s without a frame and again 5 s later. `tools/macos/play-logged.sh <tag>` plays with the first at 100 and keeps the log in `bench-logs/`. |
| `SILICA_METAL_HITCH_MEMORY=0` | Diagnostics, on with `SILICA_METAL_HITCH_MS`: for every frame past that limit, and every 5 s to compare with, a line on the whole Mac's memory (macOS's pressure level, free memory, swap, the game's own size, and how much had to be decompressed or swapped back in during it). `0` turns it off |
| `SILICA_METAL_GPU_TIMES=1`, `=2`, `=3`, `=4` | Diagnostics for where the GPU time goes: timestamps around every compute and render encoder, printed every 5 s (totals, the five longest encoders, render passes by size, and the compute encoders summed by their first pipeline; the log's "metal: compute pipeline made" lines give each pipeline's program hash). `=2` gives each program an encoder of its own, so the sums are by program. `=3` also describes the first passes on targets 3,000 texels wide or more and says what made a clear of a large target a pass of its own. `=4` prints four whole submissions encoder by encoder, with each one's start and length on the GPU's clock and the copies encoded untimed ahead of it. Indirect dispatches are counted with their own program. |
| `SILICA_METAL_STAND_MS=<ms>`, `SILICA_METAL_STAND_EACH=1`, `SILICA_METAL_STAND_LONG_MS=<ms>` | Diagnostics, Metal 4 path: what the GPU hangs in. A submission that is not back after that many ms, or that macOS ended, is written to the log from its last finished encoder on, with its programs by handle and size (`SILICA_METAL_GPU_TIMES=0` beside it has the log name the handles). `EACH` times every program alone, which names the one it is and costs a third of the frame rate; `LONG_MS` with both adds a line for a program that took that long |
| `SILICA_METAL_ONE_ADDRESS=0` | Turns off that a buffer of the title's that the GPU writes gets one GPU address (on by default). Without that a buffer over the edge between two steps of a large commit, or over physical pages that do not follow each other, has two: the GPU reads what was written under one of them old under the other until some 4 MiB of other work have gone through, and of two writes close to each other the first may end up in memory over the second (measured on an M5, Metal 3 and 4 alike) |
| `SILICA_METAL_TWO_ADDRESSES=1` | Diagnostics: title memory the GPU is given under two addresses, one of them to write to, counted by the kind of both uses, every 20 s; what a descriptor names counts there whether or not a program reads it. And by program, in the order the GPU runs them: who writes such bytes and who uses them next under another address, with the commands between |
| `SILICA_METAL_DUMP_COMPUTE=<folder>[:<hash>,...]` | Diagnostics: writes the translated container of each compute program a native Metal pipeline is made of (all, or those named by the 16 hex digits the log gives), with its root signature, as `<hash>.compute.dxil`, and what the host binds for it as `<hash>.compute.txt`. `DXC_LIB=<D3DMetal's libdxcompiler.dylib> target/dxc-d3dmetal -dumpbin <file>` disassembles one. |
| `SILICA_SUN_MASK=0` | Turns off that the frames Silica makes itself (`SILICA_METALFX_FG_OWN`) take the shadow of the player's car from the title's own mask of the sun's shadow (on with them by default). After each of the title's sun shadow programs (`CS_ShadowRenderTiled*`) the bridge copies the image they write, how much of the sun arrives at each pixel; without it the shadow is told by how dark the road is. Costs about 0.3 ms of the GPU a frame between at 1080p. `SILICA_METALFX_FG_OWN_SAVE=<folder>` writes the mask as `.mask` beside the picture, the depth and the motion of the same frame; `1` keeps it without own frames too |
| `SILICA_METAL_BARRIER_GROUPS=1` | Off. The title's barrier groups are read for the textures they name, so a clear waiting for its target's next pass is not run as a pass of its own at every barrier call. Halves the passes on the 3840x2160 back buffer of the menus and loading screens (0.3 ms a frame); nothing measurable in the world, where the back buffer is 1280x720. |

### Picture and resolution

| Switch | What it does |
| --- | --- |
| `SILICA_OUTPUT=<W>x<H>` | Sets the title's output size, one of its own modes: 1280x720, 1664x936, 1920x1080, 2560x1440 or 3840x2160. It patches the title's code at load, only where the bytes match build 1.0.2.1, and logs `resolution: ... Done` for each site. On a 16 GB M4 (Series X), 1280x720 brought the GPU time of a world frame from about 8.4 s to 0.86 s on the D3DMetal path. `repro-native.sh` sets 1280x720. |
| `SILICA_UI_SIZE=<W>x<H>` | One of the title's modes, written into the largest entry of its display mode list (3840x2160), which the interface is sized from. With `SILICA_OUTPUT=1920x1080` alone the button prompts and subtitles are laid out for 3840x2160 and drawn twice too large; `SILICA_UI_SIZE=1920x1080` with it is meant to lay them out for the output. Off; not yet confirmed in play. |
| `SILICA_RENDER_SCALE=<s>` | 0.5 to 2.0: the title's own upscaler's render scale (2/3 by default, Series X), its render targets' largest size made the same. Above 1.0 the title's own clamp to 1.0 is lifted too, so the render size can be larger than the output, up to 3840x2160. Logs one `resolution: render scale ...` line. Tested at 0.5 (4K output) and 1.0. |
| `SILICA_RENDER_SIZE=<W>x<H>` | The same as a scale, given as the render size for `SILICA_OUTPUT` (needed): the output's shape, 0.5 to 2.0 of it, at most 3840x2160. `SILICA_OUTPUT=1920x1080 SILICA_RENDER_SIZE=2560x1440` renders the 3D scene at 2560x1440 and outputs 1920x1080. Wins over `SILICA_RENDER_SCALE`. Not yet confirmed in play. |
| `SILICA_UPSCALER=<6\|7>` | Makes the title pick its own upscaler (6) or FidelityFX (7). Not tested on a Mac. On native Metal, `SILICA_FIDELITYFX_METALFX` replaces FidelityFX with MetalFX ([tuning.md](tuning.md)). |
| `SILICA_UAV_SIZE_LEVEL0=<hash>[,<hash>]` | Makes a size query on a writable image ask for level 0 in the listed programs (16-digit shader hashes, as the log prints them). Launcher: `07f451a14b13fecb`, the shadow min/max program, which otherwise writes one flat value and gives sun shadows 16x16-tile edges. `=1` does it in every program, which also gave speckles on skin, so the list is the one to use. |
| `SILICA_NO_DEPTH_WRITE=<hash>,...` | Graphics pipelines whose pixel shader hash is listed (16 hex digits, comma-separated) get no depth write; the depth test, its function and the stencil stay as the title set them. Each changed pipeline is logged once (`pipeline gets no depth write`, with its pixel and vertex shader and old write mask). Launcher: `edc1cad8ffb79bc9`, the letterbox bar fill, which writes the nearest depth into the bar rows that the depth of field then reads as the strongest blur. |
| `SILICA_EXPOSURE_REALTIME=1` | Launcher: on. The auto-exposure (`PS_CalculateExposure`, `00fae01469d3945d`) steps by the time between the last two presents (clamped to 1/60 to 1 s) instead of the title's timer step, which the title clamps to 1/15 s; at low frame rates that made the eye adapt 5 to 13 times too slowly, so the white after some cuts lasted 11 to 13 s. Only that program's translation changes (its own shader cache entry); the title's timers, rate limits and speed stay as they are. A number of seconds instead of `1` (`0.5`) uses that step every frame, for replays and tests. Logged at start (`SILICA_EXPOSURE_REALTIME=1: PS_CalculateExposure ...`). |
| `SILICA_ALPHA_LIGHT=0` or `<scale>` | Off by default; launcher: `0` (rays off only). The ray-traced alpha light volume (32x16x64 R11G11B10_FLOAT, which lights the fog, glass, hair and particles) is cleared (`0`) or multiplied by the scale (`0.25`) by a small compute pass right after each dispatch of `CS_SpatialFilterAlpha`, the program that writes it last in a frame. Without built acceleration structures every alpha ray misses and takes the sky probe, so indoors the fog carries open-sky light as a bright veil. The volume is found at the program's table place (1, 24). Alpha surfaces lose that ambient light (all of it with `0`). `1` and `off` change nothing. Logged at start and at the first pass (`SILICA_ALPHA_LIGHT: first pass ...`). |
| `SILICA_RAY_SKIP=activate,shadow` | Off by default; launcher: `activate,shadow` (`rays.sh` sets `0`). In frames where the title's acceleration-structure builder is held back (every frame unless `SILICA_BVH_BUILDER=1` lets it run), leaves out the dispatches of ray passes that read structures that were never built: the screen probes' ray activation (`CS_ScreenProbes_ActivateRays`; pink and orange noise indoors and glowing hair in tile blocks without it) and the local lights' shadow rays (`CS_RaytraceShadows_Mixed`, `CS_TraceShadowRays_*`; white radial rays and tile flashes). Their pipelines are still made. `resolve`, `activate` and `shadow` name single parts and combine with commas; `1` is `resolve,activate`; `0`, `off` or unset leave nothing out. Logged at start and with each frame line (dispatches left out per frame). |
| `SILICA_PRESENT_PLANE=<n>`, `SILICA_PRESENT_COMPOSITE=1`, `SILICA_PRESENT_MAX=<W>x<H>` | See "Presented planes". |

### Diagnostics of the picture

All of these are off by default and only log; they change nothing else.

| Switch | What it does |
| --- | --- |
| `SILICA_DEPTH_TOUCH_LOG=1` | Logs three console list calls that never reach the host, once per frame for each call and resource: `DiscardResource` (0x1b8) of a depth texture or of an object that is not Silica's, the unknown method 0x470 and the pixel shader depth order call, these two with their raw arguments. A resource is named by its description and host texture address, and also as `#N` while a frame is being recorded. At most 64 lines per call and frame. |
| `SILICA_MASK_COUNT=1` | Counts the newer lists' method 0x470, which the title uses as a per-draw sample mask (16 bits for each pixel of a 2x2 quad; all ones is full; 25/50/75 % masks in complementary pairs for its dithered level-of-detail fades) and which is ignored today. Each list's mask is tracked (full again when the list is created or reset), and each draw is counted under it. One line at each frame line (every 5 s), all per frame: 0x470 calls, each value with its calls and draws, the draws under non-full masks (and those before a list's first 0x470), and the 10 pipelines (pixel/vertex or mesh shader hash) with the most draws under non-full masks. While on, each 0x470, pipeline change and draw takes one lock. |
| `SILICA_RENDER_SIZE_LOG=1` | Counts every draw and mesh dispatch by viewport 0's size, the size of the target it draws into (depth target if bound, else the first render target), whether colour and depth are bound, and the upscaler program it runs (a container whose program name holds `Upscale`; each such name is logged once with its hash). Every 5 s one line for the frames presented since (4 frames settle): per frame the scene pass (the viewport with the most draws that has colour and depth bound and no upscaler) and how its size spread over the frames, each upscaler's viewport and target, and the 10 largest shares of all draws by size. Shows whether the title's dynamic resolution draws a smaller viewport into its 2560x1440 targets (Series X). Counts are kept per list and handed over on a new frame, reset or release. |

### Wine, D3DMetal and Rosetta

| Switch | What it does |
| --- | --- |
| `SILICA_PATCH_WIDE=<list>` | Splits the 256-bit stores listed by `cargo xtask wide-stores` into 128-bit halves, so fault tracking does not stop Rosetta on them (see "Stores into protected pages"). |
| `SILICA_MESH_OVER_LIMIT=1` | Makes mesh pipelines whose outputs are over Metal's 32 KiB anyway (refused under Wine by default, as they hang the queue). |
| `SILICA_STEP_OVER=pool` | Steps over the title's "no free element" traps: an `int3` followed by `xor r, r`, the shape of a full fixed-size pool's allocator, whose caller then gets the NULL it already checks for. Build 1.0.2.1 hits one at `+0x5149aec` (the instance lists' pool) about 20 minutes into the opening when frames take seconds. A list of hex offsets also works. |
| `SILICA_WINE_ADDR=1` | Keeps Silica's own large mappings away from the addresses Wine searches for thread stacks (see "`ntdll-skip-host-mappings.patch`"). |
| `SILICA_WINE_XBOX_BLE=1` | A build-time switch for `setup.sh` / `tools/macos/build-crossover-wine.sh`: adds `tools/macos/patches-optional/winebus-xbox-ble.patch`, which lists the Xbox One S and Elite 2 Bluetooth LE product IDs (`0x0b20`, `0x0b22`) as Xbox gamepads in winebus, for a controller that connects but gives the title no input. Rebuilds winebus; not tested against a Wine source tree. To drop it again, remove `target/crossover` and run setup without the switch. |

### Windows and sound

| Switch | What it does |
| --- | --- |
| `SILICA_WINDOW_SECONDARY=1` | Opens the title's window on the only non-primary display. |
| `SILICA_WINDOW_SECONDARY=x,y` | Opens the title's window on the display that holds the desktop point `x,y`, for layouts with more than one extra display (a Sidecar iPad beside two monitors, say). |
| `SILICA_AUDIO_FOLLOW_DEFAULT=0` | Pins each playback stream to the output device that was the default when it started, as CrossOver's Wine does, instead of following the Mac's default output when it changes (EarPods, AirPods, speakers). See "`coreaudio-follow-default-output.patch`". |
| `SILICA_SILENT_AUDIO=1` | Routes title playback to Silica's silent spatial-audio endpoint even when the host has an active output device, keeping the title's playback clock running during muted or automated runs. Hosts without an active render device use the silent endpoint automatically. |
