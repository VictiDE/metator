// Parts of this file are adapted from niri (https://github.com/YaLTeR/niri),
// src/layout/scrolling.rs at commit 0e0d706c, Copyright (C) the niri authors, GPL-3.0-or-later.
// Modified for VictiDE by The VictiDE authors, 2026-11-30.

//! Where the view of a strip of scrolling columns goes.
//!
//! Plain functions of the columns' spans on the strip (where each starts and
//! how wide it is, in the layout's own coordinates) and the width of the
//! view; [`super::Columns`] calls them. A scroll offset is how far the view's
//! left edge lies right of the strip's start.
//!
//! - **Following the active column** ([`View::follow`]): `never` scrolls as
//!   little as possible to show it whole, and never shows empty strip beside
//!   the columns when they could fill the view; `always` keeps it in the
//!   middle, also at the strip's ends; `on-overflow` centres it when it does
//!   not fit in the view together with the column focus came from (niri's
//!   rule), else as `never`. With `single` a lone column is kept in the
//!   middle whatever the mode. A column wider than the view is shown from
//!   its left edge.
//! - **Where a flick comes to rest** ([`View::flick`], niri's gesture end):
//!   the snap points are each column's left edge, right edge and centre at
//!   the view's edges or middle (only centres while centring), within the
//!   offsets the view may rest at ([`View::range`]); the one nearest to
//!   where the flick's speed would carry the strip wins, and the column to
//!   focus is the furthest one in the flick's direction (without speed, the
//!   swipe's) that the view then shows whole.
//! - **Rubber band** ([`rubber_band`]): past the offsets it may rest at,
//!   the strip follows the fingers less and less, never more than a limit.

use super::{Centre, Horizontal};

/// A column on the strip: where it starts and how wide it is.
pub type Span = (f64, f64);

/// Half a pixel: what counts as shown whole.
const SLACK: f64 = 0.5;

/// What [`View::minimal`] takes for no difference: an offset worked out as
/// `start + width - view` and added back to the view's width can miss the
/// column's end by a rounding error, which must not move the strip.
const NOISE: f64 = 1e-9;

/// The view of one strip, as the configuration and the area make it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// The width of the view (the area the columns tile).
    pub width: f64,
    pub centre: Centre,
    /// A lone column is kept in the middle (`[columns] centre_single`).
    pub single: bool,
}

impl View {
    /// Whether the active column is kept in the middle with `n` columns.
    pub fn centring(&self, n: usize) -> bool {
        self.centre == Centre::Always || (self.single && n == 1)
    }

    /// The offset that puts a column in the middle of the view (a column
    /// as wide as the view or wider: its left edge at the view's). As wide
    /// as the view, the middle is the left edge, taken as it is: worked
    /// out, `start + width / 2 - width / 2` can come out a rounding error
    /// off `start`, and then the next arrangement (`minimal`, which puts
    /// such a column at `start`) moved the strip by that error, a tile
    /// across a pixel's edge (I-D1; found by the property test on a
    /// 33 × 17 output, regressions.rs).
    pub fn centred(&self, (start, width): Span) -> f64 {
        if width >= self.width {
            start
        } else {
            start + width / 2.0 - self.width / 2.0
        }
    }

    /// The offsets the view may rest at: while centring, from the first
    /// column in the middle to the last one; otherwise from the strip's
    /// start to where its end meets the view's right edge (the strip never
    /// shows empty space beside the columns when they could fill the view).
    pub fn range(&self, spans: &[Span]) -> Option<(f64, f64)> {
        let (first, last) = (spans.first()?, spans.last()?);
        if self.centring(spans.len()) {
            let (a, b) = (self.centred(*first), self.centred(*last));
            Some((a.min(b), a.max(b)))
        } else {
            Some((0.0, (last.0 + last.1 - self.width).max(0.0)))
        }
    }

    fn clamp(&self, spans: &[Span], scroll: f64) -> f64 {
        let total = spans.last().map_or(0.0, |s| s.0 + s.1);
        scroll.clamp(0.0, (total - self.width).max(0.0))
    }

