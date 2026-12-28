//! kernel32's files: open, read, write (overlapped as synchronous at its
//! offset), seek, size, information, attributes, times, directory search,
//! create, delete, move, copy, links, and the console's standard handles.
//!
//! Paths: `\` becomes `/`; `Z:` is the host's root, as under Wine; another
//! drive letter X maps to `$SILICA_MAC_DRIVE_X` (or stays a relative
//! folder `X:`). The title's own path mapping is the HLE's (`files.rs`),
//! which runs above this.

use super::handles::{self, Kind};
use super::{set_last_error, wide_to_string, write_wide};
use std::ffi::{CStr, c_char};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::PathBuf;

pub fn host_path(windows: &str) -> PathBuf {
    let p = windows.replace('\\', "/");
    let p = p.strip_prefix("//?/").unwrap_or(&p).to_string();
    let b = p.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let letter = b[0].to_ascii_uppercase() as char;
        let rest = &p[2..];
        if letter == 'Z' {
            return PathBuf::from(if rest.is_empty() { "/" } else { rest });
        }
        // The HLE's drives (`G:` the package, `T:` temporary files), as under Wine.
        if let Some(root) = silica_hle::modules::files::drive_root(letter) {
            return root.join(rest.trim_start_matches('/'));
        }
        if let Ok(root) = std::env::var(format!("SILICA_MAC_DRIVE_{letter}")) {
            return PathBuf::from(root).join(rest.trim_start_matches('/'));
        }
    }
    PathBuf::from(p)
}

fn error_of(e: &std::io::Error) -> u32 {
    match e.kind() {
        std::io::ErrorKind::NotFound => 2,
        std::io::ErrorKind::PermissionDenied => 5,
        std::io::ErrorKind::AlreadyExists => 183,
        std::io::ErrorKind::DirectoryNotEmpty => 145,
        _ => 31, // ERROR_GEN_FAILURE
    }
}

fn file_of<'a>(h: usize) -> Option<&'a mut std::fs::File> {
    let o = handles::get(std_handle(h))?;
    match o.kind_mut() {
        Kind::File { file, .. } => Some(file),
        _ => None,
    }
}

const INVALID: usize = usize::MAX;

fn open(name: &str, access: u32, disposition: u32, flags: u32) -> usize {
    let path = host_path(name);
    let write = access & (0x4000_0000 | 0x1000_0000 | 0x2 | 0x4 | 0x100) != 0;
    let append = access & 0x4 != 0 && access & 0x2 == 0;
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    if write {
        o.write(true);
    }
    match disposition {
        1 => {
            o.write(true).create_new(true);
        }
        2 => {
            o.write(true).create(true).truncate(true);
        }
        4 => {
            if write {
                o.create(true);
            }
        }
        5 => {
            o.write(true).truncate(true);
        }
        _ => {}
    }
    let existed = path.exists();
    let r = if flags & 0x0200_0000 != 0 && path.is_dir() { std::fs::File::open(&path) } else { o.open(&path) };
    match r {
        Ok(file) => {
            set_last_error(if existed && matches!(disposition, 2 | 4) { 183 } else { 0 });
            handles::new(Kind::File { file, path: path.display().to_string(), append })
        }
        Err(e) => {
            set_last_error(if e.kind() == std::io::ErrorKind::NotFound && !path.parent().is_none_or(|p| p.as_os_str().is_empty() || p.exists()) { 3 } else { error_of(&e) });
            INVALID
        }
    }
}
pub unsafe extern "win64" fn create_file_w(name: *const u16, access: u32, _share: u32, _sec: usize, disposition: u32, flags: u32, _t: usize) -> usize {
    open(&wide_to_string(name), access, disposition, flags)
}
pub unsafe extern "win64" fn create_file_a(name: *const c_char, access: u32, _share: u32, _sec: usize, disposition: u32, flags: u32, _t: usize) -> usize {
    // SAFETY: the caller's name.
    open(&unsafe { CStr::from_ptr(name) }.to_string_lossy(), access, disposition, flags)
}
pub unsafe extern "win64" fn create_file2(name: *const u16, access: u32, _share: u32, disposition: u32, params: *const u32) -> usize {
    // CREATEFILE2_EXTENDED_PARAMETERS: dwSize, dwFileAttributes, dwFileFlags, ...
    // SAFETY: the caller's parameter block, when given.
    let flags = if params.is_null() { 0 } else { unsafe { *params.add(2) } };
    open(&wide_to_string(name), access, disposition, flags)
}

