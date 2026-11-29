//! The key bindings of the settings seam (`[[key-bindings]]` in
//! `metator-extra.toml`): the switcher and the overview. Registered on every
//! seat like the bindings of `metator.toml`, with their own user data so
//! their presses come here.

use std::collections::{HashMap, HashSet};

use limen_protocols::window_management::client::limen_key_binding_v1::{self, LimenKeyBindingV1};
use limen_protocols::window_management::client::limen_seat_v1::{LimenSeatV1, Modifiers};
use wayland_client::backend::ObjectId;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

use super::settings::{ChromeAction, ChromeBinding};
use crate::bindings::keys;
use crate::conn::Wm;
use crate::mirror::SeatId;

/// Which binding a key binding object is (user data).
pub struct ChromeKey(usize);

struct Registered {
    proxy: LimenKeyBindingV1,
}

pub struct ChromeBindings {
    list: Vec<ChromeBinding>,
    registered: HashMap<ObjectId, Registered>,
    seats: HashSet<SeatId>,
    /// The modifier mask of the binding that fired last, per action.
    last_mask: HashMap<ChromeAction, u32>,
}

impl ChromeBindings {
    pub fn new(list: Vec<ChromeBinding>) -> ChromeBindings {
        ChromeBindings {
            list,
            registered: HashMap::new(),
            seats: HashSet::new(),
            last_mask: HashMap::new(),
        }
    }

    pub fn has_seat(&self, seat: SeatId) -> bool {
        self.seats.contains(&seat)
    }

    /// Creates and enables every binding on a seat (update state).
    pub fn register_seat(&mut self, id: SeatId, seat: &LimenSeatV1, qh: &QueueHandle<Wm>) {
        self.seats.insert(id);
        for (i, b) in self.list.iter().enumerate() {
            let Some((keysym, mods)) = keys::chord(&b.chord) else {
                tracing::warn!("no keysym for \"{}\"; binding skipped", b.chord);
                continue;
            };
            let proxy = seat.get_key_binding(keysym, Modifiers::from_bits_truncate(mods), qh, ChromeKey(i));
            proxy.enable();
            self.registered.insert(proxy.id(), Registered { proxy });
        }
    }

    /// A new list; the bindings are made again on every seat at the next
    /// update.
    pub fn replace(&mut self, list: Vec<ChromeBinding>) {
        self.destroy_all();
        self.list = list;
    }

    pub fn destroy_all(&mut self) {
        for (_, r) in self.registered.drain() {
            r.proxy.destroy();
        }
        self.seats.clear();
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

impl Dispatch<LimenKeyBindingV1, ChromeKey> for Wm {
    fn event(
        wm: &mut Self,
        _: &LimenKeyBindingV1,
        event: limen_key_binding_v1::Event,
        data: &ChromeKey,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let limen_key_binding_v1::Event::Pressed = event
            && let Some(b) = wm.chrome.bindings.list.get(data.0)
        {
            let action = b.action;
            let mask = keys::modifiers(b.chord.modifiers);
            tracing::debug!("binding pressed: {action:?}");
            wm.chrome.bindings.last_mask.insert(action, mask);
            wm.chrome.actions.push(action);
            wm.manager.update_dirty();
        }
    }
}
