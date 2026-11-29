//! Tiled layouts.
//!
//! A layout holds the arrangement of the tiled windows of one workspace (for
//! scrolling columns: which window is in which column, and how wide each
//! column is) and turns it, together with the usable area, into rectangles.
//! It also understands a set of messages that change the arrangement.
//!
//! Layouts know nothing about animation, focus history, floating windows or
//! the compositor: they return where things should be. The compositor gets
//! them there.

pub mod columns;
pub mod wrap;

use std::fmt;

use crate::geom::{PointF, Rect};
use crate::model::WindowId;

pub use columns::Columns;
pub use wrap::Gaps;

/// A direction on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Left or right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Horizontal {
    Left,
    Right,
}

impl Horizontal {
    pub fn direction(self) -> Direction {
        match self {
            Horizontal::Left => Direction::Left,
            Horizontal::Right => Direction::Right,
        }
    }
}

/// Messages a layout may understand. A layout that does not understand a
/// message ignores it and reports no change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Message {
    /// Move the active column one place along the strip.
    MoveColumn(Horizontal),
    /// Move the active window into the neighbouring column, below its
    /// windows.
    ConsumeIntoColumn(Horizontal),
    /// Take the active window out of its column into a new column to the
    /// right of it.
    ExpelFromColumn,
    /// Change the width of the active column by this fraction of the usable
    /// width (negative to shrink). The result is kept between 0.1 and 1.
    ResizeColumn(f64),
    /// Set the width of the active column to this fraction of the usable
    /// width, kept between 0.1 and 1 (a drag on its edge, a window rule).
    SetColumnWidth(f64),
    /// Set the active window's share of its column's height (0 to 1); the
    /// other windows of the column share the rest in their proportions.
    SetWindowHeight(f64),
}

/// Where a dragged window would go if it were dropped now. Indices are
/// those of the layout without the dragged window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Insertion {
    /// A new column of its own at this index.
    Column(usize),
    /// Into an existing column, at this position from the top.
    InColumn { column: usize, row: usize },
}

/// A drop position and where to draw it: a thin bar between columns or
/// between the windows of a column, in the area's coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hint {
    pub insertion: Insertion,
    pub rect: Rect,
}

/// The parameters a layout is configured with (`[columns]` in
/// `metator.toml`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutParams {
    /// Width of a column, as a fraction of the usable width, for columns
    /// that have not been resized.
    pub default_width: f64,
    /// Space between columns and between windows in a column.
    pub gap: f64,
    /// Space between the layout and the edge of the usable area.
    pub outer_gap: f64,
}

impl Default for LayoutParams {
    fn default() -> Self {
        LayoutParams {
            default_width: 0.5,
            gap: 8.0,
            outer_gap: 8.0,
        }
    }
}

/// One window's place in an arrangement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    pub window: WindowId,
    pub rect: Rect,
}

/// What [`Layout::arrange`] returns.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Arrangement {
    /// The rectangle of every tiled window, in layout order. Rectangles may
    /// lie partly or entirely outside the area (columns off-screen on the
    /// strip).
    pub tiles: Vec<Tile>,
    /// The scroll offset of the strip: how far its start lies left of the
    /// area's left edge. Feed it back into the next `arrange` call, so the
    /// view only moves when it has to.
    pub scroll: f64,
}

/// A tiled layout for one workspace.
pub trait Layout: fmt::Debug + Send {
    /// Adds a window next to the active one (for columns: in a new column to
    /// the right of the active column). The new window becomes active.
    fn insert(&mut self, window: WindowId);

    /// Removes a window. If it was active, a neighbour becomes active.
    /// Returns whether the window was in the layout.
    fn remove(&mut self, window: WindowId) -> bool;

    /// Whether the window is in this layout.
    fn contains(&self, window: WindowId) -> bool;

    /// The windows in layout order.
    fn windows(&self) -> Vec<WindowId>;

    /// The active window: the one the view follows and next to which new
    /// windows open.
    fn active(&self) -> Option<WindowId>;

    /// Makes a window active, if it is in the layout.
    fn set_active(&mut self, window: WindowId);

    /// The window next to `window` in the given direction, if any.
    fn neighbour(&self, window: WindowId, direction: Direction) -> Option<WindowId>;

    /// Applies a message to the active window or column. Returns whether
    /// anything changed.
    fn message(&mut self, message: Message) -> bool;

    /// Applies new parameters.
    fn set_params(&mut self, params: &LayoutParams);

    /// The rectangles for the usable `area`, given the previous scroll
    /// offset.
    fn arrange(&self, area: Rect, scroll: f64) -> Arrangement;

    /// The maximized windows: for columns, a column with one of them takes
    /// the full width while its own width is kept for later. Layouts
    /// without such a notion ignore this.
    fn set_maximized(&mut self, _windows: &[WindowId]) {}

    /// The width of the window's column as a fraction of the usable width.
    fn column_width(&self, _window: WindowId) -> Option<f64> {
        None
    }

    /// The window's share of its column's height.
    fn window_height(&self, _window: WindowId) -> Option<f64> {
        None
    }

    /// Where `window` would go if dropped at `point`, with the layout shown
    /// as `arrange(area, scroll)` shows it. `window` may or may not be in
    /// this layout (a drag from another workspace).
    fn hint(&self, _window: WindowId, _area: Rect, _scroll: f64, _point: PointF) -> Option<Hint> {
        None
    }

    /// Adds a window that is not in the layout at a drop position; it
    /// becomes active. Layouts without positions insert it as usual.
    fn insert_at(&mut self, window: WindowId, _at: Insertion) {
        self.insert(window);
    }
}

/// The layout every new workspace gets: scrolling columns with gaps.
pub fn default_layout(params: &LayoutParams) -> Box<dyn Layout> {
    let mut layout = Gaps::new(Columns::new());
    layout.set_params(params);
    Box::new(layout)
}
