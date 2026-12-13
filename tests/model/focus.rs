//! Focus, window removal and column moves through the model.

use metator::geom::{IRect, PointF};
use metator::layout::{Direction, Horizontal};
use metator::model::{Activation, Command, Effect, FocusPolicy, Input, Mode, Model, OutputId, SeatId};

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

/// `focus-window` on a window whose modal dialog is on all workspaces and
/// shown on another workspace of its output, while a window there is being
/// moved by its own request (a drag left running): the dialog is focused
/// (I-F4, I-F7). The parent's workspace is shown and both the dialog and
/// the dragged window are carried to it with the next targets; the dragged
/// one was carried first, found the focus (the dialog) not yet on the shown
/// workspace, took it for nothing focused and took the focus itself.
/// Found by `every_invariant_holds_after_every_update` at 4096 cases
/// ("focus-window WindowId(1) focused Some(WindowId(6))").
#[test]
fn focus_window_reaches_a_sticky_dialog_past_a_window_being_dragged() {
    use metator::model::{Request, SeatId, Vertical, WindowInfo};
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    model.apply(Input::WindowOpened {
        id: w(2),
        info: WindowInfo {
            parent: Some(w(1)),
            modal: true,
            ..WindowInfo::default()
        },
    });
    assert_eq!(model.focus(), Some(w(2)));
    command(&mut model, Command::ToggleSticky);
    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Down));
    add(&mut model, 3);
    model.apply(Input::Request {
        id: w(3),
        request: Request::Move { seat: SeatId(1) },
    });
    assert!(model.grab().is_some_and(|g| g.window == w(3)));
    model.targets();
    let second = model.window(w(3)).unwrap().workspace;
    assert_ne!(model.window(w(1)).unwrap().workspace, second);

    command(&mut model, Command::FocusWindow(w(1)));
    let targets = model.targets();
    assert_eq!(targets.focus, Some(w(2)), "the parent's modal dialog has the focus");
    let ws = model.window(w(1)).unwrap().workspace;
    for n in [2, 3] {
        assert_eq!(model.window(w(n)).unwrap().workspace, ws, "window {n} came along");
        assert!(targets.windows[&w(n)].visible);
    }
}

/// `focus-window` on a window whose modal dialog is on all workspaces, and
/// that dialog has a modal dialog of its own which is not (it opened on
/// another workspace, where the first had been carried): focus goes down
/// the chain as far as what the shown workspace has, the first dialog
/// (I-F4, I-F7). The chain was followed where the windows were before the
/// targets carried the first dialog along: to the second dialog, on a
/// workspace no longer shown, and the focus then fell to the workspace's
/// own window. Found by `every_invariant_holds_after_every_update` at 4096
/// cases ("focus-window WindowId(1) focused Some(WindowId(3))").
#[test]
fn focus_window_stops_at_a_sticky_dialog_whose_own_dialog_is_elsewhere() {
    use metator::model::{Vertical, WindowInfo};
    let modal = |parent: u64| WindowInfo {
        parent: Some(w(parent)),
        modal: true,
        ..WindowInfo::default()
    };
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    model.apply(Input::WindowOpened {
        id: w(2),
        info: modal(1),
    });
    command(&mut model, Command::ToggleSticky);
    add(&mut model, 3);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    model.targets();
    model.apply(Input::WindowOpened {
        id: w(4),
        info: modal(2),
    });
    assert_eq!(model.targets().focus, Some(w(4)));
    let second = model.window(w(4)).unwrap().workspace;

    command(&mut model, Command::FocusWindow(w(1)));
    let targets = model.targets();
    assert_eq!(targets.focus, Some(w(2)), "the dialog the shown workspace has");
    assert_ne!(model.window(w(2)).unwrap().workspace, second);
    assert_eq!(model.modal_dialog(w(2)), None, "its own dialog is not shown");
    // Where its own dialog is, focusing it focuses that one.
    command(&mut model, Command::FocusWindow(w(4)));
    assert_eq!(model.targets().focus, Some(w(4)));
    command(&mut model, Command::FocusWindow(w(2)));
    assert_eq!(model.targets().focus, Some(w(4)), "the second dialog is shown here");
}

