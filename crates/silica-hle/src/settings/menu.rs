//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). While it is open, and
//! until everything is let go after it closes, the title is given no pad
//! or keyboard input. `super::look` draws it, over `silica_gpu::overlay`.
//!
//! mac: a pad's View and Menu buttons together toggle it too
//! (`crate::modules::gameinput`).

use std::time::{Duration, Instant};

use silica_game::settings::{Page, Target, When};
use silica_gpu::overlay;

use super::look::{self, Detail, Line, VISIBLE, View};
use super::{Opt, Pick, QUEUED, State, save, state};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    page: usize,
    /// Per page: the option the cursor is on and the first one shown.
    cursor: [usize; PAGES.len()],
    top: [usize; PAGES.len()],
    /// While a value is being chosen: its index in the option's picks
    /// (0 the default).
    edit: Option<usize>,
    /// The next key pressed becomes the option's (a row of the Keys page): armed once every key was let go.
    capture: Option<bool>,
    /// What was held at the last poll.
    held: u32,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// Closed, and the title gets nothing until all is let go.
    swallow: bool,
    /// A line for the next panel (a refused change).
    note: Option<String>,
}

// Every per-page array is sized by this list (the cursor and the first row shown): with the Controls page added the
// two were left at 2, and paging to the third page panicked on the input thread, which stopped all input (9 Dec 2026).
const PAGES: [Page; 5] = [Page::Picture, Page::Controls, Page::Keys, Page::DualSense, Page::Untested];

/// A page's name on its tab.
fn page_name(page: Page) -> &'static str {
    match page {
        Page::Picture => "Picture",
        Page::Controls => "Controls",
        Page::Keys => "Keys",
        Page::DualSense => "DualSense",
        Page::Untested => "Untested",
    }
}

/// The options of page `page`, by index into the state's.
fn on_page(s: &State, page: usize) -> Vec<usize> {
    (0..s.opts.len())
        .filter(|&i| s.opts[i].def.page == PAGES[page])
        .collect()
}

/// Where `pick` stands in an option's picks: the default first.
fn index(pick: Pick) -> usize {
    pick.map_or(0, |i| i + 1)
}

fn pick(index: usize) -> Pick {
    index.checked_sub(1)
}

impl Menu {
    pub(super) fn shown(&self) -> bool {
        self.open
    }
}

/// The menu's share of a poll of the input: `held`, the actions held now, the
/// `keys` held (virtual keys, the mouse's buttons too) and whether anything at
/// all is pressed. True if the title is to get no input from this poll.
pub fn input(held: u32, keys: &[u8], anything: bool) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    // mac: no backend draws the panel in this run (`super::load`).
    if !s.drawn {
        return false;
    }
    let pressed = held & !s.menu.held;
    s.menu.held = held;
    if s.menu.open && s.menu.capture.is_some() {
        capture(s, pressed, keys, anything);
        return true;
    }
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            close(s);
        } else {
            s.menu.open = true;
            s.menu.swallow = false;
            show(s);
        }
        return true;
    }
    if !s.menu.open {
        if s.menu.swallow && anything {
            return true;
        }
        s.menu.swallow = false;
        return false;
    }
    let now = Instant::now();
    let mut act = pressed;
    match s.menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            s.menu.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    if act != 0 {
        act_on(s, act);
        if s.menu.open {
            show(s);
        }
    }
    true
}

/// A poll while a row of the Keys page waits for its key.
fn capture(s: &mut State, pressed: u32, keys: &[u8], anything: bool) {
    const DELETE: u8 = 0x2E;
    const ESC: u8 = 0x1B;
    if s.menu.capture == Some(false) {
        // The key that chose the row is still down.
        s.menu.capture = Some(!anything);
        return;
    }
    let page = s.menu.page;
    let Some(&o) = on_page(s, page).get(s.menu.cursor[page]) else { return };
    let choices = s.opts[o].def.choices;
    let key = |vk: u8| choices.iter().position(|c| c.value as u8 == vk);
    if keys.contains(&ESC) || pressed & (TOGGLE | BACK) != 0 && keys.is_empty() {
        s.menu.capture = None;
    } else if keys.contains(&DELETE) {
        s.menu.capture = None;
        change(s, o, key(0));
    } else if let Some(pick) = keys.iter().find_map(|&vk| key(vk)) {
        s.menu.capture = None;
        change(s, o, Some(pick));
    } else {
        return;
    }
    show(s);
}

fn close(s: &mut State) {
    s.menu.open = false;
    s.menu.capture = None;
    s.menu.edit = None;
    s.menu.repeat = None;
    s.menu.note = None;
    s.menu.swallow = true;
    overlay::hide();
}

