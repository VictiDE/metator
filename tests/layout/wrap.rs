//! The gaps wrapper.

use metator::geom::{IRect, Rect};
use metator::layout::{Columns, Gaps, Layout, LayoutParams, Message};

use super::{arrange, w};

fn gaps(gap: f64, outer_gap: f64) -> Gaps<Columns> {
    let mut layout = Gaps::new(Columns::new());
    layout.set_params(&LayoutParams {
        default_width: 0.5,
        gap,
        outer_gap,
        ..LayoutParams::default()
    });
    layout
}

#[test]
fn gap_between_tiles_and_outer_gap_at_the_edges() {
    let mut layout = gaps(10.0, 20.0);
    layout.insert(w(1));
    layout.insert(w(2));
    let mut scroll = 0.0;
    let rects = arrange(&layout, Rect::new(0.0, 0.0, 1000.0, 500.0), &mut scroll);
    assert_eq!(
        rects,
        [
            (w(1), IRect::new(20, 20, 475, 460)),
            (w(2), IRect::new(505, 20, 475, 460))
        ]
    );
}

#[test]
fn a_gap_larger_than_twice_the_outer_gap_still_adds_up() {
    let mut layout = gaps(40.0, 0.0);
    layout.insert(w(1));
    layout.insert(w(2));
    layout.message(Message::ConsumeIntoColumn(metator::layout::Horizontal::Left));
    let mut scroll = 0.0;
    let rects = arrange(&layout, Rect::new(0.0, 0.0, 1000.0, 500.0), &mut scroll);
    // Flush with the edges, 40 between the two rows.
    assert_eq!(rects[0].1.y, 0);
    assert_eq!(rects[1].1.y - rects[0].1.bottom(), 40);
    assert_eq!(rects[1].1.bottom(), 500);
    assert_eq!(rects[0].1.x, 0);
}

#[test]
fn no_gaps_is_the_plain_layout() {
    let mut layout = gaps(0.0, 0.0);
    layout.insert(w(1));
    let mut scroll = 0.0;
    let rects = arrange(&layout, Rect::new(0.0, 0.0, 1000.0, 500.0), &mut scroll);
    assert_eq!(rects, [(w(1), IRect::new(0, 0, 500, 500))]);
}
