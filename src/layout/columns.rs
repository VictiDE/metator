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
//! The view follows the active column as little as it can, or keeps it in
//! the middle (`centre`, [`Centre`], and `centre_single`): the rules are in
//! [`super::view`]. [`Message::CentreColumn`] centres it once,
//! [`Message::CentreVisible`] centres the columns shown whole together.
//! [`Message::CyclePresetWidth`] steps the active column through the preset
//! widths (a third, a half, two thirds, the full width by default).
//!
//! **Going back after a quick window.** A window that opens a column next
//! to the active one notes where the view was, relative to the column it
//! was opened from ([`Return`]). When it closes again while it is still the
//! active column and nothing else moved the view or the columns meanwhile
//! (focus elsewhere, a swipe, a column moved, consumed or expelled, a
//! centring), the column it was opened from is active again and the view
//! goes back to where it was. Nested openings go back one by one.
//!
//! A column can be **tabbed** ([`Message::ToggleTabbed`]): its windows are
//! all as large as the column, only the active one is shown, and its frame
//! names all of them ([`Layout::tabs`]); focus up and down goes from tab to
//! tab.
//!
//! A column takes what its windows can take ([`Layout::set_limits`], their
//! size hints): it is at least as wide as the largest of their minimum
//! widths and at most as wide as the smallest of their maximum widths (when
//! that is below the largest minimum, the minimum wins), never wider than
//! the area; its own width (a preset, a resize, the full width of a
//! maximized window) is kept and comes back when the limits allow it. Its
//! windows share its height by their shares within their minimum and
//! maximum heights: what a window held at a limit leaves or needs is shared
//! by the others in their proportions ([`distribute`]). When the minimums
//! cannot all fit, each window gets its minimum's share of the column (and
//! a window that keeps its minimum is clipped, I-G2); when every window is
//! at its maximum, they stand together at the top of the column, the space
//! below them (as in niri). A tab is as tall as the column, at most its own
//! maximum, at the top. Without limits nothing changes.
//!
//! This layout has no gaps of its own: it fills the area edge to edge. Gaps
//! come from the [`Gaps`](super::Gaps) wrapper around it.

use std::cell::Cell;
use std::collections::BTreeMap;

use crate::geom::{PointF, Rect};
use crate::model::WindowId;

use super::view::{Span, View};
use super::{
    Arrangement, Centre, Direction, Hint, Horizontal, Insertion, Layout, LayoutInfo, LayoutParams, Limits, Message,
    Presets, Tabs, Tile,
};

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
    /// Its windows are tabs: each as large as the column, one shown.
    tabbed: bool,
}

