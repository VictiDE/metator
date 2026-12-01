//! The strip's rules through the model: a flick comes to rest on a snap
//! point; the view goes back after a quick window closes (and not after the
//! user moved it); centring a lone column and on overflow; and the actions
//! that came from niri's verbs, on the strip, in the other layouts and in
//! stacking mode.
//!
//! The geometry: a 1920 × 1080 output, gaps 8, columns of half the width.
//! The layout sees the area grown in by 4 (1912 wide), so a column is 956
//! wide on the strip and the view scrolls by 956 per column.

use metator::geom::IRect;
use metator::layout::{Centre, Direction, Horizontal, Kind, LayoutParams, Message};
use metator::model::{Command, Input, Mode, Model, OutputId, OutputSide, Vertical};

use super::{SCREEN, add, close, command, model, rect, w};

fn cmd(model: &mut Model, c: Command) {
    command(model, c);
    model.targets();
}

fn open(model: &mut Model, n: u64) {
    add(model, n);
    model.targets();
}

fn shut(model: &mut Model, n: u64) {
    close(model, n);
    model.targets();
}

fn scroll(model: &Model) -> f64 {
    let o = &model.outputs()[0];
    o.workspaces[o.active].scroll
}

/// Windows 1 to `n`, each in its own column, the last focused.
fn strip(n: u64) -> Model {
    let mut m = model(Mode::Scrolling);
    for i in 1..=n {
        open(&mut m, i);
    }
    m
}

// Going back after a quick window -----------------------------------------

/// Windows 1, 2, 3, the view on 1 and 2 with 2 focused.
fn on_the_second_of_three() -> Model {
    let mut m = strip(3);
    assert_eq!(scroll(&m), 956.0);
    cmd(&mut m, Command::Focus(Direction::Left));
    cmd(&mut m, Command::Focus(Direction::Left));
    cmd(&mut m, Command::Focus(Direction::Right));
    assert_eq!((scroll(&m), m.focus()), (0.0, Some(w(2))));
    m
}

#[test]
fn a_window_that_opens_and_closes_gives_the_view_back() {
    let mut m = on_the_second_of_three();
    open(&mut m, 4);
    assert_eq!((scroll(&m), m.focus()), (956.0, Some(w(4))), "the view followed it");
    shut(&mut m, 4);
    assert_eq!(m.focus(), Some(w(2)));
    assert_eq!(scroll(&m), 0.0, "back where it was, not just where 2 is shown");
    assert_eq!(rect(&m.targets(), 1).x, 8);
}

#[test]
fn the_view_stays_where_the_user_scrolled_it() {
    // A swipe meanwhile.
    let mut m = on_the_second_of_three();
    open(&mut m, 4);
    cmd(
        &mut m,
        Command::FlickStrip {
            moved: 0.0,
            projected: 0.0,
        },
    );
    assert_eq!(scroll(&m), 956.0);
    shut(&mut m, 4);
    assert_eq!(scroll(&m), 956.0, "no jump back after a swipe");

    // Focus elsewhere and back meanwhile.
    let mut m = on_the_second_of_three();
    open(&mut m, 4);
    cmd(&mut m, Command::Focus(Direction::Right));
    cmd(&mut m, Command::Focus(Direction::Left));
    assert_eq!(m.focus(), Some(w(4)));
    shut(&mut m, 4);
    assert_eq!(scroll(&m), 956.0, "no jump back after focus moved");

    // The column moved meanwhile.
    let mut m = on_the_second_of_three();
    open(&mut m, 4);
    cmd(&mut m, Command::MoveColumn(Horizontal::Right));
    shut(&mut m, 4);
    assert_ne!(scroll(&m), 0.0, "no jump back after the column moved");
}

#[test]
fn nested_quick_windows_give_the_view_back_one_by_one() {
    let mut m = on_the_second_of_three();
    open(&mut m, 4);
    assert_eq!(scroll(&m), 956.0);
    open(&mut m, 5);
    assert_eq!(scroll(&m), 1912.0);
    shut(&mut m, 5);
    assert_eq!((scroll(&m), m.focus()), (956.0, Some(w(4))));
    shut(&mut m, 4);
    assert_eq!((scroll(&m), m.focus()), (0.0, Some(w(2))));
}

