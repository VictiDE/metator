//! Seats as the compositor reports them.

use limen_protocols::window_management::client::limen_seat_v1::{self, LimenSeatV1};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use crate::conn::{Pending, Wm};
use crate::model::{Input, SwitchKind, WindowId};

use super::{Mirror, SeatId};

/// One seat.
pub struct MirrorSeat {
    pub proxy: LimenSeatV1,
    /// The name of the matching wl_seat global.
    pub wl_seat: Option<u32>,
    /// Key bindings are registered on this seat.
    pub bindings_registered: bool,
    /// The focus last sent: `None` before anything was sent.
    pub sent_focus: Option<Option<WindowId>>,
    /// The window under the pointer, as `pointer_window` last said (only
    /// while pointer tracking is on: with `[focus] follows_mouse`).
    pub pointer_window: Option<WindowId>,
    /// Pointer tracking as last asked for (`set_pointer_tracking`): `None`
    /// before anything was asked, which is limen's default, none.
    pub tracking: Option<bool>,
    /// The keymap's layouts (`keyboard_layouts`, `keyboard_layout_name`)
    /// and the active one (`keyboard_layout`), for the shell.
    pub layouts: Vec<String>,
    pub layout: Option<u32>,
    /// The lock keys that are on (`keyboard_locks`: 1 Caps Lock, 2 Num
    /// Lock).
    pub locks: u32,
    /// The key remaps last given (`set_key_remaps`), as sent.
    pub sent_remaps: Option<Vec<u8>>,
}

impl Mirror {
    pub fn add_seat(&mut self, proxy: LimenSeatV1) -> SeatId {
        let id = SeatId(self.next());
        self.seat_ids.insert(proxy.id(), id);
        self.seats.insert(
            id,
            MirrorSeat {
                proxy,
                wl_seat: None,
                bindings_registered: false,
                sent_focus: None,
                pointer_window: None,
                tracking: None,
                layouts: Vec::new(),
                layout: None,
                locks: 0,
                sent_remaps: None,
            },
        );
        id
    }

    pub fn remove_seat(&mut self, id: SeatId) {
        if let Some(seat) = self.seats.remove(&id) {
            self.seat_ids.remove(&seat.proxy.id());
            seat.proxy.destroy();
        }
    }
}

impl Dispatch<LimenSeatV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        proxy: &LimenSeatV1,
        event: limen_seat_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use limen_seat_v1::Event;

        let Some(id) = wm.mirror.seat_id(&proxy.id()) else {
            return;
        };
        // Pointer position and pointer operations (`wire.rs`).
        if let Some(input) = crate::wire::seat_input(id, &event) {
            if let Event::PointerPosition { x, y } = event {
                wm.wire.corners.pointer_at(x, y);
            }
            wm.pending.push(Pending::Input(input));
            return;
        }
        match event {
            Event::Removed => {
                // A pointer operation on it ends where it is.
                wm.pending.push(Pending::Input(Input::PointerOpReleased {
                    seat: crate::model::SeatId(id.0),
                    velocity: crate::geom::PointF::default(),
                }));
                wm.bindings.remove_seat(id);
                wm.wire.pointer.remove_seat(id);
                wm.wire.gestures.remove_seat(id);
                wm.wire.corners.left();
                wm.mirror.remove_seat(id);
            }
            Event::WlSeat { name } => {
                if let Some(seat) = wm.mirror.seats.get_mut(&id) {
                    seat.wl_seat = Some(name);
                }
            }
            // Sent once, in the first update: the window that has focus.
            // The model takes it over as if the user had picked it, and
            // nothing needs sending while it agrees.
            Event::FocusedWindow { window } => {
                let focused = window.and_then(|w| wm.mirror.window_id(&w.id()));
                if let Some(id) = focused {
                    wm.pending.push(Pending::Input(Input::WindowClicked { id }));
                }
                if let Some(seat) = wm.mirror.seats.get_mut(&id) {
                    seat.sent_focus = Some(focused);
                }
            }
            // The hot corner the pointer is in (`crate::corners`): the
            // time it came in is now, as the event is read.
            Event::PointerRegion { region, block } => {
                let block = match block {
                    WEnum::Value(b) => b.bits(),
                    WEnum::Unknown(bits) => bits,
                };
                wm.wire.corners.report(region, block, std::time::Instant::now());
            }
            // The panic combination: plugins' remaps and keyboard mode
            // dropped until the shell sends them again (`crate::remaps`).
            Event::KeyPanic => wm.key_panic(),
            Event::PointerWindow { window } => {
                let under = window.and_then(|w| wm.mirror.window_id(&w.id()));
                if let Some(seat) = wm.mirror.seats.get_mut(&id) {
                    seat.pointer_window = under;
                }
            }
            Event::WindowInteraction { window } => {
                if let Some(window) = wm.mirror.window_id(&window.id()) {
                    wm.pending.push(Pending::Input(Input::WindowClicked { id: window }));
                }
            }
            Event::KeyboardLayouts { count } => {
                if let Some(seat) = wm.mirror.seats.get_mut(&id) {
                    seat.layouts = vec![String::new(); count.min(64) as usize];
                }
            }
            Event::KeyboardLayoutName { index, name } => {
                if let Some(slot) = wm
                    .mirror
                    .seats
                    .get_mut(&id)
                    .and_then(|s| s.layouts.get_mut(index as usize))
                {
                    *slot = name;
                }
            }
            // A change alone starts an update, after which the shell hears it.
            Event::KeyboardLayout { index } => {
                if let Some(seat) = wm.mirror.seats.get_mut(&id) {
                    seat.layout = Some(index);
                }
            }
            // Each starts an update of its own, after which the shell hears
            // it (the `keyboard` event, `switches`).
            Event::KeyboardLocks { locks } => {
                if let Some(seat) = wm.mirror.seats.get_mut(&id) {
                    seat.locks = match locks {
                        WEnum::Value(l) => l.bits(),
                        WEnum::Unknown(bits) => bits,
                    } & 3;
                }
            }
            Event::SwitchToggled { kind, state } => {
                let kind = match kind {
                    WEnum::Value(limen_seat_v1::SwitchKind::Lid) => Some(SwitchKind::Lid),
                    WEnum::Value(limen_seat_v1::SwitchKind::TabletMode) => Some(SwitchKind::TabletMode),
                    _ => None,
                };
                let on = matches!(state, WEnum::Value(limen_seat_v1::SwitchState::On));
                match kind {
                    Some(kind) => wm.pending.push(Pending::Input(Input::Switch { kind, on })),
                    None => tracing::debug!("seat {}: a switch of a kind not known: {kind:?}", id.0),
                }
            }
            other => tracing::trace!("seat {}: ignored {other:?}", id.0),
        }
    }
}
