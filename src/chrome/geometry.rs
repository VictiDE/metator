//! The geometry of a window frame, as plain numbers: no Wayland in here.
//!
//! A framed window has two boxes. The *outer* box is what layouts and free
//! geometry place: content plus the frame's insets (title bar and borders).
//! The *inner* box is the content, which is what the client is told
//! (`propose_size`) and what the node's position is (`set_position` puts
//! the content's top-left corner). The decoration surface covers the outer
//! box plus an invisible margin, the *reach*, where the resize edges are
//! (limen draws the content above the decoration, so the decoration only
//! ever gets the pointer outside the content).
//!
//! Every coordinate here is in logical pixels. Surface coordinates have
//! their origin at the decoration surface's top-left corner, which lies at
//! `(-reach - left, -reach - top)` from the content's.

use super::sizes::FrameSizes;
use crate::geom::{IRect, Point, Size};

/// How a frame looks, which decides its insets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Look {
    /// A title bar with the title and the buttons, and thin borders.
    Full,
    /// Thin borders only (tiled windows, by default).
    Border,
    /// No frame at all (fullscreen windows, or the setting).
    None,
}

impl Look {
    /// The name the frame scene's `frame.look` enum uses.
    pub fn name(self) -> &'static str {
        match self {
            Look::Full => "full",
            Look::Border => "border",
            Look::None => "none",
        }
    }
}

/// What tiled windows get (`[frames] tiled` in the settings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TiledLook {
    /// A thin border that shows focus, no title bar.
    #[default]
    Border,
    /// The same title bar as free windows.
    Title,
    /// Nothing.
    None,
}

/// What free windows get (`[frames] free`): the same three choices, the
/// title bar by default ([`FREE_DEFAULT`]).
pub type FreeLook = TiledLook;

/// A free window's frame unless `[frames] free` says otherwise.
pub const FREE_DEFAULT: FreeLook = TiledLook::Title;

/// What decides the look of one window's frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LookState {
    pub tiled: bool,
    pub maximized: bool,
    pub fullscreen: bool,
}

/// The look a window gets.
///
/// A maximized window keeps the frame it has (a free one its title bar):
/// the title bar is where the mouse takes it out of the state again (a
/// double click restores it, a drag pulls it out under the pointer). Only
/// a fullscreen window has none.
pub fn look(state: LookState, tiled: TiledLook) -> Look {
    look_with(state, tiled, FREE_DEFAULT)
}

/// The look a window gets, free windows as `free` says: without a title bar
/// (`border`, `none`) a free window is moved and resized with the pointer
/// bindings (Super and a drag) and closed with a key, as in niri.
pub fn look_with(state: LookState, tiled: TiledLook, free: FreeLook) -> Look {
    if state.fullscreen {
        return Look::None;
    }
    let shows = if state.tiled { tiled } else { free };
    match shows {
        TiledLook::Border => Look::Border,
        TiledLook::Title => Look::Full,
        TiledLook::None => Look::None,
    }
}

/// The sizes a frame is drawn with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// Height of the title bar.
    pub title: i32,
    /// Width of the sides and the bottom of a [`Look::Full`] frame.
    pub border: i32,
    /// Width of every side of a [`Look::Border`] frame.
    pub tiled_border: i32,
    /// The invisible margin around the frame where the resize edges are.
    pub reach: i32,
    /// Radius of the frame's outer top corners.
    pub radius: f64,
    /// And of its bottom ones.
    pub radius_bottom: f64,
    /// Side of a title bar button.
    pub button: i32,
    /// Space between two buttons.
    pub button_gap: i32,
}

/// The default title bar height (`[frames] title-height`).
pub const TITLE_HEIGHT: i32 = 32;
/// One point in logical pixels (96 dpi), as `lib/tokens.scn` has it.
const PT: f64 = 1.3333;
/// The title's type size factor (`type_small` in `lib/tokens.scn`).
const TYPE_SMALL: f64 = 0.875;

impl Metrics {
    /// The metrics for a title bar height setting and the user's font size
    /// in points, with the frame scene's sizes as metator knows them when
    /// no scene says (`super::sizes`): the bar grows with the font so the
    /// title always fits (9 px above and below the text).
    pub fn new(title_height: i32, font_size: f64) -> Metrics {
        Metrics::with(&FrameSizes::default(), title_height, font_size)
    }

