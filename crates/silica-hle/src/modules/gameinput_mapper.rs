//! The keyboard and the mouse as the title gets them: every bound key (`silica_game::keys`, the menu's Keys page)
//! turned into the stand-in pad's buttons and sticks, into the camera's own look input, or into one of the title's
//! actions that no pad button has alone (`crate::play_hooks`), by where the player is: on foot, at a wheel, flying,
//! in a menu or on the map. Original work; asked once at each poll of the input.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use silica_game::keys::{ACTIONS, Action, DRIVING, FLYING, ON_FOOT};
use silica_game::settings::Control;

use super::controls::{self, key};
use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER, RIGHT_STICK, UP, VIEW, X, Y, mouse_velocity_stick,
};
use crate::play_hooks::{self, NATIVES, Native};
use crate::vehicle_seat::Seat;

/// Radians the camera turns for one point of the mouse, at a speed of 1.
const LOOK_PER_POINT: f64 = 0.0022;
/// How long a button pressed for the player stays down, and up before the next.
const PULSE_US: u64 = 60_000;
/// Between two steps of the mouse wheel in the weapon wheel, and between drawing a weapon and putting it away: a
/// trackpad's swipe is many small steps.
const SCROLL_US: u64 = 140_000;
const DRAW_US: u64 = 600_000;
/// The camera a load ends with, and the one that comes when nobody plays, wake for a stick alone. So after a time
/// without a camera, or this long without a key or the mouse, the mouse's first motion leans the stick for a moment.
const REST_US: u64 = 20_000_000;
const NO_CAMERA_US: u64 = 1_000_000;
const WAKE_US: u64 = 120_000;
const WAKE: f64 = 0.6;
/// The mouse's way for one step in a menu, in points.
const MENU_STEP: (f64, f64) = (140.0, 55.0);
/// A press of the mouse that moved less than this was a click, not a drag.
const DRAG: f64 = 6.0;
/// The map's window in points, about: the title's map takes shares of it.
const MAP_SIZE: (f64, f64) = (1400.0, 800.0);
/// The part-way triggers: where each starts, and how fast the digits move it, a second.
const PART_START: f32 = 0.5;
const PART_PER_SECOND: f32 = 0.6;

/// The mouse at one poll: motion in points (right and down), the wheel, what each trigger's button gives (a trackpad's
/// pressure), and the buttons held (bit 0 left, 1 right, 2 middle, 3 and 4 the side ones).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Mouse {
    pub(super) dx: f64,
    pub(super) dy: f64,
    pub(super) scroll: f64,
    pub(super) left: f32,
    pub(super) right: f32,
    pub(super) buttons: u32,
    /// The mouse is the title's (its window was clicked).
    pub(super) captured: bool,
    /// The environment's speed and the title's stick dead zone.
    pub(super) speed: f64,
    pub(super) deadzone: f64,
}

/// The mouse's buttons as virtual keys.
pub(super) const MOUSE_KEYS: [u8; 5] = [1, 2, 4, 5, 6];

impl Mouse {
    pub(super) fn keys(&self) -> impl Iterator<Item = u8> + '_ {
        MOUSE_KEYS.iter().enumerate().filter(|(i, _)| self.captured && self.buttons & 1 << i != 0).map(|(_, vk)| *vk)
    }
}

/// Where the player is, as input needs it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Place {
    pub(super) seat: Seat,
    /// The forward and back keys are the pedals in a vehicle.
    pub(super) pedals: bool,
    /// A menu or the map has the screen.
    pub(super) menu: bool,
}

impl Place {
    pub(super) fn now() -> Place {
        Place {
            seat: crate::vehicle_seat::seat(),
            pedals: controls::keyboard_driving(),
            menu: crate::vehicle_seat::in_menu(),
        }
    }
}

