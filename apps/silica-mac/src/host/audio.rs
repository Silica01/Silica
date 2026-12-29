//! The audio device, as the title reaches it through COM: one set of
//! speakers behind `IMMDeviceEnumerator`, on the launcher's AudioUnit.
//!
//! The title asks `IAudioClient` only for the mix format's channel count and
//! plays through `ISpatialAudioClient`: a stream with one mono float buffer
//! per speaker position ("static objects"). Each time the stream's event is
//! set it calls `BeginUpdatingAudioObjects`, fills the buffers and calls
//! `EndUpdatingAudioObjects`. That event is also what empties the title's
//! audio command buffer: without a device it fills up (`int3` at
//! `+0x4dcbc9d`, the same under Wine with `mmdevapi` disabled).
//!
//! The pace is the device's: a thread per stream sets the event while fewer
//! than [`ahead`] mixed frames wait, and the AudioUnit's callback takes them.
//! `SILICA_MAC_AUDIO_AHEAD_MS` sets that reserve for every device.
//! `SILICA_MAC_AUDIO=0` leaves the title without a device.

use super::{handles, sync, system};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::AcqRel, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, PoisonError};
use std::time::{Duration, Instant};

type Guid = [u8; 16];
type Out = *mut *mut c_void;

const RATE: u32 = 48_000;
/// Frames of one update: 10 ms, the period of Windows' audio engine.
const PERIOD: usize = 480;
/// Mixed frames kept waiting for the device (30 ms).
const AHEAD: usize = 3 * PERIOD;
/// Up to this many frames at once are usual (512 of 44.1 or 48 kHz). A device that takes more has what it takes on top
/// of [`AHEAD`]: Bluetooth headphones whose microphone is in use run at 24 kHz and take 20 ms, and of 30 ms too little
/// is left for a title that is late once. 40 ms in place of these 50 were not heard to come sooner.
const USUAL_BLOCK: usize = 600;
/// How often the output device is looked at, and how often gaps in the sound are written to the log.
const LOOK: Duration = Duration::from_millis(500);
const REPORT: Duration = Duration::from_secs(10);

const S_OK: i32 = 0;
const E_NOTIMPL: i32 = 0x8000_4001_u32 as i32;
const E_NOINTERFACE: i32 = 0x8000_4002_u32 as i32;
const E_POINTER: i32 = 0x8000_4003_u32 as i32;
const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;
const AUDCLNT_E_UNSUPPORTED_FORMAT: i32 = 0x8889_0008_u32 as i32;
/// `SPTLAUDCLNT_E_OBJECT_ALREADY_ACTIVE` and `_STATIC_OBJECT_NOT_AVAILABLE`.
const E_OBJECT_ACTIVE: i32 = 0x8889_010c_u32 as i32;
const E_NO_SUCH_OBJECT: i32 = 0x8889_010b_u32 as i32;

const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> Guid {
    let (a, b, c) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes());
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}
const IUNKNOWN: Guid = guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const CLSID_ENUMERATOR: Guid = guid(0xbcde0395, 0xe52f, 0x467c, [0x8e, 0x3d, 0xc4, 0x57, 0x92, 0x91, 0x69, 0x2e]);
const IID_ENUMERATOR: Guid = guid(0xa95664d2, 0x9614, 0x4f35, [0xa7, 0x46, 0xde, 0x8d, 0xb6, 0x36, 0x17, 0xe6]);
const IID_AUDIO_CLIENT: Guid = guid(0x1cb9ad4c, 0xdbfa, 0x4c32, [0xb1, 0x78, 0xc2, 0xf5, 0x68, 0xa7, 0x03, 0xb2]);
const IID_SPATIAL_CLIENT: Guid = guid(0xbbf8e066, 0xaaaa, 0x49be, [0x9a, 0x4d, 0xfd, 0x2a, 0x85, 0x8e, 0xa2, 0x7f]);
const IID_SPATIAL_STREAM: Guid = guid(0xbab5f473, 0xb423, 0x477b, [0x85, 0xf5, 0xb5, 0xa3, 0x32, 0xa0, 0x41, 0x53]);
/// `PKEY_AudioEndpoint_FormFactor`.
const FORM_FACTOR: Guid = guid(0x1da5d803, 0xd492, 0x4edd, [0x8c, 0x23, 0xe0, 0xc0, 0xff, 0xee, 0x7f, 0x0e]);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The speaker positions (`AudioObjectType` bits) with what each adds to the
/// left and the right channel.
const SPEAKERS: [(u32, f32, f32); 17] = [
    (0x2, 1.0, 0.0),        // front left
    (0x4, 0.0, 1.0),        // front right
    (0x8, 0.707, 0.707),    // front centre
    (0x10, 0.5, 0.5),       // low frequencies
    (0x20, 0.707, 0.0),     // side left
    (0x40, 0.0, 0.707),     // side right
    (0x80, 0.707, 0.0),     // back left
    (0x100, 0.0, 0.707),    // back right
    (0x200, 0.707, 0.0),    // top front left
    (0x400, 0.0, 0.707),    // top front right
    (0x800, 0.5, 0.0),      // top back left
    (0x1000, 0.0, 0.5),     // top back right
    (0x2000, 0.707, 0.0),   // bottom front left
    (0x4000, 0.0, 0.707),   // bottom front right
    (0x8000, 0.5, 0.0),     // bottom back left
    (0x1_0000, 0.0, 0.5),   // bottom back right
    (0x2_0000, 0.5, 0.5),   // back centre
];

