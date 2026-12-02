//! Fixed workspaces (`[fixed_workspaces] count = N`), and the actions that
//! name a workspace or a window by id: a bar's activate and assign, a
//! window moved to a workspace by id with or without following, a
//! taskbar's maximize and fullscreen by id.

use metator::geom::IRect;
use metator::layout::LayoutParams;
use metator::model::{Command, Input, Mode, Model, OutputId, WorkspaceId};

use super::{SCREEN, add, close, command, model, w};

const RIGHT: IRect = IRect::new(1920, 0, 1920, 1080);

/// Each output's workspace numbers (or places, dynamic), with the shown one.
fn numbers(model: &Model) -> Vec<(Vec<usize>, usize)> {
    model
        .outputs()
        .iter()
        .map(|o| {
            (
                o.workspaces
                    .iter()
                    .enumerate()
                    .map(|(i, ws)| model.workspace_label(ws, i))
                    .collect(),
                model.workspace_label(&o.workspaces[o.active], o.active),
            )
        })
        .collect()
}

fn fixed(n: usize) -> Model {
    let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
    model.set_fixed(n);
    model.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-1".into(),
        area: SCREEN,
    });
    model
}

fn second_output(model: &mut Model) {
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "DP-2".into(),
        area: RIGHT,
    });
}

fn workspace_of(model: &Model, n: u64) -> usize {
    let ws = model.window(w(n)).unwrap().workspace;
    let output = model.output_of(ws).unwrap();
    let i = output.workspaces.iter().position(|x| x.id == ws).unwrap();
    model.workspace_label(&output.workspaces[i], i)
}

#[test]
fn n_workspaces_numbered_and_kept_empty() {
    let mut model = fixed(5);
    assert_eq!(numbers(&model), [(vec![1, 2, 3, 4, 5], 1)]);
    add(&mut model, 1);
    // Showing an empty one and leaving it keeps it.
    command(&mut model, Command::FocusWorkspace(4));
    assert_eq!(numbers(&model), [(vec![1, 2, 3, 4, 5], 4)]);
    command(&mut model, Command::FocusWorkspace(1));
    assert_eq!(numbers(&model), [(vec![1, 2, 3, 4, 5], 1)]);
    assert_eq!(model.focus(), Some(w(1)));
    // Past N: nothing.
    command(&mut model, Command::FocusWorkspace(6));
    assert_eq!(numbers(&model), [(vec![1, 2, 3, 4, 5], 1)]);
    // A window closed leaves its workspace there.
    command(&mut model, Command::FocusWorkspace(3));
    add(&mut model, 2);
    close(&mut model, 2);
    command(&mut model, Command::FocusWorkspace(1));
    assert_eq!(numbers(&model), [(vec![1, 2, 3, 4, 5], 1)]);
    // Reordering does nothing: numbers are the order.
    command(&mut model, Command::MoveWorkspaceToIndex(3));
    assert_eq!(numbers(&model), [(vec![1, 2, 3, 4, 5], 1)]);
}

#[test]
fn a_new_output_takes_the_lowest_free_number_and_n_is_global() {
    let mut model = fixed(10);
    add(&mut model, 1);
    second_output(&mut model);
    // DP-2 took workspace 2 (the lowest one DP-1 does not show).
    assert_eq!(numbers(&model)[1], (vec![2], 2));
    assert_eq!(numbers(&model)[0].0, vec![1, 3, 4, 5, 6, 7, 8, 9, 10]);
    // focus-workspace 2 from DP-1 goes to DP-2 (where 2 lives).
    command(&mut model, Command::FocusWorkspace(2));
    assert_eq!(model.focused_output(), Some(OutputId(2)));
    // And 7 back on DP-1, whatever output is named.
    command(
        &mut model,
        Command::FocusWorkspaceOn {
            output: OutputId(2),
            workspace: 7,
        },
    );
    assert_eq!(model.focused_output(), Some(OutputId(1)));
    assert_eq!(numbers(&model)[0].1, 7);
    // A window moved to workspace 2 goes to DP-2.
    command(&mut model, Command::FocusWorkspace(1));
    command(
        &mut model,
        Command::MoveToWorkspace {
            output: None,
            workspace: 2,
            column: false,
        },
    );
    assert_eq!(workspace_of(&model, 1), 2);
    assert_eq!(model.focused_output(), Some(OutputId(2)));
    // DP-2 goes: its workspace goes to DP-1, in order; it comes back with it.
    model.apply(Input::OutputRemoved { id: OutputId(2) });
    assert_eq!(numbers(&model)[0].0, (1..=10).collect::<Vec<_>>());
    second_output(&mut model);
    assert_eq!(numbers(&model)[1].0, vec![2]);
    assert_eq!(workspace_of(&model, 1), 2);
}

