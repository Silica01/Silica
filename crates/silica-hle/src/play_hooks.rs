//! The mouse and the keyboard inside the title: the mouse's motion added to the camera's own look input, values given
//! to the title's actions that no pad button has alone, and the vehicle camera's turn back held off. Input's poll
//! (`modules::gameinput`, its `mapper`) says what it wants here; the title's threads take it at three places of
//! build 1.0.2.1 (the image's hash and each place's first bytes are checked; any other build has none of it).
//!
//! The places and what they hold were read in the title's own code. That the look function is the one both cameras
//! read, and where the vehicle camera's turn back is called, was known from Darner and Vodka Continued
//! (GPL-3.0-or-later); none of their code is here.

use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

const BUILD_1_0_2_1: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// `look(block, flag)`: the look input of a camera, radians to turn by in heading (+0) and pitch (+4), after the
/// camera's zoom scales (+0x30, +0x34).
const LOOK: usize = 0xE4_E3D0;
/// push r15; push r14; push rsi; push rdi; push rbp; push rbx
const LOOK_ENTRY: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
/// In the block: when the player last looked around (of the title's clock, a u32), and whether they do now (a byte).
const LOOK_AT: usize = 0x90;
const LOOK_ON: usize = 0x94;
const CLOCK: usize = 0xABB_EF40;
/// The follow camera's call of `turn_back(this, snap)`, and that function.
const TURN_BACK_CALL: usize = 0x7C_5EE1;
const TURN_BACK: usize = 0xB6_9900;
/// How many smoothers the turn back runs (u32); with none it leaves the camera as it is.
const TURN_BACK_COUNT: usize = 0xC;
/// `input_update()`, once a frame: every action's value for the frame is made in it.
const INPUT_UPDATE: usize = 0x223_2FF0;
/// push rsi; push rdi; sub rsp, 0x48
const INPUT_UPDATE_ENTRY: &[u8] = &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x48];
/// `find_action(actions, &mut handle, hash)`: the handle is the action's index (u16) and its generation (u8).
const FIND_ACTION: usize = 0xB1_B050;
const FIND_ACTION_ENTRY: &[u8] = &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28];
/// `take_values(action, frame)`: an action's values for the frame from its next ones, with the title's bookkeeping. The
/// update calls it only for the actions that had a value in the last frame.
const TAKE_VALUES: usize = 0xA0_4AB0;
const TAKE_VALUES_ENTRY: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53];
/// `enter(lock)`, `leave(lock)`: the actions' lock (at +8 of the object), which a thread may take twice.
const ENTER: usize = 0x4B40;
const LEAVE: usize = 0x4D9_DAB0;
/// The title's actions: the object, its array (+0x48), and the array's generation (a byte).
const ACTIONS: usize = 0xAB7_7B90;
const ACTIONS_LOCK: usize = ACTIONS + 0x8;
/// The frame's number (a byte), in the title and in an action whose values are the frame's.
const FRAME: usize = 0xAB7_A314;
const ACTION_FRAME: usize = 0x114;
const ACTIONS_ARRAY: usize = ACTIONS + 0x48;
const ACTIONS_GENERATION: usize = 0xAB7_A315;
const ACTION_SIZE: usize = 0x160;
/// In an action: flags (bit 1: it is in use), and its values, 0x30 bytes each with this frame's number at +4 and the
/// next one's at +0x14.
const FLAGS: usize = 0x158;
const VALUE_COUNT: usize = 0xD4;
const VALUES: usize = 0xD8;
const VALUE_NOW: usize = 0x4;
const VALUE_NEXT: usize = 0x14;

/// The title's actions given a value here, by the names its hashes are made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Native {
    Headlights,
    ThrowAim,
    Detonate,
    ScopedDetonate,
    Shoulder,
    Dive,
    Horn,
    Nitro,
    WheelNext,
    WheelPrev,
    YawLeft,
    YawRight,
    PlaneYawLeft,
    PlaneYawRight,
    Roll,
    FlyAttack,
    PlaneAttack,
    CarAim,
    BoatAim,
    CarAttack,
    BoatAttack,
    Jump,
    Sprint,
    Duck,
    Reload,
}

pub const NATIVES: usize = 25;
const NAMES: [&str; NATIVES] = [
    "input_veh_headlight_next",
    "input_quick_throw_aim",
    "input_detonate",
    "input_scoped_detonate",
    "input_switch_shoulder",
    "input_dive",
    "input_veh_horn",
    "input_veh_car_boost",
    "input_hud_quick_select_next_item",
    "input_hud_quick_select_prev_item",
    "input_veh_fly_yaw_left",
    "input_veh_fly_yaw_right",
    "input_veh_plane_yaw_left",
    "input_veh_plane_yaw_right",
    "input_veh_fly_roll_lr",
    "input_veh_fly_attack",
    "input_veh_plane_attack",
    "input_veh_car_aim",
    "input_veh_boat_aim",
    "input_veh_car_attack",
    "input_veh_boat_attack",
    "input_jump",
    "input_sprint",
    "input_duck",
    "input_reload",
];

