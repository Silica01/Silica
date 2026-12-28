//! `gameinput.dll`: input devices from the host. Gamepads come from XInput
//! (host slots 0-3); while none is connected, the keyboard and the mouse drive
//! one stand-in gamepad (`FALLBACK_BUTTONS`), else the first gamepad beside its
//! own buttons. The keyboard is a device of its own too. A poll thread turns host state into readings (a new one per change)
//! and runs device callbacks on connect and disconnect.
#![allow(non_snake_case)]
// Title code calls these through the objects, passing pointers the real API
// would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use super::lock;
use super::xasync::{E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL};
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleExport, HleModule};

// macOS port: input switches of our own (`SILICA_INPUT_*`), off by default.
#[path = "gameinput_mac.rs"]
mod mac;
// macOS port: the keyboard, mouse and trackpad controls now (the settings menu's Controls page over the launcher's).
#[cfg(any(windows, test))]
#[path = "gameinput_controls.rs"]
pub(crate) mod controls;
pub use mac::set_native_keys;
// The bound keys and the mouse, by where the player is.
#[cfg(any(windows, test))]
#[path = "gameinput_mapper.rs"]
mod mapper;
#[cfg(windows)]
pub use mapper::{map_motion, prompt_keys};

/// The menu's "Button icons" as `SILICA_PROMPTS` would have it.
#[cfg(windows)]
pub fn icons_asked() -> &'static str {
    ["auto", "keys", "xbox", "playstation"].get(controls::value(silica_game::settings::Control::Icons) as usize).copied().unwrap_or("auto")
}
// macOS port: `SILICA_KEYS=menu:<key>`, presses at the start screens by state.
#[cfg(any(windows, test))]
#[path = "gameinput_menu.rs"]
mod menu;
// DualSense port (from larp-macos via mtl4): PlayStation pads read from HID,
// with the title's PS5 effects (adaptive triggers, light bar, R2 notch, rumble
// curve).
mod playstation;
mod ps5_trigger;
// Native DualSense (from the original project): one DualSense read through Apple's
// GameController in the Metal bridge, `SILICA_DUALSENSE=1`.
#[cfg(any(windows, test))]
#[path = "gameinput_dualsense.rs"]
mod dualsense;
#[cfg(windows)]
#[path = "gameinput_native_effects.rs"]
mod native_effects;

/// Whether the native DualSense path is asked for (`SILICA_DUALSENSE=1`, host pads on).
#[cfg(windows)]
pub fn native_dualsense_requested() -> bool {
    dualsense::enabled()
}

/// Whether a native DualSense is connected right now.
#[cfg(windows)]
pub fn native_dualsense_connected() -> bool {
    dualsense::connection() != 0
}

/// Releases the native DualSense's motors, triggers and light.
#[cfg(windows)]
pub fn stop_dualsense() {
    if dualsense::enabled() {
        silica_gpu::dualsense::stop();
    }
}

/// Whether a PlayStation pad (DualSense, DualSense Edge, DualShock 4) is
/// connected over HID.
#[cfg(windows)]
pub fn playstation_pad_present() -> bool {
    playstation::present()
}

/// Whether an XInput pad is in any of the four slots right now (asked once at
/// start for the prompt style: an empty slot is slow to answer).
#[cfg(windows)]
pub fn xinput_pad_present() -> bool {
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    (0..4u32).any(|slot| {
        let mut state = XINPUT_STATE::default();
        // SAFETY: room for the state.
        unsafe { XInputGetState(slot, &mut state) == 0 }
    })
}

/// Without Wine: whether the pads connected now are PlayStation pads; `None` with no pad, or under Wine. Not the DualSense
/// the Metal bridge reads itself.
pub fn launcher_pads_are_playstation() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        let pads = silica_os::exports::PADS.get()?;
        (0..4).filter_map(pads.read).map(|(_, playstation)| playstation).reduce(|a, b| a || b)
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// Installs the DualSense adaptive-trigger, R2 vehicle notch, PS5 rumble
/// curve and light bar hooks in the title's image, and a console handler that
/// releases the triggers on Ctrl+C / console close.
pub fn install_dualsense_triggers() {
    #[cfg(windows)]
    {
        playstation::install_hook();
        install_console_ctrl_handler();
    }
}

/// Releases DualSense adaptive triggers and stops the motors of the open
/// PlayStation pads. Safe to call from any exit path, more than once.
pub fn shutdown() {
    #[cfg(windows)]
    {
        playstation::stop_rumble();
        stop_dualsense();
    }
}

/// Stops rumble and releases the triggers of every open PlayStation pad.
pub fn stop_playstation_rumble() -> bool {
    #[cfg(windows)]
    {
        playstation::stop_rumble()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn install_console_ctrl_handler() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    #[link(name = "kernel32")]
    unsafe extern "system" /* host */ {
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" /* host */ fn(u32) -> i32>, add: i32) -> i32;
    }
    unsafe extern "system" /* host */ fn on_ctrl(ctrl_type: u32) -> i32 {
        // CTRL_C_EVENT (0), CTRL_BREAK_EVENT (1), CTRL_CLOSE_EVENT (2).
        if ctrl_type <= 2 {
            shutdown();
        }
        0 // FALSE: the default handler runs after the pads are released.
    }
    INSTALLED.call_once(|| {
        // SAFETY: a process-lifetime console control handler.
        unsafe {
            SetConsoleCtrlHandler(Some(on_ctrl), 1);
        }
    });
}

/// A `SILICA_KEYS` key: a letter, a digit, or `Enter`, `Esc`, `Tab`, `Back`,
/// `Up`, `Down`, `Left`, `Right` (the stand-in pad's table maps them to
/// buttons).
#[cfg(any(windows, test))]
fn virtual_key(name: &str) -> Option<u8> {
    Some(match name.trim() {
        "Enter" => 0x0D,
        "Esc" => 0x1B,
        "Tab" => 0x09,
        "Back" => 0x08,
        "Up" => 0x26,
        "Down" => 0x28,
        "Left" => 0x25,
        "Right" => 0x27,
        // The settings menu's key (`crate::settings`), for a scripted run.
        "F10" => 0x79,
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => k.as_bytes()[0].to_ascii_uppercase(),
        _ => return None,
    })
}

impl PadState {
    /// Whether anything on the pad is pressed or held off its rest.
    fn pressed(&self) -> bool {
        self.buttons != 0
            || [self.left_trigger, self.right_trigger, self.left_x, self.left_y, self.right_x, self.right_y]
                .iter()
                .any(|v| v.abs() > 0.25)
    }
}

/// The settings menu's share of a poll (`crate::settings`): the actions
/// held on the host's pads and keyboard. While the menu takes the input
/// The title gets pads at rest and no keys (the third value says so).
///
/// One thing of a Mac's: F10 is a
/// media key on a Mac's keyboard unless fn is held, so the pad's View and
/// Menu buttons pressed together show and hide the menu too.
fn menu_input(pads: [Option<PadState>; PADS], keys: Vec<KeyState>) -> ([Option<PadState>; PADS], Vec<KeyState>, bool) {
    use crate::settings as menu;
    // Virtual keys: F10, the arrows, Enter, Escape, Tab, Page Up, Page Down.
    const KEYS: [(u8, u32); 10] = [
        (0x79, menu::TOGGLE),
        (0x26, menu::UP),
        (0x28, menu::DOWN),
        (0x25, menu::LEFT),
        (0x27, menu::RIGHT),
        (0x0D, menu::CONFIRM),
        (0x1B, menu::BACK),
        (0x09, menu::NEXT_PAGE),
        (0x21, menu::PREV_PAGE),
        (0x22, menu::NEXT_PAGE),
    ];
    const BUTTONS: [(u32, u32); 8] = [
        (UP, menu::UP),
        (DOWN, menu::DOWN),
        (LEFT, menu::LEFT),
        (RIGHT, menu::RIGHT),
        (A, menu::CONFIRM),
        (B, menu::BACK),
        (LEFT_SHOULDER, menu::PREV_PAGE),
        (RIGHT_SHOULDER, menu::NEXT_PAGE),
    ];
    let mut held = KEYS
        .iter()
        .filter(|(vk, _)| keys.iter().any(|k| k.virtual_key == *vk))
        .fold(0, |all, (_, action)| all | action);
    for pad in pads.iter().flatten() {
        held |= BUTTONS.iter().filter(|(bit, _)| pad.buttons & bit != 0).fold(0, |all, (_, action)| all | action);
        // mac: View and Menu together.
        if pad.buttons & (VIEW | MENU) == VIEW | MENU {
            held |= menu::TOGGLE;
        }
        // The left stick as a d-pad.
        for (on, action) in [(pad.left_y > 0.5, menu::UP), (pad.left_y < -0.5, menu::DOWN), (pad.left_x < -0.5, menu::LEFT), (pad.left_x > 0.5, menu::RIGHT)] {
            if on {
                held |= action;
            }
        }
    }
    let anything = !keys.is_empty() || pads.iter().flatten().any(PadState::pressed);
    let codes: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
    if menu::input(held, &codes, anything) {
        (pads.map(|p| p.map(|_| PadState::default())), Vec::new(), true)
    } else {
        (pads, keys, false)
    }
}

/// The documented errors.
pub const DEVICE_DISCONNECTED: HRESULT = 0x838A_0001_u32 as i32;
pub const DEVICE_NOT_FOUND: HRESULT = 0x838A_0002_u32 as i32;
pub const READING_NOT_FOUND: HRESULT = 0x838A_0003_u32 as i32;
pub const REFERENCE_TOO_OLD: HRESULT = 0x838A_0004_u32 as i32;

/// Input kinds (bits) our devices have.
const KEYBOARD_KIND: u32 = 0x10;
const GAMEPAD_KIND: u32 = 0x4_0000;
/// Device status of a connected device: connected, input enabled.
const STATUS_CONNECTED: u32 = 0x3;
const ASYNC_ENUMERATION: u32 = 1;

/// Gamepad buttons; the title maps each bit to one of its pad buttons.
const MENU: u32 = 0x1;
const VIEW: u32 = 0x2;
const A: u32 = 0x4;
const B: u32 = 0x8;
const X: u32 = 0x10;
const Y: u32 = 0x20;
const UP: u32 = 0x40;
const DOWN: u32 = 0x80;
const LEFT: u32 = 0x100;
const RIGHT: u32 = 0x200;
const LEFT_SHOULDER: u32 = 0x400;
const RIGHT_SHOULDER: u32 = 0x800;
const LEFT_STICK: u32 = 0x1000;
const RIGHT_STICK: u32 = 0x2000;

/// Devices: host pad slots, the keyboard's stand-in pad, the keyboard.
const PADS: usize = 4;
const FALLBACK: usize = PADS;
const KEYBOARD: usize = PADS + 1;
const DEVICES: usize = PADS + 2;

/// Readings kept per device for next/previous lookups.
const HISTORY: usize = 256;
const POLL: Duration = Duration::from_millis(8);

/// The keyboard's stand-in gamepad (virtual key, button); `docs/macos.md`
/// lists it under Controls.
/// Sticks: W/A/S/D left, I/J/K/L right; triggers Z and C.
const FALLBACK_BUTTONS: [(u8, u32); 14] = [
    (0x1B, MENU), // Esc
    (0x09, VIEW), // Tab
    (0x0D, A),    // Enter
    (0x08, B),    // Backspace
    (b'X', X),
    (b'Y', Y),
    (0x26, UP), // arrows
    (0x28, DOWN),
    (0x25, LEFT),
    (0x27, RIGHT),
    (b'Q', LEFT_SHOULDER),
    (b'E', RIGHT_SHOULDER),
    (b'F', LEFT_STICK),
    (b'H', RIGHT_STICK),
];

/// The bound keys and the mouse (`mapper`; `SILICA_KEYMAP=pc`, on in `tools/macos/play-main-mac.sh`). Scripted keys
/// (`SILICA_KEYS`) keep the table above, so run scripts mean what they did.
pub fn pc_keymap_enabled() -> bool {
    static PC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PC.get_or_init(|| {
        let pc = std::env::var("SILICA_KEYMAP")
            .ok()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("pc"));
        if pc {
            tracing::info!("keyboard: the bound keys and the mouse (SILICA_KEYMAP=pc; F10, Keys)");
        }
        pc
    })
}

fn steer_ramp_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("SILICA_STEER_RAMP")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "0" | "off" | "false"))
    })
}

/// Smoothly ramps digital keyboard steering `left_x` toward `target` so tapping
/// A/D in vehicles gives controllable lane corrections instead of instant 100%
/// full-lock snaps (~110 ms to full lock, ~60 ms to recenter).
fn ramp_steer(cur: f32, target: f32, dt_s: f32) -> f32 {
    if !dt_s.is_finite() || dt_s <= 0.0 {
        return target;
    }
    let rate = if target.abs() > cur.abs() && (cur == 0.0 || target.signum() == cur.signum()) {
        1.0 / 0.11 // ramp up in ~110 ms
    } else {
        1.0 / 0.06 // snap back / counter-steer in ~60 ms
    };
    let step = rate * dt_s;
    let delta = target - cur;
    if delta.abs() <= step {
        target
    } else {
        (cur + delta.signum() * step).clamp(-1.0, 1.0)
    }
}

/// Default radial deadzone compensation for mouse-to-right-stick (`SILICA_MOUSE_DEADZONE`).
#[cfg(any(windows, test))]
const DEFAULT_MOUSE_DEADZONE: f64 = 0.16;

/// Reference mouse velocity (px/s) that maps to full `1.0` stick deflection at `sens = 1.0`.
#[cfg(any(windows, test))]
const MOUSE_FULL_SPEED_PX_PER_SEC: f64 = 700.0;

/// Converts smoothed mouse velocity `(vx, vy)` in px/sec into radial
/// deadzone-compensated right-stick axes `[-1, 1]` with a responsive curve
/// (`gamma = 0.80`) so small micro-aim adjustments immediately clear console
/// stick deadzones while remaining FPS-independent.
#[cfg(any(windows, test))]
fn mouse_velocity_stick(vx: f64, vy: f64, sens_mul: f64, deadzone: f64) -> (f32, f32) {
    let speed = vx.hypot(vy);
    if !speed.is_finite() || speed < 2.0 {
        return (0.0, 0.0);
    }
    let norm = (speed * sens_mul / MOUSE_FULL_SPEED_PX_PER_SEC).clamp(0.0, 1.0);
    let dz = deadzone.clamp(0.0, 0.45);
    let mag = (dz + (1.0 - dz) * norm.powf(0.80)).min(1.0);
    let ux = vx / speed;
    let uy = -vy / speed; // mouse up (-dy) -> stick up (+right_y)
    ((ux * mag).clamp(-1.0, 1.0) as f32, (uy * mag).clamp(-1.0, 1.0) as f32)
}

/// Maps vertical scroll wheel deltas to `LEFT_SHOULDER` (up) / `RIGHT_SHOULDER`
/// (down), inserting a released poll between repeated presses so each scroll
/// notch registers cleanly.
#[cfg(any(windows, test))]
fn scroll_pulse(scroll_y: f64, pending: &mut u32, last: &mut u32) -> u32 {
    if scroll_y > 0.0 {
        *pending |= LEFT_SHOULDER;
    } else if scroll_y < 0.0 {
        *pending |= RIGHT_SHOULDER;
    }
    let out = *pending & !*last;
    *pending &= !out;
    *last = out;
    out
}

/// Pressure to trigger (`SILICA_TRACKPAD_CURVE=<min>,<full>,<gamma>`, default `0.05,0.4,1`; original Mac work): a
/// click's Force Touch pressure `p` (0..1) gives `min + (1 - min) * (p / full)^gamma`, so the lightest click is
/// `min` of the trigger and pressure `full` or more is all of it; a force click (stage 2) is all of it. The default
/// `full` and `min`: picked on the settings menu's Controls page in a drive (9 Dec 2026); at `full` 1.0
/// a full trigger took a very hard press.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
struct PressureCurve {
    min: f32,
    full: f32,
    gamma: f32,
}

