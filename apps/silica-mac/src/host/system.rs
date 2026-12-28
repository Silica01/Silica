//! kernel32's time, system information, process and environment, heaps,
//! strings and code pages, WinRT strings (HSTRING), locale queries, modules
//! (`LoadLibrary` maps from the game's folder with crate::image;
//! `GetProcAddress` looks in mapped images and in the host functions), and
//! the exception and debugging calls.

use super::{set_last_error, wide_len, wide_to_string, write_wide};
use crate::{image, seh};
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::Mutex;

// ---- time ----
/// A FILETIME (100 ns since 1601) as calendar fields: year, month, weekday, day, hour, minute, second, ms.
fn civil(ft: u64) -> [u16; 8] {
    let ms_total = ft / 10_000;
    let days = (ms_total / 86_400_000) as i64;
    let ms_day = ms_total % 86_400_000;
    // Days since 1601-01-01 to a date (proleptic Gregorian), via days since 0000-03-01.
    let z = days + 584_694; // days since 0000-03-01
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let weekday = (days + 1).rem_euclid(7); // 1601-01-01 was a Monday
    [
        y as u16,
        m as u16,
        weekday as u16,
        d as u16,
        (ms_day / 3_600_000) as u16,
        (ms_day / 60_000 % 60) as u16,
        (ms_day / 1000 % 60) as u16,
        (ms_day % 1000) as u16,
    ]
}
fn from_civil(s: &[u16; 8]) -> u64 {
    let (y, m, d) = (i64::from(s[0]), i64::from(s[1]), i64::from(s[3]));
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 584_694;
    let ms = days * 86_400_000
        + i64::from(s[4]) * 3_600_000
        + i64::from(s[5]) * 60_000
        + i64::from(s[6]) * 1000
        + i64::from(s[7]);
    (ms.max(0) as u64) * 10_000
}
fn local_offset_100ns() -> i64 {
    unsafe extern "C" {
        fn time(t: *mut i64) -> i64;
        fn localtime_r(t: *const i64, tm: *mut [i64; 7]) -> *mut c_void;
    }
    // macOS' struct tm: nine ints, then tm_gmtoff (a long) at byte 40, word 5.
    let mut tm = [0i64; 7];
    // SAFETY: plain C time calls with out pointers of the right size.
    unsafe {
        let now = time(std::ptr::null_mut());
        localtime_r(&now, &mut tm);
    }
    tm[5] * 10_000_000
}
pub unsafe extern "win64" fn system_time(out: *mut [u16; 8]) {
    // SAFETY: the caller's SYSTEMTIME.
    unsafe { *out = civil(super::filetime_now()) };
}
pub unsafe extern "win64" fn local_time(out: *mut [u16; 8]) {
    // SAFETY: as above.
    unsafe { *out = civil((super::filetime_now() as i64 + local_offset_100ns()) as u64) };
}
pub unsafe extern "win64" fn file_time_to_system_time(ft: *const u64, out: *mut [u16; 8]) -> i32 {
    // SAFETY: the caller's FILETIME and SYSTEMTIME.
    unsafe { *out = civil(*ft) };
    1
}
pub unsafe extern "win64" fn system_time_to_file_time(st: *const [u16; 8], out: *mut u64) -> i32 {
    // SAFETY: as above.
    unsafe { *out = from_civil(&*st) };
    1
}
pub unsafe extern "win64" fn file_time_to_local(ft: *const u64, out: *mut u64) -> i32 {
    // SAFETY: the caller's FILETIMEs.
    unsafe { *out = (*ft as i64 + local_offset_100ns()) as u64 };
    1
}
pub unsafe extern "win64" fn local_to_file_time(ft: *const u64, out: *mut u64) -> i32 {
    // SAFETY: as above.
    unsafe { *out = (*ft as i64 - local_offset_100ns()) as u64 };
    1
}
pub unsafe extern "win64" fn system_time_adjustment(adjustment: *mut u32, increment: *mut u32, disabled: *mut i32) -> i32 {
    // SAFETY: the caller's out pointers.
    unsafe {
        *adjustment = 156_250;
        *increment = 156_250;
        *disabled = 1;
    }
    1
}
pub unsafe extern "win64" fn precise_file_time(out: *mut u64) {
    // SAFETY: the caller's FILETIME.
    unsafe { *out = super::filetime_now() };
}
pub extern "win64" fn tick_count() -> u32 {
    (silica_os::time::now_ns() / 1_000_000) as u32
}