#[test]
fn a_quick_window_that_was_resized_still_gives_the_view_back() {
    let mut m = on_the_second_of_three();
    open(&mut m, 4);
    cmd(&mut m, Command::Layout(Message::CyclePresetWidth(true)));
    shut(&mut m, 4);
    assert_eq!((scroll(&m), m.focus()), (0.0, Some(w(2))));
}

// Flicks ----------------------------------------------------------------

fn snapped(m: &mut Model) -> bool {
    // Every column edge of a shown tile lies on the view's edges or the
    // column is wholly off it or in the middle: a rest on a snap point
    // shows the focused column whole.
    let t = m.targets();
    let f = m.focus().unwrap();
    let r = t.windows[&f].rect.unwrap();
    r.x >= SCREEN.x && r.x + r.w <= SCREEN.x + SCREEN.w
}

#[test]
fn a_flick_comes_to_rest_on_a_column_edge() {
    let mut m = strip(5);
    assert_eq!(scroll(&m), 2868.0);
    // Let go a third of a column to the right of a rest, slowly: back to
    // the nearest edge.
    cmd(
        &mut m,
        Command::FlickStrip {
            moved: 300.0,
            projected: 330.0,
        },
    );
    let s = scroll(&m);
    assert!(s == 2868.0 || s == 2390.0, "a snap point: {s}");
    assert!(snapped(&mut m));
    // A fast flick to the left: far along, at a column's edge.
    cmd(
        &mut m,
        Command::FlickStrip {
            moved: 400.0,
            projected: 2400.0,
        },
    );
    let s = scroll(&m);
    assert_eq!(s % 478.0, 0.0, "an edge or a centre: {s}");
    assert!(s < 2390.0, "carried on: {s}");
    assert!(snapped(&mut m));
    // Past the start: the start.
    cmd(
        &mut m,
        Command::FlickStrip {
            moved: 9000.0,
            projected: 20000.0,
        },
    );
    assert_eq!((scroll(&m), m.focus()), (0.0, Some(w(1))));
    // Past the end: the end, the last column focused.
    cmd(
        &mut m,
        Command::FlickStrip {
            moved: -9000.0,
            projected: -20000.0,
        },
    );
    assert_eq!((scroll(&m), m.focus()), (3824.0 - 956.0, Some(w(5))));
    // The old command is a flick without speed.
    cmd(&mut m, Command::ScrollStrip(500.0));
    assert_eq!(scroll(&m) % 478.0, 0.0);
}

#[test]
fn every_flick_rests_where_arranging_again_keeps_it() {
    for centre in [Centre::Never, Centre::Always, Centre::OnOverflow] {
        let mut m = Model::new(
            Mode::Scrolling,
            LayoutParams {
                centre,
                ..LayoutParams::default()
            },
        );
        m.apply(Input::OutputAdded {
            id: OutputId(1),
            key: "DP-1".into(),
            area: SCREEN,
        });
        for i in 1..=4 {
            open(&mut m, i);
        }
        cmd(&mut m, Command::Layout(Message::CyclePresetWidth(true)));
        for (moved, projected) in [(100.0, 150.0), (-700.0, -2500.0), (1300.0, 1290.0), (37.0, 3000.0)] {
            cmd(&mut m, Command::FlickStrip { moved, projected });
            let s = scroll(&m);
            let again = m.targets();
            assert_eq!(scroll(&m), s, "{centre:?} {moved} {projected}");
            let f = m.focus().unwrap();
            let r = again.windows[&f].rect.unwrap();
            assert!(
                r.x >= 0 && r.x + r.w <= 1920,
                "{centre:?}: the focused column shown whole: {r:?}"
            );
        }
    }
}

#[test]
fn a_flick_does_nothing_outside_a_strip() {
    let mut m = strip(3);
    cmd(&mut m, Command::SetLayout(Kind::MasterStack));
    let before = m.targets();
    cmd(
        &mut m,
        Command::FlickStrip {
            moved: 500.0,
            projected: 900.0,
        },
    );
    assert_eq!(m.targets(), before);
    let mut m = strip(3);
    super::toggle_stacking(&mut m);
    let before = m.targets();
    cmd(
        &mut m,
        Command::FlickStrip {
            moved: 500.0,
            projected: 900.0,
        },
    );
    assert_eq!(m.targets(), before);
}

