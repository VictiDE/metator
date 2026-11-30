//! The overview's state and its grid, as plain data.
//!
//! The overview shows the live windows themselves: metator gives each
//! window of the shown workspace a position and a scale on a grid (the
//! compositor animates them there and back) and draws only what is around
//! them on two shell surfaces: a backdrop below every window and, above
//! them, the labels, the selection and the workspace strip. The overlay
//! takes the pointer and the keyboard, so the windows get no input while it
//! is open.
//!
//! A press on a window picks it when the button comes up where it went
//! down; dragged further than [`DRAG_THRESHOLD`] the window follows the
//! pointer, and dropped on a workspace of the strip it moves there
//! ([`Outcome::MoveTo`]; anywhere else it goes back to its cell). A middle
//! click or Delete closes a window ([`Outcome::Close`]). Typing filters
//! the windows by title and app id ([`Overview::text`], the text scaena
//! made for the key with the compositor's keymap: dead keys and Compose
//! compose); Backspace takes a character back, Escape clears the
//! filter before it leaves.
//!
//! Opened for a program (the shell's dock: `action overview --app ID`),
//! it shows that program's windows ([`Overview::apps`]) from every
//! workspace of its output instead of the shown workspace's; typing then
//! narrows those by title, and a pick shows the window's workspace.
//!
//! Everything here is in global logical pixels, outer boxes (frames
//! included).

use super::keys::Key;
use super::sizes::OverviewSizes;
use crate::geom::{IRect, PointF, Size};
use crate::model::WindowId;

/// At most this many windows are laid out; the rest stay hidden while the
/// overview is open.
pub const MAX_WINDOWS: usize = 24;
/// At most this many workspaces are shown in the strip.
pub const MAX_WORKSPACES: usize = 10;

/// How far a window is dragged before it follows the pointer.
pub const DRAG_THRESHOLD: f64 = 8.0;

/// Whether a window's title or app id has the filter in it (ignoring case).
pub fn matches(filter: &str, title: &str, app_id: &str) -> bool {
    let f = filter.trim().to_lowercase();
    f.is_empty() || title.to_lowercase().contains(&f) || app_id.to_lowercase().contains(&f)
}

/// Whether a window of this app id is one of the programs the overview
/// was opened for (any, when it was opened for none). App ids are
/// compared exactly, as the shell reads them in `windows[].app_id`.
pub fn of_apps(apps: &[String], app_id: Option<&str>) -> bool {
    apps.is_empty() || app_id.is_some_and(|a| apps.iter().any(|x| x == a))
}

/// The sizes of the overview's layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// Space around the grid.
    pub margin: i32,
    /// Space between cells.
    pub gap: i32,
    /// Height of a window's label under it.
    pub label: i32,
    /// Height of the workspace strip, above the grid.
    pub strip: i32,
    /// Size of one workspace in the strip.
    pub pill: Size,
}

impl Metrics {
    /// The metrics for the user's font size in points, with the sizes
    /// metator knows when the scene does not say.
    pub fn new(font_size: f64) -> Metrics {
        Metrics::with(&OverviewSizes::default(), font_size)
    }

    /// The metrics with the overview scene's sizes (at 11 pt), grown with
    /// the font.
    pub fn with(s: &OverviewSizes, font_size: f64) -> Metrics {
        let ui = super::sizes::ui(font_size);
        let px = |v: f64| (v * ui).round() as i32;
        Metrics {
            margin: s.margin.round() as i32,
            gap: s.gap.round() as i32,
            label: px(s.label),
            strip: px(s.strip),
            pill: Size::new(px(s.pill_w), px(s.pill_h)),
        }
    }
}

impl Default for Metrics {
    fn default() -> Metrics {
        Metrics::new(11.0)
    }
}

/// A window to lay out: its outer box size.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub window: WindowId,
    pub size: Size,
}