/// Buttons pressed for the player one after the other: down for [`PULSE_US`], up as long.
#[derive(Default)]
struct Pulses {
    waiting: Vec<u32>,
    /// The one going on, and when it started.
    on: Option<(u32, u64)>,
}

impl Pulses {
    fn press(&mut self, button: u32) {
        if self.waiting.len() < 3 {
            self.waiting.push(button);
        }
    }

    fn poll(&mut self, now: u64) -> u32 {
        if let Some((button, at)) = self.on {
            match now.saturating_sub(at) {
                t if t < PULSE_US => return button,
                t if t < 2 * PULSE_US => return 0,
                _ => self.on = None,
            }
        }
        if self.waiting.is_empty() {
            return 0;
        }
        let button = self.waiting.remove(0);
        self.on = Some((button, now));
        button
    }
}

pub(super) struct Mapper {
    pub(super) mouse: Mouse,
    last: u64,
    natives: [f32; NATIVES],
    /// What was held at the last poll, for the keys that act when they go down.
    held: Vec<u8>,
    place: Place,
    /// Mouse buttons down when the place changed: nothing until they are let go.
    stale: Vec<u8>,
    /// The on-foot keys in a vehicle.
    foot_keys: bool,
    pulses: Pulses,
    sprint_since: Option<u64>,
    gas: f32,
    part: (f32, f32),
    /// The mouse wheel's weapon change going on: which, and when it started.
    scroll: Option<(Option<Native>, u64)>,
    /// Smoothed speed of the mouse as a stick, in points a second.
    speed: (f64, f64),
    /// The camera may be one that sleeps; when the mouse began to wake it; the last key, motion or menu, and the last
    /// time a camera (or a menu) was there.
    asleep: bool,
    waking: u64,
    active: u64,
    camera: u64,
    /// In menus: the way towards the next step, and how far a press has been dragged.
    way: (f64, f64),
    dragged: f64,
}

impl Default for Mapper {
    fn default() -> Self {
        Mapper {
            mouse: Mouse::default(),
            last: 0,
            natives: [0.0; NATIVES],
            held: Vec::new(),
            place: Place::default(),
            stale: Vec::new(),
            foot_keys: false,
            pulses: Pulses::default(),
            sprint_since: None,
            gas: 0.0,
            part: (PART_START, PART_START),
            scroll: None,
            speed: (0.0, 0.0),
            asleep: true,
            waking: 0,
            active: 0,
            camera: 0,
            way: (0.0, 0.0),
            dragged: 0.0,
        }
    }
}

/// Keys that do something besides the bound ones, while no action has them.
const SPARE: [(u8, Action); 4] = [
    (0xA1, Action::Sprint),
    (0xA2, Action::Crouch),
    (0x1B, Action::Pause),
    (0x04, Action::LookBehind),
];
/// Enter confirms whatever it is bound to.
const ENTER: u8 = 0x0D;
/// [`Control::Sprint`]: the title's sprint itself, no pad button (A where that cannot be reached).
const SPRINT_DIRECT: u32 = 4;
/// Backspace goes back while it is free.
const BACKSPACE: u8 = 0x08;