// Centring ----------------------------------------------------------------

fn with(params: LayoutParams) -> Model {
    let mut m = Model::new(Mode::Scrolling, params);
    m.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-1".into(),
        area: SCREEN,
    });
    m
}

#[test]
fn a_lone_column_is_in_the_middle_with_centre_single() {
    let mut m = with(LayoutParams {
        centre_single: true,
        ..LayoutParams::default()
    });
    open(&mut m, 1);
    // 948 wide in the middle of 1920.
    assert_eq!(rect(&m.targets(), 1), IRect::new(486, 8, 948, 1064));
    open(&mut m, 2);
    assert_eq!(rect(&m.targets(), 1).x, 8, "two columns: as never");
    // Off by default: at the left.
    let mut m = strip(1);
    assert_eq!(rect(&m.targets(), 1).x, 8);
}

#[test]
fn on_overflow_centres_a_column_that_does_not_fit_with_the_previous_one() {
    let mut m = with(LayoutParams {
        centre: Centre::OnOverflow,
        default_width: 0.6,
        ..LayoutParams::default()
    });
    for i in 1..=4 {
        open(&mut m, i);
    }
    // Columns of 0.6 never fit two together: the focused one is centred
    // (as near the middle as the strip's end allows).
    for n in [3, 2] {
        cmd(&mut m, Command::Focus(Direction::Left));
        let r = rect(&m.targets(), n);
        assert!((r.x + r.w / 2 - 960).abs() <= 1, "{n}: {r:?}");
    }
    // Never: scrolled as little as possible, to the left edge.
    let mut m = with(LayoutParams {
        default_width: 0.6,
        ..LayoutParams::default()
    });
    for i in 1..=4 {
        open(&mut m, i);
    }
    cmd(&mut m, Command::Focus(Direction::Left));
    assert_eq!(rect(&m.targets(), 3).x, 8);
    // Halves fit two together: scrolled as little as possible.
    let mut m = with(LayoutParams {
        centre: Centre::OnOverflow,
        ..LayoutParams::default()
    });
    for i in 1..=4 {
        open(&mut m, i);
    }
    assert_eq!(rect(&m.targets(), 4).x, 964);
}

// The actions -------------------------------------------------------------

#[test]
fn the_ends_of_the_strip_and_a_column_by_number() {
    let mut m = strip(5);
    cmd(&mut m, Command::FocusColumnEnd(false));
    assert_eq!((m.focus(), scroll(&m)), (Some(w(1)), 0.0));
    cmd(&mut m, Command::FocusColumnEnd(true));
    assert_eq!(m.focus(), Some(w(5)));
    cmd(&mut m, Command::FocusColumn(3));
    assert_eq!(m.focus(), Some(w(3)));
    cmd(&mut m, Command::FocusColumn(0));
    cmd(&mut m, Command::FocusColumn(99));
    assert_eq!(m.focus(), Some(w(3)), "no such column: nothing");
    // Round the ends.
    cmd(&mut m, Command::FocusColumnEnd(true));
    cmd(&mut m, Command::FocusWrap(Horizontal::Right));
    assert_eq!(m.focus(), Some(w(1)));
    cmd(&mut m, Command::FocusWrap(Horizontal::Left));
    assert_eq!(m.focus(), Some(w(5)));
    // Moving the column to the ends and to a place.
    cmd(&mut m, Command::FocusColumn(2));
    cmd(&mut m, Command::Layout(Message::MoveColumnTo(usize::MAX)));
    cmd(&mut m, Command::FocusColumnEnd(true));
    assert_eq!(m.focus(), Some(w(2)), "2 is last now");
    cmd(&mut m, Command::Layout(Message::MoveColumnTo(0)));
    cmd(&mut m, Command::FocusColumnEnd(false));
    assert_eq!(m.focus(), Some(w(2)));
    // In a list layout: the first and last windows.
    let mut m = strip(4);
    cmd(&mut m, Command::SetLayout(Kind::MasterStack));
    cmd(&mut m, Command::FocusColumnEnd(false));
    assert_eq!(m.focus(), Some(w(1)));
    cmd(&mut m, Command::FocusColumn(3));
    assert_eq!(m.focus(), Some(w(3)));
    // In stacking mode: nothing.
    super::toggle_stacking(&mut m);
    cmd(&mut m, Command::FocusColumnEnd(false));
    assert_eq!(m.focus(), Some(w(3)));
}