/// Where one window goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    pub window: WindowId,
    /// Its outer box on screen, scaled.
    pub rect: IRect,
    /// The scale it is drawn at.
    pub scale: f64,
    /// Where its label goes.
    pub label: IRect,
}

/// The whole layout on one output.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Grid {
    pub cells: Vec<Cell>,
    pub columns: usize,
    /// The workspaces of the output, left to right.
    pub strip: Vec<IRect>,
}

/// Lays out windows on an output (`area` is the usable area) with
/// `workspaces` in the strip. The number of columns is the one that shows
/// the windows largest; no window is drawn larger than it is.
pub fn layout(area: IRect, items: &[Item], workspaces: usize, m: &Metrics) -> Grid {
    let shown = workspaces.min(MAX_WORKSPACES);
    let strip_w = shown as i32 * m.pill.w + (shown as i32 - 1).max(0) * 8;
    let strip_x = area.x + (area.w - strip_w) / 2;
    let strip_y = area.y + (m.strip - m.pill.h) / 2;
    let strip = (0..shown)
        .map(|i| IRect::new(strip_x + i as i32 * (m.pill.w + 8), strip_y, m.pill.w, m.pill.h))
        .collect();

    let items = &items[..items.len().min(MAX_WINDOWS)];
    let n = items.len();
    if n == 0 {
        return Grid {
            cells: Vec::new(),
            columns: 0,
            strip,
        };
    }
    let grid = IRect::new(
        area.x + m.margin,
        area.y + m.strip + m.margin / 2,
        (area.w - 2 * m.margin).max(1),
        (area.h - m.strip - m.margin * 3 / 2).max(1),
    );
    let fit = |columns: usize| -> (f64, Vec<f64>) {
        let rows = n.div_ceil(columns);
        let cw = (f64::from(grid.w) - f64::from(m.gap) * (columns as f64 - 1.0)) / columns as f64;
        let ch = (f64::from(grid.h) - f64::from(m.gap) * (rows as f64 - 1.0)) / rows as f64 - f64::from(m.label);
        let scales: Vec<f64> = items
            .iter()
            .map(|it| {
                let (w, h) = (f64::from(it.size.w.max(1)), f64::from(it.size.h.max(1)));
                (cw / w).min(ch / h).clamp(0.01, 1.0)
            })
            .collect();
        let shown: f64 = items
            .iter()
            .zip(&scales)
            .map(|(it, s)| f64::from(it.size.w.max(1)) * f64::from(it.size.h.max(1)) * s * s)
            .sum();
        (shown, scales)
    };
    let columns = (1..=n)
        .max_by(|&a, &b| {
            fit(a)
                .0
                .partial_cmp(&fit(b).0)
                .unwrap_or(std::cmp::Ordering::Equal)
                // Fewer columns win a tie.
                .then(b.cmp(&a))
        })
        .unwrap_or(1);
    let (_, scales) = fit(columns);
    let rows = n.div_ceil(columns);
    let cw = (f64::from(grid.w) - f64::from(m.gap) * (columns as f64 - 1.0)) / columns as f64;
    let ch = (f64::from(grid.h) - f64::from(m.gap) * (rows as f64 - 1.0)) / rows as f64;
    let cells = items
        .iter()
        .zip(scales)
        .enumerate()
        .map(|(i, (it, scale))| {
            let (row, col) = (i / columns, i % columns);
            // The last row is centred when it is not full.
            let in_row = if row == rows - 1 { n - row * columns } else { columns };
            let shift = (columns - in_row) as f64 * (cw + f64::from(m.gap)) / 2.0;
            let x0 = f64::from(grid.x) + shift + col as f64 * (cw + f64::from(m.gap));
            let y0 = f64::from(grid.y) + row as f64 * (ch + f64::from(m.gap));
            let w = f64::from(it.size.w.max(1)) * scale;
            let h = f64::from(it.size.h.max(1)) * scale;
            let x = x0 + (cw - w) / 2.0;
            let y = y0 + (ch - f64::from(m.label) - h) / 2.0;
            let rect = IRect::new(x.round() as i32, y.round() as i32, w.round() as i32, h.round() as i32);
            let label = IRect::new(x0.round() as i32, rect.bottom() + 6, cw.round() as i32, m.label - 6);
            Cell {
                window: it.window,
                rect,
                scale,
                label,
            }
        })
        .collect();
    Grid { cells, columns, strip }
}

