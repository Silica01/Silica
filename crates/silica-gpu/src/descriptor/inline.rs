//! mac: views named whole in their records
//! (`SILICA_VIEW_INLINE`; `crate::mac_switches::view_inline`,
//! off by default).
//!
//! A record is the tag and two words, `i` and `generation`. Without the
//! switch both name an entry of the view table (`super::VIEWS`). The title
//! writes some 14,000 constant buffer views a frame, each at the address its
//! constants have that frame, and nothing releases a view without a
//! resource object, so the table and its index grow for the run (measured:
//! 2.45 million entries, 1 GB after four minutes; elsewhere ~0.28 GB a
//! minute, and ~40 ms a frame of waits for the table's lock, which every
//! new view takes alone). With the switch the top two bits of `generation`
//! say what the other 62 bits are: [`CONSTANT`], a constant buffer view,
//! whole; [`PLACED`] (`=all` only), a view of placed memory: its address and
//! the number of its shape (the view without its address: as many as the
//! title has kinds of textures and buffers, however often it moves them).
//! Table generations stay below those bits ([`GENERATIONS`]). Records of
//! either kind never go stale: they name no resource object.

// The readers are Windows and test code (`super::view_at`, the heap sync).
#![cfg_attr(not(any(windows, test)), allow(dead_code))]

use super::View;

/// Where the kind sits in a record's `generation` word.
pub(super) const KIND_SHIFT: u32 = 30;
/// Table generations stay below the kind bits (and above 0).
pub(super) const GENERATIONS: u32 = (1 << KIND_SHIFT) - 1;
/// A constant buffer view, whole.
pub(super) const CONSTANT: u32 = 1;
/// A view of placed memory: its address and shape number.
pub(super) const PLACED: u32 = 2;
/// `SILICA_MIPS_ON_CARD`: a view of a mip handle
/// (`crate::mips`), whose bit 62 a placed record's 40 address bits cannot
/// hold: the handle's generation and index where a placed view has its
/// address (`crate::mips::to_record`), and the shape number. Named whole
/// whatever `SILICA_VIEW_INLINE` says: nothing would release its table
/// entry, and every handle is another view.
pub(super) const MIP: u32 = 3;
/// Bits of a constant buffer view's address in its record: any address a
/// program can have. The 15 bits above them are its size.
const CONSTANT_ADDRESS_BITS: u32 = 47;
/// Bits of a placed view's address in its record: placed memory is title
/// memory, which lies below 1 TiB. The 22 bits above them number its shape.
const PLACED_ADDRESS_BITS: u32 = 40;
const SHAPES: usize = 1 << (62 - PLACED_ADDRESS_BITS);

/// A view of placed memory without its address: whether it is unordered
/// access, the resource description, and the view's words but the two that
/// hold the address (10 and 11).
type Shape = (bool, [u32; 14], [u32; 14]);

/// The shapes of placed views named whole, and where each is. A lock of its
/// own: nearly every placed view has a shape seen before, so it is taken
/// shared, apart from the table's.
struct Shapes {
    list: ShapeList,
    /// By a shape's hash, the number of the first shape that has it: what is found is compared with the list. The
    /// shapes themselves as keys took 120 bytes each a second time, looked up at random by every placed view the title
    /// writes, and macOS had to unpack them again and again in the city.
    index: crate::quick::Map<u64, u32>,
    /// The shapes whose hash another one had first.
    twins: crate::quick::Map<Shape, u32>,
}

impl Shapes {
    fn number(&self, hash: u64, shape: &Shape) -> Option<u32> {
        let &at = self.index.get(&hash)?;
        if self.list.get(at as usize) == Some(shape) { Some(at) } else { self.twins.get(shape).copied() }
    }

    fn add(&mut self, hash: u64, shape: Shape) -> u32 {
        let at = self.list.len() as u32;
        self.list.push(shape);
        match self.index.entry(hash) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(at);
            }
            std::collections::hash_map::Entry::Occupied(_) => {
                self.twins.insert(shape, at);
            }
        }
        at
    }
}

