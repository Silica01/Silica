//! The UCRT's printf and scanf engines, by MSVC's rules, over the Win64
//! `va_list` (a pointer to 8-byte slots; floats as doubles, anything wider
//! than 8 bytes by reference).
//!
//! Narrow and wide formats share one engine: the format is decoded to
//! characters and the output is built as a `String`. A narrow function's
//! characters are its bytes, one each, so UTF-8 passes through unchanged and
//! widths count bytes (`format_narrow`). In the wide functions
//! `%s` and `%c` take wide arguments unless the call asks for ISO behaviour
//! (MSVC's legacy wide specifiers are the default its headers pass).

use super::wide_len;
use std::ffi::{CStr, c_char};

/// A Win64 `va_list`.
pub struct Args(pub *const u64);
impl Args {
    pub fn next(&mut self) -> u64 {
        // SAFETY: the caller's va_list holds as many slots as its format asks for.
        let v = unsafe { self.0.read_unaligned() };
        // SAFETY: as above.
        self.0 = unsafe { self.0.add(1) };
        v
    }
}

/// The options' bit for MSVC's legacy wide specifiers (`%s` wide in wprintf).
pub const LEGACY_WIDE: u64 = 4;

/// One character for each byte.
fn byte_chars(b: &[u8]) -> String {
    b.iter().map(|&b| b as char).collect()
}
/// Narrow text as the engine holds it: decoded in a wide function, its bytes in a narrow one.
fn from_narrow(b: &[u8], wide_fn: bool) -> String {
    if wide_fn { String::from_utf8_lossy(b).into_owned() } else { byte_chars(b) }
}
/// Wide text as the engine holds it: as it is in a wide function, its UTF-8 bytes in a narrow one.
fn from_wide(w: &[u16], wide_fn: bool) -> String {
    let text = String::from_utf16_lossy(w);
    if wide_fn { text } else { byte_chars(text.as_bytes()) }
}
fn narrow(p: u64, wide_fn: bool) -> String {
    if p == 0 {
        return "(null)".into();
    }
    // SAFETY: a NUL-terminated string the format asked for.
    from_narrow(unsafe { CStr::from_ptr(p as *const c_char) }.to_bytes(), wide_fn)
}
fn wide(p: u64, wide_fn: bool) -> String {
    if p == 0 {
        return "(null)".into();
    }
    let p = p as *const u16;
    // SAFETY: as above, NUL-terminated UTF-16.
    from_wide(unsafe { std::slice::from_raw_parts(p, wide_len(p)) }, wide_fn)
}

#[derive(Default)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    alt: bool,
    zero: bool,
    width: Option<usize>,
    precision: Option<usize>,
    /// 1 hh, 2 h, 4 default, 8 l/ll/I64/z/j/t (Windows `long` is 4 bytes: `l` is 4 for integers).
    size: u8,
    /// `l`/`w` on a string or character: wide; `h`: narrow.
    wide: Option<bool>,
}

fn pad(s: &mut String, body: String, spec: &Spec, numeric_zero: bool) {
    let w = spec.width.unwrap_or(0);
    let n = body.chars().count();
    if n >= w {
        s.push_str(&body);
    } else if spec.left {
        s.push_str(&body);
        s.extend(std::iter::repeat_n(' ', w - n));
    } else if numeric_zero && spec.zero {
        // Zeros go after the sign or prefix.
        let split = body
            .char_indices()
            .find(|&(i, c)| !(c == '-' || c == '+' || c == ' ' || (i <= 1 && (c == 'x' || c == 'X') && body.starts_with('0'))))
            .map_or(0, |(i, _)| i);
        let (head, tail) = body.split_at(if body.starts_with("0x") || body.starts_with("0X") { 2 } else { split });
        s.push_str(head);
        s.extend(std::iter::repeat_n('0', w - n));
        s.push_str(tail);
    } else {
        s.extend(std::iter::repeat_n(' ', w - n));
        s.push_str(&body);
    }
}

