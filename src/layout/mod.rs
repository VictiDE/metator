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
//!
//! [`Layout`] is the extension point: every layout is a module behind it,
//! chosen per workspace by name ([`Kind`]). Scrolling columns implement it
//! directly; the layouts that are only "a list of windows and a rectangle
//! for each" ([`master::MasterStack`], [`monocle::Monocle`], [`grid::Grid`],
//! [`spiral::Spiral`]) implement the smaller [`ordered::Shape`] and get the
//! rest from [`ordered::Ordered`]. Scripted layouts (Luau, `crate::script`)
//! are [`Kind::Script`], each a `script::layout::Scripted`.
//! `docs/layouts.md` says how to write one, and when in which language.

pub mod columns;
pub mod grid;
pub mod master;
pub mod monocle;
pub mod ordered;
pub mod spiral;
pub mod view;
pub mod wrap;

use std::fmt;

use crate::geom::{PointF, Rect, Size};
use crate::model::WindowId;

pub use columns::Columns;
pub use ordered::{Ordered, Shape};
pub use wrap::Gaps;

/// A direction on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    /// Left or right as a direction across, up or down as one down.
    pub fn is_horizontal(self) -> bool {
        matches!(self, Direction::Left | Direction::Right)
    }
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
    /// Move the active column one place along the strip. Other layouts
    /// swap the active window with its neighbour on that side.
    MoveColumn(Horizontal),
    /// Move the active window into the neighbouring column, below its
    /// windows.
    ConsumeIntoColumn(Horizontal),
    /// Take the active window out of its column into a new column to the
    /// right of it.
    ExpelFromColumn,
    /// Change the width of the active column by this fraction of the usable
    /// width (negative to shrink). The result is kept between 0.1 and 1.
    /// Layouts with a main ratio (master area, first split) change it.
    ResizeColumn(f64),
    /// Set the width of the active column to this fraction of the usable
    /// width, kept between 0.1 and 1 (a drag on its edge, a window rule).
    /// Layouts with a ratio set the share across of the active window's
    /// part (a drag on the edge between master and stack).
    SetColumnWidth(f64),
    /// Set the active window's share of its column's height (0 to 1); the
    /// other windows of the column share the rest in their proportions.
    /// Layouts with a ratio set the share down of the active window's part.
    SetWindowHeight(f64),
    /// Swap the active window with its neighbour in a direction (columns:
    /// left and right move the column, up and down move the window within
    /// its column).
    Swap(Direction),
    /// More (positive) or fewer windows in the master area.
    MasterCount(i32),
    /// Turn the main split: the master area from left to top, right,
    /// bottom; the first split of a spiral from across to down.
    Rotate,
    /// Columns: the next (true) or previous preset width for the active
    /// column.
    CyclePresetWidth(bool),
    /// Columns: the next (true) or previous preset height for the active
    /// window in its column.
    CyclePresetHeight(bool),
    /// Columns: show the windows of the active column as tabs (one shown,
    /// its frame naming all), or stacked again.
    ToggleTabbed,
    /// Columns: scroll so the active column is in the middle of the view.
    CentreColumn,
    /// Move the active column to this place along the strip, from 0 (past
    /// the end: the last place). Other layouts move the active window to
    /// that place of their order.
    MoveColumnTo(usize),
    /// Columns: the active window leaves its column for a new one on that
    /// side when it shares it, or joins the column on that side when it is
    /// alone.
    ConsumeOrExpel(Horizontal),
    /// Columns: scroll so the columns shown whole are in the middle of the
    /// view together.
    CentreVisible,
    /// Columns: the active column takes the width the other columns shown
    /// whole leave free (alone on screen: the full width).
    ExpandColumn,
    /// Columns: the windows of the active column share its height equally
    /// again.
    ResetWindowHeight,
}

/// Where a dragged window would go if it were dropped now. Indices are
/// those of the layout without the dragged window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Insertion {
    /// A new column of its own at this index.
    Column(usize),
    /// Into an existing column, at this position from the top.
    InColumn { column: usize, row: usize },
    /// At this position of the layout's order (layouts that are a list).
    At(usize),
}

