//! Pure tests of the layouts: no compositor needed.

mod columns;
mod drag;
mod layouts;
mod limits;
mod wrap;

use metator::geom::{IRect, Rect};
use metator::layout::{Arrangement, Layout};
use metator::model::WindowId;

pub fn w(n: u64) -> WindowId {
    WindowId(n)
}

/// The rounded rectangle of each window, in layout order.
pub fn rects(arrangement: &Arrangement) -> Vec<(WindowId, IRect)> {
    arrangement.tiles.iter().map(|t| (t.window, t.rect.round())).collect()
}

/// Arranges and keeps the scroll offset, as the model does.
pub fn arrange(layout: &dyn Layout, area: Rect, scroll: &mut f64) -> Vec<(WindowId, IRect)> {
    let arrangement = layout.arrange(area, *scroll);
    *scroll = arrangement.scroll;
    rects(&arrangement)
}

pub const SCREEN: Rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);
