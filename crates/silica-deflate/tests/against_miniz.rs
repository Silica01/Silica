//! libdeflate inflates what miniz_oxide does, and refuses what it refuses.

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn miniz(src: &[u8], out: &mut [u8]) -> Option<usize> {
    miniz_oxide::inflate::decompress_slice_iter_to_slice(out, std::iter::once(src), true, false).ok()
}

#[test]
fn matches_miniz_on_streams_and_damage() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut d = silica_deflate::Decompressor::new().unwrap();
    for round in 0..3000 {
        let len = (rng.next() % 300_000) as usize;
        // Text-like data compresses; mix in runs and noise.
        let data: Vec<u8> = (0..len).map(|i| if (i / 4096) % 3 == 0 { rng.next() as u8 } else { b"abcdefgh"[(i * 7 + round) % 8] }).collect();
        let mut z = miniz_oxide::deflate::compress_to_vec_zlib(&data, (round % 10) as u8);
        if round % 4 == 3 && !z.is_empty() {
            let at = (rng.next() as usize) % z.len();
            z[at] ^= 1 << (rng.next() % 8);
        }
        let room = len + [0, 0, 7, 100][round % 4];
        let (mut a, mut b) = (vec![0u8; room], vec![0u8; room]);
        let ra = d.zlib(&z, &mut a).ok();
        let rb = miniz(&z, &mut b);
        assert_eq!(ra, rb, "round {round}");
        if let Some(n) = ra {
            assert_eq!(a[..n], b[..n], "round {round}");
            if round % 4 != 3 {
                assert_eq!(&a[..n], &data[..]);
            }
        }
    }
}

#[test]
#[ignore = "benchmark"]
fn speed() {
    let mut rng = Rng(7);
    let data: Vec<u8> = (0..64 << 20).map(|i| if (i / 512) % 4 == 0 { rng.next() as u8 } else { (i % 61) as u8 }).collect();
    let z = miniz_oxide::deflate::compress_to_vec_zlib(&data, 6);
    let mut out = vec![0u8; data.len()];
    let mut d = silica_deflate::Decompressor::new().unwrap();
    for _ in 0..2 {
        let t = std::time::Instant::now();
        miniz(&z, &mut out).unwrap();
        let m = t.elapsed();
        let t = std::time::Instant::now();
        d.zlib(&z, &mut out).unwrap();
        println!("miniz {m:?} libdeflate {:?}", t.elapsed());
    }
}
