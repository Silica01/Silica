//! macOS port: the keyboard, mouse and trackpad controls as they stand now: the settings menu's Controls page
//! (`crate::settings`, `winmac_game::settings::Control`) over the launcher's environment variables. A control left
//! at "default" on the page is as its variable has it. Original Mac work; read by the input poll every 8 ms.
//!
//! - `WINMAC_TRACKPAD_PRESSURE`: `1` while driving, `always`, unset or `0` off.
//! - `WINMAC_TRACKPAD_CURVE=<min>,<full>,<gamma>` (default `0.05,0.4,1`): see `PressureCurve`. The page sets
//!   `min` (Lightest press) and `full` (Full press at).
//! - `WINMAC_TRACKPAD_DOUBLE_BRAKE` (on with the pressure unless `0`), `WINMAC_TRACKPAD_DOUBLE_MS` (350).
//! - `WINMAC_KEYBOARD_DRIVING=1`: W and S are the throttle and the brake at the wheel.
//! - `WINMAC_MOUSE_SENS` (1): the mouse look's speed.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use winmac_game::settings::Control;

use super::PressureCurve;

/// No value from the page: the environment's.
const UNSET: u32 = u32::MAX;
static PAGE: [AtomicU32; 6] = [const { AtomicU32::new(UNSET) }; 6];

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
        let mode = match std::env::var("WINMAC_TRACKPAD_PRESSURE").as_deref().map(str::trim) {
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
            "controls: trackpad pressure throttle (WINMAC_TRACKPAD_PRESSURE: 0 off, 1 while driving, 2 always)"
        );
        mode
    });
    page(Control::TrackpadPressure).map_or(env, |v| (v as u8).min(2))
}

fn env_curve() -> PressureCurve {
    static CURVE: OnceLock<PressureCurve> = OnceLock::new();
    *CURVE.get_or_init(|| match std::env::var("WINMAC_TRACKPAD_CURVE") {
        Ok(text) => PressureCurve::parse(&text).unwrap_or_else(|| {
            tracing::warn!(text, "WINMAC_TRACKPAD_CURVE: not <min>,<full>,<gamma> in range; the default is used");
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
        std::env::var("WINMAC_TRACKPAD_DOUBLE_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(350, |v| v.clamp(100, 1000))
    })
}

/// The double click's window in ms, 0 when the double-click brake is off.
pub(crate) fn double_brake_ms() -> u64 {
    let on = page(Control::DoubleClickBrake).map_or_else(|| !env_off("WINMAC_TRACKPAD_DOUBLE_BRAKE"), |v| v != 0.0);
    if on { env_double_ms() } else { 0 }
}

fn env_keyboard_driving() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("WINMAC_KEYBOARD_DRIVING").is_ok_and(|v| !v.trim().is_empty() && !env_off("WINMAC_KEYBOARD_DRIVING")))
}

/// W and S are the throttle and the brake at the wheel.
pub(crate) fn keyboard_driving() -> bool {
    page(Control::KeyboardDriving).map_or_else(env_keyboard_driving, |v| v != 0.0)
}

/// The mouse look's speed, the page's over `env` (the environment's, `WINMAC_MOUSE_SENS`).
pub(crate) fn mouse_speed(env: f64) -> f64 {
    page(Control::MouseSpeed).map_or(env, |v| f64::from(v).clamp(0.1, 8.0))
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
        Control::MouseSpeed => String::new(),
    }
}
