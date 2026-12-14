//! Focus policy, and choosing a window to focus by geometry.
//!
//! Tiled windows move focus through the layout's neighbours; free windows
//! (stacking mode, floating) have no such order, so focus goes to the
//! nearest window whose centre lies in the asked direction.
//!
//! When the focused window closes, focus goes back to the window that had
//! it before on the same workspace (each workspace keeps its focus
//! history); if there is none, to the tiled neighbour or the top free
//! window.

use crate::geom::IRect;
use crate::layout::Direction;

use super::WindowId;

/// What a window asking for activation (xdg-activation) gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Activation {
    /// Always focused; its workspace is shown.
    Focus,
    /// Focused if it is on the shown workspace of the focused output;
    /// otherwise marked urgent.
    #[default]
    Smart,
    /// Never focused, only marked urgent.
    Urgent,
}

/// How focus moves by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FocusPolicy {
    /// Focus the window under the pointer when the pointer moves (without
    /// raising it; only windows wholly on their output, so the strip never
    /// scrolls under the pointer).
    pub follows_mouse: bool,
    pub on_activation: Activation,
    /// focus-workspace N on the shown workspace goes back to the one shown
    /// before (`[focus] workspace_back_and_forth`).
    pub back_and_forth: bool,
    /// A key binding that moves the focus to another window takes the
    /// pointer to its centre (`[focus] warp_pointer`).
    pub warp_pointer: bool,
}

/// The nearest candidate whose centre lies strictly in `direction` from the
/// centre of `from`. Distance is measured between centres, with the offset
/// across the direction counted twice, so a window straight ahead wins over
/// a closer one far to the side. Ties go to the lower window id.
pub fn nearest_in_direction(
    from: IRect,
    direction: Direction,
    candidates: impl IntoIterator<Item = (WindowId, IRect)>,
) -> Option<WindowId> {
    let (fx, fy) = from.centre2();
    candidates
        .into_iter()
        .filter_map(|(id, rect)| {
            let (cx, cy) = rect.centre2();
            let (dx, dy) = (cx - fx, cy - fy);
            let (along, across) = match direction {
                Direction::Left => (-dx, dy),
                Direction::Right => (dx, dy),
                Direction::Up => (-dy, dx),
                Direction::Down => (dy, dx),
            };
            (along > 0).then(|| (along + 2 * across.abs(), id))
        })
        .min()
        .map(|(_, id)| id)
}
