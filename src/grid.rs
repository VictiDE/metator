//! The physical pixel grid of an output: where tiles go so that their edges
//! and the gaps between them are whole device pixels.
//!
//! limen keeps every output's scale a multiple of 1/120 and says it exactly
//! (`limen_output_v1.scale`, in 120ths, since the sixth revision of the
//! protocol). A logical coordinate `x` is at physical pixel
//! `(x - output.x) * scale / 120`, so with the whole logical pixels of the
//! protocol the edges that are whole physical pixels lie every
//! `120 / gcd(scale, 120)` logical pixels from the output's position: the
//! grid's [`PixelGrid::step`] (4 at 1.25, 2 at 1.5, 4 at 1.75, 3 at 4/3, 10
//! at 1.1, 1 at an integer scale).
//!
//! [`PixelGrid::snap_tile`] puts a layout's tile on that grid edge by edge:
//! every edge to the nearest grid line, and the gap to a whole number of
//! steps first (a gap that is there stays at least one step), so that two
//! tiles that lay a gap apart lie the snapped gap apart, the same for every
//! pair. Edges inside the usable area stay inside it (its own edges may be
//! off the grid: a bar's exclusive zone at a fractional scale). What the
//! window inside a tile does (its frame's insets, a size of its own) is not
//! the grid's: the tile is the slot, frame included.
//!
//! Behaviour only, after niri's rule that tiles go on physical pixels
//! (`docs/wiki/Development:-Fractional-Layout.md`); niri has fractional
//! logical positions, limen's protocol whole ones, hence the coarser grid.

use crate::geom::{IRect, Point, Rect};

/// How close to a grid line's half a value counts as on it (layout
/// arithmetic in `f64` leaves crumbs).
const EPS: f64 = 1e-6;

/// The grid of one output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelGrid {
    /// The output's position (global logical): where the grid starts.
    pub origin: Point,
    /// Logical pixels between two lines that are whole physical pixels.
    pub step: i32,
}

/// A tile shorter than this many steps on an axis cannot keep its place
/// and size on the grid there ([`PixelGrid::fits`]).
pub const TINY_STEPS: i32 = 3;

/// The scale of an output (in 120ths) that has not said one.
pub const DEFAULT_SCALE: u32 = 120;

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Logical pixels between whole physical pixels at `scale` (in 120ths).
pub fn step_of(scale: u32) -> i32 {
    let scale = scale.max(1);
    (120 / gcd(scale, 120)) as i32
}

impl PixelGrid {
    /// Every logical pixel (an integer scale, or none known).
    pub const WHOLE: PixelGrid = PixelGrid {
        origin: Point::new(0, 0),
        step: 1,
    };

    /// The grid of an output at `origin` with `scale` in 120ths.
    pub fn new(origin: Point, scale: u32) -> PixelGrid {
        PixelGrid {
            origin,
            step: step_of(scale),
        }
    }

    fn nearest(v: f64, origin: i32, step: i32) -> i32 {
        let k = ((v - f64::from(origin)) / f64::from(step) + 0.5 + EPS).floor();
        origin + step * k as i32
    }

    fn floor(v: f64, origin: i32, step: i32) -> i32 {
        let k = ((v - f64::from(origin)) / f64::from(step) + EPS).floor();
        origin + step * k as i32
    }

    fn ceil(v: f64, origin: i32, step: i32) -> i32 {
        let k = ((v - f64::from(origin)) / f64::from(step) - EPS).ceil();
        origin + step * k as i32
    }

    /// Whether `x` (global logical) is on a vertical line of the grid.
    pub fn on_x(&self, x: i32) -> bool {
        (x - self.origin.x).rem_euclid(self.step) == 0
    }

    /// Whether `y` (global logical) is on a horizontal line of the grid.
    pub fn on_y(&self, y: i32) -> bool {
        (y - self.origin.y).rem_euclid(self.step) == 0
    }

    /// Whether every edge of `r` is on the grid.
    pub fn holds(&self, r: IRect) -> bool {
        self.on_x(r.x) && self.on_x(r.right()) && self.on_y(r.y) && self.on_y(r.bottom())
    }

    /// A gap as a whole number of steps: the nearest, and at least one
    /// when there is a gap at all.
    pub fn gap(&self, gap: f64) -> i32 {
        if gap <= EPS {
            return 0;
        }
        let k = (gap / f64::from(self.step) + 0.5).floor().max(1.0);
        self.step * k as i32
    }

