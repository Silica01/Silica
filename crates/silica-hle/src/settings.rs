//! The layer's settings for the title (`silica_game::settings`): the
//! settings file beside the saves, the values it gives put into the
//! title's settings blocks at the title's own points, and the menu over
//! the game that changes them (F10, [`input`]).
//!
//! The layer's own options ([`ours`]) are the native Metal backend's
//! (`silica_game::settings`).
//!
//! How a value reaches the title: at the entry of every
//! `frame_settings_mgr_apply` ([`applying`]), the block the title is about
//! to make current gets every value of ours, so the boot apply has them
//! before anything reads them. What this run puts in is fixed at the start
//! for an option that takes effect at the next start. An option that takes
//! effect while the title runs is changed the way the title's menu pages
//! change a setting: at the entry of the condition of the settings
//! manager's update ([`asking`]), which the title asks every frame, a copy
//! of the current block with the new value goes to the manager's set. The set keeps it as
//! pending, which the update then commits through the apply, or, for a
//! field of the title's restart list, as restart-pending with a frame
//! reset asked for, which the render thread commits at its next frame
//! boundary before it makes the renderer's resources again
//! (`silica_game::settings::When::Reset`).

mod file;
mod look;
mod menu;
pub mod scale;
mod sweep;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};

use silica_game::hooks::SettingsManager;
use silica_game::settings::{BLOCK_SIZE, Control, Kind, Setting, Target, When, all, size, size_of};

pub use menu::{BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RIGHT, TOGGLE, UP, input};

/// An option's value: one of its choices, or `None`, the title's own (the
/// layer's, for one of the layer's options).
type Pick = Option<usize>;

struct Opt {
    def: &'static Setting,
    /// The file's value.
    wanted: Pick,
    /// What this run puts into the title: the file's value at the start for
    /// an option that takes effect at the next start, the last one given to
    /// The title for one that takes effect at once.
    running: Pick,
    /// A change of an option that takes effect at once, waiting for the
    /// manager's next update.
    queued: Option<Pick>,
    /// The title's own value as its blocks carry it where ours is not in
    /// them (read at its first apply for every option).
    title: Option<f64>,
    /// The environment's value, when a variable fixes the option: its text
    /// and the number.
    env: Option<(String, f64)>,
    /// The launcher's value while the file leaves the option at default;
    /// unlike `env` the menu can change it ([`start`]).
    start: Option<f64>,
}

impl Opt {
    /// The number this run writes, if any.
    fn written(&self) -> Option<f64> {
        self.env
            .as_ref()
            .map(|e| e.1)
            .or_else(|| self.running.map(|i| self.def.choices[i].value))
            .or(self.start)
    }

    /// When a change takes effect in this run. One of the layer's own
    /// options does not go through the title's settings manager.
    fn when(&self, live: bool) -> When {
        match self.def.when {
            When::Now | When::Reset if !live && self.def.target.in_block() => {
                When::Start("no hook of the condition of the settings manager's update")
            }
            When::Reset if self.def.target == Target::UpscalerScale && !scale::live() => {
                When::Start("no hook of the title's frame reset")
            }
            w => w,
        }
    }

