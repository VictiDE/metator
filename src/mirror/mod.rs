//! What the compositor reports, kept as it reports it.
//!
//! Each compositor object (window, output, seat, layer surface) gets an
//! entry here when it is announced, keyed by an id metator gives it in the
//! order of announcement. Event handlers update the entries and queue model
//! inputs; nothing here decides policy. The entries also remember what was
//! last sent for each object, so an update only sends what changed.
//!
//! On start (and after a restart of metator) the compositor announces every
//! existing object before the first `update_start`, so the mirror, and from
//! it the model, is rebuilt from what it says: windows in stacking order,
//! what a previous window manager left of each placed window's node, the
//! focused window, and each output's connector name and identity.

pub mod layer;
pub mod output;
pub mod seat;
pub mod window;

use std::collections::{BTreeMap, HashMap};

use wayland_client::backend::ObjectId;

use crate::model::{OutputId, WindowId};

pub use layer::MirrorLayer;
pub use output::MirrorOutput;
pub use seat::MirrorSeat;
pub use window::{CurrentNode, MirrorWindow, Sent};

/// A seat, named by metator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeatId(pub u64);

/// A layer surface, named by metator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId(pub u64);

/// Everything the compositor has announced and not yet removed.
#[derive(Default)]
pub struct Mirror {
    pub windows: BTreeMap<WindowId, MirrorWindow>,
    pub outputs: BTreeMap<OutputId, MirrorOutput>,
    pub seats: BTreeMap<SeatId, MirrorSeat>,
    pub layers: BTreeMap<LayerId, MirrorLayer>,
    /// Window nodes in the stacking order the compositor has, bottom to top.
    pub stack: Vec<WindowId>,
    /// The compositor's optional features
    /// (`limen_window_manager_v1.capabilities`, the first event after the
    /// bind; a bitfield of `limen_window_manager_v1::Capabilities`). Kept,
    /// not used: nothing metator makes nests popups (its scenes' popups go
    /// nowhere, its window menu is one popup of the frame).
    pub capabilities: u32,
    /// The live captures of outputs and of windows, as the compositor last
    /// said them (`screen_capture`, capability `capture_state`).
    pub capture: [u32; 2],
    window_ids: HashMap<ObjectId, WindowId>,
    output_ids: HashMap<ObjectId, OutputId>,
    seat_ids: HashMap<ObjectId, SeatId>,
    layer_ids: HashMap<ObjectId, LayerId>,
    next_id: u64,
}

impl Mirror {
    fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn window_id(&self, object: &ObjectId) -> Option<WindowId> {
        self.window_ids.get(object).copied()
    }

    pub fn output_id(&self, object: &ObjectId) -> Option<OutputId> {
        self.output_ids.get(object).copied()
    }

    pub fn seat_id(&self, object: &ObjectId) -> Option<SeatId> {
        self.seat_ids.get(object).copied()
    }

    pub fn layer_id(&self, object: &ObjectId) -> Option<LayerId> {
        self.layer_ids.get(object).copied()
    }
}
