//! mac: root signatures without the host's `d3d12.dll`.
//!
//! Natively on macOS there is no `d3d12.dll` to serialize the title's root
//! signatures, so [`crate::root`] falls back to this: the description read
//! as D3D12 lays it out (versions 1.0, 1.1 and 1.2), written as D3D12
//! writes it (an `RTS0` part in a DXBC container), handed out as an
//! `ID3DBlob`, and read back by a deserializer of ours. The Metal backend
//! does not read the blob (pipelines take their root signature from the
//! translated shaders); the title only hands it back to `CreateRootSignature`
//! and its upscaler reads it through the deserializer.
//!
//! The `RTS0` layout, little-endian 32-bit words: a header (version,
//! parameter count, parameter offset, static sampler count, static sampler
//! offset, flags); per parameter (type, visibility, payload offset); the
//! payloads (a table: range count and offset, then its ranges); the static
//! samplers. Offsets count from the part's start.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;

use crate::object::{self, E_INVALIDARG, HRESULT, Iid, Object, ROOT_SIGNATURE, Table, This, guid};

const TABLE: u32 = 0;
const CONSTANTS: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Range {
    kind: u32,
    count: u32,
    base: u32,
    space: u32,
    /// 1.1 and later.
    flags: u32,
    offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Payload {
    Table(Vec<Range>),
    /// Register, space, 32-bit values.
    Constants([u32; 3]),
    /// Register, space, flags (1.1 and later).
    Descriptor([u32; 3]),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Param {
    kind: u32,
    visibility: u32,
    payload: Payload,
}

/// A root signature as data. `version` is D3D12's: 1 is 1.0, 2 is 1.1, 3 is 1.2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Root {
    version: u32,
    params: Vec<Param>,
    /// The 13 words of `D3D12_STATIC_SAMPLER_DESC`, then the 1.2 flags.
    samplers: Vec<[u32; 14]>,
    flags: u32,
}

/// # Safety
/// `at` is readable for 4 bytes.
unsafe fn word(at: *const u8) -> u32 {
    // SAFETY: the caller's.
    unsafe { at.cast::<u32>().read_unaligned() }
}

/// # Safety
/// `at` is readable for 8 bytes.
unsafe fn pointer(at: *const u8) -> *const u8 {
    // SAFETY: the caller's.
    unsafe { at.cast::<*const u8>().read_unaligned() }
}

impl Root {
    /// Reads a description laid out as D3D12's of `version`: the fields of
    /// `D3D12_ROOT_SIGNATURE_DESC` (count, parameters, count, samplers,
    /// flags). None for a version or parameter type D3D12 does not have.
    ///
    /// # Safety
    /// `desc` points to such a description, its arrays readable.
    pub(crate) unsafe fn read(version: u32, desc: *const u8, flags: u32) -> Option<Root> {
        if !(1..=3).contains(&version) {
            return None;
        }
        // SAFETY (throughout): the caller's description and its arrays.
        unsafe {
            let (count, params) = (word(desc), pointer(desc.add(8)));
            let (sampler_count, samplers) = (word(desc.add(16)), pointer(desc.add(24)));
            let mut root = Root { version, params: Vec::new(), samplers: Vec::new(), flags };
            for i in 0..count as usize {
                let p = params.add(32 * i);
                let kind = word(p);
                let payload = match kind {
                    TABLE => {
                        let (n, ranges) = (word(p.add(8)), pointer(p.add(16)));
                        let size = if version == 1 { 20 } else { 24 };
                        Payload::Table(
                            (0..n as usize)
                                .map(|r| {
                                    let r = ranges.add(size * r);
                                    let w = |k: usize| word(r.add(4 * k));
                                    if version == 1 {
                                        Range { kind: w(0), count: w(1), base: w(2), space: w(3), flags: 0, offset: w(4) }
                                    } else {
                                        Range { kind: w(0), count: w(1), base: w(2), space: w(3), flags: w(4), offset: w(5) }
                                    }
                                })
                                .collect(),
                        )
                    }
                    CONSTANTS => Payload::Constants([word(p.add(8)), word(p.add(12)), word(p.add(16))]),
                    2..=4 => Payload::Descriptor([
                        word(p.add(8)),
                        word(p.add(12)),
                        if version == 1 { 0 } else { word(p.add(16)) },
                    ]),
                    _ => return None,
                };
                root.params.push(Param { kind, visibility: word(p.add(24)), payload });
            }
            let size = if version == 3 { 56 } else { 52 };
            for i in 0..sampler_count as usize {
                let s = samplers.add(size * i);
                let mut words = [0; 14];
                for (k, w) in words.iter_mut().enumerate().take(size / 4) {
                    *w = word(s.add(4 * k));
                }
                root.samplers.push(words);
            }
            Some(root)
        }
    }

    /// The `RTS0` part.
    pub(crate) fn rts0(&self) -> Vec<u8> {
        let v1 = self.version == 1;
        let mut w: Vec<u32> = vec![self.version, self.params.len() as u32, 24, self.samplers.len() as u32, 0, self.flags];
        let headers = w.len();
        w.resize(headers + 3 * self.params.len(), 0);
        for (i, p) in self.params.iter().enumerate() {
            let at = (w.len() * 4) as u32;
            w[headers + 3 * i..headers + 3 * i + 3].copy_from_slice(&[p.kind, p.visibility, at]);
            match &p.payload {
                Payload::Table(ranges) => {
                    w.extend([ranges.len() as u32, at + 8]);
                    for r in ranges {
                        if v1 {
                            w.extend([r.kind, r.count, r.base, r.space, r.offset]);
                        } else {
                            w.extend([r.kind, r.count, r.base, r.space, r.flags, r.offset]);
                        }
                    }
                }
                Payload::Constants(c) => w.extend(c),
                Payload::Descriptor(d) => w.extend(if v1 { &d[..2] } else { &d[..] }),
            }
        }
        if !self.samplers.is_empty() {
            w[4] = (w.len() * 4) as u32;
        }
        let words = if self.version == 3 { 14 } else { 13 };
        for s in &self.samplers {
            w.extend(&s[..words]);
        }
        w.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// The serialized form: a DXBC container with the `RTS0` part, as
    /// D3D12's serializer returns it.
    pub(crate) fn serialize(&self) -> Vec<u8> {
        silica_shader::emit::build_container(&[(b"RTS0", &self.rts0())])
    }

    /// Reads a serialized root signature: a container with an `RTS0` part,
    /// or the part alone.
    pub(crate) fn parse(blob: &[u8]) -> Option<Root> {
        let w = |b: &[u8], at: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?)) };
        let part = if blob.get(..4) == Some(b"DXBC") {
            let count = w(blob, 28)? as usize;
            (0..count).find_map(|i| {
                let at = w(blob, 32 + 4 * i)? as usize;
                (blob.get(at..at + 4)? == b"RTS0").then(|| blob.get(at + 8..at + 8 + w(blob, at + 4)? as usize))?
            })?
        } else {
            blob
        };
        let version = w(part, 0)?;
        if !(1..=3).contains(&version) {
            return None;
        }
        let v1 = version == 1;
        let (count, params_at) = (w(part, 4)? as usize, w(part, 8)? as usize);
        let (sampler_count, samplers_at) = (w(part, 12)? as usize, w(part, 16)? as usize);
        let mut root = Root { version, params: Vec::new(), samplers: Vec::new(), flags: w(part, 20)? };
        for i in 0..count {
            let h = params_at + 12 * i;
            let (kind, visibility, at) = (w(part, h)?, w(part, h + 4)?, w(part, h + 8)? as usize);
            let payload = match kind {
                TABLE => {
                    let (n, ranges) = (w(part, at)? as usize, w(part, at + 4)? as usize);
                    let size = if v1 { 20 } else { 24 };
                    let mut out = Vec::with_capacity(n);
                    for r in 0..n {
                        let r = ranges + size * r;
                        let k = |i: usize| w(part, r + 4 * i);
                        out.push(if v1 {
                            Range { kind: k(0)?, count: k(1)?, base: k(2)?, space: k(3)?, flags: 0, offset: k(4)? }
                        } else {
                            Range { kind: k(0)?, count: k(1)?, base: k(2)?, space: k(3)?, flags: k(4)?, offset: k(5)? }
                        });
                    }
                    Payload::Table(out)
                }
                CONSTANTS => Payload::Constants([w(part, at)?, w(part, at + 4)?, w(part, at + 8)?]),
                2..=4 => Payload::Descriptor([w(part, at)?, w(part, at + 4)?, if v1 { 0 } else { w(part, at + 8)? }]),
                _ => return None,
            };
            root.params.push(Param { kind, visibility, payload });
        }
        let words = if version == 3 { 14 } else { 13 };
        for i in 0..sampler_count {
            let mut s = [0; 14];
            for (k, x) in s.iter_mut().enumerate().take(words) {
                *x = w(part, samplers_at + 4 * (words * i + k))?;
            }
            root.samplers.push(s);
        }
        Some(root)
    }
}

