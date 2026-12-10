//! Plugins' key remap tables (victi-session's docs/plugins.md, "Key
//! remaps"): the shell sends the approved tables of the enabled plugins
//! (`plugin-remaps`, docs/ipc.md); metator picks, in every update, the
//! rules for the window that has focus and gives them to limen
//! (`limen_seat_v1.set_key_remaps`, capability `key_remaps`) in the same
//! update as the focus, so the two never disagree. limen applies them to
//! the keys before anything else sees them (its `input::remap`).
//!
//! What applies to a window: for each plugin, in the order the shell gave
//! them (the order they were enabled), the rules of its named layer that
//! is on, then of its base layer; in each, those for the window's app id
//! (a window rule's glob) before those for every window. The first rule
//! for a key and its modifiers wins: an earlier plugin's over a later
//! one's. A plugin whose rules, added to the ones before, would leave no
//! key that types Escape or Return is left out (and said in the log).
//!
//! Nothing is given while metator holds the keyboard (the switcher, the
//! overview, a window menu, a plugin's keyboard mode) or while the focused
//! window is a password, polkit or secret prompt
//! (`victi_config::plugin::keys::protected_app`; limen checks that too,
//! and the lock and layer surfaces itself).
//!
//! A named layer is switched on and off by the plugin's own shortcut that
//! the table names (`LAYER@ACTION`): metator does it when the shortcut is
//! pressed, before the shell hears it, so a plugin whose process hangs
//! keeps working remaps and its layer switch. The panic combination
//! (limen's `key_panic`) drops every table until the shell sends them
//! again.

use std::collections::BTreeMap;

use victi_config::plugin::remap::{Combo, Table, code};

use crate::rules::Pattern;

/// The tables, the layers on, and what limen was last given.
#[derive(Debug, Default)]
pub struct Remaps {
    tables: Vec<Table>,
    /// Plugin → its named layer that is on (base when absent).
    layers: BTreeMap<String, String>,
}

