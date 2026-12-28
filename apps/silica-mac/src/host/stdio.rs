//! The UCRT's streams. A `FILE *` is a leaked [`Stream`] of ours (the UCRT's
//! is opaque to callers too), stdin, stdout and stderr made on first ask.

use super::files::host_path;
use super::fmt::{self, Args};
use super::wide_to_string;
use std::ffi::{CStr, c_char};
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU64, Ordering::*};

pub struct Stream {
    file: Option<std::fs::File>,
    std: u8, // 0 a file, 1 stdin, 2 stdout, 3 stderr
    pushed: Vec<u8>,
    eof: bool,
    error: bool,
    owner: AtomicU64,
    depth: u32,
}

fn stream<'a>(f: *mut Stream) -> Option<&'a mut Stream> {
    // SAFETY: FILE pointers are leaked Streams of ours.
    (!f.is_null()).then(|| unsafe { &mut *f })
}

fn std_streams() -> &'static [usize; 3] {
    static S: std::sync::OnceLock<[usize; 3]> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        [1u8, 2, 3].map(|n| {
            Box::into_raw(Box::new(Stream { file: None, std: n, pushed: Vec::new(), eof: false, error: false, owner: AtomicU64::new(0), depth: 0 }))
                as usize
        })
    })
}
pub extern "win64" fn iob(i: u32) -> *mut Stream {
    std_streams()[(i as usize).min(2)] as *mut Stream
}

impl Stream {
    fn read(&mut self, b: &mut [u8]) -> usize {
        let mut n = 0;
        while n < b.len() {
            match self.pushed.pop() {
                Some(c) => {
                    b[n] = c;
                    n += 1;
                }
                None => break,
            }
        }
        let r = match (&mut self.file, self.std) {
            (Some(f), _) => f.read(&mut b[n..]),
            (None, 1) => std::io::stdin().read(&mut b[n..]),
            _ => Ok(0),
        };
        match r {
            Ok(0) if n < b.len() => self.eof = true,
            Ok(k) => n += k,
            Err(_) => self.error = true,
        }
        n
    }
    fn write(&mut self, b: &[u8]) -> usize {
        let r = match (&mut self.file, self.std) {
            (Some(f), _) => f.write_all(b),
            (None, 2) => std::io::stdout().write_all(b),
            (None, 3) => std::io::stderr().write_all(b),
            _ => Ok(()),
        };
        if r.is_err() {
            self.error = true;
            return 0;
        }
        b.len()
    }
}

