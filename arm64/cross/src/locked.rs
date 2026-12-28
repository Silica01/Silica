//! Locked x86-64 instructions on an operand that crosses 16 bytes. x86 does them, slowly; ARM64's atomic instructions
//! fault, and the framework leaves it to its host. The instruction is done here, and x86-64 code goes on behind it.
//!
//! Two compare-and-swaps write the two halves, under a lock that all of these share. An ordinary access by another thread
//! between the two can see one half new and one old; x86 rules that out, ARM64 has no means to.

use crate::cpu::Registers;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const CF: u64 = 1;
const PF: u64 = 1 << 2;
const AF: u64 = 1 << 4;
const ZF: u64 = 1 << 6;
const SF: u64 = 1 << 7;
const OF: u64 = 1 << 11;
const ALL: u64 = CF | PF | AF | ZF | SF | OF;

/// Values of 2, 4 or 8 bytes.
#[derive(Clone, Copy)]
struct Width(u32);
impl Width {
    fn mask(self) -> u64 {
        u64::MAX >> (64 - 8 * self.0)
    }
    fn sign(self) -> u64 {
        1 << (8 * self.0 - 1)
    }
    /// A result's flags but carry, overflow and the half carry.
    fn result(self, v: u64) -> u64 {
        let v = v & self.mask();
        (if v == 0 { ZF } else { 0 }) | (if v & self.sign() != 0 { SF } else { 0 }) | (if (v as u8).count_ones() & 1 == 0 { PF } else { 0 })
    }
    fn add(self, a: u64, b: u64, carry: u64) -> (u64, u64) {
        let sum = u128::from(a & self.mask()) + u128::from(b & self.mask()) + u128::from(carry);
        let v = sum as u64 & self.mask();
        let flags = (if sum >> (8 * self.0) != 0 { CF } else { 0 })
            | (if !(a ^ b) & (a ^ v) & self.sign() != 0 { OF } else { 0 })
            | (if (a ^ b ^ v) & 16 != 0 { AF } else { 0 });
        (v, flags | self.result(v))
    }
    fn subtract(self, a: u64, b: u64, borrow: u64) -> (u64, u64) {
        let (x, y) = (a & self.mask(), b & self.mask());
        let v = x.wrapping_sub(y).wrapping_sub(borrow) & self.mask();
        let flags = (if u128::from(x) < u128::from(y) + u128::from(borrow) { CF } else { 0 })
            | (if (a ^ b) & (a ^ v) & self.sign() != 0 { OF } else { 0 })
            | (if (a ^ b ^ v) & 16 != 0 { AF } else { 0 });
        (v, flags | self.result(v))
    }
    /// What a register holds after a value of this width was written to it.
    fn into(self, register: u64, v: u64) -> u64 {
        if self.0 == 2 { register & !0xffff | v & 0xffff } else { v & self.mask() }
    }
}

/// `f` gives the new value for the old one, `None` to leave it. The old value.
///
/// # Safety
/// `at` is an operand of x86-64 code, readable and writable or guarded.
unsafe fn update(at: u64, w: Width, mut f: impl FnMut(u64) -> Option<u64>) -> u64 {
    static LOCK: AtomicBool = AtomicBool::new(false);
    while LOCK.swap(true, Ordering::Acquire) {
        std::thread::yield_now();
    }
    let shift = 8 * (at & 7) as u32;
    let mask = u128::from(w.mask()) << shift;
    // SAFETY: the two aligned words the operand lies in; the second only when it reaches there.
    let old = unsafe {
        let low = &*((at & !7) as *const AtomicU64);
        let high = if mask >> 64 != 0 { Some(&*(((at & !7) + 8) as *const AtomicU64)) } else { None };
        loop {
            let (a, b) = (low.load(Ordering::SeqCst), high.map_or(0, |h| h.load(Ordering::SeqCst)));
            let words = u128::from(b) << 64 | u128::from(a);
            let old = (words >> shift) as u64 & w.mask();
            let Some(new) = f(old) else { break old };
            let words = words & !mask | u128::from(new & w.mask()) << shift;
            if low.compare_exchange(a, words as u64, Ordering::SeqCst, Ordering::SeqCst).is_err() {
                continue;
            }
            let Some(high) = high else { break old };
            if high.compare_exchange(b, (words >> 64) as u64, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                break old;
            }
            // The other half has changed: our bytes of this one back, and again.
            let ours = mask as u64;
            let _ = low.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| Some(v & !ours | a & ours));
        }
    };
    LOCK.store(false, Ordering::Release);
    old
}