#[cfg(any(windows, test))]
impl Default for PressureCurve {
    fn default() -> Self {
        PressureCurve { min: 0.05, full: 0.40, gamma: 1.0 }
    }
}

#[cfg(any(windows, test))]
impl PressureCurve {
    fn parse(text: &str) -> Option<PressureCurve> {
        let mut parts = text.split(',').map(|p| p.trim().parse::<f32>().ok());
        let d = PressureCurve::default();
        let min = parts.next().flatten().unwrap_or(d.min);
        let full = parts.next().flatten().unwrap_or(d.full);
        let gamma = parts.next().flatten().unwrap_or(d.gamma);
        let ok = |v: f32| v.is_finite();
        (ok(min) && ok(full) && ok(gamma) && (0.0..=1.0).contains(&min) && full > 0.01 && full <= 1.0 && gamma > 0.05 && gamma <= 8.0)
            .then_some(PressureCurve { min, full, gamma })
    }

    fn trigger(&self, pressure: f64, stage: u32) -> f32 {
        if stage >= 2 {
            return 1.0;
        }
        let p = (pressure as f32 / self.full).clamp(0.0, 1.0);
        (self.min + (1.0 - self.min) * p.powf(self.gamma)).clamp(0.0, 1.0)
    }
}

/// A gamepad reading: triggers 0 to 1, sticks -1 to 1 (up positive).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PadState {
    buttons: u32,
    left_trigger: f32,
    right_trigger: f32,
    left_x: f32,
    left_y: f32,
    right_x: f32,
    right_y: f32,
}

/// One key held down: scan code (0xE0xx when extended), character, key.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct KeyState {
    scan_code: u32,
    code_point: u32,
    virtual_key: u8,
    dead_key: bool,
}

const _: () = assert!(size_of::<KeyState>() == 12 && size_of::<PadState>() == 28);

/// Host input, or a fake in tests.
trait Source: Send {
    /// The pad in host slot `slot`, `None` when the slot is empty.
    fn pad(&mut self, slot: usize) -> Option<PadState>;
    /// Keys held down; none while the title's window lacks focus.
    fn keys(&mut self) -> Vec<KeyState>;
    /// Scripted diagnostic keys (`SILICA_KEYS`), independent of focus.
    #[cfg(any(test, feature = "diagnostics"))]
    fn scripted_keys(&mut self) -> Vec<KeyState> {
        Vec::new()
    }
    /// The scripted keys (`SILICA_KEYS`) among the last `keys`: the PC layout leaves them on the old table.
    fn script_keys(&mut self) -> Vec<u8> {
        Vec::new()
    }
    /// Virtual-gamepad input from the host mouse (right stick look + triggers).
    fn mouse_pad(&mut self) -> PadState {
        PadState::default()
    }
    /// The host's mouse for the bound keys, as [`Source::mouse_pad`] found it.
    #[cfg(any(windows, test))]
    fn mouse(&mut self) -> mapper::Mouse {
        mapper::Mouse::default()
    }
    /// Motor speeds: low frequency (left), high frequency (right).
    fn rumble(&mut self, slot: usize, low: u16, high: u16);
}

/// The stand-in pad of the old table (scripted keys, `SILICA_KEYMAP` other than `pc`, the diagnostics build's merges,
/// tests).
fn fallback(keys: &[KeyState]) -> PadState {
    let on = |vk: u8| f32::from(u8::from(keys.iter().any(|k| k.virtual_key == vk)));
    PadState {
        buttons: FALLBACK_BUTTONS
            .iter()
            .filter(|(vk, _)| on(*vk) != 0.0)
            .fold(0, |all, (_, bit)| all | bit),
        left_trigger: on(b'Z'),
        right_trigger: on(b'C'),
        left_x: on(b'D') - on(b'A'),
        left_y: on(b'W') - on(b'S'),
        right_x: on(b'L') - on(b'J'),
        right_y: on(b'I') - on(b'K'),
    }
}

/// The keys the title's keyboard has: none of the mouse's buttons.
fn keyboard(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    keys.retain(|k| k.virtual_key >= 8);
    keys
}

/// Combines `extra` (from mouse look or `SILICA_KEYS`) onto `base`.
fn merge_pad(base: PadState, extra: PadState) -> PadState {
    PadState {
        buttons: base.buttons | extra.buttons,
        left_trigger: base.left_trigger.max(extra.left_trigger),
        right_trigger: base.right_trigger.max(extra.right_trigger),
        left_x: (base.left_x + extra.left_x).clamp(-1.0, 1.0),
        left_y: (base.left_y + extra.left_y).clamp(-1.0, 1.0),
        right_x: (base.right_x + extra.right_x).clamp(-1.0, 1.0),
        right_y: (base.right_y + extra.right_y).clamp(-1.0, 1.0),
    }
}

/// Applies `scripted` keys to the first connected host pad, so `SILICA_KEYS`
/// works even when an XInput or virtual controller disables `FALLBACK`.
#[cfg(any(test, feature = "diagnostics"))]
fn merge_scripted(pads: &mut [Option<PadState>; PADS], scripted: &[KeyState]) {
    if scripted.is_empty() {
        return;
    }
    let extra = fallback(scripted);
    if let Some(pad) = pads.iter_mut().flatten().next() {
        *pad = merge_pad(*pad, extra);
    }
}

#[repr(C)]
struct Table<const N: usize>([*const (); N]);
// SAFETY: function addresses only.
unsafe impl<const N: usize> Sync for Table<N> {}

/// The input object; one per hub.
#[repr(C)]
pub struct Object {
    vtable: &'static Table<22>,
    hub: *const Hub,
}

#[repr(C)]
pub struct Device {
    vtable: &'static Table<21>,
    hub: *const Hub,
    index: usize,
    info: DeviceInfo,
}

/// What a device says about itself. The title reads `id` (+0x20); the rest
/// follows the public layout and is zero where we have nothing to say.
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // read by title code
struct DeviceInfo {
    size: u32,
    vendor: u16,
    product: u16,
    revision: u16,
    interface: u8,
    collection: u8,
    usage: [u16; 2],
    versions: [u16; 8],
    id: [u8; 32],
    root_id: [u8; 32],
    family: i32,
    capabilities: u32,
    supported_input: u32,
    rumble_motors: u32,
    /// Counts and optional detail pointers.
    rest: [u64; 26],
}

const _: () = assert!(std::mem::offset_of!(DeviceInfo, id) == 0x20);

fn kind(index: usize) -> u32 {
    if index == KEYBOARD {
        KEYBOARD_KIND
    } else {
        GAMEPAD_KIND
    }
}

impl Device {
    fn new(index: usize, one_pad: bool) -> Device {
        let mut id = [0; 32];
        id[..6].copy_from_slice(b"silica");
        id[31] = index as u8 + 1;
        let info = DeviceInfo {
            size: size_of::<DeviceInfo>() as u32,
            id,
            root_id: id,
            supported_input: kind(index),
            // Low and high frequency.
            // macOS port: the one pad's too (`SILICA_ONE_PAD`).
            rumble_motors: if index < PADS || one_pad && index == FALLBACK {
                // DualSense port: the trigger motors too, so the title sends
                // their levels (`set_rumble`'s `params[2..4]`).
                if playstation::hooks_enabled() { 0xF } else { 0x3 }
            } else {
                0
            },
            ..Default::default()
        };
        Device {
            vtable: &DEVICE,
            hub: std::ptr::null(),
            index,
            info,
        }
    }

    fn hub(&self) -> &'static Hub {
        // SAFETY: set by `Hub::new`; hubs are never freed.
        unsafe { &*self.hub }
    }
}

#[derive(PartialEq)]
enum Value {
    Pad(PadState),
    Keys(Vec<KeyState>),
}

#[repr(C)]
pub struct Reading {
    vtable: &'static Table<25>,
    refs: AtomicU32,
    device: *const Device,
    sequence: u64,
    timestamp: u64,
    value: Value,
}

impl Reading {
    fn kind(&self) -> u32 {
        match self.value {
            Value::Pad(_) => GAMEPAD_KIND,
            Value::Keys(_) => KEYBOARD_KIND,
        }
    }
}

/// A counted reference to a reading.
struct Ref(NonNull<Reading>);

impl Ref {
    fn new(reading: Reading) -> Ref {
        Ref(NonNull::from(Box::leak(Box::new(reading))))
    }

    /// Another reference, for the title.
    fn share(&self) -> *const Reading {
        reading_add_ref(self.0.as_ptr());
        self.0.as_ptr()
    }
}

impl Deref for Ref {
    type Target = Reading;
    fn deref(&self) -> &Reading {
        // SAFETY: we hold a reference, so it is alive.
        unsafe { self.0.as_ref() }
    }
}

impl Drop for Ref {
    fn drop(&mut self) {
        reading_release(self.0.as_ptr());
    }
}

type DeviceCallback = extern "system" fn(u64, *mut c_void, *const Device, u64, u32, u32);

#[derive(Clone, Copy)]
struct Registration {
    token: u64,
    /// One device's address, or 0 for any.
    device: usize,
    kind: u32,
    status: u32,
    context: usize,
    callback: DeviceCallback,
}

impl Registration {
    fn matches(&self, devices: &[Device; DEVICES], index: usize) -> bool {
        kind(index) & self.kind != 0
            && (self.device == 0 || self.device == &devices[index] as *const Device as usize)
    }

    fn event(&self, device: usize, timestamp: u64, current: u32, previous: u32) -> Event {
        Event {
            registration: *self,
            device,
            timestamp,
            current,
            previous,
        }
    }
}

struct Event {
    registration: Registration,
    device: usize,
    timestamp: u64,
    current: u32,
    previous: u32,
}

#[derive(Default)]
struct Slot {
    connected: bool,
    sequence: u64,
    history: VecDeque<Ref>,
}

struct State {
    slots: [Slot; DEVICES],
    /// Host slots that have reported non-rest input on their current connection.
    seen_input: [bool; PADS],
    callbacks: Vec<Registration>,
    /// Asynchronous enumerations, delivered by the next poll.
    pending: Vec<Event>,
    /// Device callbacks running now: token and thread.
    running: Vec<(u64, ThreadId)>,
    /// macOS port: our input switches.
    mac: mac::Mac,
    /// Smoothed keyboard steering axis (`left_x`) and previous poll timestamp (`SILICA_STEER_RAMP`).
    steer_x: f32,
    last_steer_us: u64,
    #[cfg(any(windows, test))]
    mapper: mapper::Mapper,
}

pub struct Hub {
    object: Object,
    devices: [Device; DEVICES],
    /// Apart from the state: XInput can be slow, and the title reads
    /// readings every frame.
    source: Mutex<Box<dyn Source>>,
    /// macOS port: the title sees one pad (`SILICA_ONE_PAD`, gameinput_mac.rs).
    one_pad: bool,
    state: Mutex<State>,
    /// A device callback returned.
    returned: Condvar,
}

// SAFETY: the back pointers are set before the hub is shared and never
// change; what changes sits behind the mutex or is atomic.
unsafe impl Send for Hub {}
// SAFETY: as above.
unsafe impl Sync for Hub {}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Microseconds, the clock of every timestamp we hand out.
fn now() -> u64 {
    START.elapsed().as_micros() as u64
}

impl Hub {
    fn new(source: Box<dyn Source>, one_pad: bool) -> &'static Hub {
        let hub = Box::into_raw(Box::new(Hub {
            object: Object {
                vtable: &INPUT,
                hub: std::ptr::null(),
            },
            devices: std::array::from_fn(|index| Device::new(index, one_pad)),
            source: Mutex::new(source),
            one_pad,
            state: Mutex::new(State {
                slots: Default::default(),
                seen_input: [false; PADS],
                callbacks: Vec::new(),
                pending: Vec::new(),
                running: Vec::new(),
                mac: mac::Mac::default(),
                steer_x: 0.0,
                last_steer_us: 0,
                #[cfg(any(windows, test))]
                mapper: mapper::Mapper::default(),
            }),
            returned: Condvar::new(),
        }));
        // SAFETY: just allocated and never freed; nothing else sees it yet.
        unsafe {
            (*hub).object.hub = hub;
            for device in &mut (*hub).devices {
                device.hub = hub;
            }
            &*hub
        }
    }

    /// A hub over the host's input, polled from now on.
    fn start(source: Box<dyn Source>) -> &'static Hub {
        let hub = Hub::new(source, mac::one_pad_from_env());
        hub.state().mac = mac::Mac::from_env();
        hub.poll();
        std::thread::spawn(move || {
            // mac: a panic in one poll (the settings menu's, on 9 Dec 2026) ended this thread, and with it every
            // input the title got; a poll that panics is logged and the next one runs.
            let mut panics = 0u32;
            loop {
                std::thread::sleep(POLL);
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hub.poll())).is_err() {
                    panics += 1;
                    if panics <= 5 {
                        tracing::error!(panics, "input: a poll panicked; input goes on with the next poll");
                    }
                }
            }
        });
        hub
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Reads the host once; device callbacks run on the calling thread.
    fn poll(&self) {
        let (pads, keys, script_keys, mouse, scripted) = {
            let mut source = lock(&self.source);
            let pads: [_; PADS] = std::array::from_fn(|slot| source.pad(slot));
            #[cfg_attr(not(any(windows, test)), expect(unused_mut, reason = "the mouse's buttons are added with a host"))]
            let mut keys = source.keys();
            let script_keys = source.script_keys();
            let mouse = source.mouse_pad();
            #[cfg(any(test, feature = "diagnostics"))]
            let scripted = source.scripted_keys();
            #[cfg(not(any(test, feature = "diagnostics")))]
            let scripted: [KeyState; 0] = [];
            // The mouse's buttons are keys to the menu and the bindings; the title's keyboard gets none of them.
            #[cfg(any(windows, test))]
            {
                let now = source.mouse();
                keys.extend(now.keys().map(|virtual_key| KeyState { virtual_key, ..KeyState::default() }));
                self.state().mapper.mouse = now;
            }
            (pads, keys, script_keys, mouse, scripted)
        };
        // The settings menu's share: while it takes the input
        // The title gets pads at rest and no keys.
        let (pads, mut keys, taken) = menu_input(pads, keys);
        // Native DualSense: touchpad gestures stay out of the map while the menu is open.
        #[cfg(windows)]
        if dualsense::enabled() {
            silica_gpu::dualsense::menu_active(taken);
        }
        if !taken {
            // F11 (VK_F11 = 0x7A) shows or hides the Metal Performance Advisor (from the original project 68b0f32).
            static F11_HELD: AtomicBool = AtomicBool::new(false);
            let f11 = keys.iter().any(|k| k.virtual_key == 0x7A);
            if f11 && !F11_HELD.swap(true, Ordering::AcqRel) {
                silica_gpu::advisor::toggle();
            } else if !f11 {
                F11_HELD.store(false, Ordering::Release);
            }
            if f11 {
                keys.retain(|k| k.virtual_key != 0x7A);
            }
        }
        #[cfg(any(windows, test))]
        if taken {
            self.state().mapper.mouse = mapper::Mouse::default();
        } else if pc_keymap_enabled() {
            // The settings file, changed by hand while the title runs.
            static LOOKED: AtomicU64 = AtomicU64::new(0);
            if now().saturating_sub(LOOKED.load(Ordering::Relaxed)) > 1_000_000 {
                LOOKED.store(now(), Ordering::Relaxed);
                crate::settings::look_at_file();
            }
        }
        let scripted: &[KeyState] = if taken { &[] } else { &scripted };
        let mouse = if taken { PadState::default() } else { mouse };
        let events = self
            .state()
            .poll(&self.devices, self.one_pad, pads, keys, &script_keys, mouse, scripted);
        #[cfg(any(windows, test))]
        self.state().mapper.publish();
        self.deliver(events);
    }

    /// Runs callbacks, never under our lock: they call back into us. One
    /// unregistered since the event was taken does not run, and
    /// `UnregisterCallback` waits for one that runs.
    fn deliver(&self, events: Vec<Event>) {
        let me = std::thread::current().id();
        for e in events {
            let r = e.registration;
            {
                let mut state = self.state();
                if !state.callbacks.iter().any(|c| c.token == r.token) {
                    continue;
                }
                state.running.push((r.token, me));
            }
            (r.callback)(
                r.token,
                r.context as *mut c_void,
                &self.devices[e.device],
                e.timestamp,
                e.current,
                e.previous,
            );
            let mut state = self.state();
            if let Some(i) = state.running.iter().position(|&x| x == (r.token, me)) {
                state.running.swap_remove(i);
            }
            self.returned.notify_all();
        }
    }

    fn index(&self, device: *const Device) -> Option<usize> {
        self.devices.iter().position(|d| std::ptr::eq(d, device))
    }
}

