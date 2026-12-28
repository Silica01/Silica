//! macOS port: the keyboard, mouse and trackpad controls as they stand now: the settings menu's Controls page
//! (`crate::settings`, `silica_game::settings::Control`) over the launcher's environment variables. A control left
//! at "default" on the page is as its variable has it. Original Mac work; read by the input poll every 8 ms.
//!
//! - `SILICA_TRACKPAD_PRESSURE`: `1` while driving, `always`, unset or `0` off.
//! - `SILICA_TRACKPAD_CURVE=<min>,<full>,<gamma>` (default `0.05,0.4,1`): see `PressureCurve`. The page sets
//!   `min` (Lightest press) and `full` (Full press at).
//! - `SILICA_TRACKPAD_DOUBLE_BRAKE` (on with the pressure unless `0`), `SILICA_TRACKPAD_DOUBLE_MS` (350).
//! - `SILICA_KEYBOARD_DRIVING=1`: W and S are the throttle and the brake at the wheel.
//! - `SILICA_MOUSE_SENS` (1): the mouse look's speed.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};

use silica_game::keys::{self, ACTIONS, Action};
use silica_game::settings::Control;

use super::PressureCurve;

/// No value from the page: the environment's.
const UNSET: u32 = u32::MAX;
static PAGE: [AtomicU32; Control::COUNT] = [const { AtomicU32::new(UNSET) }; Control::COUNT];
/// Each action's key from the page, or [`FIRST`].
static KEYS: [AtomicU16; keys::COUNT] = [const { AtomicU16::new(FIRST) }; keys::COUNT];
/// No key from the page: the action's first one.
const FIRST: u16 = u16::MAX;

fn slot(control: Control) -> &'static AtomicU32 {
    &PAGE[control as usize]
}

/// The page's value for `control` (`None`: "default", the environment's).
pub(crate) fn set(control: Control, value: Option<f64>) {
    let bits = value.map_or(UNSET, |v| (v as f32).to_bits());
    if slot(control).swap(bits, Ordering::Relaxed) != bits {
        tracing::info!(?control, ?value, "controls: set (settings menu)");
    }
}

fn page(control: Control) -> Option<f32> {
    let bits = slot(control).load(Ordering::Relaxed);
    (bits != UNSET).then(|| f32::from_bits(bits))
}

fn env_off(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false"))
}

/// The pressure throttle: 0 off, 1 while driving, 2 always.
pub(crate) fn pressure_mode() -> u8 {
    static ENV: OnceLock<u8> = OnceLock::new();
    let env = *ENV.get_or_init(|| {
        let mode = match std::env::var("SILICA_TRACKPAD_PRESSURE").as_deref().map(str::trim) {
            Ok("always") => 2,
            Ok("" | "0" | "off" | "false") | Err(_) => 0,
            Ok(_) => 1,
        };
        tracing::info!(
            mode,
            curve = ?env_curve(),
            double_brake_ms = env_double_ms(),
            keyboard_driving = env_keyboard_driving(),
            seat_known = crate::vehicle_seat::known(),
            "controls: trackpad pressure throttle (SILICA_TRACKPAD_PRESSURE: 0 off, 1 while driving, 2 always)"
        );
        mode
    });
    page(Control::TrackpadPressure).map_or(env, |v| (v as u8).min(2))
}

fn env_curve() -> PressureCurve {
    static CURVE: OnceLock<PressureCurve> = OnceLock::new();
    *CURVE.get_or_init(|| match std::env::var("SILICA_TRACKPAD_CURVE") {
        Ok(text) => PressureCurve::parse(&text).unwrap_or_else(|| {
            tracing::warn!(text, "SILICA_TRACKPAD_CURVE: not <min>,<full>,<gamma> in range; the default is used");
            PressureCurve::default()
        }),
        Err(_) => PressureCurve::default(),
    })
}

/// Pressure to trigger, with the page's lightest and full presses over the environment's.
pub(super) fn pressure_curve() -> PressureCurve {
    let mut curve = env_curve();
    if let Some(min) = page(Control::PressureMin) {
        curve.min = min.clamp(0.0, 1.0);
    }
    if let Some(full) = page(Control::PressureFull) {
        curve.full = full.clamp(0.05, 1.0);
    }
    curve
}

fn env_double_ms() -> u64 {
    static MS: OnceLock<u64> = OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("SILICA_TRACKPAD_DOUBLE_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(350, |v| v.clamp(100, 1000))
    })
}