impl Mapper {
    /// The stand-in pad for the keys held (`keys`, the mouse's buttons among them) at `now` (microseconds).
    pub(super) fn pad(&mut self, keys: &[u8], now: u64, place: Place) -> PadState {
        let dt = if self.last == 0 { 0.008 } else { (now.saturating_sub(self.last) as f32 * 1e-6).clamp(0.001, 0.1) };
        self.last = now;
        let mouse = std::mem::take(&mut self.mouse);
        if (place.menu, place.seat) != (self.place.menu, self.place.seat) {
            self.stale = keys.iter().copied().filter(|vk| MOUSE_KEYS.contains(vk)).collect();
            (self.way, self.dragged, self.speed) = ((0.0, 0.0), 0.0, (0.0, 0.0));
            self.held.retain(|vk| !MOUSE_KEYS.contains(vk));
            if place.seat != self.place.seat {
                self.foot_keys = false;
            }
        }
        self.place = place;
        self.stale.retain(|vk| keys.contains(vk));
        let keys: Vec<u8> = keys.iter().copied().filter(|vk| !self.stale.contains(vk)).collect();
        let pressed = |a: Action, held: &[u8]| {
            let vk = key(a);
            vk != 0 && keys.contains(&vk) && !held.contains(&vk)
        };
        if pressed(Action::FootKeys, &self.held) && place.seat != Seat::None {
            self.foot_keys = !self.foot_keys;
            tracing::info!(on = self.foot_keys, "keys: the on-foot keys in a vehicle");
        }
        for (action, up) in [(Action::Slower, false), (Action::Faster, true)] {
            if pressed(action, &self.held) {
                crate::settings::step(Control::MouseSpeed, up);
            }
        }

        let here = match place.seat {
            _ if place.menu || self.foot_keys => ON_FOOT,
            Seat::Driver => DRIVING,
            Seat::AircraftPilot => FLYING,
            Seat::None | Seat::Passenger => ON_FOOT,
        };
        let bound = |vk: u8| ACTIONS.iter().any(|d| d.places & here != 0 && key(d.action) == vk);
        let down = |vk: u8| match vk {
            0 => 0.0,
            // In a menu the mouse's buttons are the menu's (below).
            1..=6 if place.menu && controls::on(Control::MenuMouse) => 0.0,
            1 if !self.stale.contains(&1) => mouse.left,
            2 if !self.stale.contains(&2) => mouse.right,
            _ => f32::from(u8::from(keys.contains(&vk))),
        };
        let on = |a: Action| {
            if ACTIONS[a as usize].places & here == 0 {
                return 0.0;
            }
            let spare = SPARE.iter().filter(|(vk, of)| *of == a && !bound(*vk)).map(|(vk, _)| down(*vk)).fold(0.0, f32::max);
            down(key(a)).max(spare)
        };
        let is = |a: Action| on(a) > 0.0;
        let two = |more: Action, less: Action| on(more) - on(less);
        let extra = controls::on(Control::ExtraKeys) && play_hooks::actions_ready();
        // Walking around, these four are the title's own actions: which pad button each is on depends on the control
        // scheme picked in the title.
        let own = place.seat == Seat::None && !place.menu && play_hooks::actions_ready();
        let mut native = |n: Native, v: f32| {
            let slot = &mut self.natives[n as usize];
            if v.abs() > slot.abs() {
                *slot = v;
            }
        };

        let mut pad = PadState {
            left_x: two(Action::Right, Action::Left),
            left_y: two(Action::Forward, Action::Back),
            right_x: two(Action::LookRight, Action::LookLeft),
            right_y: two(Action::LookUp, Action::LookDown),
            ..PadState::default()
        };
        // Part-way triggers: their digits are nobody else's while they are held.
        let digits = keys.iter().any(|vk| (b'0'..=b'9').contains(vk)) && (is(Action::PartLeft) || is(Action::PartRight));
        for (action, level, less, more) in
            [(Action::PartLeft, &mut self.part.0, b'7', b'8'), (Action::PartRight, &mut self.part.1, b'9', b'0')]
        {
            if is(action) {
                let way = f32::from(u8::from(keys.contains(&more))) - f32::from(u8::from(keys.contains(&less)));
                *level = (*level + way * PART_PER_SECOND * dt).clamp(0.05, 1.0);
            } else {
                *level = PART_START;
            }
        }
        if is(Action::PartLeft) {
            pad.left_trigger = self.part.0;
        }
        if is(Action::PartRight) {
            pad.right_trigger = self.part.1;
        }

        let mut press = |a: Action, button: u32| {
            let digit = (b'0'..=b'9').contains(&key(a));
            if is(a) && !(digits && digit) {
                pad.buttons |= button;
            }
        };
        if own {
            native(Native::Reload, down(key(Action::Reload)));
            native(Native::Jump, on(Action::Jump));
            native(Native::Duck, on(Action::Crouch));
        } else {
            press(Action::Reload, B);
            press(Action::Jump, X);
            press(Action::Crouch, LEFT_STICK);
        }
        press(Action::Weapons, LEFT_SHOULDER);
        press(Action::Interact, RIGHT_SHOULDER);
        press(Action::Enter, Y);
        press(Action::LookBehind, RIGHT_STICK);
        press(Action::Camera, VIEW);
        press(Action::Pause, MENU);
        press(Action::Up, UP);
        press(Action::Down, DOWN);
        press(Action::DpadLeft, LEFT);
        press(Action::DpadRight, RIGHT);
        press(Action::Focus, LEFT_STICK | RIGHT_STICK);
        press(Action::PadX, X);
        press(Action::Cover, RIGHT_SHOULDER);
        press(Action::Handbrake, A);
        press(Action::VehicleX, X);
        press(Action::Gear, LEFT_STICK);
        if !extra {
            press(Action::Horn, LEFT_STICK);
        }
        if keys.contains(&ENTER) && !bound(ENTER) {
            pad.buttons |= A;
        }
        if keys.contains(&BACKSPACE) && !bound(BACKSPACE) {
            pad.buttons |= B;
        }

        let (fire, aim) = (on(Action::Fire), on(Action::Aim));
        let pedals = place.pedals && here & (DRIVING | FLYING) != 0;
        if here == DRIVING && pedals && extra && controls::pressure_mode() == 0 {
            // The pedals are the keys': the mouse aims and fires from the car.
            for (v, car, boat) in [(fire, Native::CarAttack, Native::BoatAttack), (aim, Native::CarAim, Native::BoatAim)] {
                native(car, v);
                native(boat, v);
            }
        } else {
            pad.right_trigger = pad.right_trigger.max(fire);
            pad.left_trigger = pad.left_trigger.max(aim);
        }

        if here == ON_FOOT {
            if is(Action::Walk) && !place.menu {
                let scale = controls::value(Control::WalkScale) as f32;
                (pad.left_x, pad.left_y) = (pad.left_x * scale, pad.left_y * scale);
            }
            if is(Action::Sprint) {
                let since = *self.sprint_since.get_or_insert(now);
                let t = now.saturating_sub(since);
                let way = controls::value(Control::Sprint) as u32;
                if way == SPRINT_DIRECT && own {
                    native(Native::Sprint, 1.0);
                }
                pad.buttons |= match way {
                    _ if place.menu => A,
                    SPRINT_DIRECT if own => 0,
                    1 if t % (2 * PULSE_US) < PULSE_US => A,
                    2 => LEFT_STICK,
                    3 if t < PULSE_US => LEFT_STICK,
                    1 | 3 => 0,
                    _ => A,
                };
            } else {
                self.sprint_since = None;
            }
            if extra && !place.menu {
                for n in [Native::ThrowAim, Native::Detonate, Native::ScopedDetonate] {
                    native(n, on(Action::Throw));
                }
                native(Native::Shoulder, on(Action::Shoulder));
                native(Native::Dive, on(Action::Dive));
            }
        } else {
            self.sprint_since = None;
        }
        if extra && here == DRIVING {
            native(Native::Headlights, on(Action::Headlights));
            native(Native::Horn, on(Action::Horn));
            native(Native::Nitro, on(Action::Nitro));
        }

        if pedals {
            let gas = on(Action::Forward);
            let (rise, fall) = (controls::value(Control::GasRise) as f32, controls::value(Control::GasFall) as f32);
            self.gas = if rise == 0.0 || here == FLYING {
                gas
            } else if gas > self.gas {
                (self.gas + dt * 1000.0 / rise).min(gas)
            } else if fall == 0.0 {
                gas
            } else {
                (self.gas - dt * 1000.0 / fall).max(gas)
            };
            pad.right_trigger = pad.right_trigger.max(self.gas);
            pad.left_trigger = pad.left_trigger.max(on(Action::Back));
            pad.left_y = if here == FLYING {
                two(Action::PitchForward, Action::PitchBack)
            } else {
                two(Action::LeanForward, Action::LeanBack)
            };
        } else {
            self.gas = 0.0;
        }
        if here == FLYING {
            if key(Action::RollLeft) != 0 && key(Action::RollRight) != 0 {
                pad.left_x = two(Action::RollRight, Action::RollLeft);
            }
            if extra {
                // A helicopter's and a plane's are two actions; the title reads the one the aircraft has.
                for n in [Native::YawLeft, Native::PlaneYawLeft] {
                    native(n, on(Action::YawLeft));
                }
                for n in [Native::YawRight, Native::PlaneYawRight] {
                    native(n, on(Action::YawRight));
                }
                native(Native::FlyAttack, on(Action::FlightFire));
                native(Native::PlaneAttack, on(Action::FlightFire));
            }
        }

        if place.menu || play_hooks::camera_takes_look() {
            self.camera = now;
        }
        if now.saturating_sub(self.camera) > NO_CAMERA_US || now.saturating_sub(self.active) > REST_US {
            self.asleep = true;
        } else if pad.left_x != 0.0 || pad.left_y != 0.0 || pad.right_x != 0.0 || pad.right_y != 0.0 {
            self.asleep = false;
        }
        if place.menu || !keys.is_empty() || mouse.dx != 0.0 || mouse.dy != 0.0 {
            self.active = now;
        }

        // The mouse.
        let wheel = is(Action::Weapons) && !place.menu;
        let as_stick = wheel || is(Action::MouseStick) || !controls::on(Control::MouseDirect);
        if !mouse.captured {
            self.speed = (0.0, 0.0);
        } else if place.menu {
            if controls::on(Control::MenuMouse) {
                pad.buttons |= self.menu_mouse(&mouse, &keys);
            }
        } else {
            let up = if controls::on(Control::InvertY) { mouse.dy } else { -mouse.dy };
            if mouse.dx != 0.0 || mouse.dy != 0.0 {
                play_hooks::mouse_moved();
            }
            if !as_stick && play_hooks::camera_takes_look() {
                let speed = controls::mouse_speed(mouse.speed) * LOOK_PER_POINT;
                play_hooks::look_by(mouse.dx * speed, up * speed);
                self.speed = (0.0, 0.0);
                let length = mouse.dx.hypot(up);
                if self.asleep && length > 0.0 {
                    (self.asleep, self.waking) = (false, now);
                }
                if length > 0.0 && now.saturating_sub(self.waking) < WAKE_US {
                    (pad.right_x, pad.right_y) = ((mouse.dx / length * WAKE) as f32, (up / length * WAKE) as f32);
                }
            } else {
                let speed = if wheel { controls::value(Control::WheelSpeed) } else { controls::mouse_speed(mouse.speed) };
                let (x, y) = self.stick(mouse.dx, -up, f64::from(dt), speed, mouse.deadzone);
                pad.right_x = (pad.right_x + x).clamp(-1.0, 1.0);
                pad.right_y = (pad.right_y + y).clamp(-1.0, 1.0);
            }
            self.weapon_wheel(mouse.scroll, wheel, extra, now);
        }
        play_hooks::set_centre(controls::value(Control::Centre) as u32);
        pad.buttons |= self.pulses.poll(now);
        self.held = keys;
        pad
    }

