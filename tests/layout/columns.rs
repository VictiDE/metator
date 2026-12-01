//! Scrolling columns, through the default layout (columns with gaps 8 and
//! outer gaps 8, columns half the width).
//!
//! With those parameters on a 1920 × 1080 area the inner layout sees the area
//! grown in by 4 on each side (1912 × 1072 at 4, 4), so a column is 956 wide
//! on the strip and its window 948 × 1064 after the gap.

use metator::geom::{IRect, Rect};
use metator::layout::{Columns, Direction, Horizontal, Layout, LayoutParams, Message, default_layout};

use super::{SCREEN, arrange, w};

fn layout_with(n: u64) -> Box<dyn Layout> {
    let mut layout = default_layout(&LayoutParams::default());
    for i in 1..=n {
        layout.insert(w(i));
    }
    layout
}

#[test]
fn one_window_fills_the_first_column() {
    let layout = layout_with(1);
    let mut scroll = 0.0;
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [(w(1), IRect::new(8, 8, 948, 1064))]
    );
    assert_eq!(scroll, 0.0);
}

#[test]
fn two_windows_fill_the_screen_with_gaps() {
    let layout = layout_with(2);
    let mut scroll = 0.0;
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [
            (w(1), IRect::new(8, 8, 948, 1064)),
            (w(2), IRect::new(964, 8, 948, 1064))
        ]
    );
    // 8 between the columns and 8 to the right edge.
    assert_eq!(964 - (8 + 948), 8);
    assert_eq!(1920 - (964 + 948), 8);
    assert_eq!(scroll, 0.0);
}

#[test]
fn a_third_window_scrolls_the_strip_to_show_it() {
    let layout = layout_with(3);
    assert_eq!(layout.active(), Some(w(3)));
    let mut scroll = 0.0;
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [
            (w(1), IRect::new(-948, 8, 948, 1064)),
            (w(2), IRect::new(8, 8, 948, 1064)),
            (w(3), IRect::new(964, 8, 948, 1064)),
        ]
    );
    assert_eq!(scroll, 956.0);
}

#[test]
fn focus_moves_between_columns_and_the_view_follows_only_when_needed() {
    let mut layout = layout_with(3);
    let mut scroll = 0.0;
    arrange(&*layout, SCREEN, &mut scroll);

    assert_eq!(layout.neighbour(w(3), Direction::Left), Some(w(2)));
    assert_eq!(layout.neighbour(w(3), Direction::Right), None);
    assert_eq!(layout.neighbour(w(1), Direction::Left), None);
    assert_eq!(layout.neighbour(w(2), Direction::Up), None);

    // The second column is already fully visible: no scrolling.
    layout.set_active(w(2));
    let rects = arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 956.0);
    assert_eq!(rects[1], (w(2), IRect::new(8, 8, 948, 1064)));

    // The first one is not: the strip moves just enough to show it.
    layout.set_active(w(1));
    let rects = arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 0.0);
    assert_eq!(
        rects,
        [
            (w(1), IRect::new(8, 8, 948, 1064)),
            (w(2), IRect::new(964, 8, 948, 1064)),
            (w(3), IRect::new(1920, 8, 948, 1064)),
        ]
    );

    // Back to the right end: the third column ends at the right edge.
    layout.set_active(w(3));
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 956.0);
}

#[test]
fn the_active_column_is_always_fully_visible() {
    let mut layout = layout_with(6);
    let mut scroll = 0.0;
    for active in [6, 1, 4, 2, 5, 3, 6] {
        layout.set_active(w(active));
        let rects = arrange(&*layout, SCREEN, &mut scroll);
        let (_, rect) = rects.iter().find(|(id, _)| *id == w(active)).unwrap();
        assert!(
            rect.x >= 0 && rect.right() <= 1920,
            "column of {active} at {rect:?} is not on screen"
        );
    }
}

