//! mac (`SILICA_METAL_TEX_COMPRESS=1`, off unless set): colour targets and
//! unordered-access textures without `MTLTextureUsagePixelFormatView`.
//!
//! An Apple GPU compresses a texture losslessly only without that usage, and
//! from the M5 on also textures that shaders write. Every texture had it, in
//! case the title views it in another format. Metal needs it for such views
//! alone: sRGB twins, other levels, slices, types and swizzles go without
//! (checked on an M5 with the validation layer).
//!
//! Which textures the title views in another format is learned: every shape
//! (format, size, levels, samples) keeps the usage until runs with the switch
//! have seen it for [`ENOUGH`] seconds without such a view, noted in
//! [`FILE`] beside the pipeline cache. What the file says at the start holds
//! for the run, so a run that only learns draws exactly as without the
//! switch. A view in another format of a texture made without the usage is
//! refused, has the texture made again with it ([`super::texture`]) and has
//! its shape keep the usage from then on.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use super::format::{self, mtl};

const FILE: &str = "texture-casts.txt";
/// Seconds a shape is watched before it goes without the usage.
const ENOUGH: u64 = 300;
const SAVE_EVERY: Duration = Duration::from_secs(20);

/// Pixel format, width, height, depth or slices, levels, samples.
pub(super) type Shape = [u64; 6];

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Seen {
    seconds: u64,
    /// The title viewed one in another format.
    cast: bool,
    /// Made in this run (its seconds count on).
    now: bool,
}

#[derive(Default)]
struct Shapes {
    all: HashMap<Shape, Seen>,
    /// Those that go without the usage in this run, as the file had them.
    plain: std::collections::HashSet<Shape>,
}

impl Shapes {
    fn read(text: &str) -> Shapes {
        let mut s = Shapes::default();
        for line in text.lines() {
            let n: Vec<u64> = line.split_whitespace().map_while(|w| w.parse().ok()).collect();
            let &[f, w, h, d, m, samples, seconds, cast] = n.as_slice() else { continue };
            let shape = [f, w, h, d, m, samples];
            let seen = Seen { seconds, cast: cast != 0, now: false };
            if seconds >= ENOUGH && !seen.cast {
                s.plain.insert(shape);
            }
            s.all.insert(shape, seen);
        }
        s
    }

    fn text(&self) -> String {
        let mut lines: Vec<String> = self
            .all
            .iter()
            .map(|([f, w, h, d, m, s], seen)| format!("{f} {w} {h} {d} {m} {s} {} {}", seen.seconds, u8::from(seen.cast)))
            .collect();
        lines.sort_unstable();
        lines.join("\n")
    }

    /// One is made: whether it takes the usage.
    fn made(&mut self, shape: Shape) -> bool {
        let seen = self.all.entry(shape).or_default();
        seen.now = true;
        seen.cast || !self.plain.contains(&shape)
    }

    /// Whether this was news.
    fn cast(&mut self, shape: Shape) -> bool {
        let seen = self.all.entry(shape).or_default();
        !std::mem::replace(&mut seen.cast, true)
    }

    fn pass(&mut self, seconds: u64) {
        for seen in self.all.values_mut().filter(|s| s.now) {
            seen.seconds += seconds;
        }
    }
}

static SHAPES: Mutex<Option<Shapes>> = Mutex::new(None);
/// Textures made without the usage, and views refused on one, since the start.
static MADE_PLAIN: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("SILICA_METAL_TEX_COMPRESS"))
}

/// Has `shape` go without the usage, as a file of an earlier run would.
#[cfg(test)]
pub(super) fn set_plain(shape: Shape) {
    let mut g = SHAPES.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(Shapes::default).plain.insert(shape);
}

fn dir() -> Option<&'static Path> {
    crate::pipeline::cache_dir()
}

/// The shapes, read from the file at first use; none before the cache folder is known.
fn shapes() -> Option<MutexGuard<'static, Option<Shapes>>> {
    let mut g = SHAPES.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        let text = crate::read_file(&dir()?.join(FILE)).ok().and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
        let s = Shapes::read(&text);
        tracing::info!(
            shapes = s.all.len(),
            plain = s.plain.len(),
            "SILICA_METAL_TEX_COMPRESS=1: colour targets of the plain shapes are made without pixel-format views; the others are watched"
        );
        *g = Some(s);
    }
    Some(g)
}

