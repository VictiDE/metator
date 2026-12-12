//! The overview, as plain data: every workspace of each output drawn zoomed
//! out, one below the other, as niri's overview shows them.
//!
//! The overview is a view of the model as it is, not a model of its own:
//! the focused workspace of each output is the one in the middle of it, the
//! focused window is the one with the ring, and moving the focus (the
//! user's own key bindings, arrows on the overview, the wheel, a click) is
//! the model's focus moving. What the overview adds is a progress `p` from
//! 0 (closed) to 1 (open) and the geometry that follows from it, which is
//! affine in `p`:
//!
//! - a workspace is drawn at the scale `s(p) = 1 - p (1 - zoom)` of its
//!   output, centred across;
//! - workspace `k` of an output whose shown workspace is `c` lies
//!   `(k - c) (H s(p) + gap p)` below the middle one (`H`: the output's
//!   height), so at `p = 0` the others are one output above and below,
//!   where a workspace switch slides them from;
//! - a window keeps its place in its workspace as the layout put it, scaled
//!   about the output's origin onto the workspace's tile: `T + s (r - O)`.
//!
//! Because every one of these is affine in `p`, nodes that move to their
//! targets with the same critically damped spring from rest (windows, the
//! tiles behind them) stay one picture all the way: the compositor
//! animates the zoom, nothing is drawn twice, and nothing is sent per frame.
//!
//! Everything here is in global logical pixels.

use crate::geom::{IRect, PointF, Rect};
use crate::model::{OutputId, WindowId};

/// How far a window is dragged before it follows the pointer.
pub const DRAG_THRESHOLD: f64 = 8.0;
/// How far fingers travel (logical pixels of the touchpad's motion, as
/// limen reports a swipe) to open the overview all the way.
pub const SWIPE_DISTANCE: f64 = 300.0;
/// A swipe released this fast (progress per second) goes on in its
/// direction wherever it was let go.
pub const SWIPE_FLICK: f64 = 1.5;
/// Pixels of smooth scrolling (a touchpad's two fingers on the overview)
/// that step to the next workspace or window.
pub const SCROLL_STEP: f64 = 60.0;
/// The most workspaces of one output shown (a tile surface each).
pub const MAX_TILES: usize = 16;

/// What the look and the settings say about the layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    /// The scale of a workspace when the overview is open (0.2 to 0.8).
    pub zoom: f64,
    /// Between two workspaces, in logical pixels on screen, open.
    pub gap: f64,
}

impl Default for Params {
    fn default() -> Params {
        Params { zoom: 0.5, gap: 32.0 }
    }
}

impl Params {
    /// The zoom kept within what the settings allow, whatever was given.
    pub fn zoom(&self) -> f64 {
        if self.zoom.is_finite() {
            self.zoom.clamp(0.2, 0.8)
        } else {
            0.5
        }
    }

    fn gap(&self) -> f64 {
        if self.gap.is_finite() { self.gap.max(0.0) } else { 0.0 }
    }
}

/// The scale a workspace is drawn at, at progress `p`.
pub fn scale_at(p: f64, params: &Params) -> f64 {
    let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
    1.0 - p * (1.0 - params.zoom())
}

/// Where workspace `k` of an output is drawn at progress `p`, with
/// workspace `centre` (the shown one) in the middle.
pub fn tile(output: IRect, k: usize, centre: usize, p: f64, params: &Params) -> Rect {
    let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
    let s = scale_at(p, params);
    let (w, h) = (f64::from(output.w) * s, f64::from(output.h) * s);
    let x = f64::from(output.x) + (f64::from(output.w) - w) / 2.0;
    let step = h + params.gap() * p;
    let y = f64::from(output.y) + (f64::from(output.h) - h) / 2.0 + (k as f64 - centre as f64) * step;
    Rect::new(x, y, w, h)
}

/// How a workspace's content is drawn on its tile: scaled by `scale` about
/// the output's origin, which goes to the tile's corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub origin: PointF,
    pub at: PointF,
    pub scale: f64,
}

