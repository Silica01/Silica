//! kernel32's threads and the thread pool: start (suspended or not), exit
//! codes, suspend and resume (Mach), priorities (Mach's precedence), affinities
//! (accepted: macOS places threads itself), handles, and the pool's work items,
//! timers and waits, each run on a thread of its own.

use super::handles::{self, Kind};
use crate::{image, teb};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};

unsafe extern "C" {
    fn thread_suspend(port: u32) -> i32;
    fn thread_resume(port: u32) -> i32;
    fn thread_policy_set(port: u32, flavor: i32, policy: *const i32, count: u32) -> i32;
}

type ThreadStart = unsafe extern "win64" fn(usize) -> u32;

/// Threads started suspended: their start gate (an event) by thread handle.
static GATES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
/// Thread handles by id, for OpenThread.
static BY_ID: Mutex<Option<HashMap<u32, usize>>> = Mutex::new(None);
/// Suspend counts of running threads (Mach keeps its own; this answers the previous count).
static SUSPENDS: Mutex<Option<HashMap<usize, u32>>> = Mutex::new(None);
/// What was asked for with SetThreadPriority, by thread handle.
static PRIORITIES: Mutex<Option<HashMap<usize, i32>>> = Mutex::new(None);
/// The processors asked for, by thread handle.
static MASKS: Mutex<Option<HashMap<usize, u64>>> = Mutex::new(None);
/// Whether the threads of [`background`] are kept on the efficiency cores now.
static SPARE: AtomicBool = AtomicBool::new(false);

fn spawn(stack: usize, start: ThreadStart, param: usize, suspended: bool, id: *mut u32) -> usize {
    let h = handles::new(Kind::Thread { done: false, code: 259, port: 0 });
    handles::add_ref(h); // the thread's own reference
    let gate = suspended.then(|| handles::new(Kind::Event { manual: true, set: false }));
    if let Some(g) = gate {
        GATES.lock().unwrap_or_else(|e| e.into_inner()).push((h, g));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().stack_size(stack.max(1 << 20)).spawn(move || {
        let port = silica_os::thread::current_id() as u32;
        handles::with(h, |k| {
            if let Kind::Thread { port: p, .. } = k {
                *p = port
            }
        });
        BY_ID.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(port, h);
        handles::set_current_thread(h);
        teb::current();
        let _ = tx.send(port);
        if let Some(g) = gate {
            handles::wait(&[g], false, handles::INFINITE);
            handles::close(g);
        }
        image::thread_notify(true);
        // SAFETY: the image's thread entry, called as Windows calls it.
        let code = unsafe { start(param) };
        image::thread_notify(false);
        exited(h, code);
    });
    if spawned.is_err() {
        handles::close(h);
        handles::close(h);
        return 0;
    }
    let tid = rx.recv().unwrap_or(0);
    if !id.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *id = tid };
    }
    h
}

/// A thread of ours ends with `code`.
fn exited(h: usize, code: u32) {
    handles::with(h, |k| {
        if let Kind::Thread { done, code: c, port } = k {
            *done = true;
            *c = code;
            if let Some(m) = BY_ID.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                m.remove(port);
            }
            if let Some(m) = PRIORITIES.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                m.remove(&h);
            }
            if let Some(m) = MASKS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                m.remove(&h);
            }
        }
    });
    handles::close(h);
}

