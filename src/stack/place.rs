//! Where a free window appears: a cascade that starts at the centre.
//!
//! The first window is centred in the usable area. Each further one is
//! moved down and to the right by [`CASCADE_STEP`], so windows that arrive
//! together do not hide each other exactly. A position already taken by the
//! top-left corner of another free window is skipped; when the cascade would
//! leave the area, it starts again at the centre.

use crate::geom::{IRect, Point, Size};

/// How far each step of the cascade moves, in logical pixels.
pub const CASCADE_STEP: i32 = 32;

/// The size a free window gets when nothing else says how large it is: half
/// the usable width and three quarters of its height.
pub fn fallback_size(area: IRect) -> Size {
    Size::new(area.w / 2, area.h * 3 / 4)
}

/// Places a window of `size` in `area`, avoiding the positions in
/// `occupied`. The size is clamped to the area.
pub fn cascade(area: IRect, size: Size, occupied: &[Point]) -> IRect {
    let size = Size::new(size.w.clamp(1, area.w.max(1)), size.h.clamp(1, area.h.max(1)));
    let centre = Point::new(area.x + (area.w - size.w) / 2, area.y + (area.h - size.h) / 2);
    let mut step = 0;
    loop {
        let at = Point::new(centre.x + step * CASCADE_STEP, centre.y + step * CASCADE_STEP);
        let rect = IRect::from_parts(at, size);
        if step > 0 && !area.contains_rect(rect) {
            return IRect::from_parts(centre, size);
        }
        if !occupied.contains(&at) {
            return rect;
        }
        step += 1;
    }
}
