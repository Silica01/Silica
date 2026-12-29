//! The ABI test: x86-64 code (tools/macos/arm64-test.sh) and ARM64 code call each other with every kind of argument
//! and result the host functions have, nested, on several threads, and with the state each side must find unchanged.

use crate::{image, teb};
use anyhow::{Context, Result};
use silica_cross::{Args, TitleFn, host_fn};
use std::hint::black_box;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
struct Big {
    a: u64,
    b: f64,
    c: [u32; 3],
}

fn sum_ints(a: i8, b: u8, c: i16, d: u16, e: i32, f: u32, g: i64, h: u64) -> u64 {
    let s = |v: i64, n: i64| v.wrapping_mul(n) as u64;
    [s(a.into(), 3), s(b.into(), 5), s(c.into(), 7), s(d.into(), 11), s(e.into(), 13), s(f.into(), 17), s(g, 19), h.wrapping_mul(23)]
        .iter()
        .fold(0, |x, &y| x.wrapping_add(y))
}
fn sum_twelve(v: [u64; 12]) -> u64 {
    v.iter().rev().fold(0, |s, &x| s * 10 + x)
}

// ---- what the x86-64 code calls ----
extern "C" fn h_ints(a: i8, b: u8, c: i16, d: u16, e: i32, f: u32, g: i64, h: u64) -> u64 {
    host_fn!(h_ints(i8, u8, i16, u16, i32, u32, i64, u64) -> u64);
    sum_ints(a, b, c, d, e, f, g, h)
}
extern "C" fn h_floats(a: f32, b: f64, c: f32, d: f64, e: f32, f: f64) -> f64 {
    host_fn!(h_floats(f32, f64, f32, f64, f32, f64) -> f64);
    f64::from(a) + b * 2.0 + f64::from(c) * 4.0 + (d + f) + f64::from(e) * 8.0
}
extern "C" fn h_mixed(a: i32, b: f64, c: i64, d: f32, e: f64, f: i32, g: f32) -> f32 {
    host_fn!(h_mixed(i32, f64, i64, f32, f64, i32, f32) -> f32);
    (f64::from(a) + b * 2.0 + c as f64 / 1e9 + f64::from(d) * 4.0 + e + f64::from(f) * 16.0 + f64::from(g)) as f32
}
#[allow(clippy::too_many_arguments)]
extern "C" fn h_twelve(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64, i: u64, j: u64, k: u64, l: u64) -> u64 {
    host_fn!(h_twelve(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64);
    sum_twelve([a, b, c, d, e, f, g, h, i, j, k, l])
}
unsafe extern "C" fn h_struct(out: *mut Big, big: &Big) {
    host_fn!(h_struct(*mut Big, &Big));
    // SAFETY: the caller's out pointer.
    unsafe { *out = Big { a: !big.a, b: big.b * -2.0, c: [big.c[2], big.c[1], big.c[0]] } };
}
unsafe extern "C" fn h_vector(out: *mut [f32; 4], v: *const [f32; 4], n: u32) {
    host_fn!(h_vector(*mut [f32; 4], *const [f32; 4], u32));
    // SAFETY: the caller's vectors, passed by reference as Windows does.
    unsafe { *out = (*v).map(|x| x * n as f32) };
}
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pair(f32, f32);
extern "C" fn h_pair(p: Pair, f: f32, n: u16) -> Pair {
    host_fn!(h_pair(Pair, f32, u16) -> Pair);
    Pair(p.1 * f, p.0 + f32::from(n))
}
extern "C" fn h_big(n: u32, mut a: Big, f: f32, t: [u8; 3], mut b: Big) -> Big {
    host_fn!(h_big(u32, Big, f32, [u8; 3], Big) -> Big);
    let r = Big { a: a.a.wrapping_add(b.a) + u64::from(n), b: a.b + f64::from(f), c: t.map(u32::from) };
    (a.a, b.a) = (0, 0); // Copies of ours: the caller's stay.
    black_box((&mut a, &mut b));
    r
}
/// One without an adapter of its own: the generic functions' section.
#[unsafe(link_section = "__TEXT,__silica_any,regular,pure_instructions")]
extern "C" fn h_generic<const N: u64>(p: *const Big, a: u64, b: u32, c: u64, d: u64, e: u64) -> u64 {
    // SAFETY: the caller's object.
    N + unsafe { (*p).c[0] as u64 } + a * 10 + u64::from(b) * 100 + c * 1000 + d * 10_000 + e * 100_000
}
extern "C" fn h_bool(a: bool, b: bool) -> bool {
    host_fn!(h_bool(bool, bool) -> bool);
    a && b
}
extern "C" fn h_i8(a: i8) -> i8 {
    host_fn!(h_i8(i8) -> i8);
    !a
}
extern "C" fn h_i16(a: i16) -> i16 {
    host_fn!(h_i16(i16) -> i16);
    !a
}
extern "C" fn h_i32(a: i32) -> i32 {
    host_fn!(h_i32(i32) -> i32);
    !a
}
extern "C" fn h_f32(a: f32) -> f32 {
    host_fn!(h_f32(f32) -> f32);
    a * 2.0
}
extern "C" fn h_nothing() {
    host_fn!(h_nothing());
}
unsafe extern "C" fn h_depth(f: TitleFn<(u64,), u64>, n: u64) -> u64 {
    host_fn!(h_depth(TitleFn<(u64,), u64>, u64) -> u64);
    // SAFETY: the caller's function.
    1 + unsafe { f.call((n,)) }
}
extern "C" fn h_third() -> f64 {
    host_fn!(h_third() -> f64);
    black_box(1.0) / black_box(3.0)
}
extern "C" fn h_last_error() -> u32 {
    host_fn!(h_last_error() -> u32);
    // SAFETY: this thread's TEB.
    unsafe { *teb::field(teb::LAST_ERROR) as u32 }
}
extern "C" fn h_teb() -> *mut u8 {
    host_fn!(h_teb() -> *mut u8);
    teb::current()
}
/// Changes every register a function may change, and the vector registers it has to put back.
extern "C" fn h_clobber() {
    host_fn!(h_clobber());
    // SAFETY: registers only, all named.
    unsafe {
        std::arch::asm!(
            ".irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31",
            "movi v\\n\\().16b, #0xee",
            ".endr",
            ".irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,20,21,22,23,24,25,26,27,28",
            "mov x\\n, #-1",
            ".endr",
            out("v0") _, out("v1") _, out("v2") _, out("v3") _, out("v4") _, out("v5") _, out("v6") _, out("v7") _,
            out("v8") _, out("v9") _, out("v10") _, out("v11") _, out("v12") _, out("v13") _, out("v14") _, out("v15") _,
            out("v16") _, out("v17") _, out("v18") _, out("v19") _, out("v20") _, out("v21") _, out("v22") _, out("v23") _,
            out("v24") _, out("v25") _, out("v26") _, out("v27") _, out("v28") _, out("v29") _, out("v30") _, out("v31") _,
            out("x0") _, out("x1") _, out("x2") _, out("x3") _, out("x4") _, out("x5") _, out("x6") _, out("x7") _,
            out("x8") _, out("x9") _, out("x10") _, out("x11") _, out("x12") _, out("x13") _, out("x14") _, out("x15") _,
            out("x16") _, out("x17") _, out("x20") _, out("x21") _, out("x22") _, out("x23") _, out("x24") _, out("x25") _,
            out("x26") _, out("x27") _, out("x28") _,
        );
    }
}

fn host(sym: &str) -> Option<usize> {
    macro_rules! named {
        ($($f:ident)*) => { match sym { $(stringify!($f) => Some($f as *const () as usize),)* _ => None } };
    }
    if sym == "h_generic" {
        return Some(h_generic::<1> as *const () as usize);
    }
    named!(h_ints h_floats h_mixed h_twelve h_struct h_vector h_pair h_big h_bool h_i8 h_i16 h_i32 h_f32 h_nothing h_depth h_third h_last_error h_teb h_clobber)
}

#[derive(Default)]
pub struct Checks {
    pub all: u32,
    pub failed: i32,
}
impl Checks {
    pub fn check(&mut self, name: &str, ok: bool) {
        self.all += 1;
        self.failed += i32::from(!ok);
        println!("{} {name}", if ok { "ok  " } else { "FAIL" });
    }
}

/// The memory macOS counts for this process.
fn footprint() -> u64 {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, out: *mut u64) -> i32;
    }
    let mut info = [0u64; 64];
    // SAFETY: the first flavor writes 96 bytes: an id of 16, then counters, the eighth of which is this one.
    unsafe { proc_pid_rusage(std::process::id() as i32, 0, info.as_mut_ptr()) };
    info[9]
}