// The blob: `ID3D10Blob` (IUnknown, GetBufferPointer, GetBufferSize).
const BLOB_IIDS: [Iid; 1] = [guid(0x8ba5fb08, 0x5195, 0x40e2, [0xac, 0x58, 0x0d, 0x98, 0x9c, 0x3a, 0x01, 0x02])];

#[repr(C)]
struct Blob {
    object: Object,
    bytes: Vec<u8>,
}

extern "system" fn blob_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let found = object::is(iid, &BLOB_IIDS).then_some(this);
    object::answer(ROOT_SIGNATURE, iid, found, out)
}
extern "system" fn blob_release(this: This) -> u32 {
    object::release_boxed::<Blob>(this)
}
extern "system" fn blob_pointer(this: This) -> *const u8 {
    // SAFETY: `this` is a Blob of ours.
    unsafe { &*this.cast::<Blob>() }.bytes.as_ptr()
}
extern "system" fn blob_size(this: This) -> usize {
    // SAFETY: as above.
    unsafe { &*this.cast::<Blob>() }.bytes.len()
}

static BLOB_FUNCTIONS: Table<8> = {
    let mut f = object::missing_table::<ROOT_SIGNATURE, 8>();
    f[0] = blob_query as *const ();
    f[2] = blob_release as *const ();
    f[3] = blob_pointer as *const ();
    f[4] = blob_size as *const ();
    Table(f)
};

