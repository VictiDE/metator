//! Choosing a window to focus by geometry, for free windows.
//!
//! Tiled windows move focus through the layout's neighbours; free windows
//! (stacking mode, floating) have no such order, so focus goes to the
//! nearest window whose centre lies in the asked direction.

use crate::geom::IRect;
use crate::layout::Direction;

use super::WindowId;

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
