//! Hot corners: the pointer resting in a corner of a monitor runs an action
//! (`[hot_corners]` of `metator.toml`).
//!
//! Plain data, no Wayland: the connection gives it the outputs, what the
//! compositor says of the pointer and the time, and asks it what to
//! declare, when to wake and what to run (`wire.rs`).
//!
//! **How the pointer reaches it.** metator declares each corner's square to
//! limen (`limen_seat_v1.set_pointer_regions`, capability `pointer_regions`),
//! and limen says which one the pointer is in, and what holds it there,
//! only when that changes (`pointer_region`), each change starting an
//! update. Motion elsewhere, or inside a corner, never wakes metator; with
//! no corner configured nothing is declared. The dwell is metator's own
//! timer: from the update that says the pointer came into a corner to the
//! corner's delay later, when the main loop asks for an update
//! ([`Corners::due`]) and the update runs the action ([`Corners::poll`]).
//!
//! **When a corner runs** (each pinned in `tests/model/corners.rs`):
//!
//! - once per entry: the pointer comes into the corner and rests there for
//!   the delay; it runs once, then not again until the pointer has left the
//!   corner and come back;
//! - never while something holds the pointer: a button held or a pointer
//!   operation (limen's `buttons`, and the model's grab: a move or resize),
//!   a popup grab or an overlay surface under the pointer (`grab`), a
//!   locked or confined pointer (`constraint`), the lock (`locked`, and
//!   `session_locked`), metator's switcher or window menu open. Anything of
//!   these during the dwell spends the entry: letting go of a drag in a
//!   corner, or unlocking with the pointer in one, runs nothing;
//! - never while a fullscreen window covers the corner's output, unless the
//!   entry says `in_fullscreen = true`;
//! - **inner corners**: where another monitor continues past the corner (two
//!   monitors side by side: the top-right corner of the left one touches the
//!   top-left corner of the right one), the corner is one the pointer passes
//!   through when it crosses between them near the top or bottom, so it is
//!   not declared at all unless the entry says `inner = true`. With it, the
//!   corner's square is cut to the last pixel before the other monitor on
//!   each side that has one (a column one pixel wide at the shared edge, as
//!   tall as `size` at the top or bottom, which the pointer cannot be pushed
//!   past: it can only stop there), and the delay applies as everywhere. A
//!   pointer that crosses between the monitors passes the column within a
//!   frame or two, far below any delay; only a pointer stopped on that pixel
//!   column runs it. Outer corners (nothing beyond either edge) are the
//!   ones the pointer is pushed into: the layout's edge holds it there.
//!
//! An entry for one output (`on_output`) takes that output's corner before
//! an entry for every output.

use std::time::{Duration, Instant};

use serde::Serialize;
use victi_config::{Action, Corner, HotCorner, HotCornersConfig};

use crate::geom::IRect;

/// What holds the pointer, as limen says it (`pointer_region_block`).
pub mod block {
    pub const BUTTONS: u32 = 1;
    pub const GRAB: u32 = 2;
    pub const CONSTRAINT: u32 = 4;
    pub const LOCKED: u32 = 8;
}

/// One corner of one output, as declared to the compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    /// The output's key (its connector name).
    pub output: String,
    pub corner: Corner,
    /// Global logical pixels.
    pub rect: IRect,
    /// Another output continues past it (see the module).
    pub inner: bool,
    /// The configured entry (index into `[[hot_corners.corner]]`).
    pub entry: usize,
}

/// The pointer in a corner.
#[derive(Debug, Clone, PartialEq, Eq)]
struct At {
    output: String,
    corner: Corner,
    /// When it came in.
    since: Instant,
    /// This entry ran, or something held the pointer during it: nothing
    /// more until the pointer leaves.
    spent: bool,
    /// What limen says holds the pointer there now.
    block: u32,
}

/// What else keeps a corner from running, as the window manager knows it at
/// the moment it would run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blocks {
    /// The session is locked.
    pub locked: bool,
    /// The pointer moves or resizes a window (the model's grab).
    pub grab: bool,
    /// The switcher or the window menu is open.
    pub overlay: bool,
    /// The outputs a fullscreen window covers, by key.
    pub fullscreen: Vec<String>,
}

