//! Scrolling columns on an endless strip, as in niri.
//!
//! Windows sit in columns, side by side on a strip that may be wider than
//! the screen. A column has a width (a fraction of the usable width) and one
//! or more windows stacked vertically. They share its height equally until
//! one is resized; then each keeps its share. A new window opens in a new
//! column to the right of the active one. The strip scrolls only as far as
//! needed to show the active column whole.
//!
//! A column holding a maximized window takes the full width; its own width
//! is kept and comes back when the window is no longer maximized.
//!
//! This layout has no gaps of its own: it fills the area edge to edge. Gaps
//! come from the [`Gaps`](super::Gaps) wrapper around it.

use crate::geom::{PointF, Rect};
use crate::model::WindowId;

use super::{Arrangement, Direction, Hint, Horizontal, Insertion, Layout, LayoutParams, Message, Tile};

/// The narrowest and widest a column may be, as fractions of the usable
/// width.
pub const MIN_WIDTH: f64 = 0.1;
pub const MAX_WIDTH: f64 = 1.0;

/// The smallest share of a column's height a window may have.
pub const MIN_HEIGHT: f64 = 0.05;

/// The part of a column's width, at each side, where a dragged window
/// would open a new column instead of joining this one.
pub const NEW_COLUMN_ZONE: f64 = 0.25;

/// How thick a drop hint is, in logical pixels.
pub const HINT_THICKNESS: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Width {
    /// Follows `default_width` from the parameters, also when it changes.
    Default,
    /// Set for this column by a resize.
    Fraction(f64),
}

#[derive(Debug, Clone, PartialEq)]
struct Column {
    windows: Vec<WindowId>,
    /// The height of each window relative to the others; all 1 until a
    /// window of the column is resized.
    weights: Vec<f64>,
    /// Index of the active window within the column.
    active: usize,
    width: Width,
    /// Holds a maximized window: shown at the full width.
    full: bool,
}

impl Column {
    fn new(window: WindowId) -> Column {
        Column {
            windows: vec![window],
            weights: vec![1.0],
            active: 0,
            width: Width::Default,
            full: false,
        }
    }

    fn remove(&mut self, row: usize) -> WindowId {
        self.weights.remove(row);
        self.windows.remove(row)
    }

    /// Adds a window at `row` with the average share of the others.
    fn insert(&mut self, row: usize, window: WindowId) {
        let row = row.min(self.windows.len());
        let weight = if self.weights.is_empty() {
            1.0
        } else {
            self.weights.iter().sum::<f64>() / self.weights.len() as f64
        };
        self.windows.insert(row, window);
        self.weights.insert(row, weight);
        self.active = row;
    }

    /// Top edge and height of each window for a column of height `h`.
    fn rows(&self, y: f64, h: f64) -> Vec<(f64, f64)> {
        let n = self.windows.len();
        if self.weights.iter().all(|&w| w == self.weights[0]) {
            let each = h / n as f64;
            return (0..n).map(|row| (y + each * row as f64, each)).collect();
        }
        let total: f64 = self.weights.iter().sum();
        let mut top = y;
        self.weights
            .iter()
            .map(|w| {
                let height = h * w / total;
                let row = (top, height);
                top += height;
                row
            })
            .collect()
    }
}

/// The scrolling-columns layout.
#[derive(Debug, Clone, PartialEq)]
pub struct Columns {
    columns: Vec<Column>,
    /// Index of the active column; meaningless while there are no columns.
    active: usize,
    default_width: f64,
}

impl Default for Columns {
    fn default() -> Self {
        Columns::new()
    }
}

impl Columns {
    pub fn new() -> Columns {
        Columns {
            columns: Vec::new(),
            active: 0,
            default_width: LayoutParams::default().default_width,
        }
    }

    /// The windows column by column, top to bottom within a column.
    pub fn column_windows(&self) -> Vec<Vec<WindowId>> {
        self.columns.iter().map(|c| c.windows.clone()).collect()
    }

    /// Index of the active column, if there is one.
    pub fn active_column(&self) -> Option<usize> {
        (!self.columns.is_empty()).then_some(self.active)
    }

    fn find(&self, window: WindowId) -> Option<(usize, usize)> {
        self.columns
            .iter()
            .enumerate()
            .find_map(|(c, col)| col.windows.iter().position(|&w| w == window).map(|r| (c, r)))
    }

    /// The width a column has on screen, as a fraction.
    fn fraction(&self, column: &Column) -> f64 {
        if column.full {
            return MAX_WIDTH;
        }
        self.own_fraction(column)
    }

    /// The width a column has when it is not maximized.
    fn own_fraction(&self, column: &Column) -> f64 {
        match column.width {
            Width::Default => self.default_width,
            Width::Fraction(f) => f,
        }
    }

    fn move_column(&mut self, side: Horizontal) -> bool {
        let to = match side {
            Horizontal::Left if self.active > 0 => self.active - 1,
            Horizontal::Right if self.active + 1 < self.columns.len() => self.active + 1,
            _ => return false,
        };
        self.columns.swap(self.active, to);
        self.active = to;
        true
    }