#[test]
fn a_column_in_a_column_focuses_its_shown_window() {
    let mut m = strip(3);
    cmd(&mut m, Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)));
    cmd(&mut m, Command::FocusColumnEnd(false));
    cmd(&mut m, Command::FocusColumnEnd(true));
    assert_eq!(m.focus(), Some(w(3)), "the window of that column that was active");
    cmd(&mut m, Command::FocusColumnEdge(false));
    assert_eq!(m.focus(), Some(w(2)));
    cmd(&mut m, Command::FocusColumnEdge(true));
    assert_eq!(m.focus(), Some(w(3)));
    cmd(&mut m, Command::FocusRound(Vertical::Down));
    assert_eq!(m.focus(), Some(w(2)), "from the bottom round to the top");
    cmd(&mut m, Command::FocusRound(Vertical::Up));
    assert_eq!(m.focus(), Some(w(3)));
    cmd(&mut m, Command::FocusEither(Direction::Up, Direction::Left));
    assert_eq!(m.focus(), Some(w(2)));
    cmd(&mut m, Command::FocusEither(Direction::Up, Direction::Left));
    assert_eq!(m.focus(), Some(w(1)), "nothing above: left");
}

#[test]
fn consume_or_expel_takes_a_window_out_or_in() {
    let mut m = strip(3);
    // 3 alone: it joins 2's column.
    cmd(&mut m, Command::Layout(Message::ConsumeOrExpel(Horizontal::Left)));
    let t = m.targets();
    assert_eq!(rect(&t, 3).x, rect(&t, 2).x);
    // Now it shares the column: out again, to the left of it.
    cmd(&mut m, Command::Layout(Message::ConsumeOrExpel(Horizontal::Left)));
    let t = m.targets();
    assert!(rect(&t, 3).x < rect(&t, 2).x, "{:?} {:?}", rect(&t, 3), rect(&t, 2));
    assert_eq!(m.focus(), Some(w(3)));
}

#[test]
fn floating_windows_are_reached_from_the_keyboard() {
    let mut m = strip(3);
    cmd(&mut m, Command::ToggleFloating);
    assert_eq!(m.focus(), Some(w(3)));
    cmd(&mut m, Command::FocusWindow(w(2)));
    cmd(&mut m, Command::FocusFloating);
    assert_eq!(m.focus(), Some(w(3)), "the floating window from a tiled one");
    cmd(&mut m, Command::FocusTiling);
    assert_eq!(m.focus(), Some(w(2)), "back to the tiled one that had focus");
    cmd(&mut m, Command::SwitchFocusFloatingTiling);
    assert_eq!(m.focus(), Some(w(3)));
    cmd(&mut m, Command::SwitchFocusFloatingTiling);
    assert_eq!(m.focus(), Some(w(2)));
    // focus-left from a tiled window never reaches it (the reason for these).
    cmd(&mut m, Command::Focus(Direction::Right));
    assert_eq!(m.focus(), Some(w(2)));
    // Without floating windows: nothing.
    cmd(&mut m, Command::SetFloating(false));
    let mut m = strip(2);
    cmd(&mut m, Command::FocusFloating);
    assert_eq!(m.focus(), Some(w(2)));
    // Setting what is set does nothing; the other way floats it.
    cmd(&mut m, Command::SetFloating(false));
    assert!(!m.window(w(2)).unwrap().floating);
    cmd(&mut m, Command::SetFloating(true));
    assert!(m.window(w(2)).unwrap().floating);
    cmd(&mut m, Command::SetFloating(true));
    assert!(m.window(w(2)).unwrap().floating);
    // Stacking mode: every window is free; nothing to switch.
    super::toggle_stacking(&mut m);
    cmd(&mut m, Command::FocusWindow(w(1)));
    cmd(&mut m, Command::FocusFloating);
    assert_eq!(m.focus(), Some(w(1)));
}