/// A drop position and where to draw it: a thin bar between columns or
/// between the windows of a column, or the place a window would take, in
/// the area's coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hint {
    pub insertion: Insertion,
    pub rect: Rect,
}

/// What scrolling columns do with the view when the active column changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Centre {
    /// Scroll as little as possible to show the active column whole.
    #[default]
    Never,
    /// Keep the active column in the middle of the view.
    Always,
    /// Centre the active column when it would not be shown whole otherwise.
    OnOverflow,
}

/// The side of the area the master windows take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Orientation {
    #[default]
    Left,
    Top,
    Right,
    Bottom,
}

impl Orientation {
    pub fn name(self) -> &'static str {
        match self {
            Orientation::Left => "left",
            Orientation::Top => "top",
            Orientation::Right => "right",
            Orientation::Bottom => "bottom",
        }
    }

    pub fn from_name(name: &str) -> Option<Orientation> {
        Some(match name {
            "left" => Orientation::Left,
            "top" => Orientation::Top,
            "right" => Orientation::Right,
            "bottom" => Orientation::Bottom,
            _ => return None,
        })
    }

    /// A quarter turn: left, top, right, bottom, left.
    pub fn turned(self) -> Orientation {
        match self {
            Orientation::Left => Orientation::Top,
            Orientation::Top => Orientation::Right,
            Orientation::Right => Orientation::Bottom,
            Orientation::Bottom => Orientation::Left,
        }
    }
}

/// The widths `cycle-column-width` goes through, as fractions of the usable
/// width (at most [`Presets::MAX`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Presets {
    widths: [f64; Presets::MAX],
    len: usize,
}

impl Presets {
    pub const MAX: usize = 8;

    /// The widths given, sorted, the first [`Presets::MAX`] of them, each
    /// kept between 0.1 and 1. Without any, the defaults.
    pub fn new(widths: &[f64]) -> Presets {
        let mut sorted: Vec<f64> = widths
            .iter()
            .copied()
            .filter(|w| w.is_finite())
            .map(|w| w.clamp(columns::MIN_WIDTH, columns::MAX_WIDTH))
            .collect();
        sorted.sort_by(f64::total_cmp);
        sorted.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        if sorted.is_empty() {
            return Presets::default();
        }
        let mut out = Presets {
            widths: [0.0; Presets::MAX],
            len: sorted.len().min(Presets::MAX),
        };
        out.widths[..out.len].copy_from_slice(&sorted[..out.len]);
        out
    }

    pub fn widths(&self) -> &[f64] {
        &self.widths[..self.len]
    }
}

impl Default for Presets {
    /// A third, a half, two thirds and the full width.
    fn default() -> Self {
        Presets {
            widths: [1.0 / 3.0, 0.5, 2.0 / 3.0, 1.0, 0.0, 0.0, 0.0, 0.0],
            len: 4,
        }
    }
}

/// The parameters a layout is configured with (`[columns]` in
/// `metator.toml`, and the settings `policy.rs` keeps until victi-config
/// has them).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutParams {
    /// Width of a column, as a fraction of the usable width, for columns
    /// that have not been resized.
    pub default_width: f64,
    /// Space between columns and between windows in a column.
    pub gap: f64,
    /// Space between the layout and the edge of the usable area.
    pub outer_gap: f64,
    /// Columns: where the view goes for the active column.
    pub centre: Centre,
    /// Columns: a lone column is kept in the middle of the view, whatever
    /// `centre` says.
    pub centre_single: bool,
    /// Columns: the widths `cycle-column-width` goes through.
    pub presets: Presets,
    /// Columns: the heights `cycle-window-height` goes through (the same
    /// kind of list, of shares of the column's height).
    pub height_presets: Presets,
    /// Master and stack: the master area's share of the area.
    pub master_ratio: f64,
    /// Master and stack: how many windows the master area holds.
    pub masters: usize,
    /// Master and stack: the master area's side.
    pub orientation: Orientation,
    /// Spiral and dwindle: each split's share for the window it gives.
    pub split_ratio: f64,
}

