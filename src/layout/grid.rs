//! A grid: as many columns as the square root of the number of windows
//! (rounded up), as many rows as needed; cells of a row are equal, and the
//! last row, when it is not full, shares its width among fewer windows.

use crate::geom::Rect;

use super::ordered::{Shape, split_even};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Grid;

/// Columns and rows for `n` windows.
pub fn dimensions(n: usize) -> (usize, usize) {
    let n = n.max(1);
    let columns = (n as f64).sqrt().ceil() as usize;
    (columns, n.div_ceil(columns))
}

impl Shape for Grid {
    fn name(&self) -> &'static str {
        "grid"
    }

    fn rects(&self, n: usize, _active: usize, area: Rect) -> Vec<Rect> {
        let (columns, rows) = dimensions(n);
        let mut out = Vec::with_capacity(n);
        for (row, band) in split_even(area, rows, false).into_iter().enumerate() {
            let in_row = (n - row * columns).min(columns);
            out.extend(split_even(band, in_row, true));
        }
        out
    }
}
