//! mac: `SILICA_SUN_MASK`: the title's own mask of the sun's shadow, kept for each frame for the frames between. On where
//! Silica makes those itself (`SILICA_METALFX_FG_OWN`), `0` turns it off, `1` on in any case.
//!
//! The title works out, once a frame and for each pixel it renders, how much of the sun arrives there: the
//! `CS_ShadowRenderTiled*` programs, one for each kind of screen tile, all write the same image. The bridge copies that image
//! after each of them, and the programs of the frame between (`tools/metal/bridge/fg-own.h`) know from it where the shadow
//! of the player's car lay in both frames. `SILICA_METALFX_FG_OWN_SAVE` writes it beside the picture, the depth and the
//! motion of the same frame.

/// The programs that write the mask, by the start of their hash as logged (`SILICA_PROGRAM_NAMES`).
const PROGRAMS: [&str; 16] = [
    "191ecaed66eea3b1", // Cascades
    "be6ce5d849d51127", // CascadesCB
    "ab5455fc6abb804f", // CascadesAlpha
    "922e1d0ee1e19a85", // CascadesAlphaCB
    "ce79e9eba7ae0348", // CascadesPPPC
    "20b78ee12ecdb57d", // CascadesCBPPPC
    "d7db57731ada919b", // CascadesAlphaPPPC
    "f133e35efed2a48a", // CascadesAlphaCBPPPC
    "65de113e23fa4fdd", // Misc
    "804b342cb4b9d1e9", // MiscCB
    "31d703207b51549a", // MiscAlpha
    "240cb516c1af0bc3", // MiscHair
    "1d44a723bdebbf27", // MiscHairAlpha
    "466ec41d3f9d24c0", // MiscPPPC
    "56f3bf2d9388e5a7", // MiscCBPPPC
    "fa0bd10a35bfef3c", // MiscAlphaPPPC
];

/// Where they write it: root parameter and place in its table, in dwords, as their used-resource lists name it.
pub(crate) const MASK: (u8, u32) = (0, 504);

/// The bridge's mode of a texture clear that copies the texture in place of clearing it.
pub(crate) const KEEP: u64 = 11;

/// Whether the switch is on, read once.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        wanted(set("SILICA_SUN_MASK").as_deref(), set("SILICA_METALFX_FG_OWN").as_deref())
    })
}

/// By the switch, or where it is not set by whether Silica makes the frames between.
fn wanted(switch: Option<&str>, own_frames: Option<&str>) -> bool {
    switch.or(own_frames).is_some_and(|v| v != "0")
}

/// Whether the program of this hash writes the mask.
pub(crate) fn writes(hash: &str) -> bool {
    PROGRAMS.iter().any(|p| hash.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_with_silicas_own_frames_unless_turned_off() {
        assert!(!wanted(None, None));
        assert!(!wanted(None, Some("0")));
        assert!(wanted(None, Some("1")));
        assert!(!wanted(Some("0"), Some("1")));
        assert!(wanted(Some("1"), None));
    }

    #[test]
    fn only_the_tiled_shadow_programs_write_it() {
        assert!(writes("191ecaed66eea3b1"));
        assert!(!writes("0c028454b58543f0"));
        assert!(!writes(""));
    }
}
