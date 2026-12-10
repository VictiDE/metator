//! A plugin's keyboard mode (victi-session's docs/plugins.md, "Keys"): for
//! a moment the keys go to a table the plugin declared, and the plugin is
//! told only the names of its actions.
//!
//! The shell asks for it (`plugin-mode`, docs/ipc.md) when a plugin starts
//! its mode from its own shortcut's action, with the table from the
//! plugin's approved manifest. metator takes the keyboard the way its own
//! switcher and overview do: a shell surface of its own (`wm/keymode/`,
//! one transparent pixel: the shell draws the panel that says the mode is
//! on and lists its keys) is given the keyboard once it has drawn
//! (`hold.rs`), and the keys come to metator on its own connection, not to
//! any client. A key is matched by what it is on the keymap's first layout
//! (as bindings are), with Shift or without:
//!
//! - Escape always ends the mode; it cannot be listed;
//! - a listed key is told to the shell as its action's name
//!   (`plugin-mode`), never the key, and the timeout starts again;
//! - a modifier alone does nothing;
//! - any other key (also one with Ctrl, Alt or Super) ends the mode, or is
//!   swallowed, as the plugin declared.
//!
//! Above the normal bindings: while the mode holds the keyboard every
//! binding of metator.toml, of the scripts and of the plugins is disabled,
//! except those that cannot be inhibited (the lock, the session menu, the
//! way out of a window that takes every key: `allow_inhibiting = false`).
//! limen's own keys (VT switching) never pass through metator.
//!
//! It never starts while the session is locked, while another mode is on
//! (the first wins), while the switcher, the overview or a window menu is
//! open, while a layer surface holds the keyboard (the polkit and network
//! dialogs, the portal's pickers, the launcher, the session menu), or while
//! a password, polkit or secret prompt is shown (victi-config's
//! `plugin::keys::protected_app`). It ends on Escape, on its timeout
//! without a key, on the lock, when such a prompt appears, when its surface
//! loses the keyboard or the focus goes to another output, when the
//! switcher or the overview opens, and when the shell says so
//! (`plugin-mode-end`: the plugin stopped, was turned off or hung). Every
//! end is told (`plugin-mode-end` with why).

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Shell;
use super::hold::KeyHold;
use super::keys::mask;
use super::stage::Kind;
use crate::conn::Wm;
use crate::geom::IRect;
use crate::model::OutputId;

/// The longest a mode waits for a key.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(60);
/// The most keys a table lists.
pub const MAX_KEYS: usize = 32;

/// XKB's Escape.
const ESCAPE: u32 = 0xff1b;

/// A mode as the shell asks for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub plugin: String,
    /// Without a key for this long, it ends.
    pub timeout: Duration,
    /// An unlisted key is swallowed (else it ends the mode).
    pub swallow: bool,
    pub keys: Vec<ModeKey>,
}

/// One key of the table.
#[derive(Debug, Clone, PartialEq)]
pub struct ModeKey {
    /// The keysym on the key's first level (a letter lower-case).
    pub keysym: u32,
    pub shift: bool,
    pub action: String,
}

impl Spec {
    /// `PLUGIN TIMEOUT_MS end|swallow [KEY ACTION]...`.
    pub fn parse(words: &[String]) -> Result<Spec, String> {
        let usage = || "usage: plugin-mode PLUGIN TIMEOUT_MS end|swallow [KEY ACTION]...".to_owned();
        let [plugin, timeout, unlisted, keys @ ..] = words else {
            return Err(usage());
        };
        if keys.len() % 2 != 0 || keys.is_empty() || keys.len() > 2 * MAX_KEYS {
            return Err(usage());
        }
        if !name_ok(plugin, 128, true) {
            return Err(format!("plugin-mode: \"{plugin}\" is not a plugin's id"));
        }
        let ms: u64 = timeout.parse().map_err(|_| usage())?;
        let timeout = Duration::from_millis(ms);
        if timeout < Duration::from_secs(1) || timeout > MAX_TIMEOUT {
            return Err("plugin-mode: a timeout of 1000 to 60000 ms".into());
        }
        let swallow = match unlisted.as_str() {
            "end" => false,
            "swallow" => true,
            _ => return Err(usage()),
        };
        let mut table = Vec::new();
        for pair in keys.chunks(2) {
            let chord: victi_config::Chord = pair[0].parse()?;
            let m = chord.modifiers;
            if !(m.is_empty() || m == victi_config::Modifiers::SHIFT) {
                return Err(format!("plugin-mode: \"{chord}\": a key alone or with Shift"));
            }
            let keysym = chord.keysym();
            if keysym == 0 || keysym == ESCAPE {
                return Err(format!("plugin-mode: \"{chord}\" cannot be listed"));
            }
            if !name_ok(&pair[1], 32, false) {
                return Err(format!("plugin-mode: \"{}\" is not an action's name", pair[1]));
            }
            let shift = m == victi_config::Modifiers::SHIFT;
            if table.iter().any(|k: &ModeKey| k.keysym == keysym && k.shift == shift) {
                return Err(format!("plugin-mode: \"{chord}\" is listed twice"));
            }
            table.push(ModeKey {
                keysym,
                shift,
                action: pair[1].clone(),
            });
        }
        Ok(Spec {
            plugin: plugin.clone(),
            timeout,
            swallow,
            keys: table,
        })
    }
}