impl Blocks {
    /// What the model keeps from running (a pointer operation, the outputs
    /// a fullscreen window covers: `Model::covers_output`), with the lock
    /// and metator's switcher or window menu as the connection knows them.
    pub fn of(model: &crate::model::Model, locked: bool, overlay: bool) -> Blocks {
        let fullscreen = model
            .outputs()
            .iter()
            .filter(|o| {
                o.active_workspace()
                    .is_some_and(|ws| ws.windows.iter().any(|&w| model.covers_output(w)))
            })
            .map(|o| o.key.clone())
            .collect();
        Blocks {
            locked,
            grab: model.grab().is_some(),
            overlay,
            fullscreen,
        }
    }

    /// Why `region` (of `entry`) may not run now, if anything keeps it.
    pub fn why(&self, region: &Region, entry: &HotCorner) -> Option<&'static str> {
        if self.locked {
            Some("the session is locked")
        } else if self.grab {
            Some("a window is being moved or resized")
        } else if self.overlay {
            Some("the switcher or the window menu is open")
        } else if !entry.in_fullscreen && self.fullscreen.contains(&region.output) {
            Some("a fullscreen window covers the output")
        } else {
            None
        }
    }
}

/// A corner that ran.
#[derive(Debug, Clone, PartialEq)]
pub struct Fired {
    pub output: String,
    pub corner: Corner,
    pub action: Action,
}

/// The hot corners of every output.
#[derive(Debug, Clone)]
pub struct Corners {
    config: HotCornersConfig,
    outputs: Vec<(String, IRect)>,
    /// The corners as they should be declared now.
    regions: Vec<Region>,
    /// The corners as last declared: what `pointer_region` numbers.
    declared: Vec<Region>,
    /// Something was declared (an empty list counts once).
    declared_once: bool,
    /// The compositor has `pointer_regions`.
    available: bool,
    at: Option<At>,
    /// An update was asked for the dwell's end and has not run yet.
    asked: bool,
    fired: u64,
    last: Option<Fired>,
    /// Where the compositor last said the pointer is.
    pointer: Option<(f64, f64)>,
    /// Where it was when corners were first declared (or the first place
    /// said after, if none was said before), until the first report after
    /// that: a corner the pointer is found in without having moved since
    /// (or with no place said at all, as after a restart of metator) was
    /// not entered but was there already (limen starts the pointer at the
    /// layout's top-left corner, where the overview's corner is by
    /// default), and does not run.
    pointer_at_declare: Option<Option<(f64, f64)>>,
    /// Corners were declared at least once (not an empty list).
    corners_declared: bool,
}

impl Default for Corners {
    fn default() -> Self {
        Corners::new(HotCornersConfig::default())
    }
}

impl Corners {
    pub fn new(config: HotCornersConfig) -> Corners {
        Corners {
            config,
            outputs: Vec::new(),
            regions: Vec::new(),
            declared: Vec::new(),
            declared_once: false,
            available: false,
            at: None,
            asked: false,
            fired: 0,
            last: None,
            pointer: None,
            pointer_at_declare: None,
            corners_declared: false,
        }
    }

    /// Whether the compositor can report regions (`pointer_regions`).
    pub fn set_available(&mut self, available: bool) {
        self.available = available;
    }

    pub fn available(&self) -> bool {
        self.available
    }

    pub fn config(&self) -> &HotCornersConfig {
        &self.config
    }

    /// A new `[hot_corners]`.
    pub fn set_config(&mut self, config: HotCornersConfig) {
        if config != self.config {
            self.config = config;
            self.regions = regions(&self.config, &self.outputs);
        }
    }

    /// The outputs, by key, with their whole geometry.
    pub fn set_outputs(&mut self, outputs: Vec<(String, IRect)>) {
        if outputs != self.outputs {
            self.outputs = outputs;
            self.regions = regions(&self.config, &self.outputs);
        }
    }

    /// The corners as they should be declared now.
    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// The rectangles to declare, if they differ from what was declared
    /// (nothing before the compositor said it can, and nothing while no
    /// corner was ever declared and none is wanted).
    pub fn to_declare(&self) -> Option<Vec<IRect>> {
        if !self.available {
            return None;
        }
        let same = self.declared.len() == self.regions.len()
            && self.declared.iter().zip(&self.regions).all(|(a, b)| a.rect == b.rect);
        if same && (self.declared_once || self.regions.is_empty()) {
            return None;
        }
        Some(self.regions.iter().map(|r| r.rect).collect())
    }

