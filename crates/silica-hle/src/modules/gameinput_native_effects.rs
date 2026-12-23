//! The title's PS5 pad effects (L2, R2, light bar) for the native DualSense.
//!
//! From the original project (`apps/silica/src/vehicle_brake.rs`): the effect sizes,
//! the named brake curves and the brake hints. The title's pad apply is hooked
//! once, by the HID path (`playstation::install_hook`); its hook hands the
//! effect list here while a native pad is connected.
//!
//! The title sends an effect when it changes, and the bridge drops an L2/R2
//! effect it has not heard of for 2 s; [`refresh`] sends the kept ones again
//! from the input poll until the title releases them.

use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use silica_gpu::dualsense::{self, BrakeHint};

const HEAVY: [u8; 10] = [0, 0, 0, 2, 3, 5, 5, 3, 2, 2];
const BRAKE: [u8; 10] = [0, 0, 0, 0, 0, 0, 2, 3, 2, 2];
// Seen both before and after braking. This is not evidence of direction.
const LIGHT: [u8; 10] = [0, 0, 0, 0, 0, 0, 0, 2, 1, 1];
// Paired in a forward brake capture. Neither can request force on its own.
const ALT_LIGHT: [u8; 10] = [0, 0, 0, 0, 0, 0, 2, 2, 1, 1];
const ALT_CONFIRM: [u8; 10] = [0, 0, 0, 0, 0, 2, 3, 3, 2, 2];

/// The R2 stop's strength in a vehicle, as the upstream observer sends it.
pub(crate) const NOTCH_STRENGTH: u16 = u16::MAX / 5;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(super) struct Effect {
    pub kind: u8,
    pub values: [u8; 16],
}

const OFF: Effect = Effect { kind: 2, values: [0; 16] };

impl Effect {
    /// Bytes of the subtype's fields; an unknown effect releases only its target.
    fn size(target: u32, kind: i32) -> Option<usize> {
        Some(match (target, kind) {
            (_, 2) => 0,
            (4, 1) => 3,
            (2 | 3, 3) => 2,
            (2 | 3, 4 | 5) => 3,
            (2 | 3, 7) => 10,
            (2 | 3, 8) => 4,
            (2 | 3, 9) => 11,
            _ => return None,
        })
    }

    fn brake(self) -> bool {
        self.kind == 7 && (self.values[..10] == HEAVY || self.values[..10] == BRAKE)
    }

    fn hint(self, early: bool) -> BrakeHint {
        if !early || self.kind != 7 {
            BrakeHint::None
        } else if self.values[..10] == LIGHT {
            BrakeHint::Prepare
        } else if self.values[..10] == ALT_LIGHT {
            BrakeHint::AlternatePrepare
        } else if self.values[..10] == ALT_CONFIRM {
            BrakeHint::AlternateConfirm
        } else {
            BrakeHint::None
        }
    }
}

/// One effect object of the title's list: its target (2 L2, 3 R2, 4 light),
/// its kind (`None` when the getter could not be checked) and its raw values.
pub(super) type Entry = (u32, Option<i32>, [u8; 16]);

/// The changes in a list: `None` leaves that target alone. `None` for the
/// list (malformed) clears all three.
fn changes(list: Option<&[Entry]>) -> [Option<Effect>; 3] {
    let Some(list) = list else { return [Some(OFF); 3] };
    let mut out = [None; 3];
    for &(target, kind, raw) in list {
        if !(2..=4).contains(&target) {
            continue;
        }
        let slot = &mut out[(target - 2) as usize];
        *slot = Some(OFF);
        let Some(kind) = kind else { continue };
        let Some(n) = Effect::size(target, kind) else { continue };
        if n == 0 {
            continue;
        }
        let mut values = [0; 16];
        values[..n].copy_from_slice(&raw[..n]);
        *slot = Some(Effect { kind: kind as u8, values });
    }
    out
}

struct Kept {
    connection: u64,
    effects: [Option<Effect>; 3],
    /// When L2 and R2 last reached the bridge. Per target: the title runs its apply every frame, mostly with
    /// nothing new, and a held effect must still be sent again before the bridge lets it lapse (2 s).
    sent: [Option<Instant>; 2],
}

static KEPT: Mutex<Kept> = Mutex::new(Kept { connection: 0, effects: [None; 3], sent: [None; 2] });

/// Whether target `i` (0 L2, 1 R2) holds an effect that has not reached the bridge for `every`.
fn due(kept: &Kept, i: usize, every: Duration) -> bool {
    kept.effects[i].is_some() && !kept.sent[i].is_some_and(|t| t.elapsed() < every)
}

fn flag(name: &str) -> bool {
    std::env::var(name).as_deref() == Ok("1")
}

