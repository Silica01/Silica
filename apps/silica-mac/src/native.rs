//! Window, input, pads, audio and display sleep without Wine (path B's
//! stage 4 of docs/without-wine.md): the Cocoa side (cocoa.rs, built by
//! build.rs) and the Metal bridge loaded directly (probe P5).
//!
//!   silica-mac window-test <the bridge's build folder> [--seconds N]
//!
//! opens a window the arm64 Metal host draws into (SILICA_METAL_HOST=2; an
//! ARM64 process draws itself),
//! puts synthetic key and mouse events through the app's queue and checks
//! they arrive, reads the pads, plays a short tone, keeps the display awake,
//! and draws what it reads: a bar at the mouse, a square per pad's stick,
//! the colour by the keys held.

use anyhow::{Result, bail};
use std::ffi::{CString, c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Input {
    pub keys: [u8; 256],
    pub mouse_x: f64,
    pub mouse_y: f64,
    pub buttons: u32,
    pub modifiers: u32,
    pub scroll_x: f64,
    pub scroll_y: f64,
    pub events: u64,
    pub focused: i32,
    pub closed: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Pad {
    pub name: [u8; 64],
    pub lx: f32,
    pub ly: f32,
    pub rx: f32,
    pub ry: f32,
    pub lt: f32,
    pub rt: f32,
    pub buttons: u32,
}

pub type Fill = extern "C" fn(ctx: *mut c_void, out: *mut f32, frames: u32, channels: u32);

unsafe extern "C" {
    fn vm_app_run(body: extern "C" fn(*mut c_void), ctx: *mut c_void, name: *const c_char, png: *const u8, size: usize) -> !;
    fn vm_window_open(w: i32, h: i32, title: *const c_char) -> *mut c_void;
    fn vm_input_read(out: *mut Input);
    fn vm_focused() -> i32;
    fn vm_key_down(keycode: i32) -> i32;
    fn vm_post_key(keycode: i32, down: i32);
    fn vm_post_mouse(x: f64, y: f64, kind: i32);
    fn vm_pads(out: *mut Pad, max: i32) -> i32;
    fn vm_xpad_state(slot: u32, out: *mut silica_os::exports::PadReading) -> i32;
    fn vm_xpad_rumble(slot: u32, low: u16, high: u16) -> i32;
    fn vm_audio_start(rate: u32, channels: u32, fill: Fill, ctx: *mut c_void) -> i32;
    fn vm_audio_frames() -> u64;
    fn vm_audio_stop();
    fn vm_audio_device(transport: *mut u32, rate: *mut f64, block: *mut u32) -> i32;
    fn vm_display_awake(on: i32) -> i32;
    fn vm_window_rect(out: *mut i32) -> i32;
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

/// AppKit on this, the main thread, and `body` on another. The Dock shows Silica's own picture; nothing of a game's.
fn app_run(body: extern "C" fn(*mut c_void), ctx: *mut c_void) -> ! {
    const PICTURE: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/images/app-icon.png"));
    // SAFETY: a name and a picture for good; `ctx` is `body`'s.
    unsafe { vm_app_run(body, ctx, c"Silica".as_ptr(), PICTURE.as_ptr(), PICTURE.len()) }
}

/// The input state now (scroll since the last read).
pub fn input() -> Input {
    // SAFETY: plain data, all zeros valid.
    let mut i: Input = unsafe { std::mem::zeroed() };
    // SAFETY: an out pointer of the right size.
    unsafe { vm_input_read(&mut i) };
    i
}

/// macOS key codes (kVK_*) to Windows virtual keys and set-1 scan codes
/// (0xE0 prefixed ones with 0xE000), as a US keyboard reports them. Key
/// codes name a key's place, not its label: on a German keyboard the key
/// labelled Z reads as Y, and WASD stays where it is.
#[rustfmt::skip]
const KEYMAP: &[(u8, u8, u32)] = &[
    (0x00, b'A', 0x1E), (0x0B, b'B', 0x30), (0x08, b'C', 0x2E), (0x02, b'D', 0x20), (0x0E, b'E', 0x12),
    (0x03, b'F', 0x21), (0x05, b'G', 0x22), (0x04, b'H', 0x23), (0x22, b'I', 0x17), (0x26, b'J', 0x24),
    (0x28, b'K', 0x25), (0x25, b'L', 0x26), (0x2E, b'M', 0x32), (0x2D, b'N', 0x31), (0x1F, b'O', 0x18),
    (0x23, b'P', 0x19), (0x0C, b'Q', 0x10), (0x0F, b'R', 0x13), (0x01, b'S', 0x1F), (0x11, b'T', 0x14),
    (0x20, b'U', 0x16), (0x09, b'V', 0x2F), (0x0D, b'W', 0x11), (0x07, b'X', 0x2D), (0x10, b'Y', 0x15),
    (0x06, b'Z', 0x2C), (0x1D, b'0', 0x0B), (0x12, b'1', 0x02), (0x13, b'2', 0x03), (0x14, b'3', 0x04),
    (0x15, b'4', 0x05), (0x17, b'5', 0x06), (0x16, b'6', 0x07), (0x1A, b'7', 0x08), (0x1C, b'8', 0x09),
    (0x19, b'9', 0x0A),
    (0x24, 0x0D, 0x1C),   // return
    (0x30, 0x09, 0x0F),   // tab
    (0x31, 0x20, 0x39),   // space
    (0x33, 0x08, 0x0E),   // delete (backspace)
    (0x35, 0x1B, 0x01),   // escape
    (0x38, 0xA0, 0x2A),   // left shift
    (0x3C, 0xA1, 0x36),   // right shift
    (0x3B, 0xA2, 0x1D),   // left control
    (0x3E, 0xA3, 0xE01D), // right control
    (0x3A, 0xA4, 0x38),   // left option = alt
    (0x3D, 0xA5, 0xE038), // right option
    (0x37, 0x5B, 0xE05B), // left command = windows key
    (0x36, 0x5C, 0xE05C), // right command
    (0x7B, 0x25, 0xE04B), // left arrow
    (0x7C, 0x27, 0xE04D), // right arrow
    (0x7D, 0x28, 0xE050), // down arrow
    (0x7E, 0x26, 0xE048), // up arrow
    (0x7A, 0x70, 0x3B), (0x78, 0x71, 0x3C), (0x63, 0x72, 0x3D), (0x76, 0x73, 0x3E), (0x60, 0x74, 0x3F),
    (0x61, 0x75, 0x40), (0x62, 0x76, 0x41), (0x64, 0x77, 0x42), (0x65, 0x78, 0x43), (0x6D, 0x79, 0x44),
    (0x67, 0x7A, 0x57), (0x6F, 0x7B, 0x58), // F1..F12
    (0x32, 0xC0, 0x29),   // ` ~
    (0x1B, 0xBD, 0x0C),   // -
    (0x18, 0xBB, 0x0D),   // =
    (0x21, 0xDB, 0x1A),   // [
    (0x1E, 0xDD, 0x1B),   // ]
    (0x2A, 0xDC, 0x2B),   // backslash
    (0x29, 0xBA, 0x27),   // ;
    (0x27, 0xDE, 0x28),   // '
    (0x2B, 0xBC, 0x33),   // ,
    (0x2F, 0xBE, 0x34),   // .
    (0x2C, 0xBF, 0x35),   // /
    (0x75, 0x2E, 0xE053), // forward delete
    (0x73, 0x24, 0xE047), // home
    (0x77, 0x23, 0xE04F), // end
    (0x74, 0x21, 0xE049), // page up
    (0x79, 0x22, 0xE051), // page down
    // The number pad.
    (0x52, 0x60, 0x52), (0x53, 0x61, 0x4F), (0x54, 0x62, 0x50), (0x55, 0x63, 0x51), (0x56, 0x64, 0x4B),
    (0x57, 0x65, 0x4C), (0x58, 0x66, 0x4D), (0x59, 0x67, 0x47), (0x5B, 0x68, 0x48), (0x5C, 0x69, 0x49),
    (0x43, 0x6A, 0x37), (0x45, 0x6B, 0x4E), (0x4E, 0x6D, 0x4A), (0x41, 0x6E, 0x53), (0x4B, 0x6F, 0xE035),
];

/// A Windows virtual key's place in [`KEYMAP`].
fn key(vk: u8) -> Option<&'static (u8, u8, u32)> {
    KEYMAP.iter().find(|&&(_, k, _)| k == vk)
}

/// The keyboard for our crates' Win32 key calls (`GetAsyncKeyState` and the
/// focus): the console input module reads it as it does under Wine.
pub fn keyboard() -> silica_os::exports::Keyboard {
    silica_os::exports::Keyboard {
        // SAFETY: a plain read of the Objective-C side's state.
        focused: || unsafe { vm_focused() } != 0,
        // SAFETY: as above.
        down: |vk| key(vk).is_some_and(|&(mac, _, _)| unsafe { vm_key_down(i32::from(mac)) } != 0),
        scan_code: |vk| key(vk).map_or(0, |&(_, _, scan)| scan),
    }
}

/// GameController's pads for XInput's calls: the console input module reads them as it does Wine's.
pub fn xinput_pads() -> silica_os::exports::Pads {
    silica_os::exports::Pads {
        read: |slot| {
            let mut reading = Default::default();
            // SAFETY: room for one reading.
            let kind = unsafe { vm_xpad_state(slot, &mut reading) };
            (kind != 0).then_some((reading, kind == 2))
        },
        // SAFETY: two numbers.
        rumble: |slot, low, high| unsafe { vm_xpad_rumble(slot, low, high) != 0 },
    }
}

/// Starts the Mac's default output with `fill` for its samples: 0, or CoreAudio's status.
pub fn audio_start(rate: u32, channels: u32, fill: Fill) -> i32 {
    // SAFETY: a callback of the right type that takes no context.
    unsafe { vm_audio_start(rate, channels, fill, std::ptr::null_mut()) }
}

/// The Mac's default output now: transport (CoreAudio's four letters), rate in Hz and frames of one block.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AudioDevice {
    pub transport: [u8; 4],
    pub rate: f64,
    pub block: u32,
}
pub fn audio_device() -> Option<AudioDevice> {
    let (mut transport, mut rate, mut block) = (0u32, 0.0, 0);
    // SAFETY: three numbers to write.
    let there = unsafe { vm_audio_device(&raw mut transport, &raw mut rate, &raw mut block) } != 0;
    there.then(|| AudioDevice { transport: transport.to_be_bytes(), rate, block })
}

/// The connected pads (GameController's extended gamepads).
pub fn pads() -> Vec<Pad> {
    // SAFETY: plain data, all zeros valid.
    let mut p: [Pad; 8] = unsafe { std::mem::zeroed() };
    // SAFETY: room for 8.
    let n = unsafe { vm_pads(p.as_mut_ptr(), 8) };
    p[..n.max(0) as usize].to_vec()
}

// ---- the Metal bridge, called directly ----
// The layouts are those of silica-gpu's metal/bridge.rs, which the bridge's ABI number stands for: they change with it.
#[repr(C)]
struct InitArgs {
    abi: u64,
    ok: u64,
    completion: u64,
    errors: u64,
    gpu_ns: u64,
    max_buffer: u64,
    working_set: u64,
    unified: u64,
    max_samplers: u64,
    name: [u8; 64],
    err: [u8; 128],
}
#[repr(C)]
struct LayerArgs {
    hwnd: u64,
    ok: u64,
    width: u64,
    height: u64,
    err: [u8; 128],
}
#[repr(C)]
#[derive(Default)]
struct PresentArgs {
    frame: u64,
    refit: u64,
    texture: u64,
    overlay: u64,
    ok: u64,
    width: u64,
    height: u64,
    cpu_ns: u64,
    waited_ns: u64,
    pipes_left: u64,
    pipes_done: u64,
}
#[repr(C)]
#[derive(Default)]
struct TextureArgs {
    kind: u64,
    format: u64,
    width: u64,
    height: u64,
    depth: u64,
    layers: u64,
    levels: u64,
    samples: u64,
    usage: u64,
    storage: u64,
    ok: u64,
    handle: u64,
    resource_id: u64,
}
#[repr(C)]
#[derive(Default)]
struct RegionArgs {
    texture: u64,
    write: u64,
    level: u64,
    slice: u64,
    x: u64,
    y: u64,
    z: u64,
    width: u64,
    height: u64,
    depth: u64,
    memory: u64,
    row_bytes: u64,
    image_bytes: u64,
    ok: u64,
}

#[repr(C)]
#[derive(Default)]
struct MouseArgs {
    dx: f64,
    dy: f64,
    scroll_y: f64,
    pressure: f64,
    buttons: u64,
    captured: u64,
    stage: u64,
    pressure_seen: u64,
    pressure_capable: u64,
    ok: u64,
}

struct Bridge {
    entries: *const usize,
}
impl Bridge {
    fn open(lib: &std::path::Path) -> Result<Bridge> {
        let c = CString::new(lib.display().to_string())?;
        // SAFETY: a library path; RTLD_NOW.
        let h = unsafe { dlopen(c.as_ptr(), 2) };
        if h.is_null() {
            // SAFETY: dlerror's string after a failed dlopen.
            bail!("dlopen {}: {}", lib.display(), unsafe { std::ffi::CStr::from_ptr(dlerror()) }.to_string_lossy());
        }
        // SAFETY: a symbol name.
        let entries = unsafe { dlsym(h, c"__wine_unix_call_funcs".as_ptr()) } as *const usize;
        if entries.is_null() {
            bail!("{} has no __wine_unix_call_funcs", lib.display());
        }
        Ok(Bridge { entries })
    }
    /// Entry `n` with its argument struct, as __wine_unix_call runs it under Wine.
    fn call<T>(&self, n: usize, args: &mut T) -> u32 {
        // SAFETY: the library's entry table and an argument struct of the entry's layout.
        unsafe {
            let f: extern "C" fn(*mut c_void) -> u32 = std::mem::transmute(*self.entries.add(n));
            f((args as *mut T).cast())
        }
    }
}
const INIT: usize = 0;
const LAYER: usize = 2;
const PRESENT: usize = 3;
const TEXTURE: usize = 9;
const REGION: usize = 11;
const MOUSE: usize = 23;

// ---- the test ----
struct Test {
    bridge_dir: std::path::PathBuf,
    seconds: f64,
}

static TONE_PHASE: AtomicU64 = AtomicU64::new(0);
static TONE_FRAMES: AtomicU64 = AtomicU64::new(48_000 / 2);

/// Half a second of a quiet 440 Hz tone, then silence.
extern "C" fn fill(_ctx: *mut c_void, out: *mut f32, frames: u32, channels: u32) {
    // SAFETY: the AudioUnit's buffer of frames * channels floats.
    let buf = unsafe { std::slice::from_raw_parts_mut(out, (frames * channels) as usize) };
    let mut phase = TONE_PHASE.load(Relaxed);
    let left = TONE_FRAMES.load(Relaxed);
    for (i, frame) in buf.chunks_mut(channels as usize).enumerate() {
        let v = if (i as u64) < left { (phase as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.05 } else { 0.0 };
        frame.fill(v);
        phase += 1;
    }
    TONE_PHASE.store(phase, Relaxed);
    TONE_FRAMES.store(left.saturating_sub(u64::from(frames)), Relaxed);
}

extern "C" fn body(ctx: *mut c_void) {
    // SAFETY: the Test window_test leaked for us.
    let t = unsafe { &*(ctx as *const Test) };
    let code = match run(t) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("window-test: {e:#}");
            2
        }
    };
    // SAFETY: stops the audio unit before the process ends.
    unsafe { vm_audio_stop() };
    std::process::exit(code);
}

