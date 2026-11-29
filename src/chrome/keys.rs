//! Keys on metator's own surfaces (the window menu, the switcher, the
//! overview).
//!
//! metator gets `wl_keyboard` events for its shell surfaces on its own
//! connection. The few keys its surfaces act on are the same on every
//! layout, so they are read by their Linux key code. What a key types (the
//! overview's filter) is scaena's to make, with the compositor's keymap
//! (`stage::Stage::key`); so are the keysyms its scenes hear.

/// A key one of metator's surfaces acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Escape,
    Return,
    Tab,
    Space,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Backspace,
    Delete,
    /// 1 to 9 on the row above the letters (and 0, as 0).
    Digit(u8),
}

impl Key {
    /// The key with this Linux input event code (`KEY_*`), if it is one of
    /// these.
    pub fn from_code(code: u32) -> Option<Key> {
        Some(match code {
            1 => Key::Escape,
            28 | 96 => Key::Return,
            15 => Key::Tab,
            57 => Key::Space,
            105 => Key::Left,
            106 => Key::Right,
            103 => Key::Up,
            108 => Key::Down,
            102 => Key::Home,
            107 => Key::End,
            14 => Key::Backspace,
            111 => Key::Delete,
            2..=10 => Key::Digit((code - 1) as u8),
            11 => Key::Digit(0),
            _ => return None,
        })
    }
}

/// xkb modifier masks of the usual keymaps (`wl_keyboard.modifiers`), the
/// same values `limen_seat_v1.modifiers` uses.
pub mod mask {
    pub const SHIFT: u32 = 1;
    pub const CTRL: u32 = 4;
    pub const ALT: u32 = 8;
    pub const LOGO: u32 = 64;
}