impl Place {
    /// The place of workspace `k` (see [`tile`]).
    pub fn of(output: IRect, k: usize, centre: usize, p: f64, params: &Params) -> Place {
        let t = tile(output, k, centre, p, params);
        Place {
            origin: PointF::new(f64::from(output.x), f64::from(output.y)),
            at: PointF::new(t.x, t.y),
            scale: scale_at(p, params),
        }
    }

    /// Where a point of the workspace is drawn.
    pub fn map(&self, p: PointF) -> PointF {
        PointF::new(
            self.at.x + self.scale * (p.x - self.origin.x),
            self.at.y + self.scale * (p.y - self.origin.y),
        )
    }

    /// Where a rectangle of the workspace is drawn.
    pub fn map_rect(&self, r: Rect) -> Rect {
        let o = self.map(PointF::new(r.x, r.y));
        Rect::new(o.x, o.y, r.w * self.scale, r.h * self.scale)
    }

    /// The point of the workspace drawn at `p` on screen.
    pub fn unmap(&self, p: PointF) -> PointF {
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        PointF::new(
            self.origin.x + (p.x - self.at.x) / s,
            self.origin.y + (p.y - self.at.y) / s,
        )
    }
}

/// Whether a rectangle with fractional edges contains a point (left and
/// top edges in, right and bottom out).
pub fn contains(r: Rect, p: PointF) -> bool {
    p.x >= r.x && p.y >= r.y && p.x < r.x + r.w && p.y < r.y + r.h
}

/// A window as the overview draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub window: WindowId,
    pub output: OutputId,
    /// Its workspace's index on the output.
    pub workspace: usize,
    /// Its outer box on screen, scaled.
    pub rect: Rect,
}

/// A workspace's tile as the overview draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    pub output: OutputId,
    pub index: usize,
    pub rect: Rect,
}

/// What is under a point of the overview.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    /// A window (the topmost drawn there).
    Window {
        window: WindowId,
        output: OutputId,
        workspace: usize,
    },
    /// A workspace's tile where no window is.
    Tile { output: OutputId, workspace: usize },
    /// Between two workspaces of an output (`before` is the lower one's
    /// index; 0 is above the first): a window dropped here makes a new
    /// workspace there.
    Gap { output: OutputId, before: usize },
    /// The backdrop.
    Nothing,
}

/// What is under `p`: `windows` top first, `tiles` of every output in
/// order. The gap between two tiles of one output reaches `slack` pixels
/// into each, so a narrow gap is easy to hit; above an output's first tile
/// the band is the gap's height.
pub fn hit(p: PointF, windows: &[Shown], tiles: &[Tile], gap: f64, slack: f64) -> Hit {
    if let Some(w) = windows.iter().find(|w| contains(w.rect, p)) {
        return Hit::Window {
            window: w.window,
            output: w.output,
            workspace: w.workspace,
        };
    }
    for (i, t) in tiles.iter().enumerate() {
        let across = p.x >= t.rect.x && p.x < t.rect.x + t.rect.w;
        if !across {
            continue;
        }
        let first = i == 0 || tiles[i - 1].output != t.output;
        // The band above this tile: from the one above (or a gap's height
        // above the first) to `slack` into it.
        let above = if first {
            t.rect.y - gap.max(slack)
        } else {
            let prev = &tiles[i - 1].rect;
            prev.y + prev.h - slack
        };
        if p.y >= above && p.y < t.rect.y + slack {
            return Hit::Gap {
                output: t.output,
                before: t.index,
            };
        }
    }
    if let Some(t) = tiles.iter().find(|t| contains(t.rect, p)) {
        return Hit::Tile {
            output: t.output,
            workspace: t.index,
        };
    }
    Hit::Nothing
}

/// Where a dragged window would go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drop {
    /// Onto workspace `index` of the output, at a point of it (unzoomed:
    /// where it would be with the workspace shown).
    Workspace { output: OutputId, index: usize, at: PointF },
    /// Into a new workspace made before `before` on the output.
    New { output: OutputId, before: usize },
}

