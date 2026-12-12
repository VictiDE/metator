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
    assert_eq!((layout.info().index, layout.info().count), (None, 0));
}

fn columns_with(n: u64, params: LayoutParams) -> Box<dyn Layout> {
    let mut layout = layout::make(Kind::Columns, &params);
    for i in 1..=n {
        layout.insert(w(i));
    }
    layout
}

#[test]
fn a_column_steps_through_the_preset_widths() {
    let mut layout = with(Kind::Columns, 1);
    let width = |layout: &dyn Layout| rects(layout)[0].w;
    assert_eq!(width(&*layout), 948);
    assert!(layout.message(Message::CyclePresetWidth(true)));
    assert_eq!(width(&*layout), 1267, "two thirds");
    layout.message(Message::CyclePresetWidth(true));
    assert_eq!(width(&*layout), 1904, "the full width");
    layout.message(Message::CyclePresetWidth(true));
    assert_eq!(width(&*layout), 629, "round again to a third");
    layout.message(Message::CyclePresetWidth(false));
    assert_eq!(width(&*layout), 1904, "back round to the full width");
    assert_eq!(layout.column_width(w(1)), Some(1.0));

    // Other presets.
    let params = LayoutParams {
        presets: layout::Presets::new(&[0.75, 0.25]),
        ..LayoutParams::default()
    };
    let mut layout = columns_with(1, params);
    layout.message(Message::CyclePresetWidth(true));
    assert_eq!(layout.column_width(w(1)), Some(0.75));
    layout.message(Message::CyclePresetWidth(true));
    assert_eq!(layout.column_width(w(1)), Some(0.25));
}

#[test]
fn the_view_keeps_the_active_column_in_the_middle_when_asked() {
    use metator::layout::Centre;
    // Always: one column of half the width in the middle of the screen.
    let layout = columns_with(
        1,
        LayoutParams {
            centre: Centre::Always,
            ..LayoutParams::default()
        },
    );
    assert_eq!(rects(&*layout), [IRect::new(486, 8, 948, 1064)]);

    // On overflow (niri's rule): centred when the active column does not
    // fit on screen together with the column focus came from, as near the
    // middle as the strip allows; columns of a quarter always fit two by
    // two, so they scroll as never does.
    let narrow = |centre, default_width| LayoutParams {
        default_width,
        centre,
        ..LayoutParams::default()
    };
    for centre in [Centre::Never, Centre::OnOverflow] {
        let mut layout = columns_with(6, narrow(centre, 0.25));
        layout.set_active(w(4));
        assert_eq!(layout.arrange(SCREEN, 0.0).scroll, 0.0, "{centre:?}: the fourth fits");
        layout.set_active(w(5));
        assert_eq!(layout.arrange(SCREEN, 0.0).scroll, 478.0, "{centre:?}");
    }
    // Columns of 0.6 never fit two together: focus moving left centres the
    // column it reaches (1147.2 wide in the middle of 1912), where never
    // shows it from the view's left edge.
    for (centre, scroll) in [(Centre::Never, 2294.4), (Centre::OnOverflow, 1912.0)] {
        let mut layout = columns_with(4, narrow(centre, 0.6));
        let at_end = layout.arrange(SCREEN, 0.0).scroll;
        layout.set_active(w(3));
        let s = layout.arrange(SCREEN, at_end).scroll;
        assert!((s - scroll).abs() < 1e-6, "{centre:?}: {s}");
        // A window opened without focus (the active column set back before
        // the next arrangement) moves nothing.
        layout.insert(w(9));
        layout.set_active(w(3));
        assert_eq!(layout.arrange(SCREEN, s).scroll, s, "{centre:?}");
    }

    // centre-column, once.
    let mut layout = with(Kind::Columns, 3);
    let mut scroll = 0.0;
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 956.0);
    layout.set_active(w(2));
    assert!(layout.message(Message::CentreColumn));
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 478.0);
    arrange(&*layout, SCREEN, &mut scroll);
    assert_eq!(scroll, 478.0, "it stays there");
}