#[test]
fn focus_across_the_strips_edge_to_the_workspace_below() {
    let mut m = strip(2);
    cmd(&mut m, Command::FocusOrWorkspace(Vertical::Down));
    assert_eq!(m.outputs()[0].active, 1, "the workspace below");
    assert_eq!(m.focus(), None);
    cmd(&mut m, Command::FocusOrWorkspace(Vertical::Up));
    assert_eq!((m.outputs()[0].active, m.focus()), (0, Some(w(2))));
    // In a column of two, up and down go between them first.
    cmd(&mut m, Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)));
    cmd(&mut m, Command::FocusOrWorkspace(Vertical::Up));
    assert_eq!((m.outputs()[0].active, m.focus()), (0, Some(w(1))));
}

/// Two outputs: DP-1 on the left, DP-2 on the right, HDMI-1 below DP-1.
fn three_outputs() -> Model {
    let mut m = strip(2);
    m.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "DP-2".into(),
        area: IRect::new(1920, 0, 1920, 1080),
    });
    m.apply(Input::OutputAdded {
        id: OutputId(3),
        key: "HDMI-1".into(),
        area: IRect::new(0, 1080, 1920, 1080),
    });
    m.targets();
    m
}

fn output_of(m: &Model, n: u64) -> OutputId {
    m.output_of(m.window(w(n)).unwrap().workspace).unwrap().id
}

#[test]
fn outputs_beside_above_below_next_and_previous() {
    let mut m = three_outputs();
    cmd(&mut m, Command::FocusOrOutput(Direction::Right));
    assert_eq!(
        m.focused_output(),
        Some(OutputId(2)),
        "no window to the right: the output"
    );
    // Left to right, then top to bottom: DP-1, HDMI-1, DP-2.
    cmd(&mut m, Command::FocusOutputTo(OutputSide::Previous));
    assert_eq!(m.focused_output(), Some(OutputId(3)));
    cmd(&mut m, Command::FocusOutputTo(OutputSide::Up));
    assert_eq!((m.focused_output(), m.focus()), (Some(OutputId(1)), Some(w(2))));
    cmd(&mut m, Command::FocusOutputTo(OutputSide::Down));
    assert_eq!(m.focused_output(), Some(OutputId(3)));
    cmd(&mut m, Command::FocusOutputTo(OutputSide::Next));
    assert_eq!(m.focused_output(), Some(OutputId(2)));
    cmd(&mut m, Command::FocusOutputTo(OutputSide::Next));
    assert_eq!(m.focused_output(), Some(OutputId(1)), "round");

    cmd(&mut m, Command::MoveWindowToOutputTo(OutputSide::Down));
    assert_eq!((output_of(&m, 2), m.focus()), (OutputId(3), Some(w(2))));
    cmd(&mut m, Command::MoveColumnToOutputTo(OutputSide::Next));
    assert_eq!(output_of(&m, 2), OutputId(2));
    cmd(&mut m, Command::MoveWindowToOutputId(OutputId(1)));
    assert_eq!(output_of(&m, 2), OutputId(1));
    // The workspace goes along with its windows.
    cmd(&mut m, Command::MoveWorkspaceToOutputTo(OutputSide::Down));
    assert_eq!((output_of(&m, 1), output_of(&m, 2)), (OutputId(3), OutputId(3)));
    cmd(&mut m, Command::MoveWorkspaceToOutputId(OutputId(2)));
    assert_eq!(output_of(&m, 1), OutputId(2));
    // Nothing that way: nothing.
    cmd(&mut m, Command::FocusOutputTo(OutputSide::Right));
    assert_eq!(m.focused_output(), Some(OutputId(2)));
}

#[test]
fn a_column_at_the_strips_end_goes_to_the_next_output() {
    let mut m = three_outputs();
    cmd(&mut m, Command::MoveColumnOrToOutput(Horizontal::Left));
    assert_eq!(output_of(&m, 2), OutputId(1), "moved along the strip first");
    cmd(&mut m, Command::MoveColumnOrToOutput(Horizontal::Right));
    cmd(&mut m, Command::MoveColumnOrToOutput(Horizontal::Right));
    assert_eq!((output_of(&m, 2), m.focus()), (OutputId(2), Some(w(2))));
    assert_eq!(output_of(&m, 1), OutputId(1));
}