    /// The least scrolling from `scroll` that shows column `active` whole
    /// (a column wider than the view from its left edge), within the range.
    /// What it returns it keeps: `minimal(minimal(s)) == minimal(s)`, so
    /// every way the view is put somewhere ends in an offset the next
    /// arrangement, following the active column, leaves where it is (I-D1).
    pub fn minimal(&self, spans: &[Span], active: usize, scroll: f64) -> f64 {
        let (start, width) = spans[active];
        let mut minimal = scroll;
        if start + width > minimal + self.width + NOISE {
            minimal = start + width - self.width;
        }
        if start < minimal - NOISE || width > self.width {
            minimal = start;
        }
        self.clamp(spans, minimal)
    }

    /// Whether column `i` is shown whole at `scroll`.
    pub fn shows(&self, (start, width): Span, scroll: f64) -> bool {
        start >= scroll - SLACK && start + width <= scroll + self.width + SLACK
    }

    /// Where the view goes from `scroll` for the active column, which focus
    /// reached from `came_from` since the last arrangement (`None`: it did
    /// not move, or from nowhere in particular).
    pub fn follow(&self, spans: &[Span], active: usize, scroll: f64, came_from: Option<Horizontal>) -> f64 {
        let n = spans.len();
        let span = spans[active];
        if self.centring(n) && span.1 <= self.width {
            // Kept in the middle, also at the ends of the strip.
            return self.centred(span);
        }
        let minimal = self.minimal(spans, active, scroll);
        if self.centre != Centre::OnOverflow || span.1 > self.width {
            return minimal;
        }
        // On overflow: centred when it does not fit together with the
        // column on the side focus came from.
        let Some(side) = came_from else {
            return minimal;
        };
        let source = match side {
            Horizontal::Right => (active + 1).min(n - 1),
            Horizontal::Left => active.saturating_sub(1),
        };
        let (a, b) = (spans[source.min(active)], spans[source.max(active)]);
        let together = b.0 + b.1 - a.0;
        if together <= self.width + SLACK {
            minimal
        } else {
            self.clamp(spans, self.centred(span))
        }
    }

    /// The offset that puts the columns shown whole at `scroll` in the
    /// middle of the view together, if the active one is among them; within
    /// the range. `None` while centring (the active column is in the middle
    /// anyway) or when the active column is not shown whole.
    ///
    /// "Shown whole" takes half a pixel of slack ([`SLACK`]), so columns that
    /// together overflow the view by less than that are centred as if they
    /// fitted, and the active one may then stand up to half a pixel past an
    /// edge. The offset is then the least move from there that shows the
    /// active column whole ([`View::minimal`]), the rule the next
    /// arrangement follows: before, that next arrangement moved the strip
    /// the rest of the way, a second update with no input changed the
    /// strip's offset from 0 to -1 (I-D1; 1023 pixels wide, a column of
    /// 507.5 and one of 508, `centre_visible_columns_settles_in_one_update`
    /// in the property regressions).
    pub fn centre_visible(&self, spans: &[Span], active: usize, scroll: f64) -> Option<f64> {
        if self.centring(spans.len()) {
            return None;
        }
        let shown: Vec<usize> = (0..spans.len()).filter(|&i| self.shows(spans[i], scroll)).collect();
        if !shown.contains(&active) {
            return None;
        }
        let (first, last) = (spans[*shown.first()?], spans[*shown.last()?]);
        let middle = (first.0 + last.0 + last.1) / 2.0;
        Some(self.minimal(spans, active, self.clamp(spans, middle - self.width / 2.0)))
    }

    /// The snap points of the strip: an offset and the column it belongs to,
    /// sorted by offset.
    pub fn snaps(&self, spans: &[Span]) -> Vec<(f64, usize)> {
        let n = spans.len();
        let mut snaps = Vec::new();
        if self.centring(n) {
            snaps.extend(spans.iter().enumerate().map(|(i, &s)| (self.centred(s), i)));
        } else {
            let on_overflow = self.centre == Centre::OnOverflow;
            // On overflow, a column that does not fit beside its neighbour is
            // centred rather than aligned with the edge on that side.
            let overflows = |i: usize, other: Option<&Span>| {
                on_overflow && other.is_some_and(|o| o.1 + spans[i].1 > self.width + SLACK)
            };
            for (i, &(start, width)) in spans.iter().enumerate() {
                snaps.push((self.clamp(spans, self.centred((start, width))), i));
                if !overflows(i, spans.get(i + 1)) {
                    snaps.push((self.clamp(spans, start), i));
                }
                if !overflows(i, i.checked_sub(1).and_then(|p| spans.get(p))) {
                    snaps.push((self.clamp(spans, start + width - self.width), i));
                }
            }
        }
        snaps.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        snaps
    }

