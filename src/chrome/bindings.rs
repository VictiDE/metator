//! What the chrome keeps of the key bindings of its actions (`switcher-next`,
//! `switcher-previous`, `toggle-overview` in `metator.toml`, registered with
//! the other bindings in `crate::bindings`): the modifiers of the chord that
//! fired last, which keep the switcher open while they are held.

use std::collections::HashMap;

use super::settings::ChromeAction;

#[derive(Debug, Default)]
pub struct ChromeBindings {
    /// The modifier mask of the binding that fired last, per action.
    last_mask: HashMap<ChromeAction, u32>,
}

impl ChromeBindings {
    /// A binding of `action` with these modifiers (the protocol's mask) fired.
    pub fn fired(&mut self, action: ChromeAction, mask: u32) {
        self.last_mask.insert(action, mask);
    }

    /// The modifiers that keep the switcher open: those of the binding that
    /// opened or moved it.
    pub fn hold_of(&self, action: ChromeAction) -> u32 {
        self.last_mask.get(&action).copied().unwrap_or(0)
    }

    /// The action came from elsewhere (the shell's socket): nothing held.
    pub fn forget_mask(&mut self, action: ChromeAction) {
        self.last_mask.remove(&action);
    }
}
