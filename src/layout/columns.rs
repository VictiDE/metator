//! Scrolling columns on an endless strip, as in niri.
//!
//! Windows sit in columns, side by side on a strip that may be wider than
//! the screen. A column has a width (a fraction of the usable width) and one
//! or more windows stacked vertically that share its height equally. A new
//! window opens in a new column to the right of the active one. The strip
//! scrolls only as far as needed to show the active column whole.
//!
//! This layout has no gaps of its own: it fills the area edge to edge. Gaps
//! come from the [`Gaps`](super::Gaps) wrapper around it.

use crate::geom::Rect;
use crate::model::WindowId;

use super::{Arrangement, Direction, Horizontal, Layout, LayoutParams, Message, Tile};

/// The narrowest and widest a column may be, as fractions of the usable
/// width.
pub const MIN_WIDTH: f64 = 0.1;
pub const MAX_WIDTH: f64 = 1.0;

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
    /// Index of the active window within the column.
    active: usize,
    width: Width,
}

impl Column {
    fn new(window: WindowId) -> Column {
        Column {
            windows: vec![window],
            active: 0,
            width: Width::Default,
        }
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

    fn fraction(&self, column: &Column) -> f64 {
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
        let window = column.windows.remove(column.active);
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
        target.windows.push(window);
        target.active = target.windows.len() - 1;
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
        let window = column.windows.remove(column.active);
        if column.active >= column.windows.len() {
            column.active = column.windows.len() - 1;
        }
        self.columns.insert(self.active + 1, Column::new(window));
        self.active += 1;
        true
    }

    fn resize(&mut self, delta: f64) -> bool {
        let Some(column) = self.columns.get(self.active) else {
            return false;
        };
        let old = self.fraction(column);
        let new = (old + delta).clamp(MIN_WIDTH, MAX_WIDTH);
        self.columns[self.active].width = Width::Fraction(new);
        new != old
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
        column.windows.remove(r);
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
            Message::ResizeColumn(delta) => self.resize(delta),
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
            let h = area.h / column.windows.len() as f64;
            for (row, &window) in column.windows.iter().enumerate() {
                let y = area.y + h * row as f64;
                tiles.push(Tile {
                    window,
                    rect: Rect::new(x, y, widths[i], h),
                });
            }
        }
        Arrangement { tiles, scroll }
    }
}