    /// The mouse as the right stick: its speed over the last 25 ms, so motion between two frames is not lost.
    fn stick(&mut self, dx: f64, dy: f64, dt: f64, speed: f64, deadzone: f64) -> (f32, f32) {
        let alpha = 1.0 - (-dt / 0.025).exp();
        self.speed.0 += (dx / dt - self.speed.0) * alpha;
        self.speed.1 += (dy / dt - self.speed.1) * alpha;
        if self.speed.0.hypot(self.speed.1) < 2.0 {
            self.speed = (0.0, 0.0);
        }
        mouse_velocity_stick(self.speed.0, self.speed.1, speed, deadzone)
    }

    /// The mouse wheel in play.
    fn weapon_wheel(&mut self, scroll: f64, wheel: bool, extra: bool, now: u64) {
        let mode = controls::value(Control::Scroll) as u32;
        if scroll != 0.0 && mode != 0 {
            if mode == 2 || !extra {
                self.pulses.press(if scroll > 0.0 { LEFT_SHOULDER } else { RIGHT_SHOULDER });
            } else if self.scroll.is_none() {
                let which = match (wheel, scroll > 0.0) {
                    // The console's title does nothing for its next and last weapon: a tap of the weapon wheel's
                    // button draws the weapon or puts it away.
                    (false, _) => {
                        self.pulses.press(LEFT_SHOULDER);
                        None
                    }
                    (true, true) => Some(Native::WheelPrev),
                    (true, false) => Some(Native::WheelNext),
                };
                self.scroll = Some((which, now));
            }
        }
        if let Some((which, at)) = self.scroll {
            match now.saturating_sub(at) {
                t if t < PULSE_US => {
                    if let Some(which) = which {
                        self.natives[which as usize] = 1.0;
                    }
                }
                t if t >= if which.is_some() { SCROLL_US } else { DRAW_US } => self.scroll = None,
                _ => {}
            }
        }
    }