/// Hands `bytes` out as an `ID3DBlob` (one reference).
fn blob(bytes: Vec<u8>, out: *mut *mut c_void) -> HRESULT {
    let blob = Box::new(Blob { object: Object::new(&BLOB_FUNCTIONS), bytes });
    object::hand_out(ROOT_SIGNATURE, blob, &BLOB_IIDS[0], &BLOB_IIDS, out.cast())
}

/// The serializers' fallback: `version` and `desc` as D3D12 takes them
/// (console flags already dropped).
pub(crate) fn serialize(version: u32, desc: *const c_void, flags: u32, out: *mut *mut c_void, error: *mut *mut c_void) -> HRESULT {
    if !error.is_null() {
        // SAFETY: the title's out pointer.
        unsafe { error.write(std::ptr::null_mut()) };
    }
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the title's description of that version.
    let Some(root) = (unsafe { Root::read(version, desc.cast(), flags) }) else {
        tracing::warn!(version, "root signature not serialized: an unknown version or parameter type");
        return E_INVALIDARG;
    };
    blob(root.serialize(), out)
}

// The deserializer: `ID3D12RootSignatureDeserializer` (IUnknown,
// GetRootSignatureDesc), giving the description at version 1.0.
const DESERIALIZER_IIDS: [Iid; 1] = [guid(0x34ab647b, 0x3cc8, 0x46ac, [0x84, 0x1b, 0xc0, 0x96, 0x56, 0x45, 0xc0, 0x46])];

