//! The title's graphics settings the layer offers the player (the
//! settings file and the menu over the game, `silica_hle::settings`):
//! where each lies in the title's settings block, its type, the values
//! offered, and when a change reaches the picture.
//!
//! The layer's own options are the native Metal backend's (which of
//! Apple's MetalFX scalers stands in for the title's FidelityFX, MetalFX
//! frame interpolation, the present filter and the frame-rate counter).
//!
//! The block (0x6F8 bytes) is the one `frame_settings_mgr_apply` takes
//! and makes current: a profile part at +0x10 and the system part at
//! +0x450, whose graphics part is at +0x460, its advanced graphics part
//! at +0x4E0 and its video part at +0x628. Offsets here are of the
//! block, as read in the title's code.

use crate::keys::Action;

/// The size of a settings block.
pub const BLOCK_SIZE: usize = 0x6F8;

/// How a field is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One byte, 0 or 1.
    Bool,
    U32,
    I32,
    F32,
}

/// What an option sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A field of the title's settings block, at this offset.
    Field { at: usize, kind: Kind },
    /// mac: which scaler answers the title's FidelityFX upscaler on the
    /// native Metal backend (`silica_hle` `fidelityfx::spatial`): 0
    /// MetalFX temporal, 1 MetalFX spatial, 2 bilinear.
    Upscaler,
    /// The render size on the title's FidelityFX path, as a part of the
    /// output size (`silica_hle::settings`, its `scale`; `apps/silica`
    /// `fsr_render_size`), where MetalFX answers that path.
    UpscalerScale,
    /// mac: MetalFX frame interpolation at the present
    /// (`silica_gpu::live`): 0 off, 1 a picture made between every two
    /// of the title's.
    FrameGeneration,
    /// mac: frame interpolation's motion vectors mended and the title's
    /// own camera given to it (`silica_gpu::live`): 0 off, 1 on.
    FrameGenerationClean,
    /// mac: how the title's output is scaled to the window
    /// (`silica_gpu::live`): 0 nearest, 1 linear, 2 MetalFX spatial.
    PresentFilter,
    /// mac: the frame-rate counter in the window's corner
    /// (`silica_gpu::live`): 0 off, 1 on.
    FrameCounter,
    /// mac: one of the keyboard, mouse and trackpad controls
    /// (`silica_hle` `gameinput`, its `controls`; the Controls page).
    Control(Control),
    /// The key of one of the keyboard's and mouse's actions (`crate::keys`; the Keys page).
    Key(Action),
    /// Puts every key and every keyboard and mouse control back to its default; holds no value.
    ResetControls,
    /// A size, two u32 fields of the title's settings block: the width at
    /// `width_at`, the height at `height_at`. Its choices' values are
    /// [`size`]'s.
    OutputSize { width_at: usize, height_at: usize },
    /// Live pedestrian crowd density, as a multiplier of what the title's
    /// population getters return (`silica_hle::population`, from vodka).
    CrowdDensity,
    /// Live road and parked traffic density, as a multiplier of what the
    /// title's population getters return (`silica_hle::population`).
    TrafficDensity,
    /// mac: one of the native DualSense's output controls (`silica_gpu::dualsense::Control`, by its number;
    /// [`DUALSENSE_LIMITER`] the speed limiter). From the original project; the DualSense page.
    DualSense(u8),
}

/// [`Target::DualSense`]'s number for the adaptive speed limiter (not a pad output).
pub const DUALSENSE_LIMITER: u8 = 14;

/// mac: the controls the Controls page sets (`silica_hle` `gameinput`): each left at
/// default is as its environment variable has it, which the launcher sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// The trackpad's click pressure as the triggers (`SILICA_TRACKPAD_PRESSURE`): 0 off,
    /// 1 while driving, 2 always.
    TrackpadPressure,
    /// The share of the trackpad's force that is a full press (the curve's `full`).
    PressureFull,
    /// The trigger the lightest click gives (the curve's `min`).
    PressureMin,
    /// A double click held is the brake while driving (`SILICA_TRACKPAD_DOUBLE_BRAKE`).
    DoubleClickBrake,
    /// W and S are the throttle and the brake at the wheel (`SILICA_KEYBOARD_DRIVING`).
    KeyboardDriving,
    /// The mouse look's speed (`SILICA_MOUSE_SENS`).
    MouseSpeed,
    /// The mouse turns the camera itself (1) or is the right stick (0).
    MouseDirect,
    /// The mouse's up looks down.
    InvertY,
    /// The mouse's speed in the weapon wheel, where it is the right stick.
    WheelSpeed,
    /// The mouse wheel in play: 0 nothing, 1 draws the weapon or puts it away, 2 the bumpers.
    Scroll,
    /// The mouse in menus and on the map.
    MenuMouse,
    /// How the sprint key runs: 0 holds A, 1 taps A, 2 holds the left stick, 3 taps it, 4 is the title's sprint itself.
    Sprint,
    /// The part of the stick's way that the slow walk takes.
    WalkScale,
    /// The keys that set off the title's actions without a pad's button.
    ExtraKeys,
    /// The throttle key's way to a full press, and back, in ms.
    GasRise,
    GasFall,
    /// The vehicle camera turns back behind the vehicle: 0 never, 1 1.5 s after the mouse, 2 as the title does.
    Centre,
    /// A pad's bumpers turn an aircraft's nose.
    BumperYaw,
    /// The pictures of the buttons (`SILICA_PROMPTS`): 0 auto, 1 keys, 2 Xbox, 3 PlayStation.
    Icons,
}

impl Control {
    pub const COUNT: usize = Control::Icons as usize + 1;

    /// Whether the launcher's variables say what the control's default is.
    pub const fn launchers(self) -> bool {
        (self as usize) <= Control::MouseSpeed as usize || matches!(self, Control::Icons)
    }

