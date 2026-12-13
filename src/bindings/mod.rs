//! Key bindings: registered with the compositor from `metator.toml`, mapped
//! back to actions when they are pressed.
//!
//! Every binding is created on every seat. When the configuration changes,
//! all bindings are destroyed and created again from the new list.
//!
//! The list is `[[bindings]]` of `metator.toml`, whose defaults include the
//! chords of metator's own actions. Pointer bindings are in `pointer.rs`, the touchpad's
//! gestures in `gesture.rs`.
//!
//! # Held bindings repeat
//!
//! limen sends `pressed` once per press and `released` when the key comes
//! up; a key's own repeat is never sent. A binding with `repeat` (victi-
//! config's per-binding switch) is run again by metator while its key is
//! held: first after the keyboard's repeat delay, then at its repeat rate,
//! both as limen tells every keyboard (`wl_keyboard.repeat_info`, which is
//! limen.toml's `[input.keyboard]`; limen.toml's defaults while metator has
//! no keyboard). Each run asks for an update (`update_dirty`) and is applied
//! in it, like a press; a run is not queued again before the update that
//! applies the last one, so a slow update makes fewer runs, not a burst.
//!
//! Only the binding pressed last repeats, as only the key pressed last does
//! on a keyboard. The repeat stops, and nothing of it is left to run, when:
//!
//! - its key is released (`released`, which limen sends whatever has the
//!   keyboard then and whatever layout is active, and also for every held
//!   key when the session is paused on a VT switch);
//! - another binding is pressed (which repeats instead if it may);
//! - its binding object goes: a new list from the configuration or the
//!   scripts, or its seat removed (limen sends no `released` for a binding
//!   that is gone);
//! - the session is locked, unless the binding works at the lock screen
//!   (`allow_when_locked`: limen keeps its key the binding's through the
//!   lock and sends its `released`, so it goes on until then). A run
//!   already queued for the update that brings `session_locked` is dropped
//!   ([`Pending::Repeat`]), and a run is queued only once the events read
//!   are dispatched, so the lock is known first (found in a soak run).
//!
//! A focus change by other means (the pointer, the socket, a window opened
//! or closed) does not stop a repeat, as in niri: a held volume key goes on,
//! and a held focus or move binding goes on from the new focus.
//!
//! # The lock and shortcuts inhibitors
//!
//! Each binding tells the compositor its switches once it is made
//! (`limen_key_binding_v1.set_switches`, revision 5 of the protocol):
//! `when_locked` from `allow_when_locked` (only `spawn` and `switch-layout`
//! may have it; the compositor still keeps every key a password could need),
//! `not_inhibitable` from `allow_inhibiting = false` (the lock, the session
//! menu and `toggle-keyboard-shortcuts-inhibit` by default, so the way out
//! of a window that takes every key always works). A binding with neither
//! sends nothing: none is the protocol's default. A reload makes every
//! binding again, so its switches go with it.
//!
//! A `pressed` that comes while the session is locked runs nothing unless
//! the binding has `allow_when_locked`: the compositor sends none for the
//! others; this is metator's own check of the same rule.
//!
//! # The wheel and the touchpad
//!
//! A chord of a step of the wheel or of the touchpad's two-finger scroll
//! (`Super+WheelDown`, `Super+TouchpadUp`) is made with
//! `limen_seat_v1.get_wheel_binding` when limen has the capability
//! `wheel_bindings` (it is skipped and said once otherwise), and enabled
//! and disabled with the rest. limen cuts scrolling into steps and sends a
//! `pressed` and `released` for each; metator runs the action of a step as
//! a key's press, unless the binding acted less than its `cooldown_ms` ago
//! (150 by default): the rate limit is the window manager's, as niri's
//! `cooldown-ms`. No step runs while the session is locked (limen sends
//! none either), and a step never repeats.

pub mod actions;
pub mod gesture;
pub mod keys;
pub mod pointer;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use limen_protocols::window_management::client::limen_key_binding_v1::{self, LimenKeyBindingV1, Switches};
use limen_protocols::window_management::client::limen_pointer_binding_v1::{self, LimenPointerBindingV1};
use limen_protocols::window_management::client::limen_seat_v1::{LimenSeatV1, Modifiers, WheelStep};
use victi_config::{Action, Binding, Chord};
use wayland_client::backend::ObjectId;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