/// A window pressed in the overview, and where the pointer took it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    pub window: WindowId,
    /// Its workspace when it was pressed (output, index).
    pub output: OutputId,
    pub workspace: usize,
    pub from: PointF,
    pub at: PointF,
    /// The pointer's offset from the window's corner on screen when it was
    /// pressed: the window keeps it while it follows.
    pub grab: PointF,
    /// Past the threshold: the window follows the pointer.
    pub moving: bool,
    /// Where it would go if let go now.
    pub over: Option<Hit>,
}

impl Drag {
    /// Where the window's corner is drawn while it follows the pointer.
    pub fn corner(&self) -> PointF {
        PointF::new(self.at.x - self.grab.x, self.at.y - self.grab.y)
    }
}

/// One step a wheel or a smooth scroll asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The workspace above (`-1`) or below (`1`).
    Workspace(i32),
    /// The window or column on the left (`-1`) or right (`1`).
    Column(i32),
}

/// What an event on the overview asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    None,
    /// The hover or a drag changed: draw again.
    Changed,
    /// Leave, focusing this window.
    Pick(WindowId),
    /// Leave, showing this workspace of the output (from 0).
    Show(OutputId, usize),
    /// Leave; nothing else changes.
    Leave,
    /// A window was dropped.
    Drop(WindowId, Drop),
    /// Move the focus a step (and stay).
    Step(OutputId, Step),
}

/// The overview's own state, beside the model.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Zoom {
    /// Open, or opening (the targets are at `p = 1`).
    pub open: bool,
    /// While fingers hold it: the progress they put it at (targets there,
    /// at once).
    pub tracking: Option<f64>,
    /// The window under the pointer.
    pub hovered: Option<WindowId>,
    pub drag: Option<Drag>,
    /// Smooth scrolling not stepped yet (across, down).
    pub scrolled: (f64, f64),
}

impl Zoom {
    /// The progress the targets are at.
    pub fn progress(&self) -> f64 {
        match self.tracking {
            Some(p) if p.is_finite() => p.clamp(0.0, 1.0),
            Some(_) => 0.0,
            None if self.open => 1.0,
            None => 0.0,
        }
    }

    /// Opens it (targets at 1).
    pub fn open(&mut self) {
        self.open = true;
        self.tracking = None;
        self.hovered = None;
        self.drag = None;
        self.scrolled = (0.0, 0.0);
    }

    /// Closes it (targets at 0). A drag under way is dropped nowhere.
    pub fn close(&mut self) {
        self.open = false;
        self.tracking = None;
        self.hovered = None;
        self.drag = None;
        self.scrolled = (0.0, 0.0);
    }