    fn text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => self.def.choices[i].text.to_owned(),
            None if let Some(ours) = self.def.target.layer_default() => format!("default ({ours})"),
            None if let Some(v) = self.start => format!("launcher ({})", self.number(v)),
            None => match self.title {
                Some(v) => format!("title ({})", self.number(v)),
                None => "title".to_owned(),
            },
        }
    }

    /// A number as its choice's text if one has it.
    fn number(&self, v: f64) -> String {
        if let Some(c) = self.def.choices.iter().find(|c| (c.value - v).abs() < 1e-4) {
            return c.text.to_owned();
        }
        if let Target::OutputSize { .. } = self.def.target {
            let (w, h) = size_of(v);
            return format!("{w}x{h}");
        }
        let t = format!("{v:.3}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

struct State {
    path: PathBuf,
    file: file::File,
    opts: Vec<Opt>,
    menu: menu::Menu,
    /// mac: whether a panel shown is drawn in this run ([`load`]).
    drawn: bool,
    /// The title's settings manager as the hooks found it, and whether its
    /// update is hooked (changes at once).
    manager: Option<&'static SettingsManager>,
    live: bool,
    /// The title's first apply was seen.
    applied: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// A change waits for the manager's update: the one thing the update's
/// hook reads while none does.
static QUEUED: AtomicBool = AtomicBool::new(false);
/// The title's settings manager update's condition was hooked: [`asking`]
/// runs every frame (the LOD scale's hold rides on it).
static LIVE: AtomicBool = AtomicBool::new(false);
/// The world LOD scale the `lod_scale` option asked for,
/// as f32 bits (`0` = nothing asked): the title's LOD start-up stores 1.0
/// over it and a subsystem init 0.0, and its per-frame consumer divides by
/// it, so [`lod_scale_once`] puts the asked value back.
static LOD_WANT: AtomicU32 = AtomicU32::new(0);
/// Where the title keeps that scale (the table's global plus the image's
/// base; `0` until `apps/silica` `hooks.rs` `lod_scale` installed it).
static LOD_SCALE_AT: AtomicUsize = AtomicUsize::new(0);
/// Corrections said so far, to the log's sixteen lines a run.
static LOD_SAID: AtomicU8 = AtomicU8::new(0);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The choice of `s` whose text is `value` (any case) or whose number it
/// is; `Some(None)` for `default`, `None` if it is neither.
fn parse(s: &Setting, value: &str) -> Option<Pick> {
    if value.eq_ignore_ascii_case("default") {
        return Some(None);
    }
    if let Some(i) = s
        .choices
        .iter()
        .position(|c| c.text.eq_ignore_ascii_case(value))
    {
        return Some(Some(i));
    }
    let n = value.parse::<f64>().ok()?;
    s.choices
        .iter()
        .position(|c| (c.value - n).abs() < 1e-4)
        .map(Some)
}

/// `SILICA_DRAW_SCALE_START` (the start script's, from the Mac's memory):
/// where "Object detail distance" stands until the file or the menu gives it
/// a value. `SILICA_DRAW_SCALE` fixes it instead.
fn start(s: &Setting) -> Option<f64> {
    if s.key != "lod_scale" {
        return None;
    }
    start_value(&std::env::var("SILICA_DRAW_SCALE_START").ok()?)
}

fn start_value(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| (0.2..=4.0).contains(v))
}

/// The environment's value for `s`, if a variable fixes it.
fn env(s: &Setting) -> Option<(String, f64)> {
    let var = s.env?;
    let text = std::env::var(var).ok()?;
    // mac: a choice by its name, as the file has it (`medium`, `balanced`).
    let named = || s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value);
    let value = match s.target {
        // mac: a distance scale (`SILICA_DRAW_SCALE`), as `0.7` or `70%`.
        Target::Field { kind: Kind::F32, .. } => named().or_else(|| {
            let t = text.trim();
            let v = match t.strip_suffix('%') {
                Some(pct) => pct.trim().parse::<f64>().ok().map(|p| p / 100.0),
                None => t.parse::<f64>().ok(),
            };
            v.filter(|v| v.is_finite() && (0.2..=1.5).contains(v))
        }),
        Target::Field { .. } => named().or_else(|| {
            text.trim()
                .parse::<u32>()
                .ok()
                .filter(|r| (1..=1000).contains(r))
                .map(f64::from)
        }),
        // One of the title's sizes, by its text (`2560x1440`).
        Target::OutputSize { .. } => named(),
        // mac: the upscaler's mode has no variable of the launcher's
        // (`SILICA_UPSCALER_MODE`, by its name: the lighting mode,
        // `tools/macos/play-rays.sh`, sets it).
        Target::UpscalerScale => named(),
        // A share, as `0.4` or `40%` (vodka's `parse_scale_env`).
        Target::CrowdDensity | Target::TrafficDensity => {
            let t = text.trim();
            let v = match t.strip_suffix('%') {
                Some(pct) => pct.trim().parse::<f64>().ok().map(|p| p / 100.0),
                None => t.parse::<f64>().ok(),
            };
            v.filter(|v| v.is_finite() && (0.0..=1.5).contains(v))
        }
        // mac: the layer's own options have their variables already (the
        // launcher's, read by the bridge and the FidelityFX stand-in): the
        // file's "default" leaves each as its variable says, so none fixes
        // an option here.
        Target::Upscaler
        | Target::FrameGeneration
        | Target::FrameGenerationClean
        | Target::PresentFilter
        | Target::FrameCounter
        | Target::Control(_)
        | Target::Key(_)
        | Target::ResetControls
        | Target::DualSense(_) => None,
    };
    match value {
        Some(v) => Some((text.trim().to_owned(), v)),
        None => {
            tracing::warn!("settings: {var}={text} is not a value this option takes, not used");
            None
        }
    }
}

/// mac: the scaler the settings ask of the FidelityFX stand-in (0 MetalFX
/// temporal, 1 MetalFX spatial, 2 bilinear), or [`AS_ENVIRONMENT`]: read
/// at each of the title's upscales (`crate::modules::fidelityfx`).
static UPSCALER: AtomicU32 = AtomicU32::new(AS_ENVIRONMENT);
const AS_ENVIRONMENT: u32 = u32::MAX;

/// The scaler the settings ask for, if they ask for one: `None` leaves
/// what `SILICA_FIDELITYFX_METALFX` says.
pub fn upscaler_asked() -> Option<u32> {
    match UPSCALER.load(Ordering::Relaxed) {
        AS_ENVIRONMENT => None,
        v => Some(v),
    }
}

/// How the FidelityFX stand-in stands, for the menu.
fn upscaler_status() -> String {
    #[cfg(windows)]
    {
        crate::modules::fidelityfx::metalfx_status()
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

/// Gives the layer the value of one of its own options that takes effect
/// while the title runs (`None`: its default, what the option's environment
/// variable says); nothing for the others.
fn ours(target: Target, value: Option<f64>) {
    use silica_gpu::live::{self, Live};
    let number = value.map(|v| v as u32);
    match target {
        Target::Upscaler => UPSCALER.store(number.unwrap_or(AS_ENVIRONMENT), Ordering::Relaxed),
        Target::UpscalerScale => scale::ask(value),
        Target::FrameGeneration => live::ask(Live::FrameGeneration, number),
        Target::FrameGenerationClean => live::ask(Live::FrameGenerationClean, number),
        Target::PresentFilter => live::ask(Live::PresentFilter, number),
        Target::FrameCounter => live::ask(Live::FrameCounter, number),
        Target::Control(control) => crate::modules::gameinput::controls::set(control, value),
        Target::Key(action) => crate::modules::gameinput::controls::set_key(action, value.map(|v| v as u8)),
        Target::CrowdDensity => crate::population::set_crowd(value.map(|v| v as f32)),
        Target::TrafficDensity => crate::population::set_traffic(value.map(|v| v as f32)),
        Target::DualSense(n) => {
            if let Some(control) = silica_gpu::dualsense::Control::of(n) {
                silica_gpu::dualsense::ask(control, number);
            }
        }
        Target::Field { .. } | Target::OutputSize { .. } | Target::ResetControls => {}
    }
}

/// How one of the layer's own options stands, where it can say: a line
/// for the menu, empty with nothing to say.
fn ours_status(target: Target) -> String {
    use silica_gpu::live::{self, Live};
    match target {
        Target::Upscaler => upscaler_status(),
        Target::UpscalerScale => scale::status(),
        Target::FrameGeneration => match live::state(Live::FrameGeneration) {
            Some((_, false)) => "Not on this Mac: MetalFX frame interpolation needs macOS 26.".to_owned(),
            Some((1, true)) => "On: needs the temporal upscaler, and shows while the world is drawn.".to_owned(),
            Some((_, true)) => "Off.".to_owned(),
            None => String::new(),
        },
        Target::FrameGenerationClean => match live::state(Live::FrameGenerationClean) {
            Some((1, _)) => "On.".to_owned(),
            Some(_) => "Off: the title's motion vectors as they are, and a fixed camera.".to_owned(),
            None => String::new(),
        },
        Target::PresentFilter => match live::state(Live::PresentFilter) {
            Some((0, _)) => "Nearest texel.".to_owned(),
            Some((1, _)) => "Linear.".to_owned(),
            Some((_, _)) => "MetalFX spatial, where the window is larger than the picture.".to_owned(),
            None => String::new(),
        },
        Target::Control(control) => crate::modules::gameinput::controls::status(control),
        Target::Key(action) => crate::modules::gameinput::controls::key_status(action),
        Target::CrowdDensity => crate::population::crowd_status(),
        Target::TrafficDensity => crate::population::traffic_status(),
        Target::DualSense(n) => dualsense_status(n),
        Target::FrameCounter | Target::Field { .. } | Target::OutputSize { .. } | Target::ResetControls => String::new(),
    }
}

/// The DualSense page's line for one row (the original project's native DualSense).
fn dualsense_status(n: u8) -> String {
    use silica_gpu::dualsense::{self, Observer};
    if !dualsense::available() {
        return "No native DualSense connected (SILICA_DUALSENSE=1 on Metal, over Bluetooth).".to_owned();
    }
    match n {
        5 if !Observer::Vehicle.ready() && !Observer::Effects.ready() => {
            "Needs the title's effects (SILICA_DS_TRIGGERS) or SILICA_DUALSENSE_NOTCH=1 at start.".to_owned()
        }
        silica_game::settings::DUALSENSE_LIMITER if !Observer::Limiter.ready() => {
            "Needs SILICA_DUALSENSE_NOTCH=1 and SILICA_DUALSENSE_SPEED_LIMITER=1 at start.".to_owned()
        }
        6 if !Observer::Effects.ready() => "The title's effects are not forwarded (SILICA_DS_TRIGGERS=0?).".to_owned(),
        10 if !Observer::Map.ready() => "Map gestures need SILICA_DUALSENSE_MAP=1 at start; swipes work.".to_owned(),
        _ => "Native DualSense connected.".to_owned(),
    }
}

/// Writes the file's text, through a new file put in its place.
fn save(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension("ini.new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// Reads the settings file at `path`, writing it with its defaults first
/// if there is none, and says in the log what it changes. Call before the
/// title runs. mac: `drawn` says whether this run's backend draws the
/// menu's panel (the native Metal one does, `silica_gpu::overlay`);
/// where none is drawn the menu's key does nothing, and the file alone
/// sets the options.
pub fn load(path: PathBuf, drawn: bool) {
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let text = file::default_text();
            match save(&path, &text) {
                Ok(()) => println!(
                    "settings       {} written with its defaults",
                    path.display()
                ),
                Err(e) => tracing::warn!(
                    "settings: {} not written ({e}), the defaults are used",
                    path.display()
                ),
            }
            text
        }
        Err(e) => {
            tracing::warn!(
                "settings: {} not read ({e}), the defaults are used",
                path.display()
            );
            String::new()
        }
    };
    let file = file::File::parse(&text);
    let mut opts: Vec<Opt> = all()
        .map(|def| Opt {
            def,
            wanted: None,
            running: None,
            queued: None,
            title: None,
            env: env(def),
            start: start(def),
        })
        .collect();
    for line in file.strays() {
        tracing::warn!(
            "settings: {} line {line}: not a `key = value` line, ignored",
            path.display()
        );
    }
    for e in file.entries() {
        let Some(o) = opts.iter_mut().find(|o| o.def.key == e.key) else {
            tracing::warn!(
                "settings: {} line {}: unknown key `{}`, ignored",
                path.display(),
                e.line,
                e.key
            );
            continue;
        };
        match parse(o.def, e.value) {
            Some(pick) => o.wanted = pick,
            None => tracing::warn!(
                "settings: {} line {}: `{}` is not a value of {} ({}), ignored",
                path.display(),
                e.line,
                e.value,
                e.key,
                file::values(o.def)
            ),
        }
    }
    for o in &mut opts {
        o.running = o.wanted;
        ours(o.def.target, o.written());
    }
    let set: Vec<String> = opts
        .iter()
        .filter(|o| o.wanted.is_some())
        .map(|o| format!("{}={}", o.def.key, o.text(o.wanted)))
        .collect();
    let fixed: Vec<String> = opts
        .iter()
        .filter_map(|o| {
            o.env
                .as_ref()
                .map(|(t, _)| format!("{}={t} ({})", o.def.key, o.def.env.unwrap_or_default()))
        })
        .collect();
    let started: Vec<String> = opts
        .iter()
        .filter(|o| o.env.is_none() && o.wanted.is_none())
        .filter_map(|o| o.start.map(|v| format!("{}={}", o.def.key, o.number(v))))
        .collect();
    println!(
        "settings       {}: {}{}{}",
        path.display(),
        if set.is_empty() {
            "every option at default (the title's own values)".to_owned()
        } else {
            format!(
                "{} of {} options set: {}",
                set.len(),
                opts.len(),
                set.join(", ")
            )
        },
        if fixed.is_empty() {
            String::new()
        } else {
            format!("; fixed by the environment: {}", fixed.join(", "))
        },
        if started.is_empty() {
            String::new()
        } else {
            format!("; the launcher's until changed in the menu: {}", started.join(", "))
        }
    );
    for o in opts.iter().filter(|o| matches!(o.def.target, Target::OutputSize { .. })) {
        let given = match (&o.env, o.running) {
            (Some((_, v)), _) => format!("{} from {}", o.number(*v), o.def.env.unwrap_or_default()),
            (None, Some(i)) => format!("{} from {}", o.def.choices[i].text, path.display()),
            (None, None) => "The title's own, its saved setting".to_owned(),
        };
        println!("resolution     the title's output size this run: {given}");
    }
    *state() = Some(State {
        path,
        file,
        opts,
        menu: menu::Menu::default(),
        drawn,
        manager: None,
        live: false,
        applied: false,
    });
    sweep::start();
}

/// One step along the choices of the control `control` (the mouse look's speed on its keys), kept in the file.
pub fn step(control: Control, up: bool) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Some(o) = s.opts.iter().position(|o| o.def.target == Target::Control(control)) else { return };
    let choices = s.opts[o].def.choices;
    let now = match s.opts[o].wanted {
        Some(i) => choices[i].value,
        None => crate::modules::gameinput::controls::value(control),
    };
    let next = if up {
        choices.iter().position(|c| c.value > now + 1e-4)
    } else {
        choices.iter().rposition(|c| c.value < now - 1e-4)
    };
    if next.is_some() {
        menu::change(s, o, next);
    }
}

/// Takes the keys and controls from the settings file again when it was changed outside the menu. Asked by input
/// about once a second.
pub fn look_at_file() {
    static SEEN: Mutex<Option<std::time::SystemTime>> = Mutex::new(None);
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Ok(at) = std::fs::metadata(&s.path).and_then(|m| m.modified()) else { return };
    let before = SEEN.lock().unwrap_or_else(|e| e.into_inner()).replace(at);
    if before.is_none_or(|b| b == at) || s.menu.shown() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&s.path) else { return };
    let file = file::File::parse(&text);
    if file.text() == s.file.text() {
        return;
    }
    let mut changed = 0;
    for o in s.opts.iter_mut().filter(|o| matches!(o.def.target, Target::Control(_) | Target::Key(_)) && o.def.when == When::Now) {
        let pick = file.entries().filter(|e| e.key == o.def.key).last().map_or(Some(None), |e| parse(o.def, e.value));
        let Some(pick) = pick else {
            tracing::warn!("settings: {}: a value the option does not have, left as it was", o.def.key);
            continue;
        };
        if o.wanted != pick {
            (o.wanted, o.running) = (pick, pick);
            ours(o.def.target, pick.map(|i| o.def.choices[i].value));
            changed += 1;
        }
    }
    s.file = file;
    println!("settings       {} changed outside the menu: {changed} keys and controls taken", s.path.display());
}

/// The title's settings manager is hooked: its apply always, its update's
/// condition if `live` (else every change waits for the next start).
pub fn hooked(manager: &'static SettingsManager, live: bool) {
    LIVE.store(live, Ordering::Relaxed);
    if let Some(s) = state().as_mut() {
        s.manager = Some(manager);
        s.live = live;
    }
}

/// Whether the title's update's condition is hooked: [`asking`] (with the
/// LOD scale's hold in it) runs every frame.
pub fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// Where the title keeps its world LOD scale, in the
/// image (`silica_game::hooks::LodScale`).
pub fn lod_scale_at(at: usize) {
    LOD_SCALE_AT.store(at, Ordering::Relaxed);
}

/// The value the `lod_scale` option asks this run for, `None` for the
/// title's own (`0` = nothing asked).
fn lod_want(want: Option<f64>) {
    LOD_WANT.store(want.map_or(0, |v| (v as f32).to_bits()), Ordering::Relaxed);
}

/// One look at the title's world LOD scale and its correction: the value
/// found before the write, when it wrote. Nothing is touched while nothing
/// is asked for, and an equal value is not written again.
fn lod_hold(want: u32, at: usize) -> Option<u32> {
    if want == 0 || at == 0 {
        return None;
    }
    // SAFETY: the global the table names, in the image at `at` (the caller
    // stored the table's offset plus the base before the title ran): a f32,
    // read and written as the u32 the title's own store makes it.
    let was = unsafe { (at as *const u32).read_volatile() };
    if was == want {
        return None;
    }
    // SAFETY: as above; the width and alignment the title stores it with.
    unsafe { (at as *mut u32).write_volatile(want) };
    Some(was)
}

/// Whether a correction may be said: sixteen lines a run, then silence.
fn lod_say(said: &AtomicU8) -> bool {
    let n = said.load(Ordering::Relaxed);
    if n >= 16 {
        return false;
    }
    said.store(n + 1, Ordering::Relaxed);
    true
}

/// One hold of the title's world LOD scale: what the
/// `lod_scale` option asked for is put back whenever the title replaced it
/// (its LOD start-up stores 1.0 at +0x1df504d, a subsystem init 0.0 at
/// +0x5c7c855, about 40 s into a run, and the per-frame consumer divides by
/// it). Called at the entry of the settings manager update's condition,
/// which the title asks every frame in the world; from a thread's loop when
/// that condition is not watched.
pub fn lod_scale_once() {
    let want = LOD_WANT.load(Ordering::Relaxed);
    let Some(was) = lod_hold(want, LOD_SCALE_AT.load(Ordering::Relaxed)) else {
        return;
    };
    if lod_say(&LOD_SAID) {
        tracing::info!(
            "settings: object detail distance put back to {} (the title had stored {})",
            f32::from_bits(want),
            f32::from_bits(was)
        );
    }
}

/// Reads a field of a settings block.
///
/// # Safety
/// `block` must be a settings block of [`BLOCK_SIZE`] bytes.
unsafe fn read(block: *const u8, at: usize, kind: Kind) -> f64 {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => f64::from(p.read()),
            Kind::U32 => f64::from(p.cast::<u32>().read_unaligned()),
            Kind::I32 => f64::from(p.cast::<i32>().read_unaligned()),
            Kind::F32 => f64::from(p.cast::<f32>().read_unaligned()),
        }
    }
}