/// OVERLAPPED: Internal, InternalHigh, Offset, OffsetHigh, hEvent.
unsafe fn overlapped_offset(ov: *mut u64) -> Option<u64> {
    if ov.is_null() {
        return None;
    }
    // SAFETY: the caller's OVERLAPPED.
    Some(unsafe { *(ov.add(2) as *const u64) })
}
unsafe fn overlapped_done(ov: *mut u64, n: usize) {
    if ov.is_null() {
        return;
    }
    // SAFETY: as above.
    unsafe {
        *ov = 0;
        *ov.add(1) = n as u64;
        let event = *ov.add(3) as usize;
        if event != 0 {
            super::sync::set_event(event);
        }
    }
}

pub unsafe extern "win64" fn read_file(h: usize, buf: *mut u8, n: u32, read: *mut u32, ov: *mut u64) -> i32 {
    let Some(f) = file_of(h) else {
        set_last_error(6);
        return 0;
    };
    // SAFETY: the caller's buffer of `n` bytes.
    let b = unsafe { std::slice::from_raw_parts_mut(buf, n as usize) };
    // The kernel's writes do not fault into the write tracking: they fail on
    // a guarded page, and unguarded ones would go unseen.
    let _writing = silica_gpu::kernel_will_write(buf as usize, n as usize);
    // SAFETY: the caller's OVERLAPPED or null.
    let r = match unsafe { overlapped_offset(ov) } {
        Some(at) => f.read_at(b, at),
        None => f.read(b),
    };
    match r {
        Ok(k) => {
            if !read.is_null() {
                // SAFETY: the caller's out pointer.
                unsafe { *read = k as u32 };
            }
            // SAFETY: as above.
            unsafe { overlapped_done(ov, k) };
            1
        }
        Err(e) => {
            set_last_error(error_of(&e));
            0
        }
    }
}
pub unsafe extern "win64" fn write_file(h: usize, buf: *const u8, n: u32, written: *mut u32, ov: *mut u64) -> i32 {
    // SAFETY: the caller's buffer of `n` bytes.
    let b = unsafe { std::slice::from_raw_parts(buf, n as usize) };
    let Some(f) = file_of(h) else {
        set_last_error(6);
        return 0;
    };
    // SAFETY: as in read_file.
    let r = match unsafe { overlapped_offset(ov) } {
        Some(at) => f.write_at(b, at),
        None => f.write(b),
    };
    match r {
        Ok(k) => {
            if !written.is_null() {
                // SAFETY: the caller's out pointer.
                unsafe { *written = k as u32 };
            }
            // SAFETY: as above.
            unsafe { overlapped_done(ov, k) };
            1
        }
        Err(e) => {
            set_last_error(error_of(&e));
            0
        }
    }
}
fn seek(h: usize, distance: i64, method: u32) -> Option<u64> {
    let f = file_of(h)?;
    let to = match method {
        0 => SeekFrom::Start(distance as u64),
        1 => SeekFrom::Current(distance),
        _ => SeekFrom::End(distance),
    };
    f.seek(to).ok()
}
pub unsafe extern "win64" fn set_file_pointer(h: usize, low: i32, high: *mut i32, method: u32) -> u32 {
    // SAFETY: the caller's high word, when given.
    let distance = if high.is_null() { i64::from(low) } else { (i64::from(unsafe { *high }) << 32) | i64::from(low as u32) };
    match seek(h, distance, method) {
        Some(p) => {
            if !high.is_null() {
                // SAFETY: the caller's in-out pointer.
                unsafe { *high = (p >> 32) as i32 };
            }
            p as u32
        }
        None => {
            set_last_error(131); // ERROR_NEGATIVE_SEEK
            u32::MAX
        }
    }
}
pub unsafe extern "win64" fn set_file_pointer_ex(h: usize, distance: i64, new: *mut i64, method: u32) -> i32 {
    match seek(h, distance, method) {
        Some(p) => {
            if !new.is_null() {
                // SAFETY: the caller's out pointer.
                unsafe { *new = p as i64 };
            }
            1
        }
        None => 0,
    }
}
pub unsafe extern "win64" fn file_size_ex(h: usize, size: *mut i64) -> i32 {
    match file_of(h).and_then(|f| f.metadata().ok()) {
        Some(m) => {
            // SAFETY: the caller's out pointer.
            unsafe { *size = m.len() as i64 };
            1
        }
        None => 0,
    }
}
fn filetime(t: std::io::Result<std::time::SystemTime>) -> u64 {
    t.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as u64 / 100 + 116_444_736_000_000_000)
}
fn attributes(m: &std::fs::Metadata) -> u32 {
    let mut a = if m.is_dir() { 0x10 } else { 0x20 };
    if m.permissions().readonly() {
        a |= 1;
    }
    a
}
pub unsafe extern "win64" fn file_information(h: usize, out: *mut u32) -> i32 {
    let Some(m) = file_of(h).and_then(|f| f.metadata().ok()) else { return 0 };
    // SAFETY: the caller's BY_HANDLE_FILE_INFORMATION (13 words).
    unsafe {
        *out = attributes(&m);
        for (i, t) in [filetime(m.created()), filetime(m.accessed()), filetime(m.modified())].into_iter().enumerate() {
            *(out.add(1 + 2 * i) as *mut u64) = t;
        }
        *out.add(7) = m.dev() as u32;
        *out.add(8) = (m.len() >> 32) as u32;
        *out.add(9) = m.len() as u32;
        *out.add(10) = m.nlink() as u32;
        *out.add(11) = (m.ino() >> 32) as u32;
        *out.add(12) = m.ino() as u32;
    }
    1
}
pub unsafe extern "win64" fn get_file_time(h: usize, c: *mut u64, a: *mut u64, w: *mut u64) -> i32 {
    let Some(m) = file_of(h).and_then(|f| f.metadata().ok()) else { return 0 };
    for (p, t) in [(c, m.created()), (a, m.accessed()), (w, m.modified())] {
        if !p.is_null() {
            // SAFETY: the caller's FILETIME.
            unsafe { *p = filetime(t) };
        }
    }
    1
}
pub extern "win64" fn set_file_time(h: usize, _c: usize, _a: usize, _w: usize) -> i32 {
    i32::from(file_of(h).is_some())
}
fn attributes_of(path: &str) -> u32 {
    match std::fs::metadata(host_path(path)) {
        Ok(m) => attributes(&m),
        Err(e) => {
            set_last_error(error_of(&e));
            u32::MAX
        }
    }
}
pub unsafe extern "win64" fn get_attributes_w(name: *const u16) -> u32 {
    attributes_of(&wide_to_string(name))
}
pub unsafe extern "win64" fn get_attributes_a(name: *const c_char) -> u32 {
    // SAFETY: the caller's name.
    attributes_of(&unsafe { CStr::from_ptr(name) }.to_string_lossy())
}
pub unsafe extern "win64" fn get_attributes_ex_w(name: *const u16, _level: u32, out: *mut u32) -> i32 {
    match std::fs::metadata(host_path(&wide_to_string(name))) {
        Ok(m) => {
            // SAFETY: the caller's WIN32_FILE_ATTRIBUTE_DATA (9 words).
            unsafe {
                *out = attributes(&m);
                for (i, t) in [filetime(m.created()), filetime(m.accessed()), filetime(m.modified())].into_iter().enumerate() {
                    *(out.add(1 + 2 * i) as *mut u64) = t;
                }
                *out.add(7) = (m.len() >> 32) as u32;
                *out.add(8) = m.len() as u32;
            }
            1
        }
        Err(e) => {
            set_last_error(error_of(&e));
            0
        }
    }
}
pub unsafe extern "win64" fn set_attributes_w(name: *const u16, _a: u32) -> i32 {
    i32::from(host_path(&wide_to_string(name)).exists())
}

