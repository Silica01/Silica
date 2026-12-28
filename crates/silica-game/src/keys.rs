//! The keyboard and mouse actions the player can bind (the menu's Keys page, the settings file's `[keys]`), the key
//! each has at first, and the keys there are. What an action does: `silica_hle` `gameinput`, its `mapper`.

use crate::settings::{Choice, Page, Setting, Target, When};

const fn c(text: &'static str, value: f64) -> Choice {
    Choice { text, value }
}

/// Every key an action can have, by its Windows virtual key; 0 is none. Letters name a key's place on a US keyboard.
pub const KEYS: &[Choice] = &[
    c("None", 0.0),
    c("Mouse left", 1.0), c("Mouse right", 2.0), c("Mouse middle", 4.0), c("Mouse 4", 5.0), c("Mouse 5", 6.0),
    c("A", 65.0), c("B", 66.0), c("C", 67.0), c("D", 68.0), c("E", 69.0), c("F", 70.0), c("G", 71.0), c("H", 72.0),
    c("I", 73.0), c("J", 74.0), c("K", 75.0), c("L", 76.0), c("M", 77.0), c("N", 78.0), c("O", 79.0), c("P", 80.0),
    c("Q", 81.0), c("R", 82.0), c("S", 83.0), c("T", 84.0), c("U", 85.0), c("V", 86.0), c("W", 87.0), c("X", 88.0),
    c("Y", 89.0), c("Z", 90.0),
    c("0", 48.0), c("1", 49.0), c("2", 50.0), c("3", 51.0), c("4", 52.0), c("5", 53.0), c("6", 54.0), c("7", 55.0),
    c("8", 56.0), c("9", 57.0),
    c("Left Shift", 160.0), c("Right Shift", 161.0), c("Left Ctrl", 162.0), c("Right Ctrl", 163.0),
    c("Left Option", 164.0), c("Right Option", 165.0),
    c("Space", 32.0), c("Enter", 13.0), c("Tab", 9.0), c("Backspace", 8.0), c("Esc", 27.0),
    c("Up", 38.0), c("Down", 40.0), c("Left", 37.0), c("Right", 39.0),
    c("Home", 36.0), c("End", 35.0), c("Page Up", 33.0), c("Page Down", 34.0), c("Delete", 46.0),
    c("Backquote", 192.0), c("Minus", 189.0), c("Equals", 187.0), c("Left bracket", 219.0), c("Right bracket", 221.0),
    c("Backslash", 220.0), c("Semicolon", 186.0), c("Quote", 222.0), c("Comma", 188.0), c("Period", 190.0),
    c("Slash", 191.0),
    c("Num 0", 96.0), c("Num 1", 97.0), c("Num 2", 98.0), c("Num 3", 99.0), c("Num 4", 100.0), c("Num 5", 101.0),
    c("Num 6", 102.0), c("Num 7", 103.0), c("Num 8", 104.0), c("Num 9", 105.0), c("Num times", 106.0),
    c("Num plus", 107.0), c("Num minus", 109.0), c("Num point", 110.0), c("Num divide", 111.0),
    c("F1", 112.0), c("F2", 113.0), c("F3", 114.0), c("F4", 115.0), c("F5", 116.0), c("F6", 117.0), c("F7", 118.0),
    c("F12", 123.0),
];

/// Where an action counts: two actions may share a key when their places do not meet.
pub const ON_FOOT: u8 = 1;
pub const DRIVING: u8 = 2;
pub const FLYING: u8 = 4;
const EVERYWHERE: u8 = ON_FOOT | DRIVING | FLYING;
const ON_THE_GROUND: u8 = ON_FOOT | DRIVING;
const IN_A_VEHICLE: u8 = DRIVING | FLYING;

/// An action as the Keys page has it.
pub struct ActionDef {
    pub action: Action,
    /// Its key at first (a virtual key, 0 for none).
    pub default: u8,
    pub places: u8,
}

