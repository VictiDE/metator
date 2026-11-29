//! Text from key presses on metator's own surfaces, through xkbcommon and
//! the keymap the compositor sends (`wl_keyboard.keymap`): what the
//! overview's filter is typed with. The keys metator's surfaces act on are
//! still read by their codes (`keys.rs`), the same on every layout.

use std::os::fd::OwnedFd;

use xkbcommon::xkb;

/// A keymap and its state: modifiers and layout, as `wl_keyboard` says.
pub struct Composer {
    state: xkb::State,
}

impl std::fmt::Debug for Composer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Composer")
    }
}

impl Composer {
    /// From `wl_keyboard.keymap` (`xkb_v1` format).
    pub fn from_fd(fd: OwnedFd, size: u32) -> Option<Composer> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        // SAFETY: the compositor sends a read-only keymap of `size` bytes;
        // xkbcommon maps it privately and reads it once.
        let keymap = unsafe {
            xkb::Keymap::new_from_fd(
                &context,
                fd,
                size as usize,
                xkb::KEYMAP_FORMAT_TEXT_V1,
                xkb::KEYMAP_COMPILE_NO_FLAGS,
            )
        };
        match keymap {
            Ok(Some(keymap)) => Some(Composer {
                state: xkb::State::new(&keymap),
            }),
            Ok(None) => {
                tracing::warn!("chrome: the compositor's keymap does not compile; no text from keys");
                None
            }
            Err(e) => {
                tracing::warn!("chrome: the compositor's keymap cannot be read ({e}); no text from keys");
                None
            }
        }
    }

    /// From rules, model, layout names (`""` for the defaults): for tests.
    pub fn from_names(layout: &str) -> Option<Composer> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(&context, "", "", layout, "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)?;
        Some(Composer {
            state: xkb::State::new(&keymap),
        })
    }

    /// `wl_keyboard.modifiers`.
    pub fn modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        self.state.update_mask(depressed, latched, locked, 0, 0, group);
    }

    /// The text a key (Linux code) makes with the modifiers held now, if it
    /// makes any printable text.
    pub fn text(&self, code: u32) -> Option<String> {
        let text = self.state.key_get_utf8(xkb::Keycode::new(code + 8));
        (!text.is_empty() && !text.chars().any(char::is_control)).then_some(text)
    }
}
