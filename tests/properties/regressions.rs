//! The minimal cases the properties found, one test each, named after what
//! went wrong (shrunk by proptest, then written out by hand).

#![allow(dead_code, unused_imports)]

use metator::geom::{IRect, PointF, Rect, Size};
use metator::layout::{self, Centre, Direction, Kind, LayoutParams, Message};
use metator::model::{
    Activation, Command, FocusPolicy, Input, Mode, Model, NamedWorkspace, OutputId, PointerAction, Request, SeatId,
    Vertical, WindowId, WindowInfo,
};
use metator::stack::interact::Edges;
use metator::stack::snap;

const SEAT: SeatId = SeatId(1);

fn w(n: u64) -> WindowId {
    WindowId(n)
}

fn model(mode: Mode) -> Model {
    let mut model = Model::new(mode, LayoutParams::default());
    output(&mut model, 1, "DP-1", IRect::new(0, 0, 640, 480));
    model
}

fn output(model: &mut Model, id: u64, key: &str, area: IRect) {
    model.apply(Input::OutputAdded {
        id: OutputId(id),
        key: key.into(),
        area,
    });
}

fn open(model: &mut Model, n: u64) {
    model.apply(Input::WindowAdded { id: w(n) });
}

fn open_with(model: &mut Model, n: u64, info: WindowInfo) {
    model.apply(Input::WindowOpened { id: w(n), info });
}

fn command(model: &mut Model, command: Command) {
    model.apply(Input::Command(command));
}

fn commit(model: &mut Model, n: u64, width: i32, height: i32) {
    model.apply(Input::WindowResized {
        id: w(n),
        size: Size::new(width, height),
    });
}

fn shown_workspace(model: &Model, output: usize) -> Vec<WindowId> {
    model.outputs()[output]
        .active_workspace()
        .map(|w| w.windows.clone())
        .unwrap_or_default()
}

/// follows mouse), even when the large one is kept on top.
#[test]
fn the_window_under_the_pointer_is_the_one_drawn_there() {
    let mut model = model(Mode::Tiling);
    open(&mut model, 1);
    commit(&mut model, 1, 3000, 2000);
    command(&mut model, Command::ToggleOnTop);
    open(&mut model, 2);
    model.targets();
    // The second column: 324..632.
    assert_eq!(model.window_at(PointF::new(400.0, 200.0)), Some(w(2)));
}

/// A tab behind the shown one is not under the pointer.
#[test]
fn a_hidden_tab_is_not_under_the_pointer() {
    let mut model = model(Mode::Tiling);
    open(&mut model, 1);
    open(&mut model, 2);
    command(
        &mut model,
        Command::Layout(Message::ConsumeIntoColumn(layout::Horizontal::Left)),
    );
    command(&mut model, Command::Layout(Message::ToggleTabbed));
    command(&mut model, Command::Focus(Direction::Up));
    model.targets();
    // w1 is the shown tab, w2 (above it in the stack) is hidden.
    assert!(!model.is_shown(w(2)));
    assert_eq!(model.window_at(PointF::new(100.0, 200.0)), Some(w(1)));
}

/// its free windows their place back on it, not where it used to be.
#[test]
fn free_windows_come_back_onto_their_output() {
    let mut model = Model::new(Mode::Tiling, LayoutParams::default());
    output(&mut model, 1, "DP-1", IRect::new(0, -1080, 640, 480));
    open(&mut model, 1);
    command(&mut model, Command::ToggleFloating);
    model.targets();
    model.apply(Input::OutputRemoved { id: OutputId(1) });
    output(&mut model, 2, "DP-1", IRect::new(0, 0, 640, 480));
    model.targets();
    let free = model.window(w(1)).unwrap().free.unwrap();
    assert!(IRect::new(0, 0, 640, 480).contains_rect(free), "{free:?}");
}

/// removal, in one update: its workspaces still go home.
#[test]
fn a_monitor_replugged_within_one_update_keeps_its_workspaces() {
    let mut model = Model::new(Mode::Tiling, LayoutParams::default());
    output(&mut model, 1, "DP-1", IRect::new(0, 0, 640, 480));
    output(&mut model, 2, "HDMI-A-1", IRect::new(640, 0, 640, 480));
    command(&mut model, Command::FocusOutputId(OutputId(1)));
    open(&mut model, 1);
    command(&mut model, Command::FocusOutputId(OutputId(2)));
    model.targets();
    // The new DP-1 first, then the old one goes.
    output(&mut model, 3, "DP-1", IRect::new(0, 0, 640, 480));
    model.apply(Input::OutputRemoved { id: OutputId(1) });
    model.targets();
    let dp1 = model.outputs().iter().position(|o| o.id == OutputId(3)).unwrap();
    assert_eq!(shown_workspace(&model, dp1), [w(1)]);
}
