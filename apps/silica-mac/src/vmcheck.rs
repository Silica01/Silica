//! `SILICA_MAC_VMCHECK=<seconds>[,<seconds>...]` (measuring): at those times,
//! how the process's memory lies in its VM objects. The Metal host maps what
//! it is given in 16 KiB pages, so an address and its offset in the object
//! must agree in their low 14 bits; where they do not, the host sees the
//! bytes shifted by whole 4 KiB pages.

use std::ffi::c_int;

unsafe extern "C" {
    static mach_task_self_: u32;
    fn mach_vm_region_recurse(task: u32, at: *mut u64, size: *mut u64, depth: *mut u32, info: *mut u32, count: *mut u32) -> c_int;
}

pub fn start() {
    let Ok(times) = std::env::var("SILICA_MAC_VMCHECK") else { return };
    let times: Vec<u64> = times.split(',').filter_map(|t| t.trim().parse().ok()).collect();
    let _ = std::thread::Builder::new().name("silica-mac vm check".into()).spawn(move || {
        let began = std::time::Instant::now();
        for t in times {
            std::thread::sleep(std::time::Duration::from_secs(t).saturating_sub(began.elapsed()));
            check(t);
        }
    });
}

fn check(t: u64) {
    // (shared?, agrees?) -> regions, bytes
    let mut sums = [[(0u64, 0u64); 2]; 2];
    let mut bad: Vec<(u64, u64, u64, u32)> = Vec::new();
    let (mut at, mut depth) = (0u64, 0u32);
    loop {
        let mut size = 0u64;
        // vm_region_submap_info_64: protection, max_protection, inheritance, offset (64 bits), user_tag,
        // pages_resident, ..., share_mode the top byte of word 11, is_submap word 12.
        let mut info = [0u32; 19];
        let mut count = 19u32;
        // SAFETY: out pointers of the sizes the call names.
        if unsafe { mach_vm_region_recurse(mach_task_self_, &mut at, &mut size, &mut depth, info.as_mut_ptr(), &mut count) } != 0 {
            break;
        }
        if info[12] != 0 {
            depth += 1;
            continue;
        }
        let offset = u64::from(info[3]) | u64::from(info[4]) << 32;
        let mode = info[11] >> 24;
        let shared = matches!(mode, 4 | 5 | 7);
        if at < 0x6fff_0000_0000 && info[0] & 3 != 0 {
            let agrees = (at ^ offset) & 0x3fff == 0;
            let s = &mut sums[usize::from(shared)][usize::from(agrees)];
            s.0 += 1;
            s.1 += size;
            if !agrees {
                bad.push((size, at, offset, mode));
            }
        }
        at += size;
    }
    for (i, what) in ["private", "shared"].iter().enumerate() {
        println!(
            "vm check {t} s: {what}: {} regions, {} MiB agree; {} regions, {} KiB do not",
            sums[i][1].0, sums[i][1].1 >> 20, sums[i][0].0, sums[i][0].1 >> 10
        );
    }
    bad.sort_unstable_by(|a, b| b.cmp(a));
    for (size, at, offset, mode) in bad.iter().take(24) {
        println!("vm check {t} s:   {at:#x} +{size:#x} offset {offset:#x} share mode {mode}");
    }
}
