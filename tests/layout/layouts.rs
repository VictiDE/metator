//! The layouts besides scrolling columns, through `layout::make` (gaps 8,
//! outer gaps 8: on a 1920 × 1080 area the inner layout sees 1912 × 1072 at
//! 4, 4 and every tile is shrunk by 4), and what columns gained with them.

use metator::geom::{IRect, PointF};
use metator::layout::{self, Direction, Horizontal, Insertion, Kind, Layout, LayoutParams, Message, Orientation};

use super::{SCREEN, arrange, w};

fn with(kind: Kind, n: u64) -> Box<dyn Layout> {
    let mut layout = layout::make(kind, &LayoutParams::default());
    for i in 1..=n {
        layout.insert(w(i));
    }
    layout
}

fn rects(layout: &dyn Layout) -> Vec<IRect> {
    let mut scroll = 0.0;
    arrange(layout, SCREEN, &mut scroll)
        .into_iter()
        .map(|(_, r)| r)
        .collect()
}

#[test]
fn every_layout_has_its_name_and_comes_by_it() {
    for kind in Kind::ALL {
        assert_eq!(layout::make(kind, &LayoutParams::default()).name(), kind.name());
        assert_eq!(Kind::from_name(kind.name()), Some(kind));
    }
    assert_eq!(Kind::from_name("tabs"), None);
}

#[test]
fn one_window_takes_the_whole_area_in_every_list_layout() {
    for kind in [
        Kind::MasterStack,
        Kind::Monocle,
        Kind::Grid,
        Kind::Spiral,
        Kind::Dwindle,
    ] {
        assert_eq!(rects(&*with(kind, 1)), [IRect::new(8, 8, 1904, 1064)], "{kind:?}");
    }
}

#[test]
fn master_and_stack_puts_the_first_window_beside_the_others() {
    let layout = with(Kind::MasterStack, 3);
    // 0.55 of 1912 for the master; the stack's two share the height.
    assert_eq!(
        rects(&*layout),
        [
            IRect::new(8, 8, 1044, 1064),
            IRect::new(1060, 8, 852, 528),
            IRect::new(1060, 544, 852, 528),
        ]
    );
    let info = layout.info();
    assert_eq!(info.name, "master-stack");
    assert_eq!(
        (info.ratio, info.masters, info.orientation),
        (Some(0.55), Some(1), Some(Orientation::Left))
    );
}

#[test]
fn master_and_stack_ratio_count_and_side_change() {
    let mut layout = with(Kind::MasterStack, 3);
    // grow-column grows the master area.
    assert!(layout.message(Message::ResizeColumn(0.1)));
    assert_eq!(layout.info().ratio.map(|r| (r * 100.0).round()), Some(65.0));
    // Kept in range.
    layout.message(Message::ResizeColumn(1.0));
    assert_eq!(layout.info().ratio, Some(0.9));
    layout.message(Message::ResizeColumn(-0.4));

    // Two masters: they share the master area's height.
    assert!(layout.message(Message::MasterCount(1)));
    let r = rects(&*layout);
    assert_eq!((r[0].x, r[0].h), (8, 528));
    assert_eq!((r[1].x, r[1].y), (8, 544));
    assert_eq!(r[2].h, 1064, "the stack's one window is as high as the area");
    // No master: the stack takes everything.
    layout.message(Message::MasterCount(-5));
    assert_eq!(layout.info().masters, Some(0));
    assert!(rects(&*layout).iter().all(|r| r.w == 1904));
    layout.message(Message::MasterCount(1));

    // A quarter turn puts the master area at the top, its stack side by side.
    assert!(layout.message(Message::Rotate));
    let r = rects(&*layout);
    assert_eq!(layout.info().orientation, Some(Orientation::Top));
    assert_eq!((r[0].x, r[0].y, r[0].w), (8, 8, 1904));
    assert_eq!(r[1].y, r[2].y);
    assert!(r[1].x < r[2].x);
}