impl Remaps {
    /// The shell's tables (`plugin-remaps`). A layer stays on for a plugin
    /// whose tables still have it.
    pub fn set(&mut self, tables: Vec<Table>) {
        self.layers
            .retain(|plugin, layer| tables.iter().any(|t| &t.plugin == plugin && &t.layer == layer));
        self.tables = tables;
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// The panic combination: every table goes, until the shell sends
    /// them again.
    pub fn drop_all(&mut self) {
        self.tables.clear();
        self.layers.clear();
    }

    /// A plugin's shortcut was pressed: if it switches one of the plugin's
    /// layers, that layer goes on (or off, if it was on). Whether it did.
    pub fn shortcut(&mut self, plugin: &str, action: &str) -> bool {
        let Some(layer) = self
            .tables
            .iter()
            .find(|t| t.plugin == plugin && t.action.as_deref() == Some(action))
            .map(|t| t.layer.clone())
        else {
            return false;
        };
        if self.layers.get(plugin) == Some(&layer) {
            self.layers.remove(plugin);
            tracing::info!("key remaps: {plugin}'s layer {layer} off");
        } else {
            tracing::info!("key remaps: {plugin}'s layer {layer} on");
            self.layers.insert(plugin.to_owned(), layer);
        }
        true
    }

    /// The layer on for each plugin that has one on.
    pub fn layers(&self) -> &BTreeMap<String, String> {
        &self.layers
    }

    /// The rules for a window of `app` (none: no window has focus),
    /// as limen takes them.
    pub fn rules_for(&self, app: Option<&str>) -> Vec<[u32; 4]> {
        let Some(app) = app else {
            return Vec::new();
        };
        let mut plugins: Vec<&str> = Vec::new();
        for t in &self.tables {
            if !plugins.contains(&t.plugin.as_str()) {
                plugins.push(&t.plugin);
            }
        }
        let mut chosen: Vec<(Combo, Combo)> = Vec::new();
        for plugin in plugins {
            let on = self.layers.get(plugin).map_or("base", String::as_str);
            let matches = |t: &&Table| t.app == "*" || Pattern::Glob(t.app.clone()).matches(app);
            let mine: Vec<&Table> = self
                .tables
                .iter()
                .filter(|t| t.plugin == plugin)
                .filter(matches)
                .collect();
            let mut order: Vec<&Table> = Vec::new();
            let layers: &[&str] = if on == "base" { &["base"] } else { &[on, "base"] };
            for &layer in layers {
                order.extend(mine.iter().filter(|t| t.layer == layer && t.app != "*"));
                order.extend(mine.iter().filter(|t| t.layer == layer && t.app == "*"));
            }
            let mut with = chosen.clone();
            for t in order {
                for &(from, to) in &t.rules {
                    if !with.iter().any(|(f, _)| *f == from) {
                        with.push((from, to));
                    }
                }
            }
            if can_type(&with, code::ESCAPE) && can_type(&with, code::RETURN) {
                chosen = with;
            } else {
                tracing::warn!(
                    "key remaps: {plugin}'s rules left out for {app}: with the others, no key would type Escape or Return"
                );
            }
        }
        chosen
            .into_iter()
            .map(|(f, t)| {
                [
                    u32::from(f.code),
                    u32::from(f.mods),
                    u32::from(t.code),
                    u32::from(t.mods),
                ]
            })
            .collect()
    }
}

impl crate::conn::Wm {
    /// In every update, after the focus: the rules for the window that has
    /// focus, to every seat that has not been given them yet. Nothing while
    /// metator holds the keyboard or a protected prompt has focus.
    pub(crate) fn sync_remaps(&mut self, targets: &crate::model::Targets) {
        use limen_protocols::window_management::client::limen_window_manager_v1::Capabilities;
        if self.mirror.capabilities & Capabilities::KeyRemaps.bits() == 0 {
            return;
        }
        let rules = if self.remaps.is_empty() || self.chrome_has_keyboard() || self.chrome.keymode.active.is_some() {
            Vec::new()
        } else {
            let app = targets
                .focus
                .and_then(|id| self.model.window(id))
                .map(|w| w.info.app_id.clone().unwrap_or_default());
            match app {
                Some(a) if victi_config::plugin::keys::protected_app(&a) => Vec::new(),
                app => self.remaps.rules_for(app.as_deref()),
            }
        };
        let bytes = wire(&rules);
        for seat in self.mirror.seats.values_mut() {
            if seat.sent_remaps.as_ref() == Some(&bytes) || (seat.sent_remaps.is_none() && bytes.is_empty()) {
                continue;
            }
            tracing::debug!("key remaps: {} rules given", rules.len());
            seat.proxy.set_key_remaps(bytes.clone());
            seat.sent_remaps = Some(bytes.clone());
        }
    }

