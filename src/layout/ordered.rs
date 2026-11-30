//! Layouts that are a list of windows and a rectangle for each.
//!
//! Most tiling layouts (master and stack, monocle, a grid, a spiral) keep
//! no more than the order of their windows and a few numbers (a ratio, how
//! many masters): what they decide is where window `i` of `n` goes. Such a
//! layout implements [`Shape`], and [`Ordered`] does the rest of
//! [`Layout`](super::Layout) for it: the order, the active window, new
//! windows next to the active one, focus and swapping by direction (from
//! the rectangles), dragging a window to another place, maximized windows
//! over the whole area, the ratio as a share for pointer resizes.
//!
//! A `Shape` is the smallest thing a layout module is, which makes it the
//! shape a scripted layout (Luau, later) takes: `rects(n, active, area)`
//! plus optional messages.

use std::cell::Cell;
use std::fmt;

use crate::geom::{PointF, Rect};
use crate::model::WindowId;

use super::{
    Arrangement, Direction, Hint, Insertion, Layout, LayoutInfo, LayoutParams, Message, Tile, neighbour_by_tiles,
};

/// Where each of a list of windows goes.
pub trait Shape: fmt::Debug + Send {
    /// The layout's name, as `set-layout` takes it.
    fn name(&self) -> &'static str;

    /// One rectangle for each of `n` windows (n ≥ 1), in order, filling
    /// `area` edge to edge (gaps come from [`Gaps`](super::Gaps));
    /// `active` is the index of the active window.
    fn rects(&self, n: usize, active: usize, area: Rect) -> Vec<Rect>;

    /// Only the active window is shown; the others are behind it (hidden).
    fn only_active(&self) -> bool {
        false
    }

    /// Focus and swaps go to the previous (left, up) and next (right,
    /// down) window in the order instead of the one beside on screen.
    fn sequential(&self) -> bool {
        false
    }

    /// New parameters (`[layout]` settings).
    fn set_params(&mut self, _params: &LayoutParams) {}

    /// A message about the shape's own numbers ([`Message::ResizeColumn`]
    /// for a ratio, [`Message::MasterCount`], [`Message::Rotate`]). Returns
    /// whether anything changed.
    fn message(&mut self, _message: Message, _n: usize, _active: usize) -> bool {
        false
    }

    /// The share across (`across`) or down of the part window `index` of
    /// `n` takes, if a ratio decides it: what a pointer resize starts from.
    fn share(&self, _index: usize, _n: usize, _across: bool) -> Option<f64> {
        None
    }

    /// Sets that share (a pointer resize). Returns whether anything changed.
    fn set_share(&mut self, _index: usize, _n: usize, _across: bool, _value: f64) -> bool {
        false
    }

    /// Adds what the shape knows to what the shell is told.
    fn info(&self, _info: &mut LayoutInfo) {}

    /// Its own numbers as one word (a ratio changed by hand, how many
    /// masters, which way it is turned), for a restarted window manager;
    /// `None` for a shape without any.
    fn saved(&self) -> Option<String> {
        None
    }

    /// Takes back what [`Shape::saved`] wrote; anything else is ignored.
    fn restore(&mut self, _saved: &str) {}
}

/// A [`Layout`] made of a [`Shape`] and a list of windows.
#[derive(Debug)]
pub struct Ordered<S> {
    windows: Vec<WindowId>,
    /// Index of the active window; meaningless while there are none.
    active: usize,
    maximized: Vec<WindowId>,
    shape: S,
    /// The area of the last arrangement, for neighbours by direction.
    area: Cell<Rect>,
}

impl<S: Shape> Ordered<S> {
    pub fn new(shape: S) -> Ordered<S> {
        Ordered {
            windows: Vec::new(),
            active: 0,
            maximized: Vec::new(),
            shape,
            area: Cell::new(Rect::new(0.0, 0.0, 1920.0, 1080.0)),
        }
    }

    pub fn shape(&self) -> &S {
        &self.shape
    }