impl Default for LayoutParams {
    fn default() -> Self {
        LayoutParams {
            default_width: 0.5,
            gap: 8.0,
            outer_gap: 8.0,
            centre: Centre::Never,
            centre_single: false,
            presets: Presets::default(),
            height_presets: Presets::new(&[1.0 / 3.0, 0.5, 2.0 / 3.0]),
            master_ratio: 0.55,
            masters: 1,
            orientation: Orientation::Left,
            split_ratio: 0.5,
        }
    }
}

/// One window's place in an arrangement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    pub window: WindowId,
    pub rect: Rect,
}

/// How small and how large a tiled window's tile may be, in the area's
/// units (logical pixels); 0 is no limit. The model gives a window's size
/// hints as it takes them (`WindowInfo::hints_within`: a hint of 0 or 1 is
/// none, a maximum below the minimum is dropped, none beyond the output's
/// usable area), for its outer box (the frame's insets included); the
/// [`Gaps`] wrapper adds the gap, so the layout inside it gets them for the
/// cells it tiles edge to edge.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Limits {
    pub min_w: f64,
    pub min_h: f64,
    pub max_w: f64,
    pub max_h: f64,
}

impl Limits {
    /// No limits.
    pub const NONE: Limits = Limits {
        min_w: 0.0,
        min_h: 0.0,
        max_w: 0.0,
        max_h: 0.0,
    };

    /// From size hints (0: no limit).
    pub fn from_hints(min: Size, max: Size) -> Limits {
        let one = |v: i32| f64::from(v.max(0));
        Limits {
            min_w: one(min.w),
            min_h: one(min.h),
            max_w: one(max.w),
            max_h: one(max.h),
        }
    }

    /// Whether there is any limit.
    pub fn is_none(&self) -> bool {
        self.min_w <= 0.0 && self.min_h <= 0.0 && self.max_w <= 0.0 && self.max_h <= 0.0
    }

    /// The limits of a cell `by` larger each way than the tile in it (a
    /// limit of 0 stays none).
    pub fn grown(self, by: f64) -> Limits {
        let grow = |v: f64| if v > 0.0 { v + by } else { 0.0 };
        Limits {
            min_w: grow(self.min_w),
            min_h: grow(self.min_h),
            max_w: grow(self.max_w),
            max_h: grow(self.max_h),
        }
    }
}

/// The smallest a tile is each way, in logical pixels, where the area holds
/// that much (the smallest size a free window is resized to too): no tile
/// collapses to nothing, which a window would be proposed as "choose your
/// own size". In scrolling columns a column is at least this wide and a
/// gap, so columns too narrow for the area's width go past its edge and
/// the strip scrolls to them; in the other layouts a tile whose cell is
/// smaller is held at this size ([`hold_minimum`]).
pub const MIN_TILE: f64 = 32.0;

