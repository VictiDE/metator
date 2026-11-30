//! Targets for a switch between tiling and stacking.
//!
//! - **To stacking**: every window that has no free geometry yet gets one. A
//!   window whose slot is fully on screen keeps it: the size it had in its
//!   column and the place it was in. A window whose slot is off-screen (or
//!   only partly on screen) on the strip keeps its size and is gathered in a
//!   cascade. A window that already has free geometry goes back to it.
//! - **To tiling**: windows return to their slots, which the layout always
//!   keeps current; the free geometry is kept for the next switch.
//!
//! Both directions are one update with new targets for all windows, so the
//! switch is one animation. The same rule places a single window that is
//! raised out of the tiled layout as floating.
//!
//! The overview (smaller scale and a grid position for every window) will
//! compute its targets here too.

use std::collections::BTreeMap;

use crate::geom::{IRect, Point};
use crate::model::{Window, WindowId};
use crate::stack::place;

/// The free geometry for a window leaving its slot, or the cascade place
/// for one that has no slot.
pub fn free_from_slot(slot: Option<IRect>, area: IRect, occupied: &[Point]) -> IRect {
    match slot {
        Some(slot) if area.contains_rect(slot) => slot,
        Some(slot) => place::cascade(area, slot.size(), occupied),
        None => place::cascade(area, place::fallback_size(area), occupied),
    }
}

/// Free geometry made from a tile (which does not honour size hints) or
/// for a window of no size yet: its size within the window's hints as they
/// are on `area`, unless it is the size the window has (its own choice).
pub fn within_hints(window: &Window, rect: IRect, area: IRect) -> IRect {
    if window.size == Some(rect.size()) {
        return rect;
    }
    let size = window.info.clamp_within(rect.size(), Some(area));
    IRect::new(rect.x, rect.y, size.w, size.h)
}

/// Gives free geometry to the windows of one workspace that have none.
/// `order` is the workspace's windows in the order they are considered
/// (layout order first), `area` the usable area of its output.
pub fn to_stacking(windows: &mut BTreeMap<WindowId, Window>, order: &[WindowId], area: IRect) {
    // Windows that stay where they are go first, so the cascade avoids them.
    for id in order {
        if let Some(window) = windows.get_mut(id)
            && window.free.is_none()
            && let Some(slot) = window.slot.filter(|&slot| area.contains_rect(slot))
        {
            // Where it is shown: a window smaller than its slot stays
            // where it is, centred in it.
            let free = crate::model::shown_in_slot(slot, window.size);
            window.free = Some(within_hints(window, free, area));
        }
    }
    let mut occupied: Vec<Point> = order
        .iter()
        .filter_map(|id| windows.get(id)?.free.map(|r| r.origin()))
        .collect();
    for id in order {
        let Some(window) = windows.get_mut(id) else {
            continue;
        };
        if window.free.is_none() {
            let shown = window.slot.map(|slot| crate::model::shown_in_slot(slot, window.size));
            let free = within_hints(window, free_from_slot(shown, area, &occupied), area);
            occupied.push(free.origin());
            window.free = Some(free);
        }
    }
}

/// Going back to tiling needs no computation: slots are current and free
/// geometry stays where it is. This exists so both directions have a name.
pub fn to_tiling(_windows: &mut BTreeMap<WindowId, Window>, _order: &[WindowId]) {}