use crate::conn::{Pending, Wm};
use crate::mirror::SeatId;

/// XKB's Escape.
const ESCAPE: u32 = 0xff1b;

/// What a key binding runs: one of victi-config's actions, or a script's
/// (`crate::script`: `metator.bind` with a function, a script's action, a
/// scripted layout).
#[derive(Debug, Clone, PartialEq)]
pub enum Bound {
    Action(Action),
    Script(crate::script::Call),
    /// A plugin's shortcut (`plugin-keys`, from the shell): its press is
    /// told to the shell's subscribers as the plugin's action name only
    /// (`{"event":"plugin-key","plugin":ID,"action":NAME}`); the plugin is
    /// never told the key, and nothing else runs.
    Plugin {
        plugin: String,
        action: String,
    },
}

struct Registered {
    proxy: LimenKeyBindingV1,
    action: Bound,
    seat: SeatId,
    /// The chord's modifiers, as the protocol's mask.
    modifiers: u32,
    /// The switches of its `[[bindings]]` entry (a script's binding: no
    /// repeat, not at the lock screen).
    repeat: bool,
    when_locked: bool,
    /// It cannot be inhibited (`allow_inhibiting = false`): it stays on in
    /// a plugin's keyboard mode too.
    keep_in_mode: bool,
}

/// A wheel or touchpad chord as registered (`get_wheel_binding`).
struct Wheeled {
    proxy: LimenPointerBindingV1,
    action: Bound,
    seat: SeatId,
    modifiers: u32,
    keep_in_mode: bool,
    /// Steps act at most once in this time.
    cooldown: Duration,
    /// When a step of it last acted.
    last: Option<Instant>,
}

/// The user data of a wheel binding's object: told apart from the pointer
/// bindings' (`pointer.rs`).
#[derive(Debug, Clone, Copy)]
pub struct WheelData;

/// A binding whose key is held and which repeats.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    binding: ObjectId,
    /// When it runs again.
    due: Instant,
    /// A run is waiting for the update that applies it.
    queued: bool,
}

/// The keyboard's repeat: delay before the first repeat, then repeats per
/// second (0: keys do not repeat), as `wl_keyboard.repeat_info` says them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepeatInfo {
    pub rate: u32,
    pub delay: Duration,
}

impl Default for RepeatInfo {
    /// limen.toml's defaults, until the compositor says its own.
    fn default() -> Self {
        let keyboard = victi_config::KeyboardConfig::default();
        RepeatInfo {
            rate: keyboard.repeat_rate,
            delay: Duration::from_millis(u64::from(keyboard.repeat_delay)),
        }
    }
}

/// The bindings registered with the compositor.
pub struct KeyBindings {
    list: Vec<Binding>,
    /// The scripts' bindings (`metator.bind`).
    scripted: Vec<(Chord, Bound)>,
    /// The enabled plugins' shortcuts, as the shell says them
    /// (`plugin-keys`): after the list and the scripts', none on a chord
    /// either uses.
    plugins: Vec<(Chord, Bound)>,
    registered: HashMap<ObjectId, Registered>,
    /// The wheel and touchpad chords.
    wheeled: HashMap<ObjectId, Wheeled>,
    /// limen makes wheel bindings (`wheel_bindings`); said once when not
    /// and a chord needs it.
    wheel_able: bool,
    wheel_said: bool,
    /// The binding that repeats while its key is held.
    held: Option<Held>,
    repeat: RepeatInfo,
    /// The session is locked (`session_locked` until `session_unlocked`).
    locked: bool,
    /// A plain Escape on every seat, enabled only while the overview is
    /// open and its overlay does not hold the keyboard yet ([`set_escape`]).
    ///
    /// [`set_escape`]: KeyBindings::set_escape
    escape: Vec<(SeatId, LimenKeyBindingV1)>,
    escape_on: bool,
    /// A plugin's keyboard mode holds the keyboard
    /// ([`KeyBindings::set_mode_layer`]).
    mode_layer: bool,
}

/// One binding as registered: chord, what it runs, its switches.
struct Entry {
    chord: Chord,
    action: Bound,
    repeat: bool,
    when_locked: bool,
    /// `allow_inhibiting = false`: it works over a window that inhibits
    /// keyboard shortcuts.
    not_inhibitable: bool,
    /// A wheel or touchpad chord's time between two steps that act.
    cooldown: Duration,
}