// ---- the stream ----

struct Stream {
    /// The title's event, with a reference of ours.
    event: usize,
    mask: u32,
    state: Mutex<State>,
    /// The device took frames, an update ended, or the stream changed.
    changed: Condvar,
}
#[derive(Default)]
struct State {
    running: bool,
    closed: bool,
    /// When the title was last asked for frames it has not given yet.
    asked: Option<Instant>,
    /// Mixed stereo frames the device has not taken.
    ready: VecDeque<[f32; 2]>,
    /// Addresses of the live [`Object`]s.
    objects: Vec<usize>,
    updates: u64,
}
static STREAMS: Mutex<Vec<Arc<Stream>>> = Mutex::new(Vec::new());
/// Frames the device took, and of these the ones a playing stream had none for: silence in the middle of the sound.
pub static TAKEN: AtomicU64 = AtomicU64::new(0);
pub static MISSED: AtomicU64 = AtomicU64::new(0);
/// How many times the device was given too few frames.
static GAPS: AtomicU64 = AtomicU64::new(0);
/// The reserve for the present device.
static RESERVE: AtomicUsize = AtomicUsize::new(AHEAD);

/// Mixed frames kept waiting for the device.
fn ahead() -> usize {
    RESERVE.load(Relaxed)
}
/// The reserve for a device that takes `block` frames of its own `rate` at once; `asked` (milliseconds) goes before it.
fn reserve(rate: f64, block: u32, asked: Option<usize>) -> usize {
    if let Some(ms) = asked {
        return ms.clamp(10, 500) * RATE as usize / 1000;
    }
    let taken = if rate > 0.0 { (f64::from(block) * f64::from(RATE) / rate).ceil() as usize } else { 0 };
    if taken > USUAL_BLOCK { (AHEAD + taken).min(RATE as usize / 2) } else { AHEAD }
}

/// Follows the default output, which can change or go into its call mode while the title plays, and logs the gaps.
fn watch() {
    let asked = std::env::var("SILICA_MAC_AUDIO_AHEAD_MS").ok().and_then(|v| v.trim().parse().ok());
    let mut last = None;
    let (mut gaps, mut missed, mut at) = (0, 0, Instant::now());
    loop {
        let now = crate::native::audio_device();
        if now != last && let Some(d) = now {
            let frames = reserve(d.rate, d.block, asked);
            RESERVE.store(frames, Relaxed);
            tracing::info!(
                transport = %String::from_utf8_lossy(&d.transport),
                rate = d.rate,
                block = d.block,
                reserve_ms = frames * 1000 / RATE as usize,
                "sound device"
            );
        }
        last = now;
        if at.elapsed() >= REPORT {
            let (g, m) = (GAPS.load(Relaxed), MISSED.load(Relaxed));
            if g > gaps {
                tracing::info!(gaps = g - gaps, silent_ms = (m - missed) * 1000 / u64::from(RATE), all_gaps = g, "sound gaps: the title was late");
            }
            (gaps, missed, at) = (g, m, Instant::now());
        }
        std::thread::sleep(LOOK);
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        handles::close(self.event);
    }
}

/// The calling thread before all others, as the device's own: it works some microseconds each 10 ms, and what it is late
/// is missing from the sound. At the usual priority the title's busy threads held it up to 34 ms, with [`AHEAD`] at 30.
#[cfg(target_os = "macos")]
fn real_time() -> bool {
    unsafe extern "C" {
        fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
        fn thread_policy_set(port: u32, flavor: i32, value: *const u32, count: u32) -> i32;
    }
    const TIME_CONSTRAINT: i32 = 2;
    let mut base = [0u32; 2];
    // SAFETY: the struct is two integers.
    if unsafe { mach_timebase_info(&raw mut base) } != 0 || base[0] == 0 {
        return false;
    }
    let ticks = |us: u64| (us * 1000 * u64::from(base[1]) / u64::from(base[0])) as u32;
    // Every 10 ms, for up to 0.5 ms, done within 2 ms; may be interrupted.
    let policy = [ticks(10_000), ticks(500), ticks(2_000), 1];
    // SAFETY: THREAD_TIME_CONSTRAINT_POLICY, four integers; this thread's port.
    unsafe { thread_policy_set(silica_os::thread::current_id() as u32, TIME_CONSTRAINT, policy.as_ptr(), 4) == 0 }
}
#[cfg(not(target_os = "macos"))]
fn real_time() -> bool {
    false
}