fn open(path: &str, mode: &str) -> *mut Stream {
    let p = host_path(path);
    let mut o = std::fs::OpenOptions::new();
    let plus = mode.contains('+');
    match mode.chars().next() {
        Some('r') => {
            o.read(true).write(plus);
        }
        Some('w') => {
            o.write(true).create(true).truncate(true).read(plus);
        }
        Some('a') => {
            o.append(true).create(true).read(plus);
        }
        _ => return std::ptr::null_mut(),
    }
    match o.open(&p) {
        Ok(f) => Box::into_raw(Box::new(Stream { file: Some(f), std: 0, pushed: Vec::new(), eof: false, error: false, owner: AtomicU64::new(0), depth: 0 })),
        Err(e) => {
            super::crt::set_errno(if e.kind() == std::io::ErrorKind::NotFound { 2 } else { 13 });
            std::ptr::null_mut()
        }
    }
}
fn narrow(p: *const c_char) -> String {
    // SAFETY: the caller's NUL-terminated string.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
pub unsafe extern "win64" fn fopen(name: *const c_char, mode: *const c_char) -> *mut Stream {
    open(&narrow(name), &narrow(mode))
}
pub unsafe extern "win64" fn fsopen(name: *const c_char, mode: *const c_char, _share: i32) -> *mut Stream {
    open(&narrow(name), &narrow(mode))
}
pub unsafe extern "win64" fn wfopen(name: *const u16, mode: *const u16) -> *mut Stream {
    open(&wide_to_string(name), &wide_to_string(mode))
}
pub unsafe extern "win64" fn wfsopen(name: *const u16, mode: *const u16, _share: i32) -> *mut Stream {
    open(&wide_to_string(name), &wide_to_string(mode))
}
pub unsafe extern "win64" fn fclose(f: *mut Stream) -> i32 {
    match stream(f) {
        Some(s) if s.std == 0 => {
            // SAFETY: a stream of ours, closed once.
            drop(unsafe { Box::from_raw(f) });
            0
        }
        Some(_) => 0,
        None => -1,
    }
}
pub unsafe extern "win64" fn fread(buf: *mut u8, size: usize, n: usize, f: *mut Stream) -> usize {
    let Some(s) = stream(f) else { return 0 };
    if size == 0 {
        return 0;
    }
    // SAFETY: the caller's buffer of size * n bytes.
    let b = unsafe { std::slice::from_raw_parts_mut(buf, size * n) };
    // As ReadFile (files.rs): the kernel writes the buffer itself.
    let _writing = silica_gpu::kernel_will_write(buf as usize, size * n);
    let mut got = 0;
    while got < b.len() {
        let k = s.read(&mut b[got..]);
        if k == 0 {
            break;
        }
        got += k;
    }
    got / size
}
pub unsafe extern "win64" fn fwrite(buf: *const u8, size: usize, n: usize, f: *mut Stream) -> usize {
    let Some(s) = stream(f) else { return 0 };
    if size == 0 {
        return 0;
    }
    // SAFETY: the caller's buffer of size * n bytes.
    s.write(unsafe { std::slice::from_raw_parts(buf, size * n) }) / size
}
pub extern "win64" fn fflush(f: *mut Stream) -> i32 {
    if let Some(s) = stream(f)
        && let Some(file) = &mut s.file
    {
        let _ = file.flush();
    }
    let _ = std::io::stdout().flush();
    0
}
pub extern "win64" fn fgetc(f: *mut Stream) -> i32 {
    let Some(s) = stream(f) else { return -1 };
    let mut b = [0u8];
    if s.read(&mut b) == 1 { i32::from(b[0]) } else { -1 }
}
pub extern "win64" fn fgetwc(f: *mut Stream) -> u16 {
    let Some(s) = stream(f) else { return 0xffff };
    let mut b = [0u8; 2];
    if s.read(&mut b) == 2 { u16::from_le_bytes(b) } else { 0xffff }
}
pub extern "win64" fn ungetc(c: i32, f: *mut Stream) -> i32 {
    let Some(s) = stream(f) else { return -1 };
    if c < 0 {
        return -1;
    }
    s.pushed.push(c as u8);
    s.eof = false;
    c
}
pub extern "win64" fn ungetwc(c: u16, f: *mut Stream) -> u16 {
    let Some(s) = stream(f) else { return 0xffff };
    let [a, b] = c.to_le_bytes();
    s.pushed.push(b);
    s.pushed.push(a);
    c
}
pub extern "win64" fn fputc(c: i32, f: *mut Stream) -> i32 {
    stream(f).map_or(-1, |s| if s.write(&[c as u8]) == 1 { c } else { -1 })
}
pub extern "win64" fn fputwc(c: u16, f: *mut Stream) -> u16 {
    stream(f).map_or(0xffff, |s| if s.write(&c.to_le_bytes()) == 2 { c } else { 0xffff })
}
pub unsafe extern "win64" fn fputs(text: *const c_char, f: *mut Stream) -> i32 {
    // SAFETY: the caller's string.
    let b = unsafe { CStr::from_ptr(text) }.to_bytes();
    stream(f).map_or(-1, |s| if s.write(b) == b.len() { 0 } else { -1 })
}
fn seek(f: *mut Stream, off: i64, whence: i32) -> i32 {
    let Some(s) = stream(f) else { return -1 };
    s.pushed.clear();
    s.eof = false;
    let to = match whence {
        0 => SeekFrom::Start(off as u64),
        1 => SeekFrom::Current(off),
        _ => SeekFrom::End(off),
    };
    match &mut s.file {
        Some(file) => if file.seek(to).is_ok() { 0 } else { -1 },
        None => -1,
    }
}
fn tell(f: *mut Stream) -> i64 {
    let Some(s) = stream(f) else { return -1 };
    let back = s.pushed.len() as i64;
    s.file.as_mut().and_then(|file| file.stream_position().ok()).map_or(-1, |p| p as i64 - back)
}
pub extern "win64" fn fseek(f: *mut Stream, off: i32, whence: i32) -> i32 {
    seek(f, i64::from(off), whence)
}
pub extern "win64" fn fseeki64(f: *mut Stream, off: i64, whence: i32) -> i32 {
    seek(f, off, whence)
}
pub extern "win64" fn ftell(f: *mut Stream) -> i32 {
    tell(f) as i32
}
pub extern "win64" fn ftelli64(f: *mut Stream) -> i64 {
    tell(f)
}
pub unsafe extern "win64" fn fgetpos(f: *mut Stream, pos: *mut i64) -> i32 {
    let p = tell(f);
    // SAFETY: the caller's fpos_t (8 bytes).
    unsafe { *pos = p };
    if p < 0 { -1 } else { 0 }
}
pub unsafe extern "win64" fn fsetpos(f: *mut Stream, pos: *const i64) -> i32 {
    // SAFETY: as above.
    seek(f, unsafe { *pos }, 0)
}
pub extern "win64" fn rewind(f: *mut Stream) {
    seek(f, 0, 0);
    if let Some(s) = stream(f) {
        s.error = false;
    }
}
pub extern "win64" fn ferror(f: *mut Stream) -> i32 {
    stream(f).map_or(0, |s| i32::from(s.error))
}
pub extern "win64" fn setvbuf(_f: *mut Stream, _b: usize, _m: i32, _n: usize) -> i32 {
    0
}
/// `_lock_file`: a reentrant lock of the stream (the owning thread and a depth).
pub extern "win64" fn lock_file(f: *mut Stream) {
    let Some(s) = stream(f) else { return };
    let me = silica_os::thread::current_id();
    loop {
        match s.owner.compare_exchange(0, me, Acquire, Relaxed) {
            Ok(_) => break,
            Err(o) if o == me => break,
            Err(_) => std::thread::yield_now(),
        }
    }
    s.depth += 1;
}
pub extern "win64" fn unlock_file(f: *mut Stream) {
    let Some(s) = stream(f) else { return };
    if s.owner.load(Relaxed) == silica_os::thread::current_id() {
        s.depth -= 1;
        if s.depth == 0 {
            s.owner.store(0, Release);
        }
    }
}
pub unsafe extern "win64" fn stream_buffer_pointers(_f: *mut Stream, base: *mut usize, ptr: *mut usize, count: *mut usize) -> i32 {
    static ZERO: [usize; 3] = [0; 3];
    // SAFETY: the caller's out pointers or null; they get pointers to an empty buffer.
    unsafe {
        for (p, i) in [(base, 0), (ptr, 1), (count, 2)] {
            if !p.is_null() {
                *p = &ZERO[i] as *const usize as usize;
            }
        }
    }
    0
}
pub unsafe extern "win64" fn vfprintf(options: u64, f: *mut Stream, format: *const c_char, _l: usize, va: *const u64) -> i32 {
    let text = fmt::format(&fmt::chars_narrow(format), &mut Args(va), false, options);
    stream(f).map_or(-1, |s| s.write(text.as_bytes()) as i32)
}
pub unsafe extern "win64" fn vfwprintf(options: u64, f: *mut Stream, format: *const u16, _l: usize, va: *const u64) -> i32 {
    let text = fmt::format(&fmt::chars_wide(format), &mut Args(va), true, options);
    let w: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    stream(f).map_or(-1, |s| (s.write(&w) / 2) as i32)
}

pub fn resolve(sym: &str) -> Option<usize> {
    Some(match sym {
        "__acrt_iob_func" => iob as *const () as usize,
        "fopen" => fopen as *const () as usize,
        "_fsopen" => fsopen as *const () as usize,
        "_wfopen" => wfopen as *const () as usize,
        "_wfsopen" => wfsopen as *const () as usize,
        "fclose" => fclose as *const () as usize,
        "fread" => fread as *const () as usize,
        "fwrite" => fwrite as *const () as usize,
        "fflush" => fflush as *const () as usize,
        "fgetc" => fgetc as *const () as usize,
        "fgetwc" => fgetwc as *const () as usize,
        "ungetc" => ungetc as *const () as usize,
        "ungetwc" => ungetwc as *const () as usize,
        "fputc" => fputc as *const () as usize,
        "fputwc" => fputwc as *const () as usize,
        "fputs" => fputs as *const () as usize,
        "fseek" => fseek as *const () as usize,
        "_fseeki64" => fseeki64 as *const () as usize,
        "ftell" => ftell as *const () as usize,
        "_ftelli64" => ftelli64 as *const () as usize,
        "fgetpos" => fgetpos as *const () as usize,
        "fsetpos" => fsetpos as *const () as usize,
        "rewind" => rewind as *const () as usize,
        "ferror" => ferror as *const () as usize,
        "setvbuf" => setvbuf as *const () as usize,
        "_lock_file" => lock_file as *const () as usize,
        "_unlock_file" => unlock_file as *const () as usize,
        "_get_stream_buffer_pointers" => stream_buffer_pointers as *const () as usize,
        "__stdio_common_vfprintf" => vfprintf as *const () as usize,
        "__stdio_common_vfwprintf" => vfwprintf as *const () as usize,
        _ => return None,
    })
}