/// `SILICA_DUALSENSE_BRAKE=1`: the named brake curves become the bridge's L2 stop.
fn brakes() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| flag("SILICA_DUALSENSE_BRAKE"))
}

/// `SILICA_DUALSENSE_EARLY_BRAKE=1` (with brakes): prepare L2 between throttle and braking.
fn early() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| brakes() && flag("SILICA_DUALSENSE_EARLY_BRAKE"))
}

fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| flag("SILICA_DUALSENSE_TRACE") || flag("SILICA_PAD_EFFECTS_LOG"))
}

fn send(pad: &dualsense::Sample, i: usize, effect: Effect) {
    // A delayed brake must never become a generic resistance request.
    let output = if i == 0 && effect.brake() { OFF } else { effect };
    dualsense::title_effect(pad, i as u8 + 2, output.kind, output.values);
}

/// The title's effect list after its pad apply ran (`list`: `None` when malformed).
pub(super) fn apply(list: Option<&[Entry]>) {
    let Some(pad) = dualsense::vehicle_pad() else { return };
    let changes = changes(list);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.connection != pad.connection {
        *kept = Kept { connection: pad.connection, effects: [None; 3], sent: [None; 2] };
    }
    for (i, change) in changes.into_iter().enumerate() {
        let Some(effect) = change else { continue };
        if i == 0 && brakes() {
            let strength = if effect.brake() { NOTCH_STRENGTH } else { 0 };
            dualsense::vehicle_brake(&pad, strength, effect.hint(early()));
        }
        send(&pad, i, effect);
        if i < 2 {
            kept.sent[i] = Some(Instant::now());
        }
        if trace() && kept.effects[i] != Some(effect) {
            tracing::info!(target_id = i + 2, kind = effect.kind, curve = ?&effect.values[..11],
                brake = i == 0 && effect.brake(), packet = pad.packet,
                l2 = pad.triggers[0], r2 = pad.triggers[1], "DualSense title effect");
        }
        kept.effects[i] = (effect.kind != OFF.kind).then_some(effect);
    }
}

/// Sends the kept L2/R2 effects again before the bridge lets them lapse.
pub(super) fn refresh(connection: u64) {
    const EVERY: Duration = Duration::from_millis(750);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.connection != connection {
        *kept = Kept { connection, effects: [None; 3], sent: [None; 2] };
        return;
    }
    let due: [bool; 2] = std::array::from_fn(|i| due(&kept, i, EVERY));
    if !due.contains(&true) {
        return;
    }
    let Some(pad) = dualsense::vehicle_pad().filter(|p| p.connection == connection) else { return };
    for i in 0..2 {
        if let (true, Some(effect)) = (due[i], kept.effects[i]) {
            send(&pad, i, effect);
            kept.sent[i] = Some(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_effect_comes_due_by_itself() {
        let effect = Effect { kind: 7, values: [0; 16] };
        let now = Instant::now();
        let mut kept = Kept { connection: 1, effects: [None, Some(effect), None], sent: [None; 2] };
        // Nothing held on L2; R2 never sent.
        assert!(!due(&kept, 0, Duration::from_millis(750)));
        assert!(due(&kept, 1, Duration::from_millis(750)));
        // Sending L2 does not hold back R2's refresh.
        kept.sent[0] = Some(now);
        assert!(due(&kept, 1, Duration::from_millis(750)));
        kept.sent[1] = Some(now);
        assert!(!due(&kept, 1, Duration::from_secs(60)));
        assert!(due(&kept, 1, Duration::ZERO));
    }

    #[test]
    fn changes_copy_only_the_subtype_fields() {
        let raw = [9; 16];
        let list = [(2, Some(3), raw), (3, Some(2), raw), (4, Some(1), raw), (0, Some(3), raw)];
        let [l2, r2, light] = changes(Some(&list));
        assert_eq!(l2, Some(Effect { kind: 3, values: [9, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] }));
        assert_eq!(r2, Some(OFF));
        assert_eq!(light.unwrap().values[..4], [9, 9, 9, 0]);
        assert_eq!(changes(None), [Some(OFF); 3]);
        assert_eq!(changes(Some(&[])), [None; 3]);
        // An unknown kind releases its target.
        assert_eq!(changes(Some(&[(3, Some(6), raw)]))[1], Some(OFF));
    }

    #[test]
    fn brake_curves_and_hints() {
        let mut values = [0; 16];
        values[..10].copy_from_slice(&HEAVY);
        assert!(Effect { kind: 7, values }.brake());
        values[..10].copy_from_slice(&LIGHT);
        let light = Effect { kind: 7, values };
        assert!(!light.brake());
        assert_eq!(light.hint(true), BrakeHint::Prepare);
        assert_eq!(light.hint(false), BrakeHint::None);
    }
}