/// What a step of the overview asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    None,
    /// The selection or the pointer's place changed: redraw.
    Changed,
    /// Leave and focus this window.
    Pick(WindowId),
    /// Leave; nothing else changes.
    Leave,
    /// Show this workspace of the output (from 0) and stay.
    Workspace(usize),
    /// Move this window to workspace (from 0) of the output and stay.
    MoveTo(WindowId, usize),
    /// Ask this window to close.
    Close(WindowId),
}

/// A press on a window, and where the pointer took it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    pub window: WindowId,
    pub from: PointF,
    pub at: PointF,
    /// Past the threshold: the window follows the pointer.
    pub moving: bool,
    /// The workspace of the strip under the pointer.
    pub over: Option<usize>,
}

impl Drag {
    /// How far the window is moved from its cell.
    pub fn offset(&self) -> (f64, f64) {
        if self.moving {
            (self.at.x - self.from.x, self.at.y - self.from.y)
        } else {
            (0.0, 0.0)
        }
    }
}

/// The overview while it is open on one output.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Overview {
    pub open: bool,
    pub grid: Grid,
    pub selected: usize,
    pub hovered: Option<usize>,
    /// What was typed: only windows whose title or app id has it are laid
    /// out.
    pub filter: String,
    pub drag: Option<Drag>,
    /// Opened for these programs (app ids): only their windows, from every
    /// workspace of the output. Empty: the shown workspace's windows.
    pub apps: Vec<String>,
    /// The programs' name, shown while [`Overview::apps`] has any.
    pub label: String,
}

impl Overview {
    /// Opens it, with the focused window (if it is laid out) selected.
    pub fn open(&mut self, grid: Grid, focus: Option<WindowId>) {
        self.selected = focus
            .and_then(|f| grid.cells.iter().position(|c| c.window == f))
            .unwrap_or(0);
        self.grid = grid;
        self.hovered = None;
        self.open = true;
    }

    /// A new grid while open (windows came or went, another workspace):
    /// the selection stays on the same window if it is still there.
    pub fn relayout(&mut self, grid: Grid) {
        let chosen = self.grid.cells.get(self.selected).map(|c| c.window);
        self.selected = chosen
            .and_then(|w| grid.cells.iter().position(|c| c.window == w))
            .unwrap_or(0)
            .min(grid.cells.len().saturating_sub(1));
        self.grid = grid;
        self.hovered = None;
    }

    pub fn close(&mut self) {
        *self = Overview::default();
    }

    pub fn selected_window(&self) -> Option<WindowId> {
        self.grid.cells.get(self.selected).map(|c| c.window)
    }

    /// Whether a key acts as itself now: digits and Space are text while
    /// something is typed.
    pub fn takes(&self, key: Key) -> bool {
        !(matches!(key, Key::Digit(_) | Key::Space) && !self.filter.is_empty())
    }

    /// Text typed: added to the filter.
    pub fn text(&mut self, text: &str) -> Outcome {
        let printable: String = text.chars().filter(|c| !c.is_control()).collect();
        if !self.open || printable.is_empty() {
            return Outcome::None;
        }
        self.filter.push_str(&printable);
        Outcome::Changed
    }

