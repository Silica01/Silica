//! The program's icon as a Windows resource file. Under Wine the Dock shows the running game with it: Wine takes the
//! first icon group of the main program, and its own app's icon when there is none.

/// A `.res` file with `png` (256x256) as the one icon.
pub fn resource(png: &[u8]) -> Vec<u8> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    // GRPICONDIR: reserved, type (icon), count; then width and height (0: 256), colours, reserved, planes, bits, the
    // image's size and its id.
    let mut group = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    group.extend((png.len() as u32).to_le_bytes());
    group.extend(1u16.to_le_bytes());

    let mut out = Vec::new();
    // The empty entry every 32-bit .res file begins with.
    entry(&mut out, 0, 0, &[]);
    entry(&mut out, RT_ICON, 1, png);
    entry(&mut out, RT_GROUP_ICON, 1, &group);
    out
}

fn entry(out: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    let language: u16 = if kind == 0 { 0 } else { 0x409 };
    let flags: u16 = if kind == 0 { 0 } else { 0x1010 };
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for half in [0xFFFF, kind, 0xFFFF, name] {
        out.extend(half.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    out.extend(flags.to_le_bytes());
    out.extend(language.to_le_bytes());
    out.extend([0; 8]);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}