    /// Where a flick comes to rest: the strip was at `from` when the swipe
    /// began, is at `at` when the fingers leave it, and its speed would
    /// carry it to `to`. Returns the offset to rest at and the column to
    /// focus there: the furthest one shown whole in the direction of the
    /// release (without speed, of the whole swipe).
    pub fn flick(&self, spans: &[Span], from: f64, at: f64, to: f64) -> Option<(f64, usize)> {
        if spans.is_empty() || !from.is_finite() || !at.is_finite() || !to.is_finite() {
            return None;
        }
        let snaps = self.snaps(spans);
        // The first column's left snap and the last one's right snap bound
        // the snaps a flick may reach, unless the strip was let go of
        // beyond them (only centred snaps can lie there).
        let (low, high) = self.range(spans)?;
        let reachable = snaps
            .iter()
            .filter(|(s, _)| (at < low || *s >= low - SLACK) && (at > high || *s <= high + SLACK));
        let &(scroll, nearest) = reachable.min_by(|a, b| (a.0 - to).abs().total_cmp(&(b.0 - to).abs()))?;
        if self.centring(spans.len()) {
            return Some((scroll, nearest));
        }
        // The furthest column in the flick's direction that is shown whole.
        let forward = if (to - at).abs() > SLACK { to > at } else { at >= from };
        let mut column = nearest;
        if forward {
            for (i, &span) in spans.iter().enumerate().skip(nearest + 1) {
                if !self.shows(span, scroll) {
                    break;
                }
                column = i;
            }
        } else {
            for i in (0..nearest).rev() {
                if !self.shows(spans[i], scroll) {
                    break;
                }
                column = i;
            }
        }
        Some((scroll, column))
    }
}

/// How far, in seconds of its speed, a flick carries the strip on after the
/// fingers leave it: the distance a deceleration of 0.997 per millisecond
/// takes to stop it (niri's and GNOME's touchpad swipes).
pub const PROJECTION: f64 = 1.0 / (1000.0 * 0.003_004_509_020_298_06);

/// Where a flick at `speed` (pixels per second) carries the strip from
/// `position`.
pub fn projected(position: f64, speed: f64) -> f64 {
    position + speed * PROJECTION
}

/// How much of the rubber band's limit a pull of 1 takes up at first.
pub const STIFFNESS: f64 = 0.5;

/// Past `low` and `high`, `position` is held back: it moves at most `limit`
/// further, ever more slowly (`limit * (1 - 1 / (1 + x * STIFFNESS / limit))`
/// for a pull of `x`).
pub fn rubber_band(position: f64, low: f64, high: f64, limit: f64) -> f64 {
    let band = |x: f64| {
        if limit <= 0.0 {
            0.0
        } else {
            limit * (1.0 - 1.0 / (1.0 + x * STIFFNESS / limit))
        }
    };
    if position < low {
        low - band(low - position)
    } else if position > high {
        high + band(position - high)
    } else {
        position
    }
}