// ---- system information ----
/// `SILICA_TITLE_CORES=N`: so many processors are named to the title (all of them unless set).
fn cores() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        let all = std::thread::available_parallelism().map_or(8, |n| n.get()).min(64);
        let told = std::env::var("SILICA_TITLE_CORES").ok().and_then(|v| v.trim().parse().ok()).filter(|n| (1..=64).contains(n));
        tracing::info!(told = told.unwrap_or(all), all, "the title asks for the number of processors");
        told.unwrap_or(all)
    })
}
fn mask() -> u64 {
    if cores() == 64 { u64::MAX } else { (1u64 << cores()) - 1 }
}
pub unsafe extern "win64" fn native_system_info(out: *mut u8) {
    // SAFETY: the caller's SYSTEM_INFO (48 bytes).
    unsafe {
        std::ptr::write_bytes(out, 0, 48);
        *(out as *mut u16) = 9; // PROCESSOR_ARCHITECTURE_AMD64
        *(out.add(4) as *mut u32) = 4096;
        *(out.add(8) as *mut u64) = 0x1_0000;
        *(out.add(16) as *mut u64) = 0x7fff_fffe_ffff;
        *(out.add(24) as *mut u64) = mask();
        *(out.add(32) as *mut u32) = cores() as u32;
        *(out.add(36) as *mut u32) = 8664;
        *(out.add(40) as *mut u32) = 0x1_0000;
        *(out.add(44) as *mut u16) = 23; // family (Zen 2 is 0x17)
        *(out.add(46) as *mut u16) = 0x3100;
    }
}
pub unsafe extern "win64" fn logical_processor_information(buf: *mut u8, len: *mut u32) -> i32 {
    // One core record per core, then one package with all of them; 32 bytes each.
    let n = cores() + 1;
    let need = (n * 32) as u32;
    // SAFETY: the caller's length and buffer of that length.
    unsafe {
        if *len < need || buf.is_null() {
            *len = need;
            set_last_error(122);
            return 0;
        }
        std::ptr::write_bytes(buf, 0, need as usize);
        for i in 0..n {
            let r = buf.add(32 * i);
            *(r as *mut u64) = if i < cores() { 1 << i } else { mask() };
            *(r.add(8) as *mut u32) = if i < cores() { 0 } else { 3 }; // RelationProcessorCore, ...Package
        }
        *len = need;
    }
    1
}
pub unsafe extern "win64" fn logical_processor_information_ex(relation: u32, buf: *mut u8, len: *mut u32) -> i32 {
    // RelationProcessorCore (0) and RelationProcessorPackage (3): 48 bytes each; RelationGroup (4): 80.
    let mut records: Vec<Vec<u8>> = Vec::new();
    let processor = |kind: u32, m: u64| {
        let mut r = vec![0u8; 48];
        r[0..4].copy_from_slice(&kind.to_le_bytes());
        r[4..8].copy_from_slice(&48u32.to_le_bytes());
        r[30..32].copy_from_slice(&1u16.to_le_bytes()); // GroupCount
        r[32..40].copy_from_slice(&m.to_le_bytes());
        r
    };
    let all = relation == 0xffff;
    if all || relation == 0 {
        records.extend((0..cores()).map(|i| processor(0, 1 << i)));
    }
    if all || relation == 3 {
        records.push(processor(3, mask()));
    }
    if all || relation == 4 {
        let mut r = vec![0u8; 80];
        r[0..4].copy_from_slice(&4u32.to_le_bytes());
        r[4..8].copy_from_slice(&80u32.to_le_bytes());
        r[8..10].copy_from_slice(&1u16.to_le_bytes());
        r[10..12].copy_from_slice(&1u16.to_le_bytes());
        r[32] = cores() as u8;
        r[33] = cores() as u8;
        r[72..80].copy_from_slice(&mask().to_le_bytes());
        records.push(r);
    }
    let bytes: Vec<u8> = records.concat();
    // SAFETY: the caller's length and buffer.
    unsafe {
        if (*len as usize) < bytes.len() || buf.is_null() {
            *len = bytes.len() as u32;
            set_last_error(122);
            return 0;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len());
        *len = bytes.len() as u32;
    }
    1
}
fn physical_memory() -> u64 {
    unsafe extern "C" {
        fn sysctlbyname(name: *const c_char, old: *mut c_void, len: *mut usize, new: *const c_void, newlen: usize) -> i32;
    }
    let mut v = 0u64;
    let mut n = 8usize;
    // SAFETY: an out value of the size given.
    unsafe { sysctlbyname(c"hw.memsize".as_ptr(), (&raw mut v).cast(), &mut n, std::ptr::null(), 0) };
    v
}
pub unsafe extern "win64" fn global_memory_status_ex(out: *mut u64) -> i32 {
    let total = physical_memory();
    // SAFETY: the caller's MEMORYSTATUSEX (dwLength, dwMemoryLoad, then 7 u64).
    unsafe {
        *(out as *mut u32).add(1) = 50;
        *out.add(1) = total;
        *out.add(2) = total / 2;
        *out.add(3) = total * 2;
        *out.add(4) = total;
        *out.add(5) = 128 << 40;
        *out.add(6) = 120 << 40;
        *out.add(7) = 0;
    }
    1
}

// ---- process and environment ----
pub extern "win64" fn command_line_a() -> *const c_char {
    c"game_scarlett_master.exe".as_ptr()
}
pub unsafe extern "win64" fn startup_info_w(out: *mut u32) {
    // SAFETY: the caller's STARTUPINFOW (104 bytes).
    unsafe {
        std::ptr::write_bytes(out as *mut u8, 0, 104);
        *out = 104;
    }
}
pub unsafe extern "win64" fn env_w(name: *const u16, buf: *mut u16, n: u32) -> u32 {
    match std::env::var(wide_to_string(name)) {
        Ok(v) => write_wide(buf, n as usize, &v) as u32,
        Err(_) => {
            set_last_error(203);
            0
        }
    }
}
pub unsafe extern "win64" fn env_a(name: *const c_char, buf: *mut c_char, n: u32) -> u32 {
    // SAFETY: the caller's name.
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned();
    match std::env::var(name) {
        Ok(v) => {
            let b = v.as_bytes();
            if b.len() < n as usize {
                // SAFETY: the caller's buffer of `n` bytes.
                unsafe {
                    std::ptr::copy_nonoverlapping(b.as_ptr(), buf as *mut u8, b.len());
                    *buf.add(b.len()) = 0;
                }
                b.len() as u32
            } else {
                b.len() as u32 + 1
            }
        }
        Err(_) => {
            set_last_error(203);
            0
        }
    }
}
pub unsafe extern "win64" fn set_env_a(name: *const c_char, value: *const c_char) -> i32 {
    // SAFETY: the caller's strings.
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned();
    // SAFETY: as above; single-threaded enough for the title's start-up.
    unsafe {
        if value.is_null() {
            std::env::remove_var(name);
        } else {
            std::env::set_var(name, CStr::from_ptr(value).to_string_lossy().as_ref());
        }
    }
    1
}
pub extern "win64" fn exit_process(code: u32) -> ! {
    std::process::exit(code as i32)
}
pub extern "win64" fn yes(_a: usize, _b: usize) -> i32 {
    1
}
pub extern "win64" fn flush_process_write_buffers() {
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
}

