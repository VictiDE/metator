//! A window's record: where it lives and its two geometries.

use crate::geom::{IRect, Size};
use crate::stack::snap::Zone;

use super::{WindowId, WorkspaceId};

/// What the window says about itself, as far as policy needs it.
///
/// The connection feeds this from the compositor's events (`identifier`,
/// `app_id`, `title`, `parent`, `size_hints`, `pid`): complete when the window
/// opens, and again whenever something changes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowInfo {
    /// The compositor's unique name for the window (`limen_window_v1.identifier`),
    /// used to name windows to the shell.
    pub identifier: Option<String>,
    pub app_id: Option<String>,
    pub title: Option<String>,
    /// The window this one is a dialog or transient for.
    pub parent: Option<WindowId>,
    /// A modal dialog for its parent (`limen_window_v1.modal`): while it is
    /// open, focusing the parent focuses the dialog.
    pub modal: bool,
    /// The smallest and largest content size the window wants; 0 means no
    /// limit in that dimension.
    pub min_size: Size,
    pub max_size: Size,
    /// The process of the window's client (`limen_window_v1.pid`): not
    /// sent for sandboxed clients, and for X11 windows it is
    /// xwayland-satellite's.
    pub pid: Option<u32>,
}

impl WindowInfo {
    /// The size of a window that cannot be resized: minimum and maximum
    /// size are the same and not zero.
    pub fn fixed_size(&self) -> Option<Size> {
        let (min, max) = (self.min_size, self.max_size);
        (min.w > 0 && min.h > 0 && min == max).then_some(min)
    }

    /// Clamps a size to the window's size hints (and to at least 1 × 1).
    pub fn clamp(&self, size: Size) -> Size {
        let clamp = |v: i32, min: i32, max: i32| {
            let v = if max > 0 { v.min(max) } else { v };
            v.max(min).max(1)
        };
        Size::new(
            clamp(size.w, self.min_size.w, self.max_size.w),
            clamp(size.h, self.min_size.h, self.max_size.h),
        )
    }
}

/// What metator knows and decides about one window.
///
/// A window always has room for both a tiled slot and a free geometry; the
/// mode (and the floating flag) decides which one is in use.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: WindowId,
    /// The workspace the window is on.
    pub workspace: WorkspaceId,
    /// Raised out of the tiled layout: uses its free geometry in tiling mode
    /// too.
    pub floating: bool,
    /// The rectangle the tiled layout gave the window the last time it was
    /// arranged. `None` while the window is not in the layout (floating) or
    /// has never been arranged.
    pub slot: Option<IRect>,
    /// Where the window is when it is free (stacking mode or floating).
    /// `None` until it is first needed; kept from then on, so a window comes
    /// back to the same place. Maximizing and fullscreen leave it alone, so
    /// it is also the geometry those states restore.
    pub free: Option<IRect>,
    /// The content size the window last committed, if it has.
    pub size: Option<Size>,
    pub info: WindowInfo,
    /// Maximized: a free window covers the usable area of its output; a
    /// tiled window's column takes the full width.
    pub maximized: bool,
    /// Fullscreen: covers its whole output, above everything on it,
    /// including the bar (whose layer is hidden meanwhile).
    pub fullscreen: bool,
    /// Asks for attention (cleared when it gets focus).
    pub urgent: bool,
    /// Minimized: hidden and out of the tiled layout until it is focused
    /// again (from the switcher or the overview).
    pub minimized: bool,
    /// Opacity of the window's node, from a window rule.
    pub opacity: f64,
    /// The free geometry is a provisional guess: once the window commits
    /// its first size, it is centred again (over its parent, if it has
    /// one).
    pub centre_on_commit: bool,
    /// Snapped to a half or a quarter of its output (free windows): its
    /// free geometry is the zone's, and this is where it was before.
    pub snapped: Option<Snapped>,
    /// Kept above the other windows (below fullscreen ones).
    pub on_top: bool,
    /// On every workspace of its output: it goes along to whichever is
    /// shown. Such a window is free (floating in tiling mode).
    pub sticky: bool,
    /// In the scratchpad: free, hidden until `toggle-scratchpad` shows it
    /// on the focused output, and hidden again by it.
    pub scratch: bool,
    /// How the sizes it commits follow the sizes it is proposed (free
    /// windows): see [`Growth`].
    pub growth: Growth,
}