#[test]
fn a_new_window_opens_right_of_the_active_column() {
    let mut layout = layout_with(3);
    layout.set_active(w(1));
    layout.insert(w(4));
    assert_eq!(layout.windows(), [w(1), w(4), w(2), w(3)]);
    assert_eq!(layout.active(), Some(w(4)));
}

#[test]
fn windows_share_a_column_vertically() {
    let mut layout = layout_with(2);
    assert!(layout.message(Message::ConsumeIntoColumn(Horizontal::Left)));
    let mut scroll = 0.0;
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [(w(1), IRect::new(8, 8, 948, 528)), (w(2), IRect::new(8, 544, 948, 528))]
    );
    assert_eq!(layout.neighbour(w(2), Direction::Up), Some(w(1)));
    assert_eq!(layout.neighbour(w(1), Direction::Down), Some(w(2)));

    // And leave it again, into a column of its own to the right.
    assert!(layout.message(Message::ExpelFromColumn));
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [
            (w(1), IRect::new(8, 8, 948, 1064)),
            (w(2), IRect::new(964, 8, 948, 1064))
        ]
    );
}

#[test]
fn removing_a_window_closes_its_column_and_focus_goes_left() {
    let mut layout = layout_with(3);
    let mut scroll = 0.0;
    arrange(&*layout, SCREEN, &mut scroll);
    assert!(layout.remove(w(3)));
    assert!(!layout.remove(w(3)));
    assert_eq!(layout.active(), Some(w(2)));
    // The strip no longer needs to scroll: two columns fit.
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [
            (w(1), IRect::new(8, 8, 948, 1064)),
            (w(2), IRect::new(964, 8, 948, 1064))
        ]
    );
    assert_eq!(scroll, 0.0);

    assert!(layout.remove(w(1)));
    assert_eq!(layout.active(), Some(w(2)));
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [(w(2), IRect::new(8, 8, 948, 1064))]
    );

    assert!(layout.remove(w(2)));
    assert_eq!(layout.active(), None);
    assert!(arrange(&*layout, SCREEN, &mut scroll).is_empty());
}

#[test]
fn removing_from_a_shared_column_keeps_the_column() {
    let mut layout = layout_with(3);
    layout.message(Message::ConsumeIntoColumn(Horizontal::Left));
    // Columns: [1], [2, 3]; 3 active.
    layout.remove(w(3));
    assert_eq!(layout.active(), Some(w(2)));
    let mut scroll = 0.0;
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [
            (w(1), IRect::new(8, 8, 948, 1064)),
            (w(2), IRect::new(964, 8, 948, 1064))
        ]
    );
}

#[test]
fn moving_a_column_swaps_it_with_its_neighbour() {
    let mut layout = layout_with(3);
    assert!(layout.message(Message::MoveColumn(Horizontal::Left)));
    assert_eq!(layout.windows(), [w(1), w(3), w(2)]);
    assert!(layout.message(Message::MoveColumn(Horizontal::Left)));
    assert_eq!(layout.windows(), [w(3), w(1), w(2)]);
    assert!(!layout.message(Message::MoveColumn(Horizontal::Left)));
    assert_eq!(layout.active(), Some(w(3)));
}

#[test]
fn resized_columns_keep_their_width_and_others_follow_the_default() {
    let mut layout = layout_with(2);
    assert!(layout.message(Message::ResizeColumn(0.25)));
    layout.set_params(&LayoutParams {
        default_width: 0.25,
        ..LayoutParams::default()
    });
    let mut scroll = 0.0;
    let rects = arrange(&*layout, SCREEN, &mut scroll);
    // Column 1 follows the new default (478 on the strip), column 2 keeps
    // 0.75 (1434).
    assert_eq!(rects[0], (w(1), IRect::new(8, 8, 470, 1064)));
    assert_eq!(rects[1], (w(2), IRect::new(486, 8, 1426, 1064)));
}

