//! Pure tests of the model: inputs in, targets out, no compositor.

mod attention;
mod bindings;
mod corners;
mod decisions;
mod determinism;
mod dock;
mod dock_strip;
mod effects;
mod fit;
mod fixed;
mod focus;
mod fullscreen;
mod grab;
mod hints;
mod layouts;
mod modes;
mod named;
mod opening;
mod outputs;
mod overview;
mod pixels;
mod placed;
mod sizing;
mod stacking;
mod states;
mod strip;
mod transition;
mod workspaces;

use metator::geom::IRect;
use metator::layout::LayoutParams;
use metator::model::{Command, Input, Mode, Model, OutputId, Targets, WindowId};

pub const SCREEN: IRect = IRect::new(0, 0, 1920, 1080);

pub fn w(n: u64) -> WindowId {
    WindowId(n)
}

/// A model in the given mode with one 1920 × 1080 output and default
/// parameters (columns of half the width, gaps 8).
pub fn model(mode: Mode) -> Model {
    let mut model = Model::new(mode, LayoutParams::default());
    model.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-1".into(),
        area: SCREEN,
    });
    model
}

pub fn add(model: &mut Model, n: u64) {
    model.apply(Input::WindowAdded { id: w(n) });
}

pub fn close(model: &mut Model, n: u64) {
    model.apply(Input::WindowClosed { id: w(n) });
}

pub fn command(model: &mut Model, command: Command) {
    model.apply(Input::Command(command));
}

/// Between the mode a test is in and stacking, either way: what
/// `toggle-mode` did when there were two modes (scrolling or tiling, and
/// stacking).
pub fn toggle_stacking(model: &mut Model) {
    let to = if model.mode() == Mode::Stacking {
        model.arrangement()
    } else {
        Mode::Stacking
    };
    model.apply(Input::Command(Command::SetMode(to)));
}

/// The target rectangle of a window.
pub fn rect(targets: &Targets, n: u64) -> IRect {
    targets.windows[&w(n)].rect.expect("window has a target")
}

pub fn visible(targets: &Targets, n: u64) -> bool {
    targets.windows[&w(n)].visible
}