/// The title's hash of a name (lower case): Jenkins' one-at-a-time.
const fn hash(name: &str) -> u32 {
    let (bytes, mut h, mut i) = (name.as_bytes(), 0u32, 0);
    while i < bytes.len() {
        h = h.wrapping_add(bytes[i] as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// The image, for each place once it is hooked (0: not).
static LOOK_BASE: AtomicUsize = AtomicUsize::new(0);
static CENTRE_BASE: AtomicUsize = AtomicUsize::new(0);
static ACTIONS_BASE: AtomicUsize = AtomicUsize::new(0);
static LOOK_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static UPDATE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The mouse's motion since the cameras last took it, in radians to the right and up, and when it last grew.
static MOTION: Mutex<(f64, f64, u64)> = Mutex::new((0.0, 0.0, 0));
/// When a camera last asked for its look input, and when the mouse last moved, in ms of [`now`].
static LOOKED: AtomicU64 = AtomicU64::new(0);
static MOVED: AtomicU64 = AtomicU64::new(0);
/// The vehicle camera's turn back: 0 never, 1 a while after the mouse, 2 as the title does.
static CENTRE: AtomicU32 = AtomicU32::new(2);
/// Each action's value now (f32 bits, 0 for none of ours).
static WANTED: [AtomicU32; NATIVES] = [const { AtomicU32::new(0) }; NATIVES];
/// Which actions the log has had a line for.
static SAID: AtomicU32 = AtomicU32::new(0);

/// Frames an action is still taken care of after its key was let go: its value goes to 0, then its last one does.
const AFTER: u8 = 3;
/// Motion older than this is not added any more.
const STALE_MS: u64 = 100;
/// No camera asked for this long: something else has the view (a minigame, a cutscene).
const LOCKED_MS: u64 = 250;
const CENTRE_AFTER_MS: u64 = 1500;

fn now() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64 + 10_000
}

pub fn look_ready() -> bool {
    LOOK_BASE.load(Ordering::Relaxed) != 0
}

pub fn centre_ready() -> bool {
    CENTRE_BASE.load(Ordering::Relaxed) != 0
}

pub fn actions_ready() -> bool {
    ACTIONS_BASE.load(Ordering::Relaxed) != 0
}

/// Whether a camera that takes the mouse has the view now.
pub fn camera_takes_look() -> bool {
    look_ready() && now().saturating_sub(LOOKED.load(Ordering::Relaxed)) < LOCKED_MS
}

/// The mouse moved by this much, in radians to the right and up.
pub fn look_by(right: f64, up: f64) {
    if !(right.is_finite() && up.is_finite()) {
        return;
    }
    let t = now();
    let mut m = MOTION.lock().unwrap_or_else(|e| e.into_inner());
    if t.saturating_sub(m.2) > STALE_MS {
        *m = (0.0, 0.0, t);
    }
    *m = (m.0 + right, m.1 + up, t);
}

/// The mouse moved at all: the vehicle camera waits.
pub fn mouse_moved() {
    MOVED.store(now(), Ordering::Relaxed);
}

pub fn set_centre(mode: u32) {
    CENTRE.store(mode, Ordering::Relaxed);
}

/// The actions' values from now on.
pub fn want(values: &[f32; NATIVES]) {
    for (slot, v) in WANTED.iter().zip(values) {
        slot.store(v.to_bits(), Ordering::Relaxed);
    }
}

fn take_motion() -> Option<(f32, f32)> {
    let mut m = MOTION.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = now().saturating_sub(m.2) <= STALE_MS && (m.0 != 0.0 || m.1 != 0.0);
    let out = fresh.then_some((m.0 as f32, m.1 as f32));
    (m.0, m.1) = (0.0, 0.0);
    out
}

/// Whether the vehicle camera's turn back is held off, for a mouse that last moved `ago` ms ago.
fn holds(mode: u32, ago: u64) -> bool {
    match mode {
        0 => true,
        1 => ago < CENTRE_AFTER_MS,
        _ => false,
    }
}

/// Hooks the three places of the title at `base` (`SILICA_PLAY_HOOKS=0` leaves them all alone).
///
/// # Safety
/// The title is mapped at `base` and none of its threads runs yet.
#[cfg(windows)]
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if std::env::var("SILICA_PLAY_HOOKS").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    if !blake3_hex.eq_ignore_ascii_case(BUILD_1_0_2_1) {
        tracing::info!("mouse and keys: the title's own actions are not known for this build, a stand-in pad is all there is");
        return;
    }
    // SAFETY: by contract; each call compares the bytes there before it writes.
    let look = unsafe { silica_loader::detour(base + LOOK, LOOK_ENTRY, &[], look as *const () as usize, &LOOK_ORIGINAL) };
    if look.is_ok() {
        LOOK_BASE.store(base, Ordering::Release);
    }
    let [a, b, c, d] = ((TURN_BACK - TURN_BACK_CALL - 5) as u32).to_le_bytes();
    // SAFETY: as above.
    let centre = unsafe { silica_loader::call_site(base + TURN_BACK_CALL, &[0xE8, a, b, c, d], turn_back as *const () as usize) };
    if centre.is_ok() {
        CENTRE_BASE.store(base, Ordering::Release);
    }
    // SAFETY: the first bytes of functions of the image.
    let is = |at: usize, entry: &[u8]| unsafe { std::slice::from_raw_parts((base + at) as *const u8, entry.len()) } == entry;
    let finds = is(FIND_ACTION, FIND_ACTION_ENTRY) && is(TAKE_VALUES, TAKE_VALUES_ENTRY);
    // SAFETY: as above.
    let update = finds
        && unsafe { silica_loader::detour(base + INPUT_UPDATE, INPUT_UPDATE_ENTRY, &[], input_update as *const () as usize, &UPDATE_ORIGINAL) }.is_ok();
    if update {
        ACTIONS_BASE.store(base, Ordering::Release);
    }
    println!("mouse and keys look {}, vehicle camera {}, actions {}", look.is_ok(), centre.is_ok(), update);
}

/// In place of the title's look function: the function itself, then the mouse's motion on top.
#[cfg(windows)]
extern "system" fn look(block: *mut f32, flag: u32) -> u64 {
    // SAFETY: what the detour stored before this could be reached: the function as it was.
    let original: extern "system" fn(*mut f32, u32) -> u64 = unsafe { std::mem::transmute(LOOK_ORIGINAL.load(Ordering::Acquire)) };
    let result = original(block, flag);
    LOOKED.store(now(), Ordering::Relaxed);
    if let Some((right, up)) = take_motion() {
        // SAFETY: the block the title's function has just filled: heading, pitch, and the camera's zoom scales.
        unsafe {
            let scale = |at: usize| Some(*block.add(at / 4)).filter(|s| s.is_finite() && (0.0..=4.0).contains(s)).unwrap_or(1.0);
            let (across, along) = (scale(0x30), scale(0x34));
            // The heading grows to the left.
            *block -= right * across;
            *block.add(1) += up * along;
            // The camera takes the two only while the player looks around, as it does for a stick that moved.
            let base = LOOK_BASE.load(Ordering::Acquire);
            block.byte_add(LOOK_AT).cast::<u32>().write(((base + CLOCK) as *const u32).read());
            block.byte_add(LOOK_ON).cast::<u8>().write(1);
        }
    }
    result
}

/// In place of the follow camera's call: the turn back, with none of its smoothers while it is held off.
#[cfg(windows)]
extern "system" fn turn_back(this: usize, snap: u32) -> u64 {
    let base = CENTRE_BASE.load(Ordering::Acquire);
    // SAFETY: the function the call named, of the image the call is in.
    let original: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(base + TURN_BACK) };
    let ago = now().saturating_sub(MOVED.load(Ordering::Relaxed));
    if snap & 0xFF != 0 || !holds(CENTRE.load(Ordering::Relaxed), ago) {
        return original(this, snap);
    }
    // SAFETY: the object the title calls it with, used by this thread alone while it runs.
    unsafe {
        let count = (this + TURN_BACK_COUNT) as *mut u32;
        let was = count.replace(0);
        let result = original(this, snap);
        count.write(was);
        result
    }
}