fn run(t: &Test) -> Result<bool> {
    let title = CString::new("silica-mac: window, input, audio")?;
    // SAFETY: a title string; the window is made on the main thread.
    let view = unsafe { vm_window_open(1280, 720, title.as_ptr()) };
    if view.is_null() {
        bail!("no window");
    }
    // SAFETY: no arguments of concern.
    let awake = unsafe { vm_display_awake(1) };
    println!("window        open; display sleep held off: {}", if awake == 0 { "yes" } else { "no" });

    // Audio first: it plays while the window draws.
    // SAFETY: a callback of the right type, no context.
    let audio = unsafe { vm_audio_start(48_000, 2, fill, std::ptr::null_mut()) };
    println!("audio         AudioUnit start: {}", if audio == 0 { "ok".to_string() } else { format!("status {audio}") });

    let lib = t.bridge_dir.join(if cfg!(target_arch = "aarch64") { "aarch64-unix" } else { "x86_64-unix" }).join("silica_metal.so");
    let bridge = Bridge::open(&lib)?;
    let mut init = InitArgs {
        abi: env!("SILICA_BRIDGE_ABI").parse()?,
        ok: 0,
        completion: 0,
        errors: 0,
        gpu_ns: 0,
        max_buffer: 0,
        working_set: 0,
        unified: 0,
        max_samplers: 0,
        name: [0; 64],
        err: [0; 128],
    };
    bridge.call(INIT, &mut init);
    let text = |b: &[u8]| String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]).into_owned();
    if init.ok == 0 {
        bail!("bridge init: {}", text(&init.err));
    }
    println!("metal         {} through the bridge, no Wine", text(&init.name));
    let mut layer = LayerArgs { hwnd: 1, ok: 0, width: 0, height: 0, err: [0; 128] };
    bridge.call(LAYER, &mut layer);
    if layer.ok == 0 {
        bail!("layer: {}", text(&layer.err));
    }
    println!("layer         {}x{} on our window", layer.width, layer.height);
    let (w, h) = (640u64, 360u64);
    let mut tex = TextureArgs { kind: 2, format: 80, width: w, height: h, usage: 1, storage: 0, ..Default::default() };
    bridge.call(TEXTURE, &mut tex);
    if tex.ok == 0 {
        bail!("texture refused");
    }

    // Synthetic input through the app's queue: key A (key code 0) down, the mouse to (320, 200).
    std::thread::sleep(std::time::Duration::from_millis(300));
    // SAFETY: events posted on the main thread.
    unsafe {
        vm_post_key(0, 1);
        vm_post_mouse(320.0, 200.0, 0);
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    let seen = input();
    let key_seen = seen.keys[0] == 1;
    // As the console input module asks (gameinput.rs, as under Wine).
    use silica_os::exports::{GetAsyncKeyState, GetForegroundWindow, GetWindowThreadProcessId, MapVirtualKeyW};
    let mut process = 0;
    // SAFETY: an out pointer.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow() as *mut c_void, &mut process) };
    let focused = process == std::process::id();
    let scan = MapVirtualKeyW(u32::from(b'A'), 4);
    let others = (0x08..=0xfe).filter(|&vk| vk != i32::from(b'A') && GetAsyncKeyState(vk) < 0).count();
    let console_seen = focused && GetAsyncKeyState(i32::from(b'A')) < 0 && scan == 0x1E && others == 0;
    println!("console keys  focused {focused}, scan code {scan:#x}, other keys {others}: {}", if console_seen { "A seen" } else { "A NOT seen (window focused?)" });
    let mouse_seen = (seen.mouse_x - 320.0).abs() < 2.0 && (seen.mouse_y - 200.0).abs() < 2.0;
    // SAFETY: as above.
    unsafe { vm_post_key(0, 0) };
    println!(
        "input         synthetic key A {}, mouse to (320, 200) {} (read {:.0}, {:.0}); {} events in all",
        if key_seen { "seen" } else { "NOT seen" },
        if mouse_seen { "seen" } else { "NOT seen" },
        seen.mouse_x,
        seen.mouse_y,
        seen.events
    );

    // The mouse look: a click in the window captures the mouse, F8 (key code 100) gives it back.
    let captured = || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut m = MouseArgs::default();
        bridge.call(MOUSE, &mut m);
        m.ok != 0 && m.captured != 0
    };
    // SAFETY: events posted on the main thread.
    unsafe {
        vm_post_mouse(640.0, 360.0, 1);
        vm_post_mouse(640.0, 360.0, 2);
    }
    let caught = captured();
    // SAFETY: as above.
    unsafe {
        vm_post_key(100, 1);
        vm_post_key(100, 0);
    }
    let freed = !captured();
    let look = caught && freed;
    println!(
        "mouse look    a click {} the mouse, F8 {} it back",
        if caught { "captures" } else { "does NOT capture" },
        if freed { "gives" } else { "does NOT give" }
    );

    let mut px = vec![0u32; (w * h) as usize];
    let started = std::time::Instant::now();
    let (mut frames, mut presented, mut pads_seen) = (0u64, 0u64, 0usize);
    let mut last_report = 0u64;
    while started.elapsed().as_secs_f64() < t.seconds {
        let i = input();
        if i.closed != 0 {
            println!("window        closed by the user");
            break;
        }
        let pads = pads();
        pads_seen = pads_seen.max(pads.len());
        let keys_held = i.keys.iter().filter(|&&k| k != 0).count() as u32;
        let bar = ((i.mouse_x / f64::from(layer.width.max(1) as u32)) * w as f64) as i64;
        for y in 0..h {
            for x in 0..w {
                let mut c = 0xff00_0000 | ((x * 255 / w) as u32) << 16 | ((y * 255 / h) as u32) << 8 | (0x40 + 0x30 * keys_held).min(0xff);
                if (x as i64 - bar).abs() < 4 {
                    c = 0xffff_ffff;
                }
                for (k, p) in pads.iter().enumerate() {
                    let cx = (w as f32 / 2.0 + p.lx * w as f32 / 2.5) as i64 + k as i64 * 30;
                    let cy = (h as f32 / 2.0 - p.ly * h as f32 / 2.5) as i64;
                    if (x as i64 - cx).abs() < 12 && (y as i64 - cy).abs() < 12 {
                        c = if p.buttons != 0 { 0xffff_4040 } else { 0xff40_ff40 };
                    }
                }
                px[(y * w + x) as usize] = c;
            }
        }
        let mut region = RegionArgs {
            texture: tex.handle,
            write: 1,
            width: w,
            height: h,
            depth: 1,
            memory: px.as_ptr() as u64,
            row_bytes: w * 4,
            image_bytes: w * h * 4,
            ..Default::default()
        };
        bridge.call(REGION, &mut region);
        let mut p = PresentArgs { frame: frames + 1, refit: u64::from(frames == 0), texture: tex.handle, ..Default::default() };
        bridge.call(PRESENT, &mut p);
        presented += p.ok;
        frames += 1;
        let secs = started.elapsed().as_secs();
        if secs > last_report {
            last_report = secs;
            // SAFETY: a plain read.
            let audio_frames = unsafe { vm_audio_frames() };
            println!(
                "{secs:>3} s         {frames} frames, {presented} presented; mouse ({:.0}, {:.0}) buttons {:#x}; keys held {keys_held}; pads {}; audio frames {audio_frames}",
                i.mouse_x,
                i.mouse_y,
                i.buttons,
                pads.iter().map(|p| text(&p.name)).collect::<Vec<_>>().join(", ")
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    // SAFETY: plain reads and the assertion's release.
    let audio_frames = unsafe { vm_audio_frames() };
    // SAFETY: as above.
    unsafe { vm_display_awake(0) };
    let ok = presented == frames && frames > 0 && key_seen && console_seen && mouse_seen && look && audio == 0 && audio_frames > 0;
    println!(
        "window-test   {frames} frames presented {presented}; input {}; pads found {pads_seen}; audio {audio_frames} frames rendered: {}",
        if key_seen && mouse_seen && look { "ok" } else { "MISSING" },
        if ok { "passed" } else { "FAILED" }
    );
    Ok(ok)
}

/// Runs `work` on a thread of its own while AppKit has the main thread;
/// the process ends with its code. Does not return.
pub fn app(work: Box<dyn FnOnce() -> i32 + Send>) -> ! {
    extern "C" fn trampoline(ctx: *mut c_void) {
        // SAFETY: the box `app` leaked for us, taken once.
        let work = unsafe { Box::from_raw(ctx as *mut Box<dyn FnOnce() -> i32 + Send>) };
        let code = work();
        // SAFETY: stops the audio unit before the process ends.
        unsafe { vm_audio_stop() };
        std::process::exit(code);
    }
    let ctx = Box::into_raw(Box::new(work));
    app_run(trampoline, ctx.cast())
}

/// Opens the window the bridge draws into (its `macdrv_functions` view).
pub fn open_window(w: i32, h: i32, title: &str) -> bool {
    let t = CString::new(title).unwrap_or_default();
    // SAFETY: a title string; the window is made on the main thread.
    !unsafe { vm_window_open(w, h, t.as_ptr()) }.is_null()
}

/// Holds the display awake (or lets it sleep again).
/// The window's frame (left, top, right, bottom) in points, once it is open.
pub fn window_rect() -> Option<[i32; 4]> {
    let mut r = [0i32; 4];
    // SAFETY: room for four ints.
    (unsafe { vm_window_rect(r.as_mut_ptr()) } != 0).then_some(r)
}

pub fn display_awake(on: bool) {
    // SAFETY: an IOPM assertion of ours.
    unsafe { vm_display_awake(i32::from(on)) };
}

/// Runs the test; AppKit takes the main thread, so this does not return.
pub fn window_test(bridge_dir: &std::path::Path, seconds: f64) -> ! {
    // The arm64 host draws (milestone 2's moved entries), as the game runs today.
    #[cfg(target_arch = "x86_64")]
    // SAFETY: set before any other thread starts.
    unsafe {
        std::env::set_var("SILICA_METAL_HOST", "2")
    };
    let _ = silica_os::exports::KEYBOARD.set(keyboard());
    let t = Box::leak(Box::new(Test { bridge_dir: bridge_dir.to_path_buf(), seconds }));
    app_run(body, (t as *mut Test).cast())
}
