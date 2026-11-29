//! Layouts per workspace through the model: choosing and cycling them,
//! what monocle hides, maximized and floating windows above, dragging in a
//! list layout, the layout new workspaces get.

use metator::geom::{IRect, PointF};
use metator::layout::{Direction, Insertion, Kind, Message};
use metator::model::{Command, Input, Mode, PointerAction, SeatId};

use super::{SCREEN, add, close, command, model, rect, visible, w};

fn layout_of(model: &metator::model::Model) -> &'static str {
    model.outputs()[0].workspaces[0].layout().name()
}

#[test]
fn a_workspace_takes_another_layout_and_keeps_its_windows_in_order() {
    let mut model = model(Mode::Tiling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    command(&mut model, Command::SetLayout(Kind::MasterStack));
    assert_eq!(layout_of(&model), "master-stack");
    let t = model.targets();
    assert_eq!(rect(&t, 1), IRect::new(8, 8, 1044, 1064));
    assert_eq!(rect(&t, 2), IRect::new(1060, 8, 852, 528));
    assert_eq!(rect(&t, 3), IRect::new(1060, 544, 852, 528));
    assert_eq!(model.focus(), Some(w(3)), "focus stays");

    // grow-column grows the master area.
    command(&mut model, Command::Layout(Message::ResizeColumn(0.1)));
    assert_eq!(rect(&model.targets(), 1).w, 1235);

    // The other workspaces keep theirs.
    command(&mut model, Command::FocusWorkspace(2));
    add(&mut model, 4);
    assert_eq!(model.outputs()[0].workspaces[1].layout().name(), "columns");
}

#[test]
fn next_and_previous_layout_go_round_the_cycle() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    command(&mut model, Command::CycleLayout(true));
    assert_eq!(layout_of(&model), "master-stack");
    command(&mut model, Command::CycleLayout(false));
    command(&mut model, Command::CycleLayout(false));
    assert_eq!(layout_of(&model), "dwindle", "round from the first to the last");

    // A shorter cycle; a layout outside it goes to the cycle's first.
    model.set_layouts(Kind::Columns, &[Kind::Columns, Kind::Monocle]);
    command(&mut model, Command::CycleLayout(true));
    assert_eq!(layout_of(&model), "columns");
    command(&mut model, Command::CycleLayout(true));
    assert_eq!(layout_of(&model), "monocle");
    command(&mut model, Command::CycleLayout(true));
    assert_eq!(layout_of(&model), "columns");
}

#[test]
fn an_empty_workspace_takes_a_layout_too() {
    let mut model = model(Mode::Tiling);
    command(&mut model, Command::SetLayout(Kind::Grid));
    for n in 1..=3 {
        add(&mut model, n);
    }
    assert_eq!(rect(&model.targets(), 3), IRect::new(8, 544, 1904, 528));
}