/// Fills a WIN32_FIND_DATAW (592 bytes) for `path`.
unsafe fn find_data(path: &std::path::Path, out: *mut u8) {
    let m = std::fs::metadata(path).ok();
    // SAFETY: the caller's WIN32_FIND_DATAW.
    unsafe {
        std::ptr::write_bytes(out, 0, 592);
        let w = out as *mut u32;
        if let Some(m) = &m {
            *w = attributes(m);
            for (i, t) in [filetime(m.created()), filetime(m.accessed()), filetime(m.modified())].into_iter().enumerate() {
                (w.add(1 + 2 * i) as *mut u64).write_unaligned(t);
            }
            *w.add(7) = (m.len() >> 32) as u32;
            *w.add(8) = m.len() as u32;
        }
        let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        write_wide(out.add(44) as *mut u16, 260, &name);
    }
}
fn find(pattern: &str, out: *mut u8) -> usize {
    let p = host_path(pattern);
    let (dir, mask) = match p.file_name().map(|n| n.to_string_lossy().into_owned()) {
        Some(m) if m.contains('*') || m.contains('?') => (p.parent().map(PathBuf::from).unwrap_or_default(), m),
        _ => (p.parent().map(PathBuf::from).unwrap_or_default(), p.file_name().map_or("*".into(), |n| n.to_string_lossy().into_owned())),
    };
    let dir = if dir.as_os_str().is_empty() { PathBuf::from(".") } else { dir };
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    entries.retain(|e| wildcard(&mask, &e.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()));
    entries.sort();
    let Some(first) = entries.first().cloned() else {
        set_last_error(2);
        return INVALID;
    };
    // SAFETY: the caller's WIN32_FIND_DATAW.
    unsafe { find_data(&first, out) };
    handles::new(Kind::Find { entries, next: 1 })
}
fn wildcard(mask: &str, name: &str) -> bool {
    let mask = mask.to_lowercase();
    let (m, n): (Vec<char>, Vec<char>) = (mask.chars().collect(), name.chars().collect());
    fn go(m: &[char], n: &[char]) -> bool {
        match (m.first(), n.first()) {
            (None, None) => true,
            (Some('*'), _) => go(&m[1..], n) || (!n.is_empty() && go(m, &n[1..])),
            (Some('?'), Some(_)) => go(&m[1..], &n[1..]),
            (Some(a), Some(b)) if a == b => go(&m[1..], &n[1..]),
            _ => m == ['*', '.', '*'] || m == ['*'],
        }
    }
    go(&m, &n)
}
pub unsafe extern "win64" fn find_first_w(pattern: *const u16, out: *mut u8) -> usize {
    find(&wide_to_string(pattern), out)
}
pub unsafe extern "win64" fn find_first_ex_w(pattern: *const u16, _level: u32, out: *mut u8, _op: u32, _filter: usize, _flags: u32) -> usize {
    find(&wide_to_string(pattern), out)
}
pub unsafe extern "win64" fn find_next_w(h: usize, out: *mut u8) -> i32 {
    let Some(o) = handles::get(h) else { return 0 };
    let Kind::Find { entries, next } = o.kind_mut() else { return 0 };
    match entries.get(*next) {
        Some(p) => {
            *next += 1;
            // SAFETY: the caller's WIN32_FIND_DATAW.
            unsafe { find_data(p, out) };
            1
        }
        None => {
            set_last_error(18); // ERROR_NO_MORE_FILES
            0
        }
    }
}
pub extern "win64" fn find_close(h: usize) -> i32 {
    i32::from(handles::close(h))
}
fn result(r: std::io::Result<()>) -> i32 {
    match r {
        Ok(()) => 1,
        Err(e) => {
            set_last_error(error_of(&e));
            0
        }
    }
}
pub unsafe extern "win64" fn create_directory_w(name: *const u16, _sec: usize) -> i32 {
    result(std::fs::create_dir(host_path(&wide_to_string(name))))
}
pub unsafe extern "win64" fn remove_directory_w(name: *const u16) -> i32 {
    result(std::fs::remove_dir(host_path(&wide_to_string(name))))
}
pub unsafe extern "win64" fn delete_file_w(name: *const u16) -> i32 {
    result(std::fs::remove_file(host_path(&wide_to_string(name))))
}
pub unsafe extern "win64" fn move_file_ex_w(from: *const u16, to: *const u16, flags: u32) -> i32 {
    let (f, t) = (host_path(&wide_to_string(from)), host_path(&wide_to_string(to)));
    if flags & 1 == 0 && t.exists() {
        set_last_error(183);
        return 0;
    }
    result(std::fs::rename(f, t))
}
pub unsafe extern "win64" fn copy_file2(from: *const u16, to: *const u16, _params: usize) -> i32 {
    // An HRESULT: S_OK, or the error as HRESULT_FROM_WIN32.
    match std::fs::copy(host_path(&wide_to_string(from)), host_path(&wide_to_string(to))) {
        Ok(_) => 0,
        Err(e) => (0x8007_0000u32 | error_of(&e)) as i32,
    }
}
pub unsafe extern "win64" fn create_hard_link_w(new: *const u16, existing: *const u16, _sec: usize) -> i32 {
    result(std::fs::hard_link(host_path(&wide_to_string(existing)), host_path(&wide_to_string(new))))
}
pub unsafe extern "win64" fn create_symbolic_link_w(link: *const u16, target: *const u16, _flags: u32) -> u8 {
    u8::from(std::os::unix::fs::symlink(host_path(&wide_to_string(target)), host_path(&wide_to_string(link))).is_ok())
}
pub extern "win64" fn flush_file_buffers(h: usize) -> i32 {
    file_of(h).map_or(0, |f| i32::from(f.sync_data().is_ok()))
}
pub extern "win64" fn set_end_of_file(h: usize) -> i32 {
    file_of(h).map_or(0, |f| match f.stream_position() {
        Ok(p) => i32::from(f.set_len(p).is_ok()),
        Err(_) => 0,
    })
}
pub unsafe extern "win64" fn disk_free_space_ex_w(_dir: *const u16, free: *mut u64, total: *mut u64, total_free: *mut u64) -> i32 {
    // What the console asks for room it has; a large constant, as the HLE reports for its storage.
    for (p, v) in [(free, 512u64 << 30), (total, 1024 << 30), (total_free, 512 << 30)] {
        if !p.is_null() {
            // SAFETY: the caller's out pointers.
            unsafe { *p = v };
        }
    }
    1
}
pub unsafe extern "win64" fn temp_path_w(n: u32, buf: *mut u16) -> u32 {
    let t = std::env::temp_dir().display().to_string();
    let t = if t.ends_with('/') { t } else { t + "/" };
    write_wide(buf, n as usize, &t) as u32
}