// ---- heaps ----
unsafe extern "C" {
    #[link_name = "malloc"]
    fn c_malloc(n: usize) -> *mut c_void;
    #[link_name = "calloc"]
    fn c_calloc(a: usize, b: usize) -> *mut c_void;
    #[link_name = "realloc"]
    fn c_realloc(p: *mut c_void, n: usize) -> *mut c_void;
    #[link_name = "free"]
    fn c_free(p: *mut c_void);
}
pub extern "win64" fn process_heap() -> usize {
    0x5_0000
}
pub unsafe extern "win64" fn heap_alloc(_h: usize, flags: u32, n: usize) -> *mut c_void {
    // SAFETY: plain allocation; HEAP_ZERO_MEMORY is 8.
    unsafe { if flags & 8 != 0 { c_calloc(1, n.max(1)) } else { c_malloc(n.max(1)) } }
}
pub unsafe extern "win64" fn heap_free(_h: usize, _f: u32, p: *mut c_void) -> i32 {
    if !super::ours(p) {
        return 0;
    }
    // SAFETY: a pointer from heap_alloc.
    unsafe { c_free(p) };
    1
}
pub unsafe extern "win64" fn heap_realloc(_h: usize, _f: u32, p: *mut c_void, n: usize) -> *mut c_void {
    // SAFETY: as above.
    unsafe { c_realloc(p, n.max(1)) }
}
pub unsafe extern "win64" fn local_alloc(flags: u32, n: usize) -> *mut c_void {
    // SAFETY: LMEM_ZEROINIT is 0x40.
    unsafe { if flags & 0x40 != 0 { c_calloc(1, n.max(1)) } else { c_malloc(n.max(1)) } }
}
pub unsafe extern "win64" fn local_free(p: *mut c_void) -> usize {
    if !super::ours(p) {
        return p as usize;
    }
    // SAFETY: a pointer from local_alloc.
    unsafe { c_free(p) };
    0
}
pub unsafe extern "win64" fn task_alloc(n: usize) -> *mut c_void {
    // SAFETY: plain allocation.
    unsafe { c_malloc(n.max(1)) }
}
pub unsafe extern "win64" fn task_free(p: *mut c_void) {
    if !super::ours(p) {
        return;
    }
    // SAFETY: a pointer from task_alloc.
    unsafe { c_free(p) }
}

