//! The exception test: faults and exceptions of x86-64 code (tools/macos/arm64-test.sh), dealt with where Windows would,
//! past functions of ours and inside handlers, and memory whose faults we answer.

use crate::abi_test::Checks;
use crate::{host, image, seh};
use anyhow::{Context, Result};
use silica_cross::{Cpu, TitleFn, host_fn};
use silica_os::mem::{self, Protect};
use silica_os::x64::{AddVectoredExceptionHandler, EXCEPTION_POINTERS};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

unsafe extern "C" fn h_call(f: TitleFn<(u64,), u64>, n: u64) -> u64 {
    host_fn!(h_call(TitleFn<(u64,), u64>, u64) -> u64);
    // SAFETY: the caller's function.
    unsafe { f.call((n,)) }
}

const BLOCKS: usize = 16;
static GUARDED: AtomicUsize = AtomicUsize::new(0);
static ANSWERED: AtomicUsize = AtomicUsize::new(0);
/// Opens the block a write faulted on, as silica-gpu's guards do.
fn open(f: &silica_cross::Fault) -> bool {
    let base = GUARDED.load(Relaxed);
    if !f.write || !(base..base + BLOCKS * mem::GRANULE).contains(&f.address) {
        return false;
    }
    ANSWERED.fetch_add(1, Relaxed);
    // SAFETY: a block of the test's own.
    unsafe { mem::protect(f.address & !(mem::GRANULE - 1), mem::GRANULE, Protect::READ_WRITE) }.is_some()
}

/// The same as silica-gpu takes such faults: a vectored handler of Windows' form, added first.
unsafe extern "system" fn open_vectored(info: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the dispatcher's record.
    let r = unsafe { &*(*info).ExceptionRecord };
    let fault = silica_cross::Fault { address: r.ExceptionInformation[1], write: r.ExceptionInformation[0] == 1, pc: r.ExceptionAddress as usize };
    if r.ExceptionCode as u32 == 0xc000_0005 && open(&fault) { -1 } else { 0 }
}

fn load(path: &Path) -> Result<&'static image::Module> {
    let m = image::load(path, "seh-test.dll", &|_, sym| if sym == "h_call" { Some(h_call as *const () as usize) } else { host::resolve("kernel32.dll", sym) })?;
    let missing = image::UNRESOLVED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    anyhow::ensure!(missing.is_empty(), "imports without a function: {missing:?}");
    Ok(m)
}

/// A recursion without end: the program ends with a report, as any exception does that nobody takes.
pub fn overflow(path: &Path) -> Result<i32> {
    let f = load(path)?.export("g_overflow").context("the image exports no g_overflow")?;
    // SAFETY: the image's export, of this signature.
    println!("not ended: {}", unsafe { TitleFn::<(u64,), u64>::at(f).call((1,)) });
    Ok(1)
}