    fn index(&self, window: WindowId) -> Option<usize> {
        self.windows.iter().position(|&w| w == window)
    }

    fn tiles(&self, area: Rect) -> Vec<Tile> {
        if self.windows.is_empty() {
            return Vec::new();
        }
        let active = self.active.min(self.windows.len() - 1);
        self.windows
            .iter()
            .zip(self.shape.rects(self.windows.len(), active, area))
            .map(|(&window, rect)| Tile { window, rect })
            .collect()
    }

    fn neighbour_index(&self, index: usize, direction: Direction) -> Option<usize> {
        let n = self.windows.len();
        if self.shape.sequential() {
            return match direction {
                Direction::Left | Direction::Up => index.checked_sub(1),
                Direction::Right | Direction::Down => (index + 1 < n).then_some(index + 1),
            };
        }
        let tiles = self.tiles(self.area.get());
        let to = neighbour_by_tiles(&tiles, self.windows[index], direction)?;
        self.index(to)
    }

    fn swap(&mut self, direction: Direction) -> bool {
        if self.windows.is_empty() {
            return false;
        }
        let from = self.active.min(self.windows.len() - 1);
        let Some(to) = self.neighbour_index(from, direction) else {
            return false;
        };
        self.windows.swap(from, to);
        self.active = to;
        true
    }
}