#[test]
fn a_pointer_resize_sets_the_ratio_from_either_side() {
    let mut layout = with(Kind::MasterStack, 2);
    assert_eq!(layout.column_width(w(1)), Some(0.55));
    assert!((layout.column_width(w(2)).unwrap() - 0.45).abs() < 1e-9);
    assert_eq!(layout.window_height(w(1)), None, "the ratio is across");
    // The stack window grows to 0.6: the master has 0.4 left.
    layout.set_active(w(2));
    assert!(layout.message(Message::SetColumnWidth(0.6)));
    assert!((layout.info().ratio.unwrap() - 0.4).abs() < 1e-9);
}

#[test]
fn focus_and_swaps_go_by_what_is_beside() {
    let mut layout = with(Kind::MasterStack, 3);
    rects(&*layout);
    assert_eq!(
        layout.neighbour(w(1), Direction::Right),
        Some(w(2)),
        "the stack's top first"
    );
    assert_eq!(layout.neighbour(w(3), Direction::Left), Some(w(1)));
    assert_eq!(layout.neighbour(w(2), Direction::Down), Some(w(3)));
    assert_eq!(layout.neighbour(w(2), Direction::Up), None);
    assert_eq!(layout.neighbour(w(1), Direction::Left), None);

    // The active window (the newest) swaps with the master.
    assert_eq!(layout.active(), Some(w(3)));
    assert!(layout.message(Message::Swap(Direction::Left)));
    assert_eq!(layout.windows(), [w(3), w(2), w(1)]);
    assert_eq!(layout.active(), Some(w(3)), "the window moved, its focus with it");
    // move-column-left / -right swap sideways too.
    assert!(layout.message(Message::MoveColumn(Horizontal::Right)));
    assert_eq!(layout.windows(), [w(2), w(3), w(1)]);
    assert!(
        !layout.message(Message::Swap(Direction::Right)),
        "nothing right of the stack"
    );
}

#[test]
fn monocle_shows_the_active_window_and_hides_the_rest() {
    let mut layout = with(Kind::Monocle, 3);
    let a = layout.arrange(SCREEN, 0.0);
    assert!(a.tiles.iter().all(|t| t.rect.round() == IRect::new(8, 8, 1904, 1064)));
    assert_eq!(a.hidden, [w(1), w(2)]);
    assert_eq!(a.raised, [w(3)]);
    // Left and up go back in the order, right and down on.
    assert_eq!(layout.neighbour(w(3), Direction::Left), Some(w(2)));
    assert_eq!(layout.neighbour(w(2), Direction::Down), Some(w(3)));
    assert_eq!(layout.neighbour(w(3), Direction::Right), None);
    layout.set_active(w(1));
    assert_eq!(layout.arrange(SCREEN, 0.0).hidden, [w(2), w(3)]);
    let info = layout.info();
    assert_eq!((info.index, info.count), (Some(0), 3), "the bar shows 1 / 3");
}

#[test]
fn a_grid_has_as_many_columns_as_the_square_root() {
    assert_eq!(
        rects(&*with(Kind::Grid, 3)),
        [
            IRect::new(8, 8, 948, 528),
            IRect::new(964, 8, 948, 528),
            IRect::new(8, 544, 1904, 528),
        ],
        "the last row shares the width among fewer"
    );
    assert_eq!(
        rects(&*with(Kind::Grid, 6)),
        [
            IRect::new(8, 8, 629, 528),
            IRect::new(645, 8, 630, 528),
            IRect::new(1283, 8, 629, 528),
            IRect::new(8, 544, 629, 528),
            IRect::new(645, 544, 630, 528),
            IRect::new(1283, 544, 629, 528),
        ]
    );
    let layout = with(Kind::Grid, 6);
    rects(&*layout);
    assert_eq!(layout.neighbour(w(2), Direction::Down), Some(w(5)));
    assert_eq!(layout.neighbour(w(6), Direction::Left), Some(w(5)));
}