    /// The metrics with the frame scene's own sizes. A title bar height
    /// left at its default ([`TITLE_HEIGHT`]) is the scene's where it says
    /// one (the applied look's, [`FrameSizes::title_height`]).
    pub fn with(s: &FrameSizes, title_height: i32, font_size: f64) -> Metrics {
        let title_height = match s.title_height {
            Some(h) if title_height == TITLE_HEIGHT => h,
            _ => title_height,
        };
        let text = (font_size * PT * TYPE_SMALL).ceil() as i32;
        let title = title_height.max(text + 18).max(20);
        let button = (title - 2 * s.button_inset).max(12);
        Metrics {
            title,
            border: s.border,
            tiled_border: s.tiled_border,
            reach: s.reach,
            radius: s.radius,
            radius_bottom: s.radius_bottom,
            button,
            button_gap: s.button_gap,
        }
    }

    /// Space between the outermost button and the frame's side.
    pub fn button_margin(&self) -> i32 {
        (self.title - self.button) / 2 + self.border
    }

    /// How far into a corner the corner zones reach, from the frame's outer
    /// corner (outside it by the reach, inside it by the radius).
    pub fn corner(&self) -> i32 {
        self.reach + self.radius.max(self.radius_bottom).ceil() as i32
    }
}

impl Default for Metrics {
    fn default() -> Metrics {
        Metrics::new(TITLE_HEIGHT, 11.0)
    }
}

/// The frame's share of the outer box on each side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Insets {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Insets {
    pub const NONE: Insets = Insets {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };

    pub fn of(look: Look, m: &Metrics) -> Insets {
        match look {
            Look::Full => Insets {
                left: m.border,
                top: m.title,
                right: m.border,
                bottom: m.border,
            },
            Look::Border => Insets {
                left: m.tiled_border,
                top: m.tiled_border,
                right: m.tiled_border,
                bottom: m.tiled_border,
            },
            Look::None => Insets::NONE,
        }
    }

    pub fn horizontal(&self) -> i32 {
        self.left + self.right
    }

    pub fn vertical(&self) -> i32 {
        self.top + self.bottom
    }

    /// The outer size of content of `inner` size.
    pub fn outer(&self, inner: Size) -> Size {
        Size::new(inner.w + self.horizontal(), inner.h + self.vertical())
    }

    /// The content size inside an outer size. A dimension of 0 ("the window
    /// chooses", in a proposed size) stays 0; any other is at least 1.
    pub fn inner(&self, outer: Size) -> Size {
        let shrink = |v: i32, by: i32| if v == 0 { 0 } else { (v - by).max(1) };
        Size::new(shrink(outer.w, self.horizontal()), shrink(outer.h, self.vertical()))
    }

    /// The content's box inside an outer box.
    pub fn inner_rect(&self, outer: IRect) -> IRect {
        IRect::from_parts(
            Point::new(outer.x + self.left, outer.y + self.top),
            self.inner(outer.size()),
        )
    }

    /// The outer box around content at `inner`.
    pub fn outer_rect(&self, inner: IRect) -> IRect {
        IRect::from_parts(
            Point::new(inner.x - self.left, inner.y - self.top),
            self.outer(inner.size()),
        )
    }

    /// Size hints of the content as size hints of the outer box (0, no
    /// limit, stays 0, as does a hint of 1 that says nothing either:
    /// `model::window::TINY`).
    pub fn outer_hint(&self, hint: Size) -> Size {
        let grow = |v: i32, by: i32| if v <= crate::model::window::TINY { 0 } else { v + by };
        Size::new(grow(hint.w, self.horizontal()), grow(hint.h, self.vertical()))
    }
}

/// The reach of a look: no frame, no edges.
pub fn reach(look: Look, m: &Metrics) -> i32 {
    match look {
        Look::None => 0,
        Look::Full | Look::Border => m.reach,
    }
}

/// Where the decoration surface goes and how big it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Placement {
    /// Its top-left corner relative to the content's (`set_offset`).
    pub offset: Point,
    pub size: Size,
}

/// The decoration surface of a frame around content of `inner` size.
pub fn placement(look: Look, m: &Metrics, inner: Size) -> Placement {
    let insets = Insets::of(look, m);
    let reach = reach(look, m);
    let outer = insets.outer(inner);
    Placement {
        offset: Point::new(-insets.left - reach, -insets.top - reach),
        size: Size::new((outer.w + 2 * reach).max(1), (outer.h + 2 * reach).max(1)),
    }
}

/// The content's rounded clip, in the content's coordinates, so its corners
/// follow the frame's (concentric with the outer corners).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clip {
    pub size: Size,
    /// Top left, top right, bottom right, bottom left.
    pub radii: [f64; 4],
}