// ---- strings and code pages ----
fn decode(cp: u32, b: &[u8]) -> Vec<u16> {
    match cp {
        65001 => String::from_utf8_lossy(b).encode_utf16().collect(),
        _ => b.iter().map(|&c| u16::from(c)).collect(), // the ACP as Latin-1
    }
}
fn encode(cp: u32, w: &[u16]) -> Vec<u8> {
    match cp {
        65001 => String::from_utf16_lossy(w).into_bytes(),
        _ => w.iter().map(|&c| if c < 256 { c as u8 } else { b'?' }).collect(),
    }
}
pub unsafe extern "win64" fn multi_byte_to_wide(cp: u32, _flags: u32, src: *const u8, n: i32, dst: *mut u16, cap: i32) -> i32 {
    // SAFETY: the caller's `n` bytes, or a NUL-terminated string when n is -1.
    let b = unsafe {
        if n < 0 { CStr::from_ptr(src as *const c_char).to_bytes_with_nul() } else { std::slice::from_raw_parts(src, n as usize) }
    };
    let w = decode(cp, b);
    if cap == 0 {
        return w.len() as i32;
    }
    if (cap as usize) < w.len() {
        set_last_error(122);
        return 0;
    }
    // SAFETY: the caller's buffer of `cap` characters.
    unsafe { std::ptr::copy_nonoverlapping(w.as_ptr(), dst, w.len()) };
    w.len() as i32
}
pub unsafe extern "win64" fn wide_to_multi_byte(cp: u32, _f: u32, src: *const u16, n: i32, dst: *mut u8, cap: i32, _d: usize, used: *mut i32) -> i32 {
    // SAFETY: the caller's `n` characters, or a NUL-terminated string when n is -1.
    let w = unsafe {
        if n < 0 { std::slice::from_raw_parts(src, wide_len(src) + 1) } else { std::slice::from_raw_parts(src, n as usize) }
    };
    let b = encode(cp, w);
    if !used.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *used = 0 };
    }
    if cap == 0 {
        return b.len() as i32;
    }
    if (cap as usize) < b.len() {
        set_last_error(122);
        return 0;
    }
    // SAFETY: the caller's buffer of `cap` bytes.
    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), dst, b.len()) };
    b.len() as i32
}
fn wide(p: *const u16, n: i32) -> Vec<u16> {
    // SAFETY: the caller's `n` characters, or NUL-terminated when negative.
    unsafe { std::slice::from_raw_parts(p, if n < 0 { wide_len(p) } else { n as usize }).to_vec() }
}
fn fold(w: &[u16], ignore_case: bool) -> Vec<u16> {
    if !ignore_case {
        return w.to_vec();
    }
    String::from_utf16_lossy(w).to_lowercase().encode_utf16().collect()
}
fn order(a: &[u16], b: &[u16]) -> i32 {
    match a.cmp(b) {
        std::cmp::Ordering::Less => 1,
        std::cmp::Ordering::Equal => 2,
        std::cmp::Ordering::Greater => 3,
    }
}
pub unsafe extern "win64" fn compare_string_ex(_l: usize, flags: u32, a: *const u16, na: i32, b: *const u16, nb: i32, _v: usize, _r: usize, _p: usize) -> i32 {
    let ic = flags & (1 | 0x10 | 0x1000_0000) != 0;
    order(&fold(&wide(a, na), ic), &fold(&wide(b, nb), ic))
}
pub unsafe extern "win64" fn lstrlen_w(s: *const u16) -> i32 {
    if s.is_null() { 0 } else { wide_len(s) as i32 }
}
pub unsafe extern "win64" fn lstrcmp_w(a: *const u16, b: *const u16) -> i32 {
    order(&wide(a, -1), &wide(b, -1)) - 2
}
pub unsafe extern "win64" fn lstrcmpi_w(a: *const u16, b: *const u16) -> i32 {
    order(&fold(&wide(a, -1), true), &fold(&wide(b, -1), true)) - 2
}
pub unsafe extern "win64" fn lc_map_string_ex(_l: usize, flags: u32, src: *const u16, n: i32, dst: *mut u16, cap: i32, _v: usize, _r: usize, _p: usize) -> i32 {
    let s = String::from_utf16_lossy(&wide(src, n));
    let s = if flags & 0x100 != 0 { s.to_lowercase() } else if flags & 0x200 != 0 { s.to_uppercase() } else { s };
    let mut w: Vec<u16> = s.encode_utf16().collect();
    if n < 0 {
        w.push(0);
    }
    if cap == 0 {
        return w.len() as i32;
    }
    let k = w.len().min(cap as usize);
    // SAFETY: the caller's buffer of `cap` characters.
    unsafe { std::ptr::copy_nonoverlapping(w.as_ptr(), dst, k) };
    k as i32
}
/// CT_CTYPE1 flags of a character: upper 1, lower 2, digit 4, space 8, punct 0x10, cntrl 0x20, blank 0x40, xdigit 0x80, alpha 0x100.
pub fn ctype1(c: u16) -> u16 {
    let Some(ch) = char::from_u32(u32::from(c)) else { return 0 };
    let mut f = 0;
    if ch.is_uppercase() {
        f |= 1;
    }
    if ch.is_lowercase() {
        f |= 2;
    }
    if ch.is_ascii_digit() {
        f |= 4;
    }
    if ch.is_whitespace() {
        f |= 8;
    }
    if ch.is_ascii_punctuation() {
        f |= 0x10;
    }
    if ch.is_control() {
        f |= 0x20;
    }
    if ch == ' ' || ch == '\t' {
        f |= 0x40;
    }
    if ch.is_ascii_hexdigit() {
        f |= 0x80;
    }
    if ch.is_alphabetic() {
        f |= 0x100;
    }
    f
}
pub unsafe extern "win64" fn string_type_w(kind: u32, src: *const u16, n: i32, out: *mut u16) -> i32 {
    let w = wide(src, n);
    for (i, &c) in w.iter().enumerate() {
        // SAFETY: the caller's output of as many words.
        unsafe { *out.add(i) = if kind == 1 { ctype1(c) } else { 0 } };
    }
    1
}
pub unsafe extern "win64" fn string_type_ex_w(_l: u32, kind: u32, src: *const u16, n: i32, out: *mut u16) -> i32 {
    // SAFETY: as string_type_w.
    unsafe { string_type_w(kind, src, n, out) }
}
pub unsafe extern "win64" fn cp_info(cp: u32, out: *mut u8) -> i32 {
    // SAFETY: the caller's CPINFO (18 bytes).
    unsafe {
        std::ptr::write_bytes(out, 0, 18);
        *(out as *mut u32) = if cp == 65001 { 4 } else { 1 };
        *out.add(4) = b'?';
    }
    1
}
pub extern "win64" fn locale_name_to_lcid(_n: usize, _f: u32) -> u32 {
    0x409
}
pub unsafe extern "win64" fn locale_info_ex(_name: *const u16, kind: u32, buf: *mut u16, n: i32) -> i32 {
    // LOCALE_RETURN_NUMBER (0x2000_0000) asks for a number in two words.
    if kind & 0x2000_0000 != 0 {
        if n >= 2 {
            // SAFETY: the caller's two words.
            unsafe { *(buf as *mut u32) = 0 };
        }
        return 2;
    }
    let v = match kind & 0xffff {
        0x5c | 0x59 => "en-US", // LOCALE_SNAME, LOCALE_SISO639LANGNAME...
        0x5a => "US",
        0xe => ".",
        0xf => ",",
        _ => "",
    };
    write_wide(buf, n as usize, v) as i32 + i32::from(n != 0)
}
pub unsafe extern "win64" fn user_default_locale_name(buf: *mut u16, n: i32) -> i32 {
    write_wide(buf, n as usize, "en-US") as i32 + 1
}
pub extern "win64" fn user_default_ui_language() -> u16 {
    0x409
}
pub unsafe extern "win64" fn user_default_geo_name(buf: *mut u16, n: i32) -> i32 {
    write_wide(buf, n as usize, "US") as i32 + 1
}
pub unsafe extern "win64" fn date_format_ex(_l: usize, _f: u32, st: *const [u16; 8], _fmt: usize, buf: *mut u16, n: i32, _c: usize) -> i32 {
    // SAFETY: the caller's SYSTEMTIME or null for now.
    let s = if st.is_null() { civil(super::filetime_now()) } else { unsafe { *st } };
    write_wide(buf, n as usize, &format!("{:02}/{:02}/{:04}", s[1], s[3], s[0])) as i32 + 1
}
pub unsafe extern "win64" fn time_format_ex(_l: usize, _f: u32, st: *const [u16; 8], _fmt: usize, buf: *mut u16, n: i32) -> i32 {
    // SAFETY: as above.
    let s = if st.is_null() { civil(super::filetime_now()) } else { unsafe { *st } };
    write_wide(buf, n as usize, &format!("{:02}:{:02}:{:02}", s[4], s[5], s[6])) as i32 + 1
}
pub extern "win64" fn format_message(_f: u32, _s: usize, _id: u32, _l: u32, _b: usize, _n: u32, _a: usize) -> u32 {
    set_last_error(317); // ERROR_MR_MID_NOT_FOUND
    0
}