// ---- the console ----
fn std_handle(h: usize) -> usize {
    static STD: std::sync::OnceLock<[usize; 3]> = std::sync::OnceLock::new();
    let std = STD.get_or_init(|| {
        use std::os::fd::FromRawFd;
        [0, 1, 2].map(|fd| {
            // SAFETY: a duplicate of a standard descriptor, owned by the File.
            let file = unsafe { std::fs::File::from_raw_fd(libc_dup(fd)) };
            handles::new(Kind::File { file, path: format!("<fd {fd}>"), append: true })
        })
    });
    match h {
        0x10000 => std[0],
        0x10001 => std[1],
        0x10002 => std[2],
        _ => h,
    }
}
unsafe extern "C" {
    #[link_name = "dup"]
    fn libc_dup_raw(fd: i32) -> i32;
}
fn libc_dup(fd: i32) -> i32 {
    // SAFETY: duplicates a descriptor of ours.
    unsafe { libc_dup_raw(fd) }
}
/// GetStdHandle: -10 input, -11 output, -12 error, as pseudo handles std_handle resolves.
pub extern "win64" fn get_std_handle(n: u32) -> usize {
    match n as i32 {
        -10 => 0x10000,
        -11 => 0x10001,
        -12 => 0x10002,
        _ => INVALID,
    }
}
pub unsafe extern "win64" fn write_console_w(h: usize, buf: *const u16, n: u32, written: *mut u32, _r: usize) -> i32 {
    // SAFETY: the caller's `n` characters.
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(buf, n as usize) });
    let ok = file_of(h).is_some_and(|f| f.write_all(s.as_bytes()).is_ok());
    if !written.is_null() {
        // SAFETY: the caller's out pointer.
        unsafe { *written = n };
    }
    i32::from(ok)
}
pub extern "win64" fn console_info(_h: usize, _out: usize) -> i32 {
    0
}
pub extern "win64" fn console_window() -> usize {
    0
}
pub extern "win64" fn fail0() -> i32 {
    set_last_error(1);
    0
}