    /// The pointer moved to `p`; `hit` says what is there.
    pub fn pointer(&mut self, p: PointF, hit: Hit) -> Outcome {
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
            // Over the window itself, it is over what is under it: the
            // caller hit-tests without the dragged window.
            drag.over = Some(hit);
            return Outcome::Changed;
        }
        let hovered = match hit {
            Hit::Window { window, .. } => Some(window),
            _ => None,
        };
        if hovered == self.hovered {
            return Outcome::None;
        }
        self.hovered = hovered;
        Outcome::Changed
    }

    /// The left button went down at `p` over `hit`; `corner` is the
    /// pressed window's corner on screen.
    pub fn press(&mut self, p: PointF, hit: Hit, corner: Option<PointF>) -> Outcome {
        if !self.open {
            return Outcome::None;
        }
        match hit {
            Hit::Window {
                window,
                output,
                workspace,
            } => {
                let corner = corner.unwrap_or(p);
                self.drag = Some(Drag {
                    window,
                    output,
                    workspace,
                    from: p,
                    at: p,
                    grab: PointF::new(p.x - corner.x, p.y - corner.y),
                    moving: false,
                    over: None,
                });
                Outcome::None
            }
            Hit::Tile { output, workspace } => Outcome::Show(output, workspace),
            Hit::Gap { .. } | Hit::Nothing => Outcome::Leave,
        }
    }

    /// The button came up at `p`: a window not dragged is picked; one
    /// dragged is dropped where it is over (`at`: the point of that
    /// workspace under the window's corner, unzoomed, for a free window;
    /// under the pointer for a tiled one: the caller's).
    pub fn release(&mut self, p: PointF, drop: impl FnOnce(&Drag, Hit) -> Option<Drop>) -> Outcome {
        let Some(mut drag) = self.drag.take() else {
            return Outcome::None;
        };
        drag.at = p;
        if !drag.moving {
            return Outcome::Pick(drag.window);
        }
        match drag.over.and_then(|hit| drop(&drag, hit)) {
            Some(to) => Outcome::Drop(drag.window, to),
            // Let go over nothing: it goes back.
            None => Outcome::Changed,
        }
    }

    /// Smooth scrolling (fingers) or wheel notches (`discrete`, in
    /// notches) on `output`: a step once it went far enough. `dy`
    /// positive is down.
    pub fn scroll(&mut self, output: OutputId, dx: f64, dy: f64, discrete: bool) -> Outcome {
        if !self.open || self.drag.is_some_and(|d| d.moving) {
            return Outcome::None;
        }
        let (dx, dy) = (
            if dx.is_finite() { dx } else { 0.0 },
            if dy.is_finite() { dy } else { 0.0 },
        );
        if discrete {
            if dy != 0.0 {
                return Outcome::Step(output, Step::Workspace(dy.signum() as i32));
            }
            if dx != 0.0 {
                return Outcome::Step(output, Step::Column(dx.signum() as i32));
            }
            return Outcome::None;
        }
        self.scrolled.0 += dx;
        self.scrolled.1 += dy;
        let (sx, sy) = self.scrolled;
        // The axis that went further decides; the other starts again.
        if sy.abs() >= SCROLL_STEP && sy.abs() >= sx.abs() {
            self.scrolled = (0.0, 0.0);
            return Outcome::Step(output, Step::Workspace(sy.signum() as i32));
        }
        if sx.abs() >= SCROLL_STEP {
            self.scrolled = (0.0, 0.0);
            return Outcome::Step(output, Step::Column(sx.signum() as i32));
        }
        Outcome::None
    }

    /// Smooth scrolling stopped (fingers lifted): what was not stepped is
    /// forgotten.
    pub fn scroll_stop(&mut self) {
        self.scrolled = (0.0, 0.0);
    }
}

/// The progress fingers put the overview at: from `start` (0 closed, 1
/// open), up (`dy` negative) opens, down closes, one to one.
pub fn swipe_progress(start: f64, dy: f64) -> f64 {
    let dy = if dy.is_finite() { dy } else { 0.0 };
    (start - dy / SWIPE_DISTANCE).clamp(0.0, 1.0)
}

/// Whether a swipe that started at progress `from` and was let go at `p`
/// with the fingers at `vy` (logical pixels a second, down positive) leaves
/// the overview open: a flick goes on in its direction, otherwise the
/// nearer end; half way is far enough to change it.
pub fn swipe_opens(from: f64, p: f64, vy: f64) -> bool {
    let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
    let speed = if vy.is_finite() { -vy / SWIPE_DISTANCE } else { 0.0 };
    if speed.abs() >= SWIPE_FLICK {
        return speed > 0.0;
    }
    if from.is_finite() && from >= 0.5 {
        p > 0.5
    } else {
        p >= 0.5
    }
}