// ---- WinRT strings: a header of ours (length, then the characters) ----
#[repr(C)]
pub struct HString {
    len: u32,
    reference: u32,
    chars: *const u16,
}
pub unsafe extern "win64" fn create_hstring(src: *const u16, len: u32, out: *mut *mut HString) -> i32 {
    // SAFETY: the caller's characters and out pointer.
    unsafe {
        if len == 0 {
            *out = std::ptr::null_mut();
            return 0;
        }
        let mut v: Vec<u16> = std::slice::from_raw_parts(src, len as usize).to_vec();
        v.push(0);
        let chars = v.leak().as_ptr();
        *out = Box::into_raw(Box::new(HString { len, reference: 0, chars }));
    }
    0
}
pub unsafe extern "win64" fn create_hstring_reference(src: *const u16, len: u32, header: *mut HString, out: *mut *mut HString) -> i32 {
    // SAFETY: the caller's header (HSTRING_HEADER, 24 bytes) and out pointer.
    unsafe {
        *header = HString { len, reference: 1, chars: src };
        *out = if len == 0 { std::ptr::null_mut() } else { header };
    }
    0
}
pub unsafe extern "win64" fn delete_hstring(h: *mut HString) -> i32 {
    // SAFETY: a string of ours; references are not ours to free.
    // SAFETY: a string of ours (or a reference, which is not freed).
    if !h.is_null() && unsafe { (*h).reference } == 0 {
        // SAFETY: as above.
        drop(unsafe { Box::from_raw(h) });
    }
    0
}
pub unsafe extern "win64" fn duplicate_hstring(h: *mut HString, out: *mut *mut HString) -> i32 {
    if h.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *out = std::ptr::null_mut() };
        return 0;
    }
    // SAFETY: a live string.
    unsafe { create_hstring((*h).chars, (*h).len, out) }
}
pub unsafe extern "win64" fn hstring_len(h: *const HString) -> u32 {
    // SAFETY: a live string or null.
    if h.is_null() { 0 } else { unsafe { (*h).len } }
}
pub unsafe extern "win64" fn hstring_buffer(h: *const HString, len: *mut u32) -> *const u16 {
    static EMPTY: u16 = 0;
    // SAFETY: as above, and the caller's out pointer or null.
    unsafe {
        if !len.is_null() {
            *len = hstring_len(h);
        }
        if h.is_null() { &EMPTY } else { (*h).chars }
    }
}
pub unsafe extern "win64" fn hstring_empty(h: *const HString) -> i32 {
    // SAFETY: a live string or null.
    i32::from(unsafe { hstring_len(h) } == 0)
}
pub unsafe extern "win64" fn hstring_has_null(h: *const HString, out: *mut i32) -> i32 {
    // SAFETY: as hstring_buffer.
    unsafe {
        let n = hstring_len(h) as usize;
        let s = if n == 0 { &[][..] } else { std::slice::from_raw_parts((*h).chars, n) };
        *out = i32::from(s.contains(&0));
    }
    0
}
pub unsafe extern "win64" fn compare_hstring_ordinal(a: *const HString, b: *const HString, out: *mut i32) -> i32 {
    // SAFETY: as hstring_buffer.
    unsafe {
        let s = |h: *const HString| {
            let n = hstring_len(h) as usize;
            if n == 0 { Vec::new() } else { std::slice::from_raw_parts((*h).chars, n).to_vec() }
        };
        *out = order(&s(a), &s(b)) - 2;
    }
    0
}

// ---- modules ----
/// Where the game's DLLs are (set by the launcher), and the modules' file paths.
pub static GAME_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
static PATHS: Mutex<Option<HashMap<usize, String>>> = Mutex::new(None);
/// System DLLs we stand in for: a handle each, whose exports are the host functions.
static HOST_DLLS: Mutex<Vec<String>> = Mutex::new(Vec::new());
const HOST_DLL_BASE: usize = 0x7f00_0000_0000;

