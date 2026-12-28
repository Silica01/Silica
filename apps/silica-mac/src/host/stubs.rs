//! The system calls there is nothing behind on the Mac, or nothing the
//! title needs offline: they answer as Windows does on a machine without the
//! service (no network for WinHTTP and getaddrinfo, no certificate stores,
//! no registry keys, no WinRT activation, no COM class but the audio
//! devices, which are crate::host's audio.rs), so the title
//! takes its own fallback paths, as it does under Wine with the HLE's
//! network module refusing traffic. Real: random bytes (BCryptGenRandom),
//! GUIDs, event tracing as a no-op, and a stand-in for the `ntuser` window
//! calls (the window is stage 5's).

use super::set_last_error;
use std::ffi::c_void;

const E_NOTIMPL: i32 = 0x8000_4001_u32 as i32;
const REGDB_E_CLASSNOTREG: i32 = 0x8004_0154_u32 as i32;
const CLASS_E_CLASSNOTAVAILABLE: i32 = 0x8004_0111_u32 as i32;

pub extern "win64" fn s_ok0() -> i32 {
    0
}
pub extern "win64" fn s_ok(_a: usize, _b: usize, _c: usize, _d: usize) -> i32 {
    0
}
pub extern "win64" fn not_implemented(_a: usize, _b: usize, _c: usize, _d: usize) -> i32 {
    E_NOTIMPL
}
pub unsafe extern "win64" fn co_create_instance(clsid: usize, _outer: usize, _ctx: u32, iid: usize, out: *mut usize) -> i32 {
    // SAFETY: the caller's ids and out pointer: the audio devices are the one class there is.
    if let Some(r) = unsafe { super::audio::create(clsid as *const _, iid as *const _, out.cast()) } {
        return r;
    }
    if !out.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *out = 0 };
    }
    REGDB_E_CLASSNOTREG
}
pub unsafe extern "win64" fn ro_get_activation_factory(_class: usize, _iid: usize, out: *mut usize) -> i32 {
    if !out.is_null() {
        // SAFETY: as above.
        unsafe { *out = 0 };
    }
    CLASS_E_CLASSNOTAVAILABLE
}
pub unsafe extern "win64" fn co_get_apartment_type(kind: *mut i32, qualifier: *mut i32) -> i32 {
    // SAFETY: the caller's out pointers: the multithreaded apartment.
    unsafe {
        *kind = 1;
        *qualifier = 0;
    }
    0
}
pub unsafe extern "win64" fn out_null(_a: usize, out: *mut usize) -> i32 {
    if !out.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *out = 0 };
    }
    E_NOTIMPL
}
pub unsafe extern "win64" fn get_restricted_error_info(out: *mut usize) -> i32 {
    // SAFETY: as above: no error information (S_FALSE).
    unsafe { *out = 0 };
    1
}
pub extern "win64" fn true4(_a: usize, _b: usize, _c: usize, _d: usize) -> i32 {
    1
}
pub extern "win64" fn false4(_a: usize, _b: usize, _c: usize, _d: usize) -> i32 {
    0
}
pub unsafe extern "win64" fn co_create_guid(g: *mut u8) -> i32 {
    unsafe extern "C" {
        fn getentropy(buf: *mut c_void, n: usize) -> i32;
    }
    // SAFETY: the caller's 16-byte GUID, made a version 4 one.
    unsafe {
        getentropy(g.cast(), 16);
        *g.add(7) = (*g.add(7) & 0x0f) | 0x40;
        *g.add(8) = (*g.add(8) & 0x3f) | 0x80;
    }
    0
}
pub unsafe extern "win64" fn string_from_guid2(g: *const u8, buf: *mut u16, n: i32) -> i32 {
    // SAFETY: the caller's GUID.
    let s = unsafe {
        let d1 = *(g as *const u32);
        let d2 = *(g.add(4) as *const u16);
        let d3 = *(g.add(6) as *const u16);
        let d4 = std::slice::from_raw_parts(g.add(8), 8);
        format!(
            "{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]
        )
    };
    if n < 39 {
        return 0;
    }
    super::write_wide(buf, n as usize, &s);
    39
}
pub unsafe extern "win64" fn prop_variant_clear(v: *mut u8) -> i32 {
    // SAFETY: the caller's PROPVARIANT (24 bytes); nothing of ours is in one.
    unsafe { std::ptr::write_bytes(v, 0, 24) };
    0
}
/// A registration handle for the app-state calls: a unique nonzero word.
pub unsafe extern "win64" fn register_notification(_cb: usize, _ctx: usize, out: *mut usize) -> u32 {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0x7a11_0000);
    if !out.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *out = NEXT.fetch_add(16, std::sync::atomic::Ordering::Relaxed) };
    }
    0
}
pub extern "win64" fn nothing(_a: usize) {}