/// A free window takes the size it commits as its own, and is proposed it
/// again. A client that commits more than it is told by the same factor
/// every time (an X11 window under xwayland-satellite on outputs of mixed
/// scales grows ×1.25 or ×2 a round) would grow without end that way:
/// after [`Growth::ROUNDS`] such rounds in a row the window keeps the size
/// it was proposed instead (it may draw larger; nothing feeds that back),
/// and a size beyond [`Growth::AREAS`] times its output's usable area is
/// never taken. Each is said once in the log.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Growth {
    /// Rounds in a row that grew by about `factor`.
    pub rounds: u32,
    pub factor: f64,
    /// The rounds were enough: larger commits are not followed any more.
    pub stopped: bool,
    /// A size beyond the output's usable area was cut (said once).
    pub cut: bool,
}

impl Growth {
    /// Rounds of growth by the same factor that make a runaway.
    pub const ROUNDS: u32 = 3;
    /// The most of its output's usable area a free window's size is taken
    /// at, in each dimension.
    pub const AREAS: i32 = 2;

    /// The size a free window proposed `proposed` takes when it commits
    /// `committed`: what it committed, unless that is a runaway or beyond
    /// `area` by far (then cut to the area).
    pub fn follow(&mut self, id: WindowId, proposed: Size, committed: Size, area: Option<IRect>) -> Size {
        let ratio = |c: i32, p: i32| if p > 0 { f64::from(c) / f64::from(p) } else { 1.0 };
        let (rw, rh) = (ratio(committed.w, proposed.w), ratio(committed.h, proposed.h));
        let grew = rw > 1.05 && rh > 1.05 && (rw - rh).abs() <= 0.05 * rw.max(rh);
        if grew && (self.rounds == 0 || (rw - self.factor).abs() <= 0.02 * self.factor) {
            self.rounds += 1;
            self.factor = rw;
        } else if grew {
            self.rounds = 1;
            self.factor = rw;
        } else {
            self.rounds = 0;
        }
        if self.rounds >= Growth::ROUNDS && !self.stopped {
            self.stopped = true;
            tracing::warn!(
                "window {}: it commits {:.2} times every size it is proposed (now {}×{} for {}×{}); \
                 its size stays as proposed",
                id.0,
                self.factor,
                committed.w,
                committed.h,
                proposed.w,
                proposed.h
            );
        }
        let mut size = committed;
        if self.stopped && proposed.w > 0 && proposed.h > 0 {
            size = Size::new(committed.w.min(proposed.w), committed.h.min(proposed.h));
        }
        if let Some(area) = area.filter(|a| a.w > 0 && a.h > 0)
            && (size.w > area.w.saturating_mul(Growth::AREAS) || size.h > area.h.saturating_mul(Growth::AREAS))
        {
            if !self.cut {
                self.cut = true;
                tracing::warn!(
                    "window {}: committed {}×{}, more than {} times its output's usable area ({}×{}); taken at that area",
                    id.0,
                    size.w,
                    size.h,
                    Growth::AREAS,
                    area.w,
                    area.h
                );
            }
            size = Size::new(size.w.min(area.w), size.h.min(area.h));
        }
        size
    }
}

/// A window snapped to a part of its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapped {
    pub zone: Zone,
    /// Its free geometry before it was snapped: a drag away gives it this
    /// size back, the keyboard this place too.
    pub restore: IRect,
}

impl Window {
    pub fn new(id: WindowId, workspace: WorkspaceId) -> Window {
        Window {
            id,
            workspace,
            floating: false,
            slot: None,
            free: None,
            size: None,
            info: WindowInfo::default(),
            maximized: false,
            fullscreen: false,
            urgent: false,
            minimized: false,
            opacity: 1.0,
            centre_on_commit: false,
            snapped: None,
            on_top: false,
            sticky: false,
            scratch: false,
            growth: Growth::default(),
        }
    }
}
