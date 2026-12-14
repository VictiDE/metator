//! A window's record: where it lives and its two geometries.

use crate::geom::{IRect, Point, Size};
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
    /// The output its program was started from, if it said so recently
    /// enough ([`crate::launch`]): the window opens there.
    pub launched_on: Option<String>,
    /// The window places itself and is not managed: an X11 notification,
    /// tooltip, menu or override-redirect window that xwayland-satellite
    /// shows as a toplevel, or one of Steam's toasts (`crate::x11`). Never
    /// tiled, framed, focused or listed; shown where it asked
    /// (`model::placed`).
    pub placed: Option<Placed>,
}

/// Where a window that places itself asked to be ([`WindowInfo::placed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Placed {
    /// Its top-left corner in global logical pixels; `None` when it is not
    /// known (no X connection to ask): then the bottom-right corner of the
    /// focused output's usable area.
    pub at: Option<Point>,
    /// Its size as it asked for it, until it commits one.
    pub size: Option<Size>,
}

/// A committed size or a size hint of this many pixels or fewer in a
/// dimension says nothing: some clients commit 1 × 1 or 0 × 0, or give such
/// hints, while they start.
pub const TINY: i32 = 1;

impl WindowInfo {
    /// The size hints as metator takes them: a hint of [`TINY`] or less is
    /// no hint, and a maximum below the minimum is dropped (the minimum is
    /// what the client cannot draw below). 0 means no limit, as in the
    /// protocol.
    pub fn hints(&self) -> (Size, Size) {
        let one = |min: i32, max: i32| {
            let min = if min > TINY { min } else { 0 };
            let max = if max > TINY && max >= min { max } else { 0 };
            (min, max)
        };
        let (min_w, max_w) = one(self.min_size.w, self.max_size.w);
        let (min_h, max_h) = one(self.min_size.h, self.max_size.h);
        (Size::new(min_w, min_h), Size::new(max_w, max_h))
    }

    /// [`WindowInfo::hints`], and never beyond the usable `area` of the
    /// window's output: a minimum or a maximum larger than it is taken as
    /// the area's size, so no hint makes metator ask a window for more than
    /// its output can show.
    pub fn hints_within(&self, area: Option<IRect>) -> (Size, Size) {
        let (mut min, mut max) = self.hints();
        if let Some(area) = area.filter(|a| a.w > 0 && a.h > 0) {
            min = Size::new(min.w.min(area.w), min.h.min(area.h));
            if max.w > 0 {
                max.w = max.w.min(area.w);
            }
            if max.h > 0 {
                max.h = max.h.min(area.h);
            }
        }
        (min, max)
    }

    /// The size of a window that cannot be resized: minimum and maximum
    /// size are the same, and more than [`TINY`].
    pub fn fixed_size(&self) -> Option<Size> {
        let (min, max) = self.hints();
        (min.w > 0 && min.h > 0 && min == max).then_some(min)
    }

    /// Clamps a size to the window's size hints (and to at least 1 × 1).
    pub fn clamp(&self, size: Size) -> Size {
        clamp_to(self.hints(), size)
    }

    /// Clamps a size to the window's size hints as they are on an output
    /// with this usable area ([`WindowInfo::hints_within`]), and to at
    /// least 1 × 1.
    pub fn clamp_within(&self, size: Size, area: Option<IRect>) -> Size {
        clamp_to(self.hints_within(area), size)
    }
}

fn clamp_to((min, max): (Size, Size), size: Size) -> Size {
    let clamp = |v: i32, min: i32, max: i32| {
        let v = if max > 0 { v.min(max) } else { v };
        v.max(min).max(1)
    };
    Size::new(clamp(size.w, min.w, max.w), clamp(size.h, min.h, max.h))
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
    /// The last size it committed that the model followed (`size` but for
    /// late answers and what it commits past the settling limit,
    /// `crate::settle`): what a target of no size falls back to.
    pub chosen: Option<Size>,
    pub info: WindowInfo,
    /// Maximized: a free window covers the usable area of its output; a
    /// tiled window's column takes the full width.
    pub maximized: bool,
    /// Fullscreen: covers its whole output, above everything on it,
    /// including the bar (whose layer is hidden meanwhile), while its
    /// workspace's focus is on it; shown in its own place otherwise
    /// (`Model::fullscreen_on`).
    pub fullscreen: bool,
    /// Asks for attention (cleared when it gets focus).
    pub urgent: bool,
    /// Shared on its own (a screen cast or a recording of it, as limen
    /// says: `limen_window_v1.cast`).
    pub cast: bool,
    /// Minimized: hidden and out of the tiled layout until it is focused
    /// again (from the switcher or the overview).
    pub minimized: bool,
    /// Opacity of the window's node, from a window rule.
    pub opacity: f64,
    /// What `window-effect` set for this window (`crate::effects`), kept
    /// in its tag.
    pub effect_override: crate::effects::EffectRule,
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
    /// When it last took focus: the model's count of focus changes then
    /// (`Model::focus_count`); 0 if it never had focus. The shell's
    /// most-recently-used order.
    pub focused_at: u64,
}

/// A free window takes the size it commits as its own, and is proposed it
/// again: a client that commits more than it is told (X11 windows on
/// outputs of mixed scales did, ×1.25 or ×2 a round, before limen reported
/// their size with the viewport; found in a soak run) would grow without end
/// that way. As a guard, a committed size is taken at most at its output's
/// usable area in each dimension (it may draw larger; nothing feeds that
/// back), said once in the log per window.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Growth {
    /// A size beyond the output's usable area was cut (said once).
    pub cut: bool,
}

impl Growth {
    /// The size a free window takes when it commits `committed`: that, cut
    /// to the usable `area` of its output.
    pub fn follow(&mut self, id: WindowId, committed: Size, area: Option<IRect>) -> Size {
        let Some(area) = area.filter(|a| a.w > 0 && a.h > 0) else {
            return committed;
        };
        if committed.w <= area.w && committed.h <= area.h {
            return committed;
        }
        if !self.cut {
            self.cut = true;
            tracing::warn!(
                "window {}: committed {}×{}, more than its output's usable area ({}×{}); taken at most at that area",
                id.0,
                committed.w,
                committed.h,
                area.w,
                area.h
            );
        }
        Size::new(committed.w.min(area.w), committed.h.min(area.h))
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
            chosen: None,
            info: WindowInfo::default(),
            maximized: false,
            fullscreen: false,
            urgent: false,
            cast: false,
            minimized: false,
            opacity: 1.0,
            effect_override: Default::default(),
            centre_on_commit: false,
            snapped: None,
            on_top: false,
            sticky: false,
            scratch: false,
            growth: Growth::default(),
            focused_at: 0,
        }
    }
}