/// Writes a field of a settings block.
///
/// # Safety
/// As [`read`], and the block writable.
unsafe fn write(block: *mut u8, at: usize, kind: Kind, v: f64) {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => p.write(u8::from(v != 0.0)),
            Kind::U32 => p.cast::<u32>().write_unaligned(v as u32),
            Kind::I32 => p.cast::<i32>().write_unaligned(v as i32),
            Kind::F32 => p.cast::<f32>().write_unaligned(v as f32),
        }
    }
}

/// The value an option has in a settings block; `None` for one of the
/// layer's own options.
///
/// # Safety
/// As [`read`].
unsafe fn get(block: *const u8, target: Target) -> Option<f64> {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => Some(read(block, at, kind)),
            Target::OutputSize { width_at, height_at } => Some(size(
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            )),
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
            | Target::DualSense(_) => None,
        }
    }
}

/// Puts an option's value into a settings block; nothing for one of the
/// layer's own options.
///
/// # Safety
/// As [`write`].
unsafe fn put(block: *mut u8, target: Target, v: f64) {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => write(block, at, kind, v),
            Target::OutputSize { width_at, height_at } => {
                let (w, h) = size_of(v);
                write(block, width_at, Kind::U32, f64::from(w));
                write(block, height_at, Kind::U32, f64::from(h));
            }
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
            | Target::DualSense(_) => {}
        }
    }
}