pub fn note_path(base: usize, path: &str) {
    PATHS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(base, path.into());
}
fn is_host_dll(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("api-ms-win-")
        || n.starts_with("ext-ms-win-")
        || ["kernel32", "kernelbase", "ntdll", "ucrtbase", "user32", "advapi32", "ole32", "combase", "bcrypt", "crypt32", "winhttp", "ws2_32"]
            .iter()
            .any(|d| n.trim_end_matches(".dll") == *d)
}
/// mac: a console DLL the HLE stands in for (`xgameruntime.dll`, which the
/// title's GDK stub loads by name): a pseudo handle, as under Wine.
fn is_console_dll(name: &str) -> bool {
    !is_host_dll(name) && silica_hle::registry().iter().any(|m| m.serves(name))
}
/// A function behind a pseudo handle: the HLE's for a console DLL, else ours.
fn pseudo_export(dll: &str, sym: &str) -> Option<usize> {
    let hle = || {
        silica_hle::registry()
            .iter()
            .filter(|m| m.serves(dll))
            .flat_map(|m| m.exports.iter())
            .find(|e| e.name == sym)
            .map(|e| e.address)
    };
    (!is_host_dll(dll)).then(hle).flatten().or_else(|| super::resolve(dll, sym))
}
fn load_library(name: &str) -> usize {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let file = if file.to_ascii_lowercase().ends_with(".dll") || file.contains('.') { file.to_string() } else { format!("{file}.dll") };
    if let Some(m) = image::by_name(&file) {
        return m.base;
    }
    if is_host_dll(&file) || is_console_dll(&file) {
        let mut h = HOST_DLLS.lock().unwrap_or_else(|e| e.into_inner());
        let i = h.iter().position(|d| d.eq_ignore_ascii_case(&file)).unwrap_or_else(|| {
            h.push(file.clone());
            h.len() - 1
        });
        return HOST_DLL_BASE + 0x1_0000 * (i + 1);
    }
    let Some(dir) = GAME_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        set_last_error(126);
        return 0;
    };
    let path = dir.join(&file);
    match image::load(&path, &file, &|d, s| super::resolve(d, s)) {
        Ok(m) => {
            note_path(m.base, &path.display().to_string());
            image::note_for_gpu(m.base);
            if image::attach(m) {
                m.base
            } else {
                set_last_error(1114); // ERROR_DLL_INIT_FAILED
                0
            }
        }
        Err(_) => {
            set_last_error(126); // ERROR_MOD_NOT_FOUND
            0
        }
    }
}
pub unsafe extern "win64" fn load_library_w(name: *const u16) -> usize {
    load_library(&wide_to_string(name))
}
pub unsafe extern "win64" fn load_library_a(name: *const c_char) -> usize {
    // SAFETY: the caller's name.
    load_library(&unsafe { CStr::from_ptr(name) }.to_string_lossy())
}
pub unsafe extern "win64" fn load_library_ex_w(name: *const u16, _f: usize, _fl: u32) -> usize {
    load_library(&wide_to_string(name))
}
pub unsafe extern "win64" fn load_library_ex_a(name: *const c_char, _f: usize, _fl: u32) -> usize {
    // SAFETY: as above.
    load_library(&unsafe { CStr::from_ptr(name) }.to_string_lossy())
}
pub extern "win64" fn free_library(_h: usize) -> i32 {
    1
}
pub extern "win64" fn disable_thread_library_calls(h: usize) -> i32 {
    match image::modules().find(|m| m.base == h) {
        Some(m) => {
            m.no_thread_calls.store(true, std::sync::atomic::Ordering::Relaxed);
            1
        }
        None => 0,
    }
}
fn module_handle(name: Option<String>) -> usize {
    match name {
        None => image::modules()
            .find(|m| m.name.to_ascii_lowercase().ends_with(".exe"))
            .or_else(|| image::modules().find(|m| !m.name.starts_with("VCRUNTIME")))
            .map_or(0, |m| m.base),
        Some(n) => {
            let file = n.rsplit(['\\', '/']).next().unwrap_or(&n).to_string();
            let file = if file.contains('.') { file } else { format!("{file}.dll") };
            match image::by_name(&file) {
                Some(m) => m.base,
                None if is_host_dll(&file) || is_console_dll(&file) => load_library(&file),
                None => {
                    set_last_error(126);
                    0
                }
            }
        }
    }
}
pub unsafe extern "win64" fn get_module_handle_w(name: *const u16) -> usize {
    module_handle((!name.is_null()).then(|| wide_to_string(name)))
}
pub unsafe extern "win64" fn get_module_handle_a(name: *const c_char) -> usize {
    // SAFETY: the caller's name or null.
    module_handle((!name.is_null()).then(|| unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned()))
}
pub unsafe extern "win64" fn get_module_handle_ex_w(flags: u32, name: *const u16, out: *mut usize) -> i32 {
    // GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS is 4: `name` is an address in the module.
    let h = if flags & 4 != 0 {
        image::module_of(name as usize).map_or(0, |m| m.base)
    } else {
        // SAFETY: as get_module_handle_w.
        unsafe { get_module_handle_w(name) }
    };
    // SAFETY: the caller's out pointer.
    unsafe { *out = h };
    i32::from(h != 0)
}
fn module_path(h: usize) -> String {
    let base = if h == 0 { module_handle(None) } else { h };
    PATHS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|p| p.get(&base).cloned())
        .or_else(|| image::modules().find(|m| m.base == base).map(|m| m.name.clone()))
        .map_or_else(String::new, |p| {
            // The game's own files on its package drive, as on the console
            // (`G:\game_scarlett_master.exe`): the title copies the name into
            // fixed buffers that a long macOS path overran.
            let package = silica_hle::modules::files::drive_root('G');
            match package.as_deref().and_then(|g| std::path::Path::new(&p).strip_prefix(g).ok()) {
                Some(rest) => format!("G:\\{}", rest.display().to_string().replace('/', "\\")),
                None => format!("Z:{}", p.replace('/', "\\")),
            }
        })
}
/// mac: for silica-os's hooks (our own crates' GetModuleHandle,
/// GetProcAddress and GetModuleFileName): a module by name (`""`: the
/// title), a function of one, and a module's file as a macOS path.
pub fn hook_module(name: &str) -> Option<usize> {
    let h = module_handle((!name.is_empty()).then(|| name.to_string()));
    (h != 0).then_some(h)
}
pub fn hook_export(h: usize, sym: &str) -> Option<usize> {
    if sym.starts_with('#') {
        return None;
    }
    if (HOST_DLL_BASE..HOST_DLL_BASE + 0x1_0000_0000).contains(&h) {
        let i = (h - HOST_DLL_BASE) / 0x1_0000 - 1;
        let dll = HOST_DLLS.lock().unwrap_or_else(|e| e.into_inner()).get(i).cloned()?;
        pseudo_export(&dll, sym)
    } else {
        image::modules().find(|m| m.base == h).and_then(|m| m.export(sym))
    }
}
pub fn hook_path(h: usize) -> Option<String> {
    let base = if h == 0 { module_handle(None) } else { h };
    PATHS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|p| p.get(&base).cloned())
}
pub unsafe extern "win64" fn module_file_name_w(h: usize, buf: *mut u16, n: u32) -> u32 {
    let p = module_path(h);
    let k = p.encode_utf16().count().min(n.saturating_sub(1) as usize);
    write_wide(buf, n as usize, &p);
    k as u32
}
pub unsafe extern "win64" fn module_file_name_a(h: usize, buf: *mut u8, n: u32) -> u32 {
    let p = module_path(h);
    let b = p.as_bytes();
    let k = b.len().min(n.saturating_sub(1) as usize);
    if n != 0 {
        // SAFETY: the caller's buffer of `n` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(b.as_ptr(), buf, k);
            *buf.add(k) = 0;
        }
    }
    k as u32
}
pub unsafe extern "win64" fn get_proc_address(h: usize, name: *const c_char) -> usize {
    if (name as usize) < 0x1_0000 {
        set_last_error(127);
        return 0; // by ordinal: none of ours
    }
    // SAFETY: the caller's name.
    let sym = unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned();
    let f = if (HOST_DLL_BASE..HOST_DLL_BASE + 0x1_0000_0000).contains(&h) {
        let i = (h - HOST_DLL_BASE) / 0x1_0000 - 1;
        let dll = HOST_DLLS.lock().unwrap_or_else(|e| e.into_inner()).get(i).cloned().unwrap_or_default();
        crate::map::title_hook(&dll, &sym).or_else(|| pseudo_export(&dll, &sym))
    } else {
        image::modules().find(|m| m.base == h).and_then(|m| m.export(&sym))
    };
    f.unwrap_or_else(|| {
        set_last_error(127); // ERROR_PROC_NOT_FOUND
        0
    })
}
pub extern "win64" fn no_resource(_m: usize, _t: usize, _n: usize, _l: u16) -> usize {
    set_last_error(1813);
    0
}
pub extern "win64" fn load_resource(_m: usize, _r: usize) -> usize {
    0
}