pub unsafe extern "win64" fn create_thread(_sec: usize, stack: usize, start: ThreadStart, param: usize, flags: u32, id: *mut u32) -> usize {
    spawn(stack, start, param, flags & 4 != 0, id)
}
pub unsafe extern "win64" fn create_remote_thread_ex(
    _process: usize,
    _sec: usize,
    stack: usize,
    start: ThreadStart,
    param: usize,
    flags: u32,
    _attributes: usize,
    id: *mut u32,
) -> usize {
    spawn(stack, start, param, flags & 4 != 0, id)
}
pub unsafe extern "win64" fn begin_thread_ex(
    _sec: usize,
    stack: u32,
    start: ThreadStart,
    param: usize,
    flags: u32,
    id: *mut u32,
) -> usize {
    spawn(stack as usize, start, param, flags & 4 != 0, id)
}
pub extern "win64" fn end_thread_ex(code: u32) {
    // The thread's Rust frame cannot be unwound from here: park it (its handle reads done).
    let h = handles::current_thread();
    exited(h, code);
    loop {
        std::thread::park();
    }
}
pub unsafe extern "win64" fn exit_code(h: usize, code: *mut u32) -> i32 {
    let c = handles::with(h, |k| match k {
        Kind::Thread { done, code, .. } => Some(if *done { *code } else { 259 }),
        _ => None,
    });
    match c.flatten() {
        Some(c) => {
            // SAFETY: the caller's out pointer.
            unsafe { *code = c };
            1
        }
        None => 0,
    }
}
pub extern "win64" fn open_thread(_access: u32, _inherit: i32, id: u32) -> usize {
    let h = BY_ID.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&id).copied());
    h.map_or(0, handles::add_ref)
}
fn port_of(h: usize) -> Option<u32> {
    handles::with(h, |k| if let Kind::Thread { port, done: false, .. } = k { Some(*port) } else { None }).flatten()
}
pub extern "win64" fn resume_thread(h: usize) -> u32 {
    let h = if h == handles::THREAD { handles::current_thread() } else { h };
    let gate = {
        let mut g = GATES.lock().unwrap_or_else(|e| e.into_inner());
        g.iter().position(|(t, _)| *t == h).map(|i| g.remove(i).1)
    };
    if let Some(gate) = gate {
        handles::with(gate, |k| if let Kind::Event { set, .. } = k { *set = true });
        return 1;
    }
    let mut s = SUSPENDS.lock().unwrap_or_else(|e| e.into_inner());
    let n = s.get_or_insert_with(HashMap::new).entry(h).or_insert(0);
    let previous = *n;
    if *n > 0 {
        *n -= 1;
        if let Some(p) = port_of(h) {
            // SAFETY: a thread of this process.
            unsafe { thread_resume(p) };
        }
    }
    previous
}
pub extern "win64" fn suspend_thread(h: usize) -> u32 {
    let h = if h == handles::THREAD { handles::current_thread() } else { h };
    let Some(p) = port_of(h) else { return u32::MAX };
    let previous = {
        let mut s = SUSPENDS.lock().unwrap_or_else(|e| e.into_inner());
        let n = s.get_or_insert_with(HashMap::new).entry(h).or_insert(0);
        *n += 1;
        *n - 1
    };
    // SAFETY: a thread of this process.
    unsafe { thread_suspend(p) };
    previous
}
pub extern "win64" fn current_thread() -> usize {
    handles::THREAD
}
/// `SILICA_TITLE_PRIORITY=0`: the title's thread priorities are only remembered, and all its threads are equal to macOS.
fn priorities_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("SILICA_TITLE_PRIORITY").map_or(true, |v| v.trim() != "0"))
}
/// What macOS is told for a priority of SetThreadPriority's (-15, -2 to 2, 15) in a process of the normal class: the
/// importance beside the task's other threads, and the latency and throughput tiers. The Wine build's values.
fn policies(p: i32, main: bool) -> (i32, i32, i32) {
    let level = (match p {
        ..=-15 => 1,
        15.. => 15,
        _ => 8 + p.clamp(-7, 7),
    } + i32::from(main))
    .min(15);
    let (latency, throughput) = match p {
        2 => (1, 1),
        0 | 1 => (2, 2),
        -1 => (4, 3),
        -2 | -15 => (4, 6),
        _ => (0, 0),
    };
    let tier = |kind: i32, n: i32| if n == 0 { 0 } else { kind << 16 | n };
    (63 * (level - 1) / 14 - 31, tier(0xff, latency), tier(0xfe, throughput))
}
fn tell_macos(port: u32, p: i32, main: bool) -> bool {
    const EXTENDED: i32 = 1;
    const PRECEDENCE: i32 = 3;
    const LATENCY: i32 = 7;
    const THROUGHPUT: i32 = 8;
    let (importance, latency, throughput) = policies(p, main);
    // At 15 Windows' threads are not aged: a fixed priority, else a share of the time.
    let share = i32::from(p < 15);
    [(LATENCY, latency), (THROUGHPUT, throughput), (EXTENDED, share), (PRECEDENCE, importance)]
        .into_iter()
        // SAFETY: one integer each, as the policies' structs are; a thread of this process.
        .fold(true, |ok, (flavor, value)| (unsafe { thread_policy_set(port, flavor, &raw const value, 1) } == 0) & ok)
}
/// The calling thread is the title's first, which Windows' scheduler (Wine's, too) puts one level above the others.
pub fn title_main() {
    if priorities_on() {
        tell_macos(silica_os::thread::current_id() as u32, 0, true);
    }
}
pub extern "win64" fn get_priority(h: usize) -> i32 {
    let h = if h == handles::THREAD { handles::current_thread() } else { h };
    PRIORITIES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&h).copied()).unwrap_or(0)
}
pub extern "win64" fn set_priority(h: usize, p: i32) -> i32 {
    // THREAD_MODE_BACKGROUND_BEGIN and _END, and what is no priority: accepted, nothing done.
    if !matches!(p, -15 | -7..=6 | 15) {
        return 1;
    }
    let h = if h == handles::THREAD { handles::current_thread() } else { h };
    let before = PRIORITIES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(h, p);
    if before.unwrap_or(0) == p || !priorities_on() {
        return 1;
    }
    let Some(port) = port_of(h) else { return 1 };
    let ok = tell_macos(port, p, false);
    if SPARE.load(Relaxed) && background(mask_of(h)) {
        keep_slow(port, p);
    }
    static TOLD: AtomicUsize = AtomicUsize::new(0);
    if TOLD.fetch_add(1, Relaxed) < 200 {
        tracing::info!(thread = port, priority = p, before = before.unwrap_or(0), importance = policies(p, false).0, ok, "title thread priority");
    }
    1
}
fn mask_of(h: usize) -> u64 {
    MASKS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&h).copied()).unwrap_or(0)
}
/// The title takes its machine for one of 14 processors and keeps the first eight for the frame; what may run on the other
/// six alone is its background.
fn background(mask: u64) -> bool {
    mask != 0 && mask & 0xff == 0
}
/// Below this importance macOS counts a thread as utility work, which runs on the efficiency cores first.
const SLOW: i32 = -11;
fn keep_slow(port: u32, p: i32) -> bool {
    let importance = policies(p, false).0.min(SLOW);
    // SAFETY: THREAD_PRECEDENCE_POLICY, one integer; a thread of this process.
    unsafe { thread_policy_set(port, 3, &raw const importance, 1) == 0 }
}
/// `SILICA_TITLE_SPARE=1` (off unless set): the title's background threads run on the efficiency cores first; `swap`
/// changes it every three seconds, to compare.
pub fn spare_title() {
    let how = std::env::var("SILICA_TITLE_SPARE").unwrap_or_default();
    let _ = silica_os::thread::SPARE_TITLE.set(spare);
    if how.trim() == "1" {
        spare(true);
    }
    if matches!(how.trim(), "1" | "swap") {
        let _ = std::thread::Builder::new().name("silica-title-load".into()).spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(20));
            report();
        });
    }
}
fn spare(on: bool) {
    SPARE.store(on, Relaxed);
    let all: Vec<(usize, u64)> = MASKS.lock().unwrap_or_else(|e| e.into_inner()).iter().flatten().map(|(h, m)| (*h, *m)).collect();
    for (h, _) in all.into_iter().filter(|(_, m)| background(*m)) {
        let Some(port) = port_of(h) else { continue };
        let p = get_priority(h);
        if on {
            keep_slow(port, p);
        } else {
            tell_macos(port, p, false);
        }
    }
}
fn asks_for(h: usize, mask: u64) {
    let h = if h == handles::THREAD { handles::current_thread() } else { h };
    MASKS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(h, mask);
    if SPARE.load(Relaxed) && background(mask) && let Some(port) = port_of(h) {
        keep_slow(port, get_priority(h));
    }
}
/// Logs what the title's threads used of a processor since the last time, by the processors they asked for.
fn report() {
    static BEFORE: Mutex<Option<HashMap<usize, u64>>> = Mutex::new(None);
    unsafe extern "C" {
        fn thread_info(port: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
    }
    let threads: Vec<usize> = BY_ID.lock().unwrap_or_else(|e| e.into_inner()).iter().flatten().map(|(_, h)| *h).collect();
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    let before = before.get_or_insert_with(HashMap::new);
    let mut groups: std::collections::BTreeMap<(u64, i32), (u32, u64)> = std::collections::BTreeMap::new();
    for h in threads {
        let Some(port) = port_of(h) else { continue };
        // THREAD_BASIC_INFO: user and system time (seconds, microseconds each), then six more.
        let (mut info, mut count) = ([0i32; 10], 10);
        // SAFETY: room for the ten integers.
        if unsafe { thread_info(port, 3, info.as_mut_ptr(), &raw mut count) } != 0 {
            continue;
        }
        let us = (info[0] + info[2]) as u64 * 1_000_000 + (info[1] + info[3]) as u64;
        let used = us - before.insert(h, us).unwrap_or(us).min(us);
        let g = groups.entry((mask_of(h), get_priority(h))).or_default();
        *g = (g.0 + 1, g.1 + used);
    }
    let text: Vec<String> = groups.iter().map(|((m, p), (n, us))| format!("{m:#x}/{p}: {n} threads {:.1} %", *us as f64 / 2e5)).collect();
    tracing::info!("title threads by processors asked for / priority, share of one processor: {}", text.join("; "));
}
fn all_cores() -> u64 {
    let n = std::thread::available_parallelism().map_or(8, |n| n.get()).min(64);
    if n == 64 { u64::MAX } else { (1u64 << n) - 1 }
}
/// macOS binds no thread to a processor; which ones the title asks for is logged, each mask once.
fn affinity_asked(kind: &str, mask: u64) {
    static SEEN: std::sync::Mutex<Vec<(u64, u32)>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = seen.iter_mut().find(|s| s.0 == mask) {
        s.1 += 1;
        if !s.1.is_power_of_two() {
            return;
        }
    } else if seen.len() < 64 {
        seen.push((mask, 1));
    }
    let times = seen.iter().find(|s| s.0 == mask).map_or(0, |s| s.1);
    drop(seen);
    tracing::info!(kind, mask = format_args!("{mask:#x}"), times, "the title asks for processors for a thread");
}
pub extern "win64" fn set_affinity_mask(_h: usize, _mask: usize) -> usize {
    affinity_asked("mask", _mask as u64);
    asks_for(_h, _mask as u64);
    all_cores() as usize
}
pub unsafe extern "win64" fn get_group_affinity(_h: usize, out: *mut u64) -> i32 {
    // SAFETY: the caller's GROUP_AFFINITY (16 bytes).
    unsafe {
        *out = all_cores();
        *out.add(1) = 0;
    }
    1
}
pub unsafe extern "win64" fn set_group_affinity(_h: usize, _new: *const u64, previous: *mut u64) -> i32 {
    if !_new.is_null() {
        // SAFETY: the caller's GROUP_AFFINITY (16 bytes).
        let mask = unsafe { *_new };
        affinity_asked("group", mask);
        asks_for(_h, mask);
    }
    if !previous.is_null() {
        // SAFETY: as above.
        unsafe { get_group_affinity(0, previous) };
    }
    1
}
pub unsafe extern "win64" fn set_ideal_processor_ex(_h: usize, _ideal: usize, previous: *mut u32) -> i32 {
    if _ideal != 0 {
        // SAFETY: the caller's PROCESSOR_NUMBER: group (2 bytes), number.
        affinity_asked("ideal", 1u64 << (unsafe { *(_ideal as *const u8).add(2) } & 63));
    }
    if !previous.is_null() {
        // SAFETY: the caller's PROCESSOR_NUMBER (4 bytes).
        unsafe { *previous = 0 };
    }
    1
}
pub extern "win64" fn switch_to_thread() -> i32 {
    std::thread::yield_now();
    1
}
pub unsafe extern "win64" fn stack_limits(low: *mut usize, high: *mut usize) {
    let (l, h) = silica_os::thread::stack_bounds();
    // SAFETY: the caller's out pointers.
    unsafe {
        *low = l;
        *high = h;
    }
}
pub unsafe extern "win64" fn duplicate_handle(
    _sp: usize,
    src: usize,
    _dp: usize,
    dst: *mut usize,
    _access: u32,
    _inherit: i32,
    options: u32,
) -> i32 {
    let h = if src == handles::PROCESS { handles::PROCESS } else { handles::add_ref(src) };
    if !dst.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *dst = h };
    }
    if options & 1 != 0 {
        handles::close(src);
    }
    1
}
pub extern "win64" fn close_handle(h: usize) -> i32 {
    if handles::close(h) {
        1
    } else {
        super::set_last_error(6);
        0
    }
}
pub extern "win64" fn process_id(_h: usize) -> u32 {
    std::process::id()
}
pub unsafe extern "win64" fn init_attribute_list(list: usize, _count: u32, _flags: u32, size: *mut usize) -> i32 {
    if list == 0 {
        // SAFETY: the caller's out pointer.
        unsafe { *size = 64 };
        super::set_last_error(122);
        return 0;
    }
    1
}
pub extern "win64" fn update_attribute(_l: usize, _f: u32, _a: usize, _v: usize, _s: usize, _p: usize, _r: usize) -> i32 {
    1
}
pub extern "win64" fn delete_attribute_list(_l: usize) {}