#[test]
fn monocle_shows_the_focused_window_only() {
    let mut model = model(Mode::Tiling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    command(&mut model, Command::SetLayout(Kind::Monocle));
    let t = model.targets();
    assert!(visible(&t, 3) && !visible(&t, 1) && !visible(&t, 2));
    assert!((1..=3).all(|n| rect(&t, n) == IRect::new(8, 8, 1904, 1064)));

    command(&mut model, Command::Focus(Direction::Left));
    let t = model.targets();
    assert_eq!(model.focus(), Some(w(2)));
    assert!(visible(&t, 2) && !visible(&t, 3));
    assert_eq!(t.stack.last(), Some(&w(2)), "the shown one on top");

    // Closing it shows the one that had focus before.
    close(&mut model, 2);
    let t = model.targets();
    assert_eq!(model.focus(), Some(w(3)));
    assert!(visible(&t, 3) && !visible(&t, 1));

    // In stacking mode every window is free and shown.
    command(&mut model, Command::ToggleMode);
    let t = model.targets();
    assert!(visible(&t, 1) && visible(&t, 3));
}

#[test]
fn maximized_and_floating_windows_stay_above_a_list_layout() {
    let mut model = model(Mode::Tiling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    command(&mut model, Command::SetLayout(Kind::Grid));
    command(&mut model, Command::Focus(Direction::Left));
    command(&mut model, Command::Focus(Direction::Up));
    assert_eq!(model.focus(), Some(w(1)));
    command(&mut model, Command::ToggleMaximize);
    let t = model.targets();
    assert_eq!(rect(&t, 1), IRect::new(8, 8, 1904, 1064));
    assert_eq!(rect(&t, 2), IRect::new(964, 8, 948, 528), "the others keep their cells");
    assert_eq!(t.stack.last(), Some(&w(1)));

    // A floating window is above the maximized tiled one.
    command(&mut model, Command::Focus(Direction::Right));
    add(&mut model, 4);
    command(&mut model, Command::ToggleFloating);
    let t = model.targets();
    assert_eq!(t.stack.last(), Some(&w(4)));
    let order: Vec<_> = t.stack.iter().filter(|id| **id != w(4)).collect();
    assert_eq!(order.last(), Some(&&w(1)));
}

#[test]
fn a_window_dragged_in_a_grid_takes_the_cell_it_is_dropped_on() {
    let seat = SeatId(1);
    let mut model = model(Mode::Tiling);
    for n in 1..=4 {
        add(&mut model, n);
    }
    command(&mut model, Command::SetLayout(Kind::Grid));
    model.targets();
    // From the first cell to the last.
    model.apply(Input::PointerMoved {
        seat,
        at: PointF::new(400.0, 300.0),
    });
    model.apply(Input::PointerBinding {
        seat,
        action: PointerAction::Move,
    });
    model.apply(Input::PointerOpMotion {
        seat,
        delta: PointF::new(1100.0, 500.0),
    });
    let hint = model.grab().unwrap().hint.unwrap();
    assert_eq!(hint.hint.insertion, Insertion::At(3));
    assert_eq!(hint.hint.rect.round(), IRect::new(964, 544, 948, 528));
    model.apply(Input::PointerOpReleased {
        seat,
        velocity: PointF::default(),
    });
    let t = model.targets();
    assert_eq!(rect(&t, 1), IRect::new(964, 544, 948, 528));
    assert_eq!(rect(&t, 2), IRect::new(8, 8, 948, 528));
    assert_eq!(model.focus(), Some(w(1)));
}

#[test]
fn new_workspaces_get_the_default_layout() {
    let mut model = model(Mode::Tiling);
    model.set_layouts(Kind::Spiral, &[]);
    add(&mut model, 1);
    assert_eq!(layout_of(&model), "spiral", "the empty workspace at the end took it");
    command(&mut model, Command::FocusWorkspace(2));
    assert_eq!(model.outputs()[0].workspaces[1].layout().name(), "spiral");
    assert_eq!(model.outputs()[0].area, SCREEN);
}

#[test]
fn a_column_moves_to_another_workspace_whole_and_tabbed() {
    let mut model = model(Mode::Tiling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    // w3 joins w2's column; the column is tabbed.
    command(
        &mut model,
        Command::Layout(Message::ConsumeIntoColumn(metator::layout::Horizontal::Left)),
    );
    command(&mut model, Command::Layout(Message::ToggleTabbed));
    let t = model.targets();
    assert!(!visible(&t, 2) && visible(&t, 3));
    assert_eq!(model.tabs(w(3)).map(|t| t.windows), Some(vec![w(2), w(3)]));

    command(
        &mut model,
        Command::MoveColumnToWorkspace(metator::model::Vertical::Down),
    );
    let output = &model.outputs()[0];
    assert_eq!(output.active, 1, "the view follows the column");
    assert_eq!(output.workspaces[1].layout().windows(), [w(2), w(3)]);
    assert_eq!(output.workspaces[0].windows, [w(1)]);
    assert_eq!(model.focus(), Some(w(3)));
    let t = model.targets();
    assert!(visible(&t, 3) && !visible(&t, 2), "still tabbed");
    assert_eq!(rect(&t, 3), IRect::new(8, 8, 948, 1064));

    // Back up: w1's workspace, beside its column.
    command(&mut model, Command::MoveColumnToWorkspace(metator::model::Vertical::Up));
    let output = &model.outputs()[0];
    assert_eq!(output.workspaces[0].layout().windows(), [w(1), w(2), w(3)]);
    assert_eq!(output.workspaces.len(), 2, "the emptied workspace went");
}

#[test]
fn a_column_moves_to_the_output_beside() {
    let mut model = model(Mode::Tiling);
    model.apply(Input::OutputAdded {
        id: metator::model::OutputId(2),
        key: "DP-2".into(),
        area: IRect::new(1920, 0, 1920, 1080),
    });
    for n in 1..=2 {
        add(&mut model, n);
    }
    command(
        &mut model,
        Command::Layout(Message::ConsumeIntoColumn(metator::layout::Horizontal::Left)),
    );
    command(
        &mut model,
        Command::MoveColumnToOutput(metator::layout::Horizontal::Right),
    );
    let right = &model.outputs()[1];
    assert_eq!(right.workspaces[0].layout().windows(), [w(1), w(2)]);
    assert_eq!(model.focused_output(), Some(metator::model::OutputId(2)));
    let t = model.targets();
    assert_eq!(rect(&t, 1), IRect::new(1928, 8, 948, 528));
    assert_eq!(rect(&t, 2), IRect::new(1928, 544, 948, 528));
}