impl State {
    fn poll(
        &mut self,
        devices: &[Device; DEVICES],
        one_pad: bool,
        pads: [Option<PadState>; PADS],
        keys: Vec<KeyState>,
        script_keys: &[u8],
        mouse: PadState,
        scripted: &[KeyState],
    ) -> Vec<Event> {
        let now = now();
        let mut events = std::mem::take(&mut self.pending);
        // A wireless receiver answers for a switched-off pad with an all-zero
        // report; ignore a slot until its current connection reports input.
        let mut pads: [Option<PadState>; PADS] = std::array::from_fn(|slot| {
            let Some(pad) = pads[slot] else {
                self.seen_input[slot] = false;
                return None;
            };
            if pad != PadState::default() {
                self.seen_input[slot] = true;
            }
            self.seen_input[slot].then_some(pad)
        });
        self.mac.dead_zones(&mut pads);
        #[cfg(any(windows, test))]
        for pad in pads.iter_mut().flatten() {
            self.mapper.bumper_yaw(pad, mapper::Place::now());
        }
        if one_pad {
            return self.poll_one_pad(devices, pads, keys, script_keys, mouse, scripted, now, events);
        }
        #[cfg(any(test, feature = "diagnostics"))]
        merge_scripted(&mut pads, scripted);
        #[cfg(not(any(test, feature = "diagnostics")))]
        let _ = (&mut pads, scripted);
        // The keyboard and the mouse play on beside a gamepad: the title listens to one pad only.
        let host = merge_pad(self.keyboard_pad(&keys, script_keys, now), mouse);
        let first = pads.iter_mut().flatten().next();
        let any_pad = first.is_some();
        if let Some(pad) = first {
            *pad = mac::merged(*pad, host);
        }
        for (slot, pad) in pads.into_iter().enumerate() {
            let pad = self.mac.latch(slot, pad, now);
            self.update(devices, slot, pad.map(Value::Pad), now, &mut events);
        }
        let fallback = (!any_pad).then(|| {
            #[cfg(any(test, feature = "diagnostics"))]
            if !scripted.is_empty() {
                return merge_pad(host, fallback(scripted));
            }
            host
        });
        let fallback = self.mac.latch(FALLBACK, fallback, now);
        self.update(
            devices,
            FALLBACK,
            fallback.map(Value::Pad),
            now,
            &mut events,
        );
        self.update(devices, KEYBOARD, Some(Value::Keys(keyboard(keys))), now, &mut events);
        events
    }

    /// macOS port: [`State::poll`] with `SILICA_ONE_PAD` (gameinput_mac.rs):
    /// the host slots stay empty and the keyboard's stand-in, always there,
    /// takes the keys, scripted keys and every host pad.
    fn poll_one_pad(
        &mut self,
        devices: &[Device; DEVICES],
        pads: [Option<PadState>; PADS],
        keys: Vec<KeyState>,
        script_keys: &[u8],
        mouse: PadState,
        scripted: &[KeyState],
        now: u64,
        mut events: Vec<Event>,
    ) -> Vec<Event> {
        for slot in 0..PADS {
            let _ = self.mac.latch(slot, None, now);
            self.update(devices, slot, None, now, &mut events);
        }
        let base = merge_pad(self.keyboard_pad(&keys, script_keys, now), mouse);
        #[cfg(any(test, feature = "diagnostics"))]
        let base = if scripted.is_empty() {
            base
        } else {
            merge_pad(base, fallback(scripted))
        };
        #[cfg(not(any(test, feature = "diagnostics")))]
        let _ = scripted;
        let pad = self
            .mac
            .latch(FALLBACK, Some(mac::one_pad(base, &pads)), now);
        self.update(devices, FALLBACK, pad.map(Value::Pad), now, &mut events);
        self.update(devices, KEYBOARD, Some(Value::Keys(keyboard(keys))), now, &mut events);
        events
    }

    /// The keyboard's stand-in pad: the bound keys (`SILICA_KEYMAP=pc`) for the host's keys, with the steering ramp, and
    /// the old table for the scripted keys among them (`script_keys`), so run scripts mean what they did.
    fn keyboard_pad(&mut self, keys: &[KeyState], script_keys: &[u8], now: u64) -> PadState {
        #[cfg(any(windows, test))]
        if pc_keymap_enabled() {
            return self.bound_pad(keys, script_keys, now, mapper::Place::now());
        }
        let _ = (script_keys, now);
        fallback(keys)
    }

    #[cfg(any(windows, test))]
    fn bound_pad(&mut self, keys: &[KeyState], script_keys: &[u8], now: u64, place: mapper::Place) -> PadState {
        let (scripted, host): (Vec<KeyState>, Vec<KeyState>) =
            keys.iter().partition(|k| script_keys.contains(&k.virtual_key));
        let held: Vec<u8> = host.iter().map(|k| k.virtual_key).collect();
        let mut kb = self.mapper.pad(&held, now, place);
        if steer_ramp_enabled() {
            let dt_s = if self.last_steer_us != 0 {
                (now.saturating_sub(self.last_steer_us) as f32 * 1e-6).clamp(0.001, 0.1)
            } else {
                0.008
            };
            self.steer_x = ramp_steer(self.steer_x, kb.left_x, dt_s);
            kb.left_x = self.steer_x;
        } else {
            self.steer_x = kb.left_x;
        }
        self.last_steer_us = now;
        if scripted.is_empty() {
            kb
        } else {
            merge_pad(kb, fallback(&scripted))
        }
    }

    /// Records a device's state: a reading when it changed, callbacks when
    /// the device came or went.
    fn update(
        &mut self,
        devices: &[Device; DEVICES],
        index: usize,
        value: Option<Value>,
        now: u64,
        events: &mut Vec<Event>,
    ) {
        let slot = &mut self.slots[index];
        let was = slot.connected;
        slot.connected = value.is_some();
        if let Some(value) = value
            && (!was || slot.history.back().is_none_or(|r| r.value != value))
        {
            slot.sequence += 1;
            if slot.history.len() == HISTORY {
                slot.history.pop_front();
            }
            slot.history.push_back(Ref::new(Reading {
                vtable: &READING,
                refs: AtomicU32::new(1),
                device: &devices[index],
                sequence: slot.sequence,
                timestamp: now,
                value,
            }));
        }
        if was != slot.connected {
            tracing::info!(device = index, connected = !was, "input device");
            let (current, previous) = if was {
                (0, STATUS_CONNECTED)
            } else {
                (STATUS_CONNECTED, 0)
            };
            events.extend(
                self.callbacks
                    .iter()
                    .filter(|r| r.matches(devices, index) && r.status & STATUS_CONNECTED != 0)
                    .map(|r| r.event(index, now, current, previous)),
            );
        }
    }
}

#[cfg(windows)]
fn host() -> Box<dyn Source> {
    Box::new(host::Host::default())
}

#[cfg(not(windows))]
fn host() -> Box<dyn Source> {
    struct Nothing;
    impl Source for Nothing {
        fn pad(&mut self, _: usize) -> Option<PadState> {
            None
        }
        fn keys(&mut self) -> Vec<KeyState> {
            // macOS port: the native launcher's keys, none when it gave no hook.
            mac::native_keys()
                .into_iter()
                .map(|(virtual_key, scan_code)| KeyState { scan_code, virtual_key, ..Default::default() })
                .collect()
        }
        fn rumble(&mut self, _: usize, _: u16, _: u16) {}
    }
    Box::new(Nothing)
}

static HUB: LazyLock<&'static Hub> = LazyLock::new(|| Hub::start(host()));

type This = *const Object;
type Out = *mut *const c_void;

/// The DLL's only export (ordinal 1): the input object, static and shared.
pub extern "system" fn GameInputCreate(out: *mut This) -> HRESULT {
    tracing::info!("GameInputCreate");
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes room for a pointer.
    unsafe { out.write(&HUB.object) };
    S_OK
}

fn hub(this: This) -> &'static Hub {
    // SAFETY: `this` is a hub's object; hubs are never freed.
    unsafe { &*(*this).hub }
}

/// Clears a COM out pointer and returns `hr`.
fn fail(out: Out, hr: HRESULT) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a pointer.
        unsafe { out.write(std::ptr::null()) };
    }
    hr
}

/// Gives the title a reference to `reading`, or fails as with none.
fn hand(out: Out, reading: Option<&Ref>) -> HRESULT {
    match reading {
        _ if out.is_null() => E_INVALIDARG,
        Some(reading) => {
            // SAFETY: checked non-null; the title passes room for a pointer.
            unsafe { out.write(reading.share().cast()) };
            S_OK
        }
        None => fail(out, READING_NOT_FOUND),
    }
}

extern "system" fn no_interface(_: *const c_void, _iid: *const c_void, out: Out) -> HRESULT {
    tracing::warn!("input QueryInterface not implemented");
    fail(out, E_NOINTERFACE)
}
/// The input object and devices live as long as the process.
extern "system" fn add_ref(_: *const c_void) -> u32 {
    1
}

extern "system" fn timestamp(_: This) -> u64 {
    now()
}

extern "system" fn current_reading(
    this: This,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    let mut state = hub.state();
    let newest = |i: usize| {
        state.slots[i]
            .history
            .back()
            .filter(|r| r.kind() & kind != 0)
    };
    let found = if device.is_null() {
        (0..DEVICES)
            .filter(|&i| state.slots[i].connected)
            .filter_map(newest)
            .max_by_key(|r| r.timestamp)
    } else {
        match hub.index(device) {
            None => return fail(out, E_INVALIDARG),
            Some(i) if !state.slots[i].connected => return fail(out, DEVICE_DISCONNECTED),
            Some(i) => newest(i),
        }
    };
    tracing::trace!(
        kind = format_args!("{kind:#x}"),
        device = ?hub.index(device),
        sequence = found.map(|r| r.sequence),
        "current reading"
    );
    let handed = found.and_then(|r| hub.index(r.device));
    let hr = hand(out, found);
    if hr == S_OK
        && let Some(index) = handed
    {
        state.mac.handed(index, now());
    }
    hr
}

/// The reading after (`forward`) or before `reference`: on `device`, or with
/// none given on any device, in time order (ties by device, then sequence).
fn relative(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
    forward: bool,
) -> HRESULT {
    if reference.is_null() {
        return fail(out, E_INVALIDARG);
    }
    let hub = hub(this);
    // SAFETY: a reading we handed out and the title still holds.
    let reference = unsafe { &*reference };
    let Some(index) = hub.index(reference.device) else {
        return fail(out, E_INVALIDARG);
    };
    if !device.is_null() && !std::ptr::eq(device, reference.device) {
        return fail(out, E_INVALIDARG);
    }
    let state = hub.state();
    if state.slots[index]
        .history
        .front()
        .is_none_or(|oldest| reference.sequence < oldest.sequence)
    {
        return fail(out, REFERENCE_TOO_OLD);
    }
    // On one device this order is its sequence order.
    let at = (reference.timestamp, index, reference.sequence);
    let devices = if device.is_null() {
        0..DEVICES
    } else {
        index..index + 1
    };
    let candidates = devices
        .flat_map(|i| {
            let history = &state.slots[i].history;
            history
                .iter()
                .map(move |r| ((r.timestamp, i, r.sequence), r))
        })
        .filter(|(_, r)| r.kind() & kind != 0);
    let found = if forward {
        candidates
            .filter(|(key, _)| *key > at)
            .min_by_key(|(key, _)| *key)
    } else {
        candidates
            .filter(|(key, _)| *key < at)
            .max_by_key(|(key, _)| *key)
    };
    hand(out, found.map(|(_, r)| r))
}
extern "system" fn next_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, true)
}
extern "system" fn previous_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, false)
}
/// The device's reading at `time`, among those still kept.
extern "system" fn temporal_reading(
    this: This,
    time: u64,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    let Some(index) = hub.index(device) else {
        return fail(out, E_INVALIDARG);
    };
    let mut state = hub.state();
    let history = &state.slots[index].history;
    let reads_latest = history.back().is_some_and(|r| r.timestamp <= time);
    let hr = hand(out, history.iter().rev().find(|r| r.timestamp <= time));
    // Reading an older snapshot does not acknowledge the pending latch.
    if hr == S_OK && reads_latest {
        state.mac.handed(index, now());
    }
    hr
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn token(out: *mut u64) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)) };
    }
    S_OK
}

// shortcut: reading callbacks never run; the title registers none
// (it polls).
extern "system" fn register_reading(
    _: This,
    _device: *const c_void,
    _kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    tracing::warn!("input reading callbacks are never called");
    token(out)
}

/// Device callbacks run on our poll thread when a device comes or goes.
/// Enumeration reports the devices already there: blocking on the caller's
/// thread before we return (the title registers holding a lock its callback
/// takes again), asynchronous on the next poll.
extern "system" fn register_device(
    this: This,
    device: *const Device,
    kind: u32,
    status: u32,
    enumeration: u32,
    context: *mut c_void,
    callback: Option<DeviceCallback>,
    out: *mut u64,
) -> HRESULT {
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let hub = hub(this);
    let registration = Registration {
        token: NEXT_TOKEN.fetch_add(1, Ordering::Relaxed),
        device: device as usize,
        kind,
        status,
        context: context as usize,
        callback,
    };
    let mut found = Vec::new();
    {
        let mut state = hub.state();
        if enumeration != 0 && status & STATUS_CONNECTED != 0 {
            let now = now();
            found = (0..DEVICES)
                .filter(|&i| state.slots[i].connected && registration.matches(&hub.devices, i))
                .map(|i| registration.event(i, now, STATUS_CONNECTED, 0))
                .collect();
        }
        tracing::info!(
            kind = format_args!("{kind:#x}"),
            enumeration,
            devices = found.len(),
            "input device callback"
        );
        state.callbacks.push(registration);
        if enumeration == ASYNC_ENUMERATION {
            state.pending.append(&mut found);
        }
    }
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(registration.token) };
    }
    hub.deliver(found);
    S_OK
}
/// Guide button and keyboard layout callbacks: neither ever changes here.
extern "system" fn register_other(
    _: This,
    _device: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    token(out)
}

