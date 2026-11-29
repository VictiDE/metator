//! Snapping and magnetic edges for free windows: the geometry.
//!
//! - **Snapping**: a free window dragged with the pointer against an edge of
//!   its output takes half of the usable area (left or right edge), a
//!   quarter (the top or bottom quarter of a side edge: a corner), or the
//!   whole of it (the top edge: maximized). The drop hint shows where while
//!   the pointer is there. The keyboard does the same from where the
//!   window is (`snap-left`, ...: [`keyboard`]). A snapped window keeps the
//!   rectangle it had before, and gets its size back when it is dragged
//!   away (under the pointer, as a maximized one) or snapped back.
//! - **Magnetic edges**: while a free window is moved or resized, an edge
//!   that comes within a few pixels of the usable area's edge or another
//!   window's edge (beside it) sticks to it.
//!
//! Plain functions; the model runs them (`model/grab.rs`, `model/stacking.rs`).

use crate::geom::{IRect, PointF};
use crate::layout::Direction;

use super::interact::Edges;

/// Where a window is snapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Zone {
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    /// The whole usable area: the window is maximized.
    Maximize,
}

impl Zone {
    pub fn name(self) -> &'static str {
        match self {
            Zone::Left => "left",
            Zone::Right => "right",
            Zone::TopLeft => "top-left",
            Zone::TopRight => "top-right",
            Zone::BottomLeft => "bottom-left",
            Zone::BottomRight => "bottom-right",
            Zone::Maximize => "maximize",
        }
    }

    pub fn from_name(name: &str) -> Option<Zone> {
        [
            Zone::Left,
            Zone::Right,
            Zone::TopLeft,
            Zone::TopRight,
            Zone::BottomLeft,
            Zone::BottomRight,
            Zone::Maximize,
        ]
        .into_iter()
        .find(|z| z.name() == name)
    }

    /// The rectangle of the zone in a usable area.
    pub fn rect(self, area: IRect) -> IRect {
        let (hw, hh) = (area.w / 2, area.h / 2);
        let (left, top) = (area.x, area.y);
        let (mid_x, mid_y) = (area.x + hw, area.y + hh);
        match self {
            Zone::Left => IRect::new(left, top, hw, area.h),
            Zone::Right => IRect::new(mid_x, top, area.w - hw, area.h),
            Zone::TopLeft => IRect::new(left, top, hw, hh),
            Zone::TopRight => IRect::new(mid_x, top, area.w - hw, hh),
            Zone::BottomLeft => IRect::new(left, mid_y, hw, area.h - hh),
            Zone::BottomRight => IRect::new(mid_x, mid_y, area.w - hw, area.h - hh),
            Zone::Maximize => area,
        }
    }
}

/// How snapping and magnetic edges behave.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapSettings {
    /// Snapping by dragging against an output's edge at all.
    pub enabled: bool,
    /// How near (logical pixels) the pointer must be to an output's edge.
    pub edge: f64,
    /// The part of a side edge's height at its top and bottom that makes a
    /// quarter (a corner) instead of a half.
    pub corner: f64,
    /// How near (logical pixels) an edge must come to another to stick to
    /// it while moving or resizing; 0 turns magnetic edges off.
    pub magnet: i32,
}

impl Default for SnapSettings {
    fn default() -> Self {
        SnapSettings {
            enabled: true,
            edge: 8.0,
            corner: 0.25,
            magnet: 12,
        }
    }
}

/// The zone the pointer is in when it is at `at` on an output of
/// `geometry` (the whole output; the pointer cannot leave it): near the left
/// or right edge, a half or, in the top or bottom quarter, a corner; near
/// the top edge (and not in a corner), maximized. Near the top of the usable
/// area counts too, so a bar along the top does not take the zone away.
pub fn zone_at(geometry: IRect, area: IRect, at: PointF, s: &SnapSettings) -> Option<Zone> {
    if !s.enabled {
        return None;
    }
    let left = at.x <= f64::from(geometry.x) + s.edge;
    let right = at.x >= f64::from(geometry.right()) - 1.0 - s.edge;
    let top_edge = at.y <= f64::from(geometry.y.max(area.y)) + s.edge;
    let rel = (at.y - f64::from(geometry.y)) / f64::from(geometry.h.max(1));
    let (upper, lower) = (rel < s.corner, rel > 1.0 - s.corner);
    match (left, right) {
        (true, _) if upper => Some(Zone::TopLeft),
        (true, _) if lower => Some(Zone::BottomLeft),
        (true, _) => Some(Zone::Left),
        (_, true) if upper => Some(Zone::TopRight),
        (_, true) if lower => Some(Zone::BottomRight),
        (_, true) => Some(Zone::Right),
        _ if top_edge => Some(Zone::Maximize),
        _ => None,
    }
}