/// Does the instruction at `rip` whose operand is at `at`: the address behind it, or `None` when it is none of these.
///
/// # Safety
/// x86-64 code of this thread has just faulted there; `r` holds its registers.
pub(crate) unsafe fn emulate(rip: u64, at: u64, r: &mut Registers) -> Option<u64> {
    // SAFETY: the instruction, which the framework has read.
    let byte = |i: usize| unsafe { *((rip as usize + i) as *const u8) };
    let (mut i, mut half, mut locked, mut rex) = (0, false, false, 0);
    loop {
        match byte(i) {
            0xf0 => locked = true,
            0x66 => half = true,
            0x26 | 0x2e | 0x36 | 0x3e | 0x64 | 0x65 | 0xf2 | 0xf3 => {}
            b @ 0x40..=0x4f => {
                rex = b;
                i += 1;
                break;
            }
            _ => break,
        }
        i += 1;
        if i > 14 {
            return None;
        }
    }
    let op = if byte(i) == 0x0f {
        i += 1;
        0x0f00 | u32::from(byte(i))
    } else {
        byte(i).into()
    };
    i += 1;
    let modrm = byte(i);
    let (mode, group, rm) = (modrm >> 6, modrm >> 3 & 7, modrm & 7);
    if mode == 3 || !(locked || op == 0x87) {
        return None;
    }
    i += 1;
    let mut far = mode == 0 && rm == 5;
    if rm == 4 {
        far = mode == 0 && byte(i) & 7 == 5;
        i += 1;
    }
    i += match mode {
        1 => 1,
        2 => 4,
        _ if far => 4,
        _ => 0,
    };
    let w = Width(if rex & 8 != 0 { 8 } else if half { 2 } else { 4 });
    let reg = usize::from(group | (rex & 4) << 1);
    let source = r.general[reg];
    let small = |i: usize| byte(i) as i8 as u64;
    let bits = u64::from(8 * w.0);
    let mut flags = r.rflags & ALL;
    // SAFETY (all the updates): the operand, by the caller's contract.
    match op {
        0x87 => r.general[reg] = w.into(source, unsafe { update(at, w, |_| Some(source)) }),
        0x0fc1 => {
            let old = unsafe { update(at, w, |v| Some(w.add(v, source, 0).0)) };
            flags = w.add(old, source, 0).1;
            r.general[reg] = w.into(source, old);
        }
        0x0fb1 => {
            let want = r.general[0] & w.mask();
            let old = unsafe { update(at, w, |v| (v == want).then_some(source)) };
            flags = w.subtract(want, old, 0).1;
            if old != want {
                r.general[0] = w.into(r.general[0], old);
            }
        }
        // cmpxchg8b
        0x0fc7 if group == 1 && rex & 8 == 0 => {
            let pair = |low: u64, high: u64| low & 0xffff_ffff | high << 32;
            let (want, new) = (pair(r.general[0], r.general[2]), pair(r.general[3], r.general[1]));
            let old = unsafe { update(at, Width(8), |v| (v == want).then_some(new)) };
            flags = flags & !ZF | if old == want { ZF } else { 0 };
            if old != want {
                (r.general[0], r.general[2]) = (old & 0xffff_ffff, old >> 32);
            }
        }
        // bts, btr, btc: by a register or a constant.
        0x0fab | 0x0fb3 | 0x0fbb | 0x0fba => {
            let (kind, n) = if op == 0x0fba {
                i += 1;
                (group, u64::from(byte(i - 1)))
            } else {
                ((op >> 3 & 7) as u8, source)
            };
            let bit = 1 << (n % bits);
            let old = unsafe {
                update(at, w, |v| match kind {
                    5 => Some(v | bit),
                    6 => Some(v & !bit),
                    7 => Some(v ^ bit),
                    _ => None,
                })
            };
            flags = flags & !CF | if old & bit != 0 { CF } else { 0 };
        }
        0xff if group < 2 => {
            let by = |v| if group == 0 { w.add(v, 1, 0) } else { w.subtract(v, 1, 0) };
            let old = unsafe { update(at, w, |v| Some(by(v).0)) };
            flags = flags & CF | by(old).1 & !CF;
        }
        0xf7 if group == 2 => {
            unsafe { update(at, w, |v| Some(!v)) };
        }
        0xf7 if group == 3 => flags = w.subtract(0, unsafe { update(at, w, |v| Some(v.wrapping_neg())) }, 0).1,
        // add or adc sbb and sub xor: with a register or a constant.
        _ => {
            let (kind, b) = match op {
                0x81 => {
                    let n = if w.0 == 2 { 2 } else { 4 };
                    let v = (0..n).fold(0u32, |v, k| v | u32::from(byte(i + k)) << (8 * k));
                    i += n;
                    (group, if n == 4 { v as i32 as u64 } else { v.into() })
                }
                0x83 => {
                    i += 1;
                    (group, small(i - 1))
                }
                _ if op < 0x38 && op & 7 == 1 => ((op >> 3) as u8, source),
                _ => return None,
            };
            let carry = r.rflags & CF;
            let by = |v: u64| match kind {
                0 => w.add(v, b, 0),
                1 => (v | b, w.result(v | b)),
                2 => w.add(v, b, carry),
                3 => w.subtract(v, b, carry),
                4 => (v & b, w.result(v & b)),
                5 => w.subtract(v, b, 0),
                _ => (v ^ b, w.result(v ^ b)),
            };
            if kind == 7 {
                return None;
            }
            flags = by(unsafe { update(at, w, |v| Some(by(v).0)) }).1;
        }
    }
    r.rflags = r.rflags & !ALL | flags;
    Some(rip + i as u64)
}
