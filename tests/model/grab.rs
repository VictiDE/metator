//! Moving and resizing with the pointer, through the model.

use metator::geom::{IRect, PointF, Size};
use metator::layout::Insertion;
use metator::model::{Command, Effect, GrabKind, Input, Mode, Model, PointerAction, Request, SeatId, WindowInfo};
use metator::stack::interact::Edges;

use super::{add, command, model, rect, w};

const SEAT: SeatId = SeatId(1);

fn at(x: f64, y: f64) -> PointF {
    PointF::new(x, y)
}

fn resized(model: &mut Model, n: u64, width: i32, height: i32) {
    model.apply(Input::WindowResized {
        id: w(n),
        size: Size::new(width, height),
    });
}

fn grab(model: &mut Model, x: f64, y: f64, action: PointerAction) {
    model.apply(Input::PointerMoved {
        seat: SEAT,
        at: at(x, y),
    });
    model.apply(Input::PointerBinding { seat: SEAT, action });
}

fn drag(model: &mut Model, dx: f64, dy: f64) {
    model.apply(Input::PointerOpMotion {
        seat: SEAT,
        delta: at(dx, dy),
    });
}

fn release(model: &mut Model, vx: f64, vy: f64) {
    model.apply(Input::PointerOpReleased {
        seat: SEAT,
        velocity: at(vx, vy),
    });
}

/// One free window of 800 × 600, centred: 560, 240.
fn one_free_window() -> Model {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    resized(&mut model, 1, 800, 600);
    assert_eq!(rect(&model.targets(), 1), IRect::new(560, 240, 800, 600));
    model
}

#[test]
fn a_free_window_follows_the_pointer_in_direct_mode() {
    let mut model = one_free_window();
    grab(&mut model, 600.0, 300.0, PointerAction::Move);
    assert_eq!(
        model.take_effects(),
        [Effect::StartPointerOp(SEAT), Effect::BeginDirect(w(1))]
    );
    model.apply(Input::DirectStarted {
        id: w(1),
        at: at(561.5, 240.0),
    });
    drag(&mut model, 100.0, 50.0);
    let targets = model.targets();
    assert_eq!(model.take_effects(), [Effect::DirectPosition(w(1), at(661.5, 290.0))]);
    // The target stays until the drop.
    assert_eq!(rect(&targets, 1), IRect::new(560, 240, 800, 600));
    model.targets();
    assert!(model.take_effects().is_empty(), "nothing new to say");

    release(&mut model, 1000.0, 0.0);
    assert_eq!(
        model.take_effects(),
        [Effect::EndDirect(w(1), PointF::default()), Effect::EndPointerOp(SEAT)]
    );
    assert_eq!(rect(&model.targets(), 1), IRect::new(662, 290, 800, 600));
    assert!(model.grab().is_none());
}

#[test]
fn nothing_under_the_pointer_starts_nothing() {
    let mut model = one_free_window();
    grab(&mut model, 10.0, 10.0, PointerAction::Move);
    assert!(model.grab().is_none());
    assert!(model.take_effects().is_empty());
}

#[test]
fn the_grab_position_chooses_the_edges() {
    let mut model = one_free_window();
    let edges = |model: &mut Model, x, y| {
        grab(model, x, y, PointerAction::Resize);
        let kind = model.grab().map(|g| g.kind);
        release(model, 0.0, 0.0);
        model.take_effects();
        kind
    };
    // Window 560..1360 × 240..840: thirds at 826 / 1093 and 440 / 640.
    let left = Edges {
        left: true,
        ..Edges::NONE
    };
    assert_eq!(edges(&mut model, 600.0, 500.0), Some(GrabKind::Resize(left)));
    let top_right = Edges {
        top: true,
        right: true,
        ..Edges::NONE
    };
    assert_eq!(edges(&mut model, 1300.0, 300.0), Some(GrabKind::Resize(top_right)));
    // The middle: the nearest corner.
    assert_eq!(
        edges(&mut model, 1000.0, 600.0),
        Some(GrabKind::Resize(Edges::BOTTOM_RIGHT))
    );
}

