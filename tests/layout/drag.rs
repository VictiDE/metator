//! What scrolling columns do for maximizing, resizing with the pointer and
//! dragging a window to another place, through the default layout (gaps 8,
//! columns half the width; the inner layout sees 1912 × 1072 at 4, 4).

use metator::geom::{IRect, PointF};
use metator::layout::{Columns, Horizontal, Insertion, Layout, LayoutParams, Message, default_layout};

use super::{SCREEN, arrange, w};

fn layout_with(n: u64) -> Box<dyn Layout> {
    let mut layout = default_layout(&LayoutParams::default());
    for i in 1..=n {
        layout.insert(w(i));
    }
    layout
}

#[test]
fn a_maximized_window_s_column_takes_the_full_width_and_gives_it_back() {
    let mut layout = layout_with(2);
    layout.set_maximized(&[w(2)]);
    let mut scroll = 0.0;
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [
            (w(1), IRect::new(-948, 8, 948, 1064)),
            (w(2), IRect::new(8, 8, 1904, 1064))
        ]
    );
    assert_eq!(layout.column_width(w(2)), Some(0.5), "its own width is kept");

    layout.set_maximized(&[]);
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
fn a_column_s_width_and_a_window_s_height_are_set_directly() {
    let mut layout = layout_with(2);
    layout.message(Message::ConsumeIntoColumn(Horizontal::Left));
    assert_eq!(layout.window_height(w(2)), Some(0.5));
    assert!(layout.message(Message::SetWindowHeight(0.25)));
    let mut scroll = 0.0;
    // 3/4 and 1/4 of 1072, less the gaps.
    assert_eq!(
        arrange(&*layout, SCREEN, &mut scroll),
        [(w(1), IRect::new(8, 8, 948, 796)), (w(2), IRect::new(8, 812, 948, 260))]
    );
    assert_eq!(layout.window_height(w(2)), Some(0.25));
    assert_eq!(layout.window_height(w(1)), Some(0.75));

    // Kept in range.
    layout.message(Message::SetWindowHeight(0.0));
    assert!((layout.window_height(w(2)).unwrap() - 0.05).abs() < 1e-9);
    layout.message(Message::SetColumnWidth(2.0));
    assert_eq!(layout.column_width(w(1)), Some(1.0));
    layout.message(Message::SetColumnWidth(0.0));
    assert_eq!(layout.column_width(w(1)), Some(0.1));

    // A window that joins the column gets the average share.
    layout.insert(w(3));
    layout.message(Message::ConsumeIntoColumn(Horizontal::Left));
    let shares: Vec<f64> = [1, 2, 3].map(|n| layout.window_height(w(n)).unwrap()).to_vec();
    assert!((shares.iter().sum::<f64>() - 1.0).abs() < 1e-9, "{shares:?}");
    assert!((shares[2] - 1.0 / 3.0).abs() < 1e-9, "{shares:?}");
}

#[test]
fn a_dragged_window_s_drop_place_follows_the_pointer() {
    let layout = layout_with(2);
    let at = |x, y| layout.hint(w(2), SCREEN, 0.0, PointF::new(x, y)).unwrap();

    // The left quarter of a column: a new column before it.
    let hint = at(100.0, 500.0);
    assert_eq!(hint.insertion, Insertion::Column(0));
    assert_eq!(hint.rect.x, 0.0, "a bar on the column's left edge");
    assert_eq!(hint.rect.h, 1072.0);
    // The middle: into the column, above or below its window.
    let hint = at(480.0, 500.0);
    assert_eq!(hint.insertion, Insertion::InColumn { column: 0, row: 0 });
    assert_eq!((hint.rect.y, hint.rect.w), (0.0, 956.0));
    let hint = at(480.0, 800.0);
    assert_eq!(hint.insertion, Insertion::InColumn { column: 0, row: 1 });
    assert_eq!(hint.rect.y, 1072.0);
    // Over its own column of one: back where it was. Indices are those of
    // the layout without it.
    assert_eq!(at(1400.0, 500.0).insertion, Insertion::Column(1));
    assert_eq!(at(1918.0, 500.0).insertion, Insertion::Column(1));

    // A window from elsewhere: every place counts.
    let hint = layout.hint(w(9), SCREEN, 0.0, PointF::new(1900.0, 500.0)).unwrap();
    assert_eq!(hint.insertion, Insertion::Column(2));
}

#[test]
fn a_window_is_dropped_into_a_column_or_a_new_one() {
    let mut columns = Columns::new();
    for n in 1..=3 {
        columns.insert(w(n));
    }
    columns.remove(w(3));
    columns.insert_at(w(3), Insertion::InColumn { column: 0, row: 0 });
    assert_eq!(columns.column_windows(), [vec![w(3), w(1)], vec![w(2)]]);
    assert_eq!(columns.active(), Some(w(3)));

    columns.remove(w(1));
    columns.insert_at(w(1), Insertion::Column(2));
    assert_eq!(columns.column_windows(), [vec![w(3)], vec![w(2)], vec![w(1)]]);
    assert_eq!(columns.active(), Some(w(1)));

    // Past the end of the columns: a new one at the end.
    columns.remove(w(2));
    columns.insert_at(w(2), Insertion::InColumn { column: 7, row: 0 });
    assert_eq!(columns.column_windows(), [vec![w(3)], vec![w(1)], vec![w(2)]]);
}