/// A plugin's id (letters, digits, '.', '-', '_') or an action's name.
fn name_ok(s: &str, most: usize, dots: bool) -> bool {
    !s.is_empty()
        && s.len() <= most
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || (dots && b == b'.'))
}

/// Why a mode ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Escape,
    Timeout,
    Unlisted,
    Lock,
    /// Its surface lost the keyboard, the focus went to another output, or
    /// the switcher, the overview or a window menu opened.
    Focus,
    /// A password, polkit or secret prompt appeared.
    Protected,
    /// The shell ended it (the plugin stopped, was turned off, hung, or
    /// left its mode).
    Ended,
    /// Its surface did not draw or did not get the keyboard.
    NoKeyboard,
    /// The panic combination (Ctrl+Alt+Shift+Escape).
    Panic,
}

impl Why {
    pub fn word(self) -> &'static str {
        match self {
            Why::Escape => "escape",
            Why::Timeout => "timeout",
            Why::Unlisted => "unlisted",
            Why::Lock => "lock",
            Why::Focus => "focus",
            Why::Protected => "protected",
            Why::Ended => "ended",
            Why::NoKeyboard => "no-keyboard",
            Why::Panic => "panic",
        }
    }
}

/// What a key does in the mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    Action(String),
    End(Why),
}

/// A modifier key (limen's list: Shift to Hyper, the ISO locks and level
/// shifts, Mode_switch, Num_Lock).
fn is_modifier(keysym: u32) -> bool {
    matches!(keysym, 0xffe1..=0xffee | 0xfe01..=0xfe13 | 0xff7e | 0xff7f)
}

/// A pressed key, in the mode: `base` is the keysym on the key's first
/// level of the keymap's first layout (0 if it has none there), `keysym`
/// what it makes now, `mods` the depressed modifiers' mask.
pub fn outcome(spec: &Spec, base: u32, keysym: u32, mods: u32) -> Outcome {
    if keysym == ESCAPE || base == ESCAPE {
        return Outcome::End(Why::Escape);
    }
    if is_modifier(keysym) || is_modifier(base) {
        return Outcome::Nothing;
    }
    let other = mods & (mask::CTRL | mask::ALT | mask::LOGO) != 0;
    let shift = mods & mask::SHIFT != 0;
    let key = lower(if base != 0 { base } else { keysym });
    if !other && let Some(k) = spec.keys.iter().find(|k| k.keysym == key && k.shift == shift) {
        return Outcome::Action(k.action.clone());
    }
    if spec.swallow {
        Outcome::Nothing
    } else {
        Outcome::End(Why::Unlisted)
    }
}

/// An upper-case Latin letter's keysym as its lower-case one.
fn lower(keysym: u32) -> u32 {
    if (u32::from(b'A')..=u32::from(b'Z')).contains(&keysym) {
        keysym + 32
    } else {
        keysym
    }
}

/// A request from the socket.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Enter(Spec),
    /// `plugin-mode-end PLUGIN` (`*`: whatever mode is on).
    End(String),
}

/// The mode on now.
#[derive(Debug)]
pub struct Active {
    pub spec: Spec,
    pub output: OutputId,
    pub output_name: String,
    pub deadline: Instant,
    /// Its surface has the keyboard, and the shell was told.
    pub started: bool,
}