#[test]
fn a_resize_from_the_left_keeps_the_right_edge() {
    let mut model = one_free_window();
    grab(&mut model, 570.0, 540.0, PointerAction::Resize);
    model.take_effects();
    drag(&mut model, -100.0, 0.0);
    let targets = model.targets();
    let target = targets.windows[&w(1)];
    assert!(target.resizing);
    assert_eq!(target.rect.unwrap().size(), Size::new(900, 600), "proposed");
    // Not committed yet: the window stays where it is.
    assert_eq!(model.take_effects(), [Effect::DirectPosition(w(1), at(560.0, 240.0))]);

    resized(&mut model, 1, 900, 600);
    model.targets();
    assert_eq!(model.take_effects(), [Effect::DirectPosition(w(1), at(460.0, 240.0))]);
    release(&mut model, 0.0, 0.0);
    model.take_effects();
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(460, 240, 900, 600));
    assert!(!targets.windows[&w(1)].resizing);
}

#[test]
fn a_resize_keeps_to_the_size_hints() {
    let mut model = model(Mode::Stacking);
    model.apply(Input::WindowOpened {
        id: w(1),
        info: WindowInfo {
            min_size: Size::new(700, 500),
            max_size: Size::new(1000, 0),
            ..WindowInfo::default()
        },
    });
    resized(&mut model, 1, 800, 600);
    model.targets();
    grab(&mut model, 1300.0, 800.0, PointerAction::Resize);
    drag(&mut model, -400.0, -400.0);
    assert_eq!(model.grab().unwrap().size, Size::new(700, 500));
    drag(&mut model, 400.0, 400.0);
    assert_eq!(
        model.grab().unwrap().size,
        Size::new(1000, 1000),
        "no limit on the height"
    );
}

#[test]
fn a_maximized_window_leaves_its_state_when_dragged() {
    let mut model = one_free_window();
    // The exact geometry, without magnetic edges (which would pull its top
    // back to the screen's edge 10 px later).
    model.set_snap(metator::stack::snap::SnapSettings {
        magnet: 0,
        ..Default::default()
    });
    command(&mut model, Command::ToggleMaximize);
    resized(&mut model, 1, 1920, 1080);
    model.targets();
    grab(&mut model, 960.0, 20.0, PointerAction::Move);
    // The press alone leaves it maximized: a click or a double click on
    // its title bar never takes it out.
    assert!(model.window(w(1)).unwrap().maximized);
    model.apply(Input::DirectStarted {
        id: w(1),
        at: at(0.0, 0.0),
    });
    drag(&mut model, 2.0, 1.0);
    let targets = model.targets();
    assert!(model.window(w(1)).unwrap().maximized, "3 px is not a drag yet");
    assert_eq!(rect(&targets, 1), IRect::new(0, 0, 1920, 1080));
    assert!(
        !model
            .take_effects()
            .iter()
            .any(|e| matches!(e, Effect::DirectPosition(..))),
        "it does not move"
    );
    // Past the threshold: its own size, held at the same place across,
    // its top where the pointer took it.
    drag(&mut model, 10.0, 10.0);
    assert!(!model.window(w(1)).unwrap().maximized);
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(560, 0, 800, 600));
    assert_eq!(model.take_effects(), [Effect::DirectPosition(w(1), at(570.0, 10.0))]);
}

#[test]
fn a_maximized_window_pressed_and_released_without_a_drag_stays_maximized() {
    let mut model = one_free_window();
    let before = rect(&model.targets(), 1);
    command(&mut model, Command::ToggleMaximize);
    resized(&mut model, 1, 1920, 1080);
    model.targets();
    grab(&mut model, 960.0, 20.0, PointerAction::Move);
    drag(&mut model, 3.0, 0.0);
    release(&mut model, 0.0, 0.0);
    let targets = model.targets();
    assert!(model.window(w(1)).unwrap().maximized);
    assert_eq!(rect(&targets, 1), IRect::new(0, 0, 1920, 1080));
    assert!(model.grab().is_none());
    // And it still comes back where it was.
    command(&mut model, Command::ToggleMaximize);
    resized(&mut model, 1, before.w, before.h);
    assert_eq!(rect(&model.targets(), 1), before);
}

