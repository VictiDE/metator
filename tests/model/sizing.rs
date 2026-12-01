//! Tiled windows sized by their size hints (niri's column sizing, as
//! behaviour): a column is as wide as its windows need and no wider than
//! they can be, the rows of a column share its height within each window's
//! minimum and maximum height, hints that change while a window is open
//! count at once, and a window is never proposed more than its maximum.
//!
//! The screen is 1920 × 1080 with gaps of 8: the layout inside the gaps
//! tiles 1912 × 1072 from (4, 4), and a tile is its cell less 4 each side.

use metator::geom::{IRect, Size};
use metator::layout::{Horizontal, Kind, Message};
use metator::model::{Command, Input, Mode, Model, WindowInfo};

use super::{add, command, model, rect, w};

fn hinted(min: (i32, i32), max: (i32, i32)) -> WindowInfo {
    WindowInfo {
        min_size: Size::new(min.0, min.1),
        max_size: Size::new(max.0, max.1),
        ..WindowInfo::default()
    }
}

fn open(model: &mut Model, n: u64, min: (i32, i32), max: (i32, i32)) {
    model.apply(Input::WindowOpened {
        id: w(n),
        info: hinted(min, max),
    });
}

fn hints(model: &mut Model, n: u64, min: (i32, i32), max: (i32, i32)) {
    model.apply(Input::WindowInfo {
        id: w(n),
        info: hinted(min, max),
    });
}

fn consume_left(model: &mut Model) {
    command(model, Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)));
}

#[test]
fn windows_without_hints_look_as_before() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    consume_left(&mut model);
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 528));
    assert_eq!(rect(&targets, 2), IRect::new(8, 544, 948, 528));
}

/// The study's example: a dialog of the settings kind (not a transient,
/// not of fixed size, so tiled) whose minimum width is more than its
/// column's is no longer cut: its column is as wide as it needs.
#[test]
fn a_wide_window_in_a_narrow_column_is_not_cut() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    open(&mut model, 2, (1200, 0), (0, 0));
    let targets = model.targets();
    let r = rect(&targets, 2);
    assert_eq!(r.size(), Size::new(1200, 1064));
    // Focused, it is shown whole: the strip scrolls by what it is wider.
    assert_eq!((r.x, r.x + r.w), (1912 - 1200, 1912));
    assert_eq!(rect(&targets, 1).size(), Size::new(948, 1064));
    // It commits that size: nothing is clipped.
    model.apply(Input::WindowResized {
        id: w(2),
        size: Size::new(1200, 1064),
    });
    assert_eq!(model.targets().windows[&w(2)].clip, None);

    // Taken into the narrow column of window 1: the shared column takes
    // its width, and both windows are proposed it.
    consume_left(&mut model);
    let targets = model.targets();
    assert_eq!(rect(&targets, 1).w, 1200);
    assert_eq!(rect(&targets, 2).w, 1200);
}

#[test]
fn a_window_with_a_maximum_width_narrows_its_column() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, (0, 0), (600, 0));
    add(&mut model, 2);
    let targets = model.targets();
    // Column 1 is 608 wide (the window and a gap), column 2 starts after it.
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 600, 1064));
    assert_eq!(rect(&targets, 2), IRect::new(4 + 608 + 4, 8, 948, 1064));
}

#[test]
fn a_window_with_a_maximum_height_alone_is_at_the_top_of_its_column() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, (0, 0), (0, 500));
    let r = rect(&model.targets(), 1);
    // Proposed its maximum, not a column's height it cannot fill.
    assert_eq!(r, IRect::new(8, 8, 948, 500));
}

#[test]
fn the_minimum_wins_over_another_windows_maximum() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, (1000, 0), (0, 0));
    open(&mut model, 2, (0, 0), (600, 0));
    consume_left(&mut model);
    let targets = model.targets();
    // The column takes the larger minimum (when max < min, the
    // minimum wins); the other window gets its maximum, in the middle.
    assert_eq!(rect(&targets, 1).w, 1000);
    let r2 = rect(&targets, 2);
    assert_eq!(r2.w, 600);
    assert_eq!(r2.x, 8 + (1000 - 600) / 2);
}

#[test]
fn a_window_of_fixed_size_takes_its_column_to_its_width() {
    let mut model = model(Mode::Scrolling);
    // A window that cannot be resized floats; tiled by hand, its column is
    // exactly its width and the window as tall as it is, at the top.
    open(&mut model, 1, (700, 400), (700, 400));
    command(&mut model, Command::ToggleFloating);
    let r = rect(&model.targets(), 1);
    assert_eq!(r.size(), Size::new(700, 400));
    assert_eq!(r.x, 8);
    assert_eq!(r.y, 8);
}