    /// A tile of a layout with gaps of `gap`, on the grid: its left and top
    /// edges to the nearest line, its right and bottom edges where the next
    /// tile would start (the nearest line after the gap) less the snapped
    /// gap, so neighbours lie the snapped gap apart; edges that were in
    /// `area` stay in it; at least one step each way.
    ///
    /// At a step of 1 (integer scales) every whole logical pixel is on the
    /// grid: the tile is rounded edge by edge as it always was.
    pub fn snap_tile(&self, tile: Rect, gap: f64, area: IRect) -> IRect {
        if self.step == 1 {
            return tile.round();
        }
        let g = self.gap(gap);
        let axis = |at: f64, len: f64, origin: i32, lo: i32, hi: i32| {
            let mut a = Self::nearest(at, origin, self.step);
            let mut b = Self::nearest(at + len + gap.max(0.0), origin, self.step) - g;
            // Within a pixel of the area counts as in it (layouts' edges
            // computed apart may round a pixel out).
            if at >= f64::from(lo) - 1.0 && a < lo {
                a = Self::ceil(f64::from(lo), origin, self.step);
            }
            if at + len <= f64::from(hi) + 1.0 && b > hi {
                b = Self::floor(f64::from(hi), origin, self.step);
            }
            if b - a < self.step {
                b = a + self.step;
                // A tile of less than a step at the area's far edge: the
                // step goes inward from there.
                if at + len <= f64::from(hi) + 1.0 && b > hi {
                    b = Self::floor(f64::from(hi), origin, self.step);
                    a = b - self.step;
                }
            }
            (a, b - a)
        };
        let (x, w) = axis(tile.x, tile.w, self.origin.x, area.x, area.right());
        let (y, h) = axis(tile.y, tile.h, self.origin.y, area.y, area.bottom());
        IRect::new(x, y, w, h)
    }

    /// Whether a tile `len` long on an axis, of a window whose minimum
    /// there is `min` (0: none), can go on the grid: not when it is a few
    /// steps long (collapsed on a tiny output, [`TINY_STEPS`]), nor within
    /// two steps of the window's minimum (snapping may take up to about two
    /// steps off a tile, an edge to the nearest line and the gap to whole
    /// steps, and a window's minimum wins over the grid). A layout with
    /// such a tile is rounded on that axis as at an integer scale, all of
    /// its tiles alike, so that neighbours never mix the two.
    pub fn fits(&self, len: f64, min: i32) -> bool {
        let step = f64::from(self.step);
        self.step == 1 || len >= f64::from(TINY_STEPS) * step && (min <= 0 || len >= f64::from(min) + 2.0 * step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_of_common_scales() {
        assert_eq!(step_of(120), 1);
        assert_eq!(step_of(240), 1);
        assert_eq!(step_of(150), 4);
        assert_eq!(step_of(180), 2);
        assert_eq!(step_of(210), 4);
        assert_eq!(step_of(160), 3);
        assert_eq!(step_of(132), 10);
        assert_eq!(step_of(144), 5);
        assert_eq!(step_of(0), 120);
    }

    #[test]
    fn neighbours_keep_the_snapped_gap() {
        // 1.25 on an output at x 1920: two columns 8 apart.
        let grid = PixelGrid::new(Point::new(1920, 0), 150);
        let area = IRect::new(1920, 30, 1536, 834);
        let a = Rect::new(1928.0, 38.0, 761.0, 818.0);
        let b = Rect::new(1928.0 + 761.0 + 8.0, 38.0, 755.5, 818.0);
        let (ra, rb) = (grid.snap_tile(a, 8.0, area), grid.snap_tile(b, 8.0, area));
        assert!(grid.holds(ra) && grid.holds(rb), "{ra:?} {rb:?}");
        assert_eq!(rb.x - ra.right(), 8);
        // The bar's edge at 30 is off the grid: the tile stays below it.
        assert!(ra.y >= 30 && ra.bottom() <= area.bottom());
    }

    #[test]
    fn a_gap_stays_a_gap() {
        let grid = PixelGrid::new(Point::new(0, 0), 132);
        assert_eq!(grid.gap(8.0), 10);
        assert_eq!(grid.gap(3.0), 10);
        assert_eq!(grid.gap(0.0), 0);
        assert_eq!(grid.gap(16.0), 20);
        assert_eq!(PixelGrid::WHOLE.gap(7.0), 7);
    }

    #[test]
    fn whole_scales_round_as_before() {
        let r = Rect::new(10.4, 20.6, 100.2, 50.0);
        assert_eq!(
            PixelGrid::WHOLE.snap_tile(r, 0.0, IRect::new(0, 0, 1000, 1000)),
            r.round()
        );
    }
}