    /// The mouse in a menu or on the map: the buttons it presses.
    fn menu_mouse(&mut self, mouse: &Mouse, keys: &[u8]) -> u32 {
        let left = keys.contains(&1);
        let map = map_is_open();
        if left {
            self.dragged += mouse.dx.hypot(mouse.dy);
        } else if self.held.contains(&1) && self.dragged < DRAG {
            // A click counts when it is let go: until then it may be a drag.
            self.pulses.press(A);
        }
        if !left {
            self.dragged = 0.0;
        }
        if map {
            // Dragged, the map goes with the mouse; else the cursor in its middle does.
            let sign = if left { 1.0 } else { -1.0 };
            move_map(sign * mouse.dx / MAP_SIZE.0, sign * mouse.dy / MAP_SIZE.1, mouse.scroll.clamp(-3.0, 3.0) * 0.03);
        } else if !left {
            self.way = (self.way.0 + mouse.dx, self.way.1 + mouse.dy);
            let step = if self.way.1.abs() >= MENU_STEP.1 {
                if self.way.1 > 0.0 { DOWN } else { UP }
            } else if self.way.0.abs() >= MENU_STEP.0 {
                if self.way.0 > 0.0 { RIGHT } else { LEFT }
            } else {
                0
            };
            if step != 0 {
                self.way = (0.0, 0.0);
                self.pulses.press(step);
            }
            if mouse.scroll != 0.0 && self.pulses.waiting.is_empty() {
                self.pulses.press(if mouse.scroll > 0.0 { UP } else { DOWN });
            }
        }
        [(2, B), (4, X), (5, LEFT_SHOULDER), (6, RIGHT_SHOULDER)]
            .iter()
            .filter(|(vk, _)| keys.contains(vk))
            .fold(0, |all, (_, button)| all | button)
    }