impl Column {
    fn new(window: WindowId) -> Column {
        Column {
            windows: vec![window],
            weights: vec![1.0],
            active: 0,
            width: Width::Default,
            full: false,
            tabbed: false,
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
        if self.tabbed {
            return vec![(y, h); n];
        }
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

/// What the next arrangement does with the view besides following the
/// active column.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pending {
    /// Centre the active column once.
    Centre,
    /// Centre the columns shown whole together.
    CentreVisible,
    /// Start from this scroll offset instead of the one given.
    From(f64),
}

/// A column a window opened next to the active one: where the view was
/// then, relative to the column it was opened from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Return {
    /// The window whose column it is.
    opened: WindowId,
    /// The window that was active when it opened.
    back_to: WindowId,
    /// The scroll offset then, less the start of `back_to`'s column.
    offset: f64,
}

/// The scrolling-columns layout.
#[derive(Debug, Clone, PartialEq)]
pub struct Columns {
    columns: Vec<Column>,
    /// Index of the active column; meaningless while there are no columns.
    active: usize,
    default_width: f64,
    centre: Centre,
    /// A lone column is kept in the middle.
    centre_single: bool,
    presets: Presets,
    height_presets: Presets,
    /// What the next arrangement does with the view.
    pending: Cell<Option<Pending>>,
    /// The side focus came to the active column from since the last
    /// arrangement (`on-overflow` centring decides with it).
    came_from: Cell<Option<Horizontal>>,
    /// The index of the active column at the last arrangement.
    arranged: Cell<Option<usize>>,
    /// The area and the scroll offset of the last arrangement.
    last: Cell<Option<(Rect, f64)>>,
    /// Columns opened from the one before them that the view goes back from
    /// when they close, the newest last.
    returns: Vec<Return>,
    /// The windows' size limits, for those that have any.
    limits: BTreeMap<WindowId, Limits>,
    /// The width and height of the area last arranged: what a pointer
    /// resize of a column its limits hold starts from.
    last_area: Cell<(f64, f64)>,
    /// The gap between columns (the [`Gaps`](super::Gaps) wrapper's): a
    /// column is at least [`super::MIN_TILE`] and a gap wide.
    gap: f64,
}

/// A height share read back from a tag: positive and finite.
fn finite_weight(weight: f64) -> f64 {
    if weight.is_finite() && weight > 0.0 {
        weight
    } else {
        1.0
    }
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
            centre: Centre::default(),
            centre_single: false,
            presets: Presets::default(),
            height_presets: LayoutParams::default().height_presets,
            pending: Cell::new(None),
            came_from: Cell::new(None),
            arranged: Cell::new(None),
            last: Cell::new(None),
            returns: Vec::new(),
            limits: BTreeMap::new(),
            last_area: Cell::new((0.0, 0.0)),
            gap: LayoutParams::default().gap,
        }
    }

    fn view(&self, area: Rect) -> View {
        View {
            width: area.w,
            centre: self.centre,
            single: self.centre_single,
        }
    }

    /// Each column's start on the strip and its width, for `area`.
    fn strip(&self, area: Rect) -> Vec<Span> {
        self.spans(area, 0.0)
            .into_iter()
            .map(|(x, w)| (x - area.x, w))
            .collect()
    }

    /// Notes that the active column changed from index `old`: the side focus
    /// came from, for `on-overflow` centring, measured from the column the
    /// last arrangement showed (focus that goes away and comes back before
    /// the next one, as for a window opened without focus, came from
    /// nowhere).
    fn moved_from(&self, old: usize) {
        let from = self.arranged.get().unwrap_or(old);
        self.came_from.set(match from.cmp(&self.active) {
            std::cmp::Ordering::Less => Some(Horizontal::Left),
            std::cmp::Ordering::Greater => Some(Horizontal::Right),
            std::cmp::Ordering::Equal => None,
        });
    }

    /// The view no longer goes back anywhere when columns close.
    fn forget_returns(&mut self) {
        self.returns.clear();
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

    fn limits_of(&self, window: WindowId) -> Limits {
        self.limits.get(&window).copied().unwrap_or(Limits::NONE)
    }

    /// The narrowest and widest the column's windows let it be: the largest
    /// minimum width, and the smallest maximum width but never below that
    /// minimum (infinite without one).
    fn width_limits(&self, column: &Column) -> (f64, f64) {
        let (lo, hi) = column
            .windows
            .iter()
            .map(|&w| self.limits_of(w))
            .fold((0.0_f64, f64::INFINITY), |(lo, hi), l| {
                (lo.max(l.min_w), if l.max_w > 0.0 { hi.min(l.max_w) } else { hi })
            });
        (lo, hi.max(lo))
    }

    /// The width a column has on screen in an area `area_w` wide: its own
    /// (or the full width), within its windows' limits, never wider than
    /// the area; and never narrower than the minimum tile and a gap (or
    /// the area): columns that would be go past the area's edge, where the
    /// strip scrolls to them.
    fn width_px(&self, column: &Column, area_w: f64) -> f64 {
        let want = self.fraction(column) * area_w;
        let least = (super::MIN_TILE + self.gap).min(area_w.max(0.0));
        let (lo, hi) = self.width_limits(column);
        if area_w <= 0.0 || (lo <= 0.0 && hi == f64::INFINITY) {
            return want.max(least);
        }
        want.max(lo).min(hi).min(area_w).max(least)
    }

    /// Top edge and height of each window of `column` for a column of
    /// height `h` at `y`, within the windows' limits (see the module).
    fn rows_of(&self, column: &Column, y: f64, h: f64) -> Vec<(f64, f64)> {
        let plain = column.rows(y, h);
        let limits: Vec<Limits> = column.windows.iter().map(|&w| self.limits_of(w)).collect();
        if h <= 0.0 || limits.iter().all(|l| l.min_h <= 0.0 && l.max_h <= 0.0) {
            return plain;
        }
        let lo: Vec<f64> = limits.iter().map(|l| l.min_h.min(h)).collect();
        let hi: Vec<f64> = limits
            .iter()
            .zip(&lo)
            .map(|(l, &lo)| if l.max_h > 0.0 { l.max_h.max(lo) } else { f64::INFINITY })
            .collect();
        if column.tabbed {
            // Each tab as tall as the column, at most its maximum, at the
            // top.
            return hi.iter().map(|&hi| (y, h.min(hi))).collect();
        }
        let within = plain
            .iter()
            .zip(lo.iter().zip(&hi))
            .all(|(&(_, t), (&lo, &hi))| t >= lo - 1e-9 && t <= hi + 1e-9);
        if within {
            return plain;
        }
        let heights = distribute(&column.weights, &lo, &hi, h);
        // From the top: windows held at their maximums leave the space
        // below them, as in niri (a group in the middle of the column looks
        // adrift).
        let mut top = y;
        heights
            .into_iter()
            .map(|t| {
                let row = (top, t);
                top += t;
                row
            })
            .collect()
    }

    fn move_column(&mut self, side: Horizontal) -> bool {
        let to = match side {
            Horizontal::Left if self.active > 0 => self.active - 1,
            Horizontal::Right if self.active + 1 < self.columns.len() => self.active + 1,
            _ => return false,
        };
        self.columns.swap(self.active, to);
        let old = self.active;
        self.active = to;
        self.moved_from(old);
        true
    }

    /// Moves the active column to `index` (past the end: the last place).
    fn move_column_to(&mut self, index: usize) -> bool {
        let to = index.min(self.columns.len() - 1);
        let old = self.active;
        if to == old {
            return false;
        }
        let column = self.columns.remove(old);
        self.columns.insert(to, column);
        self.active = to;
        self.moved_from(old);
        true
    }

    /// The active window leaves its column for a new one on `side` when it
    /// shares it; alone, it joins the column on `side` (below its windows).
    fn consume_or_expel(&mut self, side: Horizontal) -> bool {
        let Some(column) = self.columns.get_mut(self.active) else {
            return false;
        };
        if column.windows.len() < 2 {
            return self.consume_into(side);
        }
        let window = column.remove(column.active);
        if column.active >= column.windows.len() {
            column.active = column.windows.len() - 1;
        }
        let at = match side {
            Horizontal::Left => self.active,
            Horizontal::Right => self.active + 1,
        };
        self.columns.insert(at, Column::new(window));
        self.active = at;
        // The column it left is now on the other side of it.
        self.came_from.set(Some(match side {
            Horizontal::Left => Horizontal::Right,
            Horizontal::Right => Horizontal::Left,
        }));
        true
    }

    /// The active column takes the width the other columns shown whole at
    /// the last arrangement leave free; the view then starts at the first
    /// of them. Alone on screen, it takes the full width.
    fn expand(&mut self) -> bool {
        let Some((area, scroll)) = self.last.get() else {
            return false;
        };
        if self.columns.is_empty() || self.columns[self.active].full {
            return false;
        }
        let view = self.view(area);
        let spans = self.strip(area);
        if view.centring(spans.len()) {
            return self.set_width(MAX_WIDTH);
        }
        let shown: Vec<usize> = (0..spans.len()).filter(|&i| view.shows(spans[i], scroll)).collect();
        if !shown.contains(&self.active) || area.w <= 0.0 {
            return false;
        }
        let taken: f64 = shown.iter().map(|&i| spans[i].1).sum();
        let free = area.w - taken;
        if free <= 0.5 {
            return false;
        }
        if shown.len() == 1 {
            return self.set_width(MAX_WIDTH);
        }
        let width = (spans[self.active].1 + free) / area.w;
        let changed = self.set_width(width);
        self.pending.set(Some(Pending::From(spans[shown[0]].0)));
        changed
    }

    /// Every window of the active column takes an equal share of its
    /// height again.
    fn reset_heights(&mut self) -> bool {
        let Some(column) = self.columns.get_mut(self.active) else {
            return false;
        };
        let equal = column.weights.iter().all(|&w| w == 1.0);
        column.weights.iter_mut().for_each(|w| *w = 1.0);
        !equal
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
        self.came_from.set(Some(match side {
            Horizontal::Left => Horizontal::Right,
            Horizontal::Right => Horizontal::Left,
        }));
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
        self.came_from.set(Some(Horizontal::Left));
        true
    }

    /// Swaps the active window with the one above or below it in its
    /// column.
    fn move_in_column(&mut self, down: bool) -> bool {
        let Some(column) = self.columns.get_mut(self.active) else {
            return false;
        };
        let from = column.active;
        let to = if down {
            from + 1
        } else {
            match from.checked_sub(1) {
                Some(to) => to,
                None => return false,
            }
        };
        if to >= column.windows.len() {
            return false;
        }
        column.windows.swap(from, to);
        column.weights.swap(from, to);
        column.active = to;
        true
    }

    /// The next (or previous) preset width after the active column's own,
    /// round again past the last.
    fn cycle_width(&mut self, forward: bool) -> bool {
        let Some(column) = self.columns.get(self.active) else {
            return false;
        };
        let now = self.own_fraction(column);
        let widths = self.presets.widths();
        let next = if forward {
            widths
                .iter()
                .copied()
                .find(|&w| w > now + 1e-6)
                .or(widths.first().copied())
        } else {
            widths
                .iter()
                .rev()
                .copied()
                .find(|&w| w < now - 1e-6)
                .or(widths.last().copied())
        };
        match next {
            Some(w) => self.set_width(w),
            None => false,
        }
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

    /// The active window takes the next (or previous) preset height in its
    /// column, each kept to what the column's other windows leave; past
    /// the last, the first again. Nothing in a column of one window or of
    /// tabs.
    fn cycle_height(&mut self, forward: bool) -> bool {
        let Some(column) = self.columns.get(self.active) else {
            return false;
        };
        let n = column.windows.len();
        if n < 2 || column.tabbed {
            return false;
        }
        let most = 1.0 - MIN_HEIGHT * (n - 1) as f64;
        let now = column.weights[column.active] / column.weights.iter().sum::<f64>();
        let heights: Vec<f64> = self
            .height_presets
            .widths()
            .iter()
            .map(|h| h.clamp(MIN_HEIGHT, most))
            .collect();
        let next = if forward {
            heights
                .iter()
                .copied()
                .find(|&h| h > now + 1e-6)
                .or(heights.first().copied())
        } else {
            heights
                .iter()
                .rev()
                .copied()
                .find(|&h| h < now - 1e-6)
                .or(heights.last().copied())
        };
        next.is_some_and(|h| self.set_height(h))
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
                let w = self.width_px(column, area.w);
                let span = (x, w);
                x += w;
                span
            })
            .collect()
    }
}