pub fn clip(look: Look, m: &Metrics, inner: Size) -> Option<Clip> {
    match look {
        Look::None => None,
        Look::Full => {
            // The title bar is above: square top corners.
            let r = (m.radius_bottom - f64::from(m.border)).max(0.0);
            Some(Clip {
                size: inner,
                radii: [0.0, 0.0, r, r],
            })
        }
        Look::Border => {
            let r = (m.radius - f64::from(m.tiled_border)).max(0.0);
            let b = (m.radius_bottom - f64::from(m.tiled_border)).max(0.0);
            Some(Clip {
                size: inner,
                radii: [r, r, b, b],
            })
        }
    }
}

// Buttons --------------------------------------------------------------------

/// A title bar button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    Close,
    Maximize,
    Minimize,
}

impl Button {
    pub fn parse(name: &str) -> Option<Button> {
        match name.trim() {
            "close" => Some(Button::Close),
            "maximize" => Some(Button::Maximize),
            "minimize" => Some(Button::Minimize),
            _ => None,
        }
    }
}

/// Which buttons the title bar has, on which side, in which order: written
/// as GNOME writes it, `LEFT:RIGHT`, each a comma-separated list
/// (`":minimize,maximize,close"`, the default; `"close:"` for one close
/// button on the left).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ButtonLayout {
    pub left: Vec<Button>,
    pub right: Vec<Button>,
}

impl Default for ButtonLayout {
    fn default() -> ButtonLayout {
        ButtonLayout {
            left: Vec::new(),
            right: vec![Button::Minimize, Button::Maximize, Button::Close],
        }
    }
}

impl ButtonLayout {
    pub fn parse(s: &str) -> Result<ButtonLayout, String> {
        let (left, right) = s.split_once(':').unwrap_or(("", s));
        let list = |part: &str| -> Result<Vec<Button>, String> {
            part.split(',')
                .filter(|n| !n.trim().is_empty())
                .map(|n| {
                    Button::parse(n).ok_or_else(|| {
                        format!("unknown button \"{}\" in \"{s}\" (close, maximize, minimize)", n.trim())
                    })
                })
                .collect()
        };
        let layout = ButtonLayout {
            left: list(left)?,
            right: list(right)?,
        };
        let all: Vec<&Button> = layout.left.iter().chain(&layout.right).collect();
        for (i, b) in all.iter().enumerate() {
            if all[..i].contains(b) {
                return Err(format!("button {b:?} appears twice in \"{s}\""));
            }
        }
        Ok(layout)
    }
}

/// Where each button is, in surface coordinates, for a frame whose outer
/// box is `outer` wide. Only a [`Look::Full`] frame has buttons; a title
/// bar too narrow for all of them drops the ones further in.
pub fn buttons(look: Look, m: &Metrics, layout: &ButtonLayout, outer_w: i32) -> Vec<(Button, IRect)> {
    if look != Look::Full {
        return Vec::new();
    }
    let reach = m.reach;
    let y = reach + (m.title - m.button) / 2;
    let step = m.button + m.button_gap;
    let margin = m.button_margin();
    // Leave at least a button's width for the title between the two sides.
    let room = (outer_w - 2 * margin - m.button + m.button_gap).max(0) / step;
    let mut out = Vec::new();
    let mut left = 0;
    let mut right = 0;
    for (i, b) in layout.left.iter().enumerate() {
        if left + right >= room {
            break;
        }
        out.push((*b, IRect::new(reach + margin + i as i32 * step, y, m.button, m.button)));
        left += 1;
    }
    // The right side is written left to right, so the last one is outermost.
    for (i, b) in layout.right.iter().rev().enumerate() {
        if left + right >= room {
            break;
        }
        let x = reach + outer_w - margin - m.button - i as i32 * step;
        out.push((*b, IRect::new(x, y, m.button, m.button)));
        right += 1;
    }
    out
}

/// The span of the title text in surface coordinates: between the buttons
/// of the two sides, with a margin.
pub fn title_span(look: Look, m: &Metrics, layout: &ButtonLayout, outer_w: i32) -> (i32, i32) {
    let placed = buttons(look, m, layout, outer_w);
    let reach = m.reach;
    let pad = m.button_margin() + 4;
    let centre = reach + outer_w / 2;
    let start = placed
        .iter()
        .filter(|(_, r)| r.x < centre)
        .map(|(_, r)| r.right() + 8)
        .max()
        .unwrap_or(reach + pad);
    let end = placed
        .iter()
        .filter(|(_, r)| r.x >= centre)
        .map(|(_, r)| r.x - 8)
        .min()
        .unwrap_or(reach + outer_w - pad);
    (start, end.max(start))
}

