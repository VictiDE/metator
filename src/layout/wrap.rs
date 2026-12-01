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
//!
//! No tile is smaller than [`super::MIN_TILE`] each way where the area
//! holds that much: a tile whose cell leaves less once the gaps are taken
//! is held at that size ([`super::hold_minimum`]).

use crate::geom::{PointF, Rect};
use crate::model::WindowId;

use super::{Arrangement, Direction, Hint, Insertion, Layout, LayoutInfo, LayoutParams, Limits, Message, Tabs};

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
    fn name(&self) -> &'static str {
        self.inner.name()
    }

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

    /// The inner layout's cells less half a gap each side, but never below
    /// the minimum tile ([`super::hold_minimum`]).
    fn arrange(&self, area: Rect, scroll: f64) -> Arrangement {
        let half = self.gap / 2.0;
        let mut arrangement = self.inner.arrange(self.inner_area(area), scroll);
        for tile in &mut arrangement.tiles {
            tile.rect = super::hold_minimum(tile.rect.inset(half), area, self.gap, self.outer_gap);
        }
        arrangement
    }

    /// The inner layout's cells are a gap larger each way than the tiles.
    fn set_limits(&mut self, limits: &dyn Fn(WindowId) -> Limits) {
        let gap = self.gap;
        self.inner.set_limits(&|w| limits(w).grown(gap));
    }

    fn set_maximized(&mut self, windows: &[WindowId]) {
        self.inner.set_maximized(windows);
    }

    fn column_width(&self, window: WindowId) -> Option<f64> {
        self.inner.column_width(window)
    }

    fn window_height(&self, window: WindowId) -> Option<f64> {
        self.inner.window_height(window)
    }

    fn hint(&self, window: WindowId, area: Rect, scroll: f64, point: PointF) -> Option<Hint> {
        let mut hint = self.inner.hint(window, self.inner_area(area), scroll, point)?;
        // A place in a list is drawn as the tile it would be.
        if let Insertion::At(_) = hint.insertion {
            hint.rect = hint.rect.inset(self.gap / 2.0);
        }
        Some(hint)
    }

    fn insert_at(&mut self, window: WindowId, at: Insertion) {
        self.inner.insert_at(window, at);
    }

    fn group(&self, window: WindowId) -> Vec<WindowId> {
        self.inner.group(window)
    }

    fn tabs(&self, window: WindowId) -> Option<Tabs> {
        self.inner.tabs(window)
    }

    fn prepare(&mut self, env: &super::Env<'_>) {
        self.inner.prepare(env);
    }

    fn placed(&self, window: WindowId) -> Option<super::Placed> {
        self.inner.placed(window)
    }

    fn restore(&mut self, placed: &[(WindowId, super::Placed)]) {
        self.inner.restore(placed);
    }

    fn shape(&self) -> Option<String> {
        self.inner.shape()
    }

    fn set_shape(&mut self, saved: &str) {
        self.inner.set_shape(saved);
    }

    fn scrolled(&mut self, scroll: f64) {
        self.inner.scrolled(scroll);
    }

    fn scroll_range(&self, area: Rect) -> Option<(f64, f64)> {
        self.inner.scroll_range(self.inner_area(area))
    }

    fn flick(&self, area: Rect, from: f64, at: f64, to: f64) -> Option<(f64, WindowId)> {
        self.inner.flick(self.inner_area(area), from, at, to)
    }

    fn info(&self) -> LayoutInfo {
        self.inner.info()
    }
}

impl<L> Gaps<L> {
    /// The area the inner layout tiles edge to edge.
    fn inner_area(&self, area: Rect) -> Rect {
        area.inset(self.outer_gap - self.gap / 2.0)
    }
}
