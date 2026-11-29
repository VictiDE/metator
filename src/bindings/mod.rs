//! Key bindings: registered with the compositor from `metator.toml`, mapped
//! back to actions when they are pressed.
//!
//! Every binding is created on every seat. When the configuration changes,
//! all bindings are destroyed and created again from the new list.
//!
//! The list is `[[bindings]]` of `metator.toml`, whose defaults include the
//! chords of metator's own actions. Pointer bindings are in `pointer.rs`; gestures are not built yet.

pub mod actions;
pub mod keys;
pub mod pointer;

use std::collections::HashMap;

use limen_protocols::window_management::client::limen_key_binding_v1::{self, LimenKeyBindingV1};
use limen_protocols::window_management::client::limen_seat_v1::{LimenSeatV1, Modifiers};
use victi_config::{Action, Binding, Chord};
use wayland_client::backend::ObjectId;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

use crate::conn::{Pending, Wm};
use crate::mirror::SeatId;

struct Registered {
    proxy: LimenKeyBindingV1,
    action: Action,
    seat: SeatId,
    /// The chord's modifiers, as the protocol's mask.
    modifiers: u32,
}

/// The bindings registered with the compositor.
pub struct KeyBindings {
    list: Vec<Binding>,
    registered: HashMap<ObjectId, Registered>,
}

impl KeyBindings {
    pub fn new(list: Vec<Binding>) -> KeyBindings {
        KeyBindings {
            list,
            registered: HashMap::new(),
        }
    }

    /// Every binding that is registered: the configured list.
    pub fn effective(&self) -> Vec<(Chord, Action)> {
        self.list.iter().map(|b| (b.chord.clone(), b.action.clone())).collect()
    }

    /// The configured list.
    pub fn list(&self) -> &[Binding] {
        &self.list
    }

    /// Creates and enables every binding on a seat. Enabling is update
    /// state, so this runs inside an update.
    pub fn register_seat(&mut self, seat_id: SeatId, seat: &LimenSeatV1, qh: &QueueHandle<Wm>) {
        for (chord, action) in self.effective() {
            let Some((keysym, modifiers)) = keys::chord(&chord) else {
                tracing::warn!("no keysym known for the key of \"{}\"; binding skipped", chord);
                continue;
            };
            let proxy = seat.get_key_binding(keysym, Modifiers::from_bits_truncate(modifiers), qh, ());
            proxy.enable();
            self.registered.insert(
                proxy.id(),
                Registered {
                    proxy,
                    action,
                    seat: seat_id,
                    modifiers,
                },
            );
        }
    }

    /// Destroys every binding of a seat that went away.
    pub fn remove_seat(&mut self, seat: SeatId) {
        self.registered.retain(|_, r| {
            if r.seat == seat {
                r.proxy.destroy();
            }
            r.seat != seat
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
        for (_, r) in self.registered.drain() {
            r.proxy.destroy();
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
        if let limen_key_binding_v1::Event::Pressed = event
            && let Some(r) = wm.bindings.registered.get(&proxy.id())
        {
            tracing::debug!("binding pressed: {:?}", r.action);
            match crate::chrome::settings::ChromeAction::of(&r.action) {
                // The switcher stays open while the chord's modifiers are held.
                Some(action) => {
                    let mask = r.modifiers;
                    wm.chrome_action(action, Some(mask));
                }
                None => wm.pending.push(Pending::Action(r.action.clone())),
            }
        }
    }
}