    /// The default's text of one the launcher does not set.
    const fn default_text(self) -> &'static str {
        match self {
            Control::MouseDirect | Control::MenuMouse | Control::ExtraKeys => "on",
            Control::Scroll => "weapons",
            Control::Sprint => "direct",
            Control::WheelSpeed => "1x",
            Control::WalkScale => "40%",
            Control::GasFall => "250 ms",
            Control::Centre => "original",
            _ => "off",
        }
    }

    /// Whether it is about the trackpad, which "Reset keys and mouse" leaves alone.
    pub const fn trackpad(self) -> bool {
        matches!(self, Control::TrackpadPressure | Control::PressureFull | Control::PressureMin | Control::DoubleClickBrake)
    }
}

impl Target {
    /// The text of what the layer does with one of its own options left
    /// at default; `None` for a field of the title's, whose default is the
    /// title's value. mac: each of the layer's options is then as its
    /// environment variable has it, which the launcher sets
    /// (`SILICA_FIDELITYFX_METALFX`, `SILICA_METALFX_FG`,
    /// `SILICA_METAL_PRESENT_FILTER`, `SILICA_METAL_FPS_OVERLAY`).
    pub const fn layer_default(self) -> Option<&'static str> {
        match self {
            Target::Field { .. } | Target::OutputSize { .. } => None,
            Target::Upscaler => Some("launcher's"),
            Target::UpscalerScale => Some("The title's"),
            Target::FrameGeneration | Target::FrameGenerationClean => Some("launcher's"),
            Target::PresentFilter => Some("launcher's"),
            Target::FrameCounter => Some("launcher's"),
            Target::Control(c) if !c.launchers() => Some(c.default_text()),
            Target::Control(_) => Some("launcher's"),
            Target::Key(a) => Some(crate::keys::name(crate::keys::ACTIONS[a as usize].default)),
            Target::ResetControls => Some("as they are"),
            Target::CrowdDensity | Target::TrafficDensity => Some("100%"),
            Target::DualSense(_) => Some("launcher's"),
        }
    }

    /// Whether the option is a value in the title's settings block.
    pub const fn in_block(self) -> bool {
        match self {
            Target::Field { .. } | Target::OutputSize { .. } => true,
            Target::Upscaler
            | Target::UpscalerScale
            | Target::FrameGeneration
            | Target::FrameGenerationClean
            | Target::PresentFilter
            | Target::FrameCounter
            | Target::Control(_)
            | Target::Key(_)
            | Target::ResetControls
            | Target::CrowdDensity
            | Target::TrafficDensity
            | Target::DualSense(_) => false,
        }
    }
}

/// A size as one number, a [`Choice`]'s value for [`Target::OutputSize`]:
/// width x 65536 + height. Both sides are below 65536, so the number is
/// below 2^32 and an f64 holds it exactly; [`size_of`] gives the two back.
pub const fn size(width: u32, height: u32) -> f64 {
    (width as u64 * 65536 + height as u64) as f64
}

/// The width and the height of a number made by [`size`].
pub fn size_of(v: f64) -> (u32, u32) {
    let n = v as u64;
    ((n >> 16) as u32, (n & 0xFFFF) as u32)
}

/// When a changed value reaches the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// While it runs: the title does not list the field among those
    /// whose change needs a restart (`frame_settings_needs_restart_cmp`),
    /// and the change goes the way the title's own changes go (its
    /// settings manager's set, then its commit at the manager's update).
    Now,
    /// While it runs, by the title's frame reset: the title lists the
    /// field among those whose change it keeps apart
    /// (`frame_settings_needs_restart_cmp`). Its settings manager's set
    /// puts such a change into its restart-pending block and asks for a
    /// frame reset; at the next frame boundary the render thread commits
    /// the block, gives the alias pool back, runs the 48 callbacks that
    /// make the targets, pools and passes again from the current
    /// settings, and builds the pool anew (the frame reset).
    /// The change goes to the same set as one that takes
    /// effect at once.
    Reset,
    /// At the next start, for the reason given: the field's only reader
    /// runs once.
    Start(&'static str),
}

/// The page of the menu and the section of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Fields whose effect was read in the title's code, and the layer's
    /// own option.
    Picture,
    /// Fields the title reads whose effect on this host is not known.
    Untested,
    /// mac: the keyboard, mouse and trackpad (the layer's own).
    Controls,
    /// The keys of the keyboard's and mouse's actions (`crate::keys`).
    Keys,
    /// mac: the native DualSense (the layer's own, `SILICA_DUALSENSE=1`).
    DualSense,
}

/// One value offered: its text in the file and the menu, and the number
/// stored (as the field's kind; for one of the layer's own options, as its
/// [`Target`] says).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice {
    pub text: &'static str,
    pub value: f64,
}

/// One option of the file and the menu.
#[derive(Debug, Clone, Copy)]
pub struct Setting {
    /// The file's key (ours, not the title's).
    pub key: &'static str,
    pub page: Page,
    pub label: &'static str,
    /// What it does, in one line.
    pub about: &'static str,
    pub target: Target,
    pub choices: &'static [Choice],
    pub when: When,
    /// An environment variable that sets the same thing and wins over
    /// the file.
    pub env: Option<&'static str>,
}

const fn c(text: &'static str, value: f64) -> Choice {
    Choice { text, value }
}

const SWITCH: &[Choice] = &[c("off", 0.0), c("on", 1.0)];
const SPEEDS: &[Choice] = &[
    c("0.25x", 0.25), c("0.4x", 0.4), c("0.5x", 0.5), c("0.6x", 0.6), c("0.75x", 0.75), c("0.9x", 0.9), c("1x", 1.0), c("1.1x", 1.1),
    c("1.25x", 1.25), c("1.5x", 1.5), c("1.75x", 1.75), c("2x", 2.0), c("2.5x", 2.5), c("3x", 3.0), c("4x", 4.0),
];