    /// The regions were declared (`to_declare` was sent). The pointer
    /// counts as in none of them until the compositor says otherwise; a
    /// corner it is still in keeps its entry (its time and whether it ran),
    /// as the next report finds it.
    pub fn declared(&mut self) {
        if !self.regions.is_empty() && !self.corners_declared {
            self.pointer_at_declare = Some(self.pointer);
            self.corners_declared = true;
        }
        self.declared = self.regions.clone();
        self.declared_once = true;
    }

    /// The compositor said where the pointer is (`pointer_position`, sent
    /// before the region it is in).
    pub fn pointer_at(&mut self, x: f64, y: f64) {
        self.pointer = Some((x, y));
        // Not known yet when the corners were declared: the first place
        // the compositor gives is where it started.
        if self.pointer_at_declare == Some(None) {
            self.pointer_at_declare = Some(self.pointer);
        }
    }

    /// The four int32 of each rectangle, as `set_pointer_regions` takes
    /// them.
    pub fn wire(rects: &[IRect]) -> Vec<u8> {
        rects
            .iter()
            .flat_map(|r| [r.x, r.y, r.w, r.h])
            .flat_map(i32::to_ne_bytes)
            .collect()
    }

    /// limen says the pointer is in declared region `region` (from 1; 0:
    /// none), held by `block`, at `now`.
    pub fn report(&mut self, region: u32, block: u32, now: Instant) {
        let found = region
            .checked_sub(1)
            .and_then(|i| self.declared.get(i as usize))
            .map(|r| (r.output.clone(), r.corner));
        let Some((output, corner)) = found else {
            self.at = None;
            self.pointer_at_declare = None;
            return;
        };
        let same = self
            .at
            .as_ref()
            .is_some_and(|at| at.output == output && at.corner == corner);
        if let Some(at) = self.at.as_mut().filter(|_| same) {
            at.block = block;
            if block != 0 {
                at.spent = true;
            }
        } else {
            self.at = Some(At {
                output,
                corner,
                since: now,
                spent: block != 0 || self.pointer_at_declare.take().is_some_and(|p| p == self.pointer),
                block,
            });
        }
    }

    /// The pointer left every corner as far as metator can tell (the seat
    /// went away, the compositor cannot report).
    pub fn left(&mut self) {
        self.at = None;
    }

    /// The configured entry of the corner the pointer is in, with its
    /// region, as the configuration is now (a corner a reload removed is
    /// none).
    fn current(&self) -> Option<(&Region, &HotCorner)> {
        let at = self.at.as_ref()?;
        let region = self
            .regions
            .iter()
            .find(|r| r.output == at.output && r.corner == at.corner)?;
        let entry = self.config.corners.get(region.entry)?;
        Some((region, entry))
    }

    /// When the corner the pointer rests in is due to run, if it is: no
    /// earlier than the update that told metator it came in, its delay
    /// later. `None` once an update was asked for it ([`Self::asked`]).
    pub fn due(&self) -> Option<Instant> {
        if self.asked {
            return None;
        }
        self.due_at()
    }

    /// When the corner the pointer rests in is due to run, asked for or not.
    fn due_at(&self) -> Option<Instant> {
        if !self.config.enabled {
            return None;
        }
        let at = self.at.as_ref().filter(|at| !at.spent && at.block == 0)?;
        let (_, entry) = self.current()?;
        Some(at.since + Duration::from_millis(u64::from(self.config.delay_of(entry))))
    }

    /// An update was asked for the dwell's end (the main loop asks once).
    pub fn ask(&mut self) {
        self.asked = true;
    }

    /// An update ran without anything to run: the next dwell's end is
    /// asked for again.
    pub fn unask(&mut self) {
        self.asked = false;
    }

    /// Whether a corner is due to run at `now` (an update runs it).
    pub fn ready(&self, now: Instant) -> bool {
        self.due_at().is_some_and(|at| at <= now)
    }