#[test]
fn the_count_can_change_while_running() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    command(&mut model, Command::SwitchWorkspace(metator::model::Vertical::Down));
    add(&mut model, 2);
    // Dynamic to fixed: the occupied ones are numbered first, in order.
    model.set_fixed(4);
    assert_eq!(numbers(&model), [(vec![1, 2, 3, 4], 2)]);
    assert_eq!(workspace_of(&model, 1), 1);
    assert_eq!(workspace_of(&model, 2), 2);
    // Fewer: numbers past the count go; a workspace with windows stays.
    command(&mut model, Command::FocusWorkspace(4));
    add(&mut model, 3);
    model.set_fixed(2);
    let (list, _) = &numbers(&model)[0];
    assert_eq!(&list[..2], &[1, 2]);
    assert_eq!(list.len(), 3, "the unnumbered one with a window stays: {list:?}");
    // Back to dynamic: an empty one at the end again.
    model.set_fixed(0);
    let output = &model.outputs()[0];
    assert!(output.workspaces.last().unwrap().is_empty());
}

#[test]
fn a_bar_activates_and_assigns_by_id() {
    let mut model = model(Mode::Scrolling);
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "DP-2".into(),
        area: RIGHT,
    });
    add(&mut model, 1);
    command(&mut model, Command::SwitchWorkspace(metator::model::Vertical::Down));
    add(&mut model, 2);
    let first: WorkspaceId = model.outputs()[0].workspaces[0].id;
    let second: WorkspaceId = model.outputs()[0].workspaces[1].id;
    command(&mut model, Command::FocusWorkspaceId(first));
    assert_eq!(model.outputs()[0].active, 0);
    assert_eq!(model.focus(), Some(w(1)));
    // Assign the second to DP-2: shown there, focus with its window.
    command(&mut model, Command::MoveWorkspaceIdToOutput(second, OutputId(2)));
    assert!(model.outputs()[1].workspaces.iter().any(|ws| ws.id == second));
    assert_eq!(model.focused_output(), Some(OutputId(2)));
    // The empty one at the end cannot be moved.
    let spare = model.outputs()[0].workspaces.last().unwrap().id;
    command(&mut model, Command::MoveWorkspaceIdToOutput(spare, OutputId(2)));
    assert!(model.outputs()[0].workspaces.iter().any(|ws| ws.id == spare));
}

#[test]
fn a_window_moves_to_a_workspace_by_id_with_or_without_following() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    let spare = model.outputs()[0].workspaces[1].id;
    // Without following: the shown workspace stays, focus goes to the
    // window that had it before there.
    command(
        &mut model,
        Command::MoveWindowToWorkspaceId {
            window: w(2),
            workspace: spare,
            follow: false,
        },
    );
    assert_eq!(model.outputs()[0].active, 0);
    assert_eq!(model.window(w(2)).unwrap().workspace, spare);
    assert_eq!(model.focus(), Some(w(1)));
    assert_eq!(model.outputs()[0].workspaces.len(), 3, "a new empty one at the end");
    // A window without focus, following: its workspace is shown, it is focused.
    let first = model.outputs()[0].workspaces[0].id;
    command(
        &mut model,
        Command::MoveWindowToWorkspaceId {
            window: w(2),
            workspace: first,
            follow: true,
        },
    );
    assert_eq!(model.window(w(2)).unwrap().workspace, first);
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(model.outputs()[0].workspaces.len(), 2, "the emptied one went");
    // An unknown workspace: nothing.
    command(
        &mut model,
        Command::MoveWindowToWorkspaceId {
            window: w(2),
            workspace: WorkspaceId(999),
            follow: true,
        },
    );
    assert_eq!(model.window(w(2)).unwrap().workspace, first);
}

#[test]
fn a_taskbar_maximizes_and_fullscreens_by_id() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::SetMaximizedId(w(1), true));
    assert!(model.window(w(1)).unwrap().maximized);
    assert!(!model.window(w(2)).unwrap().maximized);
    command(&mut model, Command::SetMaximizedId(w(1), false));
    assert!(!model.window(w(1)).unwrap().maximized);
    command(&mut model, Command::SetFullscreenId(w(2), true));
    assert!(model.window(w(2)).unwrap().fullscreen);
    command(&mut model, Command::SetFullscreenId(w(2), false));
    assert!(!model.window(w(2)).unwrap().fullscreen);
}
