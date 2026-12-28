//! Arguments and results in the Windows x64 convention: the n-th argument is in the n-th register, general or `xmm` by
//! its type, from the fifth on in 8-byte slots above the 32 bytes the caller leaves free. A value of 1, 2, 4 or 8 bytes is
//! in its register or slot, any other is behind a pointer there. What `extern "win64"` is on x86-64.

use crate::cpu::{Cpu, RAX, RSP};
use crate::framework;
use std::marker::PhantomData;
use std::mem::{MaybeUninit, size_of};
use std::num::NonZeroUsize;

/// Where the first four arguments are: `rcx rdx r8 r9` as indices of the general registers.
const REGISTERS: [usize; 4] = [1, 2, 8, 9];

/// Whether a `T` is in an `xmm` register. By its name, as Rust tells no type apart without `'static`; the compiler
/// knows the answer.
#[inline(always)]
fn float<T>() -> bool {
    matches!(size_of::<T>(), 4 | 8) && matches!(std::any::type_name::<T>().as_bytes(), b"f32" | b"f64")
}
const fn direct<T>() -> bool {
    matches!(size_of::<T>(), 1 | 2 | 4 | 8)
}

/// The value a slot holds or points to.
///
/// # Safety
/// `v` is a `T` as x86-64 code passes it; what is above its size is not defined.
#[inline(always)]
unsafe fn from_slot<T>(v: u64) -> T {
    // SAFETY: the caller's value. A little-endian slot has its low bytes first.
    unsafe {
        if direct::<T>() {
            // C has no other values of one than these, but says nothing about the register's other bits.
            (&raw const v).cast::<T>().read_unaligned()
        } else if size_of::<T>() == 0 {
            MaybeUninit::<T>::uninit().assume_init()
        } else {
            (v as *const T).read_unaligned()
        }
    }
}

/// A value of 1, 2, 4 or 8 bytes as a slot.
#[inline(always)]
fn slot<T>(value: &T) -> u64 {
    let mut v = 0u64;
    // SAFETY: no more than the slot's 8 bytes, of a live value.
    unsafe { std::ptr::copy_nonoverlapping((value as *const T).cast::<u8>(), (&raw mut v).cast(), size_of::<T>().min(8)) };
    v
}

/// The arguments of a call x86-64 code made, in their order.
pub struct Incoming {
    cpu: *mut Cpu,
    index: usize,
}

impl Incoming {
    /// # Safety
    /// `cpu` is the calling thread's, at the start of a call (its return address on the stack).
    #[inline(always)]
    pub unsafe fn new(cpu: *mut Cpu) -> Self {
        Incoming { cpu, index: 0 }
    }
    /// # Safety
    /// The next argument is a `T`.
    #[inline(always)]
    pub unsafe fn next<T>(&mut self) -> T {
        let i = self.index;
        self.index += 1;
        // SAFETY: the context's registers, or the caller's stack slots: return address, 32 bytes, then the fifth.
        unsafe {
            let v = match (i, float::<T>()) {
                (0..4, false) => *(*self.cpu).general().add(REGISTERS[i]),
                (0..4, true) => *(*self.cpu).vector(i),
                _ => *((*(*self.cpu).general().add(RSP)) as *const u64).add(1 + i),
            };
            from_slot(v)
        }
    }
    /// Where a result of type `R` goes when no register takes it: a first argument of its own.
    ///
    /// # Safety
    /// Before the first [`Incoming::next`], of a function with this result.
    #[inline(always)]
    pub unsafe fn place<R>(&mut self) -> *mut R {
        if direct::<R>() || size_of::<R>() == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller's contract.
        unsafe { self.next() }
    }
}

/// Gives a result back to x86-64 code: in `rax`, `xmm0` for a float, or at `place` ([`Incoming::place`]).
///
/// # Safety
/// `cpu` is the calling thread's, at the end of a call.
#[inline(always)]
pub unsafe fn give<R>(result: R, place: *mut R, cpu: *mut Cpu) {
    // SAFETY: the context's registers; the caller's room.
    unsafe {
        if size_of::<R>() == 0 {
        } else if !direct::<R>() {
            place.write_unaligned(result);
            *(*cpu).general().add(RAX) = place as u64;
        } else if float::<R>() {
            *(*cpu).vector(0) = slot(&result);
            *(*cpu).vector(0).add(1) = 0;
        } else {
            *(*cpu).general().add(RAX) = slot(&result);
        }
    }
}

/// For a function in the section of those with integer arguments alone: eight of them, as many as ARM64 has registers
/// for, whatever it takes of them.
///
/// # Safety
/// `cpu` is the calling thread's, for a call of `f`.
pub(crate) unsafe fn integers(f: u64, cpu: *mut Cpu) {
    type Any = unsafe extern "C" fn(u64, u64, u64, u64, u64, u64, u64, u64) -> u64;
    // SAFETY: the caller's contract. The slots above the return address are the caller's stack, also where it passed fewer.
    unsafe {
        let mut a = Incoming::new(cpu);
        let f: Any = std::mem::transmute(f);
        let result = f(a.next(), a.next(), a.next(), a.next(), a.next(), a.next(), a.next(), a.next());
        *(*cpu).general().add(RAX) = result;
    }
}

/// The arguments of a call into x86-64 code: a tuple.
pub trait Args {
    const COUNT: usize;
    /// # Safety
    /// `slots` has room for `first +` [`Args::COUNT`] slots above the free 32 bytes' start; `cpu` is the calling
    /// thread's. `self` stays where it is until the call returned. `first`: 1 behind a result's place.
    unsafe fn put(&self, cpu: *mut Cpu, slots: *mut u64, first: usize);
    /// Calls a function of ours.
    ///
    /// # Safety
    /// `f` takes these arguments and gives an `R`.
    unsafe fn call_host<R>(self, f: usize) -> R;
}