// Hit zones ------------------------------------------------------------------

/// What a point of the decoration surface is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hit {
    /// The title bar, where a drag moves the window.
    Title,
    Button(Button),
    /// A resize edge or corner: `limen_window_v1.edges` bits (top 1,
    /// bottom 2, left 4, right 8).
    Edge(u32),
    /// Under the content: the window gets it, not the frame.
    Content,
    /// Outside the surface, or a part that does nothing.
    Nothing,
}

pub mod edges {
    pub const TOP: u32 = 1;
    pub const BOTTOM: u32 = 2;
    pub const LEFT: u32 = 4;
    pub const RIGHT: u32 = 8;
}

/// How many pixels of the title bar's top count as the top edge.
pub const TOP_GRIP: i32 = 3;

/// What is at a point of the decoration surface of a frame around content
/// of `inner` size. The frame scene's zones follow the same rules
/// (`wm/frame/frame.scn` in victi-shell).
pub fn hit(look: Look, m: &Metrics, layout: &ButtonLayout, inner: Size, x: f64, y: f64) -> Hit {
    let insets = Insets::of(look, m);
    let reach = reach(look, m);
    let outer = insets.outer(inner);
    let surface = Size::new(outer.w + 2 * reach, outer.h + 2 * reach);
    if x < 0.0 || y < 0.0 || x >= f64::from(surface.w) || y >= f64::from(surface.h) {
        return Hit::Nothing;
    }
    let content = IRect::new(reach + insets.left, reach + insets.top, inner.w, inner.h);
    if content.contains(crate::geom::PointF::new(x, y)) {
        return Hit::Content;
    }
    if look == Look::None {
        return Hit::Nothing;
    }
    // Corners first: a square of `corner` at each corner of the surface.
    let c = f64::from(m.corner());
    let (w, h) = (f64::from(surface.w), f64::from(surface.h));
    let near_left = x < c;
    let near_right = x >= w - c;
    let near_top = y < c;
    let near_bottom = y >= h - c;
    let side = f64::from(reach + insets.left.max(1));
    let top_band = f64::from(
        reach
            + if look == Look::Full {
                TOP_GRIP
            } else {
                insets.top.max(1)
            },
    );
    let bottom_band = f64::from(reach + insets.bottom.max(1));
    let on_left = x < side;
    let on_right = x >= w - side;
    let on_top = y < top_band;
    let on_bottom = y >= h - bottom_band;
    let mut bits = 0;
    if (on_left || on_top) && near_left && near_top {
        bits = edges::LEFT | edges::TOP;
    } else if (on_right || on_top) && near_right && near_top {
        bits = edges::RIGHT | edges::TOP;
    } else if (on_left || on_bottom) && near_left && near_bottom {
        bits = edges::LEFT | edges::BOTTOM;
    } else if (on_right || on_bottom) && near_right && near_bottom {
        bits = edges::RIGHT | edges::BOTTOM;
    } else if on_left {
        bits = edges::LEFT;
    } else if on_right {
        bits = edges::RIGHT;
    } else if on_top {
        bits = edges::TOP;
    } else if on_bottom {
        bits = edges::BOTTOM;
    }
    if bits != 0 {
        return Hit::Edge(bits);
    }
    if look == Look::Full {
        for (b, r) in buttons(look, m, layout, outer.w) {
            if r.contains(crate::geom::PointF::new(x, y)) {
                return Hit::Button(b);
            }
        }
        if y < f64::from(reach + insets.top) {
            return Hit::Title;
        }
    }
    Hit::Nothing
}

/// The centre of a button in the content's coordinates (for tests and for
/// whoever wants to point at it): `None` if the frame does not show it.
pub fn button_centre(look: Look, m: &Metrics, layout: &ButtonLayout, inner: Size, which: Button) -> Option<(f64, f64)> {
    let insets = Insets::of(look, m);
    let reach = reach(look, m);
    let outer = insets.outer(inner);
    buttons(look, m, layout, outer.w)
        .into_iter()
        .find(|(b, _)| *b == which)
        .map(|(_, r)| {
            (
                f64::from(r.x - reach - insets.left) + f64::from(r.w) / 2.0,
                f64::from(r.y - reach - insets.top) + f64::from(r.h) / 2.0,
            )
        })
}
