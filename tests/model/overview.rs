//! What the overview asks of the model: windows dropped onto another
//! workspace, elsewhere in their own, or between two workspaces (a new one).

use metator::geom::PointF;
use metator::layout::LayoutParams;
use metator::model::{Command, Input, Mode, Model, OutputId, Vertical};

use super::{SCREEN, add, command, model, rect, w};

const OUT: OutputId = OutputId(1);

/// The number of windows on each workspace of the output, with the shown
/// one marked.
fn shape(model: &Model) -> (Vec<usize>, usize) {
    let output = &model.outputs()[0];
    (
        output.workspaces.iter().map(|ws| ws.windows.len()).collect(),
        output.active,
    )
}

/// The place (from 0) of the workspace a window is on.
fn place_of(model: &Model, n: u64) -> usize {
    let ws = model.window(w(n)).unwrap().workspace;
    model.outputs()[0].workspaces.iter().position(|x| x.id == ws).unwrap()
}

fn drop_on(model: &mut Model, n: u64, workspace: usize, x: f64, y: f64) {
    command(
        model,
        Command::OverviewDrop {
            window: w(n),
            output: OUT,
            workspace,
            at: PointF::new(x, y),
        },
    );
}

fn drop_between(model: &mut Model, n: u64, before: usize) {
    command(
        model,
        Command::OverviewDropNew {
            window: w(n),
            output: OUT,
            before,
        },
    );
}

#[test]
fn a_window_dropped_on_another_workspace_goes_there_and_what_is_shown_stays() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    assert_eq!(shape(&model), (vec![2, 0], 0));
    assert_eq!(model.focus(), Some(w(2)));

    // Onto the empty one at the end: it is a workspace now, and another
    // empty one follows it. The shown one stays shown; the focus, which was
    // on the window that left, goes to the one still there.
    drop_on(&mut model, 2, 1, 400.0, 400.0);
    assert_eq!(shape(&model), (vec![1, 1, 0], 0));
    assert_eq!(place_of(&model, 2), 1);
    assert_eq!(model.focus(), Some(w(1)));

    // And back onto the first: the second empties and goes (it is not
    // shown); dropped where it is shown, the window takes the focus, as a
    // window dropped by the pointer does.
    drop_on(&mut model, 2, 0, 1800.0, 400.0);
    assert_eq!(shape(&model), (vec![2, 0], 0));
    assert_eq!(place_of(&model, 2), 0);
    assert_eq!(model.focus(), Some(w(2)));
}

#[test]
fn the_shown_workspace_s_last_window_dropped_elsewhere_leaves_it_shown_and_empty() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 2);
    assert_eq!(shape(&model), (vec![1, 1, 0], 1));

    drop_on(&mut model, 2, 0, 1800.0, 400.0);
    // The shown workspace stays while shown, and serves as the empty one at
    // the end; nothing has the focus there.
    assert_eq!(shape(&model), (vec![2, 0], 1));
    assert_eq!(model.focus(), None);
}

#[test]
fn a_window_dropped_in_its_own_workspace_takes_the_column_it_was_dropped_at() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    command(&mut model, Command::FocusColumnEnd(false));
    let targets = model.targets();
    let (x1, x2) = (rect(&targets, 1).x, rect(&targets, 2).x);
    assert!(x1 < x2 && x2 < rect(&targets, 3).x);

    // Window 3 dropped at the left edge of window 1's column: before it.
    drop_on(&mut model, 3, 0, x1 as f64 + 10.0, 540.0);
    let targets = model.targets();
    assert!(
        rect(&targets, 3).x < rect(&targets, 1).x && rect(&targets, 1).x < rect(&targets, 2).x,
        "the columns are 3, 1, 2: {:?} {:?} {:?}",
        rect(&targets, 3),
        rect(&targets, 1),
        rect(&targets, 2)
    );
    assert_eq!(shape(&model), (vec![3, 0], 0));
    assert_eq!(model.focus(), Some(w(3)));
}