/// # Safety
/// As [`Args::put`], for the argument `i`.
#[inline(always)]
unsafe fn put<T>(value: &T, i: usize, cpu: *mut Cpu, slots: *mut u64) {
    // SAFETY: the caller's room and context.
    unsafe {
        let v = if direct::<T>() { slot(value) } else { value as *const T as u64 };
        if i >= 4 {
            *slots.add(i) = v
        } else if float::<T>() {
            *(*cpu).vector(i) = v;
            *(*cpu).vector(i).add(1) = 0;
        } else {
            *(*cpu).general().add(REGISTERS[i]) = v
        }
    }
}

/// The ARM64 function a [`TitleFn`]'s call syntax runs: `self` seen as a closure that holds only the address.
fn seen_as<F, C>(this: &F, _: impl FnOnce(F) -> C) -> &C {
    const { assert!(size_of::<F>() == size_of::<C>() && align_of::<F>() == align_of::<C>()) };
    // SAFETY: a closure over one `F` and nothing else is that `F`, as the sizes say.
    unsafe { &*(this as *const F).cast::<C>() }
}

macro_rules! tuples {
    ($($n:literal: $($t:ident $i:tt),*;)*) => { $(
        impl<$($t),*> Args for ($($t,)*) {
            const COUNT: usize = $n;
            #[allow(unused_variables, unused_unsafe)]
            #[inline(always)]
            unsafe fn put(&self, cpu: *mut Cpu, slots: *mut u64, first: usize) {
                // SAFETY: the caller's room and context.
                unsafe { $( put(&self.$i, first + $i, cpu, slots); )* }
            }
            unsafe fn call_host<R>(self, f: usize) -> R {
                // SAFETY: the caller's contract.
                unsafe { std::mem::transmute::<usize, unsafe extern "C" fn($($t),*) -> R>(f)($(self.$i),*) }
            }
        }
        /// `f(a, b)`, as for a function pointer. As there it needs `unsafe`, which Rust cannot ask for here.
        impl<$($t: 'static,)* RESULT: 'static> std::ops::Deref for TitleFn<($($t,)*), RESULT> {
            type Target = dyn Fn($($t),*) -> RESULT;
            #[allow(non_snake_case)]
            #[inline(always)]
            fn deref(&self) -> &Self::Target {
                // SAFETY: the caller knows the function, as `call` asks.
                seen_as(self, |f: Self| move |$($t: $t),*| unsafe { f.call(($($t,)*)) })
            }
        }
    )* };
}
tuples! {
    0: ;
    1: A 0;
    2: A 0, B 1;
    3: A 0, B 1, C 2;
    4: A 0, B 1, C 2, D 3;
    5: A 0, B 1, C 2, D 3, E 4;
    6: A 0, B 1, C 2, D 3, E 4, F 5;
    7: A 0, B 1, C 2, D 3, E 4, F 5, G 6;
    8: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7;
    9: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8;
    10: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9;
    11: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10;
    12: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11;
}

/// A function of the title's: x86-64 code, which ARM64 code cannot call by its address. A tuple of argument types and
/// the result's. Like a function pointer it is never null, so `Option<TitleFn<..>>` is the title's nullable one.
#[repr(transparent)]
pub struct TitleFn<A, R>(NonZeroUsize, PhantomData<fn(A) -> R>);
impl<A, R> Clone for TitleFn<A, R> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<A, R> Copy for TitleFn<A, R> {}
impl<A, R> PartialEq for TitleFn<A, R> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<A, R> Eq for TitleFn<A, R> {}
impl<A, R> std::fmt::Debug for TitleFn<A, R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#x}", self.0)
    }
}

/// A function of ours where a pointer to one of the title's is asked for: x86-64 code reaches it through its adapter,
/// and [`TitleFn::call`] knows it as ours.
pub fn ours<A, R>(f: *const ()) -> TitleFn<A, R> {
    TitleFn::at(f as usize)
}

impl<A, R> TitleFn<A, R> {
    pub const fn at(address: usize) -> Self {
        TitleFn(NonZeroUsize::new(address).expect("a function at address 0"), PhantomData)
    }
    pub const fn address(self) -> usize {
        self.0.get()
    }
}

impl<A: Args, R> TitleFn<A, R> {
    /// Runs it on this thread and gives its result. An address of ours (the title handed back one it got) is called as
    /// what it is.
    ///
    /// # Safety
    /// The address is a function of this signature, and it may be called now with these arguments.
    pub unsafe fn call(self, args: A) -> R {
        // SAFETY: the caller's contract; the frame is below what the thread's x86-64 stack holds.
        unsafe {
            if framework::is_ours(self.address() as u64) {
                return args.call_host(self.address());
            }
            let cpu = Cpu::current();
            let rsp = (*cpu).general().add(RSP);
            let before = *rsp;
            let mut result = MaybeUninit::<R>::uninit();
            let behind = !direct::<R>() && size_of::<R>() != 0;
            let count = A::COUNT + usize::from(behind);
            let slots = ((before & !15) - (8 * count.max(4) as u64).next_multiple_of(16)) as *mut u64;
            if behind {
                put(&result.as_mut_ptr(), 0, cpu, slots);
            }
            args.put(cpu, slots, usize::from(behind));
            *rsp = slots as u64;
            Cpu::run(cpu, self.address() as u64, before);
            *rsp = before;
            if behind || size_of::<R>() == 0 {
                result.assume_init()
            } else {
                from_slot(if float::<R>() { *(*cpu).vector(0) } else { *(*cpu).general().add(RAX) })
            }
        }
    }
}