macro_rules! actions {
    ($($action:ident $key:literal $label:literal $default:literal $places:ident $about:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Action { $($action),* }

        /// Every action, in the enum's order.
        pub const ACTIONS: &[ActionDef] = &[$(ActionDef { action: Action::$action, default: $default, places: $places }),*];

        /// The Keys page's rows, in the same order.
        pub const KEY_SETTINGS: &[Setting] = &[$(Setting {
            key: $key,
            page: Page::Keys,
            label: $label,
            about: $about,
            target: Target::Key(Action::$action),
            choices: KEYS,
            when: When::Now,
            env: None,
        }),*];
    };
}

actions! {
    Forward "key_forward" "Forward" 0x57 EVERYWHERE "Walks forward; at the wheel the throttle (Controls, W / S at the wheel).";
    Back "key_back" "Back" 0x53 EVERYWHERE "Walks back; at the wheel the brake (Controls, W / S at the wheel).";
    Left "key_left" "Left" 0x41 EVERYWHERE "Walks or steers left.";
    Right "key_right" "Right" 0x44 EVERYWHERE "Walks or steers right.";
    Walk "key_walk" "Walk slowly" 0xA4 ON_FOOT "Held, you walk slowly. How slowly: Controls, Slow walk.";
    Sprint "key_sprint" "Sprint" 0xA0 ON_FOOT "Runs, as Controls, Sprint says. The other Shift key runs too while it has no action of its own.";
    Jump "key_jump" "Jump" 0x20 ON_FOOT "Jumps and climbs.";
    Crouch "key_crouch" "Crouch" 0x43 ON_FOOT "Crouches. The left Ctrl key crouches too while it has no action of its own.";
    Dive "key_dive" "Dive" 0x42 ON_FOOT "Throws yourself to the ground. Needs Controls, Extra keys.";
    Fire "key_fire" "Fire" 0x01 EVERYWHERE "Fires (the right trigger).";
    Aim "key_aim" "Aim" 0x02 EVERYWHERE "Aims (the left trigger).";
    Reload "key_reload" "Reload / cancel" 0x52 EVERYWHERE "Reloads; in menus and vehicles it goes back (B on a pad). Backspace always goes back while it is free.";
    Weapons "key_weapons" "Weapon wheel" 0x09 EVERYWHERE "Held, opens the weapon wheel; the mouse picks (the left bumper).";
    Throw "key_throw" "Quick throw" 0x47 ON_FOOT "Throws or sets off what you carry. Needs Controls, Extra keys.";
    Shoulder "key_shoulder" "Switch shoulder" 0x58 ON_FOOT "Looks over the other shoulder. Needs Controls, Extra keys.";
    Focus "key_focus" "Focus" 0x05 EVERYWHERE "The special ability (both sticks pressed).";
    Cover "key_cover" "Cover" 0x51 ON_FOOT "Takes cover (the right bumper).";
    Interact "key_interact" "Interact" 0x45 ON_THE_GROUND "Uses things (the right bumper).";
    Enter "key_enter" "Enter / leave vehicle" 0x46 EVERYWHERE "Gets into a vehicle and out of it (Y on a pad).";
    LookBehind "key_look_behind" "Look behind" 0x5A EVERYWHERE "Looks behind you (the right stick pressed). The middle mouse button does too while it is free.";
    Camera "key_camera" "Map" 0x56 EVERYWHERE "What View does on a pad: opens the map.";
    Pause "key_pause" "Pause" 0x50 EVERYWHERE "The pause menu. Esc always opens it.";
    Up "key_up" "D-pad up" 0x26 EVERYWHERE "The d-pad's up: the phone, menus.";
    Down "key_down" "D-pad down" 0x28 EVERYWHERE "The d-pad's down.";
    DpadLeft "key_dpad_left" "D-pad left" 0x25 EVERYWHERE "The d-pad's left.";
    DpadRight "key_dpad_right" "D-pad right" 0x27 EVERYWHERE "The d-pad's right.";
    LookUp "key_look_up" "Look up" 0x49 EVERYWHERE "Turns the camera up without the mouse.";
    LookDown "key_look_down" "Look down" 0x4B EVERYWHERE "Turns the camera down without the mouse.";
    LookLeft "key_look_left" "Look left" 0x4A EVERYWHERE "Turns the camera left without the mouse.";
    LookRight "key_look_right" "Look right" 0x4C EVERYWHERE "Turns the camera right without the mouse.";
    MouseStick "key_mouse_stick" "Mouse as right stick" 0xA5 EVERYWHERE "Held, the mouse is the right stick, for minigames that want one.";
    Handbrake "key_handbrake" "Handbrake" 0x20 DRIVING "The handbrake (A on a pad).";
    PadX "key_pad_x" "On foot, X on a pad" 0x54 ON_FOOT "What the title has on X on foot.";
    VehicleX "key_vehicle_x" "Vehicle, X on a pad" 0x58 IN_A_VEHICLE "What the title has on X in a vehicle.";
    Horn "key_horn" "Horn" 0x4E DRIVING "Honks. Without Controls, Extra keys it presses the left stick, a pad's horn.";
    Headlights "key_headlights" "Headlights" 0x48 DRIVING "Switches the headlights. Needs Controls, Extra keys.";
    Nitro "key_nitro" "Nitro" 0x00 DRIVING "The car's boost. Needs Controls, Extra keys.";
    LeanForward "key_lean_forward" "Lean forward" 0xA0 DRIVING "Leans forward on a bike, with W / S at the wheel on.";
    LeanBack "key_lean_back" "Lean back" 0xA2 DRIVING "Leans back on a bike, with W / S at the wheel on.";
    PitchForward "key_pitch_forward" "Nose down" 0xA0 FLYING "Puts the nose down, with W / S at the wheel on.";
    PitchBack "key_pitch_back" "Nose up" 0xA2 FLYING "Pulls the nose up, with W / S at the wheel on.";
    YawLeft "key_yaw_left" "Turn nose left" 0x51 FLYING "Turns the nose left. Needs Controls, Extra keys.";
    YawRight "key_yaw_right" "Turn nose right" 0x45 FLYING "Turns the nose right. Needs Controls, Extra keys.";
    RollLeft "key_roll_left" "Roll left" 0x00 FLYING "Rolls left. With both roll keys set, Left and Right no longer roll.";
    RollRight "key_roll_right" "Roll right" 0x00 FLYING "Rolls right. With both roll keys set, Left and Right no longer roll.";
    FlightFire "key_flight_fire" "Aircraft weapons" 0x00 FLYING "Fires an aircraft's weapons. Needs Controls, Extra keys.";
    Gear "key_gear" "Landing gear" 0x47 FLYING "Landing gear up or down (the left stick pressed).";
    PartLeft "key_part_left" "Left trigger, part way" 0x55 EVERYWHERE "Held, the left trigger part way: 7 less, 8 more. For minigames that want a steady trigger.";
    PartRight "key_part_right" "Right trigger, part way" 0x4F EVERYWHERE "Held, the right trigger part way: 9 less, 0 more. For minigames that want a steady trigger.";
    Slower "key_slower" "Mouse look slower" 0xDB EVERYWHERE "One step slower on Controls, Mouse look speed.";
    Faster "key_faster" "Mouse look faster" 0xDD EVERYWHERE "One step faster on Controls, Mouse look speed.";
    FootKeys "key_foot_keys" "On-foot keys" 0x74 EVERYWHERE "In a vehicle: switches to the keys on foot and back, for a minigame inside one.";
}

/// How many actions there are.
pub const COUNT: usize = ACTIONS.len();

/// A key's name.
pub const fn name(vk: u8) -> &'static str {
    let mut i = 0;
    while i < KEYS.len() {
        if KEYS[i].value as u8 == vk {
            return KEYS[i].text;
        }
        i += 1;
    }
    "None"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_keys_exist_and_do_not_meet() {
        for (i, a) in ACTIONS.iter().enumerate() {
            assert_eq!(a.action as usize, i);
            assert!(KEYS.iter().any(|k| k.value as u8 == a.default), "{:?}", a.action);
            for b in &ACTIONS[..i] {
                assert!(a.default == 0 || a.default != b.default || a.places & b.places == 0, "{:?} and {:?}", a.action, b.action);
            }
        }
    }
}