// ---- the thread pool ----
struct PoolItem {
    callback: usize,
    context: usize,
    pending: AtomicUsize,
    /// Timers and waits: bumped to cancel what was set before.
    generation: AtomicU64,
    closed: std::sync::atomic::AtomicBool,
}
fn item(p: usize) -> &'static PoolItem {
    // SAFETY: pool objects are leaked PoolItems.
    unsafe { &*(p as *const PoolItem) }
}
fn new_item(callback: usize, context: usize) -> usize {
    Box::into_raw(Box::new(PoolItem {
        callback,
        context,
        pending: 0.into(),
        generation: 0.into(),
        closed: false.into(),
    })) as usize
}
fn run_detached(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().stack_size(1 << 20).spawn(move || {
        teb::current();
        image::thread_notify(true);
        f();
        image::thread_notify(false);
    });
}
pub extern "win64" fn create_work(callback: usize, context: usize, _env: usize) -> usize {
    new_item(callback, context)
}
pub extern "win64" fn submit_work(w: usize) {
    let it = item(w);
    it.pending.fetch_add(1, AcqRel);
    run_detached(move || {
        let it = item(w);
        type Work = unsafe extern "win64" fn(usize, usize, usize);
        // SAFETY: the image's PTP_WORK_CALLBACK.
        unsafe { std::mem::transmute::<usize, Work>(it.callback)(0, it.context, w) };
        it.pending.fetch_sub(1, AcqRel);
    });
}
pub extern "win64" fn wait_work(w: usize, _cancel: i32) {
    while item(w).pending.load(Acquire) != 0 {
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
}
pub extern "win64" fn close_item(p: usize) {
    item(p).closed.store(true, Release);
    item(p).generation.fetch_add(1, AcqRel);
}
pub extern "win64" fn create_timer(callback: usize, context: usize, _env: usize) -> usize {
    new_item(callback, context)
}
/// FILETIME due: negative is relative (100 ns), positive absolute; null cancels.
pub unsafe extern "win64" fn set_timer(t: usize, due: *const i64, period_ms: u32, _window: u32) {
    let it = item(t);
    let generation = it.generation.fetch_add(1, AcqRel) + 1;
    if due.is_null() {
        return;
    }
    // SAFETY: the caller's FILETIME.
    let due = unsafe { *due };
    let first = if due < 0 {
        std::time::Duration::from_nanos((-due) as u64 * 100)
    } else {
        let now = super::filetime_now() as i64;
        std::time::Duration::from_nanos(due.saturating_sub(now).max(0) as u64 * 100)
    };
    it.pending.fetch_add(1, AcqRel);
    run_detached(move || {
        let it = item(t);
        std::thread::sleep(first);
        type Timer = unsafe extern "win64" fn(usize, usize, usize);
        while it.generation.load(Acquire) == generation && !it.closed.load(Acquire) {
            // SAFETY: the image's PTP_TIMER_CALLBACK.
            unsafe { std::mem::transmute::<usize, Timer>(it.callback)(0, it.context, t) };
            if period_ms == 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(u64::from(period_ms)));
        }
        it.pending.fetch_sub(1, AcqRel);
    });
}
pub extern "win64" fn wait_timer(t: usize, cancel: i32) {
    if cancel != 0 {
        item(t).generation.fetch_add(1, AcqRel);
    }
    wait_work(t, 0);
}
pub extern "win64" fn create_wait(callback: usize, context: usize, _env: usize) -> usize {
    new_item(callback, context)
}
pub unsafe extern "win64" fn set_wait(w: usize, h: usize, timeout: *const i64) {
    let it = item(w);
    let generation = it.generation.fetch_add(1, AcqRel) + 1;
    if h == 0 {
        return;
    }
    // SAFETY: the caller's FILETIME, or null for no timeout.
    let ms = if timeout.is_null() { handles::INFINITE } else { ((-unsafe { *timeout }).max(0) / 10_000) as u32 };
    it.pending.fetch_add(1, AcqRel);
    run_detached(move || {
        let it = item(w);
        let r = handles::wait(&[h], false, ms);
        if it.generation.load(Acquire) == generation && !it.closed.load(Acquire) {
            type Wait = unsafe extern "win64" fn(usize, usize, usize, u32);
            // SAFETY: the image's PTP_WAIT_CALLBACK.
            unsafe { std::mem::transmute::<usize, Wait>(it.callback)(0, it.context, w, r) };
        }
        it.pending.fetch_sub(1, AcqRel);
    });
}
pub extern "win64" fn wait_wait(w: usize, cancel: i32) {
    wait_timer(w, cancel)
}
pub extern "win64" fn may_run_long(_i: usize) -> i32 {
    1
}
pub extern "win64" fn nothing1(_a: usize) {}
pub extern "win64" fn nothing2(_a: usize, _b: usize) {}
pub extern "win64" fn queue_user_work_item(f: usize, context: usize, _flags: u32) -> i32 {
    run_detached(move || {
        type Item = unsafe extern "win64" fn(usize) -> u32;
        // SAFETY: the image's LPTHREAD_START_ROUTINE.
        unsafe { std::mem::transmute::<usize, Item>(f)(context) };
    });
    1
}