impl Entry {
    /// The switches the compositor is told (`set_switches`).
    fn switches(&self) -> Switches {
        let mut flags = Switches::None;
        if self.when_locked {
            flags |= Switches::WhenLocked;
        }
        if self.not_inhibitable {
            flags |= Switches::NotInhibitable;
        }
        flags
    }
}

impl KeyBindings {
    pub fn new(list: Vec<Binding>) -> KeyBindings {
        KeyBindings {
            list,
            scripted: Vec::new(),
            plugins: Vec::new(),
            registered: HashMap::new(),
            wheeled: HashMap::new(),
            wheel_able: false,
            wheel_said: false,
            held: None,
            repeat: RepeatInfo::default(),
            locked: false,
            escape: Vec::new(),
            escape_on: false,
            mode_layer: false,
        }
    }

    /// The bindings to register, with their switches.
    fn entries(&self) -> Vec<Entry> {
        let mut out: Vec<Entry> = self
            .list
            .iter()
            .map(|b| Entry {
                chord: b.chord.clone(),
                action: Bound::Action(b.action.clone()),
                repeat: b.repeat,
                when_locked: b.allow_when_locked,
                not_inhibitable: !b.allow_inhibiting,
                cooldown: Duration::from_millis(u64::from(b.cooldown_ms)),
            })
            .collect();
        for (chord, bound) in self.scripted.iter().chain(&self.plugins) {
            if !out.iter().any(|e| &e.chord == chord) {
                out.push(Entry {
                    chord: chord.clone(),
                    action: bound.clone(),
                    repeat: false,
                    when_locked: false,
                    not_inhibitable: false,
                    cooldown: Duration::from_millis(u64::from(victi_config::WHEEL_COOLDOWN_MS)),
                });
            }
        }
        out
    }

    /// Every binding that is registered: the configured list, then the
    /// scripts' whose chord the list does not use (`metator.toml` wins).
    pub fn effective(&self) -> Vec<(Chord, Bound)> {
        self.entries().into_iter().map(|e| (e.chord, e.action)).collect()
    }

    /// The configured list.
    pub fn list(&self) -> &[Binding] {
        &self.list
    }

    /// The scripts' bindings.
    pub fn scripted(&self) -> &[(Chord, Bound)] {
        &self.scripted
    }

    /// The plugins' shortcuts.
    pub fn plugins(&self) -> &[(Chord, Bound)] {
        &self.plugins
    }

    /// Replaces the plugins' shortcuts, as [`KeyBindings::set_scripted`].
    pub fn set_plugins<'a>(
        &mut self,
        plugins: Vec<(Chord, Bound)>,
        seats: impl IntoIterator<Item = (SeatId, &'a LimenSeatV1)>,
        qh: &QueueHandle<Wm>,
    ) {
        self.destroy_all();
        self.plugins = plugins;
        for (id, seat) in seats {
            self.register_seat(id, seat, qh);
        }
    }

    /// Replaces the scripts' bindings: destroys every binding and creates
    /// them again on the given seats (inside an update).
    pub fn set_scripted<'a>(
        &mut self,
        scripted: Vec<(Chord, Bound)>,
        seats: impl IntoIterator<Item = (SeatId, &'a LimenSeatV1)>,
        qh: &QueueHandle<Wm>,
    ) {
        self.destroy_all();
        self.scripted = scripted;
        for (id, seat) in seats {
            self.register_seat(id, seat, qh);
        }
    }

    /// Creates and enables every binding on a seat. Enabling is update
    /// state, so this runs inside an update.
    pub fn register_seat(&mut self, seat_id: SeatId, seat: &LimenSeatV1, qh: &QueueHandle<Wm>) {
        for entry in self.entries() {
            if let Some(step) = entry.chord.wheel_step() {
                self.register_wheel(seat_id, seat, entry, step, qh);
                continue;
            }
            let Some((keysym, modifiers)) = keys::chord(&entry.chord) else {
                tracing::warn!("no keysym known for the key of \"{}\"; binding skipped", entry.chord);
                continue;
            };
            let proxy = seat.get_key_binding(keysym, Modifiers::from_bits_truncate(modifiers), qh, ());
            if !self.mode_layer || entry.not_inhibitable {
                proxy.enable();
            }
            // `allow_when_locked` and `allow_inhibiting` are the
            // compositor's to apply (limen's docs/lock-security.md); none
            // is its default.
            let switches = entry.switches();
            if !switches.is_empty() {
                proxy.set_switches(switches);
            }
            self.registered.insert(
                proxy.id(),
                Registered {
                    proxy,
                    action: entry.action,
                    seat: seat_id,
                    modifiers,
                    repeat: entry.repeat,
                    when_locked: entry.when_locked,
                    keep_in_mode: entry.not_inhibitable,
                },
            );
        }
        // Made last, so it wins over a configured plain Escape while it is
        // enabled.
        let escape = seat.get_key_binding(ESCAPE, Modifiers::empty(), qh, ());
        if self.escape_on {
            escape.enable();
        }
        self.escape.push((seat_id, escape));
    }

