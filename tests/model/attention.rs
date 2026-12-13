//! Focus history, focus follows mouse, activation requests and urgency.

use metator::geom::PointF;
use metator::model::{Activation, Command, FocusPolicy, Input, Mode, Model, SeatId, Vertical};
use metator::state_out;

use super::{add, close, command, model, w};

fn policy(model: &mut Model, follows_mouse: bool, on_activation: Activation) {
    model.apply(Input::Focus(FocusPolicy {
        follows_mouse,
        on_activation,
        back_and_forth: false,
        warp_pointer: false,
    }));
}

fn pointer(model: &mut Model, x: f64, y: f64) {
    model.apply(Input::PointerMoved {
        seat: SeatId(1),
        at: PointF::new(x, y),
    });
}

#[test]
fn the_window_focused_before_takes_focus_back() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    model.apply(Input::WindowClicked { id: w(1) });
    // The layout neighbour of window 1 would be window 2; window 3 had
    // focus before it.
    close(&mut model, 1);
    assert_eq!(model.focus(), Some(w(3)));
    close(&mut model, 3);
    assert_eq!(model.focus(), Some(w(2)));
}

#[test]
fn each_workspace_remembers_its_history() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    model.apply(Input::WindowClicked { id: w(1) });
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 3);
    // Window 1 closes while its workspace is not shown: coming back gives
    // focus to the window that had it before.
    close(&mut model, 1);
    assert_eq!(model.focus(), Some(w(3)));
    command(&mut model, Command::SwitchWorkspace(Vertical::Up));
    assert_eq!(model.focus(), Some(w(2)));
}

#[test]
fn focus_follows_the_mouse_without_raising_or_scrolling() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    add(&mut model, 2);
    let targets = model.targets();
    // Cascade: 480, 135 and 512, 167, both 960 × 810.
    assert_eq!(targets.stack, [w(1), w(2)]);
    pointer(&mut model, 490.0, 140.0);
    assert_eq!(model.focus(), Some(w(2)), "off by default");

    policy(&mut model, true, Activation::Smart);
    pointer(&mut model, 490.0, 140.0);
    assert_eq!(model.focus(), Some(w(1)));
    assert_eq!(model.targets().stack, [w(1), w(2)], "not raised");
    pointer(&mut model, 1400.0, 900.0);
    assert_eq!(model.focus(), Some(w(2)));
    pointer(&mut model, 5.0, 5.0);
    assert_eq!(model.focus(), Some(w(2)), "nothing there: focus stays");
}

#[test]
fn focus_follows_the_mouse_only_to_windows_wholly_on_screen() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    model.targets();
    // Window 1 is off-screen to the left, window 2 at 8, window 3 at 964.
    policy(&mut model, true, Activation::Smart);
    pointer(&mut model, 500.0, 500.0);
    assert_eq!(model.focus(), Some(w(2)));
    command(&mut model, Command::Layout(metator::layout::Message::ResizeColumn(0.2)));
    model.targets();
    // Window 2's column is now 0.7 wide: window 3 is only partly shown.
    pointer(&mut model, 1700.0, 500.0);
    assert_eq!(model.focus(), Some(w(2)));
}

#[test]
fn activation_follows_the_policy() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 3);

    // Smart: a window on a hidden workspace is marked, not focused.
    model.apply(Input::Activation { id: w(1) });
    assert_eq!(model.focus(), Some(w(3)));
    assert!(model.window(w(1)).unwrap().urgent);
    let state = state_out::snapshot(&model);
    let workspaces = &state.outputs[0].workspaces;
    assert!(workspaces[0].urgent && !workspaces[1].urgent);

    // Shown and on the focused output: focused.
    add(&mut model, 4);
    model.apply(Input::Activation { id: w(3) });
    assert_eq!(model.focus(), Some(w(3)));

    // Focus: its workspace is shown.
    policy(&mut model, false, Activation::Focus);
    model.apply(Input::Activation { id: w(2) });
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(model.outputs()[0].active, 0);
    assert!(model.window(w(1)).unwrap().urgent, "still marked until it has focus");
}

#[test]
fn urgency_is_cleared_by_focus() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    policy(&mut model, false, Activation::Urgent);
    model.apply(Input::Activation { id: w(1) });
    assert_eq!(model.focus(), Some(w(2)));
    assert!(model.window(w(1)).unwrap().urgent);
    model.apply(Input::Urgent { id: w(2), urgent: true });
    assert!(
        !model.window(w(2)).unwrap().urgent,
        "the focused window needs no attention"
    );
    model.apply(Input::WindowClicked { id: w(1) });
    assert!(!model.window(w(1)).unwrap().urgent);
}
