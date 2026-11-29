//! Keys on metator's own surfaces (the window menu, the switcher, the
//! overview) and the key bindings of the settings seam.
//!
//! metator gets `wl_keyboard` events for its shell surfaces on its own
//! connection. It does not link xkbcommon: the few keys its surfaces act on
//! are the same on every layout, so they are read by their Linux key code.
//! Typing into a filter (a later step) needs xkbcommon and the keymap.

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

    /// Its xkb keysym, as scenes name keys (`on key Escape`).
    pub fn keysym(self) -> u32 {
        match self {
            Key::Escape => 0xff1b,
            Key::Return => 0xff0d,
            Key::Tab => 0xff09,
            Key::Space => 0x20,
            Key::Left => 0xff51,
            Key::Up => 0xff52,
            Key::Right => 0xff53,
            Key::Down => 0xff54,
            Key::Home => 0xff50,
            Key::End => 0xff57,
            Key::Backspace => 0xff08,
            Key::Delete => 0xffff,
            Key::Digit(d) => 0x30 + u32::from(d),
        }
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
