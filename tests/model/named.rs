//! Named workspaces, moving a workspace to another output, back and forth,
//! moving a window to a workspace without following it.

use metator::geom::IRect;
use metator::layout::{Horizontal, Kind};
use metator::model::{Activation, Command, FocusPolicy, Input, Mode, NamedWorkspace, OutputId};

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
    // In tiling mode, where a named workspace's own layout is shown
    // (modes.rs: scrolling).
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
    // An update ends: an output that comes later finds them made (only
    // outputs announced in one update share them out).
    model.targets();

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

#[test]
fn a_name_that_leaves_the_settings_is_an_ordinary_workspace_again() {
    let mut model = model(Mode::Scrolling);
    model.set_named_workspaces(vec![named("web", None, None), named("chat", None, None)]);
    assert_eq!(names(&model, 0), [Some("web".into()), Some("chat".into()), None]);
    // Settings changed: only "chat" is left. "web" is empty and no longer
    // named, so it goes; "chat" stays.
    model.set_named_workspaces(vec![named("chat", None, None)]);
    assert_eq!(names(&model, 0), [Some("chat".into()), None]);
    assert_eq!(model.named_workspace("web"), None);
    // One with a window keeps the window, and goes when it is empty.
    command(&mut model, Command::FocusWorkspace(1));
    add(&mut model, 1);
    model.set_named_workspaces(Vec::new());
    assert_eq!(names(&model, 0), [None, None]);
    assert_eq!(model.outputs()[0].workspaces[0].windows, [w(1)]);
}

fn two_outputs() -> metator::model::Model {
    let mut model = model(Mode::Scrolling);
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
    let mut model = model(Mode::Scrolling);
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
    let mut model = model(Mode::Scrolling);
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

#[test]
fn the_shell_sees_every_window_with_where_it_is_drawn() {
    use metator::layout::Message;
    use metator::model::WindowInfo;
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        model.apply(Input::WindowOpened {
            id: w(n),
            info: WindowInfo {
                identifier: Some(format!("win-{n}")),
                app_id: Some("foot".into()),
                ..WindowInfo::default()
            },
        });
    }
    // w3 in w2's column, tabbed; w1 floating.
    command(
        &mut model,
        Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)),
    );
    command(&mut model, Command::Layout(Message::ToggleTabbed));
    command(&mut model, Command::FocusWindow(w(1)));
    command(&mut model, Command::ToggleFloating);
    command(&mut model, Command::ToggleOnTop);
    model.targets();
    let state = metator::state_out::snapshot(&model);
    let ids: Vec<_> = state.windows.iter().map(|w| w.id.clone().unwrap()).collect();
    assert_eq!(
        ids,
        ["win-2", "win-3", "win-1"],
        "the layout's order, then the free ones"
    );
    let w2 = &state.windows[0];
    assert!(w2.tiled && w2.tabbed && !w2.visible, "behind its tab");
    assert_eq!(w2.rect, Some([8, 8, 948, 1064]));
    assert_eq!(w2.content, w2.rect, "no frame here");
    let w3 = &state.windows[1];
    assert!(w3.visible && w3.tabbed);
    let w1 = &state.windows[2];
    assert!(w1.floating && w1.always_on_top && w1.focused && !w1.tiled);
    assert_eq!((w1.output.as_deref(), w1.workspace), (Some("DP-1"), Some(1)));
    assert_eq!(
        state.outputs[0].workspaces[0].window_ids,
        [Some("win-2".into()), Some("win-3".into()), Some("win-1".into())]
    );
}

#[test]
fn the_shown_workspace_s_number_goes_back_and_forth_when_asked() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    model.targets();
    command(&mut model, Command::FocusWorkspace(2));
    add(&mut model, 2);
    model.targets();
    // Off (the default): Super+2 on workspace 2 stays there.
    command(&mut model, Command::FocusWorkspace(2));
    assert_eq!(model.outputs()[0].active, 1);
    model.apply(Input::Focus(FocusPolicy {
        follows_mouse: false,
        on_activation: Activation::Smart,
        back_and_forth: true,
        warp_pointer: false,
    }));
    command(&mut model, Command::FocusWorkspace(2));
    assert_eq!(model.outputs()[0].active, 0, "back to the one before");
    assert_eq!(model.focus(), Some(w(1)));
    model.targets();
    command(&mut model, Command::FocusWorkspace(1));
    assert_eq!(model.outputs()[0].active, 1, "and forth again");
    assert_eq!(model.focus(), Some(w(2)));
    // Another workspace's number goes there, as ever.
    model.targets();
    command(&mut model, Command::FocusWorkspace(1));
    command(&mut model, Command::FocusWorkspace(3));
    assert_eq!(model.outputs()[0].active, 2);
    // Past the last is the last: a corner bound to workspace 99 goes to
    // the empty one at the end and, again, back.
    command(&mut model, Command::FocusWorkspace(1));
    model.targets();
    command(&mut model, Command::FocusWorkspace(99));
    assert_eq!(model.outputs()[0].active, 2);
    model.targets();
    command(&mut model, Command::FocusWorkspace(99));
    assert_eq!(model.outputs()[0].active, 0);
}