impl Layout for Columns {
    fn name(&self) -> &'static str {
        "columns"
    }

    fn insert(&mut self, window: WindowId) {
        if self.contains(window) {
            return;
        }
        if self.columns.is_empty() {
            self.columns.push(Column::new(window));
            self.active = 0;
            self.came_from.set(None);
        } else {
            // Where the view is, relative to the column it opens from, to go
            // back to when it closes again.
            let back_to = self.active();
            let from = self.last.get().and_then(|(area, scroll)| {
                let start = self.strip(area).get(self.active)?.0;
                Some(scroll - start)
            });
            let old = self.active;
            self.active += 1;
            self.columns.insert(self.active, Column::new(window));
            self.moved_from(old);
            match (back_to, from) {
                (Some(back_to), Some(offset)) if offset.is_finite() => self.returns.push(Return {
                    opened: window,
                    back_to,
                    offset,
                }),
                _ => self.forget_returns(),
            }
        }
    }

    fn remove(&mut self, window: WindowId) -> bool {
        let Some((c, r)) = self.find(window) else {
            return false;
        };
        // Going back: the newest column opened, closing while it is the
        // active one and alone in its column, opened from the column left
        // of it.
        let back = self.returns.last().copied().filter(|ret| {
            ret.opened == window
                && c == self.active
                && self.columns[c].windows.len() == 1
                && c > 0
                && self.columns[c - 1].windows.contains(&ret.back_to)
        });
        self.returns.retain(|ret| ret.opened != window && ret.back_to != window);
        self.limits.remove(&window);
        let column = &mut self.columns[c];
        column.remove(r);
        if column.windows.is_empty() {
            self.columns.remove(c);
            if c == self.active {
                self.came_from.set(None);
            }
            // Focus falls back to the left: new windows open to the right,
            // so closing one goes back to where it was opened from.
            if c < self.active || (c == self.active && self.active > 0) {
                self.active -= 1;
            }
        } else if r < column.active || column.active >= column.windows.len() {
            column.active -= 1;
        }
        if let Some(ret) = back
            && let Some((area, _)) = self.last.get()
            && let Some((col, _)) = self.find(ret.back_to)
            && let Some(&(start, _)) = self.strip(area).get(col)
        {
            self.active = col;
            self.came_from.set(None);
            self.pending.set(Some(Pending::From(start + ret.offset)));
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
            let old = self.active;
            self.active = c;
            self.columns[c].active = r;
            if c != old {
                // Focus moved elsewhere: closing a column goes back nowhere.
                self.forget_returns();
                self.moved_from(old);
            }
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
        // What moves columns or the view on purpose ends going back.
        if matches!(
            message,
            Message::MoveColumn(_)
                | Message::MoveColumnTo(_)
                | Message::ConsumeIntoColumn(_)
                | Message::ConsumeOrExpel(_)
                | Message::ExpelFromColumn
                | Message::Swap(_)
                | Message::CentreColumn
                | Message::CentreVisible
                | Message::ExpandColumn
        ) {
            self.forget_returns();
        }
        match message {
            Message::MoveColumn(side) => self.move_column(side),
            Message::MoveColumnTo(index) => self.move_column_to(index),
            Message::ConsumeIntoColumn(side) => self.consume_into(side),
            Message::ConsumeOrExpel(side) => self.consume_or_expel(side),
            Message::ExpelFromColumn => self.expel(),
            Message::ResizeColumn(delta) => {
                let current = self.own_fraction(&self.columns[self.active]);
                self.set_width(current + delta)
            }
            Message::SetColumnWidth(fraction) => self.set_width(fraction),
            Message::SetWindowHeight(_) if self.columns[self.active].tabbed => false,
            Message::SetWindowHeight(share) => self.set_height(share),
            Message::Swap(Direction::Left) => self.move_column(Horizontal::Left),
            Message::Swap(Direction::Right) => self.move_column(Horizontal::Right),
            Message::Swap(Direction::Up) => self.move_in_column(false),
            Message::Swap(Direction::Down) => self.move_in_column(true),
            Message::CyclePresetWidth(forward) => self.cycle_width(forward),
            Message::CyclePresetHeight(forward) => self.cycle_height(forward),
            Message::ToggleTabbed => {
                let column = &mut self.columns[self.active];
                column.tabbed = !column.tabbed;
                true
            }
            Message::CentreColumn => {
                self.pending.set(Some(Pending::Centre));
                true
            }
            Message::CentreVisible => {
                self.pending.set(Some(Pending::CentreVisible));
                true
            }
            Message::ExpandColumn => self.expand(),
            Message::ResetWindowHeight => self.reset_heights(),
            Message::MasterCount(_) | Message::Rotate => false,
        }
    }

    fn set_params(&mut self, params: &LayoutParams) {
        self.default_width = params.default_width.clamp(MIN_WIDTH, MAX_WIDTH);
        self.gap = params.gap.max(0.0);
        self.centre = params.centre;
        self.centre_single = params.centre_single;
        self.presets = params.presets;
        self.height_presets = params.height_presets;
    }

    fn arrange(&self, area: Rect, scroll: f64) -> Arrangement {
        self.last_area.set((area.w, area.h));
        if self.columns.is_empty() {
            self.pending.set(None);
            self.came_from.set(None);
            self.arranged.set(None);
            self.last.set(Some((area, scroll)));
            return Arrangement::default();
        }

        // Where each column starts on the strip, and how wide it is.
        let mut starts = Vec::with_capacity(self.columns.len());
        let mut widths = Vec::with_capacity(self.columns.len());
        let mut total = 0.0;
        for column in &self.columns {
            let width = self.width_px(column, area.w);
            starts.push(total);
            widths.push(width);
            total += width;
        }

        // Where the view goes: `view.rs` has the rules.
        let active = self.active.min(self.columns.len() - 1);
        let spans: Vec<Span> = starts.iter().copied().zip(widths.iter().copied()).collect();
        let view = self.view(area);
        let pending = self.pending.take();
        let came_from = self.came_from.take();
        let base = match pending {
            Some(Pending::From(from)) if from.is_finite() => from,
            _ => scroll,
        };
        let mut scroll = view.follow(&spans, active, base, came_from);
        // Centring once is what centring does anyway: only the other modes
        // take it.
        match pending {
            Some(Pending::Centre) if widths[active] <= area.w && !view.centring(spans.len()) => {
                scroll = view.minimal(&spans, active, view.centred(spans[active]));
            }
            Some(Pending::CentreVisible) => {
                if let Some(to) = view.centre_visible(&spans, active, scroll) {
                    scroll = to;
                }
            }
            _ => {}
        }
        self.last.set(Some((area, scroll)));
        self.arranged.set(Some(active));

        let mut tiles = Vec::new();
        let mut hidden = Vec::new();
        for (i, column) in self.columns.iter().enumerate() {
            let x = area.x + starts[i] - scroll;
            for (row, (&window, (y, h))) in column
                .windows
                .iter()
                .zip(self.rows_of(column, area.y, area.h))
                .enumerate()
            {
                tiles.push(Tile {
                    window,
                    rect: Rect::new(x, y, widths[i], h),
                });
                if column.tabbed && row != column.active {
                    hidden.push(window);
                }
            }
        }
        Arrangement {
            tiles,
            scroll,
            hidden,
            raised: Vec::new(),
        }
    }

    fn set_limits(&mut self, limits: &dyn Fn(WindowId) -> Limits) {
        self.limits = self
            .columns
            .iter()
            .flat_map(|c| c.windows.iter().copied())
            .map(|w| (w, limits(w)))
            .filter(|(_, l)| !l.is_none())
            .collect();
    }

    fn set_maximized(&mut self, windows: &[WindowId]) {
        for column in &mut self.columns {
            column.full = column.windows.iter().any(|w| windows.contains(w));
        }
    }

    /// The column's own width; the width shown when its windows' limits
    /// hold it elsewhere (a resize then starts from what is seen).
    fn column_width(&self, window: WindowId) -> Option<f64> {
        let (c, _) = self.find(window)?;
        let column = &self.columns[c];
        let own = self.own_fraction(column);
        let (w, _) = self.last_area.get();
        if column.full || w <= 0.0 {
            return Some(own);
        }
        let shown = self.width_px(column, w) / w;
        Some(if (shown - own).abs() * w > 0.5 { shown } else { own })
    }

    /// The window's share of its column's height: its own, or the share it
    /// is shown with when limits hold it elsewhere.
    fn window_height(&self, window: WindowId) -> Option<f64> {
        let (c, r) = self.find(window)?;
        let column = &self.columns[c];
        let own = column.weights[r] / column.weights.iter().sum::<f64>();
        let (_, h) = self.last_area.get();
        if column.tabbed || h <= 0.0 {
            return Some(own);
        }
        let shown = self.rows_of(column, 0.0, h)[r].1 / h;
        Some(if (shown - own).abs() * h > 0.5 { shown } else { own })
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
            let rows = self.rows_of(column, area.y, area.h);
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
        // A drop: put there on purpose.
        self.forget_returns();
        self.came_from.set(None);
        let at = match at {
            Insertion::At(index) => Insertion::Column(index),
            other => other,
        };
        match at {
            Insertion::InColumn { column, row } if column < self.columns.len() => {
                self.columns[column].insert(row, window);
                self.active = column;
            }
            Insertion::InColumn { .. } => {
                self.columns.push(Column::new(window));
                self.active = self.columns.len() - 1;
            }
            Insertion::Column(index) | Insertion::At(index) => {
                let index = index.min(self.columns.len());
                self.columns.insert(index, Column::new(window));
                self.active = index;
            }
        }
    }

    fn group(&self, window: WindowId) -> Vec<WindowId> {
        match self.find(window) {
            Some((c, _)) => self.columns[c].windows.clone(),
            None => vec![window],
        }
    }

    fn tabs(&self, window: WindowId) -> Option<Tabs> {
        let (c, _) = self.find(window)?;
        let column = &self.columns[c];
        column.tabbed.then(|| Tabs {
            windows: column.windows.clone(),
            active: column.active,
        })
    }

    fn placed(&self, window: WindowId) -> Option<super::Placed> {
        let (c, r) = self.find(window)?;
        let column = &self.columns[c];
        Some(super::Placed {
            column: c,
            row: r,
            width: match column.width {
                Width::Default => None,
                Width::Fraction(f) => Some(f),
            },
            weight: column.weights[r],
            tabbed: column.tabbed,
            column_active: column.active == r,
            active: self.active() == Some(window),
        })
    }

    /// The placed windows' columns are made again as they were, in their
    /// order, before the columns of the windows without a place.
    fn restore(&mut self, placed: &[(WindowId, super::Placed)]) {
        let mut placed: Vec<(WindowId, super::Placed)> =
            placed.iter().copied().filter(|(w, _)| self.contains(*w)).collect();
        if placed.is_empty() {
            return;
        }
        placed.sort_by_key(|(w, p)| (p.column, p.row, *w));
        self.forget_returns();
        let before = self.active();
        for (w, _) in &placed {
            self.remove(*w);
        }
        let mut made: Vec<Column> = Vec::new();
        let mut last: Option<usize> = None;
        for (w, p) in &placed {
            if last != Some(p.column) {
                let mut column = Column::new(*w);
                column.weights[0] = finite_weight(p.weight);
                made.push(column);
                last = Some(p.column);
            } else {
                let column = made.last_mut().expect("made above");
                column.windows.push(*w);
                column.weights.push(finite_weight(p.weight));
            }
            let column = made.last_mut().expect("made above");
            if let Some(f) = p.width.filter(|f| f.is_finite()) {
                column.width = Width::Fraction(f.clamp(MIN_WIDTH, MAX_WIDTH));
            }
            column.tabbed |= p.tabbed;
            if p.column_active {
                column.active = column.windows.len() - 1;
            }
        }
        let others = std::mem::take(&mut self.columns);
        self.columns = made;
        self.columns.extend(others);
        self.active = 0;
        let active = placed.iter().find(|(_, p)| p.active).map(|(w, _)| *w).or(before);
        if let Some(active) = active {
            // The column's own active row stays what it was (a tab shown).
            if let Some((c, _)) = self.find(active) {
                self.active = c;
            }
            if placed.iter().all(|(_, p)| !p.active) {
                self.set_active(active);
            }
        }
        self.came_from.set(None);
    }

    fn scrolled(&mut self, scroll: f64) {
        self.forget_returns();
        self.came_from.set(None);
        self.pending.set(None);
        if let Some((area, _)) = self.last.get() {
            self.last.set(Some((area, scroll)));
        }
    }

    fn scroll_range(&self, area: Rect) -> Option<(f64, f64)> {
        self.view(area).range(&self.strip(area))
    }

    fn flick(&self, area: Rect, from: f64, at: f64, to: f64) -> Option<(f64, WindowId)> {
        let (scroll, column) = self.view(area).flick(&self.strip(area), from, at, to)?;
        let column = self.columns.get(column)?;
        Some((scroll, *column.windows.get(column.active)?))
    }

    fn info(&self) -> LayoutInfo {
        LayoutInfo {
            name: self.name(),
            index: self.active_column(),
            count: self.columns.len(),
            tabbed: self.columns.get(self.active).is_some_and(|c| c.tabbed),
            ..LayoutInfo::default()
        }
    }
}

