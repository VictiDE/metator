//! Scrolling columns within their windows' size limits (`Layout::set_limits`),
//! through the default layout (gaps 8; the inner layout sees 1912 × 1072
//! at 4, 4; `Gaps` hands it a window's limits a gap larger, for its cell).

use metator::geom::{IRect, PointF};
use metator::layout::columns::distribute;
use metator::layout::{Horizontal, Insertion, Layout, LayoutParams, Limits, Message, default_layout};
use metator::model::WindowId;

use super::{SCREEN, arrange, w};

fn limits(min: (f64, f64), max: (f64, f64)) -> Limits {
    Limits {
        min_w: min.0,
        min_h: min.1,
        max_w: max.0,
        max_h: max.1,
    }
}

fn layout_with(n: u64, of: impl Fn(WindowId) -> Limits) -> Box<dyn Layout> {
    let mut layout = default_layout(&LayoutParams::default());
    for i in 1..=n {
        layout.insert(w(i));
    }
    layout.set_limits(&of);
    layout
}

#[test]
fn distribute_keeps_shares_within_limits() {
    let inf = f64::INFINITY;
    // Nothing held: the shares.
    assert_eq!(distribute(&[1.0, 1.0], &[0.0, 0.0], &[inf, inf], 100.0), [50.0, 50.0]);
    // A minimum takes from the others, who keep their proportions.
    assert_eq!(
        distribute(&[1.0, 2.0, 1.0], &[0.0, 0.0, 60.0], &[inf, inf, inf], 120.0),
        [20.0, 40.0, 60.0]
    );
    // A maximum gives to the others.
    assert_eq!(distribute(&[1.0, 1.0], &[0.0, 0.0], &[10.0, inf], 100.0), [10.0, 90.0]);
    // Giving away to one that then hits its own maximum.
    assert_eq!(
        distribute(&[1.0, 1.0, 1.0], &[0.0, 0.0, 0.0], &[10.0, 40.0, inf], 90.0),
        [10.0, 40.0, 40.0]
    );
    // Both kinds at once: the minimum outweighs.
    let h = distribute(&[1.0, 1.0, 1.0], &[70.0, 0.0, 0.0], &[inf, 20.0, inf], 120.0);
    assert_eq!(h, [70.0, 20.0, 30.0]);
    // Minimums that do not fit: each its minimum's share.
    assert_eq!(distribute(&[1.0, 1.0], &[30.0, 90.0], &[inf, inf], 60.0), [15.0, 45.0]);
    // Maximums that do not fill: each its maximum.
    assert_eq!(distribute(&[1.0, 1.0], &[0.0, 0.0], &[10.0, 20.0], 60.0), [10.0, 20.0]);
}

#[test]
fn without_limits_nothing_changes() {
    let plain = layout_with(3, |_| Limits::NONE);
    let none = default_layout(&LayoutParams::default());
    let mut a = 0.0;
    let mut b = 0.0;
    let mut other = none;
    for i in 1..=3 {
        other.insert(w(i));
    }
    assert_eq!(arrange(&*plain, SCREEN, &mut a), arrange(&*other, SCREEN, &mut b));
    assert_eq!(a, b);
}

#[test]
fn a_column_is_as_wide_as_its_widest_minimum_and_a_resize_starts_from_there() {
    let mut layout = layout_with(2, |id| {
        if id == w(2) {
            limits((1200.0, 0.0), (0.0, 0.0))
        } else {
            Limits::NONE
        }
    });
    let mut scroll = 0.0;
    let tiles = arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(tiles[1].1.w, 1200);
    // A pointer resize of column 2 starts from what is seen, not from its
    // own half (no dead zone while the pointer crosses the difference).
    assert!((layout.column_width(w(2)).unwrap() - 1208.0 / 1912.0).abs() < 1e-9);
    assert_eq!(layout.column_width(w(1)), Some(0.5));
    layout.message(Message::SetColumnWidth(1308.0 / 1912.0));
    let tiles = arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(tiles[1].1.w, 1300);
}

#[test]
fn the_drop_hint_follows_the_rows_as_shown() {
    // Two windows in a column, the first held at 200 high.
    let mut layout = layout_with(2, |id| {
        if id == w(1) {
            limits((0.0, 0.0), (0.0, 200.0))
        } else {
            Limits::NONE
        }
    });
    layout.message(Message::ConsumeIntoColumn(Horizontal::Left));
    layout.insert(w(3));
    layout.set_limits(&|id| {
        if id == w(1) {
            limits((0.0, 0.0), (0.0, 200.0))
        } else {
            Limits::NONE
        }
    });
    let mut scroll = 0.0;
    let tiles = arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(tiles[0].1, IRect::new(8, 8, 948, 200));
    // Dropped just below the first window's middle: between 1 and 2, at the
    // edge where 1 ends.
    let hint = layout.hint(w(3), SCREEN, scroll, PointF::new(400.0, 150.0)).unwrap();
    assert_eq!(hint.insertion, Insertion::InColumn { column: 0, row: 1 });
    assert!(
        (hint.rect.y + hint.rect.h / 2.0 - 212.0).abs() < 1e-9,
        "{:?}",
        hint.rect
    );
}