/// A row of the Controls page that takes effect at once.
const fn control(key: &'static str, label: &'static str, about: &'static str, control: Control, choices: &'static [Choice]) -> Setting {
    Setting { key, page: Page::Controls, label, about, target: Target::Control(control), choices, when: When::Now, env: None }
}
/// Off, then 1 to 10 (the DualSense page's strengths).
const STRENGTH: &[Choice] = &[
    c("off", 0.0),
    c("1", 1.0),
    c("2", 2.0),
    c("3", 3.0),
    c("4", 4.0),
    c("5", 5.0),
    c("6", 6.0),
    c("7", 7.0),
    c("8", 8.0),
    c("9", 9.0),
    c("10", 10.0),
];

const fn dualsense(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    control: u8,
    choices: &'static [Choice],
) -> Setting {
    Setting { key, page: Page::DualSense, label, about, target: Target::DualSense(control), choices, when: When::Now, env: None }
}
/// The title's quality levels (its enum table 0x146D70D18 also has
/// Custom 4 and Special 5, which are not offered).
const QUALITY: &[Choice] = &[c("low", 0.0), c("medium", 1.0), c("high", 2.0), c("ultra", 3.0)];
const DENSITY_SCALE: &[Choice] = &[
    c("0%", 0.0),
    c("10%", 0.10),
    c("25%", 0.25),
    c("40%", 0.40),
    c("50%", 0.50),
    c("65%", 0.65),
    c("75%", 0.75),
    c("85%", 0.85),
    c("100%", 1.0),
    c("125%", 1.25),
    c("150%", 1.50),
];

const fn field(at: usize, kind: Kind) -> Target {
    Target::Field { at, kind }
}

const fn untested(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    at: usize,
    kind: Kind,
    choices: &'static [Choice],
    when: When,
) -> Setting {
    Setting { key, page: Page::Untested, label, about, target: field(at, kind), choices, when, env: None }
}

/// Every option: [`SETTINGS`] and the keys.
pub fn all() -> impl Iterator<Item = &'static Setting> {
    SETTINGS.iter().chain(crate::keys::KEY_SETTINGS)
}

