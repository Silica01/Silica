//! libopus decodes what opus-pure decodes, to within float rounding.
use opus_pure::{Application, OpusDecoder, OpusEncoder};

const MAX: usize = 5760;

fn signal(kind: usize, frames: usize, ch: usize, t0: usize) -> Vec<f32> {
    let mut x = 0x1234_5678u32.wrapping_add(t0 as u32);
    (0..frames * ch)
        .map(|i| {
            let t = (t0 + i / ch) as f32 / 48_000.0;
            x ^= x << 13; x ^= x >> 17; x ^= x << 5;
            let noise = (x as f32 / u32::MAX as f32) - 0.5;
            match kind {
                0 => (t * 440.0 * std::f32::consts::TAU).sin() * 0.5,
                1 => noise * 0.6,
                _ => ((t * 180.0 * std::f32::consts::TAU).sin() * (t * 3.0 * std::f32::consts::TAU).sin() * 0.4) + noise * 0.05,
            }
        })
        .collect()
}

#[test]
fn matches_opus_pure() {
    for ch in [1usize, 2] {
        for (app, kind) in [(Application::Audio, 0), (Application::Audio, 1), (Application::Voip, 2), (Application::Audio, 2)] {
            for frames in [120usize, 480, 960, 1920] {
                let mut enc = OpusEncoder::new(48_000, ch, app).unwrap();
                let mut a = silica_opus::Decoder::new(48_000, ch).unwrap();
                let mut b = OpusDecoder::new(48_000, ch).unwrap();
                let (mut sig, mut err) = (0f64, 0f64);
                for k in 0..50 {
                    let pcm = signal(kind, frames, ch, k * frames);
                    let mut packet = [0u8; 1500];
                    let n = enc.encode(&pcm, frames, &mut packet).unwrap();
                    let (mut pa, mut pb) = (vec![0f32; MAX * ch], vec![0f32; MAX * ch]);
                    let na = a.decode(&packet[..n], MAX, &mut pa).unwrap();
                    let nb = b.decode(&packet[..n], MAX, &mut pb).unwrap();
                    assert_eq!(na, nb);
                    for i in 0..na * ch {
                        sig += (pb[i] as f64).powi(2);
                        err += (pa[i] as f64 - pb[i] as f64).powi(2);
                    }
                }
                let snr = 10.0 * (sig / err.max(1e-30)).log10();
                println!("ch {ch} kind {kind} frames {frames}: snr {snr:.0} dB");
                assert!(snr > 60.0, "ch {ch} kind {kind} frames {frames}: {snr} dB");
            }
        }
    }
}

#[test]
#[ignore = "benchmark"]
fn speed() {
    let pcm = signal(2, 960, 2, 0);
    let mut enc = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
    let mut packet = [0u8; 1500];
    let n = enc.encode(&pcm, 960, &mut packet).unwrap();
    let mut a = silica_opus::Decoder::new(48_000, 2).unwrap();
    let mut b = OpusDecoder::new(48_000, 2).unwrap();
    let mut out = vec![0f32; MAX * 2];
    for _ in 0..2 {
        let t = std::time::Instant::now();
        for _ in 0..3000 { b.decode(&packet[..n], MAX, &mut out).unwrap(); }
        let p = t.elapsed();
        let t = std::time::Instant::now();
        for _ in 0..3000 { a.decode(&packet[..n], MAX, &mut out).unwrap(); }
        println!("opus-pure {p:?} libopus {:?}", t.elapsed());
    }
}