/// Heights for windows of the given shares (`weights`) that add up to
/// `total`, each between its minimum (`lo`) and maximum (`hi`, infinite
/// without one), as close to the shares as the limits let them: a window
/// held at a limit takes it, the others share the rest in their
/// proportions (how CSS resolves flexible lengths: freeze the minimum
/// violations when they outweigh the maximum ones, else the maximum ones,
/// and share again). When the minimums do not fit, each gets its minimum's
/// share of `total`; when the maximums do not fill it, each its maximum
/// (the sum is then below `total`).
pub fn distribute(weights: &[f64], lo: &[f64], hi: &[f64], total: f64) -> Vec<f64> {
    let n = weights.len();
    let sum_lo: f64 = lo.iter().sum();
    if sum_lo >= total {
        if sum_lo <= 0.0 {
            return vec![total.max(0.0) / n.max(1) as f64; n];
        }
        return lo.iter().map(|l| l * total / sum_lo).collect();
    }
    if hi.iter().sum::<f64>() <= total {
        return hi.to_vec();
    }
    let mut fixed: Vec<Option<f64>> = vec![None; n];
    for _ in 0..=n {
        let rest = total - fixed.iter().flatten().sum::<f64>();
        let free: Vec<usize> = (0..n).filter(|&i| fixed[i].is_none()).collect();
        if free.is_empty() {
            break;
        }
        let weight: f64 = free.iter().map(|&i| weights[i].max(0.0)).sum();
        let share = |i: usize| {
            if weight > 0.0 {
                rest * weights[i].max(0.0) / weight
            } else {
                rest / free.len() as f64
            }
        };
        let clamp = |i: usize, t: f64| t.max(lo[i]).min(hi[i].max(lo[i]));
        let violation: f64 = free.iter().map(|&i| clamp(i, share(i)) - share(i)).sum();
        let mut any = false;
        for &i in &free {
            let t = share(i);
            let c = clamp(i, t);
            let freeze = if violation > 1e-9 {
                c > t
            } else if violation < -1e-9 {
                c < t
            } else {
                c != t
            };
            if freeze {
                fixed[i] = Some(c);
                any = true;
            }
        }
        if !any {
            for &i in &free {
                fixed[i] = Some(share(i));
            }
            break;
        }
    }
    fixed.into_iter().map(|h| h.unwrap_or(0.0)).collect()
}