fn act_on(s: &mut State, act: u32) {
    let page = s.menu.page;
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let Some(&o) = list.get(at) else { return };
    s.menu.note = None;
    if let Some(e) = s.menu.edit {
        let n = s.opts[o].def.choices.len() + 1;
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            change(s, o, pick(e));
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.cursor[page] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[page] = (at + 1) % list.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (page + PAGES.len() - 1) % PAGES.len();
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (page + 1) % PAGES.len();
    } else if act & CONFIRM != 0 {
        match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
            Some(var) => {
                s.menu.note = Some(format!(
                    "Fixed by {var} in the environment: not changed here."
                ))
            }
            None if matches!(s.opts[o].def.target, Target::Key(_)) => s.menu.capture = Some(false),
            None => s.menu.edit = Some(index(s.opts[o].wanted)),
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    // The cursor's row stays in view.
    let page = s.menu.page;
    let at = s.menu.cursor[page];
    let top = &mut s.menu.top[page];
    if at < *top {
        *top = at;
    } else if at >= *top + VISIBLE {
        *top = at + 1 - VISIBLE;
    }
}

/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
pub(super) fn change(s: &mut State, o: usize, to: Pick) {
    if s.opts[o].def.target == Target::ResetControls {
        if to.is_some() {
            for i in 0..s.opts.len() {
                if matches!(s.opts[i].def.target, Target::Key(_)) || matches!(s.opts[i].def.target, Target::Control(c) if !c.trackpad()) {
                    change(s, i, None);
                }
            }
            s.menu.note = Some("Every key and every keyboard and mouse control is at its default.".to_owned());
        }
        return;
    }
    let opt = &mut s.opts[o];
    if opt.wanted == to {
        return;
    }
    let (was, def) = (opt.text(opt.wanted), opt.def);
    // mac (`SILICA_METAL_GOVERNOR=1`): a change the title takes by its frame reset has its old and new render
    // targets together for a while; with too little GPU memory left for that it is refused, file and all.
    if opt.when(s.live) == When::Reset
        && let Some(why) = silica_gpu::live::reset_refused()
    {
        let asked = to.map_or("default", |i| def.choices[i].text);
        println!("settings       menu: {} {was} -> {asked} refused: {why}", def.key);
        s.menu.note = Some(why);
        return;
    }
    opt.wanted = to;
    let text = to.map_or("default", |i| def.choices[i].text);
    s.file.set(def.key, text, def.page);
    let saved = match save(&s.path, &s.file.text()) {
        Ok(()) => format!("written to {}", s.path.display()),
        Err(e) => format!("not written to {} ({e})", s.path.display()),
    };
    let opt = &mut s.opts[o];
    let when = match opt.when(s.live) {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            super::ours(def.target, to.map(|i| def.choices[i].value));
            if w == When::Now { "at once, by the layer" } else { "at the title's frame reset, which the layer asks for" }
                .to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now { "at once" } else { "at once, by the title's frame reset" }.to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}; {saved}",
        def.key,
        was,
        opt.text(to)
    );
}

/// `pick` of `opt` as the menu says it: left at default, whose value it is.
fn shown(opt: &Opt, pick: Pick) -> String {
    match pick {
        Some(i) => look::capital(opt.def.choices[i].text),
        None => match (opt.def.target.layer_default(), opt.title) {
            (Some("launcher's"), _) => "Launcher's choice".to_owned(),
            (None, _) if let Some(v) = opt.start => format!("Launcher's choice ({})", opt.number(v)),
            (Some("The title's"), _) | (None, None) => "Game's own".to_owned(),
            (Some(ours), _) => format!("Default ({ours})"),
            (None, Some(v)) => format!("Game's own ({})", opt.number(v)),
        },
    }
}

/// The option the cursor is on, explained.
fn detail(s: &State, opt: &Opt) -> Detail {
    let when = opt.when(s.live);
    let now = matches!(when, When::Now | When::Reset);
    let fixed = opt.env.as_ref().zip(opt.def.env);
    let warning = s.menu.note.is_some() || fixed.is_some() || (s.manager.is_none() && opt.def.target.in_block());
    let note = if s.manager.is_none() && opt.def.target.in_block() {
        "No hooks for this build: the game's settings are not changed.".to_owned()
    } else if let Some(note) = &s.menu.note {
        note.clone()
    } else if let Some(((text, _), var)) = fixed {
        format!("Fixed by {var}={text} in the environment; the value here is not used.")
    } else if opt.wanted != opt.running && !now {
        format!("This run: {}.", shown(opt, opt.running))
    } else {
        super::ours_status(opt.def.target)
    };
    Detail {
        label: opt.def.label,
        about: opt.def.about,
        // A key is pressed, not picked from the list of all of them.
        values: match opt.def.target {
            Target::Key(_) if s.menu.capture.is_some() => vec!["Press the new key...".to_owned()],
            Target::Key(_) => [None, opt.wanted].into_iter().take(1 + usize::from(opt.wanted.is_some())).map(|p| shown(opt, p)).collect(),
            _ => (0..=opt.def.choices.len()).map(|i| shown(opt, pick(i))).collect(),
        },
        set: match opt.def.target {
            Target::Key(_) => usize::from(opt.wanted.is_some() && s.menu.capture.is_none()),
            _ => index(opt.wanted),
        },
        edit: s.menu.edit,
        now,
        effect: match when {
            When::Now => String::new(),
            When::Reset => "The game makes its picture anew, which takes a moment.".to_owned(),
            When::Start(why) => look::capital(why),
        },
        note,
        warning,
    }
}

