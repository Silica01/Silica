//! A timed sweep of the title's settings for measuring their cost
//! (`SILICA_SETTINGS_SWEEP=<plan file>`): each step of the plan gives the
//! title some values for a number of seconds, the way the menu does, but
//! nothing is written to the settings file. The sweep waits for a go file
//! (`<plan>.go`) so the player can reach a fixed spot first, and says each
//! step in the log beside the backend's frame summaries.
//!
//! Plan lines, `#` starts a comment:
//!
//! ```text
//! <seconds> <label> [key=value ...]
//! ```
//!
//! Every key any step names goes back to the file's value in a step that
//! does not name it, and at the end.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use silica_game::settings::When;

use super::{Pick, QUEUED, parse, state};

struct Step {
    seconds: u64,
    label: String,
    /// Option index and value.
    values: Vec<(usize, Pick)>,
}

/// The plan file's path: a macOS path is read through Wine's `Z:` drive.
fn path_of(text: &str) -> PathBuf {
    if text.starts_with('/') {
        PathBuf::from(format!("Z:{}", text.replace('/', "\\")))
    } else {
        PathBuf::from(text)
    }
}

fn read_plan(text: &str) -> Result<Vec<Step>, String> {
    let guard = state();
    let s = guard.as_ref().ok_or("no settings loaded")?;
    let mut steps = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut words = line.split_whitespace();
        let seconds = words
            .next()
            .and_then(|w| w.parse::<u64>().ok())
            .ok_or(format!("line {}: no seconds", n + 1))?;
        let label = words.next().ok_or(format!("line {}: no label", n + 1))?.to_owned();
        let mut values = Vec::new();
        for kv in words {
            let (k, v) = kv.split_once('=').ok_or(format!("line {}: `{kv}` is not key=value", n + 1))?;
            let o = s
                .opts
                .iter()
                .position(|o| o.def.key == k)
                .ok_or(format!("line {}: unknown key `{k}`", n + 1))?;
            let opt = &s.opts[o];
            if !opt.def.target.in_block() || !matches!(opt.def.when, When::Now | When::Reset) {
                return Err(format!("line {}: `{k}` cannot change while the title runs", n + 1));
            }
            let pick = parse(opt.def, v).ok_or(format!("line {}: `{v}` is not a value of `{k}`", n + 1))?;
            values.push((o, pick));
        }
        steps.push(Step { seconds, label, values });
    }
    Ok(steps)
}

/// Queues `values` for the title, and every other swept option back to the
/// file's value. Returns what changed, for the log.
fn give(swept: &[usize], values: &[(usize, Pick)]) -> String {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return String::new() };
    let mut said = Vec::new();
    for &o in swept {
        let opt = &mut s.opts[o];
        let to = values.iter().find(|(i, _)| *i == o).map_or(opt.wanted, |(_, p)| *p);
        if opt.running != to && opt.queued != Some(to) {
            opt.queued = Some(to);
            said.push(format!("{}={}", opt.def.key, opt.text(to)));
        }
    }
    if !said.is_empty() {
        QUEUED.store(true, Ordering::Release);
    }
    said.join(", ")
}

/// Starts the sweep's thread if `SILICA_SETTINGS_SWEEP` names a plan.
/// Call after the settings are loaded.
pub fn start() {
    let Ok(text) = std::env::var("SILICA_SETTINGS_SWEEP") else { return };
    let path = path_of(text.trim());
    let plan = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| read_plan(&t)) {
        Ok(plan) if !plan.is_empty() => plan,
        Ok(_) => return tracing::info!("sweep: {}: no steps, no sweep", path.display()),
        Err(e) => return tracing::info!("sweep: {}: {e}; no sweep", path.display()),
    };
    let mut swept: Vec<usize> = plan.iter().flat_map(|s| s.values.iter().map(|v| v.0)).collect();
    swept.sort_unstable();
    swept.dedup();
    let go = path.with_extension("go");
    let total: u64 = plan.iter().map(|s| s.seconds).sum();
    tracing::info!(
        "sweep: {} steps, {total} s, {} options; waiting for {}",
        plan.len(),
        swept.len(),
        go.display()
    );
    std::thread::spawn(move || {
        while !go.exists() {
            std::thread::sleep(Duration::from_secs(1));
        }
        tracing::info!("sweep: begins");
        for (i, step) in plan.iter().enumerate() {
            let changed = give(&swept, &step.values);
            tracing::info!("sweep: step {}/{} {} for {} s: {}", i + 1, plan.len(), step.label, step.seconds, changed);
            std::thread::sleep(Duration::from_secs(step.seconds));
        }
        let changed = give(&swept, &[]);
        tracing::info!("sweep: ends; back to the file's values: {changed}");
    });
}