    /// In an update at `now`: the corner whose dwell ended runs, once, if
    /// nothing keeps it (else its entry is spent all the same).
    pub fn poll(&mut self, now: Instant, blocks: &Blocks) -> Option<Fired> {
        self.asked = false;
        let due = self.due_at()?;
        if due > now {
            return None;
        }
        let (region, entry) = self.current()?;
        let why = blocks.why(region, entry);
        let fired = Fired {
            output: region.output.clone(),
            corner: region.corner,
            action: entry.action.clone(),
        };
        if let Some(at) = &mut self.at {
            at.spent = true;
        }
        match why {
            Some(why) => {
                tracing::debug!(
                    "hot corner {} of {}: not run, {why}",
                    victi_config::corner_name(fired.corner),
                    fired.output
                );
                None
            }
            None => {
                tracing::debug!(
                    "hot corner {} of {}: {}",
                    victi_config::corner_name(fired.corner),
                    fired.output,
                    crate::bindings::actions::name(&fired.action)
                );
                self.fired += 1;
                self.last = Some(fired.clone());
                Some(fired)
            }
        }
    }

    /// Runs the corner of `output` (a key) named `corner` now, whatever the
    /// pointer does (the socket's `corner trigger`, for tests), if it is
    /// configured and nothing in `blocks` keeps it.
    pub fn trigger(&mut self, output: &str, corner: Corner, blocks: &Blocks) -> Result<Fired, String> {
        if !self.config.enabled {
            return Err("hot corners are off ([hot_corners] enabled = false)".into());
        }
        let Some(region) = self.regions.iter().find(|r| r.output == output && r.corner == corner) else {
            return Err(format!("no {} corner on {output}", victi_config::corner_name(corner)));
        };
        let entry = &self.config.corners[region.entry];
        if let Some(why) = blocks.why(region, entry) {
            return Err(format!("not run: {why}"));
        }
        let fired = Fired {
            output: region.output.clone(),
            corner,
            action: entry.action.clone(),
        };
        self.fired += 1;
        self.last = Some(fired.clone());
        Ok(fired)
    }

    /// How many corners ran since metator started.
    pub fn fired(&self) -> u64 {
        self.fired
    }

    /// What the shell's socket says of them.
    pub fn state(&self) -> CornersState {
        let name = |c: Corner| victi_config::corner_name(c);
        CornersState {
            enabled: self.config.enabled,
            available: self.available,
            regions: self
                .regions
                .iter()
                .filter_map(|r| {
                    let entry = self.config.corners.get(r.entry)?;
                    Some(RegionState {
                        output: r.output.clone(),
                        corner: name(r.corner),
                        rect: [r.rect.x, r.rect.y, r.rect.w, r.rect.h],
                        inner: r.inner,
                        action: crate::bindings::actions::name(&entry.action),
                        delay: self.config.delay_of(entry),
                        in_fullscreen: entry.in_fullscreen,
                    })
                })
                .collect(),
            pointer: self.at.as_ref().map(|at| PointerState {
                output: at.output.clone(),
                corner: name(at.corner),
                block: at.block,
                spent: at.spent,
            }),
            fired: self.fired,
            last: self.last.as_ref().map(|f| LastState {
                output: f.output.clone(),
                corner: name(f.corner),
                action: crate::bindings::actions::name(&f.action),
            }),
        }
    }
}