/// Sets the title's event whenever the device needs frames.
fn pace(s: &Stream) {
    if !real_time() {
        eprintln!("silica-mac: the thread that paces the sound has the usual priority");
    }
    let mut st = lock(&s.state);
    while !st.closed {
        // Asked again after a while: the title may have reset its event.
        let waiting = st.asked.is_some_and(|at| at.elapsed() < Duration::from_millis(100));
        if st.running && !waiting && st.ready.len() < ahead() {
            st.asked = Some(Instant::now());
            drop(st);
            // SAFETY: an event handle we hold a reference of.
            unsafe { sync::set_event(s.event) };
            st = lock(&s.state);
            continue;
        }
        st = s.changed.wait_timeout(st, Duration::from_millis(20)).unwrap_or_else(PoisonError::into_inner).0;
    }
}

/// Fills `out` (interleaved stereo) with every running stream's next frames.
fn pull(out: &mut [f32]) {
    out.fill(0.0);
    TAKEN.fetch_add(out.len() as u64 / 2, Relaxed);
    for s in lock(&STREAMS).iter() {
        let mut st = lock(&s.state);
        if st.running {
            let n = st.ready.len().min(out.len() / 2);
            if st.updates > 0 {
                let missed = (out.len() / 2 - n) as u64;
                MISSED.fetch_add(missed, Relaxed);
                if missed > 0 {
                    GAPS.fetch_add(1, Relaxed);
                }
            }
            for (o, f) in out.as_chunks_mut::<2>().0.iter_mut().zip(st.ready.drain(..n)) {
                o[0] += f[0];
                o[1] += f[1];
            }
        }
        drop(st);
        s.changed.notify_one();
    }
    for v in out {
        *v = v.clamp(-1.0, 1.0);
    }
}

extern "C" fn fill(_ctx: *mut c_void, out: *mut f32, frames: u32, channels: u32) {
    // SAFETY: the AudioUnit's buffer of frames * channels floats (two channels asked for).
    pull(unsafe { std::slice::from_raw_parts_mut(out, (frames * channels) as usize) });
}

/// Starts the Mac's output once; without one the frames are taken by the clock.
fn start_device() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        if cfg!(test) {
            return;
        }
        let _ = std::thread::Builder::new().name("silica-mac audio device".into()).spawn(watch);
        let status = crate::native::audio_start(RATE, 2, fill);
        eprintln!("silica-mac: audio device started, status {status}");
        if status != 0 {
            let _ = std::thread::Builder::new().name("silica-mac audio".into()).spawn(|| {
                let mut out = [0.0; 2 * PERIOD];
                loop {
                    std::thread::sleep(Duration::from_millis(10));
                    pull(&mut out);
                }
            });
        }
    });
}

// ---- COM objects: a table, a count, and what the object is ----

#[repr(C)]
struct Com<T> {
    table: *const *const c_void,
    refs: AtomicU32,
    iid: Guid,
    inner: T,
}
type Table<const N: usize> = [*const c_void; N];
struct Shared<const N: usize>(Table<N>);
// SAFETY: function addresses only.
unsafe impl<const N: usize> Sync for Shared<N> {}

macro_rules! table {
    ($name:ident, $n:literal, $t:ty, $($f:expr),* $(,)?) => {
        static $name: Shared<$n> = Shared([
            query::<$t> as *const c_void, add_ref::<$t> as *const c_void, release::<$t> as *const c_void,
            $($f as *const c_void),*
        ]);
    };
}