// ---- exceptions and debugging ----
pub extern "win64" fn add_vectored_handler(first: u32, f: usize) -> usize {
    seh::add_vectored(first != 0, f)
}
pub extern "win64" fn remove_vectored_handler(h: usize) -> u32 {
    u32::from(seh::remove_vectored(h))
}
pub extern "win64" fn fail_fast(_r: usize, _c: usize, _f: u32) -> ! {
    eprintln!("silica-mac: RaiseFailFastException from an image");
    std::process::exit(10);
}
pub extern "win64" fn capture_stack_back_trace(_skip: u32, _n: u32, _frames: usize, hash: *mut u32) -> u16 {
    if !hash.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *hash = 0 };
    }
    0
}
pub extern "win64" fn debug_break() {
    eprintln!("silica-mac: DebugBreak from an image (ignored)");
}
pub extern "win64" fn no() -> i32 {
    0
}
pub unsafe extern "win64" fn output_debug_a(s: *const c_char) {
    // SAFETY: the caller's string.
    eprint!("{}", unsafe { CStr::from_ptr(s) }.to_string_lossy());
}
pub unsafe extern "win64" fn output_debug_w(s: *const u16) {
    eprint!("{}", wide_to_string(s));
}

pub fn resolve(sym: &str) -> Option<usize> {
    Some(match sym {
        "GetSystemTime" => system_time as *const () as usize,
        "GetLocalTime" => local_time as *const () as usize,
        "FileTimeToSystemTime" => file_time_to_system_time as *const () as usize,
        "SystemTimeToFileTime" => system_time_to_file_time as *const () as usize,
        "FileTimeToLocalFileTime" => file_time_to_local as *const () as usize,
        "LocalFileTimeToFileTime" => local_to_file_time as *const () as usize,
        "GetSystemTimeAdjustment" => system_time_adjustment as *const () as usize,
        "GetSystemTimePreciseAsFileTime" => precise_file_time as *const () as usize,
        "GetTickCount" => tick_count as *const () as usize,
        "GetNativeSystemInfo" | "GetSystemInfo" => native_system_info as *const () as usize,
        "GetLogicalProcessorInformation" => logical_processor_information as *const () as usize,
        "GetLogicalProcessorInformationEx" => logical_processor_information_ex as *const () as usize,
        "GlobalMemoryStatusEx" => global_memory_status_ex as *const () as usize,
        "GetCommandLineA" => command_line_a as *const () as usize,
        "GetStartupInfoW" => startup_info_w as *const () as usize,
        "GetEnvironmentVariableW" => env_w as *const () as usize,
        "GetEnvironmentVariableA" => env_a as *const () as usize,
        "SetEnvironmentVariableA" => set_env_a as *const () as usize,
        "ExitProcess" => exit_process as *const () as usize,
        "SetProcessPriorityBoost" | "WerRegisterFile" => yes as *const () as usize,
        "FlushProcessWriteBuffers" => flush_process_write_buffers as *const () as usize,
        "GetProcessHeap" => process_heap as *const () as usize,
        "HeapAlloc" => heap_alloc as *const () as usize,
        "HeapFree" => heap_free as *const () as usize,
        "HeapReAlloc" => heap_realloc as *const () as usize,
        "LocalAlloc" => local_alloc as *const () as usize,
        "LocalFree" | "GlobalFree" => local_free as *const () as usize,
        "CoTaskMemAlloc" => task_alloc as *const () as usize,
        "CoTaskMemFree" => task_free as *const () as usize,
        "MultiByteToWideChar" => multi_byte_to_wide as *const () as usize,
        "WideCharToMultiByte" => wide_to_multi_byte as *const () as usize,
        "CompareStringEx" => compare_string_ex as *const () as usize,
        "lstrlenW" => lstrlen_w as *const () as usize,
        "lstrcmpW" => lstrcmp_w as *const () as usize,
        "lstrcmpiW" => lstrcmpi_w as *const () as usize,
        "LCMapStringEx" => lc_map_string_ex as *const () as usize,
        "GetStringTypeW" => string_type_w as *const () as usize,
        "GetStringTypeExW" => string_type_ex_w as *const () as usize,
        "GetCPInfo" => cp_info as *const () as usize,
        "LocaleNameToLCID" => locale_name_to_lcid as *const () as usize,
        "GetLocaleInfoEx" => locale_info_ex as *const () as usize,
        "GetUserDefaultLocaleName" => user_default_locale_name as *const () as usize,
        "GetUserDefaultUILanguage" => user_default_ui_language as *const () as usize,
        "GetUserDefaultGeoName" => user_default_geo_name as *const () as usize,
        "GetDateFormatEx" => date_format_ex as *const () as usize,
        "GetTimeFormatEx" => time_format_ex as *const () as usize,
        "FormatMessageA" | "FormatMessageW" => format_message as *const () as usize,
        "WindowsCreateString" => create_hstring as *const () as usize,
        "WindowsCreateStringReference" => create_hstring_reference as *const () as usize,
        "WindowsDeleteString" => delete_hstring as *const () as usize,
        "WindowsDuplicateString" => duplicate_hstring as *const () as usize,
        "WindowsGetStringLen" => hstring_len as *const () as usize,
        "WindowsGetStringRawBuffer" => hstring_buffer as *const () as usize,
        "WindowsIsStringEmpty" => hstring_empty as *const () as usize,
        "WindowsStringHasEmbeddedNull" => hstring_has_null as *const () as usize,
        "WindowsCompareStringOrdinal" => compare_hstring_ordinal as *const () as usize,
        "LoadLibraryW" => load_library_w as *const () as usize,
        "LoadLibraryA" => load_library_a as *const () as usize,
        "LoadLibraryExW" => load_library_ex_w as *const () as usize,
        "LoadLibraryExA" => load_library_ex_a as *const () as usize,
        "FreeLibrary" => free_library as *const () as usize,
        "DisableThreadLibraryCalls" => disable_thread_library_calls as *const () as usize,
        "GetModuleHandleW" => get_module_handle_w as *const () as usize,
        "GetModuleHandleA" => get_module_handle_a as *const () as usize,
        "GetModuleHandleExW" => get_module_handle_ex_w as *const () as usize,
        "GetModuleFileNameW" => module_file_name_w as *const () as usize,
        "GetModuleFileNameA" => module_file_name_a as *const () as usize,
        "GetProcAddress" => get_proc_address as *const () as usize,
        "FindResourceExW" => no_resource as *const () as usize,
        "LoadResource" => load_resource as *const () as usize,
        "AddVectoredExceptionHandler" => add_vectored_handler as *const () as usize,
        "RemoveVectoredExceptionHandler" => remove_vectored_handler as *const () as usize,
        "RaiseFailFastException" => fail_fast as *const () as usize,
        "RtlCaptureStackBackTrace" => capture_stack_back_trace as *const () as usize,
        "DebugBreak" => debug_break as *const () as usize,
        "IsDebuggerPresent" => no as *const () as usize,
        "OutputDebugStringA" => output_debug_a as *const () as usize,
        "OutputDebugStringW" => output_debug_w as *const () as usize,
        _ => return None,
    })
}