/// A tile of a layout with gaps `gap` and `outer_gap` in `area`, held at
/// the minimum size each way: [`MIN_TILE`], or all of the area within the
/// outer gap where that is smaller (all of the area where the outer gap
/// leaves nothing). A smaller tile (a cell narrower than the minimum and a
/// gap: a deep spiral, many rows in a column, a crowded output) grows about
/// its middle; one whose cell lies in the area is kept inside the outer
/// gap, over its neighbours if need be. A tile off the area (a column
/// scrolled away) is not moved.
pub fn hold_minimum(tile: Rect, area: Rect, gap: f64, outer_gap: f64) -> Rect {
    let axis = |at: f64, len: f64, area_at: f64, area_len: f64| -> (f64, f64) {
        let (lo, span) = if area_len - 2.0 * outer_gap > 0.0 {
            (area_at + outer_gap, area_len - 2.0 * outer_gap)
        } else {
            (area_at, area_len.max(0.0))
        };
        let min = MIN_TILE.min(span);
        if !at.is_finite() || !len.is_finite() || len >= min {
            return (at, len);
        }
        let mut start = at + len / 2.0 - min / 2.0;
        // Its cell (the tile and half a gap around it) in the area: kept
        // inside the outer gap.
        let (cells_lo, cells_hi) = (lo - gap / 2.0, lo + span + gap / 2.0);
        if at >= cells_lo.min(area_at) - 1e-6 && at + len <= cells_hi.max(area_at + area_len) + 1e-6 {
            start = start.min(lo + span - min).max(lo);
        }
        (start, min)
    };
    let (x, w) = axis(tile.x, tile.w, area.x, area.w);
    let (y, h) = axis(tile.y, tile.h, area.y, area.h);
    Rect::new(x, y, w, h)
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
    /// view only moves when it has to. 0 for layouts without a strip.
    pub scroll: f64,
    /// Windows that are wholly covered by another tile (the ones monocle
    /// does not show, the tabs of a tabbed column behind the shown one):
    /// the model hides them.
    pub hidden: Vec<WindowId>,
    /// Windows drawn above the other tiled windows, bottom to top (a
    /// maximized window in a layout that gives it the whole area).
    pub raised: Vec<WindowId>,
}

/// The windows shown as tabs together (a tabbed column), and which one is
/// shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tabs {
    pub windows: Vec<WindowId>,
    pub active: usize,
}

/// A tiled window's place in its layout, as a restarted window manager
/// gets it back (the window's tag, `wire::make_tag`): which column (or
/// place in a list) and row, the column's own width and the window's share
/// of its height when they were set by hand, tabs, and which window and
/// row were active.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// The column, for list layouts the place in the order, from 0.
    pub column: usize,
    /// The row in the column, from the top.
    pub row: usize,
    /// The column's width, a fraction of the usable width, when it is its
    /// own (`None`: it follows the default width).
    pub width: Option<f64>,
    /// The window's share of its column's height relative to the others'.
    pub weight: f64,
    /// Its column shows its windows as tabs.
    pub tabbed: bool,
    /// The active window of its column (the tab shown).
    pub column_active: bool,
    /// The active window of the layout.
    pub active: bool,
}

impl Default for Placed {
    fn default() -> Self {
        Placed {
            column: 0,
            row: 0,
            width: None,
            weight: 1.0,
            tabbed: false,
            column_active: false,
            active: false,
        }
    }
}

/// What a layout says about itself for the shell (`state` on the socket).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LayoutInfo {
    /// Its name, as `set-layout` takes it.
    pub name: &'static str,
    /// The active window's place in the layout's order, from 0 (monocle
    /// shows the window `index + 1` of `count`); for columns, the active
    /// column's.
    pub index: Option<usize>,
    /// How many windows the layout holds (for columns: columns).
    pub count: usize,
    /// The main ratio (master area, first split).
    pub ratio: Option<f64>,
    /// How many windows the master area holds.
    pub masters: Option<usize>,
    pub orientation: Option<Orientation>,
    /// The active column shows its windows as tabs.
    pub tabbed: bool,
}

/// A tiled layout for one workspace.
pub trait Layout: fmt::Debug + Send {
    /// Its name, as `set-layout` and the shell's state name it.
    fn name(&self) -> &'static str;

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

    /// The size limits of the layout's windows (their size hints), before
    /// it arranges. Scrolling columns size each column and the rows in it
    /// within them; the other layouts keep their cells, where a window that
    /// cannot fit is centred or clipped (I-G2). Without a call, there are
    /// none.
    fn set_limits(&mut self, _limits: &dyn Fn(WindowId) -> Limits) {}

    /// The maximized windows: for columns, a column with one of them takes
    /// the full width while its own width is kept for later; the other
    /// layouts give such a window the whole area, above the rest.
    fn set_maximized(&mut self, _windows: &[WindowId]) {}