/// Hands out a new object with one reference.
unsafe fn give<T, const N: usize>(table: &'static Shared<N>, iid: Guid, inner: T, out: Out) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    let c = Box::new(Com { table: table.0.as_ptr(), refs: AtomicU32::new(1), iid, inner });
    // SAFETY: the caller's out pointer.
    unsafe { *out = Box::into_raw(c).cast() };
    S_OK
}
unsafe extern "win64" fn query<T>(this: *mut Com<T>, iid: *const Guid, out: Out) -> i32 {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: an object of ours, the caller's id and out pointer.
    unsafe {
        let known = *iid == IUNKNOWN || *iid == (*this).iid;
        *out = if known { this.cast() } else { std::ptr::null_mut() };
        if !known {
            return E_NOINTERFACE;
        }
        add_ref(this);
    }
    S_OK
}
unsafe extern "win64" fn add_ref<T>(this: *mut Com<T>) -> u32 {
    // SAFETY: an object of ours.
    unsafe { (*this).refs.fetch_add(1, AcqRel) + 1 }
}
unsafe extern "win64" fn release<T>(this: *mut Com<T>) -> u32 {
    // SAFETY: an object of ours; the last reference frees it.
    unsafe {
        let left = (*this).refs.fetch_sub(1, AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(this));
        }
        left
    }
}
extern "win64" fn unimplemented(_a: usize, _b: usize, _c: usize, _d: usize) -> i32 {
    E_NOTIMPL
}
extern "win64" fn fine(_a: usize, _b: usize, _c: usize, _d: usize) -> i32 {
    S_OK
}
/// Writes `v` through a caller's pointer.
unsafe fn put<T>(to: *mut T, v: T) -> i32 {
    if to.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's out pointer.
    unsafe { to.write(v) };
    S_OK
}

// IMMDeviceEnumerator, IMMDeviceCollection, IMMDevice, IPropertyStore.
table!(ENUMERATOR, 8, (), enum_endpoints, default_endpoint, get_device, fine, fine);
table!(COLLECTION, 5, (), collection_count, collection_item);
table!(DEVICE, 7, (), activate, open_properties, device_id, device_state);
table!(PROPERTIES, 8, (), property_count, unimplemented, get_property, unimplemented, unimplemented);
table!(AUDIO_CLIENT, 15, (), unimplemented, unimplemented, unimplemented, unimplemented, unimplemented, mix_format,
    device_period, unimplemented, unimplemented, unimplemented, unimplemented, unimplemented);

/// `CoCreateInstance` for the one class there is; None for any other.
pub unsafe fn create(class: *const Guid, iid: *const Guid, out: Out) -> Option<i32> {
    // SAFETY: the caller's ids.
    if class.is_null() || iid.is_null() || unsafe { *class } != CLSID_ENUMERATOR {
        return None;
    }
    if std::env::var("SILICA_MAC_AUDIO").is_ok_and(|v| v == "0") {
        return None;
    }
    // SAFETY: as above.
    if unsafe { *iid != IID_ENUMERATOR && *iid != IUNKNOWN } {
        return Some(E_NOINTERFACE);
    }
    // SAFETY: the caller's out pointer.
    Some(unsafe { give(&ENUMERATOR, IID_ENUMERATOR, (), out) })
}
unsafe extern "win64" fn enum_endpoints(_this: usize, _flow: u32, _mask: u32, out: Out) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { give(&COLLECTION, IUNKNOWN, (), out) }
}
unsafe extern "win64" fn default_endpoint(_this: usize, flow: u32, _role: u32, out: Out) -> i32 {
    if flow == 1 {
        return 0x8007_0490_u32 as i32; // ERROR_NOT_FOUND: no microphone
    }
    // SAFETY: the caller's out pointer.
    unsafe { give(&DEVICE, IUNKNOWN, (), out) }
}
unsafe extern "win64" fn get_device(_this: usize, _id: *const u16, out: Out) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { give(&DEVICE, IUNKNOWN, (), out) }
}
unsafe extern "win64" fn collection_count(_this: usize, n: *mut u32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { put(n, 1) }
}
unsafe extern "win64" fn collection_item(_this: usize, i: u32, out: Out) -> i32 {
    if i != 0 {
        return E_INVALIDARG;
    }
    // SAFETY: the caller's out pointer.
    unsafe { give(&DEVICE, IUNKNOWN, (), out) }
}
unsafe extern "win64" fn activate(_this: usize, iid: *const Guid, _context: u32, _params: usize, out: Out) -> i32 {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's id and out pointer.
    unsafe {
        match *iid {
            IID_AUDIO_CLIENT => give(&AUDIO_CLIENT, IID_AUDIO_CLIENT, (), out),
            IID_SPATIAL_CLIENT => give(&SPATIAL_CLIENT, IID_SPATIAL_CLIENT, (), out),
            _ => {
                *out = std::ptr::null_mut();
                E_NOINTERFACE
            }
        }
    }
}
unsafe extern "win64" fn open_properties(_this: usize, _access: u32, out: Out) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { give(&PROPERTIES, IUNKNOWN, (), out) }
}
unsafe extern "win64" fn device_id(_this: usize, out: *mut *mut u16) -> i32 {
    let id: Vec<u16> = "{0.0.0.00000000}.{silica-mac}\0".encode_utf16().collect();
    // SAFETY: room for the id, which the caller frees with CoTaskMemFree.
    unsafe {
        let p = system::task_alloc(2 * id.len()).cast::<u16>();
        std::ptr::copy_nonoverlapping(id.as_ptr(), p, id.len());
        put(out, p)
    }
}
unsafe extern "win64" fn device_state(_this: usize, state: *mut u32) -> i32 {
    // SAFETY: the caller's out pointer; DEVICE_STATE_ACTIVE.
    unsafe { put(state, 1) }
}
unsafe extern "win64" fn property_count(_this: usize, n: *mut u32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { put(n, 1) }
}
/// The form factor (speakers); any other key is empty.
unsafe extern "win64" fn get_property(_this: usize, key: *const Guid, value: *mut [u64; 3]) -> i32 {
    if key.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's PROPERTYKEY and PROPVARIANT (24 bytes); VT_UI4 is 19, VT_EMPTY 0.
    unsafe { put(value, if *key == FORM_FACTOR { [19, 1, 0] } else { [0; 3] }) }
}

