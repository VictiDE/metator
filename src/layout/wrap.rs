//! Wrappers that change what any layout returns.
//!
//! [`Gaps`] puts space between tiles and around the layout. It works for any
//! layout that tiles its area edge to edge: the area handed to the inner
//! layout is grown or shrunk by `outer_gap - gap / 2` on each side, and
//! every tile is shrunk by `gap / 2` on each side. Two neighbouring tiles
//! then lie `gap` apart, and a tile at the edge lies `outer_gap` from it.
//!
//! For scrolling columns this has a pleasant consequence: a column of width
//! 0.5 is half the area including its share of the gap, so two of them fill
//! the screen exactly with the gaps between and around them.

use crate::geom::Rect;
use crate::model::WindowId;

use super::{Arrangement, Direction, Layout, LayoutParams, Message};

/// Gaps between and around the tiles of the inner layout.
#[derive(Debug, Clone, PartialEq)]
pub struct Gaps<L> {
    inner: L,
    gap: f64,
    outer_gap: f64,
}

impl<L: Layout> Gaps<L> {
    pub fn new(inner: L) -> Gaps<L> {
        let params = LayoutParams::default();
        Gaps {
            inner,
            gap: params.gap,
            outer_gap: params.outer_gap,
        }
    }

    pub fn inner(&self) -> &L {
        &self.inner
    }
}

impl<L: Layout> Layout for Gaps<L> {
    fn insert(&mut self, window: WindowId) {
        self.inner.insert(window);
    }

    fn remove(&mut self, window: WindowId) -> bool {
        self.inner.remove(window)
    }

    fn contains(&self, window: WindowId) -> bool {
        self.inner.contains(window)
    }

    fn windows(&self) -> Vec<WindowId> {
        self.inner.windows()
    }

    fn active(&self) -> Option<WindowId> {
        self.inner.active()
    }

    fn set_active(&mut self, window: WindowId) {
        self.inner.set_active(window);
    }

    fn neighbour(&self, window: WindowId, direction: Direction) -> Option<WindowId> {
        self.inner.neighbour(window, direction)
    }

    fn message(&mut self, message: Message) -> bool {
        self.inner.message(message)
    }

    fn set_params(&mut self, params: &LayoutParams) {
        self.gap = params.gap.max(0.0);
        self.outer_gap = params.outer_gap.max(0.0);
        self.inner.set_params(params);
    }

    fn arrange(&self, area: Rect, scroll: f64) -> Arrangement {
        let half = self.gap / 2.0;
        let mut arrangement = self.inner.arrange(area.inset(self.outer_gap - half), scroll);
        for tile in &mut arrangement.tiles {
            tile.rect = tile.rect.inset(half);
        }
        arrangement
    }
}