    /// The width of the window's column as a fraction of the usable width
    /// (for layouts with a ratio: the share across of the window's part):
    /// what a pointer resize starts from. Columns say the width shown when
    /// their windows' limits make it differ from the column's own.
    fn column_width(&self, _window: WindowId) -> Option<f64> {
        None
    }

    /// The window's share of its column's height (for layouts with a
    /// ratio: the share down of the window's part).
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

    /// The windows that move together with `window` when its group goes
    /// to another workspace (its column), top to bottom.
    fn group(&self, window: WindowId) -> Vec<WindowId> {
        vec![window]
    }

    /// The tabs `window` is shown among, if it is in a tabbed group.
    fn tabs(&self, _window: WindowId) -> Option<Tabs> {
        None
    }

    /// Before the model arranges: what it knows that a layout may use (the
    /// windows' facts, the scripts). Scripted layouts take it; the others
    /// need nothing.
    fn prepare(&mut self, _env: &Env<'_>) {}

    /// Where a window is in the layout, for a window manager that starts
    /// after this one. A list keeps only the order.
    fn placed(&self, window: WindowId) -> Option<Placed> {
        let windows = self.windows();
        let column = windows.iter().position(|&w| w == window)?;
        Some(Placed {
            column,
            active: self.active() == Some(window),
            column_active: true,
            ..Placed::default()
        })
    }

    /// Puts windows of the layout back where [`Layout::placed`] said they
    /// were, among each other; windows without a place keep theirs after
    /// them. Windows not in the layout are left out.
    fn restore(&mut self, placed: &[(WindowId, Placed)]) {
        let mut placed: Vec<(WindowId, Placed)> = placed.iter().copied().filter(|(w, _)| self.contains(*w)).collect();
        if placed.is_empty() {
            return;
        }
        placed.sort_by_key(|(w, p)| (p.column, p.row, *w));
        let before = self.active();
        for (w, _) in &placed {
            self.remove(*w);
        }
        for (i, (w, _)) in placed.iter().enumerate() {
            self.insert_at(*w, Insertion::At(i));
        }
        let active = placed.iter().find(|(_, p)| p.active).map(|(w, _)| *w);
        if let Some(active) = active.or(before) {
            self.set_active(active);
        }
    }

    /// The layout's own numbers as one word without spaces (a list
    /// layout's ratio, masters, turn), for a restarted window manager.
    fn shape(&self) -> Option<String> {
        None
    }

    /// Takes back what [`Layout::shape`] wrote.
    fn set_shape(&mut self, _saved: &str) {}

    /// The view was put at `scroll` from outside (a swipe let go of): what
    /// the layout remembered about where the view was (to go back to when
    /// a quick window closes, the side focus came from) no longer holds.
    fn scrolled(&mut self, _scroll: f64) {}

    /// Layouts on a strip: the scroll offsets the view may rest at for
    /// `area`; a swipe moves the strip freely between them and holds it
    /// back past them.
    fn scroll_range(&self, _area: Rect) -> Option<(f64, f64)> {
        None
    }

    /// Layouts on a strip: where a flick comes to rest. The strip was at
    /// scroll offset `from` when the swipe began, was let go of at `at`, and
    /// its speed would carry it to `to`; returns the offset it rests at and
    /// the window to focus there.
    fn flick(&self, _area: Rect, _from: f64, _at: f64, _to: f64) -> Option<(f64, WindowId)> {
        None
    }

    /// What the layout says about itself for the shell.
    fn info(&self) -> LayoutInfo {
        let windows = self.windows();
        LayoutInfo {
            name: self.name(),
            index: self.active().and_then(|a| windows.iter().position(|&w| w == a)),
            count: windows.len(),
            ..LayoutInfo::default()
        }
    }
}

/// What the model says about a tiled window to a layout that wants to
/// know (a scripted layout's `ctx.windows`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowFacts {
    pub identifier: Option<String>,
    pub app_id: Option<String>,
    pub title: Option<String>,
    /// Its outer box's smallest and largest size (0: no limit).
    pub min: Size,
    pub max: Size,
    /// It cannot be resized (minimum = maximum).
    pub fixed: bool,
    pub focused: bool,
    pub urgent: bool,
    /// The window rules mark it secret (`crate::rules::is_secret`): a
    /// plugin's layout is not told its title.
    pub secret: bool,
}