/// The mode's state in the chrome.
#[derive(Default)]
pub struct KeyMode {
    pub active: Option<Active>,
    pub requests: Vec<(Request, std::sync::mpsc::Sender<Value>)>,
    pub(super) shell: Option<Shell>,
    pub hold: KeyHold,
    pub focused: bool,
    /// An end decided outside an update (a key, the keyboard leaving),
    /// done in the next one.
    pub ending: Option<Why>,
}

impl Wm {
    /// Why a mode cannot start now, if it cannot.
    fn keymode_refusal(&self) -> Option<String> {
        if self.bindings.locked() {
            return Some("the session is locked".into());
        }
        if let Some(a) = &self.chrome.keymode.active {
            return Some(format!("another keyboard mode is on ({}'s)", a.spec.plugin));
        }
        if self.chrome.switcher.is_open() || self.chrome.overview.open || self.chrome.menu.is_some() {
            return Some("the switcher, the overview or a window menu is open".into());
        }
        if let Some(ns) = self.keyboard_layer() {
            return Some(format!("a dialog or panel holds the keyboard ({ns})"));
        }
        if let Some(app) = self.protected_window() {
            return Some(format!("a password or authorization prompt is shown ({app})"));
        }
        None
    }

    /// A layer surface that takes the keyboard (exclusive, top or overlay):
    /// its namespace.
    fn keyboard_layer(&self) -> Option<String> {
        use limen_protocols::window_management::client::limen_layer_v1::{KeyboardInteractivity, Layer};
        self.mirror
            .layers
            .values()
            .find(|l| {
                l.keyboard_interactivity == Some(KeyboardInteractivity::Exclusive)
                    && matches!(l.layer, Some(Layer::Top | Layer::Overlay))
            })
            .map(|l| l.namespace.clone().unwrap_or_default())
    }

    /// A window of a password, polkit or secret prompt: its app id.
    fn protected_window(&self) -> Option<String> {
        self.model
            .windows()
            .filter_map(|w| w.info.app_id.as_deref())
            .find(|a| victi_config::plugin::keys::protected_app(a))
            .map(str::to_owned)
    }

    /// The answers to the socket's requests, then the mode's surface: made,
    /// placed, given the keyboard, or the mode ended. In every update.
    pub(super) fn sync_keymode(&mut self, qh: &wayland_client::QueueHandle<Wm>) {
        let now = Instant::now();
        for (request, reply) in std::mem::take(&mut self.chrome.keymode.requests) {
            let answer = match request {
                Request::Enter(spec) => match self.keymode_refusal() {
                    Some(why) => {
                        tracing::info!("plugin-mode: {}'s mode refused: {why}", spec.plugin);
                        json!({ "ok": false, "error": why })
                    }
                    None => match self.model.focused_output().and_then(|o| {
                        let name = self.mirror.outputs.get(&o)?.name.clone()?;
                        Some((o, name))
                    }) {
                        None => json!({ "ok": false, "error": "no output has the focus" }),
                        Some((output, output_name)) => {
                            tracing::info!("plugin-mode: {}'s mode on {output_name}", spec.plugin);
                            let deadline = now + spec.timeout;
                            self.chrome.keymode.active = Some(Active {
                                spec,
                                output,
                                output_name: output_name.clone(),
                                deadline,
                                started: false,
                            });
                            json!({ "ok": true, "output": output_name })
                        }
                    },
                },
                Request::End(plugin) => {
                    if self
                        .chrome
                        .keymode
                        .active
                        .as_ref()
                        .is_some_and(|a| plugin == "*" || a.spec.plugin == plugin)
                    {
                        self.end_keymode(Why::Ended);
                    }
                    json!({ "ok": true })
                }
            };
            let _ = reply.send(answer);
        }
        let Some(active) = &self.chrome.keymode.active else {
            return;
        };
        let (output, deadline) = (active.output, active.deadline);
        // The lock and a prompt first: they take the keyboard too, which
        // is said as the surface losing it in the same update.
        let ending = self.chrome.keymode.ending.take();
        let why = if self.bindings.locked() {
            Some(Why::Lock)
        } else if self.protected_window().is_some() {
            Some(Why::Protected)
        } else if let Some(why) = ending {
            Some(why)
        } else if self.model.focused_output() != Some(output)
            || self.chrome.switcher.is_open()
            || self.chrome.overview.open
            || self.chrome.menu.is_some()
        {
            Some(Why::Focus)
        } else if now >= deadline {
            Some(Why::Timeout)
        } else {
            None
        };
        if let Some(why) = why {
            self.end_keymode(why);
            return;
        }
        let Some(area) = self.model.outputs().iter().find(|o| o.id == output).map(|o| o.geometry) else {
            self.end_keymode(Why::Focus);
            return;
        };
        let rect = IRect::new(area.x, area.y, 1, 1);
        if self.chrome.keymode.shell.is_none() {
            let scale = self.output_scale(output);
            match self.make_shells(Kind::Keymode, &[rect], scale, &[], None, qh) {
                Some((shell, _)) => {
                    self.chrome.keymode.shell = Some(shell);
                    self.chrome.keymode.hold.made(now);
                }
                None => {
                    self.end_keymode(Why::NoKeyboard);
                    return;
                }
            }
        }
        let shell = self.chrome.keymode.shell.as_mut().expect("made above");
        Self::place_shell(shell, rect);
        shell.node.place_top();
        let (scene, proxy) = (shell.scene, shell.shell.clone());
        match self.keymode_hold(scene, now) {
            super::hold::Verdict::Focus => {
                self.chrome.keymode.focused = true;
                self.focus_shell(&proxy);
            }
            super::hold::Verdict::Close(why) => {
                tracing::warn!("plugin-mode: its surface: {why}");
                self.end_keymode(Why::NoKeyboard);
                return;
            }
            super::hold::Verdict::Wait(_) | super::hold::Verdict::Keep => {}
        }
        let started = self.chrome.keymode.active.as_ref().is_some_and(|a| a.started);
        self.bindings.set_mode_layer(started);
        self.wake_at(deadline);
    }

