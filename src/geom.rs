//! Plain geometry in global logical pixels.
//!
//! Layouts work in `f64` ([`Rect`]) so fractions and gaps add up exactly;
//! what goes to the compositor is whole pixels ([`IRect`]), rounded by edges
//! so that neighbouring rectangles never open or close a one-pixel seam.

/// A point in whole logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Point {
        Point { x, y }
    }
}

/// A size in whole logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Size {
    pub w: i32,
    pub h: i32,
}

impl Size {
    pub const fn new(w: i32, h: i32) -> Size {
        Size { w, h }
    }
}

/// A rectangle in whole logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl IRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> IRect {
        IRect { x, y, w, h }
    }

    pub const fn from_parts(origin: Point, size: Size) -> IRect {
        IRect::new(origin.x, origin.y, size.w, size.h)
    }

    pub const fn origin(self) -> Point {
        Point::new(self.x, self.y)
    }

    pub const fn size(self) -> Size {
        Size::new(self.w, self.h)
    }

    pub const fn right(self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.h
    }

    /// Whether `other` lies entirely inside `self`.
    pub const fn contains_rect(self, other: IRect) -> bool {
        other.x >= self.x && other.y >= self.y && other.right() <= self.right() && other.bottom() <= self.bottom()
    }

    /// The centre, doubled so it stays a whole number.
    pub const fn centre2(self) -> (i64, i64) {
        (2 * self.x as i64 + self.w as i64, 2 * self.y as i64 + self.h as i64)
    }

    pub fn to_rect(self) -> Rect {
        Rect::new(self.x.into(), self.y.into(), self.w.into(), self.h.into())
    }

    /// Whether a point lies inside (left and top edges included, right and
    /// bottom excluded).
    pub fn contains(self, p: PointF) -> bool {
        p.x >= f64::from(self.x)
            && p.y >= f64::from(self.y)
            && p.x < f64::from(self.right())
            && p.y < f64::from(self.bottom())
    }

    pub const fn translated(self, dx: i32, dy: i32) -> IRect {
        IRect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    /// A rectangle of `size` centred on this one.
    pub const fn centred(self, size: Size) -> IRect {
        IRect::new(
            self.x + (self.w - size.w) / 2,
            self.y + (self.h - size.h) / 2,
            size.w,
            size.h,
        )
    }

    /// Moved (and, if larger, shrunk) so it lies inside `area`.
    pub fn clamped_into(self, area: IRect) -> IRect {
        let w = self.w.min(area.w).max(0);
        let h = self.h.min(area.h).max(0);
        let x = self.x.clamp(area.x, area.right() - w);
        let y = self.y.clamp(area.y, area.bottom() - h);
        IRect::new(x, y, w, h)
    }

    /// Where the two rectangles overlap, if they do.
    pub fn intersection(self, other: IRect) -> Option<IRect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        (x1 > x0 && y1 > y0).then(|| IRect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// Whether the two rectangles overlap.
    pub const fn intersects(self, other: IRect) -> bool {
        self.x < other.right() && other.x < self.right() && self.y < other.bottom() && other.y < self.bottom()
    }
}

/// A point with fractional coordinates: the pointer, direct positions.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PointF {
    pub x: f64,
    pub y: f64,
}

impl PointF {
    pub const fn new(x: f64, y: f64) -> PointF {
        PointF { x, y }
    }
}

/// A rectangle with fractional coordinates, as layouts compute it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    /// Shrinks the rectangle by `by` on every side (grows it for a negative
    /// value). The size never goes below zero: a side shorter than `2 × by`
    /// collapses to its middle, so the result stays inside the rectangle.
    pub fn inset(self, by: f64) -> Rect {
        let side = |at: f64, len: f64| {
            let shrunk = len - 2.0 * by;
            if shrunk >= 0.0 {
                (at + by, shrunk)
            } else {
                (at + len / 2.0, 0.0)
            }
        };
        let (x, w) = side(self.x, self.w);
        let (y, h) = side(self.y, self.h);
        Rect::new(x, y, w, h)
    }

    /// Rounds the edges to whole pixels.
    pub fn round(self) -> IRect {
        let x0 = self.x.round();
        let y0 = self.y.round();
        let x1 = (self.x + self.w).round();
        let y1 = (self.y + self.h).round();
        IRect::new(x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32)
    }
}