    pub fn key(&mut self, key: Key) -> Outcome {
        if !self.open {
            return Outcome::None;
        }
        let n = self.grid.cells.len();
        let c = self.grid.columns.max(1);
        let to = match key {
            Key::Escape if !self.filter.is_empty() => {
                self.filter.clear();
                return Outcome::Changed;
            }
            Key::Escape => return Outcome::Leave,
            Key::Backspace => {
                return if self.filter.pop().is_some() {
                    Outcome::Changed
                } else {
                    Outcome::None
                };
            }
            Key::Delete => return self.selected_window().map_or(Outcome::None, Outcome::Close),
            Key::Return | Key::Space => {
                return self.selected_window().map_or(Outcome::Leave, Outcome::Pick);
            }
            Key::Digit(d) if d >= 1 => return Outcome::Workspace(usize::from(d) - 1),
            Key::Digit(_) => return Outcome::None,
            _ if n == 0 => return Outcome::None,
            Key::Left => self.selected.saturating_sub(1),
            Key::Right | Key::Tab => (self.selected + 1).min(n - 1),
            Key::Up if self.selected >= c => self.selected - c,
            Key::Up => self.selected,
            Key::Down => (self.selected + c).min(n - 1),
            Key::Home => 0,
            Key::End => n - 1,
        };
        if to == self.selected {
            return Outcome::None;
        }
        self.selected = to;
        Outcome::Changed
    }

    /// What is at a point: a window's cell (with its label) or a workspace.
    fn at(&self, p: PointF) -> Option<Target> {
        if let Some(i) = self
            .grid
            .cells
            .iter()
            .position(|c| c.rect.contains(p) || c.label.contains(p))
        {
            return Some(Target::Window(i));
        }
        self.grid
            .strip
            .iter()
            .position(|r| r.contains(p))
            .map(Target::Workspace)
    }

    pub fn pointer(&mut self, p: PointF) -> Outcome {
        if !self.open {
            return Outcome::None;
        }
        if let Some(drag) = self.drag.as_mut() {
            drag.at = p;
            let (dx, dy) = (p.x - drag.from.x, p.y - drag.from.y);
            if !drag.moving && dx.hypot(dy) < DRAG_THRESHOLD {
                return Outcome::None;
            }
            drag.moving = true;
            drag.over = self.grid.strip.iter().position(|r| r.contains(p));
            return Outcome::Changed;
        }
        let hovered = match self.at(p) {
            Some(Target::Window(i)) => Some(i),
            _ => None,
        };
        if hovered == self.hovered {
            return Outcome::None;
        }
        self.hovered = hovered;
        if let Some(i) = hovered {
            self.selected = i;
        }
        Outcome::Changed
    }

    /// A press: on a window, it may be picked or dragged (decided when
    /// the button comes up); a workspace is shown; anywhere else leaves.
    pub fn press(&mut self, p: PointF) -> Outcome {
        if !self.open {
            return Outcome::None;
        }
        match self.at(p) {
            Some(Target::Window(i)) => {
                self.selected = i;
                self.drag = Some(Drag {
                    window: self.grid.cells[i].window,
                    from: p,
                    at: p,
                    moving: false,
                    over: None,
                });
                Outcome::Changed
            }
            Some(Target::Workspace(k)) => Outcome::Workspace(k),
            None => Outcome::Leave,
        }
    }

    /// The button came up: a window not dragged is picked; one dropped on
    /// a workspace of the strip moves there; one dropped elsewhere goes
    /// back.
    pub fn release(&mut self, p: PointF) -> Outcome {
        let Some(mut drag) = self.drag.take() else {
            return Outcome::None;
        };
        drag.at = p;
        if !drag.moving {
            return Outcome::Pick(drag.window);
        }
        match self.grid.strip.iter().position(|r| r.contains(p)) {
            Some(k) => Outcome::MoveTo(drag.window, k),
            None => Outcome::Changed,
        }
    }

    /// A middle click: the window under it closes.
    pub fn close_at(&mut self, p: PointF) -> Outcome {
        match self.at(p) {
            Some(Target::Window(i)) if self.open => Outcome::Close(self.grid.cells[i].window),
            _ => Outcome::None,
        }
    }
}

enum Target {
    Window(usize),
    Workspace(usize),
}