#[test]
fn columns_without_gaps_fill_the_area() {
    let mut columns = Columns::new();
    columns.insert(w(1));
    columns.insert(w(2));
    let area = Rect::new(100.0, 50.0, 1000.0, 800.0);
    let arrangement = columns.arrange(area, 0.0);
    let rects: Vec<_> = arrangement.tiles.iter().map(|t| t.rect.round()).collect();
    assert_eq!(rects, [IRect::new(100, 50, 500, 800), IRect::new(600, 50, 500, 800)]);
    assert_eq!(columns.column_windows(), [vec![w(1)], vec![w(2)]]);
}

#[test]
fn a_column_wider_than_the_area_is_shown_from_its_left_edge() {
    let mut columns = Columns::new();
    columns.set_params(&LayoutParams {
        default_width: 1.0,
        ..LayoutParams::default()
    });
    columns.insert(w(1));
    columns.insert(w(2));
    columns.message(Message::ResizeColumn(0.5)); // clamped to 1.0: no change
    let area = Rect::new(0.0, 0.0, 1000.0, 500.0);
    let arrangement = columns.arrange(area, 0.0);
    assert_eq!(arrangement.scroll, 1000.0);
    assert_eq!(arrangement.tiles[1].rect.round(), IRect::new(0, 0, 1000, 500));
}

#[test]
fn consuming_to_the_right_and_resizing_in_steps() {
    let mut layout = layout_with(3);
    layout.set_active(w(1));
    assert!(layout.message(Message::ConsumeIntoColumn(Horizontal::Right)));
    // w1 joined w2's column; nothing further left to take in.
    assert_eq!(layout.neighbour(w(1), Direction::Up), Some(w(2)));
    assert!(!layout.message(Message::ConsumeIntoColumn(Horizontal::Left)));

    // Grow by 0.1 twice from 0.5, then shrink far enough to hit the floor.
    assert!(layout.message(Message::ResizeColumn(0.1)));
    assert!(layout.message(Message::ResizeColumn(0.1)));
    let mut scroll = 0.0;
    let rects = arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(rects[0].1.w, 1330, "0.7 of the 1912 strip, less the gap");
    for _ in 0..10 {
        layout.message(Message::ResizeColumn(-0.1));
    }
    assert!(!layout.message(Message::ResizeColumn(-0.1)), "at the narrowest already");
}

/// A column opened next to the active one and closed again before anything
/// else moved gives the view back where it was, and focus to the column it
/// was opened from; nested ones one by one. A view moved meanwhile (a
/// swipe, `Layout::scrolled`) or focus moved elsewhere stays.
#[test]
fn a_quick_column_gives_the_view_back() {
    let mut layout = layout_with(3);
    let mut scroll = 0.0;
    arrange(&*layout, SCREEN, &mut scroll);
    layout.set_active(w(1));
    arrange(&*layout, SCREEN, &mut scroll);
    layout.set_active(w(2));
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 0.0);
    let shown = arrange(&*layout, SCREEN, &mut scroll);

    layout.insert(w(4));
    arrange(&*layout, SCREEN, &mut scroll);
    layout.insert(w(5));
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 1912.0);
    layout.remove(w(5));
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!((scroll, layout.active()), (956.0, Some(w(4))));
    layout.remove(w(4));
    assert_eq!(arrange(&*layout, SCREEN, &mut scroll), shown);
    assert_eq!(layout.active(), Some(w(2)));

    // A swipe meanwhile: the view stays.
    layout.insert(w(4));
    arrange(&*layout, SCREEN, &mut scroll);
    layout.scrolled(scroll);
    layout.remove(w(4));
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 956.0);

    // Focus elsewhere and back: the view stays.
    let mut layout = layout_with(3);
    let mut scroll = 0.0;
    layout.set_active(w(1));
    arrange(&*layout, SCREEN, &mut scroll);
    layout.set_active(w(2));
    arrange(&*layout, SCREEN, &mut scroll);
    layout.insert(w(4));
    arrange(&*layout, SCREEN, &mut scroll);
    layout.set_active(w(2));
    layout.set_active(w(4));
    layout.remove(w(4));
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 956.0);
}

