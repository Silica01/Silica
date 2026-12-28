//! What a render pipeline's programs touch besides vertex data and render targets (`SILICA_MTL4_EARLY_GEO`).
//!
//! The title's barriers name the textures and buffers they are about. A pass whose vertex, object and mesh programs
//! read no texture has nothing to wait for in a barrier about textures; and a buffer cannot change in passes whose
//! programs write to nothing but their targets. Both are read from the translated programs: a program that touches a
//! texture calls one of a few DXIL operations, and those are declared by name in its symbol table.

use std::sync::OnceLock;

/// `SILICA_MTL4_EARLY_GEO` or `SILICA_MTL4_BESIDE_PIXELS` is on (or compares): passes say what their programs touch.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = |name| std::env::var(name).is_ok_and(|v: String| !matches!(v.trim(), "" | "0"));
    *ON.get_or_init(|| on("SILICA_MTL4_EARLY_GEO") || on("SILICA_MTL4_BESIDE_PIXELS"))
}

/// What one program (or all of a pipeline's before the pixels) touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Uses {
    /// Reads (or writes) a texture.
    pub(crate) textures: bool,
    /// Writes a buffer or a texture other than a render target.
    pub(crate) writes: bool,
}

impl Uses {
    /// Anything: a program that could not be read.
    pub(crate) const ALL: Uses = Uses { textures: true, writes: true };

    pub(crate) fn and(self, o: Uses) -> Uses {
        Uses { textures: self.textures | o.textures, writes: self.writes | o.writes }
    }
}

/// A character as the symbol table holds it: two chunks of a 6-bit variable-width number.
const fn chunks(c: u8) -> u64 {
    ((c & 31) as u64 | 32) | ((c >> 5) as u64) << 6
}

/// The names of the DXIL operations `dxil` declares, each to `f`. Only the writer's own form (`silica_shader`'s, plain
/// 6-bit records, at any bit) is understood.
pub(crate) fn operations(dxil: &[u8], mut f: impl FnMut(&str)) {
    const START: u64 = chunks(b'd') | chunks(b'x') << 12 | chunks(b'.') << 24 | chunks(b'o') << 36;
    const MASK: u64 = (1 << 48) - 1;
    let word = |byte: usize| {
        let mut b = [0u8; 8];
        let n = dxil.len().saturating_sub(byte).min(8);
        b[..n].copy_from_slice(&dxil[byte..byte + n]);
        u64::from_le_bytes(b)
    };
    let mut at = 0;
    while at + 6 <= dxil.len() {
        let x = word(at);
        let Some(shift) = (0..8).find(|s| (x >> s) & MASK == START) else {
            at += 1;
            continue;
        };
        let first = at * 8 + shift;
        let (mut name, mut n) = ([0u8; 64], 0);
        while n < name.len() {
            let bit = first + 12 * n;
            if bit / 8 >= dxil.len() {
                break;
            }
            let c = (word(bit / 8) >> (bit % 8)) & 0xfff;
            // The first chunk goes on, the second does not, and it is a letter, a digit or a dot.
            let ch = (c & 31) as u8 | ((c >> 6) as u8 & 7) << 5;
            if c & 32 == 0 || c >> 9 != 0 || !(ch.is_ascii_alphanumeric() || ch == b'.') {
                break;
            }
            name[n] = ch;
            n += 1;
        }
        if let Ok(s) = std::str::from_utf8(&name[..n]) {
            f(s);
        }
        at += 6;
    }
}