pub fn run(path: &Path, seconds: f64) -> Result<i32> {
    let m = image::load(path, "abi-test.dll", &|_, sym| host(sym))?;
    let missing = image::UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    anyhow::ensure!(missing.is_empty(), "imports without a function: {missing:?}");
    let find = |name: &str| m.export(name).with_context(|| format!("the image exports no {name}"));
    fn at<A: Args, R>(address: usize) -> TitleFn<A, R> {
        TitleFn::at(address)
    }
    let mut c = Checks::default();
    let big = Big { a: 0x0123_4567_89ab_cdef, b: 1.25, c: [1, 2, 3] };
    // SAFETY: exports of the test image with these signatures, all through this block.
    unsafe {
        let f = |name: &str| find(name);
        println!("-- x86-64 calls ARM64");
        c.check("small integers with dirty upper bits, 8 arguments", {
            at::<(), u64>(f("g_dirty")?).call(()) == sum_ints(-128, 200, -32768, 60000, i32::MIN, 4_000_000_000, -5, -6i64 as u64)
        });
        c.check("bool with dirty upper bits", at::<(), u32>(f("g_dirty_bool")?).call(()) == 0);
        c.check("float and double by position, two on the stack", at::<(), f64>(f("g_call_floats")?).call(()) == h_floats(1.5, 2.25, -3.5, 1e300, 0.125, -1e300));
        c.check("integers and floats mixed", at::<(), f32>(f("g_call_mixed")?).call(()) == h_mixed(-7, 0.5, -9_000_000_000, 2.5, 1024.0, -3, 0.25));
        c.check("12 arguments", at::<(), u64>(f("g_call_twelve")?).call(()) == sum_twelve([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]));
        c.check("a struct by reference", at::<(), i32>(f("g_call_struct")?).call(()) == 1);
        c.check("a 128-bit vector by reference", at::<(), i32>(f("g_call_vector")?).call(()) == 1);
        c.check("structs by value, one as the result", at::<(), i32>(f("g_call_values")?).call(()) == 1);
        c.check("a generic function", at::<(), u64>(f("g_call_generic")?).call(()) == 654_328);
        c.check("results of every size", at::<(), i32>(f("g_results")?).call(()) == 1);
        c.check("a jump in place of a call", at::<(i32,), i32>(f("g_tail")?).call((41,)) == -42);
        let changed = at::<(), u32>(f("g_preserved")?).call(());
        c.check(&format!("rbx rbp rsi rdi r12-r15 xmm6-xmm15 kept ({changed} of 28 changed)"), changed == 0);

        println!("-- ARM64 calls x86-64");
        let ints = at::<(i8, u8, i16, u16, i32, u32, i64, u64), u64>(f("g_ints")?);
        c.check("small integers, 8 arguments", ints.call((-128, 200, -32768, 60000, i32::MIN, 4_000_000_000, -5, 6)) == sum_ints(-128, 200, -32768, 60000, i32::MIN, 4_000_000_000, -5, 6));
        c.check("float and double by position, two on the stack", {
            at::<(f32, f64, f32, f64, f32, f64), f64>(f("g_floats")?).call((1.5, 2.25, -3.5, 1e300, 0.125, -1e300)) == h_floats(1.5, 2.25, -3.5, 1e300, 0.125, -1e300)
        });
        c.check("integers and floats mixed", {
            at::<(i32, f64, i64, f32, f64, i32, f32), f32>(f("g_mixed")?).call((-7, 0.5, -9_000_000_000, 2.5, 1024.0, -3, 0.25)) == h_mixed(-7, 0.5, -9_000_000_000, 2.5, 1024.0, -3, 0.25)
        });
        c.check("12 arguments", {
            at::<(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64), u64>(f("g_twelve")?).call((1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12)) == sum_twelve([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])
        });
        let mut out = Big { a: 0, b: 0.0, c: [0; 3] };
        at::<(*mut Big, &Big), ()>(f("g_struct")?).call((&mut out, &big));
        c.check("a struct by reference", out == Big { a: !big.a, b: -2.5, c: [3, 2, 1] });
        let more = Big { a: big.a + 1, ..big };
        c.check("structs by value, one as the result", {
            let pair = at::<(Pair, f32, u16), Pair>(f("g_pair")?);
            let large = at::<(u32, Big, f32, [u8; 3], Big), Big>(f("g_big")?);
            pair.call((Pair(1.5, -2.0), 4.0, 3)) == Pair(-8.0, 4.5)
                && large.call((5, big, 0.5, [1, 2, 3], more)) == Big { a: big.a + more.a + 5, b: 1.75, c: [1, 2, 3] }
                && more.a == big.a + 1
        });
        let either = at::<(u32, Big, f32, [u8; 3], Big), Big>;
        c.check("called like a function pointer, and one of ours the same way", {
            either(f("g_big")?)(5, big, 0.5, [1, 2, 3], more) == either(h_big as *const () as usize)(5, big, 0.5, [1, 2, 3], more)
        });
        let none: Option<TitleFn<(), ()>> = std::mem::transmute(0usize);
        c.check("no function is None", none.is_none());
        let both = at::<(bool, bool), bool>(f("g_bool")?);
        c.check("bool", both.call((true, true)) && !both.call((true, false)));
        c.check("results of every size", {
            at::<(i8,), i8>(f("g_i8")?).call((-128,)) == 127
                && at::<(i16,), i16>(f("g_i16")?).call((-32768,)) == 32767
                && at::<(i32,), i32>(f("g_i32")?).call((5,)) == -6
                && at::<(f32,), f32>(f("g_f32")?).call((1.5,)) == 3.0
        });
        let address = at::<(), usize>(f("g_address")?).call(());
        c.check("a function of ours that came back as an address", address == h_i32 as *const () as usize && at::<(i32,), i32>(address).call((5,)) == -6);

        println!("-- state");
        c.check("1,000 calls deep, both ways", at::<(u64,), u64>(f("g_depth")?).call((1000,)) == 2001);
        c.check("gs: the TEB, an indexed read, writes, the stack's bounds", at::<(), i32>(f("g_gs")?).call(()) == 1);
        let tls = at::<(u64,), u64>(f("g_tls")?);
        c.check("implicit TLS", tls.call((1,)) == 0x5eee && tls.call((2,)) == 0x5ef0);
        c.check("rounding and denormal modes stay on their side", at::<(), i32>(f("g_modes")?).call(()) == 1);
        c.check("AVX2 and FMA, and cpuid says so", at::<(), i32>(f("g_avx2")?).call(()) == 1);

        let patched = f("g_patched")?;
        let before = at::<(), u32>(patched).call(());
        let code = std::slice::from_raw_parts_mut(patched as *mut u8, 64);
        let i = code.windows(4).position(|w| w == [0x11; 4]).context("the constant to patch")?;
        code[i..i + 4].fill(0x22);
        silica_cross::invalidate(patched, 64);
        c.check("changed code runs as changed", before == 0x1111_1111 && at::<(), u32>(patched).call(()) == 0x2222_2222);

        println!("-- threads");
        let worker = f("g_worker")?;
        let shared = AtomicU64::new(0);
        let end = Instant::now() + Duration::from_secs_f64(seconds);
        let results: Vec<(u64, u64, bool)> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        let (mut rounds, mut wrong) = (0, 0);
                        while Instant::now() < end {
                            wrong += at::<(*const AtomicU64, u64), u64>(worker).call((&shared, 5000));
                            rounds += 5000;
                        }
                        (rounds, wrong, tls.call((0,)) == 0x5eed + rounds)
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().expect("a test thread")).collect()
        });
        let rounds: u64 = results.iter().map(|r| r.0).sum();
        c.check(
            &format!("8 threads for {seconds} s, {} calls each way out", rounds * 3),
            rounds > 0 && results.iter().all(|r| r.1 == 0 && r.2) && shared.load(Relaxed) == rounds,
        );
        let wait = |n: usize| (0..200).any(|_| silica_cross::cpus() == n || { std::thread::sleep(Duration::from_millis(5)); false });
        c.check("their contexts are freed", wait(1));
        let short = |n: usize| {
            (0..n).all(|_| {
                std::thread::spawn(move || at::<(i32,), i32>(address).call((1,)) + tls.call((1,)) as i32 == -2 + 0x5eee).join().unwrap_or(false)
            })
        };
        let warm = short(50);
        let memory = footprint();
        let ok = warm && short(400);
        let grown = footprint().saturating_sub(memory);
        c.check(&format!("400 short threads one after another, {} KiB kept for each", grown / 400 / 1024), ok && wait(1) && grown / 400 < 64 << 10);

        println!("-- the short way");
        const N: u64 = 2_000_000;
        let calls = at::<(u64,), ()>(f("g_calls")?);
        calls.call((1000,));
        let long = (0..3).map(|_| { let t = Instant::now(); calls.call((N,)); t.elapsed() }).min().unwrap_or_default();
        silica_cross::short(&["h_nothing", "h_f32", "h_i32", "h_i8", "h_clobber", "h_third"].map(|n| host(n).expect("listed")));
        c.check("results of every size", at::<(), i32>(f("g_results")?).call(()) == 1);
        c.check("a jump in place of a call, back to ARM64 code", at::<(i32,), i32>(f("g_tail")?).call((41,)) == -42);
        let changed = at::<(), u32>(f("g_preserved")?).call(());
        c.check(&format!("rbx rbp rsi rdi r12-r15 xmm6-xmm15 kept ({changed} of 28 changed)"), changed == 0);
        c.check("another rounding goes the long way", at::<(), i32>(f("g_modes")?).call(()) == 1);
        let wrong = std::thread::scope(|s| {
            let threads: Vec<_> = (0..8).map(|_| s.spawn(|| at::<(*const AtomicU64, u64), u64>(worker).call((&shared, 200_000)))).collect();
            threads.into_iter().map(|t| t.join().expect("a test thread")).sum::<u64>()
        });
        c.check("8 threads, 200,000 calls each", wrong == 0 && shared.load(Relaxed) == rounds + 1_600_000);
        println!("     the long way {:.1} ns", long.as_nanos() as f64 / N as f64);

        println!("-- time");
        let nothing = at::<(), ()>(f("g_nothing")?);
        nothing.call(());
        let best = |run: &dyn Fn()| {
            (0..3).map(|_| { let t = Instant::now(); run(); t.elapsed() }).min().unwrap_or_default().as_nanos() as f64 / N as f64
        };
        println!("     x86-64 calls ARM64 and back: {:.1} ns", best(&|| calls.call((N,))));
        println!("     ARM64 calls x86-64 and back: {:.1} ns", best(&|| (0..N).for_each(|_| nothing.call(()))));
    }
    println!("{} checks, {} failed", c.all, c.failed);
    Ok(c.failed)
}
