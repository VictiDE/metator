//! Focus, window removal and column moves through the model.

use metator::geom::IRect;
use metator::layout::{Direction, Horizontal};
use metator::model::{Command, Effect, Input, Mode};

use super::{add, close, command, model, rect, w};

#[test]
fn focus_follows_the_newest_window() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    assert_eq!(model.focus(), Some(w(1)));
    add(&mut model, 2);
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(model.targets().focus, Some(w(2)));
}

#[test]
fn focus_moves_left_and_right_and_the_view_follows() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(-948, 8, 948, 1064));
    assert_eq!(rect(&targets, 3), IRect::new(964, 8, 948, 1064));

    command(&mut model, Command::Focus(Direction::Left));
    assert_eq!(model.focus(), Some(w(2)));
    command(&mut model, Command::Focus(Direction::Left));
    assert_eq!(model.focus(), Some(w(1)));
    command(&mut model, Command::Focus(Direction::Left));
    assert_eq!(model.focus(), Some(w(1)), "nothing further left");

    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 1064));
    assert_eq!(rect(&targets, 2), IRect::new(964, 8, 948, 1064));
    assert_eq!(rect(&targets, 3), IRect::new(1920, 8, 948, 1064));

    command(&mut model, Command::Focus(Direction::Right));
    assert_eq!(model.focus(), Some(w(2)));
    // Up and down stay put in a column of one.
    command(&mut model, Command::Focus(Direction::Up));
    command(&mut model, Command::Focus(Direction::Down));
    assert_eq!(model.focus(), Some(w(2)));
}

#[test]
fn a_new_window_opens_right_of_the_focused_column() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    command(&mut model, Command::Focus(Direction::Left));
    command(&mut model, Command::Focus(Direction::Left));
    add(&mut model, 4);
    let ws = model.workspace(model.window(w(4)).unwrap().workspace).unwrap();
    assert_eq!(ws.layout().windows(), [w(1), w(4), w(2), w(3)]);
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 1064));
    assert_eq!(rect(&targets, 4), IRect::new(964, 8, 948, 1064));
}

#[test]
fn closing_the_focused_window_focuses_its_left_neighbour_and_relays_out() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    model.targets();
    close(&mut model, 3);
    assert_eq!(model.focus(), Some(w(2)));
    let targets = model.targets();
    assert_eq!(targets.windows.len(), 2);
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 1064));
    assert_eq!(rect(&targets, 2), IRect::new(964, 8, 948, 1064));

    close(&mut model, 1);
    assert_eq!(model.focus(), Some(w(2)), "closing an unfocused window keeps focus");
    assert_eq!(rect(&model.targets(), 2), IRect::new(8, 8, 948, 1064));

    close(&mut model, 2);
    assert_eq!(model.focus(), None);
    assert!(model.targets().windows.is_empty());
}

#[test]
fn close_window_asks_the_focused_window_to_close() {
    let mut model = model(Mode::Scrolling);
    command(&mut model, Command::CloseWindow);
    assert!(model.take_effects().is_empty());
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::CloseWindow);
    assert_eq!(model.take_effects(), [Effect::Close(w(2))]);
    // The window is gone only when the compositor says so.
    assert!(model.window(w(2)).is_some());
}

#[test]
fn close_window_id_asks_that_window_to_close() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::CloseWindowId(w(1)));
    assert_eq!(model.take_effects(), [Effect::Close(w(1))], "not the focused one");
    assert_eq!(model.focus(), Some(w(2)));
    command(&mut model, Command::CloseWindowId(w(9)));
    assert!(model.take_effects().is_empty(), "a window that is not there");
}

#[test]
fn moving_a_column_moves_the_focused_window() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::MoveColumn(Horizontal::Left));
    let targets = model.targets();
    assert_eq!(rect(&targets, 2), IRect::new(8, 8, 948, 1064));
    assert_eq!(rect(&targets, 1), IRect::new(964, 8, 948, 1064));
    assert_eq!(targets.focus, Some(w(2)));
}

#[test]
fn clicking_a_window_focuses_it() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    model.apply(Input::WindowClicked { id: w(1) });
    assert_eq!(model.focus(), Some(w(1)));
}

#[test]
fn free_windows_take_focus_by_direction() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    add(&mut model, 2);
    add(&mut model, 3);
    let targets = model.targets();
    // A cascade from the centre, at half the width and three quarters of
    // the height while the windows have not said how large they are.
    assert_eq!(rect(&targets, 1), IRect::new(480, 135, 960, 810));
    assert_eq!(rect(&targets, 2), IRect::new(512, 167, 960, 810));
    assert_eq!(rect(&targets, 3), IRect::new(544, 199, 960, 810));
    assert_eq!(model.focus(), Some(w(3)));
    command(&mut model, Command::Focus(Direction::Left));
    assert_eq!(model.focus(), Some(w(2)));
    command(&mut model, Command::Focus(Direction::Up));
    assert_eq!(model.focus(), Some(w(1)));
    command(&mut model, Command::Focus(Direction::Right));
    assert_eq!(model.focus(), Some(w(2)));
    // Focusing a free window raises it.
    assert_eq!(model.targets().stack, [w(3), w(1), w(2)]);
}

/// Found in a soak run: nothing focused while the focused output shows
/// windows is found (`focus_lost`) and repaired with the window the shown
/// workspace remembers. One way to get there: a state file older than the
/// windows' tags saying nothing had focus on an output that shows windows.
#[test]
fn lost_focus_is_found_and_given_back() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::Focus(Direction::Left));
    assert_eq!(model.focus(), Some(w(1)));
    assert_eq!(model.focus_lost(), None);
    model.apply(Input::Resume(Box::new(metator::model::Resume {
        focused_output: Some("DP-1".into()),
        ..Default::default()
    })));
    assert_eq!(model.focus(), None);
    assert_eq!(model.focus_lost(), Some(w(1)), "what the workspace remembers");
    assert_eq!(model.repair_focus(), Some(w(1)));
    assert_eq!(model.focus(), Some(w(1)));
    assert_eq!(model.targets().focus, Some(w(1)));
    assert_eq!(model.focus_lost(), None);
}

/// A window a rule kept from taking focus when it opened is not one that
/// lost it; once it has had focus it is like any other.
#[test]
fn a_window_kept_from_focus_by_a_rule_has_not_lost_it() {
    use metator::model::WindowInfo;
    use metator::rules::{Pattern, Rule};
    let mut model = model(Mode::Scrolling);
    model.apply(Input::Rules(vec![Rule {
        app_id: Some(Pattern::parse("quiet").unwrap()),
        focus: Some(false),
        ..Rule::default()
    }]));
    model.apply(Input::WindowOpened {
        id: w(1),
        info: WindowInfo {
            app_id: Some("quiet".into()),
            ..WindowInfo::default()
        },
    });
    assert_eq!(model.focus(), None);
    assert_eq!(model.focus_lost(), None);
    assert_eq!(model.repair_focus(), None);
    model.apply(Input::WindowClicked { id: w(1) });
    assert_eq!(model.focus(), Some(w(1)));
    command(&mut model, Command::FocusWorkspace(2));
    command(&mut model, Command::FocusWorkspace(1));
    assert_eq!(model.focus(), Some(w(1)));
    assert_eq!(model.focus_lost(), None);
}