#[test]
fn windows_and_columns_to_a_workspace_by_number() {
    let mut m = strip(3);
    cmd(
        &mut m,
        Command::MoveToWorkspace {
            output: None,
            workspace: 3,
            column: false,
        },
    );
    // Past the last: the empty one at the end (2), shown, focus along.
    assert_eq!(m.focus(), Some(w(3)));
    let o = &m.outputs()[0];
    assert_eq!(o.active, 1);
    assert_eq!(o.workspaces[1].windows, [w(3)]);
    assert_eq!(o.workspaces.len(), 3);
    // A column of two goes whole.
    cmd(&mut m, Command::FocusWorkspace(1));
    cmd(&mut m, Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)));
    cmd(
        &mut m,
        Command::MoveToWorkspace {
            output: None,
            workspace: 2,
            column: true,
        },
    );
    let o = &m.outputs()[0];
    let mut there = o.workspaces[o.active].windows.clone();
    there.sort();
    assert_eq!(there, [w(1), w(2), w(3)]);
    assert_eq!(m.focus(), Some(w(2)));
    // To where it is: nothing.
    let before = m.targets();
    cmd(
        &mut m,
        Command::MoveToWorkspace {
            output: None,
            workspace: 1,
            column: false,
        },
    );
    assert_eq!(m.targets(), before);
}

#[test]
fn workspaces_move_within_their_output_but_not_past_the_empty_one() {
    let mut m = strip(1);
    cmd(&mut m, Command::FocusWorkspace(2));
    open(&mut m, 2);
    cmd(&mut m, Command::FocusWorkspace(3));
    open(&mut m, 3);
    // Workspaces [1], [2], [3], [] with the third shown.
    cmd(&mut m, Command::MoveWorkspace(Vertical::Down));
    assert_eq!(m.outputs()[0].active, 2, "not past the empty one");
    cmd(&mut m, Command::MoveWorkspace(Vertical::Up));
    let o = &m.outputs()[0];
    assert_eq!((o.active, o.workspaces[1].windows.clone()), (1, vec![w(3)]));
    cmd(&mut m, Command::MoveWorkspaceToIndex(1));
    let o = &m.outputs()[0];
    assert_eq!((o.active, o.workspaces[0].windows.clone()), (0, vec![w(3)]));
    assert_eq!(m.focus(), Some(w(3)));
    cmd(&mut m, Command::MoveWorkspaceToIndex(99));
    assert_eq!(m.outputs()[0].active, 2);
    // The empty one at the end does not move.
    cmd(&mut m, Command::FocusWorkspace(4));
    cmd(&mut m, Command::MoveWorkspace(Vertical::Up));
    assert_eq!(m.outputs()[0].active, 3);
}

#[test]
fn widths_heights_and_the_free_width() {
    let mut m = strip(2);
    cmd(&mut m, Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)));
    cmd(&mut m, Command::ResizeWindowHeight(0.2));
    let t = m.targets();
    assert!(rect(&t, 2).h > rect(&t, 1).h);
    cmd(&mut m, Command::Layout(Message::ResetWindowHeight));
    let t = m.targets();
    assert_eq!(rect(&t, 2).h, rect(&t, 1).h);
    // Alone on screen: the full width.
    cmd(&mut m, Command::Layout(Message::ExpandColumn));
    assert_eq!(rect(&m.targets(), 1).w, 1904);
    // A column of 0.3 beside one of a half: it takes the rest of the view.
    let mut m = strip(2);
    cmd(&mut m, Command::Layout(Message::SetColumnWidth(0.3)));
    cmd(&mut m, Command::Layout(Message::ExpandColumn));
    let t = m.targets();
    assert_eq!(rect(&t, 2).x + rect(&t, 2).w, 1912, "{:?}", rect(&t, 2));
    assert_eq!(rect(&t, 1).x, 8);
    // In a list layout these do nothing.
    let mut m = strip(3);
    cmd(&mut m, Command::SetLayout(Kind::Grid));
    let before = m.targets();
    for message in [
        Message::ExpandColumn,
        Message::CentreVisible,
        Message::ResetWindowHeight,
    ] {
        cmd(&mut m, Command::Layout(message));
    }
    cmd(&mut m, Command::Layout(Message::ConsumeOrExpel(Horizontal::Left)));
    assert_eq!(m.targets(), before);
}