/// At the entry of `frame_settings_mgr_apply(manager, block, flag)`: our
/// values into `block`, which the title is about to make current; the
/// title's own values read from it first where ours are not in it.
///
/// # Safety
/// `block` must be the title's settings block, [`BLOCK_SIZE`] bytes,
/// writable, and not read by another thread meanwhile.
pub unsafe fn applying(block: *mut u8) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let first = !s.applied;
    s.applied = true;
    let mut ours = Vec::new();
    for o in &mut s.opts {
        if o.def.key == "lod_scale" {
            lod_want(o.written());
        }
        // The frame clock holds a frame-rate limit against the title's stale interval requests
        // (the original project 5f7bb39): told whenever the limit given to the title changes.
        if o.def.env == Some("SILICA_FRAME_RATE") {
            static TOLD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
            let fps = o.written().map_or(0, |v| v as u32);
            if TOLD.swap(fps, Ordering::AcqRel) != fps {
                silica_gpu::frame::set_cap((fps != 0).then_some(fps));
            }
        }
        // SAFETY: the caller's block.
        let Some(was) = (unsafe { get(block, o.def.target) }) else {
            continue;
        };
        match o.written() {
            None => o.title = Some(was),
            Some(v) => {
                if first {
                    o.title = Some(was);
                }
                // SAFETY: as above, and writable (the caller).
                unsafe { put(block, o.def.target, v) };
                if first {
                    ours.push(format!(
                        "{} {} (the title's {})",
                        o.def.key,
                        o.number(v),
                        o.number(was)
                    ));
                }
                if o.def.env == Some("SILICA_FRAME_RATE") && o.env.is_some() && was != v {
                    println!(
                        "frame rate     the title's settings held a cap of {was} frames a second: made {v} (SILICA_FRAME_RATE)"
                    );
                }
            }
        }
    }
    if first {
        println!(
            "settings       the title's first settings apply: {}",
            if ours.is_empty() {
                "nothing of ours in it".to_owned()
            } else {
                format!("ours put in: {}", ours.join(", "))
            }
        );
    }
}

