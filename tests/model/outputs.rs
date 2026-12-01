//! Several outputs: identity learned late, free geometry carried along and
//! given back, moving windows between outputs, and what the shell sees.

use metator::geom::{IRect, Size};
use metator::layout::Horizontal;
use metator::model::{Command, Input, Mode, Model, OutputId};
use metator::state_out;

use super::{SCREEN, add, command, model, rect, visible, w};

const RIGHT: IRect = IRect::new(1920, 0, 1280, 1024);

fn with_right(model: &mut Model, id: u64, key: &str) {
    model.apply(Input::OutputAdded {
        id: OutputId(id),
        key: key.into(),
        area: RIGHT,
    });
}

#[test]
fn a_returning_output_is_recognised_by_its_connector_name() {
    let mut model = model(Mode::Scrolling);
    // The connection knows only the wl_output global's name at first.
    with_right(&mut model, 2, "wl_output-31");
    model.apply(Input::OutputKey {
        id: OutputId(2),
        key: "HDMI-A-1".into(),
    });
    command(&mut model, Command::FocusOutput(Horizontal::Right));
    add(&mut model, 1);
    model.apply(Input::OutputRemoved { id: OutputId(2) });
    assert!(!visible(&model.targets(), 1));

    // Back with a new global: nothing comes back until the name is known.
    with_right(&mut model, 3, "wl_output-40");
    assert!(!visible(&model.targets(), 1));
    model.apply(Input::OutputKey {
        id: OutputId(3),
        key: "HDMI-A-1".into(),
    });
    let targets = model.targets();
    assert!(visible(&targets, 1));
    assert_eq!(rect(&targets, 1), IRect::new(1928, 8, 628, 1008));
    let hdmi = model.outputs().iter().find(|o| o.id == OutputId(3)).unwrap();
    assert_eq!(hdmi.workspaces.len(), 2);
    assert_eq!(hdmi.workspaces[0].windows, [w(1)]);
    assert_eq!(model.outputs()[0].workspaces.len(), 1);
}

#[test]
fn free_windows_move_with_their_workspace_and_come_back_where_they_were() {
    let mut model = model(Mode::Stacking);
    with_right(&mut model, 2, "HDMI-A-1");
    command(&mut model, Command::FocusOutput(Horizontal::Right));
    add(&mut model, 1);
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(1000, 600),
    });
    let at_home = rect(&model.targets(), 1);
    assert_eq!(at_home, IRect::new(2060, 212, 1000, 600));

    // On DP-1 (not shown there) it keeps its offset from the corner, and
    // stays on screen.
    model.apply(Input::OutputRemoved { id: OutputId(2) });
    let targets = model.targets();
    assert!(!visible(&targets, 1));
    assert_eq!(rect(&targets, 1), IRect::new(140, 212, 1000, 600));

    with_right(&mut model, 3, "HDMI-A-1");
    let targets = model.targets();
    assert!(visible(&targets, 1));
    assert_eq!(rect(&targets, 1), at_home);
}

#[test]
fn a_window_moves_to_the_output_beside_and_focus_follows() {
    let mut model = model(Mode::Scrolling);
    with_right(&mut model, 2, "HDMI-A-1");
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::MoveWindowToOutput(Horizontal::Right));
    let targets = model.targets();
    assert_eq!(rect(&targets, 2), IRect::new(1928, 8, 628, 1008));
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 1064));
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(model.focused_output(), Some(OutputId(2)));
    // Nothing further right.
    command(&mut model, Command::MoveWindowToOutput(Horizontal::Right));
    assert_eq!(model.focused_output(), Some(OutputId(2)));
    command(&mut model, Command::MoveWindowToOutput(Horizontal::Left));
    assert_eq!(rect(&model.targets(), 2), IRect::new(964, 8, 948, 1064));
}

#[test]
fn a_free_window_dropped_on_another_output_moves_there() {
    use metator::geom::PointF;
    use metator::model::{PointerAction, SeatId};
    let mut model = model(Mode::Stacking);
    with_right(&mut model, 2, "HDMI-A-1");
    add(&mut model, 1);
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(800, 600),
    });
    model.targets();
    let seat = SeatId(1);
    model.apply(Input::PointerMoved {
        seat,
        at: PointF::new(1000.0, 500.0),
    });
    model.apply(Input::PointerBinding {
        seat,
        action: PointerAction::Move,
    });
    model.apply(Input::PointerOpMotion {
        seat,
        delta: PointF::new(1200.0, 0.0),
    });
    model.apply(Input::PointerOpReleased {
        seat,
        velocity: PointF::default(),
    });
    let ws = model.window(w(1)).unwrap().workspace;
    assert_eq!(model.output_of(ws).map(|o| o.id), Some(OutputId(2)));
    assert_eq!(
        rect(&model.targets(), 1),
        IRect::new(1760, 240, 800, 600),
        "where it was dropped"
    );
    assert_eq!(model.focused_output(), Some(OutputId(2)));
}

