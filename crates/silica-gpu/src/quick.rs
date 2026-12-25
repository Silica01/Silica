//! Tables whose keys are our own (slot numbers, ids, handles, addresses): one multiplication a word in place of the
//! standard library's hash, which is made to stand keys chosen by an enemy and takes many times as long.

use std::hash::{BuildHasherDefault, Hasher};

pub(crate) type Map<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Quick>>;
pub(crate) type Set<K> = std::collections::HashSet<K, BuildHasherDefault<Quick>>;

/// Both halves of the product of what came before with the word: every bit of a key reaches the table's place (its low
/// bits) and its tag (its high ones).
#[derive(Default, Clone, Copy)]
pub(crate) struct Quick(u64);

impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut words = bytes.chunks_exact(8);
        for w in &mut words {
            self.write_u64(u64::from_le_bytes(w.try_into().expect("8 bytes")));
        }
        let rest = words.remainder();
        if !rest.is_empty() {
            let mut last = [0; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.write_u64(u64::from_le_bytes(last) ^ (rest.len() as u64) << 56);
        }
    }
    fn write_u8(&mut self, n: u8) {
        self.write_u64(n.into());
    }
    fn write_u16(&mut self, n: u16) {
        self.write_u64(n.into());
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n.into());
    }
    fn write_u64(&mut self, n: u64) {
        let p = u128::from(self.0.rotate_left(23) ^ n ^ 0x243f_6a88_85a3_08d3) * 0x9e37_79b9_7f4a_7c15;
        self.0 = p as u64 ^ (p >> 64) as u64;
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, Hash};

    /// Keys as the tables have them: how full the fullest of as many places as keys is, by the low bits and by the high.
    fn fullest<K: Hash>(keys: impl Iterator<Item = K>) -> [u32; 2] {
        let build = BuildHasherDefault::<Quick>::default();
        let hashes: Vec<u64> = keys.map(|k| build.hash_one(k)).collect();
        let bits = hashes.len().ilog2();
        [0, 64 - bits].map(|shift| {
            let mut n = vec![0u32; 1 << bits];
            hashes.iter().for_each(|h| n[(h >> shift) as usize & ((1 << bits) - 1)] += 1);
            n.into_iter().max().unwrap_or(0)
        })
    }

    #[test]
    fn our_keys_spread() {
        const N: usize = 1 << 14;
        let all = [
            fullest(0..N as u32),
            fullest((0..N as u64).map(|i| i << 16)),
            fullest((0..N as u64).map(|i| 0x7000_0000_0000 + (i << 14))),
            fullest((0..N as u64).map(|i| i << 32 | 5)),
            fullest((0..N).map(|i| (0x1_2345_6700 + (i & 7) * 128, (i >> 3) as u32))),
            fullest((0..N as u32).map(|i| (i & 1 == 0, [7, i >> 4, 0, 1, i & 15, 0, 0, 0, 0, 0, 0, 0, 0, 0], [28u32; 14]))),
        ];
        // Chance alone puts about 8 of 16,384 in one place.
        assert!(all.iter().flatten().all(|&n| n <= 14), "{all:?}");
    }

    #[test]
    fn every_byte_counts() {
        let build = BuildHasherDefault::<Quick>::default();
        let of = |b: &[u8]| build.hash_one(b);
        let long: Vec<u8> = (0..29).collect();
        for i in 0..long.len() {
            let mut other = long.clone();
            other[i] ^= 1;
            assert_ne!(of(&long), of(&other), "byte {i}");
        }
        assert_ne!(of(&[0; 3]), of(&[0; 4]));
    }
}