/// `WAVEFORMATEX` (18 bytes): 48 kHz float.
fn format(channels: u16) -> [u8; 18] {
    let mut f = [0; 18];
    f[0..2].copy_from_slice(&3u16.to_le_bytes()); // WAVE_FORMAT_IEEE_FLOAT
    f[2..4].copy_from_slice(&channels.to_le_bytes());
    f[4..8].copy_from_slice(&RATE.to_le_bytes());
    f[8..12].copy_from_slice(&(RATE * 4 * u32::from(channels)).to_le_bytes());
    f[12..14].copy_from_slice(&(4 * channels).to_le_bytes());
    f[14..16].copy_from_slice(&32u16.to_le_bytes());
    f
}
unsafe extern "win64" fn mix_format(_this: usize, out: *mut *mut [u8; 18]) -> i32 {
    // SAFETY: room for the format, which the caller frees with CoTaskMemFree.
    unsafe {
        let p = system::task_alloc(18).cast::<[u8; 18]>();
        p.write(format(2));
        put(out, p)
    }
}
unsafe extern "win64" fn device_period(_this: usize, default: *mut i64, least: *mut i64) -> i32 {
    for p in [default, least] {
        if !p.is_null() {
            // SAFETY: the caller's out pointers, each optional; 100 ns units.
            unsafe { *p = 100_000 };
        }
    }
    S_OK
}

// ISpatialAudioClient and its IAudioFormatEnumerator.
table!(SPATIAL_CLIENT, 11, (), unimplemented, native_mask, no_dynamic, formats, max_frames, format_supported, fine,
    activate_stream);
table!(FORMATS, 5, [u8; 18], format_count, get_format);

unsafe extern "win64" fn native_mask(_this: usize, mask: *mut u32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { put(mask, SPEAKERS.iter().fold(0, |m, s| m | s.0)) }
}
unsafe extern "win64" fn no_dynamic(_this: usize, n: *mut u32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { put(n, 0) }
}
unsafe extern "win64" fn formats(_this: usize, out: Out) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { give(&FORMATS, IUNKNOWN, format(1), out) }
}
unsafe extern "win64" fn max_frames(_this: usize, _format: usize, n: *mut u32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { put(n, PERIOD as u32) }
}
unsafe extern "win64" fn format_supported(_this: usize, f: *const [u8; 18]) -> i32 {
    // SAFETY: the caller's WAVEFORMATEX; its last field is the size of an extension.
    if !f.is_null() && unsafe { f.read_unaligned() }[..16] == format(1)[..16] { S_OK } else { AUDCLNT_E_UNSUPPORTED_FORMAT }
}
unsafe extern "win64" fn format_count(_this: usize, n: *mut u32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { put(n, 1) }
}
/// The format stays the enumerator's: the caller does not free it.
unsafe extern "win64" fn get_format(this: *mut Com<[u8; 18]>, i: u32, out: *mut *const [u8; 18]) -> i32 {
    if i != 0 {
        return E_INVALIDARG;
    }
    // SAFETY: an object of ours and the caller's out pointer.
    unsafe { put(out, &raw const (*this).inner) }
}