    /// What the mode's surface may do with the keyboard now.
    fn keymode_hold(&mut self, scene: super::stage::SceneId, now: Instant) -> super::hold::Verdict {
        let drawn = self
            .chrome
            .stage
            .as_ref()
            .and_then(|stage| stage.presented(scene, 0))
            .is_some_and(|(w, h)| w > 0 && h > 0);
        let keyboard = self.chrome.input.has_keyboard();
        let verdict = self.chrome.keymode.hold.check(now, drawn, keyboard);
        match verdict {
            super::hold::Verdict::Wait(at) => self.wake_at(at.min(now + Duration::from_millis(40))),
            super::hold::Verdict::Focus if keyboard => self.wake_at(now + KeyHold::ENTER),
            _ => {}
        }
        verdict
    }

    /// Ends the mode: its surface goes, the keyboard goes back to the
    /// focused window, the bindings come back, the shell is told why.
    /// Inside an update.
    pub(super) fn end_keymode(&mut self, why: Why) {
        let Some(active) = self.chrome.keymode.active.take() else {
            return;
        };
        tracing::info!("plugin-mode: {}'s mode ended: {}", active.spec.plugin, why.word());
        self.chrome.keymode.ending = None;
        if let Some(shell) = self.chrome.keymode.shell.take() {
            self.destroy_shell(shell);
        }
        if std::mem::take(&mut self.chrome.keymode.focused) {
            self.unfocus_shell();
        }
        self.chrome.keymode.hold.reset();
        self.bindings.set_mode_layer(false);
        self.tell_plugin_mode(json!({
            "event": "plugin-mode-end", "plugin": active.spec.plugin, "why": why.word(),
        }));
    }

    /// The mode's surface got the keyboard: the mode is on, and the shell
    /// is told (it shows the panel).
    pub(crate) fn keymode_entered(&mut self) {
        self.chrome.keymode.hold.entered();
        let Some(a) = self.chrome.keymode.active.as_mut() else {
            return;
        };
        if a.started {
            return;
        }
        a.started = true;
        a.deadline = Instant::now() + a.spec.timeout;
        let event = json!({ "event": "plugin-mode-start", "plugin": a.spec.plugin, "output": a.output_name });
        self.tell_plugin_mode(event);
        // The bindings step aside in the next update.
        self.manager.update_dirty();
    }

    /// The mode's surface lost the keyboard: the mode ends.
    pub(crate) fn keymode_left(&mut self) {
        if self.chrome.keymode.active.is_some() {
            self.chrome.keymode.ending.get_or_insert(Why::Focus);
            self.manager.update_dirty();
        }
    }