fn hash_of(shape: &Shape) -> u64 {
    use std::hash::BuildHasher;
    std::hash::BuildHasherDefault::<crate::quick::Quick>::default().hash_one(shape)
}

/// mac (from mtl4 3f6103fd): shapes in chunks of [`ShapeList::CHUNK`], so
/// the list grows without copying the shapes it has (a doubling list copied
/// all of them at a time, mostly swapped out, into new memory, and held a
/// half it did not use).
struct ShapeList {
    chunks: Vec<Vec<Shape>>,
    len: usize,
}

impl ShapeList {
    const CHUNK: usize = 1 << 16;

    const fn new() -> ShapeList {
        ShapeList { chunks: Vec::new(), len: 0 }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn get(&self, at: usize) -> Option<&Shape> {
        self.chunks.get(at / Self::CHUNK)?.get(at % Self::CHUNK)
    }

    fn push(&mut self, shape: Shape) {
        if self.chunks.last().is_none_or(|c| c.len() == Self::CHUNK) {
            let chunk = Vec::with_capacity(Self::CHUNK);
            // Never freed: the list only grows.
            crate::pinned::pin(chunk.as_ptr() as usize, Self::CHUNK * size_of::<Shape>());
            self.chunks.push(chunk);
        }
        if let Some(c) = self.chunks.last_mut() {
            c.push(shape);
        }
        self.len += 1;
    }
}

static SHAPE_TABLE: std::sync::RwLock<Shapes> =
    std::sync::RwLock::new(Shapes {
        list: ShapeList::new(),
        index: crate::quick::Map::with_hasher(std::hash::BuildHasherDefault::new()),
        twins: crate::quick::Map::with_hasher(std::hash::BuildHasherDefault::new()),
    });

/// The kind a record's `generation` word says (0: a table entry).
pub(super) fn kind(generation: u32) -> u32 {
    generation >> KIND_SHIFT
}

/// The two record words of the 62 bits `payload` of kind `kind`.
fn kind_words(kind: u32, payload: u64) -> [u32; 2] {
    [payload as u32, kind << KIND_SHIFT | (payload >> 32) as u32]
}

/// The 62 bits two record words carry beside their kind.
fn payload(i: u32, generation: u32) -> u64 {
    u64::from(generation & GENERATIONS) << 32 | u64::from(i)
}

/// The record words that name the constant buffer view of `size` bytes at
/// `address` whole; `None` if they cannot: an address past 47 bits, or a
/// size of 16 KiB or more that is no multiple of 256 or reaches 4 MiB (the
/// size has 15 bits: bytes below 16 KiB, else units of 256 bytes). Such a
/// view is a table entry.
fn constant_words(address: u64, size: u32) -> Option<[u32; 2]> {
    if address >> CONSTANT_ADDRESS_BITS != 0 {
        return None;
    }
    let code = if size < 1 << 14 {
        u64::from(size)
    } else if size.is_multiple_of(256) && size >> 8 < 1 << 14 {
        1 << 14 | u64::from(size >> 8)
    } else {
        return None;
    };
    Some(kind_words(CONSTANT, code << CONSTANT_ADDRESS_BITS | address))
}

/// The constant buffer view [`constant_words`] named.
fn constant_of(i: u32, generation: u32) -> View {
    let payload = payload(i, generation);
    let code = (payload >> CONSTANT_ADDRESS_BITS) as u32;
    let size = if code >> 14 == 0 { code } else { (code & 0x3fff) << 8 };
    View::Constant(payload & ((1 << CONSTANT_ADDRESS_BITS) - 1), size)
}

/// A placed view's shape and its address.
///
/// mac (from mtl4 7196962e): words no reader looks at are 0 in the shape,
/// as they are the title's stack bytes and made nearly every shape new
/// (2026-12-11 drive: the shape list 464 MiB and its index ~0.3 GiB after
/// 15 min, growing ~100 MiB a minute): the resource description's words 1
/// and 13 (padding; `resource::texture_at` clears them too), a shader
/// resource view's word 3 (padding before its union, which starts at word
/// 4) and a buffer view's word 9 (past the buffer member of the union, for
/// shader resource and unordered access views alike).
fn shape_of(unordered: bool, resource: &[u32; 14], desc: &[u32; 16]) -> (Shape, u64) {
    let mut resource = *resource;
    (resource[1], resource[13]) = (0, 0);
    let mut rest = [0u32; 14];
    rest[..10].copy_from_slice(&desc[..10]);
    rest[10..].copy_from_slice(&desc[12..]);
    if !unordered {
        rest[3] = 0;
    }
    if rest[1] == 1 {
        rest[9] = 0;
    }
    ((unordered, resource, rest), u64::from(desc[10]) | u64::from(desc[11]) << 32)
}

/// The number of `shape`, a new one if it is not there yet; `None` when the
/// shapes are full (the view is then a table entry).
fn shape_number(shape: Shape) -> Option<u32> {
    let hash = hash_of(&shape);
    if let Some(at) = SHAPE_TABLE.read().unwrap_or_else(|e| e.into_inner()).number(hash, &shape) {
        return Some(at);
    }
    let mut shapes = SHAPE_TABLE.write().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = shapes.number(hash, &shape) {
        return Some(at);
    }
    if shapes.list.len() >= SHAPES {
        return None;
    }
    Some(shapes.add(hash, shape))
}

/// The record words that name `view` whole, if `placed` (`=all`) allows its
/// kind and it fits; `None`: the view is a table entry, as without the
/// switch.
pub(super) fn words(view: &View, placed: bool) -> Option<[u32; 2]> {
    match view {
        View::Constant(address, size) => constant_words(*address, *size),
        View::Placed(unordered, resource, desc) if crate::mips::is_handle(u64::from(desc[11]) << 32) => {
            let (shape, handle) = shape_of(*unordered, resource, desc);
            let shape = shape_number(shape)?;
            Some(kind_words(MIP, u64::from(shape) << PLACED_ADDRESS_BITS | crate::mips::to_record(handle)))
        }
        View::Placed(unordered, resource, desc) if placed => {
            let (shape, address) = shape_of(*unordered, resource, desc);
            if address >> PLACED_ADDRESS_BITS != 0 {
                return None;
            }
            let shape = shape_number(shape)?;
            Some(kind_words(PLACED, u64::from(shape) << PLACED_ADDRESS_BITS | address))
        }
        _ => None,
    }
}

/// The view the record words `i` and `generation` of kind [`CONSTANT`] or
/// [`PLACED`] name; `None` for another kind, or a shape not made here.
pub(super) fn view_of(i: u32, generation: u32) -> Option<View> {
    match kind(generation) {
        CONSTANT => Some(constant_of(i, generation)),
        kind @ (PLACED | MIP) => {
            let payload = payload(i, generation);
            let address = payload & ((1 << PLACED_ADDRESS_BITS) - 1);
            let address = if kind == MIP { crate::mips::from_record(address) } else { address };
            let shapes = SHAPE_TABLE.read().unwrap_or_else(|e| e.into_inner());
            let &(unordered, resource, rest) = shapes.list.get((payload >> PLACED_ADDRESS_BITS) as usize)?;
            let mut desc = [0u32; 16];
            desc[..10].copy_from_slice(&rest[..10]);
            (desc[10], desc[11]) = (address as u32, (address >> 32) as u32);
            desc[12..].copy_from_slice(&rest[10..]);
            Some(View::Placed(unordered, resource, desc))
        }
        _ => None,
    }
}

/// Whether the record words of an inline kind name a view (what
/// [`view_of`] would find): constant views always, placed views when their
/// shape is there.
pub(super) fn current(i: u32, generation: u32) -> bool {
    match kind(generation) {
        CONSTANT => true,
        PLACED | MIP => {
            let shape = (payload(i, generation) >> PLACED_ADDRESS_BITS) as usize;
            shape < SHAPE_TABLE.read().unwrap_or_else(|e| e.into_inner()).list.len()
        }
        _ => false,
    }
}

/// The shapes of placed views kept (for the views line).
#[cfg(windows)]
pub(super) fn shapes() -> usize {
    SHAPE_TABLE.read().unwrap_or_else(|e| e.into_inner()).list.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two shapes with the same hash keep numbers of their own.
    #[test]
    fn shapes_with_one_hash_are_told_apart() {
        let mut s = Shapes { list: ShapeList::new(), index: Default::default(), twins: Default::default() };
        let shape = |n: u32| -> Shape { (n % 2 == 0, [n; 14], [n + 1; 14]) };
        for n in 0..6 {
            // Hash 7 for three of them, 8 for the others.
            let hash = 7 + u64::from(n / 3);
            assert_eq!(s.number(hash, &shape(n)), None);
            assert_eq!(s.add(hash, shape(n)), n);
        }
        for n in 0..6 {
            assert_eq!(s.number(7 + u64::from(n / 3), &shape(n)), Some(n));
        }
        assert_eq!((s.index.len(), s.twins.len()), (2, 4));
        assert_ne!(hash_of(&shape(0)), hash_of(&shape(1)));
    }

    /// Constant buffer views are named whole in their records: any address
    /// a program can have, any size below 16 KiB, multiples of 256 bytes up
    /// to 4 MiB; what does not fit says so.
    #[test]
    fn constant_views_fit_their_records() {
        let top = (1u64 << CONSTANT_ADDRESS_BITS) - 1;
        for address in [0u64, 0x100, 0x2602_0000, 0xd_6b60_0000, 0x7ffd_a34f_0000, top] {
            for size in [0u32, 1, 255, 256, 4000, (1 << 14) - 1, 1 << 14, 65536, (1 << 22) - 256] {
                let [i, generation] = constant_words(address, size).expect("fits");
                assert_eq!(kind(generation), CONSTANT);
                assert!(current(i, generation));
                assert_eq!(view_of(i, generation), Some(View::Constant(address, size)), "{address:#x} {size}");
            }
        }
        assert_eq!(constant_words(top + 1, 256), None, "an address past 47 bits");
        assert_eq!(constant_words(0x1000, (1 << 14) + 1), None, "16 KiB or more, no multiple of 256");
        assert_eq!(constant_words(0x1000, 1 << 22), None, "4 MiB");
        // Different views never share their words.
        assert_ne!(constant_words(0x1000, 256), constant_words(0x1000, 512));
        assert_ne!(constant_words(0x1000, 256), constant_words(0x1100, 256));
        assert_ne!(constant_words(0x1000, 1 << 14), constant_words(0x1000, 64));
    }

    /// Padding words (the title's stack bytes) do not make a new shape, and
    /// the view comes back with them 0 and its own words kept.
    #[test]
    fn padding_words_make_no_new_shape() {
        let resource = |pad: u32| [1, pad, 0, 0, 4096, 0, 1, 1 | 1 << 16, 0, 1, 0, 0, 0, pad];
        let desc = |pad: u32| [39, 1, 0x1688, pad, 16, 0, 64, 0, 1, pad, 0x1000, 0, 0, 0, 0, 0];
        let (a, address) = shape_of(false, &resource(0x1234), &desc(0x5678));
        let (b, _) = shape_of(false, &resource(0x9abc), &desc(0xdef0));
        assert_eq!(a, b);
        assert_eq!(address, 0x1000);
        assert_eq!(a.2[..10], [39, 1, 0x1688, 0, 16, 0, 64, 0, 1, 0]);
        // An unordered view's word 3 is its first element's high half: kept.
        let (u, _) = shape_of(true, &resource(0), &[0, 1, 2, 7, 10, 48, 0, 0, 0, 0, 0x1000, 0, 0, 0, 0, 0]);
        assert_eq!(u.2[3], 7);
    }

    /// Placed views are named whole only with `=all`; one shape stands for
    /// the views alike at any address below 1 TiB, unordered ones are
    /// another; memory past 1 TiB is a table entry.
    #[test]
    fn placed_views_share_a_shape() {
        // Padding words are 0 here: a shape keeps them 0.
        let resource: [u32; 14] = std::array::from_fn(|k| if k == 1 || k == 13 { 0 } else { 0x5ee1_0000 + k as u32 });
        let mut desc: [u32; 16] = std::array::from_fn(|k| if k == 3 { 0 } else { 0x7a71_0000 + k as u32 });
        let view = |unordered, desc: [u32; 16]| View::Placed(unordered, resource, desc);
        // (An address of title memory: the made-up word 11 had bit 62, a mip handle's.)
        (desc[10], desc[11]) = (0x4940_0000, 0xd);
        assert_eq!(words(&view(false, desc), false), None, "not without =all");
        let mut seen = None;
        for n in 0..1000u64 {
            let address = 0xd_4940_0000 + n * 0x1_0000;
            (desc[10], desc[11]) = (address as u32, (address >> 32) as u32);
            let [i, generation] = words(&view(false, desc), true).expect("fits");
            assert_eq!(kind(generation), PLACED);
            assert!(current(i, generation));
            assert_eq!(view_of(i, generation), Some(view(false, desc)));
            let shape = payload(i, generation) >> PLACED_ADDRESS_BITS;
            assert_eq!(*seen.get_or_insert(shape), shape, "one shape");
        }
        let [i, generation] = words(&view(true, desc), true).expect("fits");
        assert_ne!(payload(i, generation) >> PLACED_ADDRESS_BITS, seen.unwrap(), "unordered: another shape");
        assert_eq!(view_of(i, generation), Some(view(true, desc)));
        (desc[10], desc[11]) = (0, 0x100);
        assert_eq!(words(&view(false, desc), true), None, "past 1 TiB");
    }

    /// A view of a mip handle is named whole with or without `=all`, in a
    /// kind of its own, and reads back with its handle.
    #[test]
    fn mip_handle_views_are_named_whole() {
        // Padding words are 0 here: a shape keeps them 0.
        let resource: [u32; 14] = std::array::from_fn(|k| if k == 1 || k == 13 { 0 } else { 0x5ee2_0000 + k as u32 });
        let mut desc: [u32; 16] = std::array::from_fn(|k| if k == 3 { 0 } else { 0x7a72_0000 + k as u32 });
        // Generation 0x1234, index 0x56_789a.
        let handle = crate::mips::HANDLE | 0x1234 << 24 | 0x56_789a;
        (desc[10], desc[11]) = (handle as u32, (handle >> 32) as u32);
        for all in [false, true] {
            let view = View::Placed(false, resource, desc);
            let [i, generation] = words(&view, all).expect("fits");
            assert_eq!(kind(generation), MIP);
            assert!(current(i, generation));
            assert_eq!(view_of(i, generation), Some(view));
        }
        // Another handle of the same shape: other words, the same shape.
        let other = handle + 1;
        let [i, generation] = words(&View::Placed(false, resource, desc), true).expect("fits");
        (desc[10], desc[11]) = (other as u32, (other >> 32) as u32);
        let [j, generation_j] = words(&View::Placed(false, resource, desc), true).expect("fits");
        assert_ne!((i, generation), (j, generation_j));
        assert_eq!(payload(i, generation) >> PLACED_ADDRESS_BITS, payload(j, generation_j) >> PLACED_ADDRESS_BITS);
    }

    /// Other views are never named whole, and a table record's words read
    /// as no inline kind.
    #[test]
    fn other_views_stay_entries() {
        assert_eq!(words(&View::Shader(0x1000, None), true), None);
        assert_eq!(words(&View::Sampler([1; 13]), true), None);
        assert_eq!(kind(GENERATIONS), 0);
        assert!(!current(5, 1));
        assert_eq!(view_of(5, 1), None);
    }
}
