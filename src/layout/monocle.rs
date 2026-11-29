//! Monocle: one window at a time, as large as the area; the others are
//! behind it, hidden. Focus left or up goes to the previous window, right
//! or down to the next; swapping moves the shown window in the order. The
//! shell sees which window of how many is shown (`layout_state` in the
//! socket's state: `index`, `count`).

use crate::geom::Rect;

use super::ordered::Shape;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Monocle;

impl Shape for Monocle {
    fn name(&self) -> &'static str {
        "monocle"
    }

    fn rects(&self, n: usize, _active: usize, area: Rect) -> Vec<Rect> {
        vec![area; n]
    }

    fn only_active(&self) -> bool {
        true
    }

    fn sequential(&self) -> bool {
        true
    }
}