/// At the entry of `frame_settings_mgr_needs_update(manager)`: a change
/// waiting to take effect in this run goes to the manager's set in a copy
/// of its current block, unless the manager holds a pending or a
/// restart-pending block of its own (then at a later frame).
///
/// The place is the title's: the manager's update is a node of a job
/// graph the title begins every frame, and this function is the node's
/// condition. With the settings file idle and nothing pending it answers
/// no and the update is not entered, which is every frame of the world;
/// the update itself is no place to hand a change over. The condition is
/// asked every frame, after the frame before's run of the graph was waited
/// for and before this one's update can be queued, so the set races with
/// no update, and its answer then has the pending flag the set raised:
/// the update commits the change in the same frame. A change of the
/// restart list needs no update (`silica_game::settings::When::Reset`).
///
/// The frame's ask is also where the world LOD scale is held
/// ([`lod_scale_once`]): before any return, so a frame
/// that hands nothing over still corrects the scale the title replaced.
///
/// # Safety
/// `manager` must be the title's settings manager, at the entry of its
/// update's condition.
pub unsafe fn asking(manager: usize) {
    lod_scale_once();
    if !QUEUED.load(Ordering::Acquire) {
        return;
    }
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Some(m) = s.manager else { return };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    if busy {
        return;
    }
    // Aligned as the title's own blocks; a copy the title only reads.
    let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes; written only
    // on this thread (by the apply).
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE)
    };
    let mut given = Vec::new();
    for o in &mut s.opts {
        let Some(pick) = o.queued.take() else {
            continue;
        };
        o.running = pick;
        if o.def.target.in_block()
            && let Some(v) = pick.map(|i| o.def.choices[i].value).or(o.start).or(o.title)
        {
            // SAFETY: our copy, BLOCK_SIZE bytes.
            unsafe { put(block, o.def.target, v) };
            given.push(format!("{}={}", o.def.key, o.number(v)));
        }
    }
    QUEUED.store(false, Ordering::Release);
    drop(guard);
    if given.is_empty() {
        return;
    }
    // SAFETY: the manager's vtable and its set slot (the table); the set
    // reads the copy (frame_settings_copy into its pending block) and does
    // not keep it.
    let changed = unsafe {
        let vtable = *(manager as *const usize);
        let set: extern "system" fn(usize, usize) -> u8 =
            std::mem::transmute(*((vtable + m.set_slot) as *const usize));
        set(manager, block as usize)
    };
    println!(
        "settings       given at once to the title's settings manager ({}): {}{}",
        thread(),
        given.join(", "),
        if changed & 1 != 0 {
            ""
        } else {
            "; it took no change"
        }
    );
    drop(copy);
}