/// `SpatialAudioObjectRenderStreamActivationParams`, 40 bytes.
#[repr(C)]
struct Activation {
    format: *const [u8; 18],
    mask: u32,
    min_dynamic: u32,
    max_dynamic: u32,
    category: i32,
    event: usize,
    notify: usize,
}
/// `PROPVARIANT` holding a blob (`VT_BLOB`, 0x41).
#[repr(C)]
struct Blob {
    kind: u16,
    reserved: [u16; 3],
    size: u32,
    data: *const Activation,
}
unsafe extern "win64" fn activate_stream(_this: usize, params: *const Blob, iid: *const Guid, out: Out) -> i32 {
    if params.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's parameters, checked for their kind and size.
    let a = unsafe {
        *out = std::ptr::null_mut();
        let p = &*params;
        if *iid != IID_SPATIAL_STREAM || p.kind != 0x41 || p.size as usize != size_of::<Activation>() || p.data.is_null() {
            return E_INVALIDARG;
        }
        &*p.data
    };
    if handles::get(a.event).is_none() {
        return E_INVALIDARG;
    }
    let stream = Arc::new(Stream {
        event: handles::add_ref(a.event),
        mask: a.mask,
        state: Mutex::default(),
        changed: Condvar::new(),
    });
    eprintln!("silica-mac: audio stream with speaker positions {:#x}", a.mask);
    start_device();
    let paced = stream.clone();
    if std::thread::Builder::new().name("silica-mac audio pace".into()).spawn(move || pace(&paced)).is_err() {
        return E_NOTIMPL;
    }
    lock(&STREAMS).push(stream.clone());
    // SAFETY: the caller's out pointer.
    unsafe { give(&STREAM, IID_SPATIAL_STREAM, Handle(stream), out) }
}

// ISpatialAudioObjectRenderStream.
/// The title's reference to a stream: the stream ends with it.
struct Handle(Arc<Stream>);
impl Drop for Handle {
    fn drop(&mut self) {
        lock(&self.0.state).closed = true;
        self.0.changed.notify_all();
        lock(&STREAMS).retain(|s| !Arc::ptr_eq(s, &self.0));
    }
}
table!(STREAM, 11, Handle, available_dynamic, unimplemented, start, stop, reset, begin, end, activate_object);

unsafe extern "win64" fn available_dynamic(_this: usize, n: *mut u32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { put(n, 0) }
}
unsafe fn run(this: *mut Com<Handle>, change: impl FnOnce(&mut State)) -> i32 {
    // SAFETY: an object of ours.
    let s = unsafe { &(*this).inner.0 };
    change(&mut lock(&s.state));
    s.changed.notify_all();
    S_OK
}
unsafe extern "win64" fn start(this: *mut Com<Handle>) -> i32 {
    // SAFETY: an object of ours (and in the next two).
    unsafe { run(this, |st| st.running = true) }
}
unsafe extern "win64" fn stop(this: *mut Com<Handle>) -> i32 {
    // SAFETY: as above.
    unsafe { run(this, |st| (st.running, st.asked) = (false, None)) }
}
unsafe extern "win64" fn reset(this: *mut Com<Handle>) -> i32 {
    // SAFETY: as above.
    unsafe { run(this, |st| st.ready.clear()) }
}
unsafe extern "win64" fn begin(this: *mut Com<Handle>, dynamic: *mut u32, frames: *mut u32) -> i32 {
    // SAFETY: an object of ours, its live objects, and the caller's out pointers.
    unsafe {
        let s = &(*this).inner.0;
        for &o in &lock(&s.state).objects {
            (*(o as *mut Com<Object>)).inner.samples.fill(0.0);
        }
        put(dynamic, 0);
        put(frames, PERIOD as u32)
    }
}
/// Mixes the objects' buffers to stereo for the device.
unsafe extern "win64" fn end(this: *mut Com<Handle>) -> i32 {
    // SAFETY: an object of ours.
    let s = unsafe { &(*this).inner.0 };
    let mut mixed = [[0.0f32; 2]; PERIOD];
    let mut st = lock(&s.state);
    for &o in &st.objects {
        // SAFETY: a live object: it leaves the list under this lock before it is freed.
        let o = unsafe { &(*(o as *const Com<Object>)).inner };
        for (m, v) in mixed.iter_mut().zip(o.samples.iter()) {
            m[0] += v * o.gain.0 * o.volume;
            m[1] += v * o.gain.1 * o.volume;
        }
    }
    st.asked = None;
    st.updates += 1;
    if st.ready.len() < RATE as usize {
        st.ready.extend(mixed);
    }
    drop(st);
    s.changed.notify_all();
    S_OK
}
unsafe extern "win64" fn activate_object(this: *mut Com<Handle>, kind: u32, out: Out) -> i32 {
    // SAFETY: an object of ours.
    let s = unsafe { &(*this).inner.0 };
    let Some(&(_, left, right)) = SPEAKERS.iter().find(|p| p.0 == kind && s.mask & kind != 0) else {
        return E_NO_SUCH_OBJECT;
    };
    let mut st = lock(&s.state);
    // SAFETY: live objects, see `end`.
    if st.objects.iter().any(|&o| unsafe { (*(o as *const Com<Object>)).inner.kind == kind }) {
        return E_OBJECT_ACTIVE;
    }
    let o = Object { stream: s.clone(), kind, gain: (left, right), volume: 1.0, samples: Box::new([0.0; PERIOD]) };
    // SAFETY: the caller's out pointer.
    unsafe {
        let r = give(&OBJECT, IUNKNOWN, o, out);
        if r == S_OK {
            st.objects.push(*out as usize);
        }
        r
    }
}

