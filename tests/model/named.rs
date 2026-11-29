//! Named workspaces, moving a workspace to another output, back and forth,
//! moving a window to a workspace without following it.

use metator::geom::IRect;
use metator::layout::{Horizontal, Kind};
use metator::model::{Command, Input, Mode, NamedWorkspace, OutputId};

use super::{add, command, model, rect, visible, w};

fn named(name: &str, output: Option<&str>, layout: Option<Kind>) -> NamedWorkspace {
    NamedWorkspace {
        name: name.into(),
        output: output.map(Into::into),
        layout,
    }
}

fn names(model: &metator::model::Model, o: usize) -> Vec<Option<String>> {
    model.outputs()[o].workspaces.iter().map(|w| w.name.clone()).collect()
}

#[test]
fn named_workspaces_are_made_on_top_and_stay_when_empty() {
    let mut model = model(Mode::Tiling);
    model.set_named_workspaces(vec![
        named("web", None, None),
        named("chat", None, Some(Kind::Monocle)),
        named("side", Some("DP-2"), None),
    ]);
    assert_eq!(names(&model, 0), [Some("web".into()), Some("chat".into()), None]);
    assert_eq!(model.outputs()[0].active, 2, "what was shown stays shown");
    assert_eq!(model.outputs()[0].workspaces[1].layout().name(), "monocle");
    assert_eq!(model.named_workspace("chat"), Some((OutputId(1), 1)));
    assert_eq!(model.named_workspace("side"), None, "its output is not there");

    // Shown and left empty, it stays.
    command(&mut model, Command::FocusWorkspace(1));
    add(&mut model, 1);
    command(&mut model, Command::FocusWorkspace(2));
    command(&mut model, Command::FocusWorkspace(3));
    assert_eq!(names(&model, 0), [Some("web".into()), Some("chat".into()), None]);
    let state = metator::state_out::snapshot(&model);
    assert_eq!(state.outputs[0].workspaces[1].name.as_deref(), Some("chat"));

    // Its output appears: made there.
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "DP-2".into(),
        area: IRect::new(1920, 0, 1920, 1080),
    });
    assert_eq!(model.named_workspace("side"), Some((OutputId(2), 0)));
    // It goes with its windows when the output goes, and comes back.
    model.apply(Input::OutputRemoved { id: OutputId(2) });
    assert!(names(&model, 0).contains(&Some("side".into())));
    model.apply(Input::OutputAdded {
        id: OutputId(3),
        key: "DP-2".into(),
        area: IRect::new(1920, 0, 1920, 1080),
    });
    assert_eq!(model.named_workspace("side"), Some((OutputId(3), 0)));
}

fn two_outputs() -> metator::model::Model {
    let mut model = model(Mode::Tiling);
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "DP-2".into(),
        area: IRect::new(1920, 0, 1920, 1080),
    });
    model
}

#[test]
fn a_workspace_moves_to_the_output_beside_with_its_windows() {
    let mut model = two_outputs();
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::MoveWorkspaceToOutput(Horizontal::Right));
    let right = &model.outputs()[1];
    assert_eq!(right.workspaces[right.active].windows, [w(1), w(2)]);
    assert_eq!(model.focused_output(), Some(OutputId(2)));
    assert_eq!(model.focus(), Some(w(2)), "focus stays on its window");
    let t = model.targets();
    assert_eq!(rect(&t, 1), IRect::new(1928, 8, 948, 1064));
    let left = &model.outputs()[0];
    assert!(left.workspaces[left.active].is_empty());
    assert_eq!(left.workspaces.len(), 1);
    // The empty one at the end does not move.
    command(&mut model, Command::FocusOutput(Horizontal::Left));
    command(&mut model, Command::MoveWorkspaceToOutput(Horizontal::Right));
    assert_eq!(model.outputs()[1].workspaces.len(), 2);
}

#[test]
fn back_and_forth_between_two_workspaces() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    model.targets();
    command(&mut model, Command::FocusWorkspace(2));
    add(&mut model, 2);
    model.targets();
    command(&mut model, Command::FocusWorkspacePrevious);
    assert_eq!(model.outputs()[0].active, 0);
    assert_eq!(model.focus(), Some(w(1)));
    model.targets();
    command(&mut model, Command::FocusWorkspacePrevious);
    assert_eq!(model.outputs()[0].active, 1);
    assert_eq!(model.focus(), Some(w(2)));
}

#[test]
fn a_window_moves_to_a_workspace_and_the_view_stays() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(
        &mut model,
        Command::MoveWindowTo {
            window: w(1),
            workspace: 1,
        },
    );
    let output = &model.outputs()[0];
    assert_eq!(output.active, 0);
    assert_eq!(output.workspaces[1].windows, [w(1)]);
    assert_eq!(output.workspaces.len(), 3, "a new empty one at the end");
    let t = model.targets();
    assert!(!visible(&t, 1) && visible(&t, 2));
    assert_eq!(model.focus(), Some(w(2)));
    // The focused one: focus goes to what is left.
    command(
        &mut model,
        Command::MoveWindowTo {
            window: w(2),
            workspace: 1,
        },
    );
    assert_eq!(model.focus(), None);
}
