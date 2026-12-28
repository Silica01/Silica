//! How the settings menu looks: the launcher's colours and type
//! (tools/macos/game-launcher), the options on the left, the one the
//! cursor is on explained on the right with every value it takes.
//! `super::menu` says what is shown; this only draws it.

use silica_gpu::overlay::{Align, Canvas, Face, Ink, Start};

/// Options shown at once; the list scrolls past them.
pub(super) const VISIBLE: usize = 14;
/// Values shown at once.
const VALUES: usize = 7;

/// An option in the list.
pub(super) struct Line {
    pub(super) label: &'static str,
    pub(super) value: String,
    /// Set by the player, not left at the game's own value.
    pub(super) own: bool,
    /// Set by an environment variable.
    pub(super) fixed: bool,
    /// Changed, and waiting for the next start.
    pub(super) waiting: bool,
}

/// The option the cursor is on.
pub(super) struct Detail {
    pub(super) label: &'static str,
    pub(super) about: &'static str,
    pub(super) values: Vec<String>,
    /// The value that holds, and the one being chosen.
    pub(super) set: usize,
    pub(super) edit: Option<usize>,
    /// When a change takes effect, in a few words and in full.
    pub(super) now: bool,
    pub(super) effect: String,
    /// What else there is to say, and whether it is a warning.
    pub(super) note: String,
    pub(super) warning: bool,
}

pub(super) struct View {
    pub(super) tabs: Vec<&'static str>,
    pub(super) page: usize,
    /// What the page holds.
    pub(super) about: &'static str,
    /// The lines in view; the first one's index, the cursor's, and how many there are.
    pub(super) lines: Vec<Line>,
    pub(super) top: usize,
    pub(super) at: usize,
    pub(super) count: usize,
    pub(super) detail: Option<Detail>,
    /// The next key pressed becomes the action's.
    pub(super) capture: bool,
}

// The launcher's colours (GameLauncher.swift, `Theme`).
const INK: u32 = 0x1B03_2DFA;
const RAISED: u32 = 0x2E10_47FF;
const PAPER: u32 = 0xFFF4_EAFF;
const LILAC: u32 = 0xC7B0_E3FF;
const PINK: u32 = 0xFF4F_8FFF;
const SUN: u32 = 0xFFB0_40FF;
const DEEP: u32 = 0x1200_1FFF;

const WIDTH: f32 = 1120.0;
const HEIGHT: f32 = 700.0;
/// Round the panel, for its shadow.
const MARGIN: f32 = 32.0;
const LIST: (f32, f32) = (24.0, 180.0);
const LIST_WIDTH: f32 = 560.0;
const ROW: f32 = 32.0;
const SIDE: f32 = 636.0;
const SIDE_WIDTH: f32 = 448.0;

const fn ink(size: f32, face: Face, colour: u32) -> Ink {
    Ink { size, face, colour }
}

/// `text` with a capital first letter.
pub(super) fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

pub(super) fn draw(view: &View) -> Canvas {
    let mut c = Canvas::new(WIDTH + 2.0 * MARGIN, HEIGHT + 2.0 * MARGIN);
    let panel = (0.0, 0.0, WIDTH, HEIGHT);
    c.origin(MARGIN, MARGIN);
    c.shadow(panel, 14.0, 0x0000_0060, 20.0);
    c.clip(panel, 14.0);
    header(&mut c);
    // The page's edge runs uphill, as the launcher's bar does.
    c.polygon(&[(0.0, 118.0), (WIDTH, 100.0), (WIDTH, HEIGHT), (0.0, HEIGHT)], INK, INK);
    tabs(&mut c, view);
    list(&mut c, view);
    if let Some(d) = &view.detail {
        detail(&mut c, d);
    }
    footer(&mut c, view.detail.as_ref().is_some_and(|d| d.edit.is_some()), view.capture);
    c.unclip();
    c
}