/// Where a flick comes to rest, through the gaps: on a column's edge at
/// the view's edge (the outer gap from it), and the column to focus.
#[test]
fn a_flick_rests_on_a_column_edge() {
    let layout = layout_with(5);
    let mut scroll = 0.0;
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(layout.scroll_range(SCREEN), Some((0.0, 2868.0)));
    // Let go between columns 2 and 3, a little towards 3: on 3's left edge.
    let (s, focus) = layout.flick(SCREEN, 0.0, 1000.0, 1100.0).unwrap();
    assert_eq!((s, focus), (956.0, w(3)));
    // Not a strip: nothing.
    let grid = metator::layout::make(metator::layout::Kind::Grid, &LayoutParams::default());
    assert_eq!(grid.flick(SCREEN, 0.0, 0.0, 100.0), None);
    assert_eq!(grid.scroll_range(SCREEN), None);
}

/// The strip's ends: focus and the column moved there.
#[test]
fn a_column_moves_to_either_end_or_a_place() {
    let mut layout = layout_with(4);
    layout.set_active(w(2));
    assert!(layout.message(Message::MoveColumnTo(usize::MAX)));
    assert_eq!(layout.windows(), [w(1), w(3), w(4), w(2)]);
    assert!(layout.message(Message::MoveColumnTo(0)));
    assert_eq!(layout.windows(), [w(2), w(1), w(3), w(4)]);
    assert!(!layout.message(Message::MoveColumnTo(0)), "already there");
    assert!(layout.message(Message::MoveColumnTo(2)));
    assert_eq!(layout.windows(), [w(1), w(3), w(2), w(4)]);
    assert_eq!(layout.active(), Some(w(2)));
}

/// Expanding takes the width the columns shown whole leave free, as a
/// fraction of the area: twice the area and twice the gaps give twice
/// every rectangle (I-L5), away from the half pixel that decides whether
/// a column is shown whole (the property leaves expanding out for that:
/// regressions.rs, `an_expanded_column_counts_a_column_half_a_pixel_off_the_view_as_shown`).
#[test]
fn an_expanded_column_scales_with_the_area() {
    let expanded = |scale: f64| {
        let params = LayoutParams {
            default_width: 0.3,
            gap: 8.0 * scale,
            outer_gap: 8.0 * scale,
            ..LayoutParams::default()
        };
        let area = Rect::new(0.0, 0.0, 1000.0 * scale, 700.0 * scale);
        let mut layout = metator::layout::make(metator::layout::Kind::Columns, &params);
        let mut scroll = 0.0;
        for i in 1..=3 {
            layout.insert(w(i));
            scroll = layout.arrange(area, scroll).scroll;
        }
        layout.set_active(w(2));
        scroll = layout.arrange(area, scroll).scroll;
        assert!(layout.message(Message::ExpandColumn));
        layout.arrange(area, scroll)
    };
    let (a, b) = (expanded(1.0), expanded(2.0));
    for (x, y) in a.tiles.iter().zip(&b.tiles) {
        let twice = |p: f64, q: f64| (2.0 * p - q).abs() < 1e-6;
        assert!(
            twice(x.rect.x, y.rect.x)
                && twice(x.rect.y, y.rect.y)
                && twice(x.rect.w, y.rect.w)
                && twice(x.rect.h, y.rect.h),
            "{:?}: {:?} ×2 is not {:?}",
            x.window,
            x.rect,
            y.rect
        );
    }
    // The middle column took the tenth the others left free.
    let middle = a.tiles[1].rect;
    assert!((middle.w + 8.0 - 0.4 * 992.0).abs() < 1e-6, "{middle:?}");
}