fn forget(this: This, token: u64) {
    let mut state = hub(this).state();
    state.callbacks.retain(|r| r.token != token);
    state.pending.retain(|e| e.registration.token != token);
}
extern "system" fn stop_callback(this: This, token: u64) {
    forget(this, token);
}
/// Stops the callback, then waits up to `timeout` µs for a call of it that
/// is running; false on time-out, or from inside that callback (it cannot
/// wait for itself), as documented. Either way it is never called again.
extern "system" fn unregister_callback(this: This, token: u64, timeout: u64) -> bool {
    forget(this, token);
    let hub = hub(this);
    let me = std::thread::current().id();
    let deadline = Instant::now().checked_add(Duration::from_micros(timeout));
    let mut state = hub.state();
    loop {
        let running = state.running.iter().filter(|r| r.0 == token);
        if running.clone().any(|r| r.1 == me) {
            return false;
        }
        if running.count() == 0 {
            return true;
        }
        state = match deadline {
            None => hub
                .returned
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner),
            Some(deadline) => {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let waited = hub.returned.wait_timeout(state, left);
                waited.unwrap_or_else(PoisonError::into_inner).0
            }
        };
    }
}

/// Dispatcher and aggregate device: no title of ours asks for them.
extern "system" fn create_dispatcher(_: This, out: Out) -> HRESULT {
    tracing::warn!("input dispatcher not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn create_aggregate(_: This, _kind: u32, out: Out) -> HRESULT {
    tracing::warn!("aggregate input device not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn find_by_id(this: This, id: *const [u8; 32], out: Out) -> HRESULT {
    if id.is_null() || out.is_null() {
        return fail(out, E_INVALIDARG);
    }
    // SAFETY: checked non-null; the title passes a device id.
    let id = unsafe { &*id };
    match hub(this).devices.iter().find(|d| d.info.id == *id) {
        Some(device) => {
            // SAFETY: checked non-null.
            unsafe { out.write((device as *const Device).cast()) };
            S_OK
        }
        None => fail(out, DEVICE_NOT_FOUND),
    }
}
/// Lookup by object, platform handle or platform string: our devices have
/// none of these.
extern "system" fn find_device(_: This, _value: *const c_void, out: Out) -> HRESULT {
    fail(out, DEVICE_NOT_FOUND)
}
extern "system" fn enable_oem_device(
    _: This,
    _vendor: u16,
    _product: u16,
    _interface: u8,
    _collection: u8,
) -> HRESULT {
    S_OK
}
extern "system" fn set_focus_policy(_: This, _policy: u32) {}

static INPUT: Table<22> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    timestamp as *const (),           // 0x18
    current_reading as *const (),     // 0x20
    next_reading as *const (),        // 0x28
    previous_reading as *const (),    // 0x30
    temporal_reading as *const (),    // 0x38
    register_reading as *const (),    // 0x40
    register_device as *const (),     // 0x48
    register_other as *const (),      // 0x50 guide button
    register_other as *const (),      // 0x58 keyboard layout
    stop_callback as *const (),       // 0x60
    unregister_callback as *const (), // 0x68
    create_dispatcher as *const (),   // 0x70
    create_aggregate as *const (),    // 0x78
    find_by_id as *const (),          // 0x80
    find_device as *const (),         // 0x88 by object
    find_device as *const (),         // 0x90 by platform handle
    find_device as *const (),         // 0x98 by platform string
    enable_oem_device as *const (),   // 0xa0
    set_focus_policy as *const (),    // 0xa8
]);

extern "system" fn device_info(this: *const Device) -> *const DeviceInfo {
    // SAFETY: one of our devices.
    unsafe { &(*this).info }
}
extern "system" fn device_status(this: *const Device) -> u32 {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.hub().state().slots[device.index].connected {
        STATUS_CONNECTED
    } else {
        0
    }
}
// shortcut: trigger motors are dropped (XInput has none). The host API that
// drives them without a redistributable is Windows.Gaming.Input (WinRT
// `Gamepad.Vibration`), which needs WinRT bindings this crate lacks outside
// diagnostics builds; the title sends trigger levels in slot 0x50.
extern "system" fn set_rumble(this: *const Device, params: *const [f32; 4]) {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    // macOS port: the one pad is every host pad (`SILICA_ONE_PAD`).
    let one_pad = device.hub().one_pad && device.index == FALLBACK;
    if device.index >= PADS && !one_pad {
        return;
    }
    let [low, high, left_trigger, right_trigger] = if params.is_null() {
        [0.0; 4]
    } else {
        // SAFETY: checked non-null; four motor levels.
        unsafe { *params }
    };
    // DualSense port: the trigger levels become adaptive-trigger vibration.
    if playstation::enabled() {
        playstation::set_levels(left_trigger, right_trigger);
    }
    let speed = |level: f32| (level.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    // Native DualSense: the first pad's motors and trigger levels go to it, never to Wine's duplicate.
    #[cfg(windows)]
    {
        let native = dualsense::connection();
        if native != 0 && (device.index == 0 || one_pad) {
            if dualsense::feedback_enabled() {
                silica_gpu::dualsense::feedback(
                    native,
                    [speed(low), speed(high), speed(left_trigger), speed(right_trigger)],
                );
            }
            return;
        }
    }
    // The host pads the one pad takes in (asking the host again here would
    // move the pad watchdog's and watch's counts).
    let hosts = if one_pad {
        device.hub().state().seen_input
    } else {
        [false; PADS]
    };
    let mut source = lock(&device.hub().source);
    if one_pad {
        for slot in (0..PADS).filter(|&slot| hosts[slot]) {
            source.rumble(slot, speed(low), speed(high));
        }
    } else {
        source.rumble(device.index, speed(low), speed(high));
    }
}
extern "system" fn unsupported<const SLOT: usize>(_: *const c_void) -> HRESULT {
    tracing::warn!(
        slot = format_args!("{SLOT:#x}"),
        "input device method not implemented"
    );
    E_NOTIMPL
}

static DEVICE: Table<21> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    device_info as *const (),         // 0x18
    device_status as *const (),       // 0x20
    unsupported::<0x28> as *const (), // battery
    unsupported::<0x30> as *const (), // force feedback
    unsupported::<0x38> as *const (), //
    unsupported::<0x40> as *const (), //
    unsupported::<0x48> as *const (), // haptics
    set_rumble as *const (),          // 0x50
    unsupported::<0x58> as *const (), // input synchronization
    unsupported::<0x60> as *const (), //
    unsupported::<0x68> as *const (), // power off
    unsupported::<0x70> as *const (), // raw device access
    unsupported::<0x78> as *const (), //
    unsupported::<0x80> as *const (), //
    unsupported::<0x88> as *const (), //
    unsupported::<0x90> as *const (), //
    unsupported::<0x98> as *const (), //
    unsupported::<0xa0> as *const (), //
]);