// ---- registry: no keys ----
pub extern "win64" fn reg_not_found(_a: usize, _b: usize, _c: usize, _d: usize, _e: usize, _f: usize) -> i32 {
    2 // ERROR_FILE_NOT_FOUND
}
pub extern "win64" fn reg_close(_k: usize) -> i32 {
    0
}

// ---- event tracing: registered, writes nothing ----
pub unsafe extern "win64" fn event_register(_guid: usize, _cb: usize, _ctx: usize, handle: *mut u64) -> u32 {
    // SAFETY: the caller's REGHANDLE.
    unsafe { *handle = 0x6576_0001 };
    0
}
pub extern "win64" fn zero_u32(_a: usize, _b: usize, _c: usize, _d: usize, _e: usize) -> u32 {
    0
}
pub unsafe extern "win64" fn register_trace_guids(_cb: usize, _ctx: usize, _g: usize, _n: u32, _r: usize, _m: usize, _res: usize, handle: *mut u64) -> u32 {
    // SAFETY: the caller's TRACEHANDLE.
    unsafe { *handle = 0x7472_0001 };
    0
}

// ---- network and certificates: none ----
pub extern "win64" fn winhttp_null(_a: usize, _b: usize, _c: usize, _d: usize, _e: usize) -> usize {
    set_last_error(12029); // ERROR_WINHTTP_CANNOT_CONNECT
    0
}
pub extern "win64" fn getaddrinfo(_n: usize, _s: usize, _h: usize, out: *mut usize) -> i32 {
    if !out.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *out = 0 };
    }
    11001 // WSAHOST_NOT_FOUND
}
pub extern "win64" fn cert_null(_a: usize, _b: usize, _c: usize, _d: usize, _e: usize, _f: usize) -> usize {
    set_last_error(0x8009_2004); // CRYPT_E_NOT_FOUND
    0
}

// ---- bcrypt: the random number generator ----
pub unsafe extern "win64" fn bcrypt_open(out: *mut usize, _alg: usize, _impl: usize, _flags: u32) -> i32 {
    // SAFETY: the caller's out pointer.
    unsafe { *out = 0xbc_0001 };
    0
}
pub unsafe extern "win64" fn bcrypt_gen_random(_alg: usize, buf: *mut u8, n: u32, _flags: u32) -> i32 {
    unsafe extern "C" {
        fn getentropy(buf: *mut c_void, n: usize) -> i32;
    }
    // getentropy gives at most 256 bytes a call.
    let mut done = 0;
    while done < n as usize {
        let k = (n as usize - done).min(256);
        // SAFETY: the caller's buffer of `n` bytes.
        unsafe { getentropy(buf.add(done).cast(), k) };
        done += k;
    }
    0
}

// ---- ntuser: a stand-in window until stage 5 ----
pub extern "win64" fn register_class(_wc: usize) -> u16 {
    0xc001
}
pub extern "win64" fn create_window(_e: u32, _c: usize, _n: usize, _s: u32, _x: i32, _y: i32, _w: i32, _h: i32, _p: usize, _m: usize, _i: usize, _l: usize) -> usize {
    0x5_0001
}
pub extern "win64" fn def_window_proc(_h: usize, _m: u32, _w: usize, _l: isize) -> isize {
    0
}
pub extern "win64" fn peek_message(_msg: usize, _h: usize, _a: u32, _b: u32, _r: u32) -> i32 {
    0
}