/// The double click's window in ms, 0 when the double-click brake is off.
pub(crate) fn double_brake_ms() -> u64 {
    let on = page(Control::DoubleClickBrake).map_or_else(|| !env_off("SILICA_TRACKPAD_DOUBLE_BRAKE"), |v| v != 0.0);
    if on { env_double_ms() } else { 0 }
}

fn env_keyboard_driving() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("SILICA_KEYBOARD_DRIVING").is_ok_and(|v| !v.trim().is_empty() && !env_off("SILICA_KEYBOARD_DRIVING")))
}

/// W and S are the throttle and the brake at the wheel.
pub(crate) fn keyboard_driving() -> bool {
    page(Control::KeyboardDriving).map_or_else(env_keyboard_driving, |v| v != 0.0)
}

/// The mouse look's speed, the page's over `env` (the environment's, `SILICA_MOUSE_SENS`).
pub(crate) fn mouse_speed(env: f64) -> f64 {
    page(Control::MouseSpeed).map_or(env, |v| f64::from(v).clamp(0.1, 8.0))
}

/// The page's key for `action` (`None`: the one it has at first; 0: none).
pub(crate) fn set_key(action: Action, vk: Option<u8>) {
    KEYS[action as usize].store(vk.map_or(FIRST, u16::from), Ordering::Relaxed);
}

/// The key of `action`, 0 for none.
pub(crate) fn key(action: Action) -> u8 {
    match KEYS[action as usize].load(Ordering::Relaxed) {
        FIRST => ACTIONS[action as usize].default,
        vk => vk as u8,
    }
}

/// The other actions on the same key where `action` counts.
fn sharing(action: Action) -> Vec<Action> {
    let vk = key(action);
    let places = ACTIONS[action as usize].places;
    ACTIONS.iter().filter(|d| vk != 0 && d.action != action && d.places & places != 0 && key(d.action) == vk).map(|d| d.action).collect()
}

/// The menu's line for a key: what else is on it.
pub(crate) fn key_status(action: Action) -> String {
    let label = |a: Action| keys::KEY_SETTINGS[a as usize].label;
    match (key(action), sharing(action).as_slice()) {
        (_, []) => String::new(),
        (vk, others) => format!("{} is also {}.", keys::name(vk), others.iter().map(|&a| label(a)).collect::<Vec<_>>().join(", ")),
    }
}

/// How a control the launcher has no variable for stands: the page's value or its default.
pub(crate) fn value(control: Control) -> f64 {
    page(control).map_or(
        match control {
            Control::MouseDirect | Control::MenuMouse | Control::ExtraKeys | Control::Scroll | Control::WheelSpeed | Control::MouseSpeed => 1.0,
            Control::WalkScale => 0.42,
            Control::GasFall => 250.0,
            Control::Centre => 2.0,
            Control::Sprint => 4.0,
            _ => 0.0,
        },
        f64::from,
    )
}

pub(crate) fn on(control: Control) -> bool {
    value(control) != 0.0
}

/// A line for the menu: how the control stands now.
pub(crate) fn status(control: Control) -> String {
    match control {
        Control::TrackpadPressure => match pressure_mode() {
            0 => "Off: a click is a full press.".to_owned(),
            1 if !crate::vehicle_seat::known() => "While driving, but the seat is not known for this build: off.".to_owned(),
            1 => format!("While driving; now {:?}.", crate::vehicle_seat::seat()),
            _ => "Always.".to_owned(),
        },
        Control::PressureFull | Control::PressureMin => {
            let c = pressure_curve();
            format!("The lightest click gives {:.0}%, {:.0}% of the force gives all of it.", c.min * 100.0, c.full * 100.0)
        }
        Control::DoubleClickBrake => match double_brake_ms() {
            0 => "Off.".to_owned(),
            ms => format!("On: a second click within {ms} ms, held, brakes."),
        },
        Control::KeyboardDriving => if keyboard_driving() { "On." } else { "Off: W and S are the stick." }.to_owned(),
        Control::MouseDirect if !crate::play_hooks::look_ready() => "Not for this build of the title: the mouse is the right stick.".to_owned(),
        Control::ExtraKeys if !crate::play_hooks::actions_ready() => "Not for this build of the title: these keys do nothing.".to_owned(),
        Control::Centre if !crate::play_hooks::centre_ready() => "Not for this build of the title: as the title does.".to_owned(),
        _ => String::new(),
    }
}