// ISpatialAudioObject.
struct Object {
    stream: Arc<Stream>,
    kind: u32,
    gain: (f32, f32),
    volume: f32,
    samples: Box<[f32; PERIOD]>,
}
static OBJECT: Shared<9> = Shared([
    query::<Object> as *const c_void,
    add_ref::<Object> as *const c_void,
    release_object as *const c_void,
    object_buffer as *const c_void,
    fine as *const c_void, // SetEndOfStream
    object_active as *const c_void,
    object_kind as *const c_void,
    fine as *const c_void, // SetPosition: static objects have their place
    object_volume as *const c_void,
]);
unsafe extern "win64" fn release_object(this: *mut Com<Object>) -> u32 {
    // SAFETY: an object of ours; the last reference takes it off the stream's list first.
    unsafe {
        let stream = (*this).inner.stream.clone();
        let mut st = lock(&stream.state);
        if (*this).refs.load(std::sync::atomic::Ordering::Acquire) == 1 {
            st.objects.retain(|&o| o != this as usize);
        }
        release(this)
    }
}
unsafe extern "win64" fn object_buffer(this: *mut Com<Object>, buffer: *mut *mut f32, bytes: *mut u32) -> i32 {
    // SAFETY: an object of ours and the caller's out pointers.
    unsafe {
        put(bytes, (4 * PERIOD) as u32);
        put(buffer, (&raw mut *(*this).inner.samples).cast())
    }
}
unsafe extern "win64" fn object_active(_this: usize, active: *mut i32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { put(active, 1) }
}
unsafe extern "win64" fn object_kind(this: *mut Com<Object>, kind: *mut u32) -> i32 {
    // SAFETY: an object of ours and the caller's out pointer.
    unsafe { put(kind, (*this).inner.kind) }
}
/// `SetVolume(float)`: the second argument's register is xmm1.
unsafe extern "win64" fn object_volume(this: *mut Com<Object>, volume: f32) -> i32 {
    // SAFETY: an object of ours.
    unsafe { (*this).inner.volume = volume.clamp(0.0, 1.0) };
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Method `slot` of a COM object.
    unsafe fn method<F: Copy>(o: *mut c_void, slot: usize) -> F {
        // SAFETY: the object's table has the slot, with this signature.
        unsafe { std::mem::transmute_copy(&*(*(o as *const *const *const c_void)).add(slot)) }
    }
    type Give = unsafe extern "win64" fn(*mut c_void, Out) -> i32;
    type Plain = unsafe extern "win64" fn(*mut c_void) -> i32;

    #[test]
    fn a_device_that_takes_more_at_once_gets_a_longer_reserve() {
        let ms = |rate, block, asked| reserve(rate, block, asked) * 1000 / RATE as usize;
        assert_eq!([(48_000.0, 512), (44_100.0, 512), (96_000.0, 512), (0.0, 0)].map(|(r, b)| ms(r, b, None)), [30; 4]);
        assert_eq!(ms(24_000.0, 480, None), 50, "AirPods with their microphone in use");
        assert_eq!(ms(16_000.0, 512, None), 62);
        assert_eq!([0, 120, 9000].map(|asked| ms(24_000.0, 480, Some(asked))), [10, 120, 500]);
    }

    /// The title's own sequence of calls, through the tables.
    #[test]
    fn the_title_plays_through_the_spatial_stream() {
        let null = std::ptr::null_mut::<c_void>();
        // SAFETY: the objects' own methods, as the title calls them.
        unsafe {
            let mut e = null;
            assert_eq!(create(&CLSID_ENUMERATOR, &IID_ENUMERATOR, &mut e), Some(S_OK));
            assert_eq!(create(&IUNKNOWN, &IID_ENUMERATOR, &mut e), None, "no other class");
            let mut list = null;
            let all: unsafe extern "win64" fn(*mut c_void, u32, u32, Out) -> i32 = method(e, 3);
            assert_eq!(all(e, 0, 1, &mut list), S_OK);
            let mut device = null;
            let item: unsafe extern "win64" fn(*mut c_void, u32, Out) -> i32 = method(list, 4);
            assert_eq!(item(list, 0, &mut device), S_OK);

            let activate: unsafe extern "win64" fn(*mut c_void, *const Guid, u32, usize, Out) -> i32 = method(device, 3);
            let mut plain = null;
            assert_eq!(activate(device, &IID_AUDIO_CLIENT, 1, 0, &mut plain), S_OK);
            let mut mix = null;
            assert_eq!(method::<Give>(plain, 8)(plain, &mut mix), S_OK);
            assert_eq!(*mix.cast::<u16>().add(1), 2, "stereo");
            system::task_free(mix);

            let mut client = null;
            assert_eq!(activate(device, &IID_SPATIAL_CLIENT, 1, 0, &mut client), S_OK);
            let mut formats = null;
            assert_eq!(method::<Give>(client, 6)(client, &mut formats), S_OK);
            let mut f = null;
            let get: unsafe extern "win64" fn(*mut c_void, u32, Out) -> i32 = method(formats, 4);
            assert_eq!(get(formats, 0, &mut f), S_OK);
            let supported: unsafe extern "win64" fn(*mut c_void, *mut c_void) -> i32 = method(client, 8);
            assert_eq!(supported(client, f), S_OK);

            let event = sync::create_event(0, 0, 0, 0);
            let a = Activation { format: f.cast(), mask: 0x6, min_dynamic: 0, max_dynamic: 0, category: 6, event, notify: 0 };
            let blob = Blob { kind: 0x41, reserved: [0; 3], size: 40, data: &a };
            let open: unsafe extern "win64" fn(*mut c_void, *const Blob, *const Guid, Out) -> i32 = method(client, 10);
            let mut stream = null;
            assert_eq!(open(client, &blob, &IID_SPATIAL_STREAM, &mut stream), S_OK);
            let object: unsafe extern "win64" fn(*mut c_void, u32, Out) -> i32 = method(stream, 10);
            let (mut left, mut other) = (null, null);
            assert_eq!(object(stream, 2, &mut left), S_OK);
            assert_eq!(object(stream, 2, &mut other), E_OBJECT_ACTIVE);
            assert_eq!(object(stream, 8, &mut other), E_NO_SUCH_OBJECT, "not in the mask");
            assert_eq!(method::<Plain>(stream, 5)(stream), S_OK);

            // The event comes without the device having taken anything, and again after an update.
            let begin: unsafe extern "win64" fn(*mut c_void, *mut u32, *mut u32) -> i32 = method(stream, 8);
            let buffer: unsafe extern "win64" fn(*mut c_void, *mut *mut f32, *mut u32) -> i32 = method(left, 3);
            for _ in 0..2 {
                assert_eq!(handles::wait(&[event], false, 2000), handles::WAIT_OBJECT_0);
                let (mut dynamic, mut frames, mut p, mut bytes) = (9, 0, std::ptr::null_mut(), 0);
                assert_eq!(begin(stream, &mut dynamic, &mut frames), S_OK);
                assert_eq!(buffer(left, &mut p, &mut bytes), S_OK);
                assert_eq!((dynamic, frames, bytes), (0, 480, 1920));
                std::slice::from_raw_parts_mut(p, 480).fill(0.25);
                assert_eq!(method::<Plain>(stream, 9)(stream), S_OK);
            }
            let mut out = [9.0; 2 * 1000];
            pull(&mut out);
            assert_eq!((out[0], out[1]), (0.25, 0.0), "left only");
            assert_eq!((out[2 * 959], out[2 * 960]), (0.25, 0.0), "two updates, then silence");

            // With a longer reserve the title is asked until that much waits, and no more.
            RESERVE.store(reserve(24_000.0, 480, None), Relaxed);
            let mut updates = 0;
            while handles::wait(&[event], false, 300) == handles::WAIT_OBJECT_0 {
                assert_eq!(begin(stream, &mut 0, &mut 0), S_OK);
                assert_eq!(method::<Plain>(stream, 9)(stream), S_OK);
                updates += 1;
                assert!(updates <= 5, "more than the reserve");
            }
            RESERVE.store(AHEAD, Relaxed);
            assert_eq!(lock(&lock(&STREAMS)[0].state).ready.len(), 5 * PERIOD);

            type Release = unsafe extern "win64" fn(*mut c_void) -> u32;
            for o in [left, stream, formats, client, plain, device, list, e] {
                assert_eq!(method::<Release>(o, 2)(o), 0);
            }
            assert!(lock(&STREAMS).is_empty());
        }
    }
}