#[test]
fn a_window_dropped_between_two_workspaces_makes_a_new_one_there() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 3);
    assert_eq!(shape(&model), (vec![2, 1, 0], 1));
    let shown = model.outputs()[0].workspaces[1].id;

    // Between the first and the second.
    drop_between(&mut model, 2, 1);
    assert_eq!(shape(&model), (vec![1, 1, 1, 0], 2));
    assert_eq!(place_of(&model, 2), 1);
    let output = &model.outputs()[0];
    assert_eq!(
        output.workspaces[output.active].id, shown,
        "the same workspace stays shown"
    );
    assert_eq!(model.focus(), Some(w(3)));

    // Below the last, the empty one: a new one before a new empty one.
    drop_between(&mut model, 1, 4);
    assert_eq!(shape(&model), (vec![1, 1, 1, 0], 1));
    assert_eq!(place_of(&model, 1), 2);
    // Above the first: the shown workspace's last window, so the shown one
    // stays, empty, while it is shown.
    drop_between(&mut model, 3, 0);
    assert_eq!(place_of(&model, 3), 0);
    assert_eq!(shape(&model), (vec![1, 1, 0, 1, 0], 2));
}

#[test]
fn with_fixed_workspaces_a_drop_between_two_changes_nothing() {
    let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
    model.set_fixed(4);
    model.apply(Input::OutputAdded {
        id: OUT,
        key: "DP-1".into(),
        area: SCREEN,
    });
    add(&mut model, 1);
    let before = shape(&model);
    drop_between(&mut model, 1, 1);
    assert_eq!(shape(&model), before);
    assert_eq!(place_of(&model, 1), 0);
    // A drop onto another works as ever.
    drop_on(&mut model, 1, 2, 400.0, 400.0);
    assert_eq!(place_of(&model, 1), 2);
}

#[test]
fn a_free_window_lands_where_it_was_dropped_kept_on_the_output() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 3);
    command(&mut model, Command::SwitchWorkspace(Vertical::Up));
    let size = {
        let t = model.targets();
        (rect(&t, 2).w, rect(&t, 2).h)
    };

    drop_on(&mut model, 2, 1, 300.0, 200.0);
    assert_eq!(place_of(&model, 2), 1);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    let r = rect(&model.targets(), 2);
    assert_eq!((r.x, r.y, r.w, r.h), (300, 200, size.0, size.1));

    // Past the edge: kept on the output.
    drop_on(&mut model, 2, 1, 1900.0, 1070.0);
    let r = rect(&model.targets(), 2);
    assert!(r.x + r.w <= SCREEN.w && r.y + r.h <= SCREEN.h, "{r:?}");
}

#[test]
fn a_tiled_window_dropped_in_tiling_mode_keeps_the_layout_whole() {
    let mut model = model(Mode::Tiling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    drop_on(&mut model, 1, 1, 960.0, 540.0);
    assert_eq!(shape(&model), (vec![2, 1, 0], 0));
    drop_between(&mut model, 3, 0);
    assert_eq!(shape(&model), (vec![1, 1, 1, 0], 1));
    // What is shown is laid out on the whole output.
    let t = model.targets();
    let r = rect(&t, 2);
    assert!(r.w > SCREEN.w / 2, "{r:?}");
}

#[test]
fn a_drop_of_nothing_there_changes_nothing() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    let before = shape(&model);
    drop_on(&mut model, 99, 0, 10.0, 10.0);
    drop_on(&mut model, 1, 7, 10.0, 10.0);
    drop_on(&mut model, 1, 0, f64::NAN, 10.0);
    drop_between(&mut model, 99, 0);
    command(
        &mut model,
        Command::OverviewDrop {
            window: w(1),
            output: OutputId(9),
            workspace: 0,
            at: PointF::new(1.0, 1.0),
        },
    );
    assert_eq!(shape(&model), before);
}