// ---- Winsock by ordinal: started, but no network ----
pub extern "win64" fn wsa_startup(_v: u16, data: *mut u8) -> i32 {
    if !data.is_null() {
        // SAFETY: the caller's WSADATA (408 bytes); version 2.2.
        unsafe {
            std::ptr::write_bytes(data, 0, 408);
            *(data as *mut u16) = 0x0202;
            *(data.add(2) as *mut u16) = 0x0202;
        }
    }
    0
}
thread_local! {
    static WSA_ERROR: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}
pub extern "win64" fn wsa_last_error() -> i32 {
    WSA_ERROR.with(|e| e.get())
}
/// A socket call that fails: WSAENETDOWN, and SOCKET_ERROR / INVALID_SOCKET.
pub extern "win64" fn net_down(_a: usize, _b: usize, _c: usize, _d: usize, _e: usize, _f: usize) -> isize {
    WSA_ERROR.with(|e| e.set(10050));
    -1
}
pub extern "win64" fn net_down_null(_a: usize, _b: usize, _c: usize) -> usize {
    WSA_ERROR.with(|e| e.set(11001));
    0
}
pub extern "win64" fn htons(v: u16) -> u16 {
    v.to_be()
}
pub extern "win64" fn htonl(v: u32) -> u32 {
    v.to_be()
}
pub extern "win64" fn fd_is_set(_s: usize, _set: usize) -> i32 {
    0
}
pub unsafe extern "win64" fn gethostname(buf: *mut u8, n: i32) -> i32 {
    let name = b"silica-mac\0";
    if (n as usize) < name.len() {
        return net_down(0, 0, 0, 0, 0, 0) as i32;
    }
    // SAFETY: the caller's buffer of `n` bytes.
    unsafe { std::ptr::copy_nonoverlapping(name.as_ptr(), buf, name.len()) };
    0
}
pub extern "win64" fn inet_addr(_s: usize) -> u32 {
    u32::MAX // INADDR_NONE
}
/// ws2_32's exports by ordinal: the ones the title's DLLs import.
fn winsock(ordinal: u32) -> Option<usize> {
    Some(match ordinal {
        1 | 2 | 3 | 4 | 5 | 6 | 7 | 10 | 13 | 16 | 17 | 18 | 19 | 20 | 21 | 22 | 23 => net_down as *const () as usize,
        8 | 14 => htonl as *const () as usize,       // htonl, ntohl
        9 | 15 => htons as *const () as usize,       // htons, ntohs
        11 => inet_addr as *const () as usize,
        12 | 51 | 52 => net_down_null as *const () as usize, // inet_ntoa, gethostbyaddr, gethostbyname
        57 => gethostname as *const () as usize,
        111 => wsa_last_error as *const () as usize,
        115 => wsa_startup as *const () as usize,
        116 => s_ok0 as *const () as usize,         // WSACleanup
        151 => fd_is_set as *const () as usize,     // __WSAFDIsSet
        _ => return None,
    })
}
/// XAudio2Create (xaudio2_9 #1): no audio device until stage 5.
pub unsafe extern "win64" fn xaudio2_create(out: *mut usize, _flags: u32, _proc: u32) -> i32 {
    if !out.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *out = 0 };
    }
    0x8889_0004_u32 as i32 // XAUDIO2_E_DEVICE_INVALIDATED
}