fn reading<'a>(this: *const Reading) -> &'a Reading {
    // SAFETY: a reading we handed out and the title still holds.
    unsafe { &*this }
}
extern "system" fn reading_add_ref(this: *const Reading) -> u32 {
    reading(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}
extern "system" fn reading_release(this: *const Reading) -> u32 {
    let left = reading(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference is gone; `Ref::new` boxed it.
        drop(unsafe { Box::from_raw(this.cast_mut()) });
    }
    left
}
extern "system" fn input_kind(this: *const Reading) -> u32 {
    reading(this).kind()
}
extern "system" fn sequence_number(this: *const Reading, kind: u32) -> u64 {
    let reading = reading(this);
    if reading.kind() & kind != 0 {
        reading.sequence
    } else {
        0
    }
}
extern "system" fn reading_timestamp(this: *const Reading) -> u64 {
    reading(this).timestamp
}
extern "system" fn reading_device(this: *const Reading, out: *mut *const Device) {
    if !out.is_null() {
        // SAFETY: checked non-null; devices need no reference.
        unsafe { out.write(reading(this).device) };
    }
}
extern "system" fn key_count(this: *const Reading) -> u32 {
    match &reading(this).value {
        Value::Keys(keys) => keys.len() as u32,
        Value::Pad(_) => 0,
    }
}
extern "system" fn key_state(this: *const Reading, count: u32, out: *mut KeyState) -> u32 {
    let Value::Keys(keys) = &reading(this).value else {
        return 0;
    };
    if out.is_null() {
        return 0;
    }
    let n = keys.len().min(count as usize);
    // SAFETY: the title passes room for `count` keys.
    unsafe { std::ptr::copy_nonoverlapping(keys.as_ptr(), out, n) };
    n as u32
}
extern "system" fn gamepad_state(this: *const Reading, out: *mut PadState) -> bool {
    match &reading(this).value {
        Value::Pad(state) if !out.is_null() => {
            // SAFETY: checked non-null.
            unsafe { out.write(*state) };
            true
        }
        _ => false,
    }
}
/// Kinds our devices do not have: no count, no state.
extern "system" fn nothing(_: *const c_void) -> usize {
    0
}

static READING: Table<25> = Table([
    no_interface as *const (),      // 0x00
    reading_add_ref as *const (),   // 0x08
    reading_release as *const (),   // 0x10
    input_kind as *const (),        // 0x18
    sequence_number as *const (),   // 0x20
    reading_timestamp as *const (), // 0x28
    reading_device as *const (),    // 0x30
    nothing as *const (),           // 0x38 raw report
    nothing as *const (),           // 0x40 controller axes, buttons, switches
    nothing as *const (),           // 0x48
    nothing as *const (),           // 0x50
    nothing as *const (),           // 0x58
    nothing as *const (),           // 0x60
    nothing as *const (),           // 0x68
    key_count as *const (),         // 0x70
    key_state as *const (),         // 0x78
    nothing as *const (),           // 0x80 mouse
    nothing as *const (),           // 0x88 touch
    nothing as *const (),           // 0x90
    nothing as *const (),           // 0x98 motion
    nothing as *const (),           // 0xa0 arcade stick
    nothing as *const (),           // 0xa8 flight stick
    gamepad_state as *const (),     // 0xb0
    nothing as *const (),           // 0xb8 racing wheel
    nothing as *const (),           // 0xc0 UI navigation
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "gameinput",
        dlls: &["gameinput.dll"],
        // Titles import it by ordinal only.
        exports: vec![HleExport {
            name: "#1",
            address: GameInputCreate as *const () as usize,
        }],
    }
}

#[cfg(any(windows, test))]
type PolledSlot = Option<Option<(PadState, u32)>>;
#[cfg(any(windows, test))]
type RumblePending = [Option<(u16, u16)>; PADS];

/// Shared state between the title thread and background XInput poller/rumble
/// workers so `XInputGetState` and `XInputSetState` never block the title thread.
#[cfg(any(windows, test))]
struct XInputShared {
    /// `None`: not polled yet; `Some(None)`: empty slot; `Some(Some(_))`: connected.
    slots: Mutex<[PolledSlot; PADS]>,
    may_ask: std::sync::atomic::AtomicBool,
    rumble: (Mutex<RumblePending>, std::sync::Condvar),
}

#[cfg(any(windows, test))]
impl XInputShared {
    fn new() -> Self {
        Self {
            slots: Mutex::new([None; PADS]),
            may_ask: std::sync::atomic::AtomicBool::new(true),
            rumble: (Mutex::new([None; PADS]), std::sync::Condvar::new()),
        }
    }

    fn set_may_ask(&self, allowed: bool) {
        let was = self.may_ask.swap(allowed, Ordering::AcqRel);
        if allowed && !was {
            self.rumble.1.notify_one();
        }
    }

    #[cfg(any(windows, test))]
    fn may_ask(&self) -> bool {
        self.may_ask.load(Ordering::Acquire)
    }

    fn update_slots(&self, snap: &[Option<Option<(PadState, u32)>>; PADS], updated: &[bool; PADS]) {
        let mut guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        for slot in 0..PADS {
            if updated[slot] {
                guard[slot] = snap[slot];
            }
        }
    }

    fn slot(&self, slot: usize) -> Option<Option<(PadState, u32)>> {
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(slot)
            .copied()
            .flatten()
    }

    fn set_rumble(&self, slot: usize, low: u16, high: u16) {
        if slot >= PADS {
            return;
        }
        let (lock, cv) = &self.rumble;
        let mut pending = lock.lock().unwrap_or_else(|e| e.into_inner());
        pending[slot] = Some((low, high));
        cv.notify_one();
    }

    #[cfg(test)]
    fn take_pending_rumble(&self) -> Option<(usize, u16, u16)> {
        if !self.may_ask() {
            return None;
        }
        let mut pending = self.rumble.0.lock().unwrap_or_else(|e| e.into_inner());
        for (slot, entry) in pending.iter_mut().enumerate() {
            if let Some((low, high)) = entry.take() {
                return Some((slot, low, high));
            }
        }
        None
    }
}

/// Host input: XInput pads, the keyboard while our process has focus.
#[cfg(windows)]
mod host {
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW,
    };
    use windows_sys::Win32::UI::Input::XboxController::{
        XINPUT_GAMEPAD, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_BACK,
        XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT,
        XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_LEFT_THUMB,
        XINPUT_GAMEPAD_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_THUMB, XINPUT_GAMEPAD_START,
        XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y, XINPUT_STATE, XINPUT_VIBRATION, XInputGetState,
        XInputSetState,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, SetCursorPos,
    };

    use super::*;

    /// Asking XInput about an empty slot is slow; look again this often.
    const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(1);
    const POLL_INTERVAL: Duration = Duration::from_millis(4);

    /// `SILICA_XINPUT_ASYNC` (on by default; `0` restores synchronous
    /// title-thread XInput polling and rumble).
    fn async_xinput_on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var("SILICA_XINPUT_ASYNC").as_deref() != Ok("0"))
    }

    /// Whether host XInput pads are enabled (`SILICA_HOST_PADS!=0`).
    fn host_pads_enabled() -> bool {
        // macOS port: `SILICA_HOST_PADS=0` leaves every XInput slot empty, so
        // only the keyboard's stand-in pad exists (bench runs: a controller
        // waking over Bluetooth took over from the scripted keys and paused
        // The title, queue89 29 Nov).
        static HOST_PADS: OnceLock<bool> = OnceLock::new();
        *HOST_PADS.get_or_init(|| std::env::var("SILICA_HOST_PADS").as_deref() != Ok("0"))
    }

    struct AsyncXInput {
        shared: Arc<XInputShared>,
    }

    impl AsyncXInput {
        fn get() -> &'static Self {
            static INSTANCE: OnceLock<AsyncXInput> = OnceLock::new();
            INSTANCE.get_or_init(Self::start)
        }

        fn start() -> Self {
            let shared = Arc::new(XInputShared::new());

            let poll_shared = Arc::clone(&shared);
            let _ = std::thread::Builder::new()
                .name("xinput poller".into())
                .spawn(move || {
                    let mut empty_until: [Option<Instant>; PADS] = [None; PADS];
                    loop {
                        if !poll_shared.may_ask() {
                            std::thread::sleep(POLL_INTERVAL);
                            continue;
                        }
                        let now = Instant::now();
                        let mut snap: [Option<Option<(PadState, u32)>>; PADS] = [None; PADS];
                        let mut updated = [false; PADS];
                        for slot in 0..PADS {
                            if !poll_shared.may_ask() {
                                break;
                            }
                            if empty_until[slot].is_some_and(|u| now < u) {
                                continue;
                            }
                            let mut state = XINPUT_STATE::default();
                            // SAFETY: room for the state.
                            if unsafe { XInputGetState(slot as u32, &mut state) } != 0 {
                                empty_until[slot] = Some(Instant::now() + EMPTY_SLOT_RECHECK);
                                snap[slot] = Some(None);
                            } else {
                                empty_until[slot] = None;
                                snap[slot] = Some(Some((
                                    convert(&state.Gamepad),
                                    state.dwPacketNumber,
                                )));
                            }
                            updated[slot] = true;
                        }
                        if updated.iter().any(|&u| u) {
                            poll_shared.update_slots(&snap, &updated);
                        }
                        std::thread::sleep(POLL_INTERVAL);
                    }
                });

            let rumble_shared = Arc::clone(&shared);
            let _ = std::thread::Builder::new()
                .name("xinput rumble".into())
                .spawn(move || {
                    let (lock, cv) = &rumble_shared.rumble;
                    loop {
                        let next = {
                            let mut pending = lock.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                if rumble_shared.may_ask() {
                                    let mut found = None;
                                    for (slot, entry) in pending.iter_mut().enumerate() {
                                        if let Some((low, high)) = entry.take() {
                                            found = Some((slot, low, high));
                                            break;
                                        }
                                    }
                                    if let Some(work) = found {
                                        break work;
                                    }
                                }
                                pending = cv.wait(pending).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        let (slot, low, high) = next;
                        let speeds = XINPUT_VIBRATION {
                            wLeftMotorSpeed: low,
                            wRightMotorSpeed: high,
                        };
                        // SAFETY: a valid vibration; an empty slot just fails.
                        unsafe { XInputSetState(slot as u32, &speeds) };
                    }
                });

            Self { shared }
        }
    }

    const BUTTONS: [(u16, u32); 14] = [
        (XINPUT_GAMEPAD_START, MENU),
        (XINPUT_GAMEPAD_BACK, VIEW),
        (XINPUT_GAMEPAD_A, A),
        (XINPUT_GAMEPAD_B, B),
        (XINPUT_GAMEPAD_X, X),
        (XINPUT_GAMEPAD_Y, Y),
        (XINPUT_GAMEPAD_DPAD_UP, UP),
        (XINPUT_GAMEPAD_DPAD_DOWN, DOWN),
        (XINPUT_GAMEPAD_DPAD_LEFT, LEFT),
        (XINPUT_GAMEPAD_DPAD_RIGHT, RIGHT),
        (XINPUT_GAMEPAD_LEFT_SHOULDER, LEFT_SHOULDER),
        (XINPUT_GAMEPAD_RIGHT_SHOULDER, RIGHT_SHOULDER),
        (XINPUT_GAMEPAD_LEFT_THUMB, LEFT_STICK),
        (XINPUT_GAMEPAD_RIGHT_THUMB, RIGHT_STICK),
    ];

    /// Raw values, no dead zone: titles apply their own.
    pub(super) fn convert(pad: &XINPUT_GAMEPAD) -> PadState {
        let stick = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
        PadState {
            buttons: BUTTONS
                .iter()
                .filter(|(host, _)| pad.wButtons & host != 0)
                .fold(0, |all, (_, bit)| all | bit),
            left_trigger: f32::from(pad.bLeftTrigger) / 255.0,
            right_trigger: f32::from(pad.bRightTrigger) / 255.0,
            left_x: stick(pad.sThumbLX),
            left_y: stick(pad.sThumbLY),
            right_x: stick(pad.sThumbRX),
            right_y: stick(pad.sThumbRY),
        }
    }

    /// The trackpad's pressure throttle (`SILICA_TRACKPAD_PRESSURE`, original Mac work; the bridge's half is in
    /// `tools/macos/metal-bridge.sh`, `install_mouse_monitor_main`): while the player drives (`vehicle_seat`, the
    /// driver's or pilot's seat), a click's Force Touch pressure sets how far its trigger is pressed, through
    /// [`PressureCurve`]: the left button (RT, the throttle) and the two-finger click (the right button, LT, the
    /// brake) when macOS sends pressure for it. With `SILICA_TRACKPAD_DOUBLE_BRAKE` (on with the pressure unless
    /// `0`): a one-finger click that starts within `SILICA_TRACKPAD_DOUBLE_MS` (default 350) of the last one's
    /// release, a double click held, is the brake (LT) instead, with the same curve. On foot, in a passenger seat,
    /// with a plain mouse (its click has no pressure device) or on a build whose seat is not known, a click is a
    /// full press as before. `SILICA_TRACKPAD_PRESSURE=always` drops the driving condition.
    /// Each press is logged (`trackpad press`), and while one is held a line every 100 ms that its trigger
    /// moved (`trackpad pressure`), so a drive can be read afterwards.
    #[derive(Default)]
    struct Pressure {
        /// The press held now: when it started (poll clock), and whether it is the brake (a double click).
        since: Option<Instant>,
        brake: bool,
        /// The last left-button release, for the double click.
        left_up: Option<Instant>,
        left_was: bool,
        // This press's figures, for its log line.
        peak_pressure: f64,
        peak_trigger: f32,
        peak_stage: u32,
        events: bool,
        device: bool,
        driving: bool,
        last_log: Option<Instant>,
        last_logged: f32,
        presses: u64,
    }

    use super::controls::{double_brake_ms, pressure_curve, pressure_mode};

    /// A press waits this long for its first pressure event before it counts as a full press (a pressure device
    /// that sent none).
    const PRESSURE_WAIT: Duration = Duration::from_millis(150);

    impl Pressure {
        /// The triggers `(right, left)` for the buttons `buttons` (bit 0 left, 1 right) of a poll.
        fn triggers(&mut self, m: &silica_gpu::MetalMouse) -> (f32, f32) {
            let left = m.buttons & 1 != 0;
            let right = m.buttons & 2 != 0;
            let now = Instant::now();
            let mode = pressure_mode();
            // The double click: a left press that starts soon after the last left release.
            let left_starts = left && !self.left_was;
            if self.left_was && !left {
                self.left_up = Some(now);
            }
            self.left_was = left;
            if mode == 0 {
                return (f32::from(u8::from(left)), f32::from(u8::from(right)));
            }
            if !left && !right {
                self.end(now);
                return (0.0, 0.0);
            }
            let driving = mode == 2
                || matches!(
                    crate::vehicle_seat::seat(),
                    crate::vehicle_seat::Seat::Driver | crate::vehicle_seat::Seat::AircraftPilot
                );
            if self.since.is_none() {
                let ms = double_brake_ms();
                self.brake = left_starts
                    && !right
                    && driving
                    && ms != 0
                    && self.left_up.is_some_and(|up| now.duration_since(up) <= Duration::from_millis(ms));
                self.since = Some(now);
                self.peak_pressure = 0.0;
                self.peak_trigger = 0.0;
                self.peak_stage = 0;
                self.events = false;
                self.device = m.pressure_device;
                self.driving = driving;
                self.last_log = None;
                self.last_logged = -1.0;
                self.presses += 1;
            }
            let since = self.since.unwrap_or(now);
            let curve = pressure_curve();
            let value = if !driving || !m.pressure_device {
                1.0
            } else if let Some((pressure, stage)) = m.pressure {
                self.events = true;
                self.peak_pressure = self.peak_pressure.max(pressure);
                self.peak_stage = self.peak_stage.max(stage);
                curve.trigger(pressure, stage)
            } else if now.duration_since(since) < PRESSURE_WAIT {
                curve.min
            } else {
                1.0
            };
            self.peak_trigger = self.peak_trigger.max(value);
            if self.device
                && driving
                && (value - self.last_logged).abs() >= 0.02
                && self.last_log.is_none_or(|at| now.duration_since(at) >= Duration::from_millis(100))
            {
                tracing::info!(
                    press = self.presses,
                    ms = now.duration_since(since).as_millis() as u64,
                    pressure = m.pressure.map(|(p, _)| (p * 1000.0).round() / 1000.0),
                    stage = m.pressure.map(|(_, s)| s),
                    trigger = (value * 1000.0).round() / 1000.0,
                    brake = self.brake || (right && !left),
                    "trackpad pressure"
                );
                self.last_log = Some(now);
                self.last_logged = value;
            }
            if self.brake {
                (0.0, value)
            } else {
                (if left { value } else { 0.0 }, if right { value } else { 0.0 })
            }
        }

        fn end(&mut self, now: Instant) {
            let Some(since) = self.since.take() else {
                return;
            };
            tracing::info!(
                press = self.presses,
                ms = now.duration_since(since).as_millis() as u64,
                brake = self.brake,
                driving = self.driving,
                pressure_device = self.device,
                pressure_events = self.events,
                peak_pressure = (self.peak_pressure * 1000.0).round() / 1000.0,
                peak_stage = self.peak_stage,
                peak_trigger = (self.peak_trigger * 1000.0).round() / 1000.0,
                "trackpad press"
            );
            self.brake = false;
        }
    }

    #[derive(Default)]
    struct MousePad {
        locked: bool,
        toggle_held: bool,
        last_pos: Option<(i32, i32)>,
        wheel: u32,
        last_wheel: u32,
        /// Smoothed mouse velocity in px/sec (25 ms EMA) so 8 ms polls never
        /// discard mouse motion between lower-FPS game frames.
        vx: f64,
        vy: f64,
        last_poll: Option<Instant>,
        pressure: Pressure,
        was_captured: bool,
        /// The mouse for the bound keys (`mapper`), of the last poll.
        now: super::mapper::Mouse,
    }

    impl MousePad {
        /// `SILICA_MOUSE_PAD` (on unless 0): mouse look and buttons on the
        /// keyboard's stand-in pad.
        fn enabled() -> bool {
            static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *ON.get_or_init(|| {
                let on = !std::env::var("SILICA_MOUSE_PAD")
                    .is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false"));
                if on {
                    tracing::info!(
                        sens = Self::sensitivity(),
                        deadzone = Self::deadzone(),
                        keymap = if pc_keymap_enabled() { "pc" } else { "legacy" },
                        "mouse-to-gamepad look enabled (SILICA_MOUSE_PAD): click game window to capture cursor, LMB=RT, RMB=LT, MMB=R3, Scroll=LB/RB, F8 or Option+Esc releases"
                    );
                }
                on
            })
        }

        fn sensitivity() -> f64 {
            static SENS: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
            *SENS.get_or_init(|| {
                std::env::var("SILICA_MOUSE_SENS")
                    .ok()
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| {
                        // Support legacy tiny values (e.g. 0.025) as relative multiplier around 0.025.
                        if v < 0.1 {
                            (v / 0.025).clamp(0.1, 8.0)
                        } else {
                            v.clamp(0.1, 8.0)
                        }
                    })
                    .unwrap_or(1.0)
            })
        }

        fn deadzone() -> f64 {
            static DZ: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
            *DZ.get_or_init(|| {
                std::env::var("SILICA_MOUSE_DEADZONE")
                    .ok()
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .map(|v| v.clamp(0.0, 0.45))
                    .unwrap_or(DEFAULT_MOUSE_DEADZONE)
            })
        }

        fn step_velocity(&mut self, dx: f64, dy: f64) -> (f32, f32) {
            let now = Instant::now();
            let dt = self
                .last_poll
                .map_or(0.008, |prev| now.duration_since(prev).as_secs_f64().clamp(0.001, 0.1));
            self.last_poll = Some(now);
            let inst_vx = dx / dt;
            let inst_vy = dy / dt;
            // 25 ms exponential smoothing time constant: keeps mouse motion
            // continuous across 8 ms host polls and 20-60 FPS game frames.
            let alpha = 1.0 - (-dt / 0.025).exp();
            self.vx = self.vx * (1.0 - alpha) + inst_vx * alpha;
            self.vy = self.vy * (1.0 - alpha) + inst_vy * alpha;
            if self.vx.hypot(self.vy) < 2.0 {
                self.vx = 0.0;
                self.vy = 0.0;
            }
            mouse_velocity_stick(self.vx, self.vy, super::controls::mouse_speed(Self::sensitivity()), Self::deadzone())
        }

        fn reset_velocity(&mut self) {
            self.vx = 0.0;
            self.vy = 0.0;
            self.last_poll = None;
        }

        fn poll(&mut self) -> PadState {
            if !Self::enabled() {
                return PadState::default();
            }
            // Prefer native macOS AppKit relative mouse deltas + click-to-capture
            // + scroll wheel via the Metal bridge when active.
            self.now = super::mapper::Mouse::default();
            if let Some(m) = silica_gpu::metal_poll_mouse() {
                if m.captured != self.was_captured {
                    self.was_captured = m.captured;
                    tracing::info!(captured = m.captured, "mouse look: cursor capture");
                }
                if !m.captured {
                    self.wheel = 0;
                    self.last_wheel = 0;
                    self.reset_velocity();
                    let _ = self.pressure.triggers(&silica_gpu::MetalMouse::default());
                    return PadState::default();
                }
                if pc_keymap_enabled() {
                    let (left, right) = self.pressure.triggers(&m);
                    self.now = super::mapper::Mouse {
                        dx: m.dx,
                        dy: m.dy,
                        scroll: m.scroll_y,
                        left,
                        right,
                        buttons: m.buttons,
                        captured: true,
                        speed: Self::sensitivity(),
                        deadzone: Self::deadzone(),
                    };
                    return PadState::default();
                }
                let (right_x, right_y) = self.step_velocity(m.dx, m.dy);
                let mut btns = scroll_pulse(m.scroll_y, &mut self.wheel, &mut self.last_wheel);
                if m.buttons & 4 != 0 {
                    btns |= RIGHT_STICK; // MMB -> R3 (look behind / zoom)
                }
                let (right_trigger, left_trigger) = self.pressure.triggers(&m);
                return PadState {
                    buttons: btns,
                    right_trigger, // LMB -> RT
                    left_trigger,  // RMB -> LT
                    right_x,
                    right_y,
                    ..Default::default()
                };
            }
            // mac: under the Metal backend the bridge is the mouse's only source (before its window's monitor
            // is in, nothing); the Win32 cursor below is for the D3D12 host.
            if std::env::var("SILICA_GPU").is_ok_and(|v| v.eq_ignore_ascii_case("metal")) {
                return PadState::default();
            }
            let Some(hwnd) = focused_window() else {
                self.locked = false;
                self.toggle_held = false;
                self.last_pos = None;
                self.reset_velocity();
                return PadState::default();
            };
            let mut rect = RECT::default();
            let mut tl = POINT { x: 0, y: 0 };
            let mut br = POINT { x: 0, y: 0 };
            let mut pt = POINT { x: 0, y: 0 };
            // SAFETY: plain Win32 window/cursor queries on valid pointers.
            let ok = unsafe {
                if GetClientRect(hwnd, &mut rect) == 0 {
                    false
                } else {
                    br.x = rect.right;
                    br.y = rect.bottom;
                    ClientToScreen(hwnd, &mut tl) != 0
                        && ClientToScreen(hwnd, &mut br) != 0
                        && GetCursorPos(&mut pt) != 0
                }
            };
            if !ok || br.x <= tl.x || br.y <= tl.y {
                self.last_pos = None;
                return PadState::default();
            }
            let in_client = pt.x >= tl.x && pt.x < br.x && pt.y >= tl.y && pt.y < br.y;
            let cx = tl.x + (br.x - tl.x) / 2;
            let cy = tl.y + (br.y - tl.y) / 2;

            // SAFETY: plain key-state queries.
            let key_down = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
            let f8 = key_down(0x77); // VK_F8
            let mbtn = in_client && key_down(0x04); // VK_MBUTTON
            let esc = key_down(0x1B); // VK_ESCAPE

            let toggle_now = f8 || mbtn;
            if toggle_now && !self.toggle_held {
                self.locked = !self.locked;
                if self.locked {
                    // SAFETY: centers cursor inside our focused client area.
                    unsafe { SetCursorPos(cx, cy) };
                    self.last_pos = Some((cx, cy));
                } else {
                    self.last_pos = None;
                }
            }
            self.toggle_held = toggle_now;
            if esc && self.locked {
                self.locked = false;
                self.last_pos = None;
            }

            let (dx, dy) = if self.locked {
                let d = (pt.x - cx, pt.y - cy);
                if d != (0, 0) {
                    // SAFETY: re-centers cursor for continuous 360-degree look.
                    unsafe { SetCursorPos(cx, cy) };
                }
                self.last_pos = Some((cx, cy));
                d
            } else if in_client {
                let d = self
                    .last_pos
                    .map_or((0, 0), |(lx, ly)| (pt.x - lx, pt.y - ly));
                self.last_pos = Some((pt.x, pt.y));
                d
            } else {
                self.last_pos = None;
                self.reset_velocity();
                return PadState::default();
            };

            let (right_x, right_y) = self.step_velocity(f64::from(dx), f64::from(dy));
            let right_trigger = if key_down(0x01) { 1.0 } else { 0.0 }; // VK_LBUTTON -> RT
            let left_trigger = if key_down(0x02) { 1.0 } else { 0.0 }; // VK_RBUTTON -> LT
            PadState {
                left_trigger,
                right_trigger,
                right_x,
                right_y,
                ..Default::default()
            }
        }
    }

    /// DualSense port: the PlayStation HID pad (its connection id) in each
    /// slot, `u64::MAX` for none; rumble for that slot goes to it.
    static PS_SLOT_IDS: [std::sync::atomic::AtomicU64; PADS] =
        [const { std::sync::atomic::AtomicU64::new(u64::MAX) }; PADS];

    #[derive(Default)]
    pub(super) struct Host {
        /// DualSense port: the open PlayStation pads' latest states, read
        /// once per poll (at slot 0).
        ps_cache: Vec<(u64, PadState)>,
        /// DualSense port: which slots XInput had a pad in at the last poll.
        xinput_slot: [bool; PADS],
        empty_until: [Option<Instant>; PADS],
        /// Native DualSense (`SILICA_DUALSENSE=1`): while connected it owns every slot.
        native: super::dualsense::NativePad,
        /// macOS port: `SILICA_INPUT_REFOCUS`.
        refocus: super::mac::Refocus,
        /// macOS port: `SILICA_INPUT_WATCH`.
        watch: super::mac::Watch,
        /// macOS port: `SILICA_PAD_REARM`.
        rearm: super::mac::PadRearm,
        /// Virtual-gamepad right stick and triggers from host mouse.
        mouse: MousePad,
        /// The scripted keys in the last `keys`.
        script: Vec<u8>,
    }

    fn key_state(vk: u8) -> KeyState {
        KeyState {
            // SAFETY: plain query.
            scan_code: unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) },
            virtual_key: vk,
            // shortcut: no characters (code point 0); the
            // title reads scan codes and virtual keys only.
            ..Default::default()
        }
    }

    impl Host {
        /// DualSense port: XInput's pad in `slot`, else a PlayStation HID
        /// pad. `SILICA_DUALSENSE` decides: `0` none, `1` in every slot
        /// XInput leaves empty, unset only while XInput has no pad at all
        /// (a remapper can show the same pad twice).
        fn pad_or_playstation(&mut self, slot: usize) -> Option<PadState> {
            use super::playstation::{self, Mode};
            use std::sync::atomic::Ordering;
            // Native DualSense first: one GameController sample per poll; Wine's SDL copy of the
            // same pad is left out while it is connected.
            if super::dualsense::enabled() && host_pads_enabled() {
                use super::dualsense::Route;
                let before = self.native.connection;
                let route = self.native.pad(slot, silica_gpu::dualsense::poll);
                if before != self.native.connection {
                    self.empty_until.fill(None);
                    playstation::sync_active_hooks();
                    tracing::info!(connection = self.native.connection, "DualSense route (0 = Wine)");
                }
                match route {
                    Route::Wine => {}
                    Route::Empty => {
                        PS_SLOT_IDS[slot].store(u64::MAX, Ordering::Relaxed);
                        return None;
                    }
                    Route::Native(pad, packet) => {
                        PS_SLOT_IDS[slot].store(u64::MAX, Ordering::Relaxed);
                        super::native_effects::refresh(self.native.connection);
                        self.watch.pad(slot, Some((pad, packet)), now());
                        return Some(pad);
                    }
                }
            }
            // With the native DualSense asked for, the HID reader stays off even while the native pad is not in
            // yet (the first polls, before the bridge is made): opened over HID too, the pad would get the
            // reader's trigger and rumble reports beside GameController's, and each would undo the other's.
            let mode = if super::dualsense::enabled() { Mode::Off } else { playstation::mode() };
            if slot == 0 {
                if mode == Mode::Off {
                    self.ps_cache.clear();
                } else {
                    playstation::pads_into(&mut self.ps_cache);
                }
            }
            // Wine: XInput's pads that are only Wine's copies of the
            // PlayStation pads read here are left out, so each pad is one
            // pad and gets its triggers and light bar.
            let copies = mode != Mode::Off
                && !self.ps_cache.is_empty()
                && playstation::xinput_pads_are_playstation();
            if copies && slot == 0 {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| {
                    tracing::info!("PlayStation pads: XInput's pads are Wine's copies of them; read from HID instead");
                });
            }
            let xinput = if copies { None } else { self.xinput_pad(slot) };
            self.xinput_slot[slot] = xinput.is_some();
            let blocked = mode == Mode::Off || mode == Mode::Auto && self.xinput_slot.iter().any(|&x| x);
            if xinput.is_some() || blocked {
                PS_SLOT_IDS[slot].store(u64::MAX, Ordering::Relaxed);
                return xinput;
            }
            let empty_before = (0..slot).filter(|&i| !self.xinput_slot[i]).count();
            match self.ps_cache.get(empty_before) {
                Some(&(id, pad)) => {
                    PS_SLOT_IDS[slot].store(id, Ordering::Relaxed);
                    Some(pad)
                }
                None => {
                    PS_SLOT_IDS[slot].store(u64::MAX, Ordering::Relaxed);
                    None
                }
            }
        }

        fn xinput_pad(&mut self, slot: usize) -> Option<PadState> {
            let t = now();
            if !host_pads_enabled() {
                return self.rearm.pad(slot, Some(None), t);
            }
            // `SILICA_XINPUT_ASYNC=1` (the original project 09e2d85): XInput is polled on a background thread; the
            // title's thread reads its last answer.
            if async_xinput_on() {
                let allowed = self.rearm.may_ask(t);
                let xinput = AsyncXInput::get();
                xinput.shared.set_may_ask(allowed);
                if !allowed {
                    return self.rearm.pad(slot, None, t);
                }
                // None: the first background poll has not finished yet (~1 ms after startup).
                let polled = xinput.shared.slot(slot)?;
                self.watch.pad(slot, polled, t);
                let out = self.rearm.pad(slot, Some(polled), t);
                xinput.shared.set_may_ask(self.rearm.may_ask(t));
                return out;
            }
            if self.empty_until[slot].is_some_and(|until| Instant::now() < until) {
                self.watch.pad(slot, None, now());
                return self.rearm.pad(slot, Some(None), now());
            }
            // macOS port: XInput is not asked while `SILICA_PAD_REARM`
            // re-arms its reads; the slot reports what the watchdog says.
            if !self.rearm.may_ask(now()) {
                return self.rearm.pad(slot, None, now());
            }
            let mut state = XINPUT_STATE::default();
            // SAFETY: room for the state.
            if unsafe { XInputGetState(slot as u32, &mut state) } != 0 {
                self.empty_until[slot] = Some(Instant::now() + EMPTY_SLOT_RECHECK);
                self.watch.pad(slot, None, now());
                return self.rearm.pad(slot, Some(None), now());
            }
            self.empty_until[slot] = None;
            let pad = convert(&state.Gamepad);
            let packet = state.dwPacketNumber;
            self.watch.pad(slot, Some((pad, packet)), t);
            self.rearm.pad(slot, Some(Some((pad, packet))), t)
        }
    }

    impl Source for Host {
        fn pad(&mut self, slot: usize) -> Option<PadState> {
            self.pad_or_playstation(slot)
        }

        fn keys(&mut self) -> Vec<KeyState> {
            // macOS port: scripted keys also in the normal build, so a test
            // run needs nobody at the keyboard (empty unless SILICA_KEYS is set).
            let mut down = scripted();
            self.script.clone_from(&down);
            let focused = focused();
            let mut held = Vec::new();
            // macOS port: `SILICA_HOST_KEYS=0` reads no key of the host's
            // keyboard, so only the scripted keys reach the title (bench runs:
            // keys pressed at the Mac while a scripted run had the focus walked
            // the man and swung the camera, 7 Dec). As `SILICA_HOST_PADS=0`.
            static HOST_KEYS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if focused && *HOST_KEYS.get_or_init(|| std::env::var("SILICA_HOST_KEYS").as_deref() != Ok("0")) {
                // Left/right modifier keys only, as devices report them; no
                // mouse buttons (below 0x08).
                held = (0x08..=0xFE_u8)
                    .filter(|vk| !(0x10..=0x12).contains(vk) && !down.contains(vk))
                    // SAFETY: plain queries.
                    .filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0)
                    .collect();
            }
            self.refocus.filter(focused, &mut held);
            down.extend(held);
            self.watch.keys(&down, now());
            down.into_iter().map(key_state).collect()
        }

        #[cfg(any(test, feature = "diagnostics"))]
        fn scripted_keys(&mut self) -> Vec<KeyState> {
            #[cfg(feature = "diagnostics")]
            {
                scripted().into_iter().map(key_state).collect()
            }
            #[cfg(not(feature = "diagnostics"))]
            {
                Vec::new()
            }
        }

        fn script_keys(&mut self) -> Vec<u8> {
            self.script.clone()
        }

        fn mouse_pad(&mut self) -> PadState {
            self.mouse.poll()
        }

        fn mouse(&mut self) -> super::mapper::Mouse {
            self.mouse.now
        }

        fn rumble(&mut self, slot: usize, low: u16, high: u16) {
            // DualSense port: a PlayStation pad's slot rumbles that pad.
            let ps_id = PS_SLOT_IDS[slot].load(std::sync::atomic::Ordering::Relaxed);
            if ps_id != u64::MAX {
                super::playstation::rumble(ps_id, low, high);
                return;
            }
            let t = now();
            self.watch.rumble(slot, low, high, t);
            if !host_pads_enabled() {
                return;
            }
            // macOS port: `SILICA_PAD_RUMBLE=0` drops it; not while
            // `SILICA_PAD_REARM` re-arms XInput.
            let allowed = self.rearm.rumble(slot, low, high, t);
            if async_xinput_on() {
                let xinput = AsyncXInput::get();
                xinput.shared.set_may_ask(allowed);
                if super::mac::rumble_dropped() || !allowed {
                    return;
                }
                xinput.shared.set_rumble(slot, low, high);
                return;
            }
            if super::mac::rumble_dropped() || !allowed {
                return;
            }
            let speeds = XINPUT_VIBRATION {
                wLeftMotorSpeed: low,
                wRightMotorSpeed: high,
            };
            // SAFETY: a valid vibration; an empty slot just fails.
            unsafe { XInputSetState(slot as u32, &speeds) };
        }
    }

    /// Debugging aid: `SILICA_KEYS=<seconds>:<key>,...` holds each key for
    /// 0.2 s that long after input starts, with or without focus. A key is a
    /// letter, a digit, or `Enter`, `Esc`, `Tab`, `Back`, `Up`, `Down`,
    /// `Left`, `Right` (the stand-in pad's table maps them to buttons).
    /// In every build, so that unattended runs can get past the title's
    /// prompts; unset, it holds nothing.
    fn scripted() -> Vec<u8> {
        // macOS port: `<seconds>:<key>[:<seconds held>]`; a key is held
        // 0.2 s unless the entry says how long (a stick direction needs
        // seconds at a frame or two per second). `menu:<key>[:<every>
        // [:<draws>]]` presses at the start screens by what the frames show
        // (`menu`), alone or with timed entries.
        type Script = (Instant, Vec<(Duration, u8, Duration)>, Mutex<Vec<super::menu::State>>);
        static SCRIPT: LazyLock<Script> = LazyLock::new(|| {
            let list = std::env::var("SILICA_KEYS").unwrap_or_default();
            let mut menus = Vec::new();
            for entry in list.split(',').filter(|e| e.trim().starts_with("menu:")) {
                match super::menu::parse(entry, super::virtual_key) {
                    Some(menu) => menus.push(super::menu::State::new(menu)),
                    None => tracing::warn!(entry, "SILICA_KEYS: a menu entry that does not parse; left out"),
                }
            }
            let keys = list.split(',').filter_map(|entry| {
                let (at, key) = entry.split_once(':')?;
                let (key, held) = match key.split_once(':') {
                    Some((key, held)) => (
                        key,
                        Duration::try_from_secs_f64(held.trim().parse().ok()?).ok()?,
                    ),
                    None => (key, Duration::from_millis(200)),
                };
                let vk = super::virtual_key(key)?;
                Some((
                    Duration::try_from_secs_f64(at.trim().parse().ok()?).ok()?,
                    vk,
                    held,
                ))
            });
            (Instant::now(), keys.collect(), Mutex::new(menus))
        });
        let (start, keys, menus) = &*SCRIPT;
        let now = start.elapsed();
        let mut down: Vec<u8> = keys
            .iter()
            .filter(|&&(at, _, held)| (at..at + held).contains(&now))
            .map(|&(_, vk, _)| vk)
            .collect();
        let mut menus = lock(menus);
        if !menus.is_empty() {
            let (frames, draws) = silica_gpu::queue::last_presented();
            let waiting = silica_gpu::pipeline::waiting();
            let sample = super::menu::Sample {
                frames,
                draws,
                waiting,
            };
            for menu in menus.iter_mut() {
                let (held, event) = menu.step(now.as_secs_f64(), sample);
                if let Some(event) = event {
                    tracing::info!("{}", menu.line(&event));
                }
                if held && !down.contains(&menu.menu.key) {
                    down.push(menu.menu.key);
                }
            }
        }
        down
    }

    /// Returns the foreground window if it belongs to our process.
    fn focused_window() -> Option<HWND> {
        let mut process = 0;
        // SAFETY: plain queries; a null window gives process 0.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            GetWindowThreadProcessId(hwnd, &mut process);
            (process == GetCurrentProcessId()).then_some(hwnd)
        }
    }

    /// The foreground window is one of ours (the title's or our fallback).
    fn focused() -> bool {
        focused_window().is_some()
    }

    #[test]
    fn host_pads_convert_to_console_pads() {
        let pad = XINPUT_GAMEPAD {
            wButtons: XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_START | XINPUT_GAMEPAD_DPAD_LEFT,
            bLeftTrigger: 255,
            sThumbLX: -32768,
            sThumbLY: 32767,
            ..Default::default()
        };
        let state = convert(&pad);
        assert_eq!(state.buttons, A | MENU | LEFT);
        assert_eq!(
            (
                state.left_trigger,
                state.left_x,
                state.left_y,
                state.right_x
            ),
            (1.0, -1.0, 1.0, 0.0)
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::HleResolver;
    use crate::HostPolicy;
    use silica_loader::Provenance;
    use silica_pe::ImportSymbol;

    #[derive(Default)]
    struct FakeHost {
        pads: [Option<PadState>; PADS],
        keys: Vec<KeyState>,
        scripted: Vec<KeyState>,
        rumble: Vec<(usize, u16, u16)>,
    }

    struct Fake(Arc<Mutex<FakeHost>>);

    impl Source for Fake {
        fn pad(&mut self, slot: usize) -> Option<PadState> {
            self.0.lock().unwrap().pads[slot]
        }
        fn keys(&mut self) -> Vec<KeyState> {
            self.0.lock().unwrap().keys.clone()
        }
        fn scripted_keys(&mut self) -> Vec<KeyState> {
            self.0.lock().unwrap().scripted.clone()
        }
        fn rumble(&mut self, slot: usize, low: u16, high: u16) {
            self.0.lock().unwrap().rumble.push((slot, low, high));
        }
    }

    fn fake() -> (&'static Hub, Arc<Mutex<FakeHost>>) {
        fake_with(false)
    }

    fn fake_with(one_pad: bool) -> (&'static Hub, Arc<Mutex<FakeHost>>) {
        let host = Arc::new(Mutex::new(FakeHost::default()));
        let hub = Hub::new(Box::new(Fake(Arc::clone(&host))), one_pad);
        hub.poll();
        (hub, host)
    }

    fn key(virtual_key: u8) -> KeyState {
        KeyState {
            scan_code: u32::from(virtual_key) + 0x100,
            virtual_key,
            ..Default::default()
        }
    }

    fn slot<F: Copy, T>(object: *const T, offset: usize) -> F {
        // SAFETY: our objects start with their table, which has the slot.
        let f = unsafe { *(*(object as *const *const *const ())).add(offset / 8) };
        // SAFETY: the caller names the slot's signature.
        unsafe { std::mem::transmute_copy(&f) }
    }

    /// Device callbacks seen: device index, current and previous status.
    type Log = Mutex<Vec<(usize, u32, u32)>>;

    extern "system" fn record(
        _token: u64,
        context: *mut c_void,
        device: *const Device,
        _timestamp: u64,
        current: u32,
        previous: u32,
    ) {
        // SAFETY: the test passes its log and one of the hub's devices.
        let (log, index) = unsafe { (&*(context as *const Log), (*device).index) };
        log.lock().unwrap().push((index, current, previous));
    }

    fn register(hub: &Hub, kind: u32, enumeration: u32, log: &Log) -> u64 {
        type Register = extern "system" fn(
            This,
            *const Device,
            u32,
            u32,
            u32,
            *mut c_void,
            Option<DeviceCallback>,
            *mut u64,
        ) -> HRESULT;
        let mut token = 0;
        let context = log as *const Log as *mut c_void;
        let register = slot::<Register, _>(&hub.object, 0x48);
        let hr = register(
            &hub.object,
            std::ptr::null(),
            kind,
            1,
            enumeration,
            context,
            Some(record),
            &mut token,
        );
        assert_eq!(hr, S_OK);
        assert_ne!(token, 0);
        token
    }

    fn result(hr: HRESULT, out: *const c_void) -> Result<*const Reading, HRESULT> {
        if hr == S_OK {
            Ok(out.cast())
        } else {
            assert!(out.is_null());
            Err(hr)
        }
    }

    fn current(hub: &Hub, kind: u32, device: usize) -> Result<*const Reading, HRESULT> {
        type Current = extern "system" fn(This, u32, *const Device, Out) -> HRESULT;
        let mut out = std::ptr::null();
        let hr = slot::<Current, _>(&hub.object, 0x20)(
            &hub.object,
            kind,
            &hub.devices[device],
            &mut out,
        );
        result(hr, out)
    }

    fn walk(hub: &Hub, offset: usize, from: *const Reading) -> Result<*const Reading, HRESULT> {
        type Walk = extern "system" fn(This, *const Reading, u32, *const Device, Out) -> HRESULT;
        let mut out = std::ptr::null();
        let device = reading(from).device;
        let hr =
            slot::<Walk, _>(&hub.object, offset)(&hub.object, from, GAMEPAD_KIND, device, &mut out);
        result(hr, out)
    }

    fn pad(reading: *const Reading) -> PadState {
        let mut state = PadState::default();
        let get =
            slot::<extern "system" fn(*const Reading, *mut PadState) -> bool, _>(reading, 0xb0);
        assert!(get(reading, &mut state));
        state
    }

    fn stamp(reading: *const Reading) -> (u64, u64) {
        let time = slot::<extern "system" fn(*const Reading) -> u64, _>(reading, 0x28);
        let sequence = slot::<extern "system" fn(*const Reading, u32) -> u64, _>(reading, 0x20);
        (time(reading), sequence(reading, GAMEPAD_KIND))
    }

    fn release(reading: *const Reading) {
        slot::<extern "system" fn(*const Reading) -> u32, _>(reading, 0x10)(reading);
    }

    #[test]
    fn ordinal_one_resolves_to_create() {
        let r = HleResolver::new(HostPolicy::none());
        assert_eq!(
            r.classify("GameInput.dll", &ImportSymbol::Ordinal(1)),
            Some(Provenance::Hle)
        );
        assert_eq!(r.classify("GameInput.dll", &ImportSymbol::Ordinal(2)), None);
    }

    /// `SILICA_ONE_PAD`: a host pad switched on
    /// feeds the stand-in beside the keyboard and the scripted keys, takes
    /// its rumble, and no device comes or goes.
    #[test]
    fn a_host_pad_feeds_the_one_pad_which_never_goes() {
        let (hub, host) = fake_with(true);
        let log = Log::default();
        register(hub, GAMEPAD_KIND, 2, &log);
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);
        let one = |hub: &Hub| match &hub.state().slots[FALLBACK].history.back().unwrap().value {
            Value::Pad(p) => *p,
            Value::Keys(_) => unreachable!(),
        };
        host.lock().unwrap().keys = vec![key(b'D')];
        hub.poll();
        assert_eq!(one(hub).left_x, 1.0);
        host.lock().unwrap().pads[2] = Some(PadState {
            buttons: A,
            left_y: -0.5,
            ..Default::default()
        });
        host.lock().unwrap().scripted = vec![key(b'X')];
        hub.poll();
        let p = one(hub);
        assert_eq!((p.buttons, p.left_x, p.left_y), (A | X, 1.0, -0.5));
        assert!(!hub.state().slots[2].connected);
        // DualSense port: the trigger motors too while the PS5 hooks may be placed.
        let motors = if playstation::hooks_enabled() { 0xF } else { 0x3 };
        assert_eq!(hub.devices[FALLBACK].info.rumble_motors, motors);
        let device: *const Device = &hub.devices[FALLBACK];
        set_rumble(device, &[1.0, 0.0, 0.0, 0.0]);
        assert_eq!(host.lock().unwrap().rumble, [(2, u16::MAX, 0)]);
        // And off again.
        {
            let mut h = host.lock().unwrap();
            h.pads[2] = None;
            h.keys.clear();
            h.scripted.clear();
        }
        hub.poll();
        assert_eq!(one(hub), PadState::default());
        assert_eq!(log.lock().unwrap().len(), 1);
        set_rumble(device, &[1.0, 0.0, 0.0, 0.0]);
        assert_eq!(host.lock().unwrap().rumble.len(), 1);
    }

    /// Off (the default), the stand-in has no motors and its rumble goes
    /// nowhere.
    #[test]
    fn without_one_pad_the_stand_in_has_no_rumble() {
        let (hub, host) = fake();
        assert_eq!(hub.devices[FALLBACK].info.rumble_motors, 0);
        host.lock().unwrap().pads[1] = Some(PadState {
            buttons: A,
            ..Default::default()
        });
        hub.poll();
        set_rumble(&hub.devices[FALLBACK], &[1.0, 0.0, 0.0, 0.0]);
        assert!(host.lock().unwrap().rumble.is_empty());
    }

    #[test]
    fn pads_connect_report_and_disconnect() {
        let (hub, host) = fake();
        let log = Log::default();
        register(hub, GAMEPAD_KIND, 2, &log);
        // Blocking enumeration ran before registration returned: with no
        // host pad the keyboard's stand-in is the only one.
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

        host.lock().unwrap().pads[1] = Some(PadState {
            buttons: A,
            left_x: 0.5,
            ..Default::default()
        });
        hub.poll();
        assert_eq!(
            log.lock().unwrap()[1..],
            [(1, STATUS_CONNECTED, 0), (FALLBACK, 0, STATUS_CONNECTED)]
        );

        let first = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(pad(first).buttons, A);
        assert_eq!(pad(first).left_x, 0.5);
        // No change, no new reading.
        hub.poll();
        let again = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(again, first);
        release(again);

        std::thread::sleep(Duration::from_millis(2));
        host.lock().unwrap().pads[1].as_mut().unwrap().buttons = B;
        hub.poll();
        let second = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(pad(second).buttons, B);
        let (t1, s1) = stamp(first);
        let (t2, s2) = stamp(second);
        assert!(t2 > t1 && s2 == s1 + 1);
        assert!(t2 <= now());

        // The title's edge check: previous of current, and back again.
        assert_eq!(walk(hub, 0x30, second), Ok(first));
        assert_eq!(walk(hub, 0x28, first), Ok(second));
        assert_eq!(walk(hub, 0x28, second), Err(READING_NOT_FOUND));
        assert_eq!(walk(hub, 0x30, first), Err(READING_NOT_FOUND));
        for r in [first, first, second, second] {
            release(r);
        }

        host.lock().unwrap().pads[1] = None;
        hub.poll();
        assert_eq!(
            log.lock().unwrap()[3..],
            [(1, 0, STATUS_CONNECTED), (FALLBACK, STATUS_CONNECTED, 0)]
        );
        assert_eq!(current(hub, GAMEPAD_KIND, 1), Err(DEVICE_DISCONNECTED));
        // The stand-in is back, at rest.
        let rest = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(rest), PadState::default());
        release(rest);
    }

    #[test]
    fn a_gamepad_reading_survives_255_changes_and_expires_on_the_next() {
        let (hub, host) = fake();
        host.lock().unwrap().pads[1] = Some(PadState { left_x: -1.0, ..Default::default() });
        hub.poll();
        let first = current(hub, GAMEPAD_KIND, 1).unwrap();

        // One device changes between frames while the title keeps its last reading.
        for i in 0..255 {
            let x = if i % 2 == 0 { 1.0 } else { -1.0 };
            host.lock().unwrap().pads[1].as_mut().unwrap().left_x = x;
            hub.poll();
        }
        let second = walk(hub, 0x28, first).unwrap();
        assert_eq!(stamp(second).1, stamp(first).1 + 1);
        assert_eq!(pad(second).left_x, 1.0);

        host.lock().unwrap().pads[1].as_mut().unwrap().left_x = -1.0;
        hub.poll();
        assert_eq!(walk(hub, 0x28, first), Err(REFERENCE_TOO_OLD));
        let third = walk(hub, 0x28, second).unwrap();
        assert_eq!(stamp(third).1, stamp(second).1 + 1);
        assert_eq!(pad(third).left_x, -1.0);
        for r in [first, second, third] {
            release(r);
        }
    }

    #[test]
    fn with_no_device_readings_are_walked_across_devices_in_time_order() {
        type Walk = extern "system" fn(This, *const Reading, u32, *const Device, Out) -> HRESULT;
        let any = |hub: &Hub, offset, from, kind| {
            let mut out = std::ptr::null();
            let walk = slot::<Walk, _>(&hub.object, offset);
            result(
                walk(&hub.object, from, kind, std::ptr::null(), &mut out),
                out,
            )
        };
        let both = GAMEPAD_KIND | KEYBOARD_KIND;
        let tick = || std::thread::sleep(Duration::from_millis(2));
        let (hub, host) = fake();
        // The first poll: the stand-in pad and the keyboard, at one time.
        let stand_in = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        let no_keys = current(hub, KEYBOARD_KIND, KEYBOARD).unwrap();
        tick();
        host.lock().unwrap().pads[1] = Some(PadState {
            buttons: A,
            ..Default::default()
        });
        hub.poll();
        let pad_a = current(hub, GAMEPAD_KIND, 1).unwrap();
        tick();
        // F24, which plays nothing: a key that plays would move the pad too.
        host.lock().unwrap().keys = vec![key(0x87)];
        hub.poll();
        let typed = current(hub, KEYBOARD_KIND, KEYBOARD).unwrap();
        tick();
        host.lock().unwrap().pads[1].as_mut().unwrap().buttons = B;
        hub.poll();
        let pad_b = current(hub, GAMEPAD_KIND, 1).unwrap();

        let order = [stand_in, no_keys, pad_a, typed, pad_b];
        for pair in order.windows(2) {
            assert_eq!(any(hub, 0x28, pair[0], both), Ok(pair[1]));
            assert_eq!(any(hub, 0x30, pair[1], both), Ok(pair[0]));
        }
        assert_eq!(any(hub, 0x30, stand_in, both), Err(READING_NOT_FOUND));
        assert_eq!(any(hub, 0x28, pad_b, both), Err(READING_NOT_FOUND));
        // Only gamepads: the keyboard's readings are skipped.
        assert_eq!(any(hub, 0x28, stand_in, GAMEPAD_KIND), Ok(pad_a));
        assert_eq!(any(hub, 0x28, pad_a, GAMEPAD_KIND), Ok(pad_b));
        assert_eq!(any(hub, 0x30, pad_a, GAMEPAD_KIND), Ok(stand_in));
        // Naming the device keeps the walk on it.
        assert_eq!(walk(hub, 0x30, pad_a), Err(READING_NOT_FOUND));
        for r in order {
            release(r);
        }
    }

    #[test]
    fn keys_feed_the_keyboard_and_the_stand_in_pad() {
        let (hub, host) = fake();
        let log = Log::default();
        register(hub, KEYBOARD_KIND, 2, &log);
        assert_eq!(*log.lock().unwrap(), [(KEYBOARD, STATUS_CONNECTED, 0)]);

        let keys = vec![key(b'W'), key(0x0D), key(b'L'), key(b'C')];
        host.lock().unwrap().keys = keys.clone();
        hub.poll();
        let r = current(hub, KEYBOARD_KIND, KEYBOARD).unwrap();
        let count = slot::<extern "system" fn(*const Reading) -> u32, _>(r, 0x70);
        let state =
            slot::<extern "system" fn(*const Reading, u32, *mut KeyState) -> u32, _>(r, 0x78);
        assert_eq!(count(r), 4);
        let mut got = [KeyState::default(); 8];
        assert_eq!(state(r, 8, got.as_mut_ptr()), 4);
        assert_eq!(got[..4], keys[..]);
        release(r);

        let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(
            pad(r),
            PadState {
                buttons: A,
                left_y: 1.0,
                right_x: 1.0,
                right_trigger: 1.0,
                ..Default::default()
            }
        );
        release(r);
        // A keyboard reading is no gamepad reading.
        assert_eq!(current(hub, GAMEPAD_KIND, KEYBOARD), Err(READING_NOT_FOUND));
    }

    #[test]
    fn async_enumeration_waits_for_the_poll_and_unregistering_stops_callbacks() {
        let (hub, host) = fake();
        let log = Log::default();
        let token = register(hub, GAMEPAD_KIND, ASYNC_ENUMERATION, &log);
        assert!(log.lock().unwrap().is_empty());
        hub.poll();
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

        let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(&hub.object, 0x68);
        assert!(unregister(&hub.object, token, 5000));
        host.lock().unwrap().pads[0] = Some(PadState {
            buttons: A,
            ..Default::default()
        });
        hub.poll();
        assert_eq!(log.lock().unwrap().len(), 1);
    }

    #[test]
    fn unregistering_waits_for_a_running_callback() {
        use std::sync::atomic::AtomicBool;
        static INSIDE: AtomicBool = AtomicBool::new(false);
        static LEAVE: AtomicBool = AtomicBool::new(false);
        static FROM_INSIDE: AtomicU32 = AtomicU32::new(0);
        extern "system" fn slow(
            token: u64,
            context: *mut c_void,
            _: *const Device,
            _: u64,
            _: u32,
            _: u32,
        ) {
            // From inside its own callback, unregistering fails at once.
            let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(context, 0x68);
            if !unregister(context.cast(), token, 0) {
                FROM_INSIDE.fetch_add(1, Ordering::SeqCst);
            }
            INSIDE.store(true, Ordering::SeqCst);
            while !LEAVE.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let (hub, host) = fake();
        type Register = extern "system" fn(
            This,
            *const Device,
            u32,
            u32,
            u32,
            *mut c_void,
            Option<DeviceCallback>,
            *mut u64,
        ) -> HRESULT;
        let register = slot::<Register, _>(&hub.object, 0x48);
        let mut token = 0;
        let context = (&raw const hub.object).cast_mut().cast();
        assert_eq!(
            register(
                &hub.object,
                std::ptr::null(),
                GAMEPAD_KIND,
                1,
                0,
                context,
                Some(slow),
                &mut token
            ),
            S_OK
        );
        host.lock().unwrap().pads[1] = Some(PadState {
            buttons: A,
            ..Default::default()
        });
        let poller = std::thread::spawn(|| hub.poll());
        while !INSIDE.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(&hub.object, 0x68);
        assert!(
            !unregister(&hub.object, token, 5000),
            "times out while it runs"
        );
        let leave = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            LEAVE.store(true, Ordering::SeqCst);
        });
        let start = Instant::now();
        assert!(unregister(&hub.object, token, u64::MAX), "waits for it");
        assert!(start.elapsed() >= Duration::from_millis(40));
        assert_eq!(FROM_INSIDE.load(Ordering::SeqCst), 1);
        poller.join().unwrap();
        leave.join().unwrap();
    }

    #[test]
    fn devices_are_found_by_id_and_rumble_reaches_the_host() {
        let (hub, host) = fake();
        host.lock().unwrap().pads[2] = Some(PadState::default());
        hub.poll();
        let device = &hub.devices[2] as *const Device;
        let info = slot::<extern "system" fn(*const Device) -> *const u8, _>(device, 0x18);
        // SAFETY: the info has the id at +0x20.
        let id = unsafe { *(info(device).add(0x20) as *const [u8; 32]) };
        assert_ne!(id, [0; 32]);

        type Find = extern "system" fn(This, *const [u8; 32], Out) -> HRESULT;
        let find = slot::<Find, _>(&hub.object, 0x80);
        let mut out = std::ptr::null();
        assert_eq!(find(&hub.object, &id, &mut out), S_OK);
        assert_eq!(out, device.cast());
        assert_eq!(find(&hub.object, &[1; 32], &mut out), DEVICE_NOT_FOUND);
        assert!(out.is_null());

        type Rumble = extern "system" fn(*const Device, *const [f32; 4]);
        let rumble = slot::<Rumble, _>(device, 0x50);
        rumble(device, &[0.5, 1.0, 1.0, 1.0]);
        rumble(&hub.devices[FALLBACK], &[1.0; 4]);
        rumble(device, std::ptr::null());
        assert_eq!(host.lock().unwrap().rumble, [(2, 32767, 65535), (2, 0, 0)]);
    }

    #[test]
    fn the_keyboard_plays_on_beside_a_connected_pad() {
        let (hub, host) = fake();
        let physical = PadState {
            buttons: B,
            left_y: -0.25,
            right_x: 0.5,
            ..Default::default()
        };
        {
            let mut h = host.lock().unwrap();
            h.pads[1] = Some(physical);
            h.keys = vec![key(0x0D), key(b'W')];
        }
        hub.poll();
        let r = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(
            pad(r),
            PadState {
                buttons: A | B,
                left_y: 1.0,
                right_x: 0.5,
                ..Default::default()
            }
        );
        release(r);

        host.lock().unwrap().keys.clear();
        hub.poll();
        let r = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(pad(r), physical);
        release(r);
    }

    #[test]
    fn scripted_keys_merge_into_connected_host_pad() {
        let (hub, host) = fake();
        let physical = PadState {
            buttons: B,
            left_x: -0.5,
            ..Default::default()
        };
        {
            let mut h = host.lock().unwrap();
            h.pads[1] = Some(physical);
            h.scripted = vec![key(0x0D), key(b'W'), key(b'C')];
        }
        hub.poll();

        assert_eq!(
            current(hub, GAMEPAD_KIND, FALLBACK),
            Err(DEVICE_DISCONNECTED)
        );
        let r = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(
            pad(r),
            PadState {
                buttons: B | A,
                left_x: -0.5,
                left_y: 1.0,
                right_trigger: 1.0,
                ..Default::default()
            }
        );
        release(r);

        host.lock().unwrap().scripted.clear();
        hub.poll();
        let r = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(pad(r), physical);
        release(r);
    }

    #[test]
    fn latch_shows_a_tap_between_readings_once_and_held_buttons_while_held() {
        let (hub, host) = fake();
        let set = |buttons| {
            host.lock().unwrap().pads[1] = Some(PadState {
                buttons,
                left_x: 0.1,
                ..Default::default()
            })
        };
        let read = || {
            let r = current(hub, GAMEPAD_KIND, 1).unwrap();
            let buttons = pad(r).buttons;
            release(r);
            buttons
        };
        let tap = || {
            set(A);
            hub.poll();
            set(0);
            hub.poll();
        };
        set(0);
        hub.poll();
        // Off (the default): the title never sees a tap between two readings.
        tap();
        assert_eq!(read(), 0);

        hub.state().mac = mac::latch_for_tests(0);
        hub.poll();
        assert_eq!(read(), 0);
        tap();
        assert_eq!(read(), A, "the tap");
        hub.poll();
        assert_eq!(read(), 0, "once");
        hub.poll();
        assert_eq!(read(), 0);

        // Held across readings: down in each, up in the first after release.
        set(B);
        for _ in 0..3 {
            hub.poll();
            assert_eq!(read(), B);
        }
        set(0);
        hub.poll();
        assert_eq!(read(), 0);
    }

    #[test]
    fn historical_temporal_reading_keeps_an_unread_tap_latched() {
        let (hub, _) = fake();
        hub.state().mac = mac::latch_for_tests(0);
        let index = 1;
        let sample = |timestamp, buttons| {
            let mut state = hub.state();
            let host = PadState {
                buttons,
                ..Default::default()
            };
            let latched = state.mac.latch(index, Some(host), timestamp);
            state.update(
                &hub.devices,
                index,
                latched.map(Value::Pad),
                timestamp,
                &mut Vec::new(),
            );
        };
        let read_at = |timestamp| {
            type Temporal = extern "system" fn(This, u64, *const Device, Out) -> HRESULT;
            let mut out = std::ptr::null();
            let hr = slot::<Temporal, _>(&hub.object, 0x38)(
                &hub.object,
                timestamp,
                &hub.devices[index],
                &mut out,
            );
            let reading = result(hr, out).unwrap();
            let buttons = pad(reading).buttons;
            release(reading);
            buttons
        };

        sample(10, 0);
        sample(20, A);
        sample(30, 0);
        assert_eq!(read_at(10), 0);

        sample(40, 0);
        assert_eq!(
            read_at(40),
            A,
            "the historical read did not observe the tap"
        );

        sample(50, 0);
        assert_eq!(read_at(50), 0, "reading the latest state consumed the tap");
    }

    #[test]
    fn switched_off_receiver_does_not_hide_the_keyboard_stand_in() {
        let (hub, host) = fake();
        let log = Log::default();
        register(hub, GAMEPAD_KIND, 2, &log);
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

        // A receiver answering with an all-zero state while its pad is off
        // stays disconnected and leaves the keyboard stand-in active.
        host.lock().unwrap().pads[0] = Some(PadState::default());
        hub.poll();
        assert_eq!(log.lock().unwrap().len(), 1);
        assert_eq!(current(hub, GAMEPAD_KIND, 0), Err(DEVICE_DISCONNECTED));

        host.lock().unwrap().keys = vec![key(0x0D), key(b'W')];
        hub.poll();
        let stand_in = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(
            pad(stand_in),
            PadState {
                buttons: A,
                left_y: 1.0,
                ..Default::default()
            }
        );
        release(stand_in);

        // Scripted diagnostic keys drive the stand-in without latching the
        // idle receiver slot as an active physical controller.
        {
            let mut h = host.lock().unwrap();
            h.keys.clear();
            h.scripted = vec![key(b'X')];
        }
        hub.poll();
        assert_eq!(current(hub, GAMEPAD_KIND, 0), Err(DEVICE_DISCONNECTED));
        let scripted_r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(scripted_r).buttons, X);
        release(scripted_r);

        host.lock().unwrap().scripted.clear();
        hub.poll();
        let rest = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(rest), PadState::default());
        release(rest);

        // Turning the pad on and pressing a button connects slot 0, drops the
        // stand-in, and preserves that first press as the current reading.
        host.lock().unwrap().pads[0] = Some(PadState {
            buttons: B,
            ..Default::default()
        });
        hub.poll();
        assert_eq!(
            log.lock().unwrap()[1..],
            [(0, STATUS_CONNECTED, 0), (FALLBACK, 0, STATUS_CONNECTED)]
        );
        assert_eq!(
            current(hub, GAMEPAD_KIND, FALLBACK),
            Err(DEVICE_DISCONNECTED)
        );
        let first = current(hub, GAMEPAD_KIND, 0).unwrap();
        assert_eq!(pad(first).buttons, B);
        release(first);

        // Releasing the button back to rest keeps slot 0 connected.
        host.lock().unwrap().pads[0] = Some(PadState::default());
        hub.poll();
        let idle = current(hub, GAMEPAD_KIND, 0).unwrap();
        assert_eq!(pad(idle), PadState::default());
        release(idle);

        // Unplugging clears `seen_input` so a later neutral receiver on the
        // same slot does not take the stand-in away again.
        host.lock().unwrap().pads[0] = None;
        hub.poll();
        assert_eq!(current(hub, GAMEPAD_KIND, 0), Err(DEVICE_DISCONNECTED));

        {
            let mut h = host.lock().unwrap();
            h.pads[0] = Some(PadState::default());
            h.keys = vec![key(0x0D)];
        }
        hub.poll();
        assert_eq!(current(hub, GAMEPAD_KIND, 0), Err(DEVICE_DISCONNECTED));
        let back = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(back).buttons, A);
        release(back);
    }

    #[test]
    fn pc_keymap_mouse_deadzone_and_steer_ramp() {
        // The first keys: LShift=A (sprint), Space=X (jump), F=Y (vehicle), R=B (reload), Tab=LB (wheel), Q=RB (cover),
        // LCtrl=L3 (crouch), Esc=Menu, LAlt=walk.
        let pc = mapper::Mapper::default().pad(&[b'W', 0xA4, 0xA0, 0x20, b'F', b'R', 0x09, b'Q', 0xA2, 0x1B], 1, Default::default());
        assert_eq!(pc.buttons, A | X | Y | B | LEFT_SHOULDER | RIGHT_SHOULDER | LEFT_STICK | MENU);
        assert!((pc.left_y - 0.42).abs() < 1e-5, "LAlt scales movement to walk speed");

        // Mouse velocity deadzone compensation: tiny movement immediately clears default deadzone.
        let (rx, ry) = mouse_velocity_stick(50.0, 0.0, 1.0, DEFAULT_MOUSE_DEADZONE);
        assert!(rx > DEFAULT_MOUSE_DEADZONE as f32 && rx < 0.5, "small velocity clears deadzone smoothly: {rx}");
        assert_eq!(ry, 0.0);
        assert_eq!(mouse_velocity_stick(0.5, 0.5, 1.0, DEFAULT_MOUSE_DEADZONE), (0.0, 0.0));

        // Steering ramp: 16 ms step ramps smoothly instead of jumping straight to 1.0.
        let s1 = ramp_steer(0.0, 1.0, 0.016);
        assert!(s1 > 0.1 && s1 < 0.3, "gradual ramp: {s1}");
        let s2 = ramp_steer(s1, 1.0, 0.20);
        assert_eq!(s2, 1.0, "reaches full lock");
        let s3 = ramp_steer(1.0, 0.0, 0.03);
        assert!(s3 < 0.6 && s3 > 0.3, "fast recenter: {s3}");

        // Scroll wheel pulses LB/RB with a release poll between repeats (63ec651).
        let (mut pending, mut last) = (0, 0);
        assert_eq!(scroll_pulse(1.0, &mut pending, &mut last), LEFT_SHOULDER);
        assert_eq!(scroll_pulse(1.0, &mut pending, &mut last), 0);
        assert_eq!(scroll_pulse(0.0, &mut pending, &mut last), LEFT_SHOULDER);
        assert_eq!(scroll_pulse(-1.0, &mut pending, &mut last), RIGHT_SHOULDER);

        // Mouse look and buttons merge onto the keyboard's pad (4025563).
        let merged = merge_pad(pc, PadState { right_trigger: 1.0, right_x: 0.4, ..Default::default() });
        assert_eq!(merged.right_trigger, 1.0);
        assert!((merged.right_x - 0.4).abs() < 1e-6);
    }

    #[test]
    fn pc_keymap_leaves_scripted_keys_on_the_old_table() {
        let (hub, _host) = fake();
        let mut state = hub.state();
        let foot = mapper::Place::default();
        let at_wheel = mapper::Place { seat: crate::vehicle_seat::Seat::Driver, pedals: true, menu: false };
        // Tab and C held by the host: LB and crouch (L3) in the PC layout; scripted Tab is View, scripted C the
        // right trigger, as run scripts have them.
        let host_only = state.bound_pad(&[key(0x09), key(b'C')], &[], 1, foot);
        assert_eq!(host_only.buttons, LEFT_SHOULDER | LEFT_STICK);
        assert_eq!(host_only.right_trigger, 0.0);
        let scripted = state.bound_pad(&[key(0x09), key(b'C')], &[0x09, b'C'], 2, foot);
        assert_eq!(scripted.buttons, VIEW);
        assert_eq!(scripted.right_trigger, 1.0);
        // Without the PC layout every key is on the old table.
        assert_eq!(state.keyboard_pad(&[key(0x09)], &[], 3).buttons, VIEW);
        // At the wheel W and S are the triggers, not the stick; a scripted W stays the stick.
        let wheel = state.bound_pad(&[key(b'W'), key(0xA0)], &[], 4, at_wheel);
        assert_eq!((wheel.right_trigger, wheel.left_trigger, wheel.left_y), (1.0, 0.0, 1.0));
        let wheel = state.bound_pad(&[key(b'S')], &[], 5, at_wheel);
        assert_eq!((wheel.right_trigger, wheel.left_trigger, wheel.left_y), (0.0, 1.0, 0.0));
        let scripted_w = state.bound_pad(&[key(b'W')], &[b'W'], 6, at_wheel);
        assert_eq!((scripted_w.right_trigger, scripted_w.left_y), (0.0, 1.0));
    }

    #[test]
    fn pressure_curve_maps_click_pressure_to_the_trigger() {
        let c = PressureCurve::default();
        assert!((c.trigger(0.0, 1) - 0.05).abs() < 1e-6, "the lightest click is the minimum");
        assert!((c.trigger(0.2, 1) - 0.525).abs() < 1e-5, "half the way to a full press at 0.4");
        assert_eq!(c.trigger(0.4, 1), 1.0);
        assert_eq!(c.trigger(1.0, 1), 1.0);
        assert_eq!(c.trigger(0.1, 2), 1.0, "a force click is a full press");
        let c = PressureCurve::parse("0.2, 0.8, 2").unwrap();
        assert_eq!(c, PressureCurve { min: 0.2, full: 0.8, gamma: 2.0 });
        assert_eq!(c.trigger(0.9, 1), 1.0, "past `full` is a full press");
        assert!((c.trigger(0.4, 1) - 0.4).abs() < 1e-6);
        assert_eq!(PressureCurve::parse("0.1"), Some(PressureCurve { min: 0.1, ..PressureCurve::default() }));
        // The menu's values over the environment's.
        controls::set(silica_game::settings::Control::PressureFull, Some(0.5));
        assert!((controls::pressure_curve().full - 0.5).abs() < 1e-6);
        controls::set(silica_game::settings::Control::PressureFull, None);
        assert!((controls::pressure_curve().full - 0.40).abs() < 1e-6);
        assert_eq!(PressureCurve::parse("2,1,1"), None);
        assert_eq!(PressureCurve::parse("0.1,0,1"), None);
    }
}