/// Where Super + an arrow takes a window snapped in `from` (none: not
/// snapped). `None` means "back to the size and place it had": the arrow
/// away from the side it is on, or down from maximized.
pub fn keyboard(from: Option<Zone>, direction: Direction) -> Option<Option<Zone>> {
    use Direction as D;
    use Zone as Z;
    Some(match (from, direction) {
        (None, D::Left) => Some(Z::Left),
        (None, D::Right) => Some(Z::Right),
        (None, D::Up) => Some(Z::Maximize),
        (None, D::Down) => return None,
        // Away from the side it is on: back.
        (Some(Z::Right | Z::TopRight | Z::BottomRight), D::Left) => None,
        (Some(Z::Left | Z::TopLeft | Z::BottomLeft), D::Right) => None,
        (Some(_), D::Left) => Some(Z::Left),
        (Some(_), D::Right) => Some(Z::Right),
        (Some(Z::Left), D::Up) => Some(Z::TopLeft),
        (Some(Z::Right), D::Up) => Some(Z::TopRight),
        (Some(Z::BottomLeft), D::Up) => Some(Z::Left),
        (Some(Z::BottomRight), D::Up) => Some(Z::Right),
        (Some(Z::TopLeft | Z::TopRight | Z::Maximize), D::Up) => return None,
        (Some(Z::Left), D::Down) => Some(Z::BottomLeft),
        (Some(Z::Right), D::Down) => Some(Z::BottomRight),
        (Some(Z::TopLeft), D::Down) => Some(Z::Left),
        (Some(Z::TopRight), D::Down) => Some(Z::Right),
        (Some(Z::Maximize), D::Down) => None,
        (Some(Z::BottomLeft | Z::BottomRight), D::Down) => return None,
    })
}

/// The nearest of `targets` within `distance` of `value`, as the offset to
/// it.
fn nearest(value: i32, targets: impl IntoIterator<Item = i32>, distance: i32) -> Option<i32> {
    targets
        .into_iter()
        .map(|t| t - value)
        .filter(|d| d.abs() <= distance)
        .min_by_key(|d| (d.abs(), *d))
}

/// Whether two spans overlap or lie within `slack` of each other.
fn beside(a0: i32, a1: i32, b0: i32, b1: i32, slack: i32) -> bool {
    a0 < b1 + slack && b0 < a1 + slack
}

/// A moved window's rectangle with its edges stuck to the usable area's
/// edges and to the edges of `others` (the other free windows shown on the
/// output) that come within `distance`. Each axis on its own; the window
/// keeps its size.
pub fn magnet_move(rect: IRect, area: IRect, others: &[IRect], distance: i32) -> IRect {
    if distance <= 0 {
        return rect;
    }
    let mut out = rect;
    // Across: the left or the right edge, whichever is nearer something.
    // An edge sticks to the same edge of the area (the left one to the
    // left), never to the far one, which would put the window off it.
    let xs = |edge: i32, area_edge: i32| {
        let mut t = vec![area_edge];
        for o in others {
            if beside(rect.y, rect.bottom(), o.y, o.bottom(), distance) {
                t.extend([o.x, o.right()]);
            }
        }
        nearest(edge, t, distance)
    };
    let dx = [xs(rect.x, area.x), xs(rect.right(), area.right())]
        .into_iter()
        .flatten()
        .min_by_key(|d| d.abs());
    if let Some(dx) = dx {
        out.x += dx;
    }
    let ys = |edge: i32, area_edge: i32| {
        let mut t = vec![area_edge];
        for o in others {
            if beside(rect.x, rect.right(), o.x, o.right(), distance) {
                t.extend([o.y, o.bottom()]);
            }
        }
        nearest(edge, t, distance)
    };
    let dy = [ys(rect.y, area.y), ys(rect.bottom(), area.bottom())]
        .into_iter()
        .flatten()
        .min_by_key(|d| d.abs());
    if let Some(dy) = dy {
        out.y += dy;
    }
    out
}

/// A window resized by `edges` to `rect`: each dragged edge sticks to an
/// edge of the usable area or of `others` within `distance`; the other
/// edges stay.
pub fn magnet_resize(rect: IRect, edges: Edges, area: IRect, others: &[IRect], distance: i32) -> IRect {
    if distance <= 0 {
        return rect;
    }
    // The other windows' edges, and the area's edge on the same side (the
    // far one would fold the window up against it).
    let xs: Vec<i32> = others
        .iter()
        .filter(|o| beside(rect.y, rect.bottom(), o.y, o.bottom(), distance))
        .flat_map(|o| [o.x, o.right()])
        .collect();
    let ys: Vec<i32> = others
        .iter()
        .filter(|o| beside(rect.x, rect.right(), o.x, o.right(), distance))
        .flat_map(|o| [o.y, o.bottom()])
        .collect();
    let with = |list: &[i32], edge: i32| list.iter().copied().chain([edge]).collect::<Vec<i32>>();
    let mut out = rect;
    if edges.right
        && let Some(d) = nearest(rect.right(), with(&xs, area.right()), distance)
    {
        out.w += d;
    }
    if edges.left
        && let Some(d) = nearest(rect.x, with(&xs, area.x), distance)
    {
        out.x += d;
        out.w -= d;
    }
    if edges.bottom
        && let Some(d) = nearest(rect.bottom(), with(&ys, area.bottom()), distance)
    {
        out.h += d;
    }
    if edges.top
        && let Some(d) = nearest(rect.y, with(&ys, area.y), distance)
    {
        out.y += d;
        out.h -= d;
    }
    out
}