/// The night, the dunes and the crystals of the launcher's picture.
fn header(c: &mut Canvas) {
    c.gradient((0.0, 0.0, WIDTH, 122.0), 0.0, 0x0E14_40FF, 0x8A5F_B8FF);
    for (x, y, size) in [
        (300.0, 22.0, 2.0), (372.0, 58.0, 1.5), (455.0, 30.0, 1.5), (520.0, 70.0, 2.0), (598.0, 18.0, 1.5), (660.0, 48.0, 2.0),
        (742.0, 26.0, 1.5), (1010.0, 24.0, 2.0), (1062.0, 60.0, 1.5), (1092.0, 20.0, 1.5), (240.0, 80.0, 1.5), (706.0, 76.0, 1.5),
    ] {
        c.rect((x, y, size, size), size / 2.0, 0xFFFF_FFB0);
    }
    c.polygon(&[(0.0, 100.0), (180.0, 84.0), (420.0, 96.0), (700.0, 80.0), (900.0, 92.0), (WIDTH, 78.0), (WIDTH, 122.0), (0.0, 122.0)], 0x5B44_90FF, 0x4A2F_7CFF);
    // Each crystal: its foot's middle, its width, its height, how far its tip leans, and its lit and shaded sides.
    for (x, w, h, lean, light, shade) in [
        (836.0, 26.0, 56.0, -10.0, (0xB98A_E0FF, 0x7A45_B0FF), (0x6B3F_A8FF, 0x4A22_7CFF)),
        (936.0, 26.0, 50.0, 12.0, (0xE59A_D0FF, 0x9A50_B8FF), (0x7544_B0FF, 0x5128_88FF)),
        (886.0, 44.0, 92.0, 0.0, (0xFFF0_D0FF, 0xFFB8_4CFF), (0xF08A_B8FF, 0xC9408FFF)),
        (806.0, 18.0, 32.0, -12.0, (0xFFC0_70FF, 0xFF70_90FF), (0xE860_A0FF, 0xA83C_98FF)),
        (962.0, 18.0, 30.0, 12.0, (0xFFC0_70FF, 0xFF70_90FF), (0xE860_A0FF, 0xA83C_98FF)),
    ] {
        let foot = 116.0;
        let (l, r, tip) = (x - w / 2.0, x + w / 2.0, foot - h);
        let shoulder = tip + h * 0.26;
        let middle = (x + lean + w * 0.05, shoulder + 4.0);
        c.polygon(&[(l, foot), (l + lean, shoulder), (x + lean, tip), middle, (x + w * 0.05, foot)], shade.0, shade.1);
        c.polygon(&[(x + w * 0.05, foot), middle, (x + lean, tip), (r + lean, shoulder), (r, foot)], light.0, light.1);
    }
    c.text((36.0, 72.0), 500.0, ink(46.0, Face::Poster, PAPER), Align::Left, "Settings");
}

fn tabs(c: &mut Canvas, view: &View) {
    for (i, name) in view.tabs.iter().enumerate() {
        let x = 24.0 + i as f32 * 118.0;
        let on = i == view.page;
        if on {
            c.rect((x, 128.0, 112.0, 32.0), 5.0, PAPER);
        }
        c.text((x, 149.5), 112.0, ink(15.0, Face::Semibold, if on { DEEP } else { LILAC }), Align::Centre, name);
    }
    c.text((SIDE - 110.0, 149.5), SIDE_WIDTH + 110.0, ink(13.0, Face::Regular, LILAC), Align::Right, view.about);
}

fn list(c: &mut Canvas, view: &View) {
    let (x, y0) = LIST;
    for (i, line) in view.lines.iter().enumerate() {
        let y = y0 + i as f32 * ROW;
        let on = view.top + i == view.at;
        if on {
            c.rect((x, y, LIST_WIDTH, ROW), 5.0, RAISED);
            c.rect((x, y + 6.0, 4.0, ROW - 12.0), 2.0, PINK);
        }
        let face = if on { Face::Semibold } else { Face::Regular };
        c.text((x + 16.0, y + 21.5), 280.0, ink(15.0, face, PAPER), Align::Left, line.label);
        if line.waiting {
            c.rect((x + LIST_WIDTH - 11.0, y + ROW / 2.0 - 3.0, 6.0, 6.0), 3.0, SUN);
        }
        let colour = if line.own || line.fixed { SUN } else { LILAC };
        let face = if line.own || line.fixed { Face::Semibold } else { Face::Regular };
        c.text((x + 300.0, y + 21.5), LIST_WIDTH - 318.0, ink(15.0, face, colour), Align::Right, &line.value);
    }
    if view.count > VISIBLE {
        let track = VISIBLE as f32 * ROW;
        let thumb = track * VISIBLE as f32 / view.count as f32;
        let at = (track - thumb) * view.top as f32 / (view.count - VISIBLE) as f32;
        c.rect((x + LIST_WIDTH + 10.0, y0, 4.0, track), 2.0, RAISED);
        c.rect((x + LIST_WIDTH + 10.0, y0 + at, 4.0, thumb), 2.0, LILAC);
    }
}

