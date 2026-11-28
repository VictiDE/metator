//! Workspaces appear and disappear; outputs come and go.

use metator::geom::IRect;
use metator::layout::{Horizontal, LayoutParams};
use metator::model::{Command, Input, Mode, Model, OutputId, Vertical};

use super::{SCREEN, add, close, command, model, rect, visible, w};

/// The number of windows on each workspace of the first output, with the
/// shown one marked.
fn shape(model: &Model) -> (Vec<usize>, usize) {
    let output = &model.outputs()[0];
    (output.workspaces.iter().map(|ws| ws.windows.len()).collect(), output.active)
}

#[test]
fn there_is_always_one_empty_workspace_at_the_end() {
    let mut model = model(Mode::Tiling);
    assert_eq!(shape(&model), (vec![0], 0));

    add(&mut model, 1);
    assert_eq!(shape(&model), (vec![1, 0], 0));
    add(&mut model, 2);
    assert_eq!(shape(&model), (vec![2, 0], 0));

    // Go to the empty one and open a window there: a new empty one appears.
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    assert_eq!(shape(&model), (vec![2, 0], 1));
    assert_eq!(model.focus(), None);
    add(&mut model, 3);
    assert_eq!(shape(&model), (vec![2, 1, 0], 1));

    // Its last window closes: the shown empty workspace stays, and serves as
    // the one at the end.
    close(&mut model, 3);
    assert_eq!(shape(&model), (vec![2, 0], 1));

    // Can't go further down than the empty one.
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    assert_eq!(shape(&model), (vec![2, 0], 1));

    command(&mut model, Command::SwitchWorkspace(Vertical::Up));
    assert_eq!(shape(&model), (vec![2, 0], 0));
    assert_eq!(model.focus(), Some(w(2)));
}

#[test]
fn a_spare_empty_workspace_goes_away_when_it_is_left() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 2);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 3);
    assert_eq!(shape(&model), (vec![1, 1, 1, 0], 2));

    // The middle workspace loses its window while another is shown.
    close(&mut model, 2);
    assert_eq!(shape(&model), (vec![1, 1, 0], 1));

    // The shown workspace empties: it stays while shown...
    command(&mut model, Command::SwitchWorkspace(Vertical::Up));
    assert_eq!(shape(&model), (vec![1, 1, 0], 0));
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    close(&mut model, 3);
    assert_eq!(shape(&model), (vec![1, 0], 1));
}

#[test]
fn only_the_shown_workspace_is_visible_and_focus_is_remembered() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::Focus(metator::layout::Direction::Left));
    assert_eq!(model.focus(), Some(w(1)));

    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 3);
    let targets = model.targets();
    assert!(!visible(&targets, 1));
    assert!(!visible(&targets, 2));
    assert!(visible(&targets, 3));
    assert_eq!(targets.focus, Some(w(3)));

    command(&mut model, Command::SwitchWorkspace(Vertical::Up));
    let targets = model.targets();
    assert!(visible(&targets, 1));
    assert!(visible(&targets, 2));
    assert!(!visible(&targets, 3));
    assert_eq!(targets.focus, Some(w(1)), "focus comes back to the window that had it here");
}

#[test]
fn removing_the_last_output_keeps_the_windows_for_the_next_one() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    add(&mut model, 2);
    model.apply(Input::OutputRemoved { id: OutputId(1) });
    assert!(model.outputs().is_empty());
    assert_eq!(model.homeless().len(), 1);
    assert_eq!(model.homeless()[0].origin.as_deref(), Some("DP-1"));
    let targets = model.targets();
    assert!(!visible(&targets, 1) && !visible(&targets, 2));
    assert_eq!(targets.focus, None);

    model.apply(Input::OutputAdded {
        id: OutputId(5),
        key: "DP-1".into(),
        area: SCREEN,
    });
    assert!(model.homeless().is_empty());
    let output = &model.outputs()[0];
    assert_eq!(output.workspaces.len(), 2);
    assert_eq!(output.workspaces[0].windows, [w(1), w(2)]);
    let targets = model.targets();
    assert!(visible(&targets, 1) && visible(&targets, 2));
    assert_eq!(targets.focus, Some(w(2)));
}

#[test]
fn a_returning_output_gets_its_workspaces_back() {
    let mut model = Model::new(Mode::Tiling, LayoutParams::default());
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "HDMI-A-1".into(),
        area: IRect::new(1920, 0, 1280, 1024),
    });
    add(&mut model, 7);
    model.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-1".into(),
        area: SCREEN,
    });
    model.apply(Input::WindowClicked { id: w(7) });
    // Unplug HDMI-A-1: window 7's workspace moves to DP-1, before DP-1's own
    // empty workspace, which stays shown.
    model.apply(Input::OutputRemoved { id: OutputId(2) });
    let dp = &model.outputs()[0];
    assert_eq!(dp.workspaces.len(), 2);
    assert_eq!(dp.workspaces[0].windows, [w(7)]);
    assert_eq!(dp.active, 1);
    let targets = model.targets();
    assert!(!visible(&targets, 7));
    assert_eq!(model.focus(), None);

    model.apply(Input::OutputAdded {
        id: OutputId(3),
        key: "HDMI-A-1".into(),
        area: IRect::new(1920, 0, 1280, 1024),
    });
    let outputs = model.outputs();
    assert_eq!(outputs[0].workspaces.len(), 1, "DP-1 is back to one empty workspace");
    assert_eq!(outputs[1].key, "HDMI-A-1");
    assert_eq!(outputs[1].workspaces[0].windows, [w(7)]);
    assert_eq!(outputs[1].workspaces[0].origin, None);
    let targets = model.targets();
    assert!(visible(&targets, 7));
    // Laid out on the returned output: 1280 wide, inner area 4..1276.
    assert_eq!(targets.windows[&w(7)].rect, Some(IRect::new(1928, 8, 628, 1008)));
}