pub fn resolve(sym: &str) -> Option<usize> {
    Some(match sym {
        "CreateFileW" => create_file_w as *const () as usize,
        "CreateFileA" => create_file_a as *const () as usize,
        "CreateFile2" => create_file2 as *const () as usize,
        "ReadFile" => read_file as *const () as usize,
        "WriteFile" => write_file as *const () as usize,
        "SetFilePointer" => set_file_pointer as *const () as usize,
        "SetFilePointerEx" => set_file_pointer_ex as *const () as usize,
        "GetFileSizeEx" => file_size_ex as *const () as usize,
        "GetFileInformationByHandle" => file_information as *const () as usize,
        "GetFileTime" => get_file_time as *const () as usize,
        "SetFileTime" => set_file_time as *const () as usize,
        "GetFileAttributesW" => get_attributes_w as *const () as usize,
        "GetFileAttributesA" => get_attributes_a as *const () as usize,
        "GetFileAttributesExW" => get_attributes_ex_w as *const () as usize,
        "SetFileAttributesW" => set_attributes_w as *const () as usize,
        "FindFirstFileW" => find_first_w as *const () as usize,
        "FindFirstFileExW" => find_first_ex_w as *const () as usize,
        "FindNextFileW" => find_next_w as *const () as usize,
        "FindClose" => find_close as *const () as usize,
        "CreateDirectoryW" => create_directory_w as *const () as usize,
        "RemoveDirectoryW" => remove_directory_w as *const () as usize,
        "DeleteFileW" => delete_file_w as *const () as usize,
        "MoveFileExW" => move_file_ex_w as *const () as usize,
        "CopyFile2" => copy_file2 as *const () as usize,
        "CreateHardLinkW" => create_hard_link_w as *const () as usize,
        "CreateSymbolicLinkW" => create_symbolic_link_w as *const () as usize,
        "FlushFileBuffers" => flush_file_buffers as *const () as usize,
        "SetEndOfFile" => set_end_of_file as *const () as usize,
        "GetDiskFreeSpaceExW" => disk_free_space_ex_w as *const () as usize,
        "GetTempPathW" => temp_path_w as *const () as usize,
        "GetStdHandle" => get_std_handle as *const () as usize,
        "WriteConsoleW" => write_console_w as *const () as usize,
        "GetConsoleScreenBufferInfo" => console_info as *const () as usize,
        "GetConsoleWindow" => console_window as *const () as usize,
        "SetNamedPipeHandleState" | "WaitNamedPipeW" => fail0 as *const () as usize,
        _ => return None,
    })
}
