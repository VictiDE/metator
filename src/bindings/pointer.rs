//! Pointer bindings: registered on every seat, mapped back to a move or a
//! resize when pressed.
//!
//! Like key bindings, every binding is created on every seat and enabled in
//! an update; a new list replaces all of them. A press becomes
//! [`Input::PointerBinding`]: the model takes the window under the pointer
//! (limen reports the pointer's position before the update that reports the
//! press) and starts a pointer operation.

use std::collections::{HashMap, HashSet};

use limen_protocols::window_management::client::limen_pointer_binding_v1::{self, LimenPointerBindingV1};
use limen_protocols::window_management::client::limen_seat_v1::{LimenSeatV1, Modifiers};
use wayland_client::backend::ObjectId;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

use crate::conn::{Pending, Wm};
use crate::mirror::SeatId;
use crate::model::{self, Input, PointerAction};
use crate::policy::PointerBinding;

use super::keys;

struct Registered {
    proxy: LimenPointerBindingV1,
    action: PointerAction,
    seat: SeatId,
}

/// The pointer bindings registered with the compositor.
pub struct PointerBindings {
    list: Vec<PointerBinding>,
    registered: HashMap<ObjectId, Registered>,
    seats: HashSet<SeatId>,
}

impl PointerBindings {
    pub fn new(list: Vec<PointerBinding>) -> PointerBindings {
        PointerBindings {
            list,
            registered: HashMap::new(),
            seats: HashSet::new(),
        }
    }

    pub fn list(&self) -> &[PointerBinding] {
        &self.list
    }

    /// Whether the bindings are on this seat.
    pub fn has_seat(&self, seat: SeatId) -> bool {
        self.seats.contains(&seat)
    }

    /// Creates and enables every binding on a seat (update state).
    pub fn register_seat(&mut self, seat_id: SeatId, seat: &LimenSeatV1, qh: &QueueHandle<Wm>) {
        self.seats.insert(seat_id);
        for binding in &self.list {
            let modifiers = Modifiers::from_bits_truncate(keys::modifiers(binding.modifiers));
            let proxy = seat.get_pointer_binding(binding.button, modifiers, qh, ());
            proxy.enable();
            self.registered.insert(
                proxy.id(),
                Registered {
                    proxy,
                    action: binding.action,
                    seat: seat_id,
                },
            );
        }
    }

    pub fn remove_seat(&mut self, seat: SeatId) {
        self.seats.remove(&seat);
        self.registered.retain(|_, r| {
            if r.seat == seat {
                r.proxy.destroy();
            }
            r.seat != seat
        });
    }

    /// Replaces the list; the new bindings are created on every seat the
    /// next time [`PointerBindings::register_seat`] runs for it.
    pub fn replace(&mut self, list: Vec<PointerBinding>) {
        self.destroy_all();
        self.list = list;
    }

    pub fn destroy_all(&mut self) {
        for (_, r) in self.registered.drain() {
            r.proxy.destroy();
        }
        self.seats.clear();
    }

    fn get(&self, id: &ObjectId) -> Option<&Registered> {
        self.registered.get(id)
    }
}

impl Dispatch<LimenPointerBindingV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        proxy: &LimenPointerBindingV1,
        event: limen_pointer_binding_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(registered) = wm.wire.pointer.get(&proxy.id()) else {
            return;
        };
        let seat = model::SeatId(registered.seat.0);
        let input = match event {
            // The window under the pointer that limen reports with the press
            // is not used yet: the model hit-tests its own targets.
            limen_pointer_binding_v1::Event::Pressed { .. } => Input::PointerBinding {
                seat,
                action: registered.action,
            },
            limen_pointer_binding_v1::Event::Released => Input::PointerBindingReleased { seat },
            _ => return,
        };
        wm.pending.push(Pending::Input(input));
    }
}
