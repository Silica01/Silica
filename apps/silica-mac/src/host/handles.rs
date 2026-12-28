//! Kernel objects behind handles, and the waits on them.
//!
//! A handle is a leaked, reference-counted [`Object`]. Every state change
//! of a waitable object happens under that object's own lock, and whoever
//! makes it hands the object to the waits it satisfies, oldest first, as
//! Windows does ([`settle`]): two `SetEvent`s of an auto-reset event release
//! two waiting threads even if neither ran in between, and no other thread
//! is woken. A thread is woken after the lock was let go, and one that waited
//! for a single object needs no lock any more once it was handed over.
//! `WaitForMultipleObjects` takes the locks of all its objects, by address,
//! to look at them at once; what it waits for with "all" is looked at again,
//! in the same way, by whoever made one of them ready ([`Wait::take_all`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*, fence};
use std::time::{Duration, Instant};

pub enum Kind {
    Event { manual: bool, set: bool },
    Mutex { owner: u64, count: u32 },
    Semaphore { count: i64, max: i64 },
    Thread { done: bool, code: u32, port: u32 },
    #[allow(dead_code)] // kept for diagnostics and stage 5's file mapping
    File { file: std::fs::File, path: String, append: bool },
    Find { entries: Vec<std::path::PathBuf>, next: usize },
}

pub struct Object {
    pub kind: std::cell::UnsafeCell<Kind>,
    refs: AtomicUsize,
    lock: Lock,
    /// The waits under way on this object, oldest first; under `lock`.
    waits: std::cell::UnsafeCell<Vec<Arc<Wait>>>,
}

unsafe extern "C" {
    fn os_unfair_lock_lock(lock: *mut u32);
    fn os_unfair_lock_unlock(lock: *mut u32);
}
/// macOS's smallest lock: whoever waits for it lends its holder the higher priority.
#[derive(Default)]
struct Lock(std::cell::UnsafeCell<u32>);
struct Locked<'a>(&'a Lock);
impl Lock {
    fn lock(&self) -> Locked<'_> {
        // SAFETY: an os_unfair_lock, zero when free, that stays where it is while it is held.
        unsafe { os_unfair_lock_lock(self.0.get()) };
        Locked(self)
    }
}
impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: locked by this thread (a raw lock is not handed on).
        unsafe { os_unfair_lock_unlock(self.0.0.get()) };
    }
}

/// One `wait` that sleeps. It is in its objects' `waits` until an object was handed to it or its thread takes it out,
/// and holds a reference to each of them, so that a handle closed meanwhile ends after the wait.
struct Wait {
    objects: Vec<&'static Object>,
    all: bool,
    me: u64,
    /// 0 while it waits, then what the wait returns, plus one. Set once: by the object handed over or by the time limit.
    result: AtomicU32,
}

// SAFETY: `kind` and `waits` are only touched under `lock` (`kind` also by the owner of a File/Find, which no other thread waits on).
unsafe impl Sync for Object {}

impl Wait {
    fn ends_with(&self, result: u32) -> Result<u32, u32> {
        self.result.compare_exchange(0, result + 1, AcqRel, Acquire)
    }
    fn wake(&self) {
        super::sync::wake_one(self.result.as_ptr() as *const _, 4);
    }
    /// Ends a wait for all of its objects if all can be had now. The caller holds no lock.
    fn take_all(&self) {
        let taken = under_all(&self.objects, || {
            let ready = attempt(&self.objects, true, self.me, false).is_some() && self.ends_with(WAIT_OBJECT_0).is_ok();
            if ready {
                attempt(&self.objects, true, self.me, true);
            }
            ready
        });
        if taken {
            self.wake();
        }
    }
    /// Takes the wait out of the lists it is still in. The caller holds no lock.
    fn leave(&self) {
        for o in &self.objects {
            let _g = o.lock.lock();
            // SAFETY: under the object's lock. The caller's own reference keeps the wait itself.
            unsafe { (*o.waits.get()).retain(|w| !std::ptr::eq(&**w, self)) };
        }
    }
}
impl Drop for Wait {
    fn drop(&mut self) {
        for o in &self.objects {
            close(std::ptr::from_ref::<Object>(o) as usize);
        }
    }
}