/// How fast the banded position moves for a pull moving at 1, at
/// `position` (1 within the range, less past it).
pub fn rubber_band_slope(position: f64, low: f64, high: f64, limit: f64) -> f64 {
    let x = if position < low {
        low - position
    } else if position > high {
        position - high
    } else {
        return 1.0;
    };
    if limit <= 0.0 {
        return 0.0;
    }
    let d = limit + x * STIFFNESS;
    STIFFNESS * limit * limit / (d * d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(centre: Centre) -> View {
        View {
            width: 1000.0,
            centre,
            single: false,
        }
    }

    /// Five columns of half the view.
    fn halves() -> Vec<Span> {
        (0..5).map(|i| (f64::from(i) * 500.0, 500.0)).collect()
    }

    #[test]
    fn the_projection_is_a_third_of_a_second() {
        assert!((PROJECTION - 0.3328).abs() < 1e-3, "{PROJECTION}");
        assert_eq!(projected(100.0, 0.0), 100.0);
        assert!((projected(0.0, 3000.0) - 998.5).abs() < 1.0);
    }

    #[test]
    fn the_rubber_band_holds_back_and_never_passes_its_limit() {
        assert_eq!(rubber_band(50.0, 0.0, 100.0, 200.0), 50.0);
        let a = rubber_band(-10.0, 0.0, 100.0, 200.0);
        let b = rubber_band(-100.0, 0.0, 100.0, 200.0);
        let c = rubber_band(-1e9, 0.0, 100.0, 200.0);
        assert!(-10.0 < a && a < 0.0 && b < a && c < b && c > -200.0, "{a} {b} {c}");
        assert!((rubber_band(110.0, 0.0, 100.0, 200.0) - 100.0 - 4.878).abs() < 0.01);
        assert_eq!(rubber_band_slope(50.0, 0.0, 100.0, 200.0), 1.0);
        assert!((rubber_band_slope(-0.0001, 0.0, 100.0, 200.0) - STIFFNESS).abs() < 1e-3);
        assert!(rubber_band_slope(-500.0, 0.0, 100.0, 200.0) < 0.1);
    }

    #[test]
    fn never_scrolls_as_little_as_it_can_within_the_strip() {
        let v = view(Centre::Never);
        let s = halves();
        assert_eq!(v.follow(&s, 0, 0.0, None), 0.0);
        assert_eq!(v.follow(&s, 3, 0.0, Some(Horizontal::Left)), 1000.0);
        assert_eq!(v.follow(&s, 1, 1000.0, Some(Horizontal::Right)), 500.0);
        // Already shown: nothing moves.
        assert_eq!(v.follow(&s, 2, 600.0, Some(Horizontal::Left)), 600.0);
        assert_eq!(v.follow(&s, 2, 700.0, None), 700.0, "shown whole at 700");
        assert_eq!(v.range(&s), Some((0.0, 1500.0)));
    }

    #[test]
    fn on_overflow_centres_a_column_that_does_not_fit_with_the_one_focus_came_from() {
        let v = view(Centre::OnOverflow);
        // Halves fit two by two: scrolled as little as possible.
        assert_eq!(v.follow(&halves(), 3, 0.0, Some(Horizontal::Left)), 1000.0);
        // Columns of 0.6: never two together, so centred.
        let s: Vec<Span> = (0..5).map(|i| (f64::from(i) * 600.0, 600.0)).collect();
        assert_eq!(v.follow(&s, 2, 0.0, Some(Horizontal::Left)), 1500.0 - 500.0);
        // From nowhere in particular (a swipe left it there): as never.
        assert_eq!(v.follow(&s, 2, 1150.0, None), 1150.0);
        // At the strip's start, centring is clamped.
        assert_eq!(v.follow(&s, 0, 1200.0, Some(Horizontal::Right)), 0.0);
    }

    #[test]
    fn always_and_a_single_column_are_kept_in_the_middle() {
        let v = view(Centre::Always);
        assert_eq!(v.follow(&halves(), 0, 0.0, None), -250.0);
        let mut v = view(Centre::Never);
        assert_eq!(v.follow(&[(0.0, 500.0)], 0, 0.0, None), 0.0);
        v.single = true;
        assert_eq!(v.follow(&[(0.0, 500.0)], 0, 0.0, None), -250.0);
        assert_eq!(v.follow(&halves(), 0, 0.0, None), 0.0, "only a lone column");
        // Wider than the view: from its left edge.
        assert_eq!(v.follow(&[(0.0, 1500.0)], 0, 300.0, None), 0.0);
    }

    #[test]
    fn a_flick_lands_on_a_column_edge_and_focuses_the_furthest_column_shown() {
        let v = view(Centre::Never);
        let s = halves();
        // Let go at 730 with no speed: the nearest snap is 750 (column 2's
        // centre, or 1's right edge with 2's left at the middle).
        let (scroll, column) = v.flick(&s, 730.0, 730.0, 730.0).unwrap();
        assert_eq!(scroll, 750.0);
        assert!(column == 1 || column == 2, "{column}");
        // Carried to 980 rightwards: 1000, columns 2 and 3 shown, 3 focused.
        assert_eq!(v.flick(&s, 0.0, 900.0, 980.0), Some((1000.0, 3)));
        // Leftwards to the same place: 2 focused.
        assert_eq!(v.flick(&s, 0.0, 1100.0, 980.0), Some((1000.0, 2)));
        // Without speed, the swipe's own direction decides.
        assert_eq!(v.flick(&s, 0.0, 980.0, 980.0), Some((1000.0, 3)));
        assert_eq!(v.flick(&s, 1500.0, 980.0, 980.0), Some((1000.0, 2)));
        // Far past either end: the end.
        assert_eq!(v.flick(&s, 0.0, 1400.0, 9000.0), Some((1500.0, 4)));
        assert_eq!(v.flick(&s, 0.0, 100.0, -9000.0), Some((0.0, 0)));
        // Every rest is a snap point.
        for at in (-500..2500).step_by(37) {
            for speed in [-4000.0, -800.0, 0.0, 800.0, 4000.0] {
                let at = f64::from(at);
                let (scroll, column) = v.flick(&s, 700.0, at, projected(at, speed)).unwrap();
                assert!(v.snaps(&s).iter().any(|(p, _)| *p == scroll), "{at} {speed}: {scroll}");
                assert!(v.shows(s[column], scroll), "{at} {speed}: {column} at {scroll}");
                assert_eq!(v.follow(&s, column, scroll, None), scroll, "arrange keeps it");
            }
        }
    }

    #[test]
    fn a_centring_flick_lands_on_a_centre() {
        let v = view(Centre::Always);
        let s = halves();
        assert_eq!(v.flick(&s, 0.0, 300.0, 320.0), Some((250.0, 1)));
        assert_eq!(v.flick(&s, 0.0, 300.0, 9000.0), Some((1750.0, 4)));
        assert_eq!(v.range(&s), Some((-250.0, 1750.0)));
    }

    #[test]
    fn nothing_to_flick_or_nonsense_gives_nothing() {
        let v = view(Centre::Never);
        assert_eq!(v.flick(&[], 0.0, 0.0, 0.0), None);
        assert_eq!(v.flick(&halves(), 0.0, f64::NAN, 0.0), None);
        assert_eq!(v.flick(&halves(), 0.0, 0.0, f64::INFINITY), None);
    }

    /// Whatever puts the view somewhere (following the active column in
    /// every mode, centring it once, centring the columns shown), the next
    /// arrangement, which follows the active column from there with focus
    /// come from nowhere, leaves it there (I-D1), with widths that fill the
    /// view to within a pixel either way, odd widths and halves.
    #[test]
    fn every_way_to_put_the_view_is_kept_by_the_next_arrangement() {
        let widths = [
            507.5,
            508.0,
            1015.0,
            1015.5,
            1014.5,
            338.25,
            677.0,
            253.75,
            0.1 * 1015.0,
        ];
        for width in [1015.0, 1023.0, 1000.0, 999.5] {
            for centre in [Centre::Never, Centre::OnOverflow, Centre::Always] {
                for single in [false, true] {
                    let v = View { width, centre, single };
                    for a in widths {
                        for b in widths {
                            for n in 1..=4 {
                                let mut spans = Vec::new();
                                let mut x = 0.0;
                                for i in 0..n {
                                    let w = if i % 2 == 0 { a } else { b };
                                    spans.push((x, w));
                                    x += w;
                                }
                                for active in 0..n {
                                    for from in [-300.0, 0.0, 0.25, 0.5, 333.3, 2000.0] {
                                        let mut puts = Vec::new();
                                        for came in [None, Some(Horizontal::Left), Some(Horizontal::Right)] {
                                            puts.push(v.follow(&spans, active, from, came));
                                        }
                                        let followed = v.follow(&spans, active, from, None);
                                        puts.extend(v.centre_visible(&spans, active, followed));
                                        if spans[active].1 <= width && !v.centring(n) {
                                            puts.push(v.minimal(&spans, active, v.centred(spans[active])));
                                        }
                                        for put in puts {
                                            assert_eq!(
                                                v.follow(&spans, active, put, None),
                                                put,
                                                "{centre:?} single {single} view {width}: {spans:?}, active {active}, from {from}"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn centring_the_columns_shown_whole() {
        let v = view(Centre::Never);
        let s: Vec<Span> = (0..5).map(|i| (f64::from(i) * 400.0, 400.0)).collect();
        // At 400: columns 1 and 2 shown whole (400..1200), 3 in part.
        assert_eq!(v.centre_visible(&s, 1, 400.0), Some(300.0));
        // The active column not shown whole: nothing.
        assert_eq!(v.centre_visible(&s, 3, 400.0), None);
        assert_eq!(view(Centre::Always).centre_visible(&s, 1, 400.0), None);
    }
}