    /// limen makes wheel bindings (its capability `wheel_bindings`), as its
    /// capabilities say, before any seat.
    pub fn set_wheel_able(&mut self, able: bool) {
        self.wheel_able = able;
    }

    fn register_wheel(&mut self, seat_id: SeatId, seat: &LimenSeatV1, entry: Entry, step: u32, qh: &QueueHandle<Wm>) {
        let step = WheelStep::try_from(step).ok().filter(|_| self.wheel_able);
        let Some(step) = step else {
            if !std::mem::replace(&mut self.wheel_said, true) {
                tracing::warn!(
                    "the compositor binds no steps of the wheel or the touchpad; \"{}\" and any like it skipped",
                    entry.chord
                );
            }
            return;
        };
        let modifiers = keys::modifiers(entry.chord.modifiers);
        let proxy = seat.get_wheel_binding(step, Modifiers::from_bits_truncate(modifiers), qh, WheelData);
        if !self.mode_layer || entry.not_inhibitable {
            proxy.enable();
        }
        self.wheeled.insert(
            proxy.id(),
            Wheeled {
                proxy,
                action: entry.action,
                seat: seat_id,
                modifiers,
                keep_in_mode: entry.not_inhibitable,
                cooldown: entry.cooldown,
                last: None,
            },
        );
    }

    /// A step of a wheel or touchpad chord: what it runs, unless the
    /// session is locked, a keyboard mode holds the keys, or the binding
    /// acted less than its cooldown ago. A step stops a key's repeat, as
    /// any binding pressed does.
    fn wheel_step(&mut self, id: &ObjectId, now: Instant) -> Option<(Bound, u32)> {
        let locked = self.locked;
        let mode_layer = self.mode_layer;
        let w = self.wheeled.get_mut(id)?;
        if locked || (mode_layer && !w.keep_in_mode) {
            return None;
        }
        if w.last
            .is_some_and(|last| now.saturating_duration_since(last) < w.cooldown)
        {
            tracing::trace!("wheel step within its binding's cooldown: ignored");
            return None;
        }
        w.last = Some(now);
        let out = (w.action.clone(), w.modifiers);
        self.stop_repeat("a wheel binding stepped");
        Some(out)
    }

    /// Enables the Escape that closes an overview whose overlay does not
    /// hold the keyboard yet (`chrome/hold.rs`: until its first picture is
    /// on screen the focused window keeps the keyboard, and an Escape typed
    /// then went to the window, leaving the overview open; found in a soak
    /// run), or disables it. Enabling is update state: inside an update.
    pub fn set_escape(&mut self, on: bool) {
        if self.escape_on == on {
            return;
        }
        self.escape_on = on;
        for (_, proxy) in &self.escape {
            if on {
                proxy.enable();
            } else {
                proxy.disable();
            }
        }
    }

    /// A plugin's keyboard mode holds the keyboard (`chrome::keymode`), or
    /// gave it back: the mode is a layer above the bindings, so every
    /// binding steps aside but those that cannot be inhibited (the lock,
    /// the session menu, the way out of a window that takes every key);
    /// a repeat running stops. Enabling is update state: inside an update.
    pub fn set_mode_layer(&mut self, on: bool) {
        if self.mode_layer == on {
            return;
        }
        self.mode_layer = on;
        if on {
            self.stop_repeat("a keyboard mode took the keyboard");
        }
        for r in self.registered.values().filter(|r| !r.keep_in_mode) {
            if on {
                r.proxy.disable();
            } else {
                r.proxy.enable();
            }
        }
        for w in self.wheeled.values().filter(|w| !w.keep_in_mode) {
            if on {
                w.proxy.disable();
            } else {
                w.proxy.enable();
            }
        }
    }