pub fn run(path: &Path, seconds: f64) -> Result<i32> {
    let m = load(path)?;
    let f = |name: &str| m.export(name).with_context(|| format!("the image exports no {name}"));
    let mut c = Checks::default();
    // SAFETY: exports of the test image with these signatures, all through this block; memory of the test's own.
    unsafe {
        let yes = |name: &str| -> Result<bool> { Ok(TitleFn::<(), i32>::at(f(name)?).call(()) == 1) };
        println!("-- faults: the code, the address and the instruction, caught by __except");
        c.check("a read of address 0x10", yes("g_read")?);
        c.check("a write to address 0x28", yes("g_write")?);
        c.check("a division by zero", yes("g_div")?);
        c.check("int3", yes("g_int3")?);
        c.check("an illegal instruction", yes("g_ud2")?);
        c.check("a call of address 0", yes("g_null")?);
        c.check("a read of an address that is not canonical", yes("g_canon")?);

        println!("-- going on where it was");
        let bad = TitleFn::<(), u32>::at(f("g_regs")?).call(());
        c.check(&format!("all registers and flags, in the handler's context and after it ({bad:#x})"), bad == 0);
        c.check("from a filter, with the rounding and denormal modes", yes("g_filter_continues")?);
        c.check("behind an int3", yes("g_step_over")?);
        c.check("after RaiseException", yes("g_raise_continues")?);
        let amd = TitleFn::<(), u32>::at(f("g_amd")?).call(());
        c.check(&format!("clzero, monitorx, mwaitx, rdpru, extrq, insertq, movntss as illegal instructions, each stepped over ({amd:#x})"), amd == 0xff);

        println!("-- unwinding");
        c.check("past a function of ours, two __finally in order", yes("g_through")?);
        c.check("the same with a fault", yes("g_through_fault")?);
        c.check("a __finally that raises runs once", yes("g_collided")?);
        c.check("exceptions inside a filter", yes("g_in_filter")?);
        c.check("RtlUnwindEx without an exception", yes("g_long_jump")?);
        c.check("RtlCaptureContext and RtlVirtualUnwind find the callers", yes("g_walk")?);
        c.check("200 handlers deep, each past a function of ours", TitleFn::<(u64,), u64>::at(f("g_deep")?).call((200,)) == 201);
        c.check("no run of x86-64 code is left over", Cpu::depth() == 0);

        println!("-- guarded memory");
        let size = BLOCKS * mem::GRANULE;
        let at = mem::allocate(0, size, Protect::READ_WRITE);
        GUARDED.store(at as usize, Relaxed);
        silica_cross::add_fault_hook(open);
        let store = TitleFn::<(*mut u8, u64, u64), ()>::at(f("g_store")?);
        let answered = |by_us: bool| {
            mem::protect(at as usize, size, Protect::READ);
            ANSWERED.store(0, Relaxed);
            let stride = 1024;
            if by_us {
                (0..size / stride).for_each(|i| at.add(i * stride).write_volatile(i as u8 + 1));
            } else {
                store.call((at, size as u64, stride as u64));
            }
            ANSWERED.load(Relaxed) == BLOCKS && (0..size / stride).all(|i| at.add(i * stride).read_volatile() == i as u8 + 1)
        };
        c.check("a fault for each block x86-64 code writes to, none lost", answered(false));
        c.check("the same for our code", answered(true));
        silica_cross::remove_fault_hook(open);
        AddVectoredExceptionHandler(1, Some(open_vectored));
        c.check("the same by a vectored handler of ours, as silica-gpu's", answered(false) && answered(true));
        let by_threads = || {
            mem::protect(at as usize, size, Protect::READ);
            ANSWERED.store(0, Relaxed);
            std::thread::scope(|s| {
                for t in 0..8 {
                    let at = at as usize;
                    s.spawn(move || if t % 2 == 0 { store.call((at as *mut u8, size as u64, 512)) } else { (0..size / 512).for_each(|i| (at as *mut u8).add(i * 512).write_volatile(1)) });
                }
            });
            ANSWERED.load(Relaxed) >= BLOCKS
        };
        let low = silica_os::win::VirtualAlloc2(
            std::ptr::null_mut(),
            std::ptr::null(),
            0xb90_0000,
            0x3000,
            4,
            &mut silica_os::win::MEM_EXTENDED_PARAMETER {
                Anonymous1: silica_os::win::MEM_EXTENDED_PARAMETER_0 { _bitfield: 1 },
                Anonymous2: silica_os::win::MEM_EXTENDED_PARAMETER_1 {
                    Pointer: (&raw mut *Box::leak(Box::new(silica_os::win::MEM_ADDRESS_REQUIREMENTS {
                        LowestStartingAddress: std::ptr::null_mut(),
                        HighestEndingAddress: 0xffff_ffff as *mut _,
                        Alignment: 0,
                    })))
                    .cast(),
                },
            },
            1,
        ) as *mut u8;
        c.check("185 MiB below 4 GiB, written by x86-64 code", !low.is_null() && (low as usize) < 1 << 32 && {
            store.call((low, 0xb90_0000, 0x1000));
            low.add(0xb90_0000 - 0x2000).read() == 0xff // The writer counts its steps.
        });
        let state = |at: usize| mem::query(at).map(|r| (r.state, r.size));
        let middle = 0x2000_0000;
        let taken = mem::allocate(middle, 0x2_0000, Protect::READ_WRITE) as usize == middle;
        let refused = mem::reserve(middle + 0x1_0000, 0x2_0000).is_null();
        let back = state(middle).is_some_and(|s| s.0 == mem::State::Committed) && mem::release(middle, 0x2_0000);
        c.check(
            "below 4 GiB: taken once, free as one run again after its release, and nobody else's",
            taken && refused && back && state(middle).is_some_and(|(s, n)| s == mem::State::Free && n == (1 << 32) - middle) && {
                let theirs: Vec<Box<[u8; 1 << 20]>> = (0..64).map(|_| Box::new([1; 1 << 20])).collect();
                theirs.iter().all(|b| b.as_ptr() as usize >= 1 << 32)
            },
        );
        c.check("the same from 8 threads at once, half of them ours, 200 times", (0..200).all(|_| by_threads()));
        let locked = TitleFn::<(*mut u8,), u32>::at(f("g_locked")?);
        c.check("locked instructions on 4 aligned bytes", locked.call((at.add(64),)) == 1);
        for (what, offset) in [("16 bytes", 14), ("a cache line", 126), ("a page", 4094)] {
            c.check(&format!("the same across {what}"), locked.call((at.add(offset),)) == 1);
        }
        let every = TitleFn::<(*mut u8, u32), u64>::at(f("g_locked_every")?);
        // 15 and so on: every width crosses.
        let same = |kinds: u32| {
            let aligned = every.call((at.add(64), kinds));
            [15, 63, 4095].iter().all(|&o| every.call((at.add(o), kinds)) == aligned)
        };
        // Not 10, `lock neg`: the framework ends the program at its fault ("unimplemented LoopKind"). Compilers do not emit it.
        c.check("18 kinds in 3 widths, 169 pairs of values: results and flags as aligned", same(0x7ffff & !(1 << 10)));
        let adds = TitleFn::<(*mut u8, u64), ()>::at(f("g_locked_adds")?);
        at.add(126).cast::<u32>().write_unaligned(0);
        let shared = at as usize + 126;
        std::thread::scope(|s| (0..8).for_each(|_| drop(s.spawn(move || adds.call((shared as *mut u8, 20_000))))));
        c.check("8 threads add across a cache line, nothing lost", at.add(126).cast::<u32>().read_unaligned() == 160_000);

        println!("-- threads");
        let many = f("g_many")?;
        let end = Instant::now() + Duration::from_secs_f64(seconds);
        let results: Vec<(u64, u64, usize)> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        let (mut rounds, mut wrong) = (0, 0);
                        while Instant::now() < end {
                            wrong += TitleFn::<(u64,), u64>::at(many).call((100,));
                            rounds += 100;
                        }
                        (rounds, wrong, Cpu::depth())
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().expect("a test thread")).collect()
        });
        let rounds: u64 = results.iter().map(|r| r.0).sum();
        c.check(&format!("8 threads for {seconds} s, {} exceptions", rounds * 6), rounds > 0 && results.iter().all(|r| r.1 == 0 && r.2 == 0));

        println!("-- time");
        const N: u64 = 50_000;
        for (what, name) in [("RaiseException, caught by the caller", "g_raises"), ("a fault, caught by the caller", "g_faults")] {
            let t = Instant::now();
            let ok = TitleFn::<(u64,), u64>::at(f(name)?).call((N,));
            println!("     {what}: {:.2} µs{}", t.elapsed().as_nanos() as f64 / N as f64 / 1000.0, if ok == N { "" } else { ", NOT ALL CAUGHT" });
        }
        let t = Instant::now();
        TitleFn::<(u32,), ()>::at(f("g_waits")?).call((N as u32,));
        println!("     monitorx, stepped over by a vectored handler: {:.2} µs", t.elapsed().as_nanos() as f64 / N as f64 / 1000.0);
        println!("     raises {}, faults {}, unwinds {}", seh::RAISES.load(Relaxed), seh::FAULTS.load(Relaxed), seh::UNWINDS.load(Relaxed));

    }
    println!("{} checks, {} failed", c.all, c.failed);
    Ok(c.failed)
}