/// An action in use, by its hash.
///
/// # Safety
/// `base` is the title's image, on the thread of its input update.
#[cfg(windows)]
unsafe fn action(base: usize, hash: u32) -> Option<usize> {
    // SAFETY: a function of the image whose entry was compared; it takes and gives the actions' lock itself.
    unsafe {
        let find: extern "system" fn(usize, *mut u32, u32) -> usize = std::mem::transmute(base + FIND_ACTION);
        let mut handle = 0u32;
        find(base + ACTIONS, &mut handle, hash);
        let (index, generation) = (handle as u16 as usize, (handle >> 16) as u8);
        let array = *((base + ACTIONS_ARRAY) as *const usize);
        if index == 0 || array == 0 || generation == 0 || generation != *((base + ACTIONS_GENERATION) as *const u8) {
            return None;
        }
        let at = array + index * ACTION_SIZE;
        if *((at + FLAGS) as *const u8) & 2 == 0 || *((at + VALUE_COUNT) as *const u32) == 0 {
            return None;
        }
        (*((at + VALUES) as *const usize) != 0).then_some(at)
    }
}

/// In place of the title's input update: our values put where the update takes the next ones from, the update, then
/// the same for the actions it left out because they had no value before.
#[cfg(windows)]
extern "system" fn input_update() -> u64 {
    /// Frames each action is still taken care of.
    static LEFT: [AtomicU8; NATIVES] = [const { AtomicU8::new(0) }; NATIVES];
    // SAFETY: what the detour stored before this could be reached: the function as it was.
    let original: extern "system" fn() -> u64 = unsafe { std::mem::transmute(UPDATE_ORIGINAL.load(Ordering::Acquire)) };
    let base = ACTIONS_BASE.load(Ordering::Acquire);
    // Each action's place and the value asked for; no place for one the title has off here.
    let mut ours = [(0usize, 0f32); NATIVES];
    let mut any = false;
    for (i, slot) in WANTED.iter().enumerate() {
        let v = f32::from_bits(slot.load(Ordering::Relaxed));
        let left = if v != 0.0 { AFTER } else { LEFT[i].load(Ordering::Relaxed).saturating_sub(1) };
        LEFT[i].store(left, Ordering::Relaxed);
        if left == 0 || base == 0 {
            continue;
        }
        // SAFETY: the title's image, on its input update's thread.
        let at = unsafe { action(base, hash(NAMES[i])) };
        if let Some(at) = at {
            // SAFETY: the action's first value, which only this update writes.
            unsafe { ((*((at + VALUES) as *const usize) + VALUE_NEXT) as *mut f32).write(v) };
            any = true;
        }
        ours[i] = (at.unwrap_or(0), v);
    }
    let result = original();
    if any {
        // SAFETY: functions of the image (the entry of the second was compared), called as the update calls them.
        unsafe {
            let enter: extern "system" fn(usize) -> u64 = std::mem::transmute(base + ENTER);
            let leave: extern "system" fn(usize) -> u64 = std::mem::transmute(base + LEAVE);
            let take: extern "system" fn(usize, u32) -> u8 = std::mem::transmute(base + TAKE_VALUES);
            enter(base + ACTIONS_LOCK);
            let frame = *((base + FRAME) as *const u8);
            for (at, _) in ours.iter().filter(|(at, _)| *at != 0) {
                if *((at + ACTION_FRAME) as *const u8) != frame {
                    take(*at, u32::from(frame));
                }
            }
            leave(base + ACTIONS_LOCK);
        }
    }
    let said = SAID.load(Ordering::Relaxed);
    for (i, (at, v)) in ours.iter().enumerate().filter(|(i, (_, v))| *v != 0.0 && said & 1 << i == 0) {
        SAID.fetch_or(1 << i, Ordering::Relaxed);
        // SAFETY: the first value of an action found above, read right after its update.
        let now = (*at != 0).then(|| unsafe { ((*((at + VALUES) as *const usize) + VALUE_NOW) as *const f32).read() });
        tracing::info!(action = NAMES[i], wanted = v, value = now, "keys: an action given its value (none: the title has it off here)");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_have_the_titles_hashes() {
        assert_eq!(hash(NAMES[Native::Headlights as usize]), 0xDE54_E22B);
        assert_eq!(hash(NAMES[Native::Dive as usize]), 0x0605_2D11);
        assert_eq!(hash(NAMES[Native::BoatAim as usize]), 0x92F5_F01E);
        assert_eq!(hash(NAMES[Native::Duck as usize]), 0xDB09_6B85);
        assert_eq!(Native::Reload as usize + 1, NATIVES);
    }

    #[test]
    fn motion_is_taken_once() {
        look_by(0.1, -0.2);
        look_by(0.1, 0.0);
        let (right, up) = take_motion().unwrap();
        assert!((right - 0.2).abs() < 1e-6 && (up + 0.2).abs() < 1e-6);
        assert_eq!(take_motion(), None);
        look_by(f64::NAN, 0.0);
        assert_eq!(take_motion(), None);
    }

    #[test]
    fn the_vehicle_camera_waits_for_the_mouse() {
        assert!(holds(0, 99_999) && holds(1, 1000) && !holds(1, 1500) && !holds(2, 0));
    }
}