pub fn resolve(sym: &str) -> Option<usize> {
    Some(match sym {
        "CreateThread" => create_thread as *const () as usize,
        "CreateRemoteThreadEx" => create_remote_thread_ex as *const () as usize,
        "_beginthreadex" => begin_thread_ex as *const () as usize,
        "_endthreadex" | "ExitThread" => end_thread_ex as *const () as usize,
        "GetExitCodeThread" => exit_code as *const () as usize,
        "OpenThread" => open_thread as *const () as usize,
        "ResumeThread" => resume_thread as *const () as usize,
        "SuspendThread" => suspend_thread as *const () as usize,
        "GetCurrentThread" => current_thread as *const () as usize,
        "GetThreadPriority" => get_priority as *const () as usize,
        "SetThreadPriority" => set_priority as *const () as usize,
        "SetThreadAffinityMask" => set_affinity_mask as *const () as usize,
        "GetThreadGroupAffinity" => get_group_affinity as *const () as usize,
        "SetThreadGroupAffinity" => set_group_affinity as *const () as usize,
        "SetThreadIdealProcessorEx" => set_ideal_processor_ex as *const () as usize,
        "SwitchToThread" => switch_to_thread as *const () as usize,
        "GetCurrentThreadStackLimits" => stack_limits as *const () as usize,
        "DuplicateHandle" => duplicate_handle as *const () as usize,
        "CloseHandle" => close_handle as *const () as usize,
        "GetProcessId" => process_id as *const () as usize,
        "InitializeProcThreadAttributeList" => init_attribute_list as *const () as usize,
        "UpdateProcThreadAttribute" => update_attribute as *const () as usize,
        "DeleteProcThreadAttributeList" => delete_attribute_list as *const () as usize,
        "CreateThreadpoolWork" => create_work as *const () as usize,
        "SubmitThreadpoolWork" => submit_work as *const () as usize,
        "WaitForThreadpoolWorkCallbacks" => wait_work as *const () as usize,
        "CloseThreadpoolWork" | "CloseThreadpoolTimer" | "CloseThreadpoolWait" => close_item as *const () as usize,
        "CreateThreadpoolTimer" => create_timer as *const () as usize,
        "SetThreadpoolTimer" => set_timer as *const () as usize,
        "WaitForThreadpoolTimerCallbacks" => wait_timer as *const () as usize,
        "CreateThreadpoolWait" => create_wait as *const () as usize,
        "SetThreadpoolWait" => set_wait as *const () as usize,
        "WaitForThreadpoolWaitCallbacks" => wait_wait as *const () as usize,
        "CallbackMayRunLong" => may_run_long as *const () as usize,
        "DisassociateCurrentThreadFromCallback" => nothing1 as *const () as usize,
        "FreeLibraryWhenCallbackReturns" => nothing2 as *const () as usize,
        "QueueUserWorkItem" => queue_user_work_item as *const () as usize,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priorities_become_the_importance_wine_gives_them() {
        let of = |p| policies(p, false).0;
        assert_eq!([-15, -2, -1, 0, 1, 2, 15].map(of), [-31, -9, -4, 0, 5, 9, 32]);
        assert_eq!(policies(0, true).0, 5);
        assert_eq!(policies(15, true).0, 32);
    }

    #[test]
    fn only_what_may_not_run_beside_the_frame_is_background() {
        assert_eq!([0x1f00, 0x3f00, 0x2000].map(background), [true; 3]);
        assert_eq!([0, 0x1, 0xff, 0x3ff, 0x3fff].map(background), [false; 5]);
        assert!(keep_slow(silica_os::thread::current_id() as u32, 2) && tell_macos(silica_os::thread::current_id() as u32, 0, false));
    }

    #[test]
    fn a_priority_reaches_macos_and_is_told_back() {
        #[repr(C)]
        #[derive(Default)]
        struct Extended {
            times: [u64; 2],
            rest: [i32; 8],
            name: [[u64; 8]; 1],
        }
        unsafe extern "C" {
            fn thread_info(port: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
        }
        // The thread's own priority, as macOS has it (THREAD_EXTENDED_INFO, pth_priority).
        fn own() -> i32 {
            let (mut info, mut count) = (Extended::default(), (size_of::<Extended>() / 4) as u32);
            // SAFETY: the struct is thread_extended_info's.
            assert_eq!(unsafe { thread_info(silica_os::thread::current_id() as u32, 5, (&raw mut info).cast(), &raw mut count) }, 0);
            info.rest[6]
        }
        // Told over a channel: whoever joins a thread lends it his own priority meanwhile.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            assert_eq!(get_priority(handles::THREAD), 0);
            for p in [2, -2, 1, 0] {
                assert_eq!(set_priority(handles::THREAD, p), 1);
                tx.send((get_priority(handles::THREAD), own())).unwrap();
            }
        });
        let seen: Vec<_> = rx.iter().collect();
        let usual = seen.last().unwrap().1;
        let seen: Vec<_> = seen.into_iter().map(|(p, now)| (p, now - usual)).collect();
        assert_eq!(seen, [(2, 9), (-2, -9), (1, 5), (0, 0)]);
    }
}