#[test]
fn windows_without_an_output_wait_for_one() {
    let mut model = Model::new(Mode::Tiling, LayoutParams::default());
    add(&mut model, 1);
    let targets = model.targets();
    assert!(!visible(&targets, 1));
    assert_eq!(targets.windows[&w(1)].rect, None);

    model.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-1".into(),
        area: SCREEN,
    });
    let targets = model.targets();
    assert!(visible(&targets, 1));
    assert_eq!(targets.focus, Some(w(1)));
    assert_eq!(targets.windows[&w(1)].rect, Some(IRect::new(8, 8, 948, 1064)));
}

#[test]
fn a_window_moves_to_the_workspace_below_and_the_view_follows() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    add(&mut model, 2);
    assert_eq!(shape(&model), (vec![2, 0], 0));

    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Down));
    assert_eq!(shape(&model), (vec![1, 1, 0], 1));
    assert_eq!(model.focus(), Some(w(2)));
    let targets = model.targets();
    assert!(visible(&targets, 2) && !visible(&targets, 1));
    // Alone on its workspace it fills the screen.
    assert_eq!(rect(&targets, 2), IRect::new(8, 8, 948, 1064));

    // Further down is the empty workspace at the end: the window takes it
    // over, the one it left goes away and a new empty one appears.
    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Down));
    assert_eq!(shape(&model), (vec![1, 1, 0], 1));
    assert_eq!(model.focus(), Some(w(2)));
}

#[test]
fn moving_a_window_up_closes_the_workspace_it_leaves() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 2);
    assert_eq!(shape(&model), (vec![1, 1, 0], 1));

    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Up));
    assert_eq!(shape(&model), (vec![2, 0], 0));
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(model.outputs()[0].workspaces[0].windows, [w(1), w(2)]);
    // The moved window opened next to the active column of the target.
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 1064));
    assert_eq!(rect(&targets, 2), IRect::new(964, 8, 948, 1064));

    // Nowhere further up, and nothing happens without a window.
    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Up));
    assert_eq!(shape(&model), (vec![2, 0], 0));
    close(&mut model, 1);
    close(&mut model, 2);
    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Down));
    assert_eq!(shape(&model), (vec![0], 0));
}

#[test]
fn a_floating_window_moves_to_another_workspace_and_stays_floating() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    command(&mut model, Command::ToggleFloating);
    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Down));
    // It moved to the empty workspace at the end; the one it left is gone.
    assert_eq!(shape(&model), (vec![1, 0], 0));
    assert!(model.window(w(1)).unwrap().floating);
    assert!(!model.outputs()[0].workspaces[0].layout().contains(w(1)));
    assert_eq!(model.focus(), Some(w(1)));
}

fn two_outputs() -> Model {
    let mut model = Model::new(Mode::Tiling, LayoutParams::default());
    // Added right first, so the order they appeared in is not the order on
    // the desktop.
    model.apply(Input::OutputAdded { id: OutputId(2), key: "HDMI-A-1".into(), area: IRect::new(1920, 0, 1280, 1024) });
    model.apply(Input::OutputAdded { id: OutputId(1), key: "DP-1".into(), area: SCREEN });
    model
}

#[test]
fn focus_output_goes_by_position_and_new_windows_open_there() {
    let mut model = two_outputs();
    add(&mut model, 1); // on the first output to appear: HDMI-A-1 (right)
    assert_eq!(model.focus(), Some(w(1)));

    command(&mut model, Command::FocusOutput(Horizontal::Left));
    assert_eq!(model.focus(), None, "DP-1 has no windows");
    add(&mut model, 2);
    let dp = model.outputs().iter().find(|o| o.key == "DP-1").unwrap();
    assert_eq!(dp.workspaces[0].windows, [w(2)]);
    assert_eq!(model.focus(), Some(w(2)));

    // Nothing further left; right goes back to the window it left.
    command(&mut model, Command::FocusOutput(Horizontal::Left));
    assert_eq!(model.focus(), Some(w(2)));
    command(&mut model, Command::FocusOutput(Horizontal::Right));
    assert_eq!(model.focus(), Some(w(1)));
    command(&mut model, Command::FocusOutput(Horizontal::Right));
    assert_eq!(model.focus(), Some(w(1)));
}

#[test]
fn focus_output_with_one_output_does_nothing() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    command(&mut model, Command::FocusOutput(Horizontal::Left));
    command(&mut model, Command::FocusOutput(Horizontal::Right));
    assert_eq!(model.focus(), Some(w(1)));
}