pub fn resolve(dll: &str, sym: &str) -> Option<usize> {
    let d = dll.to_ascii_lowercase();
    if let Some(o) = sym.strip_prefix('#').and_then(|o| o.parse::<u32>().ok()) {
        return match d.as_str() {
            "ws2_32.dll" => winsock(o),
            "xaudio2_9.dll" if o == 1 => Some(xaudio2_create as *const () as usize),
            _ => None,
        };
    }
    macro_rules! table {
        ($($n:literal => $f:expr,)*) => { match sym { $($n => $f as *const () as usize,)* _ => return None } };
    }
    Some(table! {
        "CoInitializeEx" => s_ok, "CoUninitialize" => nothing, "CoCreateInstance" => co_create_instance,
        "CoGetApartmentType" => co_get_apartment_type, "CoCreateGuid" => co_create_guid,
        "StringFromGUID2" => string_from_guid2, "CoAddRefServerProcess" => true4, "CoReleaseServerProcess" => false4,
        "CoCreateFreeThreadedMarshaler" => out_null, "CoGetContextToken" => out_null, "CoGetObjectContext" => not_implemented,
        "CoGetInterfaceAndReleaseStream" => not_implemented, "CoMarshalInterThreadInterfaceInStream" => not_implemented,
        "PropVariantClear" => prop_variant_clear,
        "RoInitialize" => s_ok, "RoUninitialize" => nothing, "RoGetActivationFactory" => ro_get_activation_factory,
        "RoGetApartmentIdentifier" => not_implemented, "RoRegisterActivationFactories" => not_implemented,
        "RoRevokeActivationFactories" => nothing, "RoRegisterForApartmentShutdown" => not_implemented,
        "RoUnregisterForApartmentShutdown" => s_ok, "RoOriginateError" => false4, "RoTransformError" => false4,
        "GetRestrictedErrorInfo" => get_restricted_error_info, "SetRestrictedErrorInfo" => s_ok,
        "RegisterAppStateChangeNotification" => register_notification,
        "RegisterAppConstrainedChangeNotification" => register_notification,
        "UnregisterAppStateChangeNotification" => nothing, "UnregisterAppConstrainedChangeNotification" => nothing,
        "RegOpenKeyExW" => reg_not_found, "RegOpenKeyW" => reg_not_found, "RegQueryValueExW" => reg_not_found,
        "RegCloseKey" => reg_close,
        "EventRegister" => event_register, "EventUnregister" => zero_u32, "EventSetInformation" => zero_u32,
        "EventWriteTransfer" => zero_u32, "RegisterTraceGuidsW" => register_trace_guids,
        "UnregisterTraceGuids" => zero_u32, "TraceMessage" => zero_u32, "GetTraceEnableFlags" => zero_u32,
        "GetTraceEnableLevel" => zero_u32, "GetTraceLoggerHandle" => zero_u32,
        "WinHttpOpen" => winhttp_null, "WinHttpConnect" => winhttp_null, "WinHttpOpenRequest" => winhttp_null,
        "WinHttpSendRequest" => winhttp_null, "WinHttpReceiveResponse" => winhttp_null,
        "WinHttpQueryDataAvailable" => winhttp_null, "WinHttpReadData" => winhttp_null,
        "WinHttpWriteData" => winhttp_null, "WinHttpQueryHeaders" => winhttp_null, "WinHttpQueryOption" => winhttp_null,
        "WinHttpAddRequestHeaders" => winhttp_null, "WinHttpCrackUrl" => winhttp_null,
        "WinHttpSetOption" => winhttp_null, "WinHttpSetTimeouts" => winhttp_null,
        "WinHttpSetStatusCallback" => winhttp_null, "WinHttpCloseHandle" => true4,
        "getaddrinfo" => getaddrinfo, "freeaddrinfo" => nothing,
        "CertOpenStore" => cert_null, "CertOpenSystemStoreW" => cert_null, "CertFindCertificateInStore" => cert_null,
        "CertFindChainInStore" => cert_null, "CertCloseStore" => true4, "CertFreeCertificateContext" => true4,
        "CertFreeCertificateChain" => nothing, "CryptStringToBinaryW" => false4,
        "BCryptOpenAlgorithmProvider" => bcrypt_open, "BCryptCloseAlgorithmProvider" => s_ok,
        "BCryptGenRandom" => bcrypt_gen_random,
        "RegisterClassExA" => register_class, "CreateWindowExA" => create_window, "DefWindowProcA" => def_window_proc,
        "ShowWindow" => false4, "PeekMessageA" => peek_message, "DispatchMessageA" => s_ok0, "TranslateMessage" => false4,
        "MFCreateSourceReaderFromMediaSource" => not_implemented,
    })
}