    /// Whether a keyboard mode has the bindings stepped aside.
    pub fn mode_layer(&self) -> bool {
        self.mode_layer
    }

    /// Whether this binding is the Escape of [`KeyBindings::set_escape`].
    fn is_escape(&self, id: &ObjectId) -> bool {
        self.escape.iter().any(|(_, p)| &p.id() == id)
    }

    /// Destroys every binding of a seat that went away.
    pub fn remove_seat(&mut self, seat: SeatId) {
        if let Some(held) = &self.held
            && self.registered.get(&held.binding).is_some_and(|r| r.seat == seat)
        {
            self.stop_repeat("its seat went away");
        }
        self.registered.retain(|_, r| {
            if r.seat == seat {
                r.proxy.destroy();
            }
            r.seat != seat
        });
        self.wheeled.retain(|_, w| {
            if w.seat == seat {
                w.proxy.destroy();
            }
            w.seat != seat
        });
        self.escape.retain(|(s, p)| {
            if *s == seat {
                p.destroy();
            }
            *s != seat
        });
    }

    /// Replaces the whole list: destroys every binding and creates the new
    /// ones on the given seats.
    pub fn replace<'a>(
        &mut self,
        list: Vec<Binding>,
        seats: impl IntoIterator<Item = (SeatId, &'a LimenSeatV1)>,
        qh: &QueueHandle<Wm>,
    ) {
        self.destroy_all();
        self.list = list;
        for (id, seat) in seats {
            self.register_seat(id, seat, qh);
        }
    }

    pub fn destroy_all(&mut self) {
        self.stop_repeat("the bindings were made again");
        for (_, r) in self.registered.drain() {
            r.proxy.destroy();
        }
        for (_, w) in self.wheeled.drain() {
            w.proxy.destroy();
        }
        for (_, p) in self.escape.drain(..) {
            p.destroy();
        }
    }

    /// The keyboard's repeat changed (`wl_keyboard.repeat_info`). A repeat
    /// running goes on at the new rate from its next run.
    pub fn set_repeat_info(&mut self, rate: i32, delay: i32) {
        self.repeat = RepeatInfo {
            rate: u32::try_from(rate).unwrap_or(0),
            delay: Duration::from_millis(u64::try_from(delay).unwrap_or(0)),
        };
        if self.repeat.rate == 0 && self.held.is_some() {
            self.stop_repeat("keys do not repeat any more");
        }
    }

    pub fn repeat_info(&self) -> RepeatInfo {
        self.repeat
    }

    /// The session was locked or unlocked. The lock stops the repeat of a
    /// binding that does not work at the lock screen: what was held down
    /// for the session is not run behind the lock. One that does
    /// (`allow_when_locked`) goes on until its key is released: limen keeps
    /// the key the binding's through the lock and sends its `released`.
    /// Whether a repeat goes on (false: none, or it stopped here, and a run
    /// of it already queued is not to be applied).
    /// The session is locked (`session_locked` until `session_unlocked`).
    pub fn locked(&self) -> bool {
        self.locked
    }

    pub fn set_locked(&mut self, locked: bool) -> bool {
        self.locked = locked;
        let works_locked = self
            .held
            .as_ref()
            .and_then(|h| self.registered.get(&h.binding))
            .is_some_and(|r| r.when_locked);
        if locked && !works_locked {
            self.stop_repeat("the session was locked");
        }
        self.held.is_some()
    }

    /// When the binding held down runs again, if one repeats.
    pub fn repeat_due(&self) -> Option<Instant> {
        self.held.as_ref().filter(|h| !h.queued).map(|h| h.due)
    }

    /// Whether a binding is held down and repeats (for tests and the log).
    pub fn repeating(&self) -> bool {
        self.held.is_some()
    }

    /// The update that applies the last run has started: the next run may
    /// be queued.
    ///
    /// The next run is at least an interval after this one: a run that
    /// waited long for its update is not followed by another at once.
    pub fn repeat_applied(&mut self) {
        let interval = self.repeat_interval();
        if let Some(held) = &mut self.held
            && held.queued
        {
            held.queued = false;
            held.due = held.due.max(Instant::now() + interval);
        }
    }

    fn repeat_interval(&self) -> Duration {
        Duration::from_secs(1) / self.repeat.rate.max(1)
    }