impl<S: Shape> Layout for Ordered<S> {
    fn name(&self) -> &'static str {
        self.shape.name()
    }

    fn insert(&mut self, window: WindowId) {
        if self.contains(window) {
            return;
        }
        if self.windows.is_empty() {
            self.windows.push(window);
            self.active = 0;
        } else {
            self.active = self.active.min(self.windows.len() - 1) + 1;
            self.windows.insert(self.active, window);
        }
    }

    fn remove(&mut self, window: WindowId) -> bool {
        let Some(i) = self.index(window) else {
            return false;
        };
        self.windows.remove(i);
        self.maximized.retain(|&w| w != window);
        // As columns do: the one before takes over.
        if i < self.active || (i == self.active && self.active > 0) {
            self.active -= 1;
        }
        self.active = self.active.min(self.windows.len().saturating_sub(1));
        true
    }

    fn contains(&self, window: WindowId) -> bool {
        self.index(window).is_some()
    }

    fn windows(&self) -> Vec<WindowId> {
        self.windows.clone()
    }

    fn active(&self) -> Option<WindowId> {
        self.windows.get(self.active).copied()
    }

    fn set_active(&mut self, window: WindowId) {
        if let Some(i) = self.index(window) {
            self.active = i;
        }
    }

    fn neighbour(&self, window: WindowId, direction: Direction) -> Option<WindowId> {
        let i = self.index(window)?;
        self.neighbour_index(i, direction).map(|j| self.windows[j])
    }

    fn message(&mut self, message: Message) -> bool {
        let n = self.windows.len();
        if n == 0 {
            return false;
        }
        let active = self.active.min(n - 1);
        match message {
            Message::MoveColumn(side) => self.swap(side.direction()),
            Message::MoveColumnTo(index) => {
                let to = index.min(n - 1);
                if to == active {
                    return false;
                }
                let window = self.windows.remove(active);
                self.windows.insert(to, window);
                self.active = to;
                true
            }
            Message::Swap(direction) => self.swap(direction),
            Message::SetColumnWidth(v) => self.shape.set_share(active, n, true, v),
            Message::SetWindowHeight(v) => self.shape.set_share(active, n, false, v),
            other => self.shape.message(other, n, active),
        }
    }

    fn set_params(&mut self, params: &LayoutParams) {
        self.shape.set_params(params);
    }

    fn arrange(&self, area: Rect, _scroll: f64) -> Arrangement {
        self.area.set(area);
        let mut tiles = self.tiles(area);
        let mut arrangement = Arrangement::default();
        if tiles.is_empty() {
            return arrangement;
        }
        let active = self.windows[self.active.min(self.windows.len() - 1)];
        if self.shape.only_active() {
            arrangement.hidden = self.windows.iter().copied().filter(|&w| w != active).collect();
            arrangement.raised.push(active);
        }
        // A maximized window takes the whole area, above the others.
        for tile in &mut tiles {
            if self.maximized.contains(&tile.window) {
                tile.rect = area;
                if !arrangement.raised.contains(&tile.window) {
                    arrangement.raised.push(tile.window);
                }
            }
        }
        // The active one of several maximized windows on top.
        if let Some(i) = arrangement.raised.iter().position(|&w| w == active) {
            let w = arrangement.raised.remove(i);
            arrangement.raised.push(w);
        }
        arrangement.tiles = tiles;
        arrangement
    }

    fn set_maximized(&mut self, windows: &[WindowId]) {
        self.maximized = self.windows.iter().copied().filter(|w| windows.contains(w)).collect();
    }

    fn column_width(&self, window: WindowId) -> Option<f64> {
        let i = self.index(window)?;
        self.shape.share(i, self.windows.len(), true)
    }

    fn window_height(&self, window: WindowId) -> Option<f64> {
        let i = self.index(window)?;
        self.shape.share(i, self.windows.len(), false)
    }

    /// The window lands where the tile under the pointer is (the nearest
    /// one over a gap): it takes that place in the order, and the hint is
    /// the rectangle it would get there.
    fn hint(&self, window: WindowId, area: Rect, _scroll: f64, point: PointF) -> Option<Hint> {
        let rest = self.windows.iter().filter(|&&w| w != window).count();
        let tiles = self.tiles(area);
        let distance = |r: &Rect| {
            let dx = (r.x - point.x).max(point.x - (r.x + r.w)).max(0.0);
            let dy = (r.y - point.y).max(point.y - (r.y + r.h)).max(0.0);
            dx * dx + dy * dy
        };
        let at = tiles
            .iter()
            .enumerate()
            .min_by(|a, b| distance(&a.1.rect).total_cmp(&distance(&b.1.rect)))
            .map_or(0, |(i, _)| i)
            .min(rest);
        let rect = self.shape.rects(rest + 1, at, area)[at];
        Some(Hint {
            insertion: Insertion::At(at),
            rect,
        })
    }

    fn insert_at(&mut self, window: WindowId, at: Insertion) {
        if self.contains(window) {
            return;
        }
        let index = match at {
            Insertion::At(i) | Insertion::Column(i) => i,
            Insertion::InColumn { column, .. } => column,
        }
        .min(self.windows.len());
        self.windows.insert(index, window);
        self.active = index;
    }

    fn shape(&self) -> Option<String> {
        self.shape.saved()
    }

    fn set_shape(&mut self, saved: &str) {
        self.shape.restore(saved);
    }

    fn info(&self) -> LayoutInfo {
        let mut info = LayoutInfo {
            name: self.shape.name(),
            index: (!self.windows.is_empty()).then(|| self.active.min(self.windows.len() - 1)),
            count: self.windows.len(),
            ..LayoutInfo::default()
        };
        self.shape.info(&mut info);
        info
    }
}

/// `n` equal parts of `area`, side by side (`across`) or one below the
/// other.
pub fn split_even(area: Rect, n: usize, across: bool) -> Vec<Rect> {
    let n = n.max(1);
    (0..n)
        .map(|i| {
            if across {
                let w = area.w / n as f64;
                Rect::new(area.x + w * i as f64, area.y, w, area.h)
            } else {
                let h = area.h / n as f64;
                Rect::new(area.x, area.y + h * i as f64, area.w, h)
            }
        })
        .collect()
}

/// The smallest and largest a ratio may be.
pub const MIN_RATIO: f64 = 0.1;
pub const MAX_RATIO: f64 = 0.9;

/// A ratio kept in range.
pub fn ratio(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(MIN_RATIO, MAX_RATIO)
    } else {
        0.5
    }
}