#[test]
fn the_shell_sees_outputs_workspaces_focus_and_mode() {
    let mut model = model(Mode::Scrolling);
    with_right(&mut model, 2, "HDMI-A-1");
    model.apply(Input::OutputGeometry {
        id: OutputId(1),
        rect: SCREEN,
    });
    add(&mut model, 1);
    model.apply(Input::WindowInfo {
        id: w(1),
        info: metator::model::WindowInfo {
            identifier: Some("abc".into()),
            app_id: Some("foot".into()),
            title: Some("~".into()),
            ..Default::default()
        },
    });
    command(&mut model, Command::ToggleFloating);
    let state = state_out::snapshot(&model);
    assert_eq!(state.version, 1);
    assert_eq!(state.mode, "scrolling");
    assert_eq!(state.outputs.len(), 2);
    let dp = &state.outputs[0];
    assert_eq!(dp.name, "DP-1");
    assert!(dp.focused);
    assert_eq!(dp.rect, [0, 0, 1920, 1080]);
    assert_eq!(dp.workspaces.len(), 2);
    assert!(dp.workspaces[0].active && dp.workspaces[0].occupied && dp.workspaces[0].focused);
    assert!(!dp.workspaces[1].occupied);
    assert!(!state.outputs[1].focused);
    let focus = state.focus.unwrap();
    assert_eq!(focus.window.as_deref(), Some("abc"));
    assert_eq!(focus.title.as_deref(), Some("~"));
    assert_eq!(focus.output.as_deref(), Some("DP-1"));
    assert_eq!(focus.workspace, Some(1));
    assert!(focus.floating && !focus.maximized);

    super::toggle_stacking(&mut model);
    command(&mut model, Command::FocusWorkspace(2));
    let state = state_out::snapshot(&model);
    assert_eq!(state.mode, "stacking");
    assert!(state.focus.is_none());
    assert!(state.outputs[0].workspaces[1].active);
}

#[test]
fn a_monitor_is_recognised_by_its_identity_on_another_connector() {
    let mut model = model(Mode::Scrolling);
    model.apply(Input::OutputIdentity {
        id: OutputId(2),
        identity: Some("Acme|Wide|A1".into()),
    });
    with_right(&mut model, 2, "DP-2");
    command(&mut model, Command::FocusOutput(Horizontal::Right));
    add(&mut model, 1);
    model.apply(Input::OutputRemoved { id: OutputId(2) });
    assert!(!visible(&model.targets(), 1));

    // Another monitor on DP-2 does not take the workspace...
    model.apply(Input::OutputIdentity {
        id: OutputId(3),
        identity: Some("Acme|Wide|B2".into()),
    });
    with_right(&mut model, 3, "DP-2");
    assert!(!visible(&model.targets(), 1));
    model.apply(Input::OutputRemoved { id: OutputId(3) });

    // ...the same monitor on DP-3 does.
    model.apply(Input::OutputIdentity {
        id: OutputId(4),
        identity: Some("Acme|Wide|A1".into()),
    });
    with_right(&mut model, 4, "DP-3");
    let targets = model.targets();
    assert!(visible(&targets, 1));
    assert_eq!(rect(&targets, 1), IRect::new(1928, 8, 628, 1008));
}

#[test]
fn without_identities_the_connector_name_decides() {
    let mut model = model(Mode::Scrolling);
    with_right(&mut model, 2, "DP-2");
    command(&mut model, Command::FocusOutput(Horizontal::Right));
    add(&mut model, 1);
    model.apply(Input::OutputRemoved { id: OutputId(2) });
    // An identity on the new output, none on the old one: by name.
    model.apply(Input::OutputIdentity {
        id: OutputId(3),
        identity: Some("Acme|Wide|A1".into()),
    });
    with_right(&mut model, 3, "DP-2");
    assert!(visible(&model.targets(), 1));
}