    /// limen's `key_panic`: the tables go (limen dropped its own already),
    /// a keyboard mode ends, and the shell is told (it turns plugins' keys
    /// off for the session and says so once).
    pub(crate) fn key_panic(&mut self) {
        tracing::info!("the panic combination: plugins' key remaps and keyboard mode dropped");
        self.remaps.drop_all();
        // limen removed its table: what it has now is none.
        for seat in self.mirror.seats.values_mut() {
            seat.sent_remaps = Some(Vec::new());
        }
        if self.chrome.keymode.active.is_some() {
            self.chrome.keymode.ending = Some(crate::chrome::keymode::Why::Panic);
        }
        self.tell_shell(serde_json::json!({ "event": "plugin-keys-panic" }));
        self.manager.update_dirty();
    }
}

/// Whether the plain key `code` can still be typed: not remapped as a
/// plain key, or made by a rule.
fn can_type(rules: &[(Combo, Combo)], code: u16) -> bool {
    let plain = Combo { mods: 0, code };
    !rules.iter().any(|(f, _)| *f == plain) || rules.iter().any(|(_, t)| *t == plain)
}

/// The rules as `set_key_remaps` takes them: four native-endian uint32
/// each.
pub fn wire(rules: &[[u32; 4]]) -> Vec<u8> {
    rules.iter().flatten().flat_map(|v| v.to_ne_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(words: &str) -> Vec<Table> {
        let w: Vec<String> = words.split_whitespace().map(str::to_owned).collect();
        victi_config::plugin::remap::parse_wire(&w).unwrap()
    }

    const CAPS: u32 = 58;
    const ESC: u32 = 1;
    const H: u32 = 35;
    const LEFT: u32 = 105;
    const F1: u32 = 59;
    const TAB: u32 = 15;
    const RETURN: u32 = 28;

    #[test]
    fn the_window_s_rules_its_layer_and_the_first_plugin_win() {
        let mut r = Remaps::default();
        r.set(tables(
            "a * base CapsLock>Escape,h>Left \
             a org.example.* base F1>Ctrl+Tab \
             a * nav@nav h>Down \
             b * base h>Right,CapsLock>Return",
        ));
        // A window of another app: a's base, then b's rules for keys a left.
        let other = r.rules_for(Some("org.other.app"));
        assert_eq!(other, [[CAPS, 0, ESC, 0], [H, 0, LEFT, 0]]);
        // The app's own rules come with them.
        let own = r.rules_for(Some("org.example.editor"));
        assert!(own.contains(&[F1, 0, TAB, 2]), "{own:?}");
        // No window: nothing.
        assert!(r.rules_for(None).is_empty());
        // The layer: on with its shortcut, its rule before base's.
        assert!(r.shortcut("a", "nav"));
        assert_eq!(r.rules_for(Some("x"))[0], [H, 0, 108, 0]);
        assert!(r.rules_for(Some("x")).contains(&[CAPS, 0, ESC, 0]));
        // Pressed again: off.
        assert!(r.shortcut("a", "nav"));
        assert_eq!(r.rules_for(Some("x"))[1], [H, 0, LEFT, 0]);
        // Another plugin's shortcut, or an action that is no layer's.
        assert!(!r.shortcut("b", "nav"));
        assert!(!r.shortcut("a", "other"));
        // New tables keep a layer that is still there, drop one that is not.
        r.shortcut("a", "nav");
        r.set(tables("a * nav@nav h>Down"));
        assert_eq!(r.layers().get("a").map(String::as_str), Some("nav"));
        r.set(tables("a * base h>Down"));
        assert!(r.layers().is_empty());
        // The panic combination.
        r.drop_all();
        assert!(r.is_empty() && r.rules_for(Some("x")).is_empty());
    }

    /// Two plugins that each leave Return typable but not together: the
    /// later one is left out.
    #[test]
    fn plugins_together_never_take_escape_or_return() {
        let mut r = Remaps::default();
        r.set(tables("a * base Return>a,Menu>Return b * base Menu>b"));
        let rules = r.rules_for(Some("x"));
        assert!(rules.contains(&[RETURN, 0, 30, 0]));
        // b's Menu>b is a key a already took: a's wins, Return still typed.
        assert!(rules.contains(&[127, 0, RETURN, 0]));
        let mut r = Remaps::default();
        r.set(tables("b * base Menu>b a * base Return>a,Menu>Return"));
        // Now b comes first and takes Menu: a's table would leave no Return.
        let rules = r.rules_for(Some("x"));
        assert_eq!(rules, [[127, 0, 48, 0]]);
    }

    #[test]
    fn the_wire_is_four_numbers_a_rule() {
        let bytes = wire(&[[CAPS, 0, ESC, 0]]);
        assert_eq!(bytes.len(), 16);
        assert_eq!(u32::from_ne_bytes(bytes[0..4].try_into().unwrap()), CAPS);
    }
}