/// C's `%e` digits: at least two exponent digits.
fn exp_form(v: f64, prec: usize, upper: bool) -> String {
    let s = format!("{v:.prec$e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = e.parse().unwrap_or(0);
    let r = format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    if upper { r.to_uppercase() } else { r }
}
fn general_form(v: f64, prec: usize, alt: bool, upper: bool) -> String {
    let p = if prec == 0 { 1 } else { prec };
    if v == 0.0 {
        return if alt { format!("{:.*}", p - 1, 0.0) } else { "0".into() };
    }
    let x = v.abs().log10().floor() as i32;
    let mut r = if x < -4 || x >= p as i32 { exp_form(v, p - 1, upper) } else { format!("{v:.*}", (p as i32 - 1 - x).max(0) as usize) };
    if !alt {
        let (mant, exp) = match r.find(['e', 'E']) {
            Some(i) => (r[..i].to_string(), r[i..].to_string()),
            None => (r.clone(), String::new()),
        };
        let mant = if mant.contains('.') { mant.trim_end_matches('0').trim_end_matches('.').to_string() } else { mant };
        r = mant + &exp;
    }
    r
}
fn hex_float(v: f64, prec: Option<usize>, upper: bool) -> String {
    if v == 0.0 {
        return if upper { "0X0P+0".into() } else { "0x0p+0".into() };
    }
    let bits = v.abs().to_bits();
    let (mut exp, mut mant) = (((bits >> 52) & 0x7ff) as i64, bits & ((1 << 52) - 1));
    let lead = if exp == 0 { 0 } else { 1 };
    if exp == 0 {
        exp = 1;
    }
    let mut digits = format!("{mant:013x}");
    if let Some(p) = prec {
        if p < 13 {
            let shift = 4 * (13 - p);
            mant = (mant + (1 << (shift - 1))) >> shift;
            digits = if p == 0 { String::new() } else { format!("{mant:0p$x}") };
        }
    } else {
        digits = digits.trim_end_matches('0').to_string();
    }
    let r = format!("0x{lead}{}{}p{:+}", if digits.is_empty() { "" } else { "." }, digits, exp - 1023);
    if upper { r.to_uppercase() } else { r }
}

/// Formats `fmt` with `args`. `wide_fn`: called from a wide function; `options`: the UCRT's.
pub fn format(fmt: &[char], args: &mut Args, wide_fn: bool, options: u64) -> String {
    let mut out = String::new();
    let mut i = 0;
    let legacy = options & LEGACY_WIDE != 0;
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut s = Spec { size: 4, ..Spec::default() };
        while i < fmt.len() {
            match fmt[i] {
                '-' => s.left = true,
                '+' => s.plus = true,
                ' ' => s.space = true,
                '#' => s.alt = true,
                '0' => s.zero = true,
                _ => break,
            }
            i += 1;
        }
        let number = |i: &mut usize, args: &mut Args| -> Option<usize> {
            if *i < fmt.len() && fmt[*i] == '*' {
                *i += 1;
                return Some(args.next() as i32 as isize as usize);
            }
            let start = *i;
            while *i < fmt.len() && fmt[*i].is_ascii_digit() {
                *i += 1;
            }
            (*i > start).then(|| fmt[start..*i].iter().collect::<String>().parse().unwrap_or(0))
        };
        s.width = number(&mut i, args);
        if let Some(w) = s.width
            && (w as isize) < 0
        {
            s.left = true;
            s.width = Some((w as isize).unsigned_abs());
        }
        if i < fmt.len() && fmt[i] == '.' {
            i += 1;
            s.precision = Some(number(&mut i, args).unwrap_or(0));
            if s.precision.is_some_and(|p| (p as isize) < 0) {
                s.precision = None;
            }
        }
        // Length modifiers.
        loop {
            let rest: String = fmt[i..fmt.len().min(i + 3)].iter().collect();
            if rest.starts_with("I64") {
                s.size = 8;
                i += 3;
            } else if rest.starts_with("I32") {
                s.size = 4;
                i += 3;
            } else if i < fmt.len() {
                match fmt[i] {
                    'h' => {
                        s.size = if s.size == 2 { 1 } else { 2 };
                        s.wide = Some(false);
                    }
                    'l' => {
                        if s.wide == Some(true) {
                            s.size = 8; // ll
                        }
                        s.wide = Some(true);
                    }
                    'w' => s.wide = Some(true),
                    'L' | 'q' | 'j' | 'z' | 't' | 'I' => {
                        if fmt[i] != 'L' {
                            s.size = 8;
                        }
                    }
                    _ => break,
                }
                i += 1;
            } else {
                break;
            }
        }
        if i >= fmt.len() {
            break;
        }
        let conv = fmt[i];
        i += 1;
        match conv {
            '%' => out.push('%'),
            'd' | 'i' | 'u' | 'o' | 'x' | 'X' => {
                let raw = args.next();
                let signed = matches!(conv, 'd' | 'i');
                let (neg, mag) = match (signed, s.size) {
                    (true, 1) => ((raw as i8) < 0, (raw as i8).unsigned_abs() as u64),
                    (true, 2) => ((raw as i16) < 0, (raw as i16).unsigned_abs() as u64),
                    (true, 4) => ((raw as i32) < 0, (raw as i32).unsigned_abs() as u64),
                    (true, _) => ((raw as i64) < 0, (raw as i64).unsigned_abs()),
                    (false, 1) => (false, raw as u8 as u64),
                    (false, 2) => (false, raw as u16 as u64),
                    (false, 4) => (false, raw as u32 as u64),
                    (false, _) => (false, raw),
                };
                let mut digits = match conv {
                    'o' => format!("{mag:o}"),
                    'x' => format!("{mag:x}"),
                    'X' => format!("{mag:X}"),
                    _ => mag.to_string(),
                };
                if let Some(p) = s.precision {
                    if p == 0 && mag == 0 {
                        digits.clear();
                    } else if digits.len() < p {
                        digits = "0".repeat(p - digits.len()) + &digits;
                    }
                }
                let prefix = if s.alt && mag != 0 {
                    match conv {
                        'x' => "0x",
                        'X' => "0X",
                        'o' if !digits.starts_with('0') => "0",
                        _ => "",
                    }
                } else {
                    ""
                };
                let sign = if neg { "-" } else if signed && s.plus { "+" } else if signed && s.space { " " } else { "" };
                let zero_ok = s.precision.is_none();
                pad(&mut out, format!("{sign}{prefix}{digits}"), &s, zero_ok);
            }
            'p' => {
                let v = args.next();
                pad(&mut out, format!("{v:016X}"), &s, false);
            }
            'c' | 'C' => {
                let v = args.next();
                let is_wide = match s.wide {
                    Some(w) => w,
                    None => (conv == 'c') == (wide_fn && legacy),
                };
                let text = if is_wide { from_wide(&[v as u16], wide_fn) } else { (v as u8 as char).to_string() };
                pad(&mut out, text, &s, false);
            }
            's' | 'S' => {
                let v = args.next();
                let is_wide = match s.wide {
                    Some(w) => w,
                    None => (conv == 's') == (wide_fn && legacy),
                };
                let mut text = if is_wide { wide(v, wide_fn) } else { narrow(v, wide_fn) };
                if let Some(p) = s.precision {
                    text = text.chars().take(p).collect();
                }
                pad(&mut out, text, &s, false);
            }
            'Z' => {
                // ANSI_STRING / UNICODE_STRING: Length, MaximumLength, Buffer.
                let v = args.next();
                let text = if v == 0 {
                    "(null)".into()
                } else {
                    // SAFETY: the counted string the format asked for.
                    unsafe {
                        let len = *(v as *const u16) as usize;
                        let buf = *((v + 8) as *const u64);
                        if s.wide == Some(true) {
                            from_wide(std::slice::from_raw_parts(buf as *const u16, len / 2), wide_fn)
                        } else {
                            from_narrow(std::slice::from_raw_parts(buf as *const u8, len), wide_fn)
                        }
                    }
                };
                pad(&mut out, text, &s, false);
            }
            'f' | 'F' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A' => {
                let v = f64::from_bits(args.next());
                let p = s.precision.unwrap_or(6);
                let upper = conv.is_ascii_uppercase();
                let body = if v.is_nan() {
                    if upper { "NAN".into() } else { "nan".into() }
                } else if v.is_infinite() {
                    let b = if upper { "INF" } else { "inf" };
                    if v < 0.0 { format!("-{b}") } else { b.into() }
                } else {
                    match conv {
                        'f' | 'F' => {
                            let r = format!("{v:.p$}");
                            if s.alt && p == 0 { r + "." } else { r }
                        }
                        'e' | 'E' => exp_form(v, p, upper),
                        'g' | 'G' => general_form(v, p, s.alt, upper),
                        _ => hex_float(v, s.precision, upper),
                    }
                };
                let body = if body.starts_with('-') || v.is_nan() {
                    body
                } else if s.plus {
                    format!("+{body}")
                } else if s.space {
                    format!(" {body}")
                } else {
                    body
                };
                let finite = v.is_finite();
                pad(&mut out, body, &s, finite);
            }
            'n' => {
                let p = args.next();
                if p != 0 {
                    // SAFETY: the caller's int pointer (MSVC refuses %n unless enabled; we store).
                    unsafe { *(p as *mut i32) = out.chars().count() as i32 };
                }
            }
            other => {
                out.push('%');
                out.push(other);
            }
        }
    }
    out
}