    fn consume_into(&mut self, side: Horizontal) -> bool {
        let from = self.active;
        let to = match side {
            Horizontal::Left if from > 0 => from - 1,
            Horizontal::Right if from + 1 < self.columns.len() => from + 1,
            _ => return false,
        };
        let column = &mut self.columns[from];
        let window = column.remove(column.active);
        let mut to = to;
        if column.windows.is_empty() {
            self.columns.remove(from);
            if to > from {
                to -= 1;
            }
        } else if column.active >= column.windows.len() {
            column.active = column.windows.len() - 1;
        }
        let target = &mut self.columns[to];
        let end = target.windows.len();
        target.insert(end, window);
        self.active = to;
        true
    }

    fn expel(&mut self) -> bool {
        let Some(column) = self.columns.get_mut(self.active) else {
            return false;
        };
        if column.windows.len() < 2 {
            return false;
        }
        let window = column.remove(column.active);
        if column.active >= column.windows.len() {
            column.active = column.windows.len() - 1;
        }
        self.columns.insert(self.active + 1, Column::new(window));
        self.active += 1;
        true
    }

    fn set_width(&mut self, fraction: f64) -> bool {
        let Some(column) = self.columns.get(self.active) else {
            return false;
        };
        let old = self.own_fraction(column);
        let new = fraction.clamp(MIN_WIDTH, MAX_WIDTH);
        self.columns[self.active].width = Width::Fraction(new);
        new != old
    }

    fn set_height(&mut self, share: f64) -> bool {
        let Some(column) = self.columns.get_mut(self.active) else {
            return false;
        };
        let n = column.windows.len();
        if n < 2 {
            return false;
        }
        let share = share.clamp(MIN_HEIGHT, 1.0 - MIN_HEIGHT * (n - 1) as f64);
        let total: f64 = column.weights.iter().sum();
        let others = total - column.weights[column.active];
        let before = column.weights.clone();
        for (row, weight) in column.weights.iter_mut().enumerate() {
            *weight = if row == column.active {
                share
            } else {
                (1.0 - share) * *weight / others
            };
        }
        column.weights != before
    }

    /// Where each column starts on screen and how wide it is, for a given
    /// scroll offset (used as it is).
    fn spans(&self, area: Rect, scroll: f64) -> Vec<(f64, f64)> {
        let mut x = area.x - scroll;
        self.columns
            .iter()
            .map(|column| {
                let w = self.fraction(column) * area.w;
                let span = (x, w);
                x += w;
                span
            })
            .collect()
    }
}

impl Layout for Columns {
    fn insert(&mut self, window: WindowId) {
        if self.contains(window) {
            return;
        }
        if self.columns.is_empty() {
            self.columns.push(Column::new(window));
            self.active = 0;
        } else {
            self.active += 1;
            self.columns.insert(self.active, Column::new(window));
        }
    }

    fn remove(&mut self, window: WindowId) -> bool {
        let Some((c, r)) = self.find(window) else {
            return false;
        };
        let column = &mut self.columns[c];
        column.remove(r);
        if column.windows.is_empty() {
            self.columns.remove(c);
            // Focus falls back to the left: new windows open to the right,
            // so closing one goes back to where it was opened from.
            if c < self.active || (c == self.active && self.active > 0) {
                self.active -= 1;
            }
        } else if r < column.active || column.active >= column.windows.len() {
            column.active -= 1;
        }
        true
    }

    fn contains(&self, window: WindowId) -> bool {
        self.find(window).is_some()
    }

    fn windows(&self) -> Vec<WindowId> {
        self.columns.iter().flat_map(|c| c.windows.iter().copied()).collect()
    }

    fn active(&self) -> Option<WindowId> {
        let column = self.columns.get(self.active)?;
        column.windows.get(column.active).copied()
    }

    fn set_active(&mut self, window: WindowId) {
        if let Some((c, r)) = self.find(window) {
            self.active = c;
            self.columns[c].active = r;
        }
    }

    fn neighbour(&self, window: WindowId, direction: Direction) -> Option<WindowId> {
        let (c, r) = self.find(window)?;
        match direction {
            Direction::Left | Direction::Right => {
                let to = if direction == Direction::Left {
                    c.checked_sub(1)?
                } else {
                    c + 1
                };
                let column = self.columns.get(to)?;
                column.windows.get(column.active).copied()
            }
            Direction::Up => self.columns[c].windows.get(r.checked_sub(1)?).copied(),
            Direction::Down => self.columns[c].windows.get(r + 1).copied(),
        }
    }

    fn message(&mut self, message: Message) -> bool {
        if self.columns.is_empty() {
            return false;
        }
        match message {
            Message::MoveColumn(side) => self.move_column(side),
            Message::ConsumeIntoColumn(side) => self.consume_into(side),
            Message::ExpelFromColumn => self.expel(),
            Message::ResizeColumn(delta) => {
                let current = self.own_fraction(&self.columns[self.active]);
                self.set_width(current + delta)
            }
            Message::SetColumnWidth(fraction) => self.set_width(fraction),
            Message::SetWindowHeight(share) => self.set_height(share),
        }
    }