/// `corners` of the shell's socket's state.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct CornersState {
    /// `[hot_corners] enabled`.
    pub enabled: bool,
    /// The compositor can report them (capability `pointer_regions`).
    pub available: bool,
    /// The corners declared, output by output.
    pub regions: Vec<RegionState>,
    /// The corner the pointer is in, if any.
    pub pointer: Option<PointerState>,
    /// How many corners ran since metator started.
    pub fired: u64,
    /// The last that ran.
    pub last: Option<LastState>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RegionState {
    pub output: String,
    pub corner: &'static str,
    pub rect: [i32; 4],
    pub inner: bool,
    pub action: &'static str,
    pub delay: u32,
    pub in_fullscreen: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PointerState {
    pub output: String,
    pub corner: &'static str,
    /// What limen says holds the pointer (`pointer_region_block` bits).
    pub block: u32,
    /// It ran, or something held the pointer: not again until it leaves.
    pub spent: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LastState {
    pub output: String,
    pub corner: &'static str,
    pub action: &'static str,
}

/// The four corners, in the order they are declared.
pub const CORNERS: [Corner; 4] = [
    Corner::TopLeft,
    Corner::TopRight,
    Corner::BottomLeft,
    Corner::BottomRight,
];

/// Whether `rect` holds the pixel at (`x`, `y`).
fn holds(rect: &IRect, x: i32, y: i32) -> bool {
    x >= rect.x
        && y >= rect.y
        && i64::from(x) < i64::from(rect.x) + i64::from(rect.w)
        && i64::from(y) < i64::from(rect.y) + i64::from(rect.h)
}

/// Where the corners of every output are, as `config` asks for them.
pub fn regions(config: &HotCornersConfig, outputs: &[(String, IRect)]) -> Vec<Region> {
    let mut out = Vec::new();
    if !config.enabled || config.corners.is_empty() {
        return out;
    }
    for (index, (name, geometry)) in outputs.iter().enumerate() {
        if geometry.w <= 0 || geometry.h <= 0 {
            continue;
        }
        let others: Vec<&IRect> = outputs
            .iter()
            .enumerate()
            .filter(|(i, (_, g))| *i != index && g.w > 0 && g.h > 0)
            .map(|(_, (_, g))| g)
            .collect();
        for corner in CORNERS {
            // This output's own entry first, then one for every output.
            let entry = config
                .corners
                .iter()
                .position(|c| c.corner == corner && c.on_output.as_deref() == Some(name.as_str()))
                .or_else(|| {
                    config
                        .corners
                        .iter()
                        .position(|c| c.corner == corner && c.on_output.is_none())
                });
            let Some(entry) = entry else {
                continue;
            };
            if let Some((rect, inner)) = corner_rect(geometry, corner, config.size, &others) {
                if inner && !config.corners[entry].inner {
                    continue;
                }
                out.push(Region {
                    output: name.clone(),
                    corner,
                    rect,
                    inner,
                    entry,
                });
            }
        }
    }
    out
}

/// The square of `corner` of an output at `geometry`, `size` pixels a side
/// (less on an output smaller than that), and whether another output
/// continues past it; for such an inner corner, the square cut to the last
/// pixel before the other output on each side that has one.
pub fn corner_rect(geometry: &IRect, corner: Corner, size: u32, others: &[&IRect]) -> Option<(IRect, bool)> {
    let size = i32::try_from(size).unwrap_or(i32::MAX).max(1);
    let (w, h) = (size.min(geometry.w), size.min(geometry.h));
    if w <= 0 || h <= 0 {
        return None;
    }
    let left = matches!(corner, Corner::TopLeft | Corner::BottomLeft);
    let top = matches!(corner, Corner::TopLeft | Corner::TopRight);
    let right_edge = geometry.x + geometry.w; // one past the last column
    let bottom_edge = geometry.y + geometry.h;
    // The corner's own pixel, and the step away from the output on each axis.
    let (cx, dx) = if left { (geometry.x, -1) } else { (right_edge - 1, 1) };
    let (cy, dy) = if top { (geometry.y, -1) } else { (bottom_edge - 1, 1) };
    // The square's columns and rows.
    let xs = if left {
        geometry.x..geometry.x + w
    } else {
        right_edge - w..right_edge
    };
    let ys = if top {
        geometry.y..geometry.y + h
    } else {
        bottom_edge - h..bottom_edge
    };
    let beyond = |x: i32, y: i32| others.iter().any(|o| holds(o, x, y));
    // Another output beside the square (past its outer column), above or
    // below it (past its outer row), or past its corner pixel diagonally.
    let sideways = ys.clone().any(|y| beyond(cx + dx, y));
    let upright = xs.clone().any(|x| beyond(x, cy + dy));
    let diagonal = beyond(cx + dx, cy + dy);
    let inner = sideways || upright || diagonal;
    let mut rect = IRect::new(xs.start, ys.start, w, h);
    if sideways || (diagonal && !upright) {
        rect.x = cx;
        rect.w = 1;
    }
    if upright || (diagonal && !sideways) {
        rect.y = cy;
        rect.h = 1;
    }
    Some((rect, inner))
}