/// How long the zoom's spring (critically damped, `stiffness`) takes to
/// bring a distance of `distance` pixels within half a pixel of its end,
/// from rest: what a closing overview waits before it hides the workspaces
/// that were not shown.
pub fn settle_seconds(distance: f64, stiffness: f64) -> f64 {
    let d = if distance.is_finite() { distance.abs() } else { 0.0 };
    if d <= 0.5 || !(stiffness.is_finite() && stiffness > 0.0) {
        return 0.0;
    }
    let w = stiffness.sqrt();
    // x(t) = d (1 + w t) e^(-w t): stepped, it is monotonic.
    let mut t = 0.0;
    while t < 5.0 {
        if d * (1.0 + w * t) * (-w * t).exp() <= 0.5 {
            break;
        }
        t += 0.005;
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    const O: IRect = IRect::new(100, 0, 1920, 1080);

    #[test]
    fn closed_the_shown_workspace_is_the_output_and_the_others_a_screen_away() {
        let p = Params::default();
        let t = tile(O, 2, 2, 0.0, &p);
        assert_eq!(t, Rect::new(100.0, 0.0, 1920.0, 1080.0));
        assert_eq!(tile(O, 3, 2, 0.0, &p).y, 1080.0);
        assert_eq!(tile(O, 0, 2, 0.0, &p).y, -2160.0);
    }

    #[test]
    fn open_the_shown_workspace_is_centred_at_the_zoom() {
        let p = Params { zoom: 0.5, gap: 40.0 };
        let t = tile(O, 1, 1, 1.0, &p);
        assert_eq!(t, Rect::new(100.0 + 480.0, 270.0, 960.0, 540.0));
        let below = tile(O, 2, 1, 1.0, &p);
        assert_eq!(below.y, 270.0 + 540.0 + 40.0);
    }

    #[test]
    fn a_place_maps_and_unmaps() {
        let p = Params::default();
        let place = Place::of(O, 0, 0, 1.0, &p);
        let q = PointF::new(700.0, 300.0);
        let back = place.unmap(place.map(q));
        assert!((back.x - q.x).abs() < 1e-9 && (back.y - q.y).abs() < 1e-9);
        // The output's corner goes to the tile's.
        let t = tile(O, 0, 0, 1.0, &p);
        assert_eq!(place.map(PointF::new(100.0, 0.0)), PointF::new(t.x, t.y));
    }

    #[test]
    fn everything_is_affine_in_the_progress() {
        // Halfway is the middle of the two ends: one spring for all.
        let p = Params { zoom: 0.4, gap: 24.0 };
        for k in 0..4 {
            let a = Place::of(O, k, 1, 0.0, &p);
            let b = Place::of(O, k, 1, 1.0, &p);
            let m = Place::of(O, k, 1, 0.5, &p);
            assert!((m.scale - (a.scale + b.scale) / 2.0).abs() < 1e-9);
            let q = PointF::new(400.0, 900.0);
            let (qa, qb, qm) = (a.map(q), b.map(q), m.map(q));
            assert!((qm.x - (qa.x + qb.x) / 2.0).abs() < 1e-9);
            assert!((qm.y - (qa.y + qb.y) / 2.0).abs() < 1e-9);
        }
    }

    #[test]
    fn hits_are_windows_then_gaps_then_tiles() {
        let o = OutputId(1);
        let p = Params { zoom: 0.5, gap: 40.0 };
        let tiles: Vec<Tile> = (0..3)
            .map(|k| Tile {
                output: o,
                index: k,
                rect: tile(O, k, 1, 1.0, &p),
            })
            .collect();
        let w = Shown {
            window: WindowId(7),
            output: o,
            workspace: 1,
            rect: Rect::new(700.0, 400.0, 100.0, 100.0),
        };
        let at = |x: f64, y: f64| hit(PointF::new(x, y), &[w], &tiles, 40.0, 6.0);
        assert!(matches!(
            at(750.0, 450.0),
            Hit::Window {
                window: WindowId(7),
                ..
            }
        ));
        assert_eq!(
            at(1000.0, 500.0),
            Hit::Tile {
                output: o,
                workspace: 1
            }
        );
        // Between workspace 1 (bottom 810) and 2 (top 850).
        assert_eq!(at(1000.0, 830.0), Hit::Gap { output: o, before: 2 });
        assert_eq!(at(1000.0, 812.0), Hit::Gap { output: o, before: 2 });
        // Off to the side: the backdrop.
        assert_eq!(at(110.0, 500.0), Hit::Nothing);
    }

    #[test]
    fn a_press_released_in_place_picks_and_one_dragged_drops() {
        let o = OutputId(1);
        let mut z = Zoom::default();
        z.open();
        let on = Hit::Window {
            window: WindowId(3),
            output: o,
            workspace: 0,
        };
        z.press(PointF::new(10.0, 10.0), on, Some(PointF::new(0.0, 0.0)));
        assert_eq!(z.pointer(PointF::new(12.0, 12.0), on), Outcome::None);
        assert_eq!(
            z.release(PointF::new(12.0, 12.0), |_, _| None),
            Outcome::Pick(WindowId(3))
        );

        z.press(PointF::new(10.0, 10.0), on, Some(PointF::new(0.0, 0.0)));
        let gap = Hit::Gap { output: o, before: 1 };
        assert_eq!(z.pointer(PointF::new(10.0, 200.0), gap), Outcome::Changed);
        assert_eq!(z.drag.unwrap().corner(), PointF::new(0.0, 190.0));
        let out = z.release(PointF::new(10.0, 200.0), |_, hit| match hit {
            Hit::Gap { output, before } => Some(Drop::New { output, before }),
            _ => None,
        });
        assert_eq!(out, Outcome::Drop(WindowId(3), Drop::New { output: o, before: 1 }));
        assert!(z.drag.is_none());
        // Let go over nothing: back where it was.
        z.press(PointF::new(10.0, 10.0), on, None);
        z.pointer(PointF::new(300.0, 10.0), Hit::Nothing);
        assert_eq!(z.release(PointF::new(300.0, 10.0), |_, _| None), Outcome::Changed);
    }

    #[test]
    fn a_press_on_a_tile_shows_it_and_elsewhere_leaves() {
        let o = OutputId(1);
        let mut z = Zoom::default();
        z.open();
        assert_eq!(
            z.press(
                PointF::default(),
                Hit::Tile {
                    output: o,
                    workspace: 2
                },
                None
            ),
            Outcome::Show(o, 2)
        );
        assert_eq!(z.press(PointF::default(), Hit::Nothing, None), Outcome::Leave);
        assert_eq!(
            z.press(PointF::default(), Hit::Gap { output: o, before: 0 }, None),
            Outcome::Leave
        );
    }

    #[test]
    fn scrolling_steps_once_far_enough() {
        let o = OutputId(1);
        let mut z = Zoom::default();
        z.open();
        assert_eq!(z.scroll(o, 0.0, 1.0, true), Outcome::Step(o, Step::Workspace(1)));
        assert_eq!(z.scroll(o, -1.0, 0.0, true), Outcome::Step(o, Step::Column(-1)));
        assert_eq!(z.scroll(o, 0.0, 30.0, false), Outcome::None);
        assert_eq!(z.scroll(o, 0.0, 31.0, false), Outcome::Step(o, Step::Workspace(1)));
        assert_eq!(z.scroll(o, -70.0, 10.0, false), Outcome::Step(o, Step::Column(-1)));
        z.scroll(o, 0.0, -50.0, false);
        z.scroll_stop();
        assert_eq!(z.scroll(o, 0.0, -50.0, false), Outcome::None);
        assert_eq!(z.scroll(o, f64::NAN, f64::INFINITY, false), Outcome::None);
    }

    #[test]
    fn a_swipe_follows_the_fingers_and_settles_by_where_and_how_fast() {
        assert_eq!(swipe_progress(0.0, -150.0), 0.5);
        assert_eq!(swipe_progress(0.0, -900.0), 1.0);
        assert_eq!(swipe_progress(1.0, 150.0), 0.5);
        assert_eq!(swipe_progress(0.0, f64::NAN), 0.0);
        assert!(swipe_opens(0.0, 0.6, 0.0));
        assert!(!swipe_opens(0.0, 0.4, 0.0));
        assert!(swipe_opens(1.0, 0.6, 0.0));
        assert!(!swipe_opens(1.0, 0.4, 0.0));
        // Half way changes it, either way.
        assert!(swipe_opens(0.0, 0.5, 0.0));
        assert!(!swipe_opens(1.0, 0.5, 0.0));
        // A quick flick up from barely open opens; down from nearly open closes.
        assert!(swipe_opens(0.0, 0.1, -600.0));
        assert!(!swipe_opens(1.0, 0.9, 600.0));
    }

    #[test]
    fn the_spring_settles_in_well_under_a_second() {
        let t = settle_seconds(2000.0, 800.0);
        assert!(t > 0.2 && t < 0.6, "{t}");
        assert_eq!(settle_seconds(0.2, 800.0), 0.0);
    }
}