/// What [`Layout::prepare`] gets.
pub struct Env<'a> {
    pub facts: &'a dyn Fn(WindowId) -> Option<WindowFacts>,
    pub scripts: Option<&'a crate::script::Scripts>,
}

/// The names of the scripted layouts ever registered, kept for the run
/// (each a `&'static str`, as layout names are): a name stays valid for
/// `set-layout`, rules and settings while its script reloads or is off
/// (the layout then uses its fallback).
static SCRIPTED: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// The name as a `&'static str`, registered.
fn intern(name: &str) -> &'static str {
    let mut names = SCRIPTED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(n) = names.iter().find(|n| **n == name) {
        return n;
    }
    let n: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.push(n);
    n
}

/// The layouts metator has, by the names `set-layout` takes: scrolling
/// columns (scrolling mode's) and the tiling layouts (tiling mode's).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Kind {
    /// Scrolling columns on an endless strip: the layout of every workspace
    /// in scrolling mode, and of none in tiling mode.
    #[default]
    Columns,
    /// A master area beside a stack.
    MasterStack,
    /// One window shown at a time, the others behind it.
    Monocle,
    /// Rows and columns of equal cells.
    Grid,
    /// Each window takes a share of what is left, turning round inwards.
    Spiral,
    /// Like spiral, always splitting towards the bottom right.
    Dwindle,
    /// A layout a script defines (`metator.layout(name, ...)`).
    Script(&'static str),
}

impl Kind {
    /// Every built-in layout: scrolling columns, then the tiling ones.
    pub const ALL: [Kind; 6] = [
        Kind::Columns,
        Kind::MasterStack,
        Kind::Monocle,
        Kind::Grid,
        Kind::Spiral,
        Kind::Dwindle,
    ];

    /// The built-in layouts of tiling mode, in the order `next-layout` goes
    /// through them by default.
    pub const TILING: [Kind; 5] = [
        Kind::MasterStack,
        Kind::Monocle,
        Kind::Grid,
        Kind::Spiral,
        Kind::Dwindle,
    ];

    /// A layout of tiling mode: every one but scrolling columns (scripted
    /// ones too).
    pub fn is_tiling(self) -> bool {
        self != Kind::Columns
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Columns => "columns",
            Kind::MasterStack => "master-stack",
            Kind::Monocle => "monocle",
            Kind::Grid => "grid",
            Kind::Spiral => "spiral",
            Kind::Dwindle => "dwindle",
            Kind::Script(name) => name,
        }
    }

    /// A built-in layout or a scripted one registered so far.
    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::builtin(name).or_else(|| {
            let names = SCRIPTED.lock().unwrap_or_else(|p| p.into_inner());
            names.iter().find(|n| **n == name).map(|n| Kind::Script(n))
        })
    }

    /// A built-in layout by name.
    pub fn builtin(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }

    /// A scripted layout by name, whether a script defines it yet or not
    /// (a setting may name one before its script is loaded): registers the
    /// name. A built-in name gives the built-in layout.
    pub fn script(name: &str) -> Kind {
        Kind::builtin(name).unwrap_or_else(|| Kind::Script(intern(name)))
    }

    /// Every built-in name, for messages and the shell (the model adds the
    /// scripted ones that are there, `Model::layout_names`).
    pub fn names() -> Vec<&'static str> {
        Kind::ALL.iter().map(|k| k.name()).collect()
    }
}