    /// A real pad in an aircraft, with "Pad bumpers turn the nose": the bumpers yaw, X is the weapon wheel, A fires.
    pub(super) fn bumper_yaw(&mut self, pad: &mut PadState, place: Place) {
        if place.seat != Seat::AircraftPilot || place.menu || !controls::on(Control::BumperYaw) || !play_hooks::actions_ready() {
            return;
        }
        let was = pad.buttons;
        pad.buttons &= !(LEFT_SHOULDER | RIGHT_SHOULDER | X);
        for (button, natives) in [
            (LEFT_SHOULDER, &[Native::YawLeft, Native::PlaneYawLeft][..]),
            (RIGHT_SHOULDER, &[Native::YawRight, Native::PlaneYawRight]),
            (A, &[Native::FlyAttack, Native::PlaneAttack]),
        ] {
            if was & button != 0 {
                natives.iter().for_each(|&n| self.natives[n as usize] = 1.0);
            }
        }
        if was & X != 0 {
            pad.buttons |= LEFT_SHOULDER;
        }
    }

    /// Hands the title's actions their values of this poll.
    pub(super) fn publish(&mut self) {
        play_hooks::want(&std::mem::replace(&mut self.natives, [0.0; NATIVES]));
    }
}

/// The map's motion since it last asked (shares of its window, and zoom), and when it did, in microseconds.
static MAP: Mutex<[f64; 3]> = Mutex::new([0.0; 3]);
static MAP_ASKED: AtomicU64 = AtomicU64::new(0);