#[test]
fn a_window_steps_through_the_preset_heights_in_its_column() {
    let params = LayoutParams {
        height_presets: layout::Presets::new(&[0.5, 0.667, 1.0]),
        ..LayoutParams::default()
    };
    let mut layout = columns_with(2, params);
    assert!(!layout.message(Message::CyclePresetHeight(true)), "alone in its column");
    layout.message(Message::ConsumeIntoColumn(Horizontal::Left));
    let h = |l: &dyn Layout| l.window_height(w(2)).unwrap();
    assert!((h(&*layout) - 0.5).abs() < 1e-9);
    assert!(layout.message(Message::CyclePresetHeight(true)));
    assert!((h(&*layout) - 0.667).abs() < 1e-9);
    assert!(
        (layout.window_height(w(1)).unwrap() - 0.333).abs() < 1e-9,
        "the other takes the rest"
    );
    // The whole height is what the other window leaves it.
    assert!(layout.message(Message::CyclePresetHeight(true)));
    assert!((h(&*layout) - 0.95).abs() < 1e-9);
    assert!(layout.message(Message::CyclePresetHeight(true)), "round again");
    assert!((h(&*layout) - 0.5).abs() < 1e-9);
    assert!(layout.message(Message::CyclePresetHeight(false)), "and back round");
    assert!((h(&*layout) - 0.95).abs() < 1e-9);
    assert!(layout.message(Message::CyclePresetHeight(false)));
    assert!((h(&*layout) - 0.667).abs() < 1e-9);
    // Tabs have no heights.
    layout.message(Message::ToggleTabbed);
    assert!(!layout.message(Message::CyclePresetHeight(true)));
}

#[test]
fn a_tabbed_column_shows_one_window_and_names_them_all() {
    let mut layout = with(Kind::Columns, 3);
    layout.message(Message::ConsumeIntoColumn(Horizontal::Left));
    assert_eq!(layout.tabs(w(3)), None);
    assert!(layout.message(Message::ToggleTabbed));
    let a = layout.arrange(SCREEN, 0.0);
    let r: Vec<IRect> = a.tiles.iter().map(|t| t.rect.round()).collect();
    assert_eq!(r[1], r[2], "both as large as the column");
    assert_eq!(r[1].h, 1064);
    assert_eq!(a.hidden, [w(2)]);
    let tabs = layout.tabs(w(2)).unwrap();
    assert_eq!((tabs.windows, tabs.active), (vec![w(2), w(3)], 1));
    assert!(layout.info().tabbed);
    // Up and down go from tab to tab.
    assert_eq!(layout.neighbour(w(3), Direction::Up), Some(w(2)));
    layout.set_active(w(2));
    assert_eq!(layout.arrange(SCREEN, 0.0).hidden, [w(3)]);
    // A height share means nothing in tabs.
    assert!(!layout.message(Message::SetWindowHeight(0.3)));
    // Stacked again.
    layout.message(Message::ToggleTabbed);
    assert!(layout.arrange(SCREEN, 0.0).hidden.is_empty());
    assert_eq!(layout.group(w(2)), [w(2), w(3)], "a column moves as one");
}

#[test]
fn a_window_swaps_with_the_one_above_or_below_in_its_column() {
    let mut layout = with(Kind::Columns, 2);
    layout.message(Message::ConsumeIntoColumn(Horizontal::Left));
    assert_eq!(layout.windows(), [w(1), w(2)]);
    assert!(layout.message(Message::Swap(Direction::Up)));
    assert_eq!(layout.windows(), [w(2), w(1)]);
    assert_eq!(layout.active(), Some(w(2)));
    assert!(!layout.message(Message::Swap(Direction::Up)));
    assert!(layout.message(Message::Swap(Direction::Down)));
    assert_eq!(layout.windows(), [w(1), w(2)]);
}
