//! Turns sources whose functions for the title are `extern "system"` (the tree's) or `extern "win64"` (the launcher's)
//! into ones an ARM64 process can use with x86-64 code:
//!
//! - `extern "system" fn f(a: A) -> R {` gets `::silica_cross::host_fn!(f(A) -> R);` as its first statement,
//! - a generic one goes to the section of the functions with integer arguments alone, which need no adapter of their own,
//! - the type `unsafe extern "system" fn(A) -> R` becomes `::silica_cross::TitleFn<(A,), R>`, which is called the same way.
//!
//! `extern "system" /* host */` is the Mac's side, and `extern "system" /* ours */` a pointer that only ever holds one of our
//! functions (a method table), or a function only we call: both stay. Where one type is for functions of both sides, it is
//! the title's, and two marks say what becomes what: `f /* ours */` is one of our functions as such a pointer,
//! `f as usize /* title */` is such a pointer's address.

/// `s` with the insides of comments, texts and characters as spaces, at the same places. An ABI's name stays.
pub fn mask(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = b.to_vec();
    let mut blank = |from: usize, to: usize| {
        for c in &mut out[from..to.min(b.len())] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    let find = |from: usize, what: &str| s.as_bytes()[from..].windows(what.len()).position(|w| w == what.as_bytes()).map_or(b.len(), |i| from + i);
    let mut i = 0;
    while i < b.len() {
        let word_before = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        if b[i..].starts_with(b"//") {
            let end = find(i, "\n");
            blank(i, end);
            i = end;
        } else if b[i..].starts_with(b"/*") {
            let (from, mut depth) = (i, 1);
            i += 2;
            while depth > 0 && i < b.len() {
                match &b[i..(i + 2).min(b.len())] {
                    b"/*" => (depth, i) = (depth + 1, i + 2),
                    b"*/" => (depth, i) = (depth - 1, i + 2),
                    _ => i += 1,
                }
            }
            blank(from, i);
        } else if !word_before && matches!(b[i], b'r' | b'b') && raw_hashes(&b[i..]).is_some() {
            let (start, hashes) = raw_hashes(&b[i..]).unwrap();
            let end = find(i + start, &format!("\"{}", "#".repeat(hashes)));
            blank(i + start, end);
            i = end + 1 + hashes;
        } else if b[i] == b'"' {
            let from = i + 1;
            i = from;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            if !b[..from - 1].ends_with(b"extern ") {
                blank(from, i);
            }
            i += 1;
        } else if b[i] == b'\'' {
            // A character, not a lifetime.
            let end = match b.get(i + 1) {
                Some(b'\\') => find(i + 3, "'"),
                Some(c) => i + 1 + if *c < 0x80 { 1 } else { s[i + 1..].chars().next().unwrap().len_utf8() },
                None => b.len(),
            };
            if b.get(end) == Some(&b'\'') {
                blank(i + 1, end);
                i = end + 1;
            } else {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    // Only whole characters were replaced.
    String::from_utf8(out).unwrap()
}

/// Of a raw text at the start of `b`: where its inside begins, and its number of `#`.
fn raw_hashes(b: &[u8]) -> Option<(usize, usize)> {
    let r = usize::from(b[0] == b'b');
    if b.get(r) != Some(&b'r') {
        return None;
    }
    let hashes = b[r + 1..].iter().take_while(|&&c| c == b'#').count();
    (b.get(r + 1 + hashes) == Some(&b'"')).then_some((r + 2 + hashes, hashes))
}

/// Where the bracket at the start of masked `s` closes.
pub fn closing(s: &str) -> usize {
    let mut depth = 0;
    let b = s.as_bytes();
    for (i, c) in b.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b'>' if i > 0 && matches!(b[i - 1], b'-' | b'=') => {}
            b')' | b']' | b'}' | b'>' => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    panic!("a bracket is left open: {}", &s[..s.len().min(80)]);
}

/// Masked arguments, apart at the commas outside brackets.
fn split(s: &str) -> Vec<&str> {
    let (mut all, mut depth, mut from) = (Vec::new(), 0, 0);
    let b = s.as_bytes();
    for (i, c) in b.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b'>' if i > 0 && b[i - 1] == b'-' => {}
            b')' | b']' | b'}' | b'>' => depth -= 1,
            b',' if depth == 0 => {
                all.push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    all.push(&s[from..]);
    all.into_iter().map(str::trim).filter(|a| !a.is_empty()).collect()
}

/// The type of `name: Type`, or all of it when there is no name.
fn type_of(argument: &str) -> &str {
    let b = argument.as_bytes();
    for i in 0..b.len() {
        match b[i] {
            b'(' | b'<' | b'[' => break,
            b':' if b.get(i + 1) == Some(&b':') || i > 0 && b[i - 1] == b':' => break,
            b':' => return argument[i + 1..].trim(),
            _ => {}
        }
    }
    argument
}

/// An attribute in front of an argument, off.
fn bare(mut argument: &str) -> &str {
    while let Some(rest) = argument.strip_prefix('#') {
        argument = rest[closing(rest) + 1..].trim_start();
    }
    argument
}

/// The type of an argument of a title's function: a reference as a pointer, as the type outlives every lifetime.
fn pointer(t: &str) -> String {
    let Some(rest) = t.strip_prefix('&') else { return t.to_string() };
    let mut rest = rest.trim_start();
    if rest.starts_with('\'') {
        rest = rest[1..].trim_start_matches(|c: char| c.is_alphanumeric() || c == '_').trim_start();
    }
    match rest.strip_prefix("mut ") {
        Some(t) => format!("*mut {t}"),
        None => format!("*const {rest}"),
    }
}

/// What a conversion did.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub functions: usize,
    pub generic: usize,
    pub types: usize,
}

/// `s` converted; `abi` is the name its functions for the title have: `system` or `win64`.
pub fn convert(s: &str, abi: &str) -> (String, Count) {
    let mut count = Count::default();
    let s = &marks(&types(s, abi, &mut count));
    let m = mask(s);
    let abis = [format!("extern \"{abi}\" fn "), format!("extern \"{abi}-unwind\" fn "), "extern \"C\" /* title */ fn ".to_string()];
    let mut inserts: Vec<(usize, String)> = Vec::new();
    let mut from = 0;
    while let Some((at, start)) =
        abis.iter().filter_map(|a| find_code(s, &m, a, from).map(|i| (i + a.len(), i))).min_by_key(|x| x.1)
    {
        from = at;
        let name_end = at + m[at..].find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).unwrap();
        let name = &s[at..name_end];
        let generic = m[name_end..].starts_with('<');
        let open = if generic { name_end + closing(&m[name_end..]) + 1 } else { name_end };
        let open = open + m[open..].find('(').unwrap();
        let close = open + closing(&m[open..]);
        let body = close + m[close..].find(['{', ';']).unwrap();
        if m.as_bytes()[body] == b';' {
            continue; // Only named here.
        }
        if generic {
            let line = m[..start].rfind('\n').map_or(0, |i| i + 1);
            let line = line + m[line..].find(|c: char| !c.is_whitespace()).unwrap();
            inserts.push((line, "#[unsafe(link_section = \"__TEXT,__silica_any,regular,pure_instructions\")]\n".into()));
            count.generic += 1;
            continue;
        }
        let result = m[close + 1..body].split(" where ").next().unwrap().trim();
        let list: Vec<String> = split(&m[open + 1..close])
            .into_iter()
            .map(|a| {
                let a = bare(a);
                // In a macro: `$($a: $t),*`.
                match a.strip_prefix("$(") {
                    Some(inner) => {
                        let end = closing(&a[1..]);
                        format!("$({}){}", type_of(&inner[..end - 1]), &a[end + 2..])
                    }
                    None => type_of(a).split_whitespace().collect::<Vec<_>>().join(" "),
                }
            })
            .collect();
        let result = result.split_whitespace().collect::<Vec<_>>().join(" ");
        // An argument may have the function's name.
        let hidden = split(&m[open + 1..close]).iter().any(|a| bare(a).split(':').next().unwrap().trim_start_matches("mut ").trim() == name);
        let name = if hidden { format!("self::{name}") } else { name.to_string() };
        // A small function would be made anew in every unit that names it, each copy with an address of its own, and only
        // one of them has the adapter.
        inserts.push((prefix(s, start), "#[inline(never)] ".into()));
        inserts.push((body + 1, format!(" ::silica_cross::host_fn!({name}({}) {result});", list.join(", "))));
        count.functions += 1;
    }
    let mut out = String::with_capacity(s.len() + 64 * inserts.len());
    let mut last = 0;
    for (i, text) in inserts {
        out.push_str(&s[last..i]);
        out.push_str(&text);
        last = i;
    }
    (out + &s[last..], count)
}

/// Where the item of the function whose ABI is named at `at` begins, behind its attributes.
fn prefix(s: &str, at: usize) -> usize {
    let mut at = at;
    loop {
        let before = s[..at].trim_end_matches(' ');
        match ["unsafe", "const", "pub"].iter().find_map(|w| before.strip_suffix(w)) {
            Some(rest) if !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_') => at = rest.len(),
            _ if before.ends_with(')') => match before.rfind("pub(") {
                Some(i) if !before[i..before.len() - 1].contains([')', '{', ';', '\n']) => at = i,
                _ => return at,
            },
            _ => return at,
        }
    }
}

/// `f /* ours */` and `f as usize /* title */`.
fn marks(s: &str) -> String {
    let name = |s: &str| s.len() - s.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == ':').len();
    let mut out = s.to_string();
    for (mark, before, after) in [(" /* ours */", "::silica_cross::ours(", " as *const ())"), (" as usize /* title */", "", ".address()")] {
        let mut from = 0;
        while let Some(i) = out[from..].find(mark).map(|i| from + i) {
            if out[..i].ends_with('"') {
                from = i + mark.len(); // Behind an ABI's name.
                continue;
            }
            let n = name(&out[..i]);
            assert!(n > 0, "a mark behind no name: {}", &out[i.saturating_sub(40)..i]);
            out.replace_range(i..i + mark.len(), after);
            out.insert_str(i - n, before);
        }
    }
    out
}

/// The next place of `what` that is code. The mask has an ABI's name but no comment, so `what` is sought in `s`.
fn find_code(s: &str, m: &str, what: &str, mut from: usize) -> Option<usize> {
    while let Some(i) = s[from..].find(what) {
        if m[from + i..].starts_with("extern") {
            return Some(from + i);
        }
        from += i + what.len();
    }
    None
}

/// `[unsafe ]extern "<abi>" fn(A, B) -> R` (a type) to `::silica_cross::TitleFn<(A, B,), R>`.
fn types(s: &str, abi: &str, count: &mut Count) -> String {
    let m = mask(s);
    let kinds = [format!("extern \"{abi}\" fn("), format!("extern \"{abi}-unwind\" fn("), "extern \"C\" /* title */ fn(".to_string()];
    let mut out = String::new();
    let mut last = 0;
    while let Some((i, length)) = kinds.iter().filter_map(|k| find_code(s, &m, k, last).map(|i| (i, k.len()))).min() {
        let open = i + length - 1;
        let close = open + closing(&m[open..]);
        let after = &m[close + 1..];
        let gap = after.len() - after.trim_start().len();
        let (result, end) = match after[gap..].strip_prefix("->") {
            Some(r) => {
                let to = end_of_type(r);
                (types(r[..to].trim(), abi, count), close + 1 + gap + 2 + to)
            }
            None => ("()".into(), close + 1),
        };
        // `end` may take the space behind the type with it.
        let end = end - (m[..end].len() - m[..end].trim_end().len());
        let start = if m[..i].ends_with("unsafe ") { i - "unsafe ".len() } else { i };
        let arguments: String =
            split(&m[open + 1..close]).into_iter().map(|a| types(&pointer(type_of(bare(a))), abi, count) + ", ").collect();
        out.push_str(&s[last..start]);
        out.push_str(&format!("::silica_cross::TitleFn<({}), {result}>", arguments.trim_end()));
        count.types += 1;
        last = end;
    }
    out + &s[last..]
}

/// Where a masked type ends: at what cannot belong to it.
fn end_of_type(s: &str) -> usize {
    let mut depth = 0;
    let b = s.as_bytes();
    for (i, c) in b.iter().enumerate() {
        match c {
            b'(' | b'[' | b'<' => depth += 1,
            b'>' if i > 0 && b[i - 1] == b'-' => {}
            b')' | b']' | b'>' if depth == 0 => return i,
            b')' | b']' | b'>' => depth -= 1,
            b',' | b';' | b'=' | b'{' | b'}' | b'|' if depth == 0 => return i,
            _ => {}
        }
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(s: &str) -> String {
        convert(s, "system").0
    }

    #[test]
    fn functions_get_their_adapter() {
        assert_eq!(
            to("pub unsafe extern \"system\" fn f(this: *mut T, mut n: u32, _: Option<&X>) -> HRESULT {\n    0 }"),
            "#[inline(never)] pub unsafe extern \"system\" fn f(this: *mut T, mut n: u32, _: Option<&X>) -> HRESULT { ::silica_cross::host_fn!(f(*mut T, u32, Option<&X>) -> HRESULT);\n    0 }"
        );
        assert_eq!(
            to("extern \"system\" fn f(\n    a: u32, // one, two: (three\n    b: [u8; 4],\n) {}"),
            "#[inline(never)] extern \"system\" fn f(\n    a: u32, // one, two: (three\n    b: [u8; 4],\n) { ::silica_cross::host_fn!(f(u32, [u8; 4]) );}"
        );
        assert_eq!(
            to("extern \"system\" fn $n($($a: $t),*) -> $r { x }"),
            "#[inline(never)] extern \"system\" fn $n($($a: $t),*) -> $r { ::silica_cross::host_fn!($n($($t), *) -> $r); x }"
        );
    }

    #[test]
    fn each_is_made_once() {
        assert!(to("    #[a]\n    pub(crate) unsafe extern \"system\" fn f() {}").starts_with("    #[a]\n    #[inline(never)] pub(crate) unsafe extern"));
        assert!(to("x() }\nextern \"system\" fn f() {}").starts_with("x() }\n#[inline(never)] extern"));
    }

    #[test]
    fn an_argument_may_have_the_functions_name() {
        assert!(to("extern \"system\" fn heaps(this: T, mut heaps: *const T) {}").contains("host_fn!(self::heaps(T, *const T) );"));
    }

    #[test]
    fn what_is_the_macs_or_no_code_stays() {
        for s in [
            "unsafe extern \"system\" /* host */ fn f(a: u32) {}",
            "type F = extern \"system\" /* host */ fn(u32);",
            "struct T { f: extern \"system\" /* ours */ fn(u32) }",
            "// extern \"system\" fn f() {}\n\"extern \\\"system\\\" fn(\"",
            "extern \"system\" { fn f(a: u32); }",
            "extern \"C\" fn f(a: u32) {}",
        ] {
            assert_eq!(to(s), s);
        }
        assert!(to("extern \"C\" /* title */ fn f(a: u32) {}").contains("host_fn!(f(u32) );"));
    }

    #[test]
    fn generic_ones_go_to_their_section() {
        let s = to("    pub extern \"system\" fn missing<const SLOT: usize>(this: *const T) -> u32 { 1 }");
        assert!(s.starts_with("    #[unsafe(link_section = \"__TEXT,__silica_any,"), "{s}");
        assert!(!s.contains("host_fn"));
    }

    #[test]
    fn types_become_the_titles() {
        assert_eq!(to("type F = unsafe extern \"system\" fn(this: *mut T, u32) -> i32;"), "type F = ::silica_cross::TitleFn<(*mut T, u32,), i32>;");
        assert_eq!(to("type F = unsafe extern \"C\" /* title */ fn(u32) -> u32;"), "type F = ::silica_cross::TitleFn<(u32,), u32>;");
        assert_eq!(to("a: Option<extern \"system\" fn()>, b: u8"), "a: Option<::silica_cross::TitleFn<(), ()>>, b: u8");
        assert_eq!(
            to("let f: unsafe extern \"system\" fn(&mut T, &'a U, a::B) -> Option<C<D>> = x;"),
            "let f: ::silica_cross::TitleFn<(*mut T, *const U, a::B,), Option<C<D>>> = x;"
        );
        assert_eq!(
            to("transmute::<usize, unsafe extern \"system\" fn(extern \"system\" fn(u8), f32) -> u8>(p)(q)"),
            "transmute::<usize, ::silica_cross::TitleFn<(::silica_cross::TitleFn<(u8,), ()>, f32,), u8>>(p)(q)"
        );
    }

    #[test]
    fn marks_say_whose_a_pointer_is() {
        assert_eq!(to("Some(a::f /* ours */), g as usize /* title */"), "Some(::silica_cross::ours(a::f as *const ())), g.address()");
    }

    #[test]
    fn texts_and_characters_are_no_code() {
        let s = "let a = r#\"(\"{\"#; let b = '('; let c = '\\''; let d: &'a str = \"\\\"(\"; // (\nlet e = '\u{fc}';";
        let m = mask(s);
        assert_eq!(m.len(), s.len());
        assert!(!m.contains(['(', '{']), "{m}");
        assert!(m.contains("&'a str"));
    }
}