#[test]
fn preset_widths_are_kept_within_the_hints_and_come_back() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, (800, 0), (0, 0));
    // A third of 1912 is narrower than the window can be.
    command(&mut model, Command::Layout(Message::SetColumnWidth(1.0 / 3.0)));
    assert_eq!(rect(&model.targets(), 1).w, 800);
    // The minimum goes: the third comes back.
    hints(&mut model, 1, (0, 0), (0, 0));
    assert_eq!(rect(&model.targets(), 1).w, (1912.0_f64 / 3.0 - 8.0).round() as i32);
    // Full width by a maximize, within a maximum.
    hints(&mut model, 1, (0, 0), (1500, 0));
    command(&mut model, Command::ToggleMaximize);
    assert_eq!(rect(&model.targets(), 1).w, 1500);
}

#[test]
fn a_minimum_height_in_a_shared_column_takes_from_the_others() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    open(&mut model, 2, (0, 800), (0, 0));
    consume_left(&mut model);
    let targets = model.targets();
    // Window 2's cell is 808; window 1 has the rest, 264.
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 256));
    assert_eq!(rect(&targets, 2), IRect::new(8, 4 + 264 + 4, 948, 800));
}

#[test]
fn the_users_height_shares_are_kept_among_the_others() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    consume_left(&mut model);
    add(&mut model, 3);
    consume_left(&mut model);
    // One column, 1 on top. Window 1 at half the height, 2 and 3 a quarter.
    command(&mut model, Command::FocusWindow(w(1)));
    command(&mut model, Command::Layout(Message::SetWindowHeight(0.5)));
    let targets = model.targets();
    let h = |t: &metator::model::Targets, n| rect(t, n).h;
    assert_eq!((h(&targets, 1), h(&targets, 2), h(&targets, 3)), (528, 260, 260));
    // Window 3 then needs 600: it takes 608 of the column, and 1 and 2 share
    // the 464 left as 2 : 1.
    hints(&mut model, 3, (0, 600), (0, 0));
    let targets = model.targets();
    assert_eq!(h(&targets, 3), 600);
    let (c1, c2) = (f64::from(h(&targets, 1) + 8), f64::from(h(&targets, 2) + 8));
    assert!((c1 + c2 - 464.0).abs() <= 1.0, "{c1} {c2}");
    assert!((c1 / c2 - 2.0).abs() < 0.02, "{c1} {c2}");
    // Its own share is what a pointer resize starts from: what is shown.
    let shown = model
        .workspace(model.window(w(3)).unwrap().workspace)
        .unwrap()
        .layout()
        .window_height(w(3));
    assert!((shown.unwrap() - 608.0 / 1072.0).abs() < 1e-9, "{shown:?}");
}

#[test]
fn maximum_heights_leave_the_rest_to_the_others_and_the_space_below_when_all_are_held() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, (0, 0), (0, 200));
    add(&mut model, 2);
    consume_left(&mut model);
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 200));
    assert_eq!(rect(&targets, 2), IRect::new(8, 4 + 208 + 4, 948, 1072 - 208 - 8));
    // Both held: they stand together at the top of the column, the space
    // below them (as in niri).
    hints(&mut model, 2, (0, 0), (0, 300));
    let targets = model.targets();
    let top = 4;
    assert_eq!(rect(&targets, 1), IRect::new(8, top + 4, 948, 200));
    assert_eq!(rect(&targets, 2), IRect::new(8, top + 208 + 4, 948, 300));
}

#[test]
fn minimums_that_cannot_all_fit_share_the_column_and_are_clipped() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, (0, 700), (0, 0));
    open(&mut model, 2, (0, 900), (0, 0));
    consume_left(&mut model);
    let targets = model.targets();
    let (r1, r2) = (rect(&targets, 1), rect(&targets, 2));
    // Each its minimum's share of the column: 708 : 908 of 1072.
    assert!((f64::from(r1.h + 8) - 1072.0 * 708.0 / 1616.0).abs() <= 1.0, "{r1:?}");
    assert!((f64::from(r2.h + 8) - 1072.0 * 908.0 / 1616.0).abs() <= 1.0, "{r2:?}");
    assert_eq!(r1.y + r1.h + 8, r2.y, "no overlap, the gap between");
    // A window that keeps its minimum is clipped to its slot (I-G2).
    model.apply(Input::WindowResized {
        id: w(2),
        size: Size::new(948, 900),
    });
    let targets = model.targets();
    assert_eq!(targets.windows[&w(2)].clip, Some(Size::new(948, r2.h)));
}

#[test]
fn tabs_take_every_tabs_minimum_width_and_their_own_maximum_height() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, (1100, 0), (0, 0));
    open(&mut model, 2, (0, 0), (0, 400));
    consume_left(&mut model);
    command(&mut model, Command::Layout(Message::ToggleTabbed));
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 1100, 1064));
    let r2 = rect(&targets, 2);
    assert_eq!((r2.w, r2.h), (1100, 400));
    // At the top of the column, as a group of windows at their maximums.
    assert_eq!(r2.y, 8);
}

