//! Chords from the configuration as keysyms and modifier masks for
//! `limen_seat_v1.get_key_binding`.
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

/// The keysym and modifier mask of a chord, or `None` if the key name has no
/// known keysym.
pub fn chord(chord: &Chord) -> Option<(u32, u32)> {
    Some((keysym(&chord.key)?, modifiers(chord.modifiers)))
}

/// The modifier mask for victi-config's modifiers: Super is mod4, Alt is
/// mod1.
pub fn modifiers(m: Modifiers) -> u32 {
    let mut out = 0;
    for (from, to) in [
        (Modifiers::SUPER, mask::MOD4),
        (Modifiers::CTRL, mask::CTRL),
        (Modifiers::ALT, mask::MOD1),
        (Modifiers::SHIFT, mask::SHIFT),
    ] {
        if m.contains(from) {
            out |= to;
        }
    }
    out
}

/// The xkb keysym of a canonical key name as victi-config stores it.
pub fn keysym(key: &str) -> Option<u32> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphabetic() {
            return Some(c.to_ascii_lowercase() as u32);
        }
        if c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    if let Some(n) = key.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        // XKB_KEY_F1 is 0xffbe and F1..F35 are consecutive.
        return Some(0xffbe + n - 1);
    }
    let sym = match key {
        "Return" => 0xff0d,
        "Escape" => 0xff1b,
        "Tab" => 0xff09,
        "Space" => 0x0020,
        "BackSpace" => 0xff08,
        "Delete" => 0xffff,
        "Insert" => 0xff63,
        "Home" => 0xff50,
        "End" => 0xff57,
        "Page_Up" => 0xff55,
        "Page_Down" => 0xff56,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        "Print" => 0xff61,
        "comma" => 0x002c,
        "period" => 0x002e,
        "minus" => 0x002d,
        "equal" => 0x003d,
        "plus" => 0x002b,
        "slash" => 0x002f,
        "backslash" => 0x005c,
        "semicolon" => 0x003b,
        "apostrophe" => 0x0027,
        "grave" => 0x0060,
        "bracketleft" => 0x005b,
        "bracketright" => 0x005d,
        "XF86AudioRaiseVolume" => 0x1008_ff13,
        "XF86AudioLowerVolume" => 0x1008_ff11,
        "XF86AudioMute" => 0x1008_ff12,
        "XF86AudioPlay" => 0x1008_ff14,
        "XF86AudioNext" => 0x1008_ff17,
        "XF86AudioPrev" => 0x1008_ff16,
        "XF86MonBrightnessUp" => 0x1008_ff02,
        "XF86MonBrightnessDown" => 0x1008_ff03,
        _ => return None,
    };
    Some(sym)
}