/// The calling thread, for the log.
fn thread() -> String {
    format!("{:?}", std::thread::current().id())
}

/// Every option as a new file has it, with nothing hooked.
#[cfg(test)]
fn blank_state() -> State {
    let blank = |def| Opt { def, wanted: None, running: None, queued: None, title: None, env: None, start: None };
    State {
        path: PathBuf::new(),
        file: file::File::parse(""),
        opts: all().map(blank).collect(),
        menu: menu::Menu::default(),
        drawn: true,
        manager: None,
        live: false,
        applied: false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU8, Ordering};

    use super::{blank_state, lod_hold, lod_say, start_value};

    /// The launcher's start value holds until the option is given one, and
    /// a variable that fixes the option wins over both.
    #[test]
    fn a_start_value_gives_way_to_the_file_and_to_the_environment() {
        assert_eq!(start_value(" 0.7 "), Some(0.7));
        for bad in ["", "far", "0", "9", "NaN"] {
            assert_eq!(start_value(bad), None, "{bad}");
        }
        let mut s = blank_state();
        let o = s.opts.iter_mut().find(|o| o.def.key == "lod_scale").expect("the option");
        assert_eq!(o.written(), None);
        o.start = Some(0.7);
        assert_eq!(o.written(), Some(0.7));
        assert_eq!(o.text(None), "launcher (0.7)");
        o.running = o.def.choices.iter().position(|c| c.value == 1.5);
        assert_eq!(o.written(), Some(1.5));
        o.env = Some(("1".to_owned(), 1.0));
        assert_eq!(o.written(), Some(1.0));
    }

    /// The hold writes only when the title's value
    /// differs from what was asked for: an equal value and a run with
    /// nothing asked for are left alone, and the log stops at sixteen.
    #[test]
    fn the_lod_hold_corrects_only_a_differing_value_and_says_it_sixteen_times() {
        let mut cell = 1.0f32.to_bits();
        let at = std::ptr::addr_of_mut!(cell) as usize;
        // SAFETY: `cell`, alive for the test.
        let read = || unsafe { (at as *const u32).read_volatile() };
        assert_eq!(lod_hold(2.0f32.to_bits(), at), Some(1.0f32.to_bits()));
        assert_eq!(f32::from_bits(read()), 2.0);
        assert_eq!(lod_hold(2.0f32.to_bits(), at), None);
        assert_eq!(lod_hold(0, at), None);
        assert_eq!(f32::from_bits(read()), 2.0);
        // The subsystem init's 0.0 goes back too.
        // SAFETY: as above.
        unsafe { (at as *mut u32).write_volatile(0) };
        assert_eq!(lod_hold(2.0f32.to_bits(), at), Some(0));
        assert_eq!(f32::from_bits(read()), 2.0);
        assert_eq!(lod_hold(2.0f32.to_bits(), 0), None);
        let said = AtomicU8::new(0);
        for i in 0..16 {
            assert!(lod_say(&said), "line {i}");
        }
        assert!(!lod_say(&said), "sixteen lines a run");
        assert_eq!(said.load(Ordering::Relaxed), 16);
    }
}