/// A narrow function's output, in bytes.
pub fn format_narrow(fmt: *const c_char, args: &mut Args, options: u64) -> Vec<u8> {
    format(&chars_narrow(fmt), args, false, options).chars().map(|c| c as u8).collect()
}

/// One character for each byte, as `format` and `scan` take narrow text.
pub fn chars_narrow(p: *const c_char) -> Vec<char> {
    if p.is_null() {
        return Vec::new();
    }
    // SAFETY: the caller's NUL-terminated format.
    unsafe { CStr::from_ptr(p) }.to_bytes().iter().map(|&b| b as char).collect()
}
pub fn chars_wide(p: *const u16) -> Vec<char> {
    if p.is_null() {
        return Vec::new();
    }
    // SAFETY: as above.
    char::decode_utf16(unsafe { std::slice::from_raw_parts(p, wide_len(p)) }.iter().copied())
        .map(|c| c.unwrap_or('\u{fffd}'))
        .collect()
}

// ---- scanf ----
/// Scans `input` by `fmt`, storing through the pointers in `args`; the
/// number of fields stored, or -1 when the input ended before the first.
pub fn scan(input: &[char], fmt: &[char], args: &mut Args, wide_fn: bool) -> i32 {
    let (mut i, mut k, mut stored) = (0, 0, 0);
    let skip_ws = |k: &mut usize| {
        while *k < input.len() && input[*k].is_whitespace() {
            *k += 1;
        }
    };
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if c.is_whitespace() {
            skip_ws(&mut k);
            continue;
        }
        if c != '%' {
            if k < input.len() && input[k] == c {
                k += 1;
                continue;
            }
            break;
        }
        let suppress = i < fmt.len() && fmt[i] == '*';
        if suppress {
            i += 1;
        }
        let ws = i;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            i += 1;
        }
        let width: Option<usize> = (i > ws).then(|| fmt[ws..i].iter().collect::<String>().parse().unwrap_or(0));
        let mut size = 4u8;
        let mut wide: Option<bool> = None;
        loop {
            let rest: String = fmt[i..fmt.len().min(i + 3)].iter().collect();
            if rest.starts_with("I64") {
                size = 8;
                i += 3;
                continue;
            }
            match fmt.get(i) {
                Some('h') => {
                    size = if size == 2 { 1 } else { 2 };
                    wide = Some(false);
                }
                Some('l') => {
                    if wide == Some(true) {
                        size = 8;
                    }
                    size = size.max(if wide == Some(true) { 8 } else { 4 });
                    wide = Some(true);
                }
                Some('L') | Some('z') | Some('j') | Some('t') => size = 8,
                Some('w') => wide = Some(true),
                _ => break,
            }
            i += 1;
        }
        let Some(&conv) = fmt.get(i) else { break };
        i += 1;
        if conv == '%' {
            skip_ws(&mut k);
            if input.get(k) == Some(&'%') {
                k += 1;
                continue;
            }
            break;
        }
        if conv == 'n' {
            if !suppress {
                let p = args.next();
                // SAFETY: the caller's int pointer.
                unsafe { *(p as *mut i32) = k as i32 };
            }
            continue;
        }
        if !matches!(conv, 'c' | '[') {
            skip_ws(&mut k);
        }
        if k >= input.len() {
            return if stored == 0 { -1 } else { stored };
        }
        let limit = |k: usize| width.map_or(input.len(), |w| (k + w).min(input.len()));
        // `%p`: a pointer in hex, as MSVC's printf writes it (16 digits, no 0x).
        if conv == 'p' {
            size = 8;
        }
        match conv {
            'd' | 'i' | 'u' | 'x' | 'X' | 'o' | 'p' => {
                let end = limit(k);
                let mut j = k;
                let neg = input[j] == '-';
                if matches!(input[j], '-' | '+') {
                    j += 1;
                }
                let mut radix = match conv {
                    'x' | 'X' | 'p' => 16,
                    'o' => 8,
                    _ => 10,
                };
                if (conv == 'i' || radix == 16) && j + 1 < end && input[j] == '0' && matches!(input[j + 1], 'x' | 'X') {
                    radix = 16;
                    j += 2;
                } else if conv == 'i' && j < end && input[j] == '0' {
                    radix = 8;
                }
                let start = j;
                while j < end && input[j].is_digit(radix) {
                    j += 1;
                }
                if j == start {
                    break;
                }
                let digits: String = input[start..j].iter().collect();
                let v = u64::from_str_radix(&digits, radix).unwrap_or(u64::MAX);
                let v = if neg { v.wrapping_neg() } else { v };
                k = j;
                if !suppress {
                    let p = args.next();
                    // SAFETY: the caller's pointer of the size the length modifier says.
                    unsafe {
                        match size {
                            1 => *(p as *mut u8) = v as u8,
                            2 => *(p as *mut u16) = v as u16,
                            4 => *(p as *mut u32) = v as u32,
                            _ => *(p as *mut u64) = v,
                        }
                    }
                    stored += 1;
                }
            }
            'f' | 'e' | 'g' | 'E' | 'G' | 'a' => {
                let end = limit(k);
                let mut j = k;
                if j < end && matches!(input[j], '-' | '+') {
                    j += 1;
                }
                while j < end && (input[j].is_ascii_digit() || input[j] == '.') {
                    j += 1;
                }
                if j < end && matches!(input[j], 'e' | 'E') {
                    let mut e = j + 1;
                    if e < end && matches!(input[e], '-' | '+') {
                        e += 1;
                    }
                    if e < end && input[e].is_ascii_digit() {
                        while e < end && input[e].is_ascii_digit() {
                            e += 1;
                        }
                        j = e;
                    }
                }
                let text: String = input[k..j].iter().collect();
                let Ok(v) = text.parse::<f64>() else { break };
                k = j;
                if !suppress {
                    let p = args.next();
                    // SAFETY: a float or a double pointer.
                    unsafe {
                        if size == 8 { *(p as *mut f64) = v } else { *(p as *mut f32) = v as f32 }
                    }
                    stored += 1;
                }
            }
            's' | 'S' | 'c' | 'C' | '[' => {
                let is_wide = wide.unwrap_or((matches!(conv, 's' | 'c' | '[')) == wide_fn);
                let (set, negate) = if conv == '[' {
                    let neg = fmt.get(i) == Some(&'^');
                    if neg {
                        i += 1;
                    }
                    let start = i;
                    if fmt.get(i) == Some(&']') {
                        i += 1;
                    }
                    while i < fmt.len() && fmt[i] != ']' {
                        i += 1;
                    }
                    let set: Vec<char> = fmt[start..i].to_vec();
                    i += 1;
                    (set, neg)
                } else {
                    (Vec::new(), false)
                };
                let end = if matches!(conv, 'c' | 'C') { (k + width.unwrap_or(1)).min(input.len()) } else { limit(k) };
                let mut j = k;
                while j < end {
                    let ch = input[j];
                    let ok = match conv {
                        's' | 'S' => !ch.is_whitespace(),
                        '[' => set.contains(&ch) != negate,
                        _ => true,
                    };
                    if !ok {
                        break;
                    }
                    j += 1;
                }
                if j == k {
                    break;
                }
                if !suppress {
                    let p = args.next();
                    // MSVC's secure variants pass a size after each buffer; the plain ones do not.
                    let text = &input[k..j];
                    let terminate = !matches!(conv, 'c' | 'C');
                    // SAFETY: the caller's buffer, large enough by the format's contract.
                    unsafe {
                        if is_wide {
                            let mut w: Vec<u16> = text.iter().collect::<String>().encode_utf16().collect();
                            if terminate {
                                w.push(0);
                            }
                            std::ptr::copy_nonoverlapping(w.as_ptr(), p as *mut u16, w.len());
                        } else {
                            let mut b: Vec<u8> = text.iter().map(|&c| c as u32 as u8).collect();
                            if terminate {
                                b.push(0);
                            }
                            std::ptr::copy_nonoverlapping(b.as_ptr(), p as *mut u8, b.len());
                        }
                    }
                    stored += 1;
                }
                k = j;
            }
            _ => break,
        }
    }
    stored
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(fmt: &str, args: &[u64]) -> String {
        let chars: Vec<char> = fmt.chars().collect();
        format(&chars, &mut Args(args.as_ptr()), false, 0)
    }

    #[test]
    fn integers_and_flags() {
        assert_eq!(f("%d|%5d|%-5d|%05d|%+d", &[42, (-7i64) as u64, 3, 42, 9]), "42|   -7|3    |00042|+9");
        assert_eq!(f("%x %X %#x %o %#o", &[255, 255, 255, 8, 8]), "ff FF 0xff 10 010");
        assert_eq!(f("%u %d", &[u64::from(u32::MAX), u64::from(u32::MAX)]), "4294967295 -1");
        assert_eq!(f("%I64d %lld %zu", &[(-5i64) as u64, 1 << 40, 7]), "-5 1099511627776 7");
        assert_eq!(f("%.3d|%.0d|%hhd", &[5, 0, 0x1ff]), "005||-1");
        assert_eq!(f("%*d|%-*d|", &[4, 1, 3, 2]), "   1|2  |");
    }

    #[test]
    fn floats() {
        let b = |v: f64| v.to_bits();
        assert_eq!(f("%f %.2f %8.3f", &[b(1.5), b(3.14159), b(-2.5)]), "1.500000 3.14   -2.500");
        assert_eq!(f("%e %.2E", &[b(12345.678), b(0.000123)]), "1.234568e+04 1.23E-04");
        assert_eq!(f("%g %g %g %g", &[b(100000.0), b(1000000.0), b(0.0001), b(0.5)]), "100000 1e+06 0.0001 0.5");
        assert_eq!(f("%a", &[b(1.0)]), "0x1p+0");
        assert_eq!(f("%f %F", &[b(f64::INFINITY), b(f64::NAN)]), "inf NAN");
        assert_eq!(f("%010.3f|%+.1f", &[b(-3.25), b(2.0)]), "-00003.250|+2.0");
    }

    #[test]
    fn strings_and_chars() {
        let s = c"hello";
        let w: Vec<u16> = "wide\0".encode_utf16().collect();
        assert_eq!(f("[%s][%8s][%-8s][%.3s]", &[s.as_ptr() as u64; 4]), "[hello][   hello][hello   ][hel]");
        assert_eq!(f("%c%c %ls %S", &[b'o' as u64, b'k' as u64, w.as_ptr() as u64, w.as_ptr() as u64]), "ok wide wide");
        assert_eq!(f("100%%", &[]), "100%");
    }

    #[test]
    fn wide_functions_take_wide_strings_with_the_legacy_flag() {
        let w: Vec<u16> = "abc\0".encode_utf16().collect();
        let chars: Vec<char> = "%s".chars().collect();
        assert_eq!(format(&chars, &mut Args([w.as_ptr() as u64].as_ptr()), true, LEGACY_WIDE), "abc");
    }

    #[test]
    fn scanning() {
        let (mut a, mut b, mut x) = (0i32, 0u32, 0f32);
        let mut s = [0u8; 16];
        let args = [(&raw mut a) as u64, (&raw mut b) as u64, (&raw mut x) as u64, s.as_mut_ptr() as u64];
        let input: Vec<char> = "  -12 0x1f 2.5e1 word rest".chars().collect();
        let fmt: Vec<char> = "%d %x %f %s".chars().collect();
        assert_eq!(scan(&input, &fmt, &mut Args(args.as_ptr()), false), 4);
        assert_eq!((a, b, x), (-12, 31, 25.0));
        assert_eq!(&s[..5], b"word\0");
        let input: Vec<char> = "".chars().collect();
        assert_eq!(scan(&input, &fmt, &mut Args(args.as_ptr()), false), -1);
        let mut c = [0u8; 8];
        let args = [c.as_mut_ptr() as u64];
        let input: Vec<char> = "abc,def".chars().collect();
        let fmt: Vec<char> = "%[^,]".chars().collect();
        assert_eq!(scan(&input, &fmt, &mut Args(args.as_ptr()), false), 1);
        assert_eq!(&c[..4], b"abc\0");
        // `%p` reads back what MSVC's printf writes (the title names memory streams so).
        let mut q = 0u64;
        let args = [(&raw mut q) as u64];
        let input: Vec<char> = "memory:$00006FFF078D57E0,992".chars().collect();
        let fmt: Vec<char> = "memory:$%p".chars().collect();
        assert_eq!(scan(&input, &fmt, &mut Args(args.as_ptr()), false), 1);
        assert_eq!(q, 0x6fff_078d_57e0);
    }
}