#[test]
fn spiral_turns_inwards_and_dwindle_goes_to_the_corner() {
    let three = [
        IRect::new(8, 8, 948, 1064),
        IRect::new(964, 8, 948, 528),
        IRect::new(964, 544, 948, 528),
    ];
    assert_eq!(rects(&*with(Kind::Spiral, 3)), three);
    assert_eq!(rects(&*with(Kind::Dwindle, 3)), three);
    // The third window: spiral takes the right part, dwindle the left.
    let spiral = rects(&*with(Kind::Spiral, 4));
    let dwindle = rects(&*with(Kind::Dwindle, 4));
    assert_eq!(spiral[2], IRect::new(1442, 544, 470, 528));
    assert_eq!(spiral[3], IRect::new(964, 544, 470, 528));
    assert_eq!(dwindle[2], IRect::new(964, 544, 470, 528));
    assert_eq!(dwindle[3], IRect::new(1442, 544, 470, 528));

    // The ratio and the first split change.
    let mut layout = with(Kind::Dwindle, 2);
    layout.message(Message::ResizeColumn(0.1));
    assert_eq!(rects(&*layout)[0].w, 1139);
    layout.message(Message::Rotate);
    let r = rects(&*layout);
    assert_eq!((r[0].w, r[1].y), (1904, r[0].y + r[0].h + 8));
}

#[test]
fn a_maximized_window_takes_the_whole_area_above_the_others() {
    let mut layout = with(Kind::Grid, 4);
    layout.set_maximized(&[w(2)]);
    let a = layout.arrange(SCREEN, 0.0);
    assert_eq!(a.tiles[1].rect.round(), IRect::new(8, 8, 1904, 1064));
    assert_eq!(
        a.tiles[0].rect.round(),
        IRect::new(8, 8, 948, 528),
        "the others keep their place"
    );
    assert_eq!(a.raised, [w(2)]);
    layout.set_maximized(&[]);
    assert!(layout.arrange(SCREEN, 0.0).raised.is_empty());
}

#[test]
fn a_dragged_window_takes_the_place_under_the_pointer() {
    let mut layout = with(Kind::Grid, 4);
    // Over the fourth window's cell (bottom right): the dragged first
    // window goes there.
    let hint = layout.hint(w(1), SCREEN, 0.0, PointF::new(1500.0, 800.0)).unwrap();
    assert_eq!(hint.insertion, Insertion::At(3));
    assert_eq!(
        hint.rect.round(),
        IRect::new(964, 544, 948, 528),
        "drawn as the cell it gets"
    );
    layout.remove(w(1));
    layout.insert_at(w(1), hint.insertion);
    assert_eq!(layout.windows(), [w(2), w(3), w(4), w(1)]);
    assert_eq!(layout.active(), Some(w(1)));

    // From another workspace: it pushes the window under the pointer on.
    let hint = layout.hint(w(9), SCREEN, 0.0, PointF::new(100.0, 100.0)).unwrap();
    assert_eq!(hint.insertion, Insertion::At(0));
    layout.insert_at(w(9), hint.insertion);
    assert_eq!(layout.windows()[..2], [w(9), w(2)]);
}

#[test]
fn a_new_layout_takes_the_windows_in_their_order() {
    let mut columns = with(Kind::Columns, 3);
    columns.set_active(w(2));
    let monocle = layout::convert(&*columns, Kind::Monocle, &LayoutParams::default());
    assert_eq!(monocle.windows(), [w(1), w(2), w(3)]);
    assert_eq!(monocle.active(), Some(w(2)));
    let back = layout::convert(&*monocle, Kind::Columns, &LayoutParams::default());
    assert_eq!(back.windows(), [w(1), w(2), w(3)]);
    assert_eq!(back.active(), Some(w(2)));
}

#[test]
fn removing_the_active_window_hands_over_to_the_one_before() {
    let mut layout = with(Kind::MasterStack, 3);
    layout.set_active(w(2));
    assert!(layout.remove(w(2)));
    assert_eq!(layout.active(), Some(w(1)));
    assert!(!layout.remove(w(2)));
    layout.remove(w(1));
    assert_eq!(layout.active(), Some(w(3)));
    layout.remove(w(3));
    assert_eq!(layout.active(), None);
    assert!(layout.arrange(SCREEN, 0.0).tiles.is_empty());
}