    /// A key pressed on the mode's surface.
    pub(crate) fn keymode_key(&mut self, base: u32, keysym: u32, mods: u32) {
        if self.chrome.keymode.ending.is_some() {
            return;
        }
        let Some(a) = self.chrome.keymode.active.as_mut().filter(|a| a.started) else {
            return;
        };
        match outcome(&a.spec, base, keysym, mods) {
            Outcome::Nothing => {}
            Outcome::Action(action) => {
                a.deadline = Instant::now() + a.spec.timeout;
                let event = json!({ "event": "plugin-mode", "plugin": a.spec.plugin, "action": action });
                self.tell_plugin_mode(event);
                self.manager.update_dirty();
            }
            Outcome::End(why) => {
                self.chrome.keymode.ending = Some(why);
                self.manager.update_dirty();
            }
        }
    }

    /// Whether the mode's surface holds (or is being given) the keyboard.
    pub(crate) fn keymode_focused(&self) -> bool {
        self.chrome.keymode.focused
    }

    /// `plugin-mode` and `plugin-mode-end` from the socket, answered in the
    /// next update.
    pub(crate) fn keymode_request(&mut self, request: Request, reply: std::sync::mpsc::Sender<Value>) {
        if !self.chrome.active() {
            let _ = reply.send(json!({ "ok": false, "error": "metator draws no surfaces (--no-scenes)" }));
            return;
        }
        self.chrome.keymode.requests.push((request, reply));
    }

    fn tell_plugin_mode(&self, event: Value) {
        self.tell_shell(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(swallow: bool) -> Spec {
        let words: Vec<String> = format!(
            "org.example.resize 10000 {} h narrower l wider Shift+h much-narrower Return done",
            if swallow { "swallow" } else { "end" }
        )
        .split(' ')
        .map(str::to_owned)
        .collect();
        Spec::parse(&words).unwrap()
    }

    #[test]
    fn a_listed_key_is_its_action_escape_ends_and_others_end_or_are_swallowed() {
        let s = spec(false);
        // On the first layout's key, with or without the layout's own letter.
        assert_eq!(
            outcome(&s, 'h' as u32, 'h' as u32, 0),
            Outcome::Action("narrower".into())
        );
        assert_eq!(outcome(&s, 'h' as u32, 0x6d0, 0), Outcome::Action("narrower".into()));
        assert_eq!(
            outcome(&s, 'h' as u32, 'H' as u32, mask::SHIFT),
            Outcome::Action("much-narrower".into())
        );
        assert_eq!(outcome(&s, 0xff0d, 0xff0d, 0), Outcome::Action("done".into()));
        assert_eq!(outcome(&s, ESCAPE, ESCAPE, 0), Outcome::End(Why::Escape));
        assert_eq!(outcome(&s, ESCAPE, ESCAPE, mask::SHIFT), Outcome::End(Why::Escape));
        // A modifier alone waits.
        assert_eq!(outcome(&s, 0xffe1, 0xffe1, 0), Outcome::Nothing);
        // With Ctrl, Alt or Super a listed key is not the mode's.
        assert_eq!(
            outcome(&s, 'h' as u32, 'h' as u32, mask::CTRL),
            Outcome::End(Why::Unlisted)
        );
        assert_eq!(outcome(&s, 'q' as u32, 'q' as u32, 0), Outcome::End(Why::Unlisted));
        let s = spec(true);
        assert_eq!(outcome(&s, 'q' as u32, 'q' as u32, 0), Outcome::Nothing);
        assert_eq!(outcome(&s, 'h' as u32, 'h' as u32, mask::LOGO), Outcome::Nothing);
        assert_eq!(outcome(&s, ESCAPE, ESCAPE, 0), Outcome::End(Why::Escape));
    }

    #[test]
    fn a_table_is_checked_whole() {
        let parse = |line: &str| Spec::parse(&line.split(' ').map(str::to_owned).collect::<Vec<_>>());
        assert!(parse("p 10000 end h a").is_ok());
        for bad in [
            "p 10000 end Escape a",
            "p 10000 end Ctrl+h a",
            "p 10000 end h a h b",
            "p 999 end h a",
            "p 60001 end h a",
            "p 10000 maybe h a",
            "p 10000 end h",
            "p 10000 end",
            "p/x 10000 end h a",
            "p 10000 end h ../a",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let many: Vec<String> = (1..=24).map(|n| format!("F{n} a")).collect();
        let letters: Vec<String> = ('a'..='j').map(|c| format!("{c} a")).collect();
        assert!(parse(&format!("p 10000 end {} {}", many.join(" "), letters.join(" "))).is_err());
    }
}