#[test]
fn the_window_that_had_focus_before() {
    let mut m = strip(3);
    cmd(&mut m, Command::FocusColumn(1));
    cmd(&mut m, Command::FocusWindowPrevious);
    assert_eq!(m.focus(), Some(w(3)));
    cmd(&mut m, Command::FocusWindowPrevious);
    assert_eq!(m.focus(), Some(w(1)));
}

#[test]
fn up_in_the_column_or_to_the_workspace_above() {
    let mut m = strip(2);
    cmd(&mut m, Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)));
    cmd(&mut m, Command::MoveWindowOrToWorkspace(Vertical::Up));
    let t = m.targets();
    assert!(rect(&t, 2).y < rect(&t, 1).y, "up in its column first");
    cmd(&mut m, Command::MoveWindowOrToWorkspace(Vertical::Down));
    cmd(&mut m, Command::MoveWindowOrToWorkspace(Vertical::Down));
    let o = &m.outputs()[0];
    assert_eq!((o.active, o.workspaces[1].windows.clone()), (1, vec![w(2)]));
}

#[test]
fn centring_the_visible_columns() {
    let mut m = strip(3);
    cmd(&mut m, Command::Layout(Message::SetColumnWidth(0.3)));
    cmd(&mut m, Command::FocusColumn(2));
    cmd(&mut m, Command::Layout(Message::SetColumnWidth(0.3)));
    cmd(&mut m, Command::FocusColumn(1));
    cmd(&mut m, Command::Layout(Message::SetColumnWidth(0.3)));
    // Three columns of 0.3 from the strip's start: they fill 0.9 of the
    // view; centred, they are 0.05 in from either side, unless the strip's
    // start holds them. The strip never shows space beside its columns,
    // so they stay.
    let before = rect(&m.targets(), 1);
    cmd(&mut m, Command::Layout(Message::CentreVisible));
    assert_eq!(rect(&m.targets(), 1), before);
    // On a longer strip they move to the middle: six columns of 0.3, the
    // third focused shows the third to the fifth whole.
    let mut m = with(LayoutParams {
        default_width: 0.3,
        ..LayoutParams::default()
    });
    for i in 1..=6 {
        open(&mut m, i);
    }
    cmd(&mut m, Command::FocusColumn(3));
    assert_eq!(rect(&m.targets(), 3).x, 8);
    cmd(&mut m, Command::Layout(Message::CentreVisible));
    let t = m.targets();
    let (l, r) = (rect(&t, 3), rect(&t, 5));
    assert!((l.x + r.x + r.w - 1920).abs() <= 2, "{l:?} {r:?}");
    assert_eq!(m.focus(), Some(w(3)));
}

/// A flick on the right one of two outputs moves that output's strip only,
/// in its own coordinates, and leaves the other output's windows where
/// they are.
#[test]
fn a_flick_on_another_output_moves_its_strip_only() {
    let mut m = strip(3);
    m.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "DP-2".into(),
        area: IRect::new(1920, 0, 1280, 1024),
    });
    m.targets();
    cmd(&mut m, Command::FocusOutputTo(OutputSide::Right));
    for n in 4..=7 {
        open(&mut m, n);
    }
    let left: Vec<IRect> = {
        let t = m.targets();
        (1..=3).map(|n| rect(&t, n)).collect()
    };
    let o2 = &m.outputs()[1];
    // Columns of 636 on a 1280 wide output: at the end, scroll 1272.
    assert_eq!(o2.workspaces[o2.active].scroll, 1272.0);
    cmd(
        &mut m,
        Command::FlickStrip {
            moved: 500.0,
            projected: 520.0,
        },
    );
    let t = m.targets();
    let o2 = &m.outputs()[1];
    let s = o2.workspaces[o2.active].scroll;
    assert_eq!(s % 318.0, 0.0, "a snap point: {s}");
    assert!(s < 1272.0);
    let r = rect(&t, m.focus().unwrap().0);
    assert!(
        r.x >= 1920 && r.x + r.w <= 1920 + 1280,
        "shown whole on its output: {r:?}"
    );
    assert_eq!((1..=3).map(|n| rect(&t, n)).collect::<Vec<_>>(), left);
}