/// Whether a target of `format` can go without the usage at all: depth gains
/// nothing by it, and the bridge itself views R32_UINT ones as RGB9E5.
fn can(format: u64) -> bool {
    !format::has_depth(format)
        && !format::has_stencil(format)
        && !format::compressed(format)
        && !matches!(format, mtl::INVALID | mtl::R32_UINT | mtl::RGB9E5_FLOAT | mtl::ABGR4_UNORM)
}

/// A colour target or unordered-access texture is about to be made (or
/// sized): whether it goes without the usage.
pub(super) fn plain(shape: Shape) -> bool {
    can(shape[0]) && shapes().is_some_and(|mut g| g.as_mut().is_some_and(|s| !s.made(shape)))
}

/// Metal is given one without the usage.
pub(super) fn note_made() {
    MADE_PLAIN.fetch_add(1, Relaxed);
}

/// A texture of `shape` is viewed in another format.
pub(super) fn note_cast(shape: Shape, view: u64, refused: bool) {
    if refused {
        REFUSED.fetch_add(1, Relaxed);
    }
    if !can(shape[0]) {
        return;
    }
    let news = shapes().is_some_and(|mut g| g.as_mut().is_some_and(|s| s.cast(shape)));
    if news && refused {
        tracing::warn!(
            ?shape,
            view,
            "metal: a texture made without pixel-format views is viewed in another format; made again, its shape keeps the usage (SILICA_METAL_TEX_COMPRESS)"
        );
    }
}

/// Once a report: adds the time passed, writes the file, and the line for the log.
pub(super) fn line() -> Option<String> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if !on() {
        return None;
    }
    let passed = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let since = last.get_or_insert_with(Instant::now).elapsed();
        if since < SAVE_EVERY {
            return None;
        }
        *last = Some(Instant::now());
        // A pause of the title (a hidden window) is not watching.
        since.min(SAVE_EVERY * 2).as_secs()
    };
    let (text, watched, cast, plain) = {
        let mut g = shapes()?;
        let s = g.as_mut()?;
        s.pass(passed);
        let now = || s.all.values().filter(|x| x.now);
        let ready = s.all.iter().filter(|(k, x)| x.now && !x.cast && s.plain.contains(*k)).count();
        (s.text(), now().count(), now().filter(|x| x.cast).count(), ready)
    };
    let dir = dir()?;
    if let Err(e) = crate::make_dir(dir).and_then(|()| crate::pipeline::write_file(&dir.join(FILE), text.as_bytes())) {
        tracing::warn!(error = %e, "texture casts not saved");
    }
    Some(format!(
        "metal texture compression (SILICA_METAL_TEX_COMPRESS): {watched} target shapes in this run, {plain} without \
         pixel-format views, {cast} viewed in another format, {} still watched; {} textures made without, {} views \
         refused since the start",
        watched - plain - cast,
        MADE_PLAIN.load(Relaxed),
        REFUSED.load(Relaxed),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Shape = [115, 1920, 1080, 1, 1, 1];
    const B: Shape = [70, 1280, 720, 1, 1, 1];

    #[test]
    fn a_shape_goes_plain_only_after_enough_time_in_an_earlier_run() {
        let mut s = Shapes::default();
        assert!(s.made(A));
        s.pass(ENOUGH);
        // Not within the run that learned it.
        assert!(s.made(A));
        let mut next = Shapes::read(&s.text());
        assert!(!next.made(A));
        assert!(next.made(B));
        s.all.get_mut(&A).unwrap().seconds = ENOUGH - 1;
        assert!(Shapes::read(&s.text()).made(A));
    }

    #[test]
    fn a_shape_viewed_in_another_format_keeps_the_usage() {
        let mut s = Shapes::default();
        s.made(A);
        s.pass(ENOUGH);
        let mut next = Shapes::read(&s.text());
        assert!(!next.made(A));
        assert!(next.cast(A));
        assert!(!next.cast(A));
        assert!(next.made(A));
        next.pass(ENOUGH);
        assert!(Shapes::read(&next.text()).made(A));
    }

    #[test]
    fn broken_lines_are_left_out() {
        let s = Shapes::read("115 1920 1080 1 1 1 300 0\n70 1280 x\n\n1 2 3\n");
        assert_eq!(s.all.len(), 1);
        assert!(s.plain.contains(&A));
    }

    #[test]
    fn depth_and_reinterpreted_formats_are_left_alone() {
        assert!(can(mtl::RGBA16_FLOAT) && can(mtl::RGBA8_UNORM));
        assert!(!can(mtl::DEPTH32_FLOAT) && !can(mtl::R32_UINT) && !can(mtl::RGB9E5_FLOAT));
    }
}