/// What `dxil` touches. [`Uses::ALL`] when no operation is found in it: not a program of our writer.
pub(crate) fn of(dxil: &[u8]) -> Uses {
    let (mut uses, mut any) = (Uses::default(), false);
    operations(dxil, |name| {
        let Some(op) = name.strip_prefix("dx.op.") else { return };
        any = true;
        let has = |names: &[&str]| names.iter().any(|n| op.starts_with(n));
        // An atomic may be on a texture as well as on a buffer: the name does not say.
        uses.textures |= has(&["texture", "sample", "calculateLOD", "atomic", "writeSamplerFeedback"]);
        uses.writes |= has(&["textureStore", "bufferStore", "rawBufferStore", "atomic", "bufferUpdateCounter"]);
    });
    if any { uses } else { Uses::ALL }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `names` as the writer puts them: records of 6-bit chunks, from bit `at` on.
    fn table(names: &[&str], at: usize) -> Vec<u8> {
        let mut bits = vec![false; at];
        for name in names {
            // What stands before a name: a record's code, its length, the value's number.
            bits.extend([true, true, false, true, false, false]);
            for c in name.bytes() {
                bits.extend((0..12).map(|i| chunks(c) >> i & 1 != 0));
            }
        }
        bits.resize(bits.len().next_multiple_of(32) + 64, false);
        bits.chunks(8).map(|b| b.iter().enumerate().fold(0, |x, (i, &on)| x | u8::from(on) << i)).collect()
    }

    #[test]
    fn names_are_found_at_any_bit() {
        for at in 0..33 {
            let mut got = Vec::new();
            operations(&table(&["main", "dx.op.textureLoad.f32", "dx.op.cbufferLoadLegacy.i32"], at), |n| got.push(n.to_string()));
            assert_eq!(got.len(), 2, "{at}");
            assert!(got[0].starts_with("dx.op.textureLoad.f32") && got[1].starts_with("dx.op.cbufferLoadLegacy.i32"), "{at} {got:?}");
        }
    }

    #[test]
    fn what_a_program_touches() {
        let uses = |names: &[&str]| of(&table(names, 5));
        let (no, tex) = (Uses::default(), Uses { textures: true, writes: false });
        assert_eq!(uses(&["dx.op.rawBufferLoad.i32", "dx.op.cbufferLoadLegacy.i32"]), no);
        assert_eq!(uses(&["dx.op.rawBufferLoad.i32", "dx.op.sampleLevel.f32"]), tex);
        assert_eq!(uses(&["dx.op.textureGather.f32"]), tex);
        assert_eq!(uses(&["dx.op.rawBufferStore.i32"]), Uses { textures: false, writes: true });
        assert_eq!(uses(&["dx.op.atomicBinOp.i32"]), Uses::ALL, "on what is not known");
        assert_eq!(uses(&["main"]), Uses::ALL, "not of our writer");
        assert_eq!(of(&[]), Uses::ALL);
        assert_eq!(no.and(tex), tex);
    }

    /// How many of the title's programs before the pixels read textures: `USES_SCAN_DIR` holds console shader
    /// containers (the cache's `shader-containers`), `USES_SCAN_EVERY=n` takes every n-th.
    #[test]
    #[ignore = "requires USES_SCAN_DIR with console shader containers"]
    fn uses_scan() {
        use std::collections::BTreeMap;
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { walk(&p, out) } else { out.push(p) }
            }
        }
        let Ok(dir) = std::env::var("USES_SCAN_DIR") else { return };
        let every = std::env::var("USES_SCAN_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        let mut files = Vec::new();
        walk(std::path::Path::new(&dir), &mut files);
        files.sort();
        let files: Vec<_> = files.into_iter().step_by(every).collect();
        let (next, seen, spent) = (AtomicUsize::new(0), Mutex::new(BTreeMap::<String, usize>::new()), AtomicUsize::new(0));
        std::thread::scope(|sc| {
            for _ in 0..6 {
                sc.spawn(|| {
                    while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let bytes = std::fs::read(path).unwrap();
                        let made = std::panic::catch_unwind(|| silica_shader::emit::translate(&bytes).ok()).ok().flatten();
                        let Some(s) = made else {
                            *seen.lock().unwrap().entry("not translated".into()).or_default() += 1;
                            continue;
                        };
                        let start = std::time::Instant::now();
                        let uses = of(&s.dxil);
                        spent.fetch_add(start.elapsed().as_micros() as usize, Ordering::Relaxed);
                        let mut atomics = false;
                        let (mut reads, mut stores) = (false, false);
                        operations(&s.dxil, |n| {
                            atomics |= n.starts_with("dx.op.atomic");
                            reads |= n.starts_with("dx.op.texture") || n.starts_with("dx.op.sample");
                            stores |= n.contains("Store");
                        });
                        let key = format!(
                            "{:?} textures={} (named {reads}) writes={} (stores {stores}, atomics {atomics}) uav={} memory={} marks={}",
                            s.stage, uses.textures, uses.writes, s.heap_writes || !s.root_uavs.is_empty(), s.memory, s.view_marks
                        );
                        *seen.lock().unwrap().entry(key).or_default() += 1;
                    }
                });
            }
        });
        for (k, n) in seen.lock().unwrap().iter() {
            println!("{n:6} {k}");
        }
        println!("{} programs, {:.3} ms each to read", files.len(), spent.load(Ordering::Relaxed) as f64 / 1e3 / files.len() as f64);
    }
}