/// Every option, in the order of the file and the menu. Left out of the
/// title's graphics, advanced graphics and video parts: what the layer's
/// presentation decides on this host (adapter and output, the other
/// resolutions, refresh rate, the window, triple buffering) and the HDR
/// fields (the layer's swap chain is not an HDR one).
pub const SETTINGS: &[Setting] = &[
    Setting {
        key: "resolution",
        page: Page::Picture,
        label: "Resolution",
        about: "Output size the title renders at: its window, its back buffers and the targets sized from the output (the render size is a part of it).",
        // video.resolutionFullscreen: frame_settings_fill_device_cfg copies
        // it into the device config and takes the mode of that size from
        // The title's own fixed list (these five sizes; one not in it
        // becomes a listed one there, while the frame resets take the
        // setting as it is). rdev_init makes the window and the back
        // buffers at the config's size, once; nothing makes the back
        // buffers again for a changed size.
        target: Target::OutputSize { width_at: 0x654, height_at: 0x658 },
        choices: &[
            c("3840x2160", size(3840, 2160)),
            c("2560x1440", size(2560, 1440)),
            c("1920x1080", size(1920, 1080)),
            c("1664x936", size(1664, 936)),
            c("1280x720", size(1280, 720)),
        ],
        when: When::Start("The title makes its window and back buffers at this size once, at start"),
        env: Some("SILICA_RESOLUTION"),
    },
    Setting {
        key: "frame_rate",
        page: Page::Picture,
        label: "Frame-rate cap",
        about: "Frames a second the title aims for: the frame interval it asks for and the least step of its game clock.",
        // video.frameRateLimit: frame_settings_apply_display_q makes the
        // target interval and the game timer's least step from it at
        // every apply.
        target: field(0x660, Kind::U32),
        choices: &[c("30", 30.0), c("40", 40.0), c("60", 60.0)],
        when: When::Now,
        env: Some("SILICA_FRAME_RATE"),
    },
    Setting {
        key: "upscaler",
        page: Page::Picture,
        label: "Upscaler (MetalFX)",
        about: "What stands in for the title's FidelityFX upscaler: MetalFX temporal (sharpest, and what frame generation needs), MetalFX spatial, or bilinear.",
        target: Target::Upscaler,
        choices: &[c("temporal", 0.0), c("spatial", 1.0), c("bilinear", 2.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "upscaler_mode",
        page: Page::Picture,
        label: "Upscaler mode",
        about: "Render size before upscaling, each side as a part of the output's: quality 0.667 (the title's), balanced 0.58, performance 0.5, ultra 0.333.",
        target: Target::UpscalerScale,
        choices: &[
            c("quality", 2.0 / 3.0),
            c("balanced", 0.58),
            c("performance", 0.5),
            c("ultra performance", 1.0 / 3.0),
        ],
        when: When::Reset,
        env: Some("SILICA_UPSCALER_MODE"),
    },
    Setting {
        key: "frame_generation",
        page: Page::Picture,
        label: "Frame generation",
        about: "MetalFX frame interpolation: a picture made between every two of the title's, so the window shows twice its rate. Needs the temporal upscaler.",
        target: Target::FrameGeneration,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "frame_generation_cleanup",
        page: Page::Picture,
        label: "FG motion clean-up",
        about: "Frame generation gets mended motion vectors and the title's real camera: meant to lessen the flicker around moving cars and people.",
        target: Target::FrameGenerationClean,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "present_filter",
        page: Page::Picture,
        label: "Window scaling",
        about: "How the title's picture is scaled to the window: nearest texel, linear, or MetalFX spatial (only where the window is larger than the picture).",
        target: Target::PresentFilter,
        choices: &[c("nearest", 0.0), c("linear", 1.0), c("metalfx", 2.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "crowd_density",
        page: Page::Picture,
        label: "Crowd density",
        about: "Pedestrian spawn density, live: fewer people, less CPU work. Default: SILICA_CROWD_DENSITY.",
        target: Target::CrowdDensity,
        choices: DENSITY_SCALE,
        when: When::Now,
        env: Some("SILICA_CROWD_DENSITY"),
    },
    Setting {
        key: "traffic_density",
        page: Page::Picture,
        label: "Traffic density",
        about: "Road and parked vehicle density, live: fewer cars, less CPU work. Default: SILICA_TRAFFIC_DENSITY.",
        target: Target::TrafficDensity,
        choices: DENSITY_SCALE,
        when: When::Now,
        env: Some("SILICA_TRAFFIC_DENSITY"),
    },
    Setting {
        key: "frame_counter",
        page: Page::Picture,
        label: "Frame-rate counter",
        about: "The counter in the window's top left corner, all of it: the frame rate and frame time (with frame generation making frames, the rate shown, marked FG), the Mac's CPU and the program's memory, and while shaders are being made, how many are left and done.",
        target: Target::FrameCounter,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "trackpad_pressure",
        page: Page::Controls,
        label: "Trackpad pressure",
        about: "A Force Touch trackpad click's pressure sets how far its trigger goes, while driving or always. Default: SILICA_TRACKPAD_PRESSURE.",
        target: Target::Control(Control::TrackpadPressure),
        choices: &[c("off", 0.0), c("driving", 1.0), c("always", 2.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "pressure_full",
        page: Page::Controls,
        label: "Full press at",
        about: "The share of the trackpad's force that is the whole trigger, throttle and brake: lower is lighter. Default 40%.",
        target: Target::Control(Control::PressureFull),
        choices: &[
            c("40%", 0.40),
            c("50%", 0.50),
            c("60%", 0.60),
            c("65%", 0.65),
            c("70%", 0.70),
            c("80%", 0.80),
            c("90%", 0.90),
            c("100%", 1.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "pressure_min",
        page: Page::Controls,
        label: "Lightest press",
        about: "How far the trigger goes for the lightest trackpad click. Default 5%.",
        target: Target::Control(Control::PressureMin),
        choices: &[c("0%", 0.0), c("5%", 0.05), c("10%", 0.10), c("15%", 0.15), c("20%", 0.20), c("30%", 0.30), c("40%", 0.40)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "double_click_brake",
        page: Page::Controls,
        label: "Double click brakes",
        about: "While driving, a double click with the second press held brakes, with pressure. Default: SILICA_TRACKPAD_DOUBLE_BRAKE.",
        target: Target::Control(Control::DoubleClickBrake),
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "keyboard_driving",
        page: Page::Controls,
        label: "W / S at the wheel",
        about: "At the wheel W is the throttle, S the brake, Shift and Ctrl lean; on foot they walk. Default: SILICA_KEYBOARD_DRIVING.",
        target: Target::Control(Control::KeyboardDriving),
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "mouse_speed",
        page: Page::Controls,
        label: "Mouse look speed",
        about: "How fast the camera turns with the mouse or the trackpad. Default 1x (SILICA_MOUSE_SENS).",
        target: Target::Control(Control::MouseSpeed),
        choices: SPEEDS,
        when: When::Now,
        env: None,
    },
    control("mouse_aim", "Mouse aims directly", "On: the camera follows the mouse exactly. Off: the mouse plays the right stick, as before.", Control::MouseDirect, SWITCH),
    control("invert_y", "Invert mouse up / down", "Moving the mouse up looks down.", Control::InvertY, SWITCH),
    control("wheel_speed", "Mouse speed, weapon wheel", "How fast the mouse picks in the weapon wheel.", Control::WheelSpeed, SPEEDS),
    control(
        "mouse_wheel",
        "Mouse wheel",
        "In play: draws the weapon or puts it away, the bumpers (as before), or nothing. In menus it always scrolls.",
        Control::Scroll,
        &[c("off", 0.0), c("weapons", 1.0), c("bumpers", 2.0)],
    ),
    control("menu_mouse", "Mouse in menus and map", "On the map the mouse moves, drags and zooms; in menus it steps. Left click is A, right click B.", Control::MenuMouse, SWITCH),
    control(
        "sprint",
        "Sprint",
        "What the sprint key does: the title's sprint itself, or a pad's A or left stick, held or tapped.",
        Control::Sprint,
        &[c("direct", 4.0), c("hold A", 0.0), c("tap A", 1.0), c("hold left stick", 2.0), c("tap left stick", 3.0)],
    ),
    control(
        "walk_speed",
        "Slow walk",
        "How far the slow walk key lets the stick go.",
        Control::WalkScale,
        &[c("20%", 0.2), c("30%", 0.3), c("40%", 0.42), c("50%", 0.5), c("60%", 0.6), c("80%", 0.8)],
    ),
    control(
        "extra_keys",
        "Extra keys",
        "Keys for headlights, horn, nitro, quick throw, shoulder, dive and the aircraft's yaw, which have no pad button alone.",
        Control::ExtraKeys,
        SWITCH,
    ),
    control(
        "gas_ramp",
        "Throttle key builds up",
        "At the wheel the throttle key takes this long to a full press.",
        Control::GasRise,
        &[c("off", 0.0), c("300 ms", 300.0), c("500 ms", 500.0), c("700 ms", 700.0), c("1000 ms", 1000.0), c("1500 ms", 1500.0)],
    ),
    control(
        "gas_release",
        "Throttle key lets go",
        "With the build-up on, how long the throttle takes back to nothing.",
        Control::GasFall,
        &[c("at once", 0.0), c("150 ms", 150.0), c("250 ms", 250.0), c("500 ms", 500.0)],
    ),
    control(
        "camera_centre",
        "Camera behind the vehicle",
        "The camera turns back behind the vehicle: as the title does, 1.5 s after the mouse last moved, or never.",
        Control::Centre,
        &[c("never", 0.0), c("after 1.5 s", 1.0), c("original", 2.0)],
    ),
    control("bumper_yaw", "Pad bumpers turn the nose", "In an aircraft a pad's bumpers turn the nose; X opens the weapon wheel and A fires.", Control::BumperYaw, SWITCH),
    Setting {
        when: When::Start("the title loads its icons once"),
        ..control(
            "button_icons",
            "Button icons",
            "The buttons in the title's hints: your keys, Xbox, PlayStation, or by what is connected at the start (SILICA_PROMPTS).",
            Control::Icons,
            &[c("auto", 0.0), c("keys", 1.0), c("Xbox", 2.0), c("PlayStation", 3.0)],
        )
    },
    Setting {
        key: "reset_controls",
        page: Page::Controls,
        label: "Reset keys and mouse",
        about: "Puts every key and every keyboard and mouse control back to its default. The trackpad's stay.",
        target: Target::ResetControls,
        choices: &[c("reset now", 1.0)],
        when: When::Now,
        env: None,
    },
    // mac: the native DualSense (the original project's DualSense page, Bluetooth rows). Numbers: silica_gpu::dualsense::Control.
    dualsense("dualsense_grip", "Grip vibration", "Both grips from off to 10. Trigger vibration and resistance have their own rows.", 0, STRENGTH),
    dualsense(
        "dualsense_boost",
        "Soft vibration boost",
        "Faint grip vibrations easier to feel. Silence stays silent, full-strength impacts stay the same.",
        1,
        &[c("off", 0.0), c("light", 1.0), c("medium", 2.0), c("high", 3.0)],
    ),
    dualsense("dualsense_pulses", "Short grip pulses", "Keep brief grip vibrations that would end between controller updates.", 2, SWITCH),
    dualsense(
        "dualsense_split",
        "Grip routing",
        "Split: low tones left, high tones right; combined where separate grips are not available.",
        3,
        &[c("combined", 0.0), c("split", 1.0)],
    ),
    dualsense("dualsense_trigger", "Trigger vibration", "L2 and R2 vibration from off to 10. A vehicle stop wins while active.", 4, STRENGTH),
    dualsense(
        "dualsense_resistance",
        "Vehicle resistance",
        "Strength of the accelerator and brake stops near 70% travel (SILICA_DUALSENSE_NOTCH=1).",
        5,
        &[
            c("off", 0.0),
            c("10%", 10.0),
            c("15%", 15.0),
            c("20%", 20.0),
            c("25%", 25.0),
            c("30%", 30.0),
            c("35%", 35.0),
            c("40%", 40.0),
        ],
    ),
    dualsense(
        "dualsense_speed_limiter",
        "Adaptive speed limiter",
        "Follow the road speed target while accelerating; brake or squeeze R2 to 88% to override (SILICA_DUALSENSE_SPEED_LIMITER=1 at start).",
        DUALSENSE_LIMITER,
        SWITCH,
    ),
    dualsense("dualsense_adaptive", "Adaptive resistance", "Strength of the game's trigger effects (weapons and the like) from off to 10.", 6, STRENGTH),
    dualsense(
        "dualsense_light",
        "Light bar",
        "Follow the game's colours, the system colour, off, or a fixed colour. Custom: SILICA_DUALSENSE_LIGHT (RRGGBB).",
        7,
        &[
            c("system", 0.0),
            c("game", 1.0),
            c("custom", 2.0),
            c("off", 3.0),
            c("blue", 4.0),
            c("red", 5.0),
            c("amber", 6.0),
            c("white", 7.0),
        ],
    ),
    dualsense(
        "dualsense_touchpad",
        "Touchpad",
        "Drag the open map with one finger, pinch with two; swipes tap the D-pad outside the map. A click is always View.",
        10,
        &[c("click", 0.0), c("map", 1.0), c("swipes", 2.0), c("both", 3.0)],
    ),
    Setting {
        key: "scaling_mode",
        page: Page::Picture,
        label: "Render scale (title's)",
        about: "The title's own render size as a part of the output size; where its FidelityFX path upscales (a Series S), that path's size is used instead.",
        // advancedGraphics.scalingMode: frame_render_ratio_by_mode_q.
        target: field(0x594, Kind::I32),
        choices: &[
            c("1/1", 0.0),
            c("1/2", 1.0),
            c("2/3", 2.0),
            c("3/4", 3.0),
            c("4/5", 4.0),
            c("5/6", 5.0),
            c("7/8", 6.0),
            c("9/10", 7.0),
            c("11/12", 8.0),
            c("14/15", 9.0),
            c("29/30", 10.0),
        ],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "taa",
        page: Page::Picture,
        label: "Temporal anti-aliasing",
        about: "The title's temporal anti-aliasing: 0 turns it off, above 0 on (1 is the title's default).",
        // graphics.taa: frame_settings_apply_sharpen_taa_fsr (> 0, == 1).
        target: field(0x4CC, Kind::I32),
        choices: &[c("0", 0.0), c("1", 1.0), c("2", 2.0)],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur",
        page: Page::Picture,
        label: "Motion blur",
        about: "The title's motion blur.",
        // advancedGraphics.motionBlur: frame_settings_apply_motion_blur.
        target: field(0x56C, Kind::Bool),
        choices: SWITCH,
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur_limit",
        page: Page::Picture,
        label: "Motion blur limit",
        about: "Longest blur, the limit of the motion blur's length (the title's default is 16).",
        // advancedGraphics.motionBlurLimit: read every frame by
        // frame_settings_apply_motion_blur.
        target: field(0x570, Kind::F32),
        choices: &[c("4", 4.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("24", 24.0), c("32", 32.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "motion_blur_scale",
        page: Page::Picture,
        label: "Motion blur scale",
        about: "Strength of the motion blur, a factor on its length (the title's default is 1).",
        target: field(0x574, Kind::F32),
        choices: &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "gamma",
        page: Page::Picture,
        label: "Gamma",
        about: "The picture's gamma, 2.4 at the title's default of 15 (gamma x 0.0533 + 1.6).",
        // graphics.gamma: frame_render_settings_init_q at the renderer's
        // start, and frame_settings_listener_gamma_q, a listener of the
        // settings manager's, at every apply that changes it.
        target: field(0x490, Kind::U32),
        choices: &[
            c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("5", 5.0), c("6", 6.0), c("7", 7.0),
            c("8", 8.0), c("9", 9.0), c("10", 10.0), c("11", 11.0), c("12", 12.0), c("13", 13.0), c("14", 14.0),
            c("15", 15.0), c("16", 16.0), c("17", 17.0), c("18", 18.0), c("19", 19.0), c("20", 20.0), c("21", 21.0),
            c("22", 22.0), c("23", 23.0), c("24", 24.0), c("25", 25.0), c("26", 26.0), c("27", 27.0), c("28", 28.0),
            c("29", 29.0), c("30", 30.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "sync_interval",
        page: Page::Picture,
        label: "Sync interval",
        about: "Display refreshes a frame; it sets the frame rate only while the frame-rate cap is 0.",
        // video.vSync: frame_settings_target_fps.
        target: field(0x664, Kind::U32),
        choices: &[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0)],
        when: When::Reset,
        env: None,
    },
    untested("desired_fps", "Desired frame rate", "A frame rate the title keeps beside the cap; no reader of it was found.", 0x49c, Kind::U32, &[c("30", 30.0), c("40", 40.0), c("60", 60.0)], When::Now),
    untested("directional_shadow_quality", "Sun shadow quality", "Quality of the sun's shadows.", 0x4a0, Kind::I32, QUALITY, When::Reset),
    // mac: SILICA_GI_QUALITY wins over the file (the lighting mode, tools/macos/play-rays.sh, sets medium: with rays that
    // hit, low makes light and shadow edges pop from frame to frame).
    Setting {
        env: Some("SILICA_GI_QUALITY"),
        ..untested("global_illumination_quality", "Global illumination quality", "Quality of the global illumination.", 0x4a8, Kind::I32, QUALITY, When::Reset)
    },
    untested("graphics_quality_preset", "Graphics quality preset", "The title's graphics preset number; no reader of it was found.", 0x4ac, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("lighting_quality", "Lighting quality", "Quality of the lighting.", 0x4b4, Kind::I32, QUALITY, When::Now),
    untested("local_shadow_quality", "Local shadow quality", "Quality of the shadows of local lights.", 0x4b8, Kind::I32, QUALITY, When::Reset),
    untested("mirror_quality", "Mirror quality", "Quality of mirror reflections.", 0x4bc, Kind::I32, QUALITY, When::Reset),
    untested("particle_quality", "Particle quality", "Quality of particles.", 0x4c0, Kind::I32, QUALITY, When::Now),
    untested("reflection_quality", "Reflection quality", "Quality of reflections.", 0x4c4, Kind::I32, QUALITY, When::Reset),
    untested("subsurface_scatter_quality", "Subsurface scattering", "Quality of subsurface scattering (skin and the like).", 0x4c8, Kind::I32, QUALITY, When::Reset),
    untested("tessellation", "Tessellation", "Tessellation level.", 0x4d0, Kind::I32, QUALITY, When::Now),
    untested("texture_quality", "Texture quality", "Texture quality; no reader of it was found.", 0x4d4, Kind::I32, QUALITY, When::Now),
    untested("volumetrics_quality", "Volumetrics quality", "Quality of volumetric effects (fog, light shafts).", 0x4d8, Kind::I32, QUALITY, When::Now),
    untested("water_quality", "Water quality", "Quality of water.", 0x4dc, Kind::I32, QUALITY, When::Now),
    // mac: advancedGraphics.asyncComputeEnabled (+0x4f0) is not offered here: with more
    // recording threads than the title's five (`SILICA_SUBRENDER_WORKERS`, on in the launcher) the title's
    // async compute is turned off for want of track slots, and this field would turn it on again.
    untested("alpha_transmission", "Light through thin surfaces", "Quality of light through thin surfaces (leaves, cloth).", 0x4f4, Kind::I32, QUALITY, When::Now),
    untested("bvh_quality", "Ray-tracing structure quality", "Quality of the ray-tracing structures.", 0x4f8, Kind::I32, QUALITY, When::Now),
    untested("damage_models_enabled", "Damage models", "Damage models of vehicles and objects.", 0x4fc, Kind::Bool, SWITCH, When::Now),
    untested("decal_quality", "Decal quality", "Quality of decals.", 0x500, Kind::I32, QUALITY, When::Now),
    untested("decoration_resolution_shift", "Decoration texture shift", "Resolution of decoration textures, as a power-of-two shift down.", 0x504, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Reset),
    untested("deepsurface_quality", "Deep surface quality", "Quality of deep surfaces (snow, mud, sand that deforms).", 0x508, Kind::I32, QUALITY, When::Reset),
    untested("directional_screen_space_shadow_quality", "Sun screen-space shadows", "Quality of the sun's screen-space shadows.", 0x50c, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("fur_display_quality", "Fur display quality", "Quality of fur.", 0x514, Kind::I32, QUALITY, When::Now),
    untested("grass_lod", "Grass detail distance", "Distance scale of grass detail.", 0x518, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("hair_gpu_memory_budget", "Hair memory budget", "Memory budget of hair on the card.", 0x51c, Kind::I32, QUALITY, When::Now),
    untested("hair_simulation_quality", "Hair simulation quality", "Quality of the hair simulation.", 0x520, Kind::I32, QUALITY, When::Now),
    // mac: `SILICA_DRAW_SCALE` (another project's switch, here the option's variable: both hold the same global).
    Setting { env: Some("SILICA_DRAW_SCALE"), ..untested("lod_scale", "Object detail distance", "Distance scale of object detail.", 0x524, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now) },
    untested("tex_lod_scale_global", "Texture distance, all", "Texture detail distance scale, all textures.", 0x528, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_mat_high", "Texture distance, high mat.", "Texture detail distance scale, high-detail materials.", 0x52c, Kind::F32, &[c("0.0625", 0.0625), c("0.125", 0.125), c("0.1875", 0.1875), c("0.25", 0.25), c("0.375", 0.375), c("0.5", 0.5), c("1", 1.0)], When::Now),
    untested("tex_lod_scale_mat_med", "Texture distance, medium mat.", "Texture detail distance scale, medium-detail materials.", 0x530, Kind::F32, &[c("0.125", 0.125), c("0.25", 0.25), c("0.375", 0.375), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("2", 2.0)], When::Now),
    untested("tex_lod_scale_mat_low", "Texture distance, low mat.", "Texture detail distance scale, low-detail materials.", 0x534, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_buildings", "Texture distance, buildings", "Texture detail distance scale, buildings.", 0x538, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_objects", "Texture distance, objects", "Texture detail distance scale, objects.", 0x53c, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_hd", "Texture distance, HD models", "Texture detail distance scale, high-detail models.", 0x540, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_orphan_hd", "Texture distance, lone HD", "Texture detail distance scale, high-detail models without a parent.", 0x544, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_lod", "Texture distance, distant", "Texture detail distance scale, distant models.", 0x548, Kind::F32, &[c("0.5", 0.5), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("8", 8.0)], When::Now),
    untested("tex_lod_scale_slod1", "Texture distance, far 1", "Texture detail distance scale, far models, level 1.", 0x54c, Kind::F32, &[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("6", 6.0), c("8", 8.0), c("16", 16.0)], When::Now),
    untested("tex_lod_scale_slod2", "Texture distance, far 2", "Texture detail distance scale, far models, level 2.", 0x550, Kind::F32, &[c("2", 2.0), c("4", 4.0), c("6", 6.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("32", 32.0)], When::Now),
    untested("tex_lod_scale_slod3", "Texture distance, far 3", "Texture detail distance scale, far models, level 3.", 0x554, Kind::F32, &[c("4", 4.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("24", 24.0), c("32", 32.0), c("64", 64.0)], When::Now),
    untested("tex_lod_scale_slod4", "Texture distance, far 4", "Texture detail distance scale, far models, level 4.", 0x558, Kind::F32, &[c("8", 8.0), c("16", 16.0), c("24", 24.0), c("32", 32.0), c("48", 48.0), c("64", 64.0), c("128", 128.0)], When::Now),
    untested("small_cull_threshold", "Small object cull size", "Size under which small objects are not drawn.", 0x55c, Kind::F32, &[c("0", 0.0), c("0.5", 0.5), c("1", 1.0), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("max_tex_upgrades_per_frame", "Texture upgrades a frame", "Texture detail upgrades the streamer makes a frame at most.", 0x560, Kind::I32, &[c("1", 1.0), c("2", 2.0), c("5", 5.0), c("10", 10.0), c("20", 20.0), c("40", 40.0)], When::Now),
    untested("texture_streaming_quality", "Texture streaming quality", "Quality of texture streaming.", 0x564, Kind::I32, QUALITY, When::Now),
    untested("lens_flares_screen_res_div_exponent", "Lens flare resolution shift", "Resolution of lens flares, as a power-of-two division of the screen.", 0x568, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0)], When::Now),
    untested("ped_max_texture_quality", "People texture limit", "Highest texture quality of people.", 0x57c, Kind::I32, QUALITY, When::Now),
    untested("ped_prop_max_texture_quality", "People props texture limit", "Highest texture quality of people's props.", 0x580, Kind::I32, QUALITY, When::Now),
    untested("pom_quality", "Parallax occlusion quality", "Quality of parallax occlusion mapping.", 0x584, Kind::I32, QUALITY, When::Now),
    untested("rt_directional_shadows", "Ray-traced sun shadows", "Ray-traced shadows of the sun.", 0x588, Kind::I32, QUALITY, When::Now),
    untested("rt_local_shadows", "Ray-traced local shadows", "Ray-traced shadows of local lights.", 0x58c, Kind::I32, QUALITY, When::Now),
    untested("rt_lod_light_shadows", "Ray-traced distant lights", "Ray-traced shadows of distant lights.", 0x590, Kind::Bool, SWITCH, When::Now),
    untested("rt_dynamic_shadows", "Ray-traced moving shadows", "Ray-traced shadows of moving objects.", 0x591, Kind::Bool, SWITCH, When::Now),
    untested("shadow_alpha_shadow_quality", "See-through shadow quality", "Quality of shadows of see-through surfaces.", 0x59c, Kind::I32, QUALITY, When::Now),
    untested("shadow_alpha_tinted_shadows", "Tinted see-through shadows", "Tinted shadows of see-through surfaces.", 0x5a0, Kind::Bool, SWITCH, When::Now),
    untested("shadow_grass_shadows", "Grass shadows", "Quality of grass shadows.", 0x5a4, Kind::I32, QUALITY, When::Now),
    untested("shadow_long_shadows", "Long shadows", "Long shadows.", 0x5a8, Kind::Bool, SWITCH, When::Now),
    untested("shadow_particle_shadows", "Particle shadows", "Shadows of particles.", 0x5a9, Kind::Bool, SWITCH, When::Now),
    untested("shadow_soft_shadows", "Soft shadows", "Soft shadows.", 0x5ac, Kind::I32, QUALITY, When::Reset),
    untested("sharpen_intensity", "Sharpening strength (adv.)", "A second sharpening strength, of the advanced part; no reader of it was found.", 0x5b4, Kind::F32, &[c("0", 0.0), c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.25", 1.25), c("1.5", 1.5), c("2", 2.0)], When::Now),
    untested("ssro_sample_count", "Screen-space samples", "Samples of the screen-space reflection and occlusion.", 0x5b8, Kind::I32, &[c("1", 1.0), c("2", 2.0), c("4", 4.0), c("8", 8.0)], When::Now),
    untested("transfer_queues_enabled", "Transfer queues", "Lets the title use its transfer queues.", 0x5c4, Kind::Bool, SWITCH, When::Now),
    untested("tree_quality", "Tree quality", "Quality of trees.", 0x5c8, Kind::I32, QUALITY, When::Now),
    untested("tree_tessellation_enabled", "Tree tessellation", "Tessellation of trees.", 0x5cc, Kind::Bool, SWITCH, When::Now),
    untested("imposter_quality", "Imposter quality", "Quality of imposters (flat stand-ins for distant objects).", 0x5d0, Kind::I32, QUALITY, When::Now),
    untested("vehicle_lod_bias", "Vehicle detail bias", "Detail bias of vehicles.", 0x5d4, Kind::F32, &[c("-1", -1.0), c("-0.5", -0.5), c("0", 0.0), c("0.5", 0.5), c("1", 1.0)], When::Now),
    untested("vehicle_max_texture_quality", "Vehicle texture limit", "Highest texture quality of vehicles.", 0x5d8, Kind::I32, QUALITY, When::Now),
    untested("vehicle_hd_count", "High-detail vehicles", "Vehicles in high detail at once.", 0x5dc, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("6", 6.0), c("8", 8.0)], When::Now),
    untested("volumetrics_lighting_quality", "Volumetric lighting quality", "Quality of the lighting of volumetric effects.", 0x5e0, Kind::I32, QUALITY, When::Reset),
    untested("volumetrics_raymarch_resolution_unclamped", "Volumetric full resolution", "Ray marching of volumetric effects at an unclamped resolution.", 0x5e8, Kind::Bool, SWITCH, When::Reset),
    untested("water_lighting_quality", "Water lighting quality", "Quality of the lighting of water.", 0x5ec, Kind::I32, QUALITY, When::Reset),
    untested("water_reflection_res_x", "Water reflection width", "Width of the water reflection.", 0x5f0, Kind::I32, &[c("256", 256.0), c("512", 512.0), c("1024", 1024.0), c("2048", 2048.0)], When::Now),
    untested("water_reflection_res_y", "Water reflection height", "Height of the water reflection.", 0x5f4, Kind::I32, &[c("128", 128.0), c("256", 256.0), c("512", 512.0), c("1024", 1024.0)], When::Now),
    untested("water_reflection_ssr", "Water screen-space reflection", "Screen-space reflections on water.", 0x5f8, Kind::Bool, SWITCH, When::Now),
    untested("water_simulation_quality", "Water simulation quality", "Quality of the water simulation.", 0x604, Kind::I32, QUALITY, When::Reset),
    untested("water_surface_wave_sim_quality", "Water wave simulation", "Quality of the water surface wave simulation.", 0x608, Kind::I32, QUALITY, When::Now),
    untested("water_tessellation_quality", "Water tessellation", "Tessellation of water.", 0x60c, Kind::I32, QUALITY, When::Now),
    untested("weapon_max_texture_quality", "Weapon texture limit", "Highest texture quality of weapons.", 0x610, Kind::I32, QUALITY, When::Now),
    untested("world_height_shadow_quality", "Height-map shadow quality", "Quality of the world height-map shadows.", 0x614, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("map_msaa", "Map multisampling", "Multisampling of the map.", 0x618, Kind::Bool, SWITCH, When::Now),
    untested("vrs_enabled", "Variable-rate shading", "Variable-rate shading.", 0x619, Kind::Bool, SWITCH, When::Now),
    untested("timecycle_quality", "Time-of-day quality", "Quality of the time-of-day effects.", 0x61c, Kind::I32, QUALITY, When::Now),
    untested("manual_mip_bias", "Texture level bias", "Texture level bias added by hand (below 0 sharper, above 0 blurrier).", 0x620, Kind::F32, &[c("-2", -2.0), c("-1", -1.0), c("-0.5", -0.5), c("0", 0.0), c("0.5", 0.5), c("1", 1.0)], When::Now),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The menu's wrap (`silica_hle::settings::menu`): words in lines of at most `width` characters.
    fn lines(text: &str, width: usize) -> usize {
        let (mut lines, mut len) = (1, 0);
        for word in text.split_whitespace() {
            if len != 0 && len + 1 + word.len() > width {
                lines += 1;
                len = word.len();
            } else {
                len += word.len() + usize::from(len != 0);
            }
        }
        lines
    }

    #[test]
    fn every_option_fits_the_menu_and_the_block() {
        for (i, s) in all().enumerate() {
            assert!(all().take(i).all(|o| o.key != s.key), "{}: a key twice", s.key);
            // The menu (`silica_hle::settings::look`) shows five rows of about 58 characters of what an option does, the
            // label in 32 columns and a value in 26 (with "default (...)" or "title (...)" around it).
            assert!(lines(s.about, 58) <= 5, "{}: its description takes more than five rows", s.key);
            assert!(s.label.len() <= 30, "{}: its label is too long", s.key);
            assert!(!s.choices.is_empty(), "{}: nothing to choose", s.key);
            for c in s.choices {
                assert!(c.text.len() <= 21, "{}: {} is too long for the value column", s.key, c.text);
                assert!(!c.text.eq_ignore_ascii_case("default"), "{}: default is every option's own word", s.key);
            }
            if let Some(text) = s.target.layer_default() {
                assert!(text.len() + "default ()".len() <= 25, "{}: its default's text is too long", s.key);
            }
            match s.target {
                Target::Field { at, kind } => {
                    let size = if kind == Kind::Bool { 1 } else { 4 };
                    assert!(at + size <= BLOCK_SIZE, "{}: outside the block", s.key);
                }
                Target::OutputSize { width_at, height_at } => assert!(width_at + 4 <= BLOCK_SIZE && height_at + 4 <= BLOCK_SIZE),
                _ => assert!(!s.target.in_block()),
            }
        }
    }

    #[test]
    fn a_size_is_one_number_and_back() {
        assert_eq!(size_of(size(3840, 2160)), (3840, 2160));
        assert_eq!(size_of(size(1280, 720)), (1280, 720));
    }
}