fn detail(c: &mut Canvas, d: &Detail) {
    let x = SIDE;
    c.text((x, 210.0), SIDE_WIDTH, ink(30.0, Face::Poster, PAPER), Align::Left, d.label);
    c.wrapped((x, 236.0), SIDE_WIDTH, ink(14.0, Face::Regular, LILAC), 20.0, 5, d.about);
    let at = d.edit.unwrap_or(d.set);
    let top = at.saturating_sub(VALUES / 2).min(d.values.len().saturating_sub(VALUES));
    let y0 = 344.0;
    for (i, value) in d.values.iter().enumerate().skip(top).take(VALUES) {
        let y = y0 + (i - top) as f32 * 29.0;
        let picked = d.edit == Some(i);
        if picked {
            c.rect((x, y, SIDE_WIDTH, 28.0), 5.0, SUN);
        } else if d.edit.is_none() && i == d.set {
            c.rect((x, y, SIDE_WIDTH, 28.0), 5.0, RAISED);
        }
        let colour = if picked { DEEP } else if i == d.set { PAPER } else { LILAC };
        let face = if picked || i == d.set { Face::Semibold } else { Face::Regular };
        c.text((x + 34.0, y + 19.0), SIDE_WIDTH - 48.0, ink(15.0, face, colour), Align::Left, value);
        if i == d.set {
            c.rect((x + 13.0, y + 10.0, 8.0, 8.0), 4.0, if picked { DEEP } else { PINK });
        }
    }
    // More values above or below.
    let more = ink(13.0, Face::Semibold, LILAC);
    if top > 0 {
        c.text((x + SIDE_WIDTH - 34.0, y0 + 19.0), 24.0, more, Align::Right, "\u{2191}");
    }
    if top + VALUES < d.values.len() {
        c.text((x + SIDE_WIDTH - 34.0, y0 + (VALUES - 1) as f32 * 29.0 + 19.0), 24.0, more, Align::Right, "\u{2193}");
    }
    let (back, front) = if d.now { (RAISED, PAPER) } else { (SUN, DEEP) };
    c.chip(Start::At(x), 560.0, 22.0, ink(12.0, Face::Semibold, front), back, if d.now { "At once" } else { "Next start" });
    c.text((x + 90.0, 575.0), SIDE_WIDTH - 90.0, ink(13.0, Face::Regular, LILAC), Align::Left, &d.effect);
    c.wrapped((x, 604.0), SIDE_WIDTH, ink(13.0, Face::Regular, if d.warning { SUN } else { LILAC }), 17.0, 2, &d.note);
}

fn footer(c: &mut Canvas, editing: bool, capture: bool) {
    c.rect((0.0, 644.0, WIDTH, HEIGHT - 644.0), 0.0, DEEP);
    let hints: &[(&[&str], &str)] = if capture {
        &[(&["Any key"], "Set"), (&["Del"], "No key"), (&["Esc", "B"], "Cancel")]
    } else if editing {
        &[(&["\u{2191}", "\u{2193}"], "Choose"), (&["\u{21A9}", "A"], "Set"), (&["Esc", "B"], "Cancel")]
    } else {
        &[
            (&["\u{2191}", "\u{2193}"], "Move"),
            (&["\u{2190}", "\u{2192}"], "Page"),
            (&["\u{21A9}", "A"], "Change"),
            (&["Esc", "B"], "Close"),
            (&["F10"], "Hide"),
        ]
    };
    let mut start = Start::At(24.0);
    for (keys, what) in hints {
        for key in *keys {
            c.chip(start, 661.0, 24.0, ink(13.0, Face::Semibold, PAPER), RAISED, key);
            start = Start::After(5.0);
        }
        c.label(Start::After(9.0), 677.5, ink(14.0, Face::Regular, LILAC), what);
        start = Start::After(24.0);
    }
}