    fn stop_repeat(&mut self, why: &str) {
        if self.held.take().is_some() {
            tracing::debug!("binding repeat stopped: {why}");
        }
    }

    /// `pressed`: the binding (if it may run now) and whether it starts to
    /// repeat. Any binding pressed stops the repeat of another.
    fn pressed(&mut self, id: &ObjectId, now: Instant) -> Option<(Bound, u32)> {
        self.stop_repeat("another binding was pressed");
        let r = self.registered.get(id)?;
        if self.locked && !r.when_locked {
            tracing::debug!("binding pressed while the session is locked: ignored");
            return None;
        }
        // Pressed before limen applied the disabling update.
        if self.mode_layer && !r.keep_in_mode {
            tracing::debug!("binding pressed during a keyboard mode: ignored");
            return None;
        }
        if r.repeat && self.repeat.rate > 0 {
            self.held = Some(Held {
                binding: id.clone(),
                due: now + self.repeat.delay,
                queued: false,
            });
        }
        Some((r.action.clone(), r.modifiers))
    }

    /// `released`: the binding's key came up.
    fn released(&mut self, id: &ObjectId) {
        if self.held.as_ref().is_some_and(|h| &h.binding == id) {
            self.stop_repeat("its key was released");
        }
    }

    /// The binding held down, if its run is due at `now`: what it runs, and
    /// the next run is scheduled. Not again before [`repeat_applied`].
    ///
    /// [`repeat_applied`]: KeyBindings::repeat_applied
    fn repeat_now(&mut self, now: Instant) -> Option<(Bound, u32)> {
        let interval = self.repeat_interval();
        let held = self.held.as_mut().filter(|h| !h.queued && h.due <= now)?;
        let Some(r) = self.registered.get(&held.binding) else {
            self.held = None;
            return None;
        };
        // Late (a long update): the next one an interval from now, not a
        // burst to catch up.
        held.due = (held.due + interval).max(now + interval / 2);
        held.queued = true;
        Some((r.action.clone(), r.modifiers))
    }
}

impl Wm {
    /// In an update: the plugins' shortcuts the shell sent, registered on
    /// every seat that has its bindings (a new seat gets them with the
    /// rest).
    pub(crate) fn plugin_keys_end(&mut self, qh: &QueueHandle<Wm>) {
        let Some(keys) = self.plugin_keys.take() else {
            return;
        };
        let wanted: Vec<(Chord, Bound)> = keys
            .into_iter()
            .map(|(chord, plugin, action)| (chord, Bound::Plugin { plugin, action }))
            .collect();
        if self.bindings.plugins() == wanted.as_slice() {
            return;
        }
        let seats = self
            .mirror
            .seats
            .iter()
            .filter(|(_, s)| s.bindings_registered)
            .map(|(&id, s)| (id, &s.proxy));
        self.bindings.set_plugins(wanted, seats, qh);
    }

    /// Runs what a binding runs, as a press does: a chrome action at once
    /// (the switcher stays open while the chord's modifiers are held), the
    /// rest in the next update.
    /// A repeat's run (`repeat`) is queued as [`Pending::Repeat`], so the
    /// lock can take it back before its update.
    fn run_bound(&mut self, action: Bound, modifiers: u32, repeat: bool) {
        tracing::debug!("binding {}: {:?}", if repeat { "repeated" } else { "pressed" }, action);
        let action = match action {
            Bound::Action(action) => action,
            Bound::Script(call) if repeat => {
                self.pending.push(Pending::Repeat(Bound::Script(call)));
                return;
            }
            Bound::Script(call) => {
                self.pending.push(Pending::Script(call));
                return;
            }
            // Only the action's name, to the shell (never repeated: a
            // plugin's binding has no repeat).
            Bound::Plugin { plugin, action } => {
                // A layer of its remaps switched here, so it works while the
                // plugin's process does not (`crate::remaps`).
                if self.remaps.shortcut(&plugin, &action) {
                    self.manager.update_dirty();
                }
                self.tell_plugin_key(&plugin, &action);
                return;
            }
        };
        match crate::chrome::settings::ChromeAction::of(&action) {
            Some(chrome) => self.chrome_action(chrome, Some(modifiers)),
            None if repeat => self.pending.push(Pending::Repeat(Bound::Action(action))),
            None => self.pending.push(Pending::Key(action)),
        }
    }