#[repr(C)]
struct Deserializer {
    object: Object,
    /// `D3D12_ROOT_SIGNATURE_DESC`.
    desc: [u64; 5],
    params: Vec<[u64; 4]>,
    ranges: Vec<Vec<[u32; 5]>>,
    samplers: Vec<[u32; 13]>,
}

extern "system" fn deserializer_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let found = object::is(iid, &DESERIALIZER_IIDS).then_some(this);
    object::answer(ROOT_SIGNATURE, iid, found, out)
}
extern "system" fn deserializer_release(this: This) -> u32 {
    object::release_boxed::<Deserializer>(this)
}
extern "system" fn deserializer_desc(this: This) -> *const u64 {
    // SAFETY: `this` is a Deserializer of ours.
    unsafe { &*this.cast::<Deserializer>() }.desc.as_ptr()
}

static DESERIALIZER_FUNCTIONS: Table<8> = {
    let mut f = object::missing_table::<ROOT_SIGNATURE, 8>();
    f[0] = deserializer_query as *const ();
    f[2] = deserializer_release as *const ();
    f[3] = deserializer_desc as *const ();
    Table(f)
};

/// The deserializer's fallback.
pub(crate) fn deserializer(blob: &[u8], iid: *const Iid, out: *mut *mut c_void) -> HRESULT {
    let Some(root) = Root::parse(blob) else {
        return E_INVALIDARG;
    };
    if !object::is(iid, &DESERIALIZER_IIDS) {
        tracing::warn!("root signature deserializer asked for an interface we do not have (versioned?)");
        return object::answer(ROOT_SIGNATURE, iid, None, out.cast());
    }
    let mut d = Box::new(Deserializer {
        object: Object::new(&DESERIALIZER_FUNCTIONS),
        desc: [0; 5],
        params: Vec::new(),
        ranges: root
            .params
            .iter()
            .map(|p| match &p.payload {
                Payload::Table(r) => r.iter().map(|r| [r.kind, r.count, r.base, r.space, r.offset]).collect(),
                _ => Vec::new(),
            })
            .collect(),
        samplers: root.samplers.iter().map(|s| s[..13].try_into().unwrap_or([0; 13])).collect(),
    });
    let pack = |a: u32, b: u32| u64::from(a) | u64::from(b) << 32;
    d.params = root
        .params
        .iter()
        .zip(&d.ranges)
        .map(|(p, ranges)| {
            let (u0, u1) = match &p.payload {
                Payload::Table(_) => (u64::from(ranges.len() as u32), ranges.as_ptr() as u64),
                Payload::Constants(c) => (pack(c[0], c[1]), u64::from(c[2])),
                Payload::Descriptor(c) => (pack(c[0], c[1]), 0),
            };
            [u64::from(p.kind), u0, u1, u64::from(p.visibility)]
        })
        .collect();
    d.desc = [
        d.params.len() as u64,
        d.params.as_ptr() as u64,
        d.samplers.len() as u64,
        d.samplers.as_ptr() as u64,
        u64::from(root.flags),
    ];
    object::hand_out(ROOT_SIGNATURE, d, iid, &DESERIALIZER_IIDS, out.cast())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::S_OK;

    fn sample(version: u32) -> Root {
        Root {
            version,
            params: vec![
                Param {
                    kind: TABLE,
                    visibility: 0,
                    payload: Payload::Table(vec![
                        Range { kind: 0, count: 4, base: 1, space: 0, flags: if version == 1 { 0 } else { 2 }, offset: 0 },
                        Range { kind: 1, count: u32::MAX, base: 0, space: 3, flags: 0, offset: u32::MAX },
                    ]),
                },
                Param { kind: CONSTANTS, visibility: 5, payload: Payload::Constants([2, 0, 16]) },
                Param { kind: 3, visibility: 1, payload: Payload::Descriptor([7, 1, if version == 1 { 0 } else { 2 }]) },
            ],
            samplers: vec![[21, 1, 2, 3, 0, 16, 4, 1, 0, 0x7f7f_ffff, 0, 0, 0, if version == 3 { 1 } else { 0 }]],
            flags: 0x401,
        }
    }

    #[test]
    fn serialized_root_signatures_read_back_at_every_version() {
        for version in 1..=3 {
            let root = sample(version);
            let blob = root.serialize();
            assert_eq!(&blob[..4], b"DXBC");
            assert_eq!(Root::parse(&blob), Some(root.clone()), "version {version}");
            assert_eq!(Root::parse(&root.rts0()), Some(root), "the part alone, version {version}");
        }
    }

    #[test]
    fn a_description_in_memory_reads_as_d3d12_lays_it_out() {
        // A 1.1 description: one table with one range, one root CBV.
        let range: [u32; 6] = [2, 1, 0, 0, 4, 0];
        let mut params = [[0u64; 4]; 2];
        params[0] = [TABLE as u64, 1, range.as_ptr() as u64, 5];
        params[1] = [2, 3 | 1 << 32, 2, 0];
        let sampler = [9u32; 13];
        let desc: [u64; 5] = [2, params.as_ptr() as u64, 1, sampler.as_ptr() as u64, 0];
        // SAFETY: the arrays above.
        let root = unsafe { Root::read(2, desc.as_ptr().cast(), 0x400) }.unwrap();
        assert_eq!(root.params[0].payload, Payload::Table(vec![Range { kind: 2, count: 1, base: 0, space: 0, flags: 4, offset: 0 }]));
        assert_eq!(root.params[0].visibility, 5);
        assert_eq!(root.params[1].payload, Payload::Descriptor([3, 1, 2]));
        assert_eq!(root.samplers[0][..13], [9; 13]);
        assert_eq!(root.flags, 0x400);
        // SAFETY: as above.
        assert!(unsafe { Root::read(4, desc.as_ptr().cast(), 0) }.is_none());
    }

    #[test]
    fn the_blob_and_the_deserializer_answer_as_d3d12s() {
        let root = sample(2);
        let mut out = std::ptr::null_mut();
        assert_eq!(blob(root.serialize(), &mut out), S_OK);
        let b = out as This;
        let pointer = object::slot::<extern "system" fn(This) -> *const u8>(b, 0x18)(b);
        let size = object::slot::<extern "system" fn(This) -> usize>(b, 0x20)(b);
        // SAFETY: the blob's bytes.
        let bytes = unsafe { std::slice::from_raw_parts(pointer, size) }.to_vec();
        assert_eq!(object::slot::<extern "system" fn(This) -> u32>(b, 0x10)(b), 0);

        let mut d = std::ptr::null_mut();
        assert_eq!(deserializer(&bytes, &DESERIALIZER_IIDS[0], &mut d), S_OK);
        let d = d as This;
        let desc = object::slot::<extern "system" fn(This) -> *const u64>(d, 0x18)(d);
        // SAFETY: the deserializer's description, alive with it.
        unsafe {
            assert_eq!(*desc, 3);
            let params = *desc.add(1) as *const [u64; 4];
            assert_eq!((*params)[0], u64::from(TABLE));
            assert_eq!((*params)[1], 2);
            let ranges = (*params)[2] as *const [u32; 5];
            assert_eq!(*ranges, [0, 4, 1, 0, 0]);
            assert_eq!(*params.add(1), [1, 2, 16, 5]);
            assert_eq!(*desc.add(2), 1);
            assert_eq!(*desc.add(4), 0x401);
        }
        assert_eq!(object::slot::<extern "system" fn(This) -> u32>(d, 0x10)(d), 0);
    }
}