/// A new, empty layout of a kind, with gaps, configured with `params`.
pub fn make(kind: Kind, params: &LayoutParams) -> Box<dyn Layout> {
    fn boxed<L: Layout + 'static>(inner: L, params: &LayoutParams) -> Box<dyn Layout> {
        let mut layout = Gaps::new(inner);
        layout.set_params(params);
        Box::new(layout)
    }
    match kind {
        Kind::Columns => boxed(Columns::new(), params),
        Kind::MasterStack => boxed(Ordered::new(master::MasterStack::default()), params),
        Kind::Monocle => boxed(Ordered::new(monocle::Monocle), params),
        Kind::Grid => boxed(Ordered::new(grid::Grid), params),
        Kind::Spiral => boxed(Ordered::new(spiral::Spiral::turning()), params),
        Kind::Dwindle => boxed(Ordered::new(spiral::Spiral::dwindle()), params),
        // A scripted layout applies the gaps itself (a script may ask to
        // place them on its own).
        Kind::Script(name) => Box::new(crate::script::layout::Scripted::new(name, params)),
    }
}

/// The layout every new workspace gets unless it says otherwise: scrolling
/// columns with gaps.
pub fn default_layout(params: &LayoutParams) -> Box<dyn Layout> {
    make(Kind::Columns, params)
}

/// Moves the windows of `from` into a new layout of another kind, in their
/// order, with the same active window.
pub fn convert(from: &dyn Layout, kind: Kind, params: &LayoutParams) -> Box<dyn Layout> {
    let mut to = make(kind, params);
    for window in from.windows() {
        to.insert(window);
    }
    if let Some(active) = from.active() {
        to.set_active(active);
    }
    to
}

/// Brings a layout that was put aside (a workspace's earlier layout, see
/// `Workspace::stash`) up to date with the windows the workspace's current
/// layout has, in `order`: windows that left are removed, windows that came
/// meanwhile are inserted after the window before them in the order (the
/// first after the layout's first), and `active` is made active. What the
/// layout kept about the windows still there (their columns, widths, tabs)
/// stays.
pub fn reconcile(to: &mut dyn Layout, order: &[WindowId], active: Option<WindowId>) {
    for window in to.windows() {
        if !order.contains(&window) {
            to.remove(window);
        }
    }
    let mut previous: Option<WindowId> = None;
    for &window in order {
        if !to.contains(window) {
            if let Some(before) = previous.or_else(|| to.windows().first().copied()) {
                to.set_active(before);
            }
            to.insert(window);
        }
        previous = Some(window);
    }
    if let Some(active) = active {
        to.set_active(active);
    }
}

/// The window whose tile lies nearest in `direction` from `window`'s tile:
/// its centre must lie in that direction; tiles that overlap the window's
/// across the direction come first, then the nearest along it, then across,
/// then the first in the layout's order.
pub fn neighbour_by_tiles(tiles: &[Tile], window: WindowId, direction: Direction) -> Option<WindowId> {
    let from = tiles.iter().find(|t| t.window == window)?.rect;
    let (fx, fy) = (from.x + from.w / 2.0, from.y + from.h / 2.0);
    let overlap = |a0: f64, a1: f64, b0: f64, b1: f64| a0.max(b0) < a1.min(b1) - 0.5;
    tiles
        .iter()
        .enumerate()
        .filter(|(_, t)| t.window != window)
        .filter_map(|(i, t)| {
            let r = t.rect;
            let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            let (along, across, beside) = match direction {
                Direction::Left => (
                    fx - cx,
                    (cy - fy).abs(),
                    overlap(r.y, r.y + r.h, from.y, from.y + from.h),
                ),
                Direction::Right => (
                    cx - fx,
                    (cy - fy).abs(),
                    overlap(r.y, r.y + r.h, from.y, from.y + from.h),
                ),
                Direction::Up => (
                    fy - cy,
                    (cx - fx).abs(),
                    overlap(r.x, r.x + r.w, from.x, from.x + from.w),
                ),
                Direction::Down => (
                    cy - fy,
                    (cx - fx).abs(),
                    overlap(r.x, r.x + r.w, from.x, from.x + from.w),
                ),
            };
            (along > 0.5).then_some((!beside, along, across, i, t.window))
        })
        .min_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.total_cmp(&b.2))
                .then(a.3.cmp(&b.3))
        })
        .map(|(.., w)| w)
}