    /// The main loop's timer: runs the held binding again when it is due,
    /// and asks for the update that applies it.
    pub(crate) fn repeat_binding(&mut self) {
        if let Some((action, modifiers)) = self.bindings.repeat_now(Instant::now()) {
            self.run_bound(action, modifiers, true);
            self.manager.update_dirty();
        }
    }
}

impl Dispatch<LimenPointerBindingV1, WheelData> for Wm {
    fn event(
        wm: &mut Self,
        proxy: &LimenPointerBindingV1,
        event: limen_pointer_binding_v1::Event,
        _: &WheelData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // One step: pressed, then released at once (nothing is held).
        if let limen_pointer_binding_v1::Event::Pressed { .. } = event
            && let Some((action, modifiers)) = wm.bindings.wheel_step(&proxy.id(), Instant::now())
        {
            wm.run_bound(action, modifiers, false);
        }
    }
}

impl Dispatch<LimenKeyBindingV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        proxy: &LimenKeyBindingV1,
        event: limen_key_binding_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            limen_key_binding_v1::Event::Pressed if wm.bindings.is_escape(&proxy.id()) => {
                wm.escape_pressed();
            }
            limen_key_binding_v1::Event::Pressed => {
                if let Some((action, modifiers)) = wm.bindings.pressed(&proxy.id(), Instant::now()) {
                    wm.run_bound(action, modifiers, false);
                }
            }
            limen_key_binding_v1::Event::Released => wm.bindings.released(&proxy.id()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod plugin_tests {
    use super::*;

    /// A plugin's shortcut never takes a chord the configuration or a
    /// script has: those win, and it is not registered.
    #[test]
    fn a_plugin_s_shortcut_comes_after_the_configuration_and_the_scripts() {
        let list = vec![Binding::new("Super+R".parse().unwrap(), Action::CloseWindow)];
        let mut b = KeyBindings::new(list);
        b.scripted = vec![(
            "Super+T".parse().unwrap(),
            Bound::Script(crate::script::Call::SetLayout { name: "tabs".into() }),
        )];
        let plugin = |c: &str, a: &str| {
            (
                c.parse::<Chord>().unwrap(),
                Bound::Plugin {
                    plugin: "org.x".into(),
                    action: a.into(),
                },
            )
        };
        b.plugins = vec![
            plugin("Super+R", "taken"),
            plugin("Super+T", "scripted"),
            plugin("Super+G", "free"),
        ];
        let e = b.effective();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].1, Bound::Action(Action::CloseWindow));
        assert!(matches!(&e[1].1, Bound::Script(_)));
        assert_eq!(e[2], plugin("Super+G", "free"));
        // No repeat, not at the lock, inhibitable.
        let entry = b
            .entries()
            .into_iter()
            .find(|x| matches!(x.action, Bound::Plugin { .. }))
            .unwrap();
        assert!(!entry.repeat && !entry.when_locked && !entry.not_inhibitable);
    }

    /// During a plugin's keyboard mode only the bindings that cannot be
    /// inhibited stay (`set_mode_layer` keeps those `not_inhibitable`): of
    /// the defaults, the lock, the session menu and the inhibitor's switch;
    /// never a plugin's or a script's.
    #[test]
    fn a_mode_keeps_only_the_keys_that_cannot_be_inhibited() {
        let mut b = KeyBindings::new(victi_config::MetatorConfig::default().bindings);
        b.plugins = vec![(
            "Super+Alt+G".parse().unwrap(),
            Bound::Plugin {
                plugin: "org.x".into(),
                action: "go".into(),
            },
        )];
        let kept: Vec<Entry> = b.entries().into_iter().filter(|e| e.not_inhibitable).collect();
        assert!(!kept.is_empty());
        for e in &kept {
            match &e.action {
                Bound::Action(Action::ToggleKeyboardShortcutsInhibit) => {}
                Bound::Action(Action::Spawn { command }) => {
                    let line = command.join(" ");
                    assert!(line.contains("victi-lock") || line.contains("session"), "{line}");
                }
                other => panic!("{other:?} stays during a mode"),
            }
        }
        assert!(
            kept.iter()
                .any(|e| matches!(e.action, Bound::Action(Action::ToggleKeyboardShortcutsInhibit)))
        );
        assert!(kept.iter().any(|e| matches!(&e.action, Bound::Action(Action::Spawn { command }) if command.join(" ").contains("victi-lock"))));
    }
}