fn map_is_open() -> bool {
    let asked = MAP_ASKED.load(Ordering::Relaxed);
    asked != 0 && super::now().saturating_sub(asked) < 200_000
}

fn move_map(x: f64, y: f64, zoom: f64) {
    let mut m = MAP.lock().unwrap_or_else(|e| e.into_inner());
    *m = [(m[0] + x).clamp(-0.2, 0.2), (m[1] + y).clamp(-0.2, 0.2), (m[2] + zoom).clamp(-0.2, 0.2)];
}

/// The mouse's motion for the open map, asked by its camera once a frame.
pub fn map_motion() -> [f32; 3] {
    MAP_ASKED.store(super::now().max(1), Ordering::Relaxed);
    std::mem::take(&mut *MAP.lock().unwrap_or_else(|e| e.into_inner())).map(|v| v as f32)
}

/// Each pad control's keys as bound now, for the title's button pictures (`silica_game::prompts`).
pub fn prompt_keys() -> Vec<(silica_game::prompts::PadControl, Vec<u8>)> {
    use silica_game::prompts::PadControl as P;
    let k = |actions: &[Action]| actions.iter().map(|&a| key(a)).filter(|&vk| vk != 0).collect::<Vec<_>>();
    vec![
        (P::Menu, vec![0x1B]),
        (P::View, k(&[Action::Camera])),
        (P::A, vec![ENTER]),
        (P::B, vec![BACKSPACE]),
        (P::X, k(&[Action::PadX, Action::VehicleX])),
        (P::Y, k(&[Action::Enter])),
        (P::Up, k(&[Action::Up])),
        (P::Down, k(&[Action::Down])),
        (P::Left, k(&[Action::DpadLeft])),
        (P::Right, k(&[Action::DpadRight])),
        (P::LeftShoulder, k(&[Action::Weapons])),
        (P::RightShoulder, k(&[Action::Interact, Action::Cover])),
        (P::LeftStick, k(&[Action::Gear])),
        (P::RightStick, k(&[Action::LookBehind])),
        (P::LeftTrigger, k(&[Action::Aim])),
        (P::RightTrigger, k(&[Action::Fire])),
        (P::LeftStickUp, k(&[Action::Forward])),
        (P::LeftStickDown, k(&[Action::Back])),
        (P::LeftStickLeft, k(&[Action::Left])),
        (P::LeftStickRight, k(&[Action::Right])),
        (P::RightStickUp, k(&[Action::LookUp])),
        (P::RightStickDown, k(&[Action::LookDown])),
        (P::RightStickLeft, k(&[Action::LookLeft])),
        (P::RightStickRight, k(&[Action::LookRight])),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOOT: Place = Place { seat: Seat::None, pedals: true, menu: false };
    const WHEEL: Place = Place { seat: Seat::Driver, pedals: true, menu: false };
    const FLIGHT: Place = Place { seat: Seat::AircraftPilot, pedals: true, menu: false };
    const PAUSED: Place = Place { seat: Seat::None, pedals: true, menu: true };

    fn once(keys: &[u8], place: Place) -> PadState {
        Mapper::default().pad(keys, 1_000_000, place)
    }

    #[test]
    fn a_key_does_what_its_place_says() {
        assert_eq!(once(&[0x20], FOOT).buttons, X);
        assert_eq!(once(&[0x20], WHEEL).buttons, A);
        assert_eq!(once(&[0xA0], FOOT).buttons, A);
        let lean = once(&[0xA0, b'W'], WHEEL);
        assert_eq!((lean.buttons, lean.left_y, lean.right_trigger), (0, 1.0, 1.0));
        let flight = once(&[0xA2, b'S', b'D'], FLIGHT);
        assert_eq!((flight.left_y, flight.left_trigger, flight.left_x), (-1.0, 1.0, 1.0));
        assert_eq!(once(&[b'G'], FLIGHT).buttons, LEFT_STICK);
        // Spare keys: Backspace, Esc, Enter, the other Shift.
        assert_eq!(once(&[0x08, 0x1B, 0x0D], WHEEL).buttons, A | B | MENU);
        assert_eq!(once(&[0xA1], FOOT).buttons, A);
    }

    #[test]
    fn part_way_triggers_move_with_the_digits() {
        let mut m = Mapper::default();
        assert_eq!(m.pad(&[b'O'], 1_000_000, FOOT).right_trigger, 0.5);
        for i in 1..=10 {
            m.pad(&[b'O', b'0'], 1_000_000 + i * 50_000, FOOT);
        }
        let kept = m.pad(&[b'O'], 1_550_000, FOOT).right_trigger;
        assert!((kept - 0.8).abs() < 0.01, "{kept}");
        assert_eq!(m.pad(&[], 1_600_000, FOOT).right_trigger, 0.0);
    }

    #[test]
    fn a_click_in_a_menu_is_a_when_let_go_and_one_from_play_is_nothing() {
        let mouse = Mouse { captured: true, buttons: 1, left: 1.0, speed: 1.0, ..Mouse::default() };
        let mut m = Mapper::default();
        let mut poll = |down: bool, at: u64, place: Place| {
            m.mouse = Mouse { buttons: u32::from(down), left: f32::from(u8::from(down)), ..mouse };
            m.pad(if down { &[1] } else { &[] }, at, place)
        };
        assert_eq!(poll(true, 1_000_000, FOOT).right_trigger, 1.0);
        // Still down as the menu opens: no click of the menu's.
        assert_eq!(poll(true, 1_010_000, PAUSED), PadState::default());
        assert_eq!(poll(false, 1_020_000, PAUSED), PadState::default());
        assert_eq!(poll(true, 1_030_000, PAUSED), PadState::default());
        assert_eq!(poll(false, 1_040_000, PAUSED).buttons, A);
        assert_eq!(poll(false, 1_200_000, PAUSED).buttons, 0);
    }

    #[test]
    fn the_mouse_steps_through_a_menu() {
        let mut m = Mapper::default();
        m.pad(&[], 1_000_000, PAUSED);
        m.mouse = Mouse { captured: true, dy: 60.0, ..Mouse::default() };
        assert_eq!(m.pad(&[], 1_010_000, PAUSED).buttons, DOWN);
        assert_eq!(m.pad(&[], 1_080_000, PAUSED).buttons, 0);
    }

    #[test]
    fn without_a_camera_the_mouse_is_the_stick() {
        let mut m = Mapper::default();
        m.mouse = Mouse { captured: true, dx: 8.0, speed: 1.0, deadzone: 0.16, ..Mouse::default() };
        assert!(m.pad(&[], 1_000_000, FOOT).right_x > 0.16);
    }
}
