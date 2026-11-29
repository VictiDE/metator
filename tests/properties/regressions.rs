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