#[test]
fn a_window_s_own_requests_go_the_same_way() {
    let mut model = one_free_window();
    model.apply(Input::PointerMoved {
        seat: SEAT,
        at: at(700.0, 250.0),
    });
    model.apply(Input::Request {
        id: w(1),
        request: Request::Move { seat: SEAT },
    });
    assert_eq!(model.grab().unwrap().kind, GrabKind::Move);
    release(&mut model, 0.0, 0.0);
    model.apply(Input::Request {
        id: w(1),
        request: Request::Resize {
            seat: SEAT,
            edges: Edges::from_bits(1 | 8),
        },
    });
    let top_right = Edges {
        top: true,
        right: true,
        ..Edges::NONE
    };
    assert_eq!(model.grab().unwrap().kind, GrabKind::Resize(top_right));
}

#[test]
fn a_released_binding_ends_a_grab_that_never_saw_the_release() {
    let mut model = one_free_window();
    grab(&mut model, 600.0, 300.0, PointerAction::Move);
    model.take_effects();
    model.apply(Input::PointerBindingReleased { seat: SEAT });
    assert!(model.grab().is_none());
    assert!(model.take_effects().contains(&Effect::EndPointerOp(SEAT)));
}

#[test]
fn closing_or_switching_mode_ends_a_grab() {
    let mut model = one_free_window();
    grab(&mut model, 600.0, 300.0, PointerAction::Move);
    model.take_effects();
    command(&mut model, Command::ToggleMode);
    assert_eq!(
        model.take_effects(),
        [Effect::EndDirect(w(1), PointF::default()), Effect::EndPointerOp(SEAT)]
    );

    grab(&mut model, 600.0, 300.0, PointerAction::Move);
    model.take_effects();
    model.apply(Input::WindowClosed { id: w(1) });
    assert_eq!(
        model.take_effects(),
        [Effect::EndPointerOp(SEAT)],
        "the node is gone with the window"
    );
}

/// Two tiled windows: 8 and 964, 948 wide.
fn two_tiled() -> Model {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    add(&mut model, 2);
    model.targets();
    model
}

#[test]
fn a_tiled_window_dragged_over_a_column_s_middle_joins_it() {
    let mut model = two_tiled();
    grab(&mut model, 1400.0, 500.0, PointerAction::Move);
    assert!(model.grab().unwrap().tiled);
    drag(&mut model, -900.0, 300.0);
    let hint = model.grab().unwrap().hint.unwrap();
    assert_eq!(hint.hint.insertion, Insertion::InColumn { column: 0, row: 1 });
    release(&mut model, 0.0, 0.0);
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 528));
    assert_eq!(rect(&targets, 2), IRect::new(8, 544, 948, 528));
    assert_eq!(model.focus(), Some(w(2)));
}

#[test]
fn a_tiled_window_dropped_where_it_was_stays() {
    let mut model = two_tiled();
    grab(&mut model, 1400.0, 500.0, PointerAction::Move);
    drag(&mut model, 30.0, 0.0);
    release(&mut model, 0.0, 0.0);
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(8, 8, 948, 1064));
    assert_eq!(rect(&targets, 2), IRect::new(964, 8, 948, 1064));
}

#[test]
fn a_tiled_resize_changes_the_column_width_and_the_height_share() {
    let mut model = two_tiled();
    command(
        &mut model,
        Command::Layout(metator::layout::Message::ConsumeIntoColumn(
            metator::layout::Horizontal::Left,
        )),
    );
    model.targets();
    // The bottom right of window 2, the lower half of the column.
    grab(&mut model, 900.0, 1000.0, PointerAction::Resize);
    assert!(model.grab().unwrap().tiled);
    drag(&mut model, 192.0, -108.0);
    let ws = model.workspace(model.window(w(2)).unwrap().workspace).unwrap();
    assert!((ws.layout().column_width(w(2)).unwrap() - 0.6).abs() < 1e-9);
    assert!((ws.layout().window_height(w(2)).unwrap() - 0.4).abs() < 1e-9);
    release(&mut model, 0.0, 0.0);
    assert_eq!(model.take_effects().last(), Some(&Effect::EndPointerOp(SEAT)));
}