fn warp_policy(model: &mut Model, follows_mouse: bool, warp_pointer: bool) {
    model.apply(Input::Focus(FocusPolicy {
        follows_mouse,
        on_activation: Activation::Smart,
        back_and_forth: false,
        warp_pointer,
    }));
}

fn centre(r: IRect) -> PointF {
    PointF::new(
        f64::from(r.x) + f64::from(r.w) / 2.0,
        f64::from(r.y) + f64::from(r.h) / 2.0,
    )
}

/// `[focus] warp_pointer`: a key binding that moves the focus to another
/// window takes the pointer to its centre, once.
#[test]
fn a_key_binding_moving_the_focus_takes_the_pointer_along() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    model.targets();
    // Off (the default): no warp.
    model.apply(Input::KeyCommand(Command::Focus(Direction::Left)));
    assert_eq!(model.focus(), Some(w(2)));
    model.targets();
    assert_eq!(model.take_warp(), None);

    warp_policy(&mut model, false, true);
    model.apply(Input::KeyCommand(Command::Focus(Direction::Right)));
    assert_eq!(model.focus(), Some(w(3)));
    let targets = model.targets();
    let shown = rect(&targets, 3).intersection(super::SCREEN).unwrap();
    assert_eq!(model.take_warp(), Some(centre(shown)));
    assert_eq!(model.take_warp(), None, "once");

    // The focus did not move (nothing further right): the pointer stays.
    model.apply(Input::KeyCommand(Command::Focus(Direction::Right)));
    model.targets();
    assert_eq!(model.take_warp(), None);
}

/// The shell's socket (a click on the dock or the bar), a click, focus
/// following the mouse: the pointer caused the focus, it stays.
#[test]
fn the_pointer_stays_when_it_caused_the_focus() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    warp_policy(&mut model, true, true);
    model.targets();
    command(&mut model, Command::FocusWindow(w(1)));
    assert_eq!(model.focus(), Some(w(1)));
    model.targets();
    assert_eq!(model.take_warp(), None, "from the socket");
    model.apply(Input::WindowClicked { id: w(2) });
    model.targets();
    assert_eq!(model.take_warp(), None, "clicked");
    let targets = model.targets();
    let other = [1, 3]
        .into_iter()
        .find(|&n| rect(&targets, n).intersection(super::SCREEN) == Some(rect(&targets, n)))
        .expect("a window wholly shown");
    model.apply(Input::PointerMoved {
        seat: SeatId(1),
        at: centre(rect(&targets, other)),
    });
    assert_eq!(model.focus(), Some(w(other)), "focus followed the mouse");
    model.targets();
    assert_eq!(model.take_warp(), None, "focus followed the mouse");
}

/// Switching workspaces by key focuses the window there: the pointer goes
/// to it; to a workspace with no window, it stays. Another output's
/// window is warped to as well (as the original does).
#[test]
fn the_pointer_follows_to_other_workspaces_and_outputs() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    warp_policy(&mut model, false, true);
    model.targets();
    model.apply(Input::KeyCommand(Command::FocusWorkspace(2)));
    model.targets();
    assert_eq!(model.focus(), None);
    assert_eq!(model.take_warp(), None, "an empty workspace");
    add(&mut model, 2);
    model.targets();
    model.take_warp();
    model.apply(Input::KeyCommand(Command::FocusWorkspace(1)));
    let targets = model.targets();
    assert_eq!(model.focus(), Some(w(1)));
    assert_eq!(model.take_warp(), Some(centre(rect(&targets, 1))));

    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "DP-2".into(),
        area: IRect::new(1920, 0, 1920, 1080),
    });
    model.targets();
    model.apply(Input::KeyCommand(Command::FocusOutput(Horizontal::Right)));
    model.targets();
    add(&mut model, 3);
    let targets = model.targets();
    assert!(rect(&targets, 3).x >= 1920, "window 3 opened on the second output");
    model.apply(Input::KeyCommand(Command::FocusOutput(Horizontal::Left)));
    model.targets();
    assert_eq!(model.focus(), Some(w(1)));
    model.take_warp();
    model.apply(Input::KeyCommand(Command::FocusOutput(Horizontal::Right)));
    let targets = model.targets();
    assert_eq!(model.focus(), Some(w(3)));
    let at = model.take_warp().expect("warped to the other output");
    assert_eq!(at, centre(rect(&targets, 3)));
    assert!(at.x > 1920.0);
}
