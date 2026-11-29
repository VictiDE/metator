//! Moving and resizing free windows with the pointer: the geometry.
//!
//! The model runs the operation (which window, which seat, when it ends);
//! these functions only compute: which edges a grab takes, the rectangle a
//! resize asks for, where a window anchored at its right or bottom edge
//! goes when the client commits a size, and where a maximized window lands
//! when it is dragged out of its maximized state.

use crate::geom::{IRect, PointF, Size};

/// The smallest a free window is resized to, whatever it says.
pub const MIN_SIZE: Size = Size::new(32, 32);

/// The edges a resize moves. Never both left and right, nor both top and
/// bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl Edges {
    pub const NONE: Edges = Edges {
        left: false,
        right: false,
        top: false,
        bottom: false,
    };
    pub const BOTTOM_RIGHT: Edges = Edges {
        left: false,
        right: true,
        top: false,
        bottom: true,
    };

    /// From `limen_window_v1.edges` bits (top 1, bottom 2, left 4, right
    /// 8). Contradicting pairs keep the first of each pair.
    pub fn from_bits(bits: u32) -> Edges {
        let top = bits & 1 != 0;
        let left = bits & 4 != 0;
        Edges {
            top,
            bottom: !top && bits & 2 != 0,
            left,
            right: !left && bits & 8 != 0,
        }
    }

    pub fn is_none(self) -> bool {
        self == Edges::NONE
    }
}

/// The edges a resize grab takes when the pointer grabs the window at `at`:
/// the window is cut in three across and down; the outer parts take that
/// edge (a corner in the corners), the middle takes the nearest corner.
pub fn edges_at(rect: IRect, at: PointF) -> Edges {
    let third = |pos: f64, start: i32, len: i32| -> i8 {
        let rel = (pos - f64::from(start)) / f64::from(len.max(1));
        if rel < 1.0 / 3.0 {
            -1
        } else if rel > 2.0 / 3.0 {
            1
        } else {
            0
        }
    };
    let half = |pos: f64, start: i32, len: i32| -> i8 {
        if pos < f64::from(start) + f64::from(len) / 2.0 {
            -1
        } else {
            1
        }
    };
    let mut h = third(at.x, rect.x, rect.w);
    let mut v = third(at.y, rect.y, rect.h);
    if h == 0 && v == 0 {
        h = half(at.x, rect.x, rect.w);
        v = half(at.y, rect.y, rect.h);
    }
    Edges {
        left: h < 0,
        right: h > 0,
        top: v < 0,
        bottom: v > 0,
    }
}

/// The size a resize from `start` asks for after the pointer moved by
/// `delta`, clamped by `clamp` (the window's size hints) and [`MIN_SIZE`].
pub fn resized(start: IRect, edges: Edges, delta: PointF, clamp: impl Fn(Size) -> Size) -> Size {
    let dx = delta.x.round() as i32;
    let dy = delta.y.round() as i32;
    let w = if edges.right {
        start.w + dx
    } else if edges.left {
        start.w - dx
    } else {
        start.w
    };
    let h = if edges.bottom {
        start.h + dy
    } else if edges.top {
        start.h - dy
    } else {
        start.h
    };
    let size = clamp(Size::new(w.max(MIN_SIZE.w), h.max(MIN_SIZE.h)));
    Size::new(size.w.max(MIN_SIZE.w), size.h.max(MIN_SIZE.h))
}

/// Where the top-left corner of a window being resized goes for a content
/// size: the edges that are not dragged stay where they were at the start.
pub fn anchored(origin: PointF, start: Size, edges: Edges, size: Size) -> PointF {
    PointF::new(
        if edges.left {
            origin.x + f64::from(start.w - size.w)
        } else {
            origin.x
        },
        if edges.top {
            origin.y + f64::from(start.h - size.h)
        } else {
            origin.y
        },
    )
}

/// The free geometry a maximized window gets when a drag pulls it out of
/// its maximized state: its own size, placed so the pointer holds it at the
/// same relative place across, and no further down from its top than it
/// was (at most half its height).
pub fn unmaximized(maximized: IRect, free: Size, pointer: PointF) -> IRect {
    let rel = ((pointer.x - f64::from(maximized.x)) / f64::from(maximized.w.max(1))).clamp(0.0, 1.0);
    let x = pointer.x - rel * f64::from(free.w);
    let down = (pointer.y - f64::from(maximized.y)).clamp(0.0, f64::from(free.h) / 2.0);
    let y = pointer.y - down;
    IRect::new(x.round() as i32, y.round() as i32, free.w, free.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_from_the_protocol_never_contradict() {
        assert_eq!(Edges::from_bits(2 | 8), Edges::BOTTOM_RIGHT);
        let both = Edges::from_bits(1 | 2 | 4 | 8);
        assert!(both.top && !both.bottom && both.left && !both.right);
        assert!(Edges::from_bits(0).is_none());
    }

    #[test]
    fn a_resize_grows_and_shrinks_by_the_dragged_edges() {
        let start = IRect::new(100, 100, 400, 300);
        let free = |s: Size| s;
        assert_eq!(
            resized(start, Edges::BOTTOM_RIGHT, PointF::new(50.0, -20.0), free),
            Size::new(450, 280)
        );
        let top_left = Edges {
            top: true,
            left: true,
            ..Edges::NONE
        };
        assert_eq!(
            resized(start, top_left, PointF::new(50.0, -20.0), free),
            Size::new(350, 320)
        );
        // Never below the minimum, whatever the hints say.
        assert_eq!(
            resized(start, Edges::BOTTOM_RIGHT, PointF::new(-1000.0, -1000.0), free),
            MIN_SIZE
        );
    }

    #[test]
    fn the_edges_not_dragged_stay_put() {
        let origin = PointF::new(100.0, 100.0);
        let start = Size::new(400, 300);
        let top_left = Edges {
            top: true,
            left: true,
            ..Edges::NONE
        };
        assert_eq!(
            anchored(origin, start, top_left, Size::new(350, 320)),
            PointF::new(150.0, 80.0)
        );
        assert_eq!(
            anchored(origin, start, Edges::BOTTOM_RIGHT, Size::new(350, 320)),
            origin
        );
    }

    #[test]
    fn a_maximized_window_comes_out_under_the_pointer() {
        let max = IRect::new(0, 0, 2000, 1000);
        // A quarter across: a quarter across the restored window too.
        assert_eq!(
            unmaximized(max, Size::new(800, 600), PointF::new(500.0, 30.0)),
            IRect::new(300, 0, 800, 600)
        );
        // Held far down: the window's top comes along, half its height above.
        assert_eq!(
            unmaximized(max, Size::new(800, 600), PointF::new(500.0, 900.0)),
            IRect::new(300, 600, 800, 600)
        );
    }
}