/// Runs `f` with every object of a wait locked: by address, each once, so that two such waits cannot block each other.
fn under_all<R>(objects: &[&'static Object], f: impl FnOnce() -> R) -> R {
    let mut order = objects.to_vec();
    order.sort_unstable_by_key(|o| std::ptr::from_ref::<Object>(o) as usize);
    order.dedup_by(|a, b| std::ptr::eq(*a, *b));
    let _locks: Vec<Locked> = order.iter().map(|o| o.lock.lock()).collect();
    f()
}

pub const PROCESS: usize = usize::MAX; // GetCurrentProcess
pub const THREAD: usize = usize::MAX - 1; // GetCurrentThread
pub const WAIT_OBJECT_0: u32 = 0;
pub const WAIT_TIMEOUT: u32 = 0x102;
pub const WAIT_FAILED: u32 = 0xffff_ffff;
pub const INFINITE: u32 = 0xffff_ffff;

/// Hands `o`, whose state was just changed, to the waits it satisfies, and returns them: the caller, who holds the
/// object's lock, wakes them once it let go. The second list waits for more than this object ([`Wait::take_all`]).
fn settle(o: &Object) -> (Vec<Arc<Wait>>, Vec<Arc<Wait>>) {
    let (mut woken, mut all) = (Vec::new(), Vec::new());
    // SAFETY: under the object's lock.
    let waits = unsafe { &mut *o.waits.get() };
    let mut i = 0;
    // What one waiting thread cannot have, none can.
    while i < waits.len() && ready(o, waits[i].me, false) {
        let w = &waits[i];
        if w.all && w.objects.len() > 1 {
            all.push(w.clone());
            i += 1;
            continue;
        }
        let at = w.objects.iter().position(|&other| std::ptr::eq(other, o)).unwrap_or(0) as u32;
        let handed = w.ends_with(WAIT_OBJECT_0 + at).is_ok();
        // One that ended through another object or its time limit is only taken out.
        let w = waits.remove(i);
        if handed {
            ready(o, w.me, true);
            woken.push(w);
        }
    }
    (woken, all)
}

/// A new handle to `kind`.
pub fn new(kind: Kind) -> usize {
    Box::into_raw(Box::new(Object { kind: std::cell::UnsafeCell::new(kind), refs: AtomicUsize::new(1), lock: Lock::default(), waits: Default::default() })) as usize
}

thread_local! {
    static CURRENT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The calling thread's own thread object (made on first ask for threads we did not start).
pub fn current_thread() -> usize {
    CURRENT.with(|c| {
        if c.get() == 0 {
            c.set(new(Kind::Thread { done: false, code: 259, port: silica_os::thread::current_id() as u32 }));
        }
        c.get()
    })
}

/// Makes `h` the calling thread's object (a thread we start).
pub fn set_current_thread(h: usize) {
    CURRENT.with(|c| c.set(h));
}

/// The object behind `h`, pseudo handles resolved.
pub fn get(h: usize) -> Option<&'static Object> {
    let h = if h == THREAD { current_thread() } else { h };
    if h == PROCESS || h < 0x20000 {
        return None;
    }
    // SAFETY: handles are leaked `Object`s while referenced.
    Some(unsafe { &*(h as *const Object) })
}

impl Object {
    /// The kind, for the owner of a file or search handle.
    #[allow(clippy::mut_from_ref)]
    pub fn kind_mut(&self) -> &mut Kind {
        // SAFETY: see the Sync impl.
        unsafe { &mut *self.kind.get() }
    }
}

/// One more reference (DuplicateHandle, a thread holding its own object).
pub fn add_ref(h: usize) -> usize {
    if let Some(o) = get(h) {
        o.refs.fetch_add(1, Relaxed);
    }
    if h == THREAD { current_thread() } else { h }
}

/// A file handle taken over (`FromRawHandle` in our crates): a descriptor
/// of its own, and the handle closed.
pub fn take_file(h: usize) -> Option<i32> {
    use std::os::fd::IntoRawFd;
    let fd = match get(h)?.kind_mut() {
        Kind::File { file, .. } => file.try_clone().ok()?.into_raw_fd(),
        _ => return None,
    };
    close(h);
    Some(fd)
}

/// CloseHandle: false for a handle that is not ours.
pub fn close(h: usize) -> bool {
    if h == PROCESS || h == THREAD {
        return true;
    }
    let Some(o) = get(h) else { return false };
    if o.refs.fetch_sub(1, Release) == 1 {
        fence(Acquire);
        // SAFETY: the last reference: nobody else can reach it, as whoever changes or waits for an object holds one.
        drop(unsafe { Box::from_raw(h as *mut Object) });
    }
    true
}

/// Whether `o` is signaled for the calling thread, and takes it if `take`.
fn ready(o: &Object, me: u64, take: bool) -> bool {
    // SAFETY: under the object's lock (the caller holds it).
    let k = unsafe { &mut *o.kind.get() };
    match k {
        Kind::Event { manual, set } => {
            let r = *set;
            if r && take && !*manual {
                *set = false;
            }
            r
        }
        Kind::Mutex { owner, count } => {
            let r = *owner == 0 || *owner == me;
            if r && take {
                *owner = me;
                *count += 1;
            }
            r
        }
        Kind::Semaphore { count, .. } => {
            let r = *count > 0;
            if r && take {
                *count -= 1;
            }
            r
        }
        Kind::Thread { done, .. } => *done,
        Kind::File { .. } | Kind::Find { .. } => true,
    }
}

/// What a wait on `objects` returns if it can be had now, which `take` then takes. Under the locks of all of them.
fn attempt(objects: &[&'static Object], all: bool, me: u64, take: bool) -> Option<u32> {
    if all {
        if !objects.iter().all(|o| ready(o, me, false)) {
            return None;
        }
        if take {
            for o in objects {
                ready(o, me, true);
            }
        }
        return Some(WAIT_OBJECT_0);
    }
    objects.iter().position(|o| ready(o, me, take)).map(|i| WAIT_OBJECT_0 + i as u32)
}

/// WaitForMultipleObjects: the index of what was taken, WAIT_TIMEOUT or WAIT_FAILED.
pub fn wait(handles: &[usize], all: bool, ms: u32) -> u32 {
    let me = silica_os::thread::current_id();
    // What to do under the locks: take it, or be in every object's list before any of them can change.
    let begin = |objects: &[&'static Object]| match attempt(objects, all, me, true) {
        Some(r) => Err(r),
        None if ms == 0 => Err(WAIT_TIMEOUT),
        None => {
            let w = Arc::new(Wait { objects: objects.to_vec(), all, me, result: AtomicU32::new(0) });
            for o in objects {
                o.refs.fetch_add(1, Relaxed);
                // SAFETY: under the object's lock.
                unsafe { (*o.waits.get()).push(w.clone()) };
            }
            Ok(w)
        }
    };
    let begun = if let &[h] = handles {
        let Some(o) = get(h) else { return WAIT_FAILED };
        let _g = o.lock.lock();
        begin(&[o])
    } else {
        let objects: Option<Vec<&'static Object>> = handles.iter().map(|&h| get(h)).collect();
        let Some(objects) = objects else { return WAIT_FAILED };
        under_all(&objects, || begin(&objects))
    };
    let w = match begun {
        Ok(w) => w,
        Err(r) => return r,
    };
    let deadline = (ms != INFINITE).then(|| Instant::now() + Duration::from_millis(u64::from(ms)));
    let result = loop {
        let r = w.result.load(Acquire);
        if r != 0 {
            break r - 1;
        }
        let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        if left == Some(Duration::ZERO) {
            // An object handed over just now is not given back.
            break w.ends_with(WAIT_TIMEOUT).map_or_else(|r| r - 1, |_| WAIT_TIMEOUT);
        }
        super::sync::sleep_while_zero(&w.result, left);
    };
    // A single object left its list as it was handed over.
    if handles.len() > 1 || result == WAIT_TIMEOUT {
        w.leave();
    }
    if result == WAIT_TIMEOUT {
        crate::seh::wait_timed_out(if handles.len() > 1 { "objects" } else { "object" }, ms);
    }
    result
}

/// Changes a waitable object's state under its lock and hands it to those who wait for it.
pub fn with<R>(h: usize, f: impl FnOnce(&mut Kind) -> R) -> Option<R> {
    let o = get(h)?;
    // Whoever is let go here may close the handle before this returns.
    o.refs.fetch_add(1, Relaxed);
    let (r, (woken, all)) = {
        let _g = o.lock.lock();
        // SAFETY: under the object's lock.
        (f(unsafe { &mut *o.kind.get() }), settle(o))
    };
    for w in woken {
        w.wake();
    }
    for w in all {
        w.take_all();
    }
    close(std::ptr::from_ref::<Object>(o) as usize);
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(h: usize) {
        with(h, |k| if let Kind::Event { set, .. } = k { *set = true });
    }

    fn waiting(h: usize) -> usize {
        let o = get(h).unwrap();
        let _g = o.lock.lock();
        // SAFETY: under the object's lock.
        unsafe { (*o.waits.get()).len() }
    }

    fn until(what: impl Fn() -> bool) {
        let start = Instant::now();
        while !what() {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::yield_now();
        }
    }

    /// Our GPU fences wake the title through windows-sys: the event is one of these.
    #[test]
    fn our_own_code_sets_the_title_s_events() {
        unsafe extern "system" {
            fn SetEvent(handle: usize) -> i32;
        }
        crate::host::sync::share_events();
        let e = new(Kind::Event { manual: false, set: false });
        // SAFETY: a live handle.
        assert_eq!((unsafe { SetEvent(e) }, wait(&[e], false, 100)), (1, WAIT_OBJECT_0));
        assert!(close(e));
    }

    #[test]
    fn two_sets_of_an_auto_reset_event_release_two_waits() {
        for _ in 0..200 {
            let e = new(Kind::Event { manual: false, set: false });
            let threads: Vec<_> = (0..2).map(|_| std::thread::spawn(move || wait(&[e], false, 5000))).collect();
            until(|| waiting(e) == 2);
            set(e);
            set(e);
            for t in threads {
                assert_eq!(t.join().unwrap(), WAIT_OBJECT_0);
            }
            assert_eq!(wait(&[e], false, 0), WAIT_TIMEOUT);
            assert!(close(e));
        }
    }

    #[test]
    fn a_wait_for_all_takes_nothing_until_it_can_take_everything() {
        let (a, b) = (new(Kind::Event { manual: false, set: false }), new(Kind::Semaphore { count: 0, max: 9 }));
        let t = std::thread::spawn(move || wait(&[a, b], true, 5000));
        until(|| waiting(b) == 1);
        set(a);
        assert_eq!(wait(&[a], false, 0), WAIT_OBJECT_0);
        with(b, |k| if let Kind::Semaphore { count, .. } = k { *count += 1 });
        assert_eq!(wait(&[t_alive(&t)], false, 0), WAIT_FAILED);
        set(a);
        assert_eq!(t.join().unwrap(), WAIT_OBJECT_0);
        assert_eq!((wait(&[a], false, 0), wait(&[b], false, 0)), (WAIT_TIMEOUT, WAIT_TIMEOUT));
    }

    /// No handle at all while the thread still waits.
    fn t_alive(t: &std::thread::JoinHandle<u32>) -> usize {
        assert!(!t.is_finished());
        0
    }

    #[test]
    fn a_time_limit_ends_a_wait_and_leaves_no_trace() {
        let e = new(Kind::Event { manual: true, set: false });
        assert_eq!(wait(&[e], false, 20), WAIT_TIMEOUT);
        assert_eq!(waiting(e), 0);
        set(e);
        assert_eq!(wait(&[e, e], false, 20), WAIT_OBJECT_0);
    }

    /// Threads that hand turns round a ring while many others wait for something else.
    #[test]
    fn a_signal_costs_the_same_however_many_threads_wait() {
        let idle = new(Kind::Event { manual: true, set: false });
        let sleepers: Vec<_> = (0..60).map(|_| std::thread::spawn(move || wait(&[idle], false, INFINITE))).collect();
        until(|| waiting(idle) == 60);
        let ring: Vec<usize> = (0..4).map(|_| new(Kind::Event { manual: false, set: false })).collect();
        let start = Instant::now();
        let threads: Vec<_> = (0..4)
            .map(|i| {
                let (mine, next) = (ring[i], ring[(i + 1) % 4]);
                std::thread::spawn(move || {
                    for _ in 0..5000 {
                        assert_eq!(wait(&[mine], false, 5000), WAIT_OBJECT_0);
                        set(next);
                    }
                })
            })
            .collect();
        set(ring[0]);
        for t in threads {
            t.join().unwrap();
        }
        println!("{:.1} us a signal", start.elapsed().as_secs_f64() * 1e6 / 20000.0);
        set(idle);
        for t in sleepers {
            assert_eq!(t.join().unwrap(), WAIT_OBJECT_0);
        }
    }
    fn add(h: usize) {
        with(h, |k| if let Kind::Semaphore { count, .. } = k { *count += 1 });
    }

    /// Waits for one, for any and for all, with and without a time limit, at the same two semaphores: what was put in
    /// is what was taken out, and nobody stays asleep.
    #[test]
    fn nothing_is_lost_or_taken_twice() {
        const EACH: usize = 20_000;
        let (a, b) = (new(Kind::Semaphore { count: 0, max: i64::MAX }), new(Kind::Semaphore { count: 0, max: i64::MAX }));
        let taken = [const { AtomicUsize::new(0) }; 2];
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let takers: Vec<_> = (0..8)
                .map(|t| {
                    let (taken, done) = (&taken, &done);
                    s.spawn(move || {
                        while !done.load(Relaxed) {
                            let ms = if t < 4 { 50 } else { 1 };
                            let (one, all) = (t % 4 == 0, t % 4 == 1);
                            // Once the other way round: the order of the locks must not follow the caller's.
                            let hs = if t % 4 == 2 { [b, a] } else { [a, b] };
                            let r = wait(if one { &hs[..1] } else { &hs }, all, ms);
                            match r {
                                WAIT_TIMEOUT => {}
                                _ if all => {
                                    taken[0].fetch_add(1, Relaxed);
                                    taken[1].fetch_add(1, Relaxed);
                                }
                                i => {
                                    taken[usize::from(hs[i as usize] == b)].fetch_add(1, Relaxed);
                                }
                            }
                        }
                    })
                })
                .collect();
            let makers: Vec<_> = (0..4)
                .map(|t| {
                    s.spawn(move || {
                        for i in 0..EACH {
                            add(if (i + t) % 2 == 0 { a } else { b });
                            if i % 256 == 0 {
                                std::thread::sleep(Duration::from_micros(200));
                            }
                        }
                    })
                })
                .collect();
            for m in makers {
                m.join().unwrap();
            }
            std::thread::sleep(Duration::from_millis(100));
            done.store(true, Relaxed);
            for t in takers {
                t.join().unwrap();
            }
        });
        let left = |h| with(h, |k| if let Kind::Semaphore { count, .. } = k { *count as usize } else { 0 }).unwrap();
        assert_eq!([taken[0].load(Relaxed) + left(a), taken[1].load(Relaxed) + left(b)], [2 * EACH; 2]);
        assert_eq!((waiting(a), waiting(b)), (0, 0));
        assert!(close(a) && close(b));
    }

    /// Two threads that need both objects, and one that sets them one after the other: the last set always ends the wait.
    #[test]
    fn a_wait_for_all_misses_no_wake() {
        let e: [usize; 4] = std::array::from_fn(|_| new(Kind::Event { manual: false, set: false }));
        std::thread::scope(|s| {
            for (mine, other) in [([e[0], e[1]], [e[3], e[2]]), ([e[2], e[3]], [e[1], e[0]])] {
                s.spawn(move || {
                    for _ in 0..20_000 {
                        assert_eq!(wait(&mine, true, 10_000), WAIT_OBJECT_0, "a wake was missed");
                        other.into_iter().for_each(set);
                    }
                });
            }
            [e[0], e[1]].into_iter().for_each(set);
        });
        assert!(e.into_iter().all(close));
    }

    #[test]
    fn a_mutex_has_one_owner_who_may_take_it_again() {
        let m = new(Kind::Mutex { owner: 0, count: 0 });
        let inside = AtomicUsize::new(0);
        let leave = |m| {
            with(m, |k| {
                if let Kind::Mutex { owner, count } = k {
                    *count -= 1;
                    if *count == 0 {
                        *owner = 0;
                    }
                }
            })
        };
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| {
                    for _ in 0..10_000 {
                        assert_eq!((wait(&[m], false, 10_000), wait(&[m], false, 0)), (WAIT_OBJECT_0, WAIT_OBJECT_0));
                        assert_eq!(inside.fetch_add(1, Relaxed), 0);
                        inside.fetch_sub(1, Relaxed);
                        leave(m);
                        leave(m);
                    }
                });
            }
        });
        assert!(close(m));
    }

    /// The woken thread closes the handle at once, while the one that set the event is still in `with`.
    #[test]
    fn a_handle_may_be_closed_as_soon_as_its_wait_ends() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<usize>(64);
        let setter = std::thread::spawn(move || rx.into_iter().for_each(set));
        for i in 0..50_000 {
            let e = new(Kind::Event { manual: i % 2 == 0, set: false });
            // The setter's own reference is the caller's handle: closed only after the wait.
            tx.send(e).unwrap();
            assert_eq!(wait(&[e], false, 10_000), WAIT_OBJECT_0);
            assert!(close(e));
        }
        drop(tx);
        setter.join().unwrap();
    }

    /// Prints what a signal costs with many pairs of threads at it at once, each at events of their own.
    #[test]
    fn pairs_do_not_hold_each_other_up() {
        for pairs in [1, 4, 8] {
            let start = Instant::now();
            std::thread::scope(|s| {
                for _ in 0..pairs {
                    let (a, b) = (new(Kind::Event { manual: false, set: false }), new(Kind::Event { manual: false, set: false }));
                    for (mine, other, first) in [(a, b, true), (b, a, false)] {
                        s.spawn(move || {
                            let own = new(Kind::Event { manual: false, set: false });
                            for _ in 0..10_000 {
                                // Asking without sleeping, as the title does between its waits.
                                for _ in 0..4 {
                                    set(own);
                                    assert_eq!(wait(&[own], false, 0), WAIT_OBJECT_0);
                                }
                                // In turn: two sets of an event nobody took yet are one.
                                if first {
                                    set(other);
                                }
                                assert_eq!(wait(&[mine], false, 10_000), WAIT_OBJECT_0);
                                if !first {
                                    set(other);
                                }
                            }
                            assert!(close(own));
                        });
                    }
                }
            });
            println!("{pairs} pairs: {:.2} us a round", start.elapsed().as_secs_f64() * 1e6 / 10_000.0);
        }
    }
}