#[test]
fn a_minimum_that_grows_after_opening_widens_the_column_at_once_and_settles() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    let r = rect(&model.targets(), 2);
    assert_eq!(r.w, 948);
    model.apply(Input::WindowResized {
        id: w(2),
        size: r.size(),
    });
    model.targets();
    // The app learns what it shows and asks for more room (GTK windows
    // do, a moment after they map): an external change, so it gets its
    // proposal whatever it had before.
    hints(&mut model, 2, (1300, 0), (0, 0));
    let r = rect(&model.targets(), 2);
    assert_eq!(r.w, 1300);
    assert!(model.settling(w(2)) <= 1, "{}", model.settling(w(2)));
    // It answers: nothing more is proposed.
    model.apply(Input::WindowResized {
        id: w(2),
        size: r.size(),
    });
    let again = model.targets();
    // (Until then it was centred in its slot at its old width.)
    assert_eq!(rect(&again, 2), IRect::new(1912 - 1300, 8, 1300, 1064));
    assert!(model.settling(w(2)) <= 1);
    // A commit that breaks its own hints is drawn, not chased.
    model.apply(Input::WindowResized {
        id: w(2),
        size: Size::new(900, 1064),
    });
    assert_eq!(rect(&model.targets(), 2).size(), r.size());
    assert!(model.settling(w(2)) <= 1);
}

#[test]
fn hints_beyond_the_output_hold_the_column_at_the_full_width() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, (5000, 3000), (0, 0));
    let r = rect(&model.targets(), 1);
    // Taken at the output's usable area (I-G9); the outer gaps stay.
    assert_eq!(r, IRect::new(8, 8, 1904, 1064));
}

#[test]
fn odd_areas_and_gaps_keep_a_minimum_exact() {
    // 2560 × 1440 at 1.75 is 1463 × 823 logical; gaps of 7.
    let params = metator::layout::LayoutParams {
        gap: 7.0,
        outer_gap: 5.0,
        ..metator::layout::LayoutParams::default()
    };
    let mut model = Model::new(Mode::Scrolling, params);
    model.apply(Input::OutputAdded {
        id: metator::model::OutputId(1),
        key: "DP-1".into(),
        area: IRect::new(0, 0, 1463, 823),
    });
    for n in 1..=4 {
        open(&mut model, n, (377 + n as i32, 211), (0, 0));
    }
    for n in 1..=4 {
        let r = rect(&model.targets(), n);
        assert!(r.w >= 377 + n as i32 && r.h >= 211, "{n}: {r:?}");
    }
}

#[test]
fn other_layouts_propose_at_most_the_maximum_and_keep_their_cells() {
    let mut model = model(Mode::Scrolling);
    command(&mut model, Command::SetLayout(Kind::MasterStack));
    open(&mut model, 1, (0, 0), (500, 400));
    add(&mut model, 2);
    let targets = model.targets();
    let r1 = rect(&targets, 1);
    assert_eq!(r1.size(), Size::new(500, 400));
    let slot = model.window(w(1)).unwrap().slot.unwrap();
    assert_eq!((r1.x, r1.y), (slot.x + (slot.w - 500) / 2, slot.y + (slot.h - 400) / 2));
    // A minimum larger than the cell: the cell is proposed, the window that
    // keeps its minimum is clipped (I-G2), nothing more.
    open(&mut model, 3, (1500, 0), (0, 0));
    let targets = model.targets();
    let slot = model.window(w(3)).unwrap().slot.unwrap();
    assert_eq!(rect(&targets, 3).size(), slot.size());
    model.apply(Input::WindowResized {
        id: w(3),
        size: Size::new(1500, slot.h),
    });
    let targets = model.targets();
    assert_eq!(targets.windows[&w(3)].clip, Some(Size::new(slot.w, slot.h)));
    assert_eq!(rect(&targets, 3).size(), slot.size());
}

/// The dock's minimize and `focus-window` (bring back): the window comes
/// back as a new column next to the active one, sized by its hints as a new
/// window would be, and leaves no width behind when it is minimized.
#[test]
fn a_window_the_dock_brings_back_gets_a_column_its_hints_allow() {
    use metator::model::Request;
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    open(&mut model, 2, (1200, 0), (0, 0));
    add(&mut model, 3);
    model.targets();
    model.apply(Input::Request {
        id: w(2),
        request: Request::Minimize,
    });
    let targets = model.targets();
    assert_eq!(rect(&targets, 1).w, 948);
    assert_eq!(rect(&targets, 3).w, 948);
    command(&mut model, Command::FocusWindow(w(1)));
    command(&mut model, Command::FocusWindow(w(2)));
    let targets = model.targets();
    assert_eq!(model.focus(), Some(w(2)));
    let r = rect(&targets, 2);
    assert_eq!(r.w, 1200, "its minimum: {r:?}");
    assert!(r.x >= 0 && r.x + r.w <= 1920, "shown whole: {r:?}");
    // Its column is next to 1's, before 3's.
    assert!(rect(&targets, 1).x < r.x && r.x < rect(&targets, 3).x);
}
