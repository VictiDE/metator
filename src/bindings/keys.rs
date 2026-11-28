//! Chords from the configuration as keysyms and modifier masks for
//! `limen_seat_v1.get_key_binding`.
//!
//! The key names and their keysyms are victi-config's ([`Chord::keysym`]);
//! only the protocol's modifier bitfield is converted here.
//!
//! Letters are bound by their lower-case keysym: limen matches either the
//! produced keysym (with consumed modifiers removed) or the keysym at the
//! key's first shift level with exact modifiers, so `Super+Shift+Q` binds the
//! `q` key with super and shift held.

use victi_config::{Chord, Modifiers};

/// xkb modifier masks, as `limen_seat_v1.modifiers` defines them.
pub mod mask {
    pub const SHIFT: u32 = 1;
    pub const CTRL: u32 = 4;
    pub const MOD1: u32 = 8;
    pub const MOD4: u32 = 64;
}

/// The keysym and modifier mask of a chord, or `None` if the chord's key has
/// no keysym (only possible for a chord built by hand).
pub fn chord(chord: &Chord) -> Option<(u32, u32)> {
    match chord.keysym() {
        0 => None,
        keysym => Some((keysym, modifiers(chord.modifiers))),
    }
}

/// The modifier mask for victi-config's modifiers: Super is mod4, Alt is
/// mod1.
pub fn modifiers(m: Modifiers) -> u32 {
    [
        (m.has_super(), mask::MOD4),
        (m.has_ctrl(), mask::CTRL),
        (m.has_alt(), mask::MOD1),
        (m.has_shift(), mask::SHIFT),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .fold(0, |acc, (_, bit)| acc | bit)
}