    fn set_params(&mut self, params: &LayoutParams) {
        self.default_width = params.default_width.clamp(MIN_WIDTH, MAX_WIDTH);
    }

    fn arrange(&self, area: Rect, scroll: f64) -> Arrangement {
        if self.columns.is_empty() {
            return Arrangement {
                tiles: Vec::new(),
                scroll: 0.0,
            };
        }

        // Where each column starts on the strip, and how wide it is.
        let mut starts = Vec::with_capacity(self.columns.len());
        let mut widths = Vec::with_capacity(self.columns.len());
        let mut total = 0.0;
        for column in &self.columns {
            let width = self.fraction(column) * area.w;
            starts.push(total);
            widths.push(width);
            total += width;
        }

        // Scroll as little as possible to show the active column whole; a
        // column wider than the area is shown from its left edge. Never show
        // empty strip beside the columns when they could fill the area.
        let active = self.active.min(self.columns.len() - 1);
        let (start, width) = (starts[active], widths[active]);
        let mut scroll = scroll;
        if start + width > scroll + area.w {
            scroll = start + width - area.w;
        }
        if start < scroll || width > area.w {
            scroll = start;
        }
        scroll = scroll.clamp(0.0, (total - area.w).max(0.0));

        let mut tiles = Vec::new();
        for (i, column) in self.columns.iter().enumerate() {
            let x = area.x + starts[i] - scroll;
            for (&window, (y, h)) in column.windows.iter().zip(column.rows(area.y, area.h)) {
                tiles.push(Tile {
                    window,
                    rect: Rect::new(x, y, widths[i], h),
                });
            }
        }
        Arrangement { tiles, scroll }
    }

    fn set_maximized(&mut self, windows: &[WindowId]) {
        for column in &mut self.columns {
            column.full = column.windows.iter().any(|w| windows.contains(w));
        }
    }

    fn column_width(&self, window: WindowId) -> Option<f64> {
        let (c, _) = self.find(window)?;
        Some(self.own_fraction(&self.columns[c]))
    }

    fn window_height(&self, window: WindowId) -> Option<f64> {
        let (c, r) = self.find(window)?;
        let column = &self.columns[c];
        Some(column.weights[r] / column.weights.iter().sum::<f64>())
    }

    fn hint(&self, window: WindowId, area: Rect, scroll: f64, point: PointF) -> Option<Hint> {
        let dragged = self.find(window);
        // The dragged window's column vanishes when it held only that
        // window: indices to its right shift by one.
        let alone = dragged
            .filter(|&(c, _)| self.columns[c].windows.len() == 1)
            .map(|(c, _)| c);
        let rest_index = |c: usize| match alone {
            Some(d) if c > d => c - 1,
            _ => c,
        };
        let new_column = |boundary: usize, x: f64| Hint {
            insertion: Insertion::Column(rest_index(boundary)),
            rect: Rect::new(x - HINT_THICKNESS / 2.0, area.y, HINT_THICKNESS, area.h),
        };

        let spans = self.spans(area, scroll);
        let Some(&(first_x, _)) = spans.first() else {
            return Some(new_column(0, area.x));
        };
        if point.x < first_x {
            return Some(new_column(0, first_x));
        }
        for (c, &(x, w)) in spans.iter().enumerate() {
            if point.x >= x + w {
                continue;
            }
            let rel = (point.x - x) / w;
            if rel < NEW_COLUMN_ZONE {
                return Some(new_column(c, x));
            }
            if rel > 1.0 - NEW_COLUMN_ZONE || alone == Some(c) {
                if alone == Some(c) {
                    // Over its own column of one: back where it was.
                    return Some(new_column(c, x));
                }
                return Some(new_column(c + 1, x + w));
            }
            let column = &self.columns[c];
            let rows = column.rows(area.y, area.h);
            let mut row = 0;
            let mut edge = area.y;
            for (&other, &(y, h)) in column.windows.iter().zip(&rows) {
                if other == window {
                    continue;
                }
                if point.y >= y + h / 2.0 {
                    row += 1;
                    edge = y + h;
                } else {
                    edge = edge.max(y);
                    break;
                }
            }
            return Some(Hint {
                insertion: Insertion::InColumn {
                    column: rest_index(c),
                    row,
                },
                rect: Rect::new(x, edge - HINT_THICKNESS / 2.0, w, HINT_THICKNESS),
            });
        }
        let &(x, w) = spans.last().expect("there is a column");
        Some(new_column(spans.len(), x + w))
    }

    fn insert_at(&mut self, window: WindowId, at: Insertion) {
        if self.contains(window) {
            return;
        }
        match at {
            Insertion::InColumn { column, row } if column < self.columns.len() => {
                self.columns[column].insert(row, window);
                self.active = column;
            }
            Insertion::InColumn { .. } => {
                self.columns.push(Column::new(window));
                self.active = self.columns.len() - 1;
            }
            Insertion::Column(index) => {
                let index = index.min(self.columns.len());
                self.columns.insert(index, Column::new(window));
                self.active = index;
            }
        }
    }
}