/// The menu as it stands.
fn view(s: &State) -> View {
    let page = s.menu.page;
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let top = s.menu.top[page];
    let lines = list.iter().skip(top).take(VISIBLE).map(|&o| {
        let opt = &s.opts[o];
        Line {
            label: opt.def.label,
            value: opt.env.as_ref().map_or_else(|| shown(opt, opt.wanted), |(text, _)| format!("{text} (fixed)")),
            own: opt.wanted.is_some(),
            fixed: opt.env.is_some(),
            waiting: opt.env.is_none() && opt.wanted != opt.running && matches!(opt.when(s.live), When::Start(_)),
        }
    });
    View {
        tabs: PAGES.iter().map(|p| page_name(*p)).collect(),
        page,
        about: match PAGES[page] {
            Page::Picture => "What the picture looks like and costs",
            Page::Controls => "Keyboard, mouse and trackpad",
            Page::Keys => "What each key and mouse button does",
            Page::DualSense => "Sony's pad, over Bluetooth or a cable",
            Page::Untested => "The game reads these; what they do here is not known",
        },
        lines: lines.collect(),
        top,
        at,
        count: list.len(),
        detail: list.get(at).map(|&o| detail(s, &s.opts[o])),
        capture: s.menu.capture.is_some(),
    }
}

/// Shows the menu as it stands from the next present on.
fn show(s: &State) {
    overlay::show(look::draw(&view(s)));
}

#[cfg(test)]
mod page_tests {
    use super::*;

    #[test]
    fn every_page_has_its_slots() {
        let menu = Menu::default();
        assert_eq!(menu.cursor.len(), PAGES.len());
        assert_eq!(menu.top.len(), PAGES.len());
    }

    #[test]
    fn a_key_is_taken_once_the_choosing_key_is_let_go() {
        let mut s = super::super::blank_state();
        s.path = std::env::temp_dir().join(format!("silica-menu-test-{}.ini", std::process::id()));
        s.menu.page = PAGES.iter().position(|p| *p == Page::Keys).unwrap();
        act_on(&mut s, CONFIRM);
        assert_eq!(s.menu.capture, Some(false));
        let o = on_page(&s, s.menu.page)[0];
        capture(&mut s, 0, &[0x0D], true);
        assert_eq!((s.menu.capture, s.opts[o].wanted), (Some(false), None));
        capture(&mut s, 0, &[], false);
        capture(&mut s, 0, &[b'T'], true);
        assert_eq!(s.menu.capture, None);
        assert_eq!(s.opts[o].text(s.opts[o].wanted), "T");
        act_on(&mut s, CONFIRM);
        capture(&mut s, 0, &[], false);
        capture(&mut s, 0, &[0x2E], true);
        assert_eq!(s.opts[o].text(s.opts[o].wanted), "None");
        let reset = s.opts.iter().position(|o| o.def.target == Target::ResetControls).unwrap();
        change(&mut s, reset, Some(0));
        assert_eq!((s.opts[o].wanted, s.opts[reset].wanted), (None, None));
        let _ = std::fs::remove_file(&s.path);
    }

    /// Every page with every option as a new file has them, and the last option's values while one is chosen. With
    /// `SILICA_MENU_DUMP=<folder>` the commands are written there, for tools/metal/bridge/test-panel-draw.m.
    #[test]
    fn every_page_draws() {
        let mut s = super::super::blank_state();
        for page in 0..PAGES.len() {
            let list = on_page(&s, page);
            assert!(!list.is_empty(), "{}", page_name(PAGES[page]));
            for edit in [None, Some(1)] {
                s.menu.page = page;
                s.menu.edit = edit;
                s.menu.cursor[page] = if edit.is_some() { list.len() - 1 } else { 0 };
                s.menu.top[page] = s.menu.cursor[page].saturating_sub(VISIBLE - 1);
                let v = view(&s);
                assert!(v.lines.len() <= VISIBLE && v.at >= v.top && v.at < v.top + v.lines.len());
                let canvas = look::draw(&v);
                assert!(canvas.commands().contains(v.detail.as_ref().unwrap().label));
                if let Ok(folder) = std::env::var("SILICA_MENU_DUMP") {
                    let name = format!("{folder}/{}-{}.txt", page_name(PAGES[page]), if edit.is_some() { "edit" } else { "list" });
                    std::fs::write(name, canvas.commands()).unwrap();
                }
            }
        }
    }
}
