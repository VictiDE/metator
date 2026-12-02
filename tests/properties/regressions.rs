//! The minimal cases the properties found, one test each, named after what
//! went wrong (shrunk by proptest, then written out by hand).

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

// The hit test -------------------------------------------------------------

/// A tiled window larger than its slot is drawn only over its slot; the
/// pointer over its neighbour is over the neighbour (Super + drag, focus
/// follows mouse), even when the large one is kept on top.
#[test]
fn the_window_under_the_pointer_is_the_one_drawn_there() {
    let mut model = model(Mode::Scrolling);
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
    let mut model = model(Mode::Scrolling);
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

// Outputs ------------------------------------------------------------------

/// A monitor that comes back elsewhere (or at another resolution) gives
/// its free windows their place back on it, not where it used to be.
#[test]
fn free_windows_come_back_onto_their_output() {
    let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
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

/// limen tells a replugged monitor's new output before the old one's
/// removal, in one update: its workspaces still go home.
#[test]
fn a_monitor_replugged_within_one_update_keeps_its_workspaces() {
    let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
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

// Restarting -----------------------------------------------------------

/// A minimized window lower in the stack than the shown
/// ones of its workspace comes first; the shown workspace must not come
/// back empty.
#[test]
fn a_restart_shows_the_workspace_that_was_shown() {
    let mut model = model(Mode::Scrolling);
    restore(&mut model, 1, 0, false, true, None);
    restore(&mut model, 2, 0, true, false, None);
    model.targets();
    assert_eq!(shown_workspace(&model, 0), [w(1), w(2)]);
    assert!(model.is_shown(w(2)));
    assert_eq!(model.focus(), Some(w(2)));
}

/// What a restarted metator gets for a window: opened, then put back.
fn restore(model: &mut Model, n: u64, index: usize, shown: bool, minimized: bool, name: Option<&str>) {
    open(model, n);
    model.apply(Input::Restore {
        id: w(n),
        place: Some(("DP-1".into(), index)),
        name: name.map(String::from),
        shown,
        minimized,
        saved: None,
    });
}

/// Workspaces come back in the order of their indices, whichever of their
/// windows limen announces first.
#[test]
fn a_restart_keeps_the_order_of_workspaces() {
    let mut model = model(Mode::Scrolling);
    restore(&mut model, 1, 0, false, false, None);
    restore(&mut model, 2, 1, true, false, None);
    model.targets();
    let order: Vec<Vec<WindowId>> = model.outputs()[0]
        .workspaces
        .iter()
        .filter(|w| !w.is_empty())
        .map(|w| w.windows.clone())
        .collect();
    assert_eq!(order, [vec![w(1)], vec![w(2)]]);
}

/// A window that took focus as it opened and was then put on a hidden
/// workspace does not keep it.
#[test]
fn a_restart_leaves_no_focus_on_a_hidden_window() {
    let mut model = model(Mode::Scrolling);
    restore(&mut model, 1, 0, false, false, None);
    model.targets();
    assert_eq!(model.focus(), None);
    // The shown (empty) workspace stays after it, as before.
    assert_eq!(model.outputs()[0].active, 1);
}

/// A window on a named workspace goes back to it by name,
/// also when it was not shown.
#[test]
fn a_restart_puts_windows_back_on_named_workspaces() {
    let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
    model.set_named_workspaces(vec![NamedWorkspace {
        name: "web".into(),
        output: None,
        layout: None,
    }]);
    output(&mut model, 1, "DP-1", IRect::new(0, 0, 640, 480));
    restore(&mut model, 1, 0, false, false, Some("web"));
    restore(&mut model, 2, 1, true, false, None);
    model.targets();
    let ws = &model.outputs()[0].workspaces;
    assert_eq!(ws[0].name.as_deref(), Some("web"));
    assert_eq!(ws[0].windows, [w(1)]);
    assert_eq!(shown_workspace(&model, 0), [w(2)]);
}

/// A window put back on the focused workspace does not take the view from
/// the focused one.
#[test]
fn a_restored_window_leaves_the_view_on_the_focused_one() {
    let mut model = model(Mode::Scrolling);
    // One column at a time on the screen.
    model.apply(Input::Params(LayoutParams {
        default_width: 0.9,
        ..LayoutParams::default()
    }));
    restore(&mut model, 1, 0, true, false, None);
    restore(&mut model, 2, 0, true, false, None);
    restore(&mut model, 3, 0, true, false, None);
    model.apply(Input::WindowClicked { id: w(1) });
    model.targets();
    // Restored later on the same workspace: w4 opens elsewhere first.
    command(&mut model, Command::FocusWorkspace(2));
    open(&mut model, 4);
    command(&mut model, Command::FocusWorkspace(1));
    model.apply(Input::Restore {
        id: w(4),
        place: Some(("DP-1".into(), 0)),
        name: None,
        shown: true,
        minimized: false,
        saved: None,
    });
    model.targets();
    let focus = model.focus().unwrap();
    let slot = model.window(focus).unwrap().slot.unwrap();
    assert!(slot.x >= 0 && slot.right() <= 640, "focused {focus:?} at {slot:?}");
}

/// Parents announced in a loop (a window naming its own dialog) make no
/// loop: a restart used to hang focusing a modal dialog's modal parent.
/// The claim made on a window not there yet is the one dropped (windows
/// come to a restarted metator in stacking order, a parent before its
/// dialogs): 2 is 1's dialog, and 1's later claim on 2 is dropped too.
#[test]
fn parents_never_form_a_loop() {
    let mut model = model(Mode::Scrolling);
    let modal_of = |p: u64| WindowInfo {
        parent: Some(w(p)),
        modal: true,
        ..WindowInfo::default()
    };
    // 1 names 2 before 2 is there; 2 then names 1.
    open_with(&mut model, 1, modal_of(2));
    open_with(&mut model, 2, modal_of(1));
    model.apply(Input::WindowClicked { id: w(1) });
    model.apply(Input::WindowInfo {
        id: w(1),
        info: modal_of(2),
    });
    model.apply(Input::WindowClicked { id: w(2) });
    let targets = model.targets();
    assert!(targets.focus.is_some());
    assert_eq!(model.window(w(1)).unwrap().info.parent, None);
    assert_eq!(model.window(w(2)).unwrap().info.parent, Some(w(1)));
}

/// A loop of three parents, closed by the bottom window after the others
/// opened (dropped then), comes back to a restarted metator, which is told
/// of the windows in stacking order with the parents their clients name:
/// the claim on a window announced later is dropped, the same one as
/// before, and every dialog keeps its parent. The first claim used to be
/// kept, and the top window lost its parent instead (the general case of
/// `a_restart_keeps_a_fullscreen_window_with_a_dialog_in_its_place`).
#[test]
fn a_loop_of_parents_is_broken_after_a_restart_where_it_was() {
    let child_of = |p: Option<u64>| WindowInfo {
        parent: p.map(w),
        ..WindowInfo::default()
    };
    let mut old = model(Mode::Scrolling);
    open_with(&mut old, 1, child_of(None));
    open_with(&mut old, 2, child_of(Some(1)));
    open_with(&mut old, 3, child_of(Some(2)));
    old.apply(Input::WindowInfo {
        id: w(1),
        info: child_of(Some(3)),
    });
    let parents =
        |model: &Model| -> Vec<Option<WindowId>> { (1..=3).map(|n| model.window(w(n)).unwrap().info.parent).collect() };
    let kept = vec![None, Some(w(1)), Some(w(2))];
    assert_eq!(parents(&old), kept);
    let stack = old.targets().stack;
    assert_eq!(stack, vec![w(1), w(2), w(3)]);
    // The clients still name 1 → 3 → 2 → 1.
    let mut restarted = model(Mode::Scrolling);
    let named = [Some(3), Some(1), Some(2)];
    for id in stack {
        open_with(&mut restarted, id.0, child_of(named[id.0 as usize - 1]));
    }
    assert_eq!(parents(&restarted), kept);
}

// Focus ----------------------------------------------------------------

/// A sticky window whose output goes is with the output that takes its
/// workspaces meanwhile, and goes back to its own when it comes back (the
/// same connector), also in the same update: until the next targets
/// carried it to the shown workspace, it stayed on a workspace that is not
/// shown, which the new output took back with it, and the focus with it
/// (I-F2). One update ends as two do (the general case of
/// `a_sticky_dialog_stays_with_the_focused_output_when_its_output_is_replaced`).
#[test]
fn a_sticky_window_goes_back_when_the_connector_comes_back_at_once() {
    let run = |at_once: bool| {
        let mut model = model(Mode::Scrolling);
        output(&mut model, 2, "HDMI-A-1", IRect::new(640, 0, 640, 480));
        open(&mut model, 1);
        command(&mut model, Command::ToggleSticky);
        open(&mut model, 2);
        model.targets();
        model.apply(Input::OutputRemoved { id: OutputId(1) });
        if !at_once {
            let t = model.targets();
            assert!(t.windows[&w(1)].visible, "with the output left meanwhile");
            assert_eq!(
                model.output_of(model.window(w(1)).unwrap().workspace).map(|o| o.id),
                Some(OutputId(2))
            );
        }
        output(&mut model, 3, "DP-1", IRect::new(0, 0, 640, 480));
        model.targets();
        let output_of = |n: u64| model.output_of(model.window(w(n)).unwrap().workspace).map(|o| o.id);
        let focus = model.focus();
        if let Some(f) = focus {
            assert_eq!(output_of(f.0), model.focused_output(), "I-F2, at once: {at_once}");
        }
        (output_of(1), output_of(2), focus, model.focused_output())
    };
    let two = run(false);
    assert_eq!(two.0, Some(OutputId(3)), "the sticky window is home again");
    assert_eq!(run(true), two);
}

/// A window on every workspace is focused on a workspace that has nothing
/// else.
#[test]
fn a_window_on_every_workspace_gets_focus_where_it_is_alone() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1);
    command(&mut model, Command::ToggleSticky);
    open(&mut model, 2);
    command(&mut model, Command::FocusWorkspace(2));
    let targets = model.targets();
    assert!(targets.windows[&w(1)].visible);
    assert_eq!(targets.focus, Some(w(1)));
}

/// `on_activation = "focus"` brings a minimized window back instead of
/// focusing it hidden.
#[test]
fn an_activated_minimized_window_comes_back() {
    let mut model = model(Mode::Scrolling);
    model.apply(Input::Focus(FocusPolicy {
        follows_mouse: false,
        on_activation: Activation::Focus,
    }));
    open(&mut model, 1);
    open(&mut model, 2);
    model.apply(Input::Request {
        id: w(1),
        request: Request::Minimize,
    });
    model.apply(Input::Activation { id: w(1) });
    let targets = model.targets();
    assert_eq!(targets.focus, Some(w(1)));
    assert!(targets.windows[&w(1)].visible);
}

/// Bringing back a window no output shows leaves the view with the
/// focused one.
#[test]
fn bringing_back_an_unshown_window_keeps_the_view() {
    // One column at a time on the screen.
    let mut model = Model::new(
        Mode::Scrolling,
        LayoutParams {
            default_width: 0.9,
            ..LayoutParams::default()
        },
    );
    open(&mut model, 1);
    open(&mut model, 2);
    model.apply(Input::Request {
        id: w(1),
        request: Request::Minimize,
    });
    command(&mut model, Command::FocusWindow(w(1)));
    output(&mut model, 1, "DP-1", IRect::new(0, 0, 640, 480));
    model.targets();
    let focus = model.focus().unwrap();
    let slot = model.window(focus).unwrap().slot.unwrap();
    assert!(slot.x >= 0 && slot.right() <= 640, "focused {focus:?} at {slot:?}");
}

// Pointer --------------------------------------------------------------

fn press(model: &mut Model, x: f64, y: f64, action: PointerAction) {
    model.apply(Input::PointerMoved {
        seat: SEAT,
        at: PointF::new(x, y),
    });
    model.apply(Input::PointerBinding { seat: SEAT, action });
    model.apply(Input::PointerOpStarted {
        seat: SEAT,
        at: PointF::new(x, y),
    });
}

/// Magnetic edges never resize a window below 32 × 32: the right edge of
/// a window 32 wide, dragged to within the magnet of another window's edge
/// inside it, used to stick there.
#[test]
fn a_magnetic_resize_keeps_the_minimum_size() {
    let mut model = model(Mode::Stacking);
    open(&mut model, 2);
    commit(&mut model, 2, 100, 100);
    model.targets();
    // The other window: the left half, its right edge at 320.
    command(&mut model, Command::Snap(Direction::Left));
    commit(&mut model, 2, 320, 480);
    open(&mut model, 1);
    commit(&mut model, 1, 60, 100);
    model.targets();
    let r = model.shown_rect(w(1)).unwrap();
    assert_eq!((r.x, r.right()), (290, 350));
    model.apply(Input::Request {
        id: w(1),
        request: Request::Resize {
            seat: SEAT,
            edges: Edges {
                right: true,
                ..Edges::NONE
            },
        },
    });
    model.apply(Input::PointerOpStarted {
        seat: SEAT,
        at: PointF::new(350.0, 200.0),
    });
    // 32 wide, its right edge at 322: 2 px from the other's.
    model.apply(Input::PointerOpMotion {
        seat: SEAT,
        delta: PointF::new(-28.0, 0.0),
    });
    assert!(model.grab().unwrap().size.w >= 32, "{:?}", model.grab().unwrap().size);
}

/// A moved window's top edge does not stick to the bottom of the area
/// (nor its left edge to the right): that moved it off the screen.
#[test]
fn magnetic_edges_keep_a_window_on_the_area() {
    let area = IRect::new(0, 0, 640, 480);
    let moved = snap::magnet_move(IRect::new(100, 470, 100, 460), area, &[], 12);
    assert!(moved.intersects(area), "{moved:?}");
    let moved = snap::magnet_move(IRect::new(632, 100, 300, 100), area, &[], 12);
    assert!(moved.intersects(area), "{moved:?}");
}

/// A tiled window resized with the pointer while another has focus (a new
/// window took it) leaves the view on the focused one.
#[test]
fn a_tiled_resize_keeps_the_view_on_the_focused_window() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1);
    model.targets();
    model.apply(Input::Request {
        id: w(1),
        request: Request::Resize {
            seat: SEAT,
            edges: Edges::BOTTOM_RIGHT,
        },
    });
    open(&mut model, 2);
    open(&mut model, 3);
    model.targets();
    model.apply(Input::PointerOpMotion {
        seat: SEAT,
        delta: PointF::new(-10.0, 0.0),
    });
    model.targets();
    let slot = model.window(w(3)).unwrap().slot.unwrap();
    assert!(slot.x >= 0 && slot.right() <= 640, "focused w3 at {slot:?}");
}

/// A window being resized in monocle is not shown over the one shown.
#[test]
fn a_window_resized_behind_another_stays_hidden() {
    let mut model = model(Mode::Scrolling);
    command(&mut model, Command::SetLayout(Kind::Monocle));
    open(&mut model, 1);
    model.targets();
    model.apply(Input::FrameGrab {
        id: w(1),
        seat: SEAT,
        from: PointF::new(20.0, 10.0),
        edges: Some(Edges {
            top: true,
            ..Edges::NONE
        }),
    });
    open(&mut model, 2);
    let targets = model.targets();
    assert!(targets.windows[&w(2)].visible);
    assert!(!targets.windows[&w(1)].visible);
}

/// A tiled window dropped after its workspace was switched away lands on
/// the workspace shown under the pointer, and focus with it.
#[test]
fn a_tiled_drop_lands_where_the_pointer_is_now() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1);
    open(&mut model, 2);
    model.targets();
    press(&mut model, 100.0, 100.0, PointerAction::Move);
    model.apply(Input::PointerOpMotion {
        seat: SEAT,
        delta: PointF::new(10.0, 0.0),
    });
    model.targets();
    // The other window goes down a workspace, and the view follows it.
    command(&mut model, Command::FocusWindow(w(2)));
    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Down));
    model.apply(Input::PointerOpReleased {
        seat: SEAT,
        velocity: PointF::default(),
    });
    let targets = model.targets();
    let focus = targets.focus.unwrap();
    assert!(targets.windows[&focus].visible, "focus on hidden {focus:?}");
}

// Layouts --------------------------------------------------------------

/// A tile thinner than the gap collapses inside its cell, not past it.
#[test]
fn a_collapsed_tile_stays_in_its_cell() {
    let cell = Rect::new(600.0, 0.0, 10.0, 100.0);
    let r = cell.inset(13.5);
    assert_eq!(r.w, 0.0);
    assert!(r.x >= cell.x && r.x <= cell.x + cell.w, "{r:?}");
}

/// With `centre = "always"`, centring the column once moves the view once.
#[test]
fn centring_once_in_always_mode_is_stable() {
    let params = LayoutParams {
        default_width: 0.1,
        gap: 0.0,
        outer_gap: 0.0,
        centre: Centre::Always,
        ..LayoutParams::default()
    };
    let mut layout = layout::make(Kind::Columns, &params);
    layout.insert(w(1));
    layout.message(Message::CentreColumn);
    let area = Rect::new(0.0, 0.0, 640.0, 480.0);
    let first = layout.arrange(area, 0.0);
    let second = layout.arrange(area, first.scroll);
    assert_eq!(first, second);
}

/// Maximizing a tiled window and back gives the strip its view back.
#[test]
fn unmaximizing_a_column_restores_the_view() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1);
    open(&mut model, 2);
    open(&mut model, 3);
    command(&mut model, Command::Focus(Direction::Left));
    let before = model.targets();
    command(&mut model, Command::ToggleMaximize);
    model.targets();
    command(&mut model, Command::ToggleMaximize);
    assert_eq!(model.targets().windows, before.windows);
}

// Dialogs --------------------------------------------------------------

/// A dialog is centred over what is drawn of its parent (a parent larger
/// than its slot shows only the slot).
#[test]
fn a_dialog_is_centred_over_its_parent_as_drawn() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1);
    commit(&mut model, 1, 3000, 2000);
    model.targets();
    open_with(
        &mut model,
        2,
        WindowInfo {
            parent: Some(w(1)),
            ..WindowInfo::default()
        },
    );
    commit(&mut model, 2, 100, 80);
    let parent = model.drawn_rect(w(1)).unwrap();
    let dialog = model.window(w(2)).unwrap().free.unwrap();
    let (pc, dc) = (parent.centre2(), dialog.centre2());
    assert!(
        (pc.0 - dc.0).abs() <= 2 && (pc.1 - dc.1).abs() <= 2,
        "{parent:?} {dialog:?}"
    );
}

/// A dialog centred at its first commit keeps the size it committed, as at
/// every later commit: at most its output's usable area (480 high here).
#[test]
fn a_dialog_keeps_the_size_it_commits() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1);
    open_with(
        &mut model,
        2,
        WindowInfo {
            parent: Some(w(1)),
            ..WindowInfo::default()
        },
    );
    commit(&mut model, 2, 100, 481);
    let once = model.window(w(2)).unwrap().free;
    commit(&mut model, 2, 100, 481);
    assert_eq!(model.window(w(2)).unwrap().free, once);
    assert_eq!(once.unwrap().size(), Size::new(100, 480));
}

// Layout switches ----------------------------------------------------------

/// A workspace keeps one earlier layout per name: when the default layout
/// changed under an empty workspace, the old one of that name was found
/// first and came back instead of the one just left.
#[test]
fn switching_back_finds_the_layout_just_left() {
    // Tiling mode (in scrolling mode every workspace has columns).
    let mut model = model(Mode::Tiling);
    model.set_layouts(Kind::Spiral, &[]);
    command(&mut model, Command::SetLayout(Kind::Grid));
    model.set_layouts(Kind::Spiral, &[]);
    open(&mut model, 1);
    command(&mut model, Command::Layout(Message::ResizeColumn(0.1)));
    open(&mut model, 2);
    let before = model.targets();
    command(&mut model, Command::SetLayout(Kind::Grid));
    model.targets();
    command(&mut model, Command::SetLayout(Kind::Spiral));
    assert_eq!(model.targets().windows, before.windows);
}

// A restart that keeps everything (I-R3) ------------------------------------

/// A new model in `mode` that takes over `old`'s windows as the connection
/// does: the outputs, then each window in stacking order with its tag
/// written and read back, then the focus.
fn restarted(old: &mut Model, mode: Mode) -> Model {
    use metator::wire::{read_tag, write_tag};
    let targets = old.targets();
    let mut model = Model::new(mode, LayoutParams::default());
    for o in old.outputs() {
        model.apply(Input::OutputAdded {
            id: o.id,
            key: o.key.clone(),
            area: o.area,
        });
    }
    for &id in &targets.stack {
        let window = old.window(id).unwrap();
        let tag = old.tag_of(id).map(|t| read_tag(&write_tag(&t)).unwrap());
        let info = window.info.clone();
        if tag.as_ref().is_some_and(|t| t.saved.is_some()) {
            model.apply(Input::WindowAdopted { id, info });
        } else {
            model.apply(Input::WindowOpened { id, info });
        }
        let (place, name, minimized, saved) = match tag {
            Some(t) => (Some((t.output, t.index)), t.name, t.minimized, t.saved.map(Box::new)),
            None => (None, None, window.minimized, None),
        };
        model.apply(Input::Restore {
            id,
            place,
            name,
            shown: targets.windows[&id].visible,
            minimized,
            saved,
        });
        if let Some(size) = window.size {
            model.apply(Input::WindowResized { id, size });
        }
    }
    if let Some(focus) = old.focus() {
        model.apply(Input::WindowClicked { id: focus });
    }
    model
}

#[test]
fn a_restart_keeps_a_dialog_that_has_not_drawn_over_its_parent() {
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1);
    commit(&mut model, 1, 308, 464);
    model.targets();
    open_with(
        &mut model,
        2,
        WindowInfo {
            parent: Some(w(1)),
            ..WindowInfo::default()
        },
    );
    let before = model.targets();
    let mut after = restarted(&mut model, Mode::Scrolling);
    let after = after.targets();
    assert_eq!(after.windows[&w(2)].rect, before.windows[&w(2)].rect);
}

// The state file (I-R3) -------------------------------------------------------

/// A restart with a fullscreen (and maximized) tiled window, another tiled
/// one active in the layout and a floating one focused: the fullscreen
/// window took focus as it was restored and made itself the layout's active
/// window, the tags' active window was not given back (the focus was on a
/// tiled window then), and limen's focused window (the floating one) came
/// after: the strip showed another view. The active windows are now given
/// back once the focus is known (`Input::Resume`, also without a state
/// file). Found by the property with 1000 cases; it failed before.
#[test]
fn a_restart_gives_the_layout_its_active_window_once_the_focus_is_known() {
    use super::arb::{GeomSpec, OpenSpec, Out, Req, Step};
    let open = || {
        Step::Open(OpenSpec {
            parent: None,
            modal: false,
            app: None,
            title: None,
            min: Size::default(),
            max: Size::default(),
            commit: None,
            bare: false,
        })
    };
    let steps = vec![
        Step::Output(Out::Add {
            slot: 0,
            geom: GeomSpec::plain(0, 0, 640, 480, 0),
            key: 0,
            identity: Some(0),
        }),
        open(),
        Step::Request(0, Req::Fullscreen(None)),
        open(),
        Step::Request(0, Req::Maximize),
        open(),
        Step::Command(Command::ToggleFloating),
        Step::Restart,
    ];
    if let Err(e) = super::model::run(Mode::Scrolling, &steps) {
        panic!("{e}");
    }
}

// Named workspaces across a restart (I-R3) ---------------------------------

/// The steps the harness plays for a reload of named workspaces.
fn named(list: &[(&str, Option<&str>)]) -> super::arb::Step {
    super::arb::Step::Config(super::arb::Cfg::Named(
        list.iter()
            .map(|(n, o)| NamedWorkspace {
                name: (*n).into(),
                output: o.map(String::from),
                layout: None,
            })
            .collect(),
    ))
}

fn plain_open() -> super::arb::Step {
    super::arb::Step::Open(super::arb::OpenSpec {
        parent: None,
        modal: false,
        app: None,
        title: None,
        min: Size::default(),
        max: Size::default(),
        commit: None,
        bare: false,
    })
}

fn add_output(slot: usize, w: i32, h: i32) -> super::arb::Step {
    super::arb::Step::Output(super::arb::Out::Add {
        slot,
        geom: super::arb::GeomSpec::plain(slot as i32 * 2000, 0, w, h, 0),
        key: 0,
        identity: (w > 0).then_some(slot),
    })
}

/// Runs the steps with every check after each (the restart's I-R1 and
/// I-R3 included), and returns the model.
fn holds(steps: &[super::arb::Step]) -> Model {
    match super::model::run(Mode::Scrolling, steps) {
        Ok(world) => world.model,
        Err(e) => panic!("{e}"),
    }
}

/// "code" was made on the first output (the settings gave it none), then
/// the settings put it on HDMI-A-1, which came later; a window opened on
/// it. A restarted metator made "code" on HDMI-A-1 as the settings say,
/// and the window's tag (`ws=DP-1:1 name=code`) found no "code" on DP-1:
/// the window went to a new unnamed workspace, "code" stayed empty on the
/// other output. The named workspace now comes back where it was, with its
/// window (`Model::named_elsewhere`). Found at 2000 cases (7 of 12 runs).
#[test]
fn a_restart_keeps_a_named_workspace_where_its_windows_are() {
    use super::arb::Step;
    let model = holds(&[
        named(&[("code", None)]),
        add_output(0, 640, 480),
        named(&[("mail", None), ("code", Some("HDMI-A-1"))]),
        add_output(1, 0, 0),
        plain_open(),
        Step::Restart,
    ]);
    let dp1 = &model.outputs()[0];
    let code = dp1.workspaces.iter().find(|w| w.name.as_deref() == Some("code"));
    assert_eq!(code.map(|w| w.windows.clone()), Some(vec![w(1)]));
}

/// The settings name "web" for an output that is not there: a restarted
/// metator made it nowhere, and the window on it lost the name. It keeps
/// it now.
#[test]
fn a_restart_keeps_the_name_of_a_workspace_the_settings_place_elsewhere() {
    use super::arb::Step;
    let model = holds(&[
        named(&[("web", None)]),
        add_output(0, 640, 480),
        named(&[("web", Some("HDMI-A-1"))]),
        plain_open(),
        Step::Restart,
    ]);
    assert_eq!(model.named_workspace("web").map(|(_, i)| i), Some(0));
    assert_eq!(model.outputs()[0].workspaces[0].windows, [w(1)]);
}

/// Three named workspaces without windows, the second shown (a swipe up,
/// or a key, switched to it): a restarted metator showed the first, the
/// one the settings put first, and lost which was shown before. The state
/// file now says which named workspace without windows was shown
/// (`OutputResume::shown_named`). Found at 2000 cases, after a gesture.
#[test]
fn a_restart_shows_the_named_workspace_without_windows_that_was_shown() {
    use super::arb::Step;
    let model = holds(&[
        named(&[("web", None), ("mail", None), ("code", None)]),
        add_output(0, 640, 480),
        Step::Command(Command::SwitchWorkspace(Vertical::Down)),
        Step::Restart,
    ]);
    let o = &model.outputs()[0];
    assert_eq!(o.active_workspace().and_then(|w| w.name.as_deref()), Some("mail"));
    let previous = o.previous.and_then(|p| o.workspaces.iter().find(|w| w.id == p));
    assert_eq!(previous.and_then(|w| w.name.as_deref()), Some("web"));
}

/// A named workspace without windows moved to the other output: a
/// restarted metator made it again on the first output, where the
/// settings put it. The state file now puts it back
/// (`Model::place_named`).
#[test]
fn a_restart_keeps_a_named_workspace_without_windows_where_it_was() {
    use super::arb::Step;
    let model = holds(&[
        named(&[("code", None)]),
        add_output(0, 640, 480),
        add_output(1, 800, 600),
        Step::Command(Command::FocusOutputId(OutputId(0))),
        Step::Command(Command::FocusWorkspace(1)),
        Step::Command(Command::MoveWorkspaceToOutput(layout::Horizontal::Right)),
        Step::Restart,
    ]);
    let (output, _) = model.named_workspace("code").expect("made");
    assert_eq!(model.outputs()[1].id, output);
}

/// Named workspaces "web" and "mail", two windows on "web", one closed, the
/// other moved down to "mail" by a move-drag cancelled with a workspace
/// move (the view follows it, so "web" is the workspace shown before), the
/// window closed, a close of nothing, a restart: the output's previous
/// workspace (back and forth) was gone after the restart. the scrolling columns work's case,
/// shrunk at 2000 cases of `config::reloads_keep_every_invariant`.
#[test]
fn a_restart_keeps_back_and_forth_between_named_workspaces_without_windows() {
    use super::arb::{At, Cancel, DragEnd, DragSpec, Step};
    let model = holds(&[
        named(&[("web", None), ("mail", None)]),
        add_output(0, 640, 480),
        plain_open(),
        plain_open(),
        Step::Close(0),
        Step::Drag(DragSpec {
            window: 0,
            action: PointerAction::Move,
            grab: (0.5, 0.5),
            request: false,
            path: vec![At {
                slot: 0,
                fx: 0.6,
                fy: 0.6,
            }],
            end: DragEnd::Cancel(Cancel::Workspace),
        }),
        Step::Close(0),
        Step::Close(0),
        Step::Restart,
    ]);
    let o = &model.outputs()[0];
    assert_eq!(o.active_workspace().and_then(|w| w.name.as_deref()), Some("mail"));
    let previous = o.previous.and_then(|p| o.workspaces.iter().find(|w| w.id == p));
    assert_eq!(previous.and_then(|w| w.name.as_deref()), Some("web"));
}

/// A tabbed column showing its first tab (focus moved up in it), focus
/// then on another column: a restarted metator showed the column's last
/// tab, the window that made itself active as it opened, instead. Found by
/// the exhaustive run of every triple (`exhaustive.rs`, from "tabbed
/// column": focus up, focus left, restart).
#[test]
fn a_restart_shows_the_tab_that_was_shown() {
    use super::arb::Step;
    let mut steps = super::exhaustive::starts()
        .into_iter()
        .find(|(name, _, _)| *name == "tabbed column")
        .expect("a start state")
        .2;
    steps.extend([
        Step::Command(Command::Focus(Direction::Up)),
        Step::Command(Command::Focus(Direction::Left)),
        Step::Restart,
    ]);
    holds(&steps);
}

// What free windows are asked (I-G11) -----------------------------------------

/// A new window in stacking mode that says it needs at least 361 pixels
/// of height was proposed the size new windows get (half the area: 360).
/// A free window is now asked for a size within its hints.
#[test]
fn a_new_free_window_is_proposed_its_minimum_size() {
    let mut model = Model::new(Mode::Stacking, LayoutParams::default());
    output(&mut model, 1, "DP-1", IRect::new(0, 0, 704, 480));
    open_with(
        &mut model,
        1,
        WindowInfo {
            min_size: Size::new(100, 361),
            ..WindowInfo::default()
        },
    );
    let r = model.targets().windows[&w(1)].rect.expect("a size");
    assert!(r.h >= 361 && r.w >= 100, "{r:?}");
}

/// A tiled window narrower than its minimum width (tiles do not honour
/// hints) kept its tile's size when stacking mode made it free.
#[test]
fn a_tile_made_free_is_proposed_within_its_hints() {
    let mut model = model(Mode::Scrolling);
    open_with(
        &mut model,
        1,
        WindowInfo {
            min_size: Size::new(309, 100),
            ..WindowInfo::default()
        },
    );
    open(&mut model, 2);
    open(&mut model, 3);
    model.targets();
    command(&mut model, Command::ToggleMode);
    let r = model.targets().windows[&w(1)].rect.expect("a size");
    assert!(r.w >= 309, "{r:?}");
}

// The scroll a maximized column gives back (I-M5) ---------------------------

/// A maximized window sent to the scratchpad stops being maximized there,
/// but its strip kept the scroll to give back for it (in the state file
/// too), and gave it back whenever it was maximized and unmaximized again.
#[test]
fn nothing_is_kept_for_a_window_that_is_not_maximized_any_more() {
    let mut model = model(Mode::Scrolling);
    open_with(
        &mut model,
        1,
        WindowInfo {
            identifier: Some("w1".into()),
            ..WindowInfo::default()
        },
    );
    model.targets();
    command(&mut model, Command::ToggleMaximize);
    model.targets();
    command(&mut model, Command::MoveToScratchpad);
    model.targets();
    assert!(
        model
            .resume_state()
            .outputs
            .iter()
            .flat_map(|o| &o.workspaces)
            .all(|w| w.before_max.is_empty())
    );
}

/// "web" and "mail" named, then only "mail": "web", shown and empty,
/// becomes an ordinary workspace; a rule puts a window on workspace 3. The
/// window's tag says the shown workspace (empty) was the first, and a
/// restarted metator showed "mail", the named workspace without windows the
/// settings made first: not the one that was shown. The state file says
/// the shown one was unnamed (`shown_named` is none), so a named one at
/// that place is passed over. the properties work's third open I-R3 case ("an empty
/// named vs unnamed workspace shown after named-workspace reloads"),
/// shrunk at 100 000 cases of `config::reloads_keep_every_invariant`.
#[test]
fn a_restart_shows_the_unnamed_workspace_that_was_shown_not_a_named_one_at_its_place() {
    use super::arb::{Cfg, Step};
    let rule = metator::rules::Rule {
        app_id: Some(metator::rules::Pattern::parse("*").unwrap()),
        workspace: Some(3),
        ..Default::default()
    };
    let model = holds(&[
        named(&[("web", None), ("mail", None)]),
        add_output(0, 640, 480),
        Step::Config(Cfg::Rules(vec![rule])),
        named(&[("mail", None)]),
        plain_open(),
        Step::Restart,
    ]);
    let shown = model.outputs()[0].active_workspace().expect("shown");
    assert!(shown.is_empty() && shown.name.is_none(), "{shown:?}");
}

/// One window on the first output's first workspace, the view moved to the
/// empty one below, nothing focused; a second output (of no size) holds
/// "web". After a restart the first workspace was shown again (it came
/// first, and the early return took a workspace with windows for one a
/// tag said was shown), with its window unfocused (I-F1) and back and
/// forth lost. A workspace counts as shown already only when a window's
/// tag says so (`restored_shown`). Shrunk at 100 000 cases.
#[test]
fn a_restart_shows_the_empty_workspace_the_tags_say_was_shown() {
    use super::arb::Step;
    let model = holds(&[
        named(&[("web", Some("HDMI-A-1"))]),
        add_output(0, 640, 480),
        add_output(1, 0, 0),
        named(&[("web", None)]),
        plain_open(),
        Step::Command(Command::SwitchWorkspace(Vertical::Down)),
        Step::Restart,
    ]);
    let o = &model.outputs()[0];
    assert!(o.active_workspace().is_some_and(|w| w.is_empty()));
    assert_eq!(model.focus(), None);
}

/// I-R3, open since the properties work found it at 5000 cases (shrunk again at 100 000
/// cases of `config::reloads_keep_every_invariant`, about one failure in
/// 400 000 cases): a rule `floating = false, focus = false` for every
/// window, windows opened and closed, the layout cycled, a window clicked
/// and a modal dialog of it opened: after a restart the strip's active
/// column was the second (scroll 376) where it was the first (scroll 0).
/// limen's focused window at the takeover (a click to the model) handed
/// the focus to the window's modal dialog, which the rule had kept from
/// it; it now focuses that window itself (`Model::restoring`).
#[test]
fn a_restart_keeps_the_active_column_under_a_modal_dialog_with_a_no_focus_rule() {
    use super::arb::{Cfg, OpenSpec, Step};
    let rule = metator::rules::Rule {
        app_id: Some(metator::rules::Pattern::parse("*").unwrap()),
        floating: Some(false),
        focus: Some(false),
        ..Default::default()
    };
    let params = LayoutParams {
        default_width: 0.7938736189801106,
        gap: 0.0,
        outer_gap: 0.0,
        presets: layout::Presets::new(&[0.1]),
        ..LayoutParams::default()
    };
    let mut steps = vec![
        Step::Config(Cfg::Params(params)),
        Step::Config(Cfg::Layouts(Kind::Columns, vec![Kind::Columns])),
        add_output(0, 640, 480),
        plain_open(),
        Step::Config(Cfg::Rules(vec![rule])),
    ];
    for _ in 0..4 {
        steps.push(Step::Close(0));
        steps.push(plain_open());
    }
    steps.pop();
    steps.extend([
        Step::Command(Command::CycleLayout(false)),
        plain_open(),
        Step::Click(0),
        Step::Open(OpenSpec {
            parent: Some(0),
            modal: true,
            app: None,
            title: None,
            min: Size::default(),
            max: Size::default(),
            commit: None,
            bare: false,
        }),
        Step::Restart,
    ]);
    holds(&steps);
}

// Fullscreen columns (a user's report: from a fullscreen window no other
// could be reached) ------------------------------------------------------------

/// A fullscreen column that focus left (to another column, then to an
/// empty output) is shown in the strip, not over its output, and a
/// restarted metator shows it so too (I-R3): which window its workspace's
/// focus is on decides it, and the tags carry that (the focus history).
#[test]
fn a_restart_keeps_a_fullscreen_column_that_focus_left_in_the_strip() {
    use super::arb::Step;
    let model = holds(&[
        add_output(0, 640, 480),
        add_output(1, 320, 200),
        plain_open(),
        plain_open(),
        plain_open(),
        Step::Command(Command::ToggleFullscreen),
        Step::Click(0),
        Step::Click(1),
        Step::Command(Command::FocusOutput(layout::Horizontal::Right)),
        Step::Restart,
    ]);
    let window = model.window(w(3)).expect("w3");
    assert!(window.fullscreen && !model.fullscreen_on(window));
}

// Crowded small outputs -------------------------------------------------------

/// Twelve windows (some with a minimum width of 2) on an output shrunk to
/// 33 × 17, columns of a quarter of the width with gaps larger than the
/// output, centred on overflow; focus left, then right: a second update
/// without input moved one column by a pixel (I-D1). Found by
/// `crowded_small_outputs_with_extreme_hints`, about once in 400 000 cases.
#[test]
fn a_crowded_strip_settles_in_one_update() {
    use super::arb::{Cfg, GeomSpec, OpenSpec, Out, Step};
    let open = |min_w: i32| {
        Step::Open(OpenSpec {
            parent: None,
            modal: false,
            app: None,
            title: None,
            min: Size { w: min_w, h: 0 },
            max: Size::default(),
            commit: None,
            bare: false,
        })
    };
    let mut steps = vec![Step::Output(Out::Add {
        slot: 0,
        geom: GeomSpec::plain(0, 0, 320, 200, 0),
        key: 0,
        identity: Some(0),
    })];
    for min_w in [2, 2, 2, 0, 2, 0, 2, 0, 2, 2, 2, 2] {
        steps.push(open(min_w));
    }
    steps.push(Step::Output(Out::Resize(0, GeomSpec::plain(0, 0, 33, 17, 0))));
    steps.push(Step::Config(Cfg::Params(LayoutParams {
        default_width: 0.23338457507171126,
        gap: 32.0,
        outer_gap: 29.0,
        centre: Centre::OnOverflow,
        centre_single: false,
        master_ratio: 0.1,
        masters: 0,
        split_ratio: 0.1,
        ..LayoutParams::default()
    })));
    steps.push(Step::Command(Command::Focus(Direction::Left)));
    steps.push(Step::Command(Command::Focus(Direction::Right)));
    holds(&steps);
}

/// One output 1023 × 767, two windows, the second held at 500 wide by its
/// hints (minimum 500 × 100, maximum 500 × 101), then
/// `centre-visible-columns`: the columns (507.5 and 508 within the outer
/// gap's 1015) overflow the view by half a pixel, which counts as shown
/// whole, so both were centred and the active one stood a quarter pixel
/// past the view's right edge; the next update, following it, moved the
/// strip's offset from 0 to -1 (I-D1). Found by
/// `model::every_invariant_holds_after_every_update`. The centring now ends
/// where following the active column keeps it (`View::centre_visible`).
#[test]
fn centre_visible_columns_settles_in_one_update() {
    use super::arb::{GeomSpec, OpenSpec, Out, Step};
    let mut steps = vec![
        Step::Output(Out::Add {
            slot: 0,
            geom: GeomSpec::plain(0, 0, 1023, 767, 0),
            key: 0,
            identity: Some(0),
        }),
        plain_open(),
        Step::Open(OpenSpec {
            parent: None,
            modal: false,
            app: None,
            title: None,
            min: Size { w: 500, h: 100 },
            max: Size { w: 500, h: 101 },
            commit: None,
            bare: false,
        }),
    ];
    steps.push(Step::Command(Command::Layout(Message::CentreVisible)));
    holds(&steps);
    // The other ways to put the view, on the same strip.
    for centre in [Centre::OnOverflow, Centre::Always] {
        let mut steps = steps.clone();
        steps.insert(
            0,
            Step::Config(super::arb::Cfg::Params(LayoutParams {
                centre,
                ..LayoutParams::default()
            })),
        );
        steps.push(Step::Command(Command::Focus(Direction::Left)));
        steps.push(Step::Command(Command::Focus(Direction::Right)));
        steps.push(Step::Command(Command::Layout(Message::CentreColumn)));
        steps.push(Step::Command(Command::Layout(Message::CentreVisible)));
        holds(&steps);
    }
}

// A free fullscreen window that never had focus, across a restart -----------

/// Rules made every window floating and fullscreen and kept focus from it;
/// one window opened and a restarted metator moved it from where it was
/// shown (its own place, 160,60) to the output's corner (I-R3). Recorded
/// at the default case count by another run of the suite.
#[test]
fn a_restart_keeps_a_free_fullscreen_window_that_never_had_focus_in_its_place() {
    use super::arb::{Cfg, Step};
    use metator::rules::{Pattern, Rule};
    let rule = Rule {
        app_id: Some(Pattern::parse("*").expect("valid")),
        floating: Some(true),
        fullscreen: Some(true),
        focus: Some(false),
        ..Rule::default()
    };
    holds(&[
        Step::Config(Cfg::Rules(vec![rule])),
        add_output(0, 640, 480),
        plain_open(),
        Step::Restart,
    ]);
}

/// Rules kept every window tiled and from taking focus; the third window
/// was made fullscreen (its column covers the output only while its
/// workspace's focus is on it), then a modal dialog opened. A restarted
/// metator made the dialog's column the strip's active one, and the view
/// moved (I-R3). Found at the default case count (1 run in 20).
#[test]
fn a_restart_keeps_the_strips_active_column_with_windows_kept_from_focus() {
    use super::arb::{Cfg, OpenSpec, Req, Step};
    use metator::rules::{Pattern, Rule};
    let rule = Rule {
        app_id: Some(Pattern::parse("*").expect("valid")),
        floating: Some(false),
        focus: Some(false),
        ..Rule::default()
    };
    holds(&[
        add_output(0, 640, 480),
        plain_open(),
        plain_open(),
        Step::Config(Cfg::Rules(vec![rule])),
        plain_open(),
        Step::Request(2, Req::Fullscreen(None)),
        Step::Open(OpenSpec {
            parent: Some(8),
            modal: true,
            app: None,
            title: None,
            min: Size::default(),
            max: Size::default(),
            commit: None,
            bare: false,
        }),
        Step::Restart,
    ]);
}

/// A rule gave windows titled "*o*" the second workspace and a column
/// width of a tenth; that workspace's layout was master and stack. A
/// restarted metator opened the windows again with the rule, whose width
/// set the master's share to 0.9 (I-R3). Found at the default case count
/// (1 run in 20).
#[test]
fn a_restart_does_not_apply_a_rules_column_width_again() {
    use super::arb::{Cfg, OpenSpec, Step};
    use metator::rules::{Pattern, Rule};
    let rule = Rule {
        title: Some(Pattern::parse("*o*").expect("valid")),
        workspace: Some(2),
        column_width: Some(0.1),
        always_on_top: Some(true),
        ..Rule::default()
    };
    let titled = |t: Option<usize>| {
        Step::Open(OpenSpec {
            parent: None,
            modal: false,
            app: None,
            title: t,
            min: Size::default(),
            max: Size::default(),
            commit: None,
            bare: false,
        })
    };
    holds(&[
        add_output(0, 640, 480),
        Step::Command(Command::CycleLayout(true)),
        Step::Config(Cfg::Rules(vec![rule])),
        titled(None),
        titled(Some(2)),
        named(&[("web", None)]),
        titled(None),
        Step::Restart,
    ]);
}

/// A fullscreen window that became the dialog of its own dialog (a loop
/// of parents: `Parent(Some(5))` wraps to the second live window), on an
/// output at scale 1. A restarted metator put it 8 px in, at the gaps
/// (I-R3). Found by
/// `a_layout_switch_and_back_restores_layouts_without_state` at 60000
/// cases; it failed on main (0b13da4) as well. The old metator had dropped
/// the window's late claim on its dialog; the restarted one was told of it
/// first (stacking order) naming the dialog, not there yet, and the dialog
/// then lost its claim instead: the fullscreen window became a dialog of
/// a window that was not its own, and no longer covered its output with
/// the focus on that one. A claim on a window not open yet is now the one
/// dropped (`a_loop_of_parents_is_broken_after_a_restart_where_it_was`).
#[test]
fn a_restart_keeps_a_fullscreen_window_with_a_dialog_in_its_place() {
    use super::arb::{InfoSpec, OpenSpec, Step};
    let dialog = Step::Open(OpenSpec {
        parent: Some(0),
        modal: false,
        app: None,
        title: None,
        min: Size::default(),
        max: Size::default(),
        commit: None,
        bare: false,
    });
    holds(&[
        add_output(0, 640, 480),
        plain_open(),
        Step::Command(Command::ToggleFullscreen),
        dialog,
        Step::Info(0, InfoSpec::Parent(Some(5))),
        Step::Restart,
    ]);
}

/// Two outputs, the second at 1.1 beside the first; in stacking mode a
/// window with a modal dialog made sticky, a move asked by the dialog and
/// released at once with the pointer on the second output, clicks; then
/// the first output's slot is filled again by an output that has no size
/// yet. The focus stayed on a window of the second output while the
/// focused output became the first (I-F2). Found by
/// `a_layout_switch_and_back_restores_layouts_without_state` at 60000
/// cases; it failed on main (0b13da4) as well. The removal handed the
/// first output's workspaces to the second, the sticky dialog on one that
/// is not shown until the next targets carry it; focus went through the
/// parent to it. The output that came on the first's connector in the same
/// update took that workspace back, and showed it: the dialog went along,
/// still focused, to an output that was not the focused one. Sticky
/// windows are now carried when their output goes
/// (`a_sticky_window_stays_where_its_output_went_when_the_connector_comes_back_at_once`).
#[test]
fn a_sticky_dialog_stays_with_the_focused_output_when_its_output_is_replaced() {
    use super::arb::{At, GeomSpec, OpenSpec, Out, Ptr, Req, Step};
    let opened = |parent: Option<usize>, modal: bool| {
        Step::Open(OpenSpec {
            parent,
            modal,
            app: None,
            title: None,
            min: Size::default(),
            max: Size::default(),
            commit: None,
            bare: false,
        })
    };
    let geom = |w, h, mode, scale, beside| GeomSpec {
        x: 0,
        y: 0,
        w,
        h,
        bar: 0,
        mode,
        scale,
        transform: 0,
        beside,
    };
    holds(&[
        Step::Output(Out::Add {
            slot: 0,
            geom: geom(640, 480, (640, 480), 1.0, None),
            key: 0,
            identity: Some(0),
        }),
        Step::Output(Out::Add {
            slot: 1,
            geom: geom(291, 182, (320, 200), 1.1, Some(0)),
            key: 1,
            identity: Some(1),
        }),
        opened(None, false),
        Step::Command(Command::ToggleMode),
        opened(Some(0), true),
        Step::Command(Command::ToggleSticky),
        Step::Pointer(Ptr::Move(At {
            slot: 1,
            fx: 0.0,
            fy: 0.0,
        })),
        Step::Request(2, Req::Move(1)),
        Step::Click(0),
        Step::Pointer(Ptr::OpReleased(1, 0.0)),
        Step::Click(7),
        Step::Output(Out::Add {
            slot: 0,
            geom: geom(0, 0, (0, 0), 1.0, None),
            key: 0,
            identity: None,
        }),
    ]);
}

/// I-L5 (`arrangements_scale`) found this at 60000 cases: two columns, the
/// second widened to its preset of 0.83 and then expanded, on an area of
/// 3771 × 480 and of twice that: the small one was not half the large one.
/// Not a defect but the property asking too much: the strip is 0.45 px
/// wider than the view, so the first column stands 0.48 px off its left
/// edge, which counts as shown whole (`view::SLACK`, half a pixel: once
/// rounded to pixels it is), and nothing is left to expand into; at twice
/// the area it stands 0.97 px off, is not shown whole, and the expanded
/// column takes the whole width. A threshold of half a pixel does not
/// scale, as those of swaps and drops do not: the property now leaves out
/// what decides by whether a column is shown whole (expanding, centring
/// the columns shown), and this test keeps both sides of the threshold.
#[test]
fn an_expanded_column_counts_a_column_half_a_pixel_off_the_view_as_shown() {
    use super::layout::{Op, build};
    let params = LayoutParams {
        default_width: 0.17248757425257008,
        gap: 0.0,
        outer_gap: 0.0,
        centre: Centre::Never,
        centre_single: false,
        presets: layout::Presets::new(&[0.8276408086156924]),
        master_ratio: 0.1,
        masters: 0,
        orientation: layout::Orientation::Left,
        split_ratio: 0.1,
    };
    let ops = [
        Op::Insert,
        Op::Insert,
        Op::Message(Message::CyclePresetWidth(false)),
        Op::Message(Message::ExpandColumn),
    ];
    let area = Rect::new(0.0, 0.0, 3771.0, 480.0);
    let big = Rect::new(0.0, 0.0, 7542.0, 960.0);
    let (small, ..) = build(Kind::Columns, &params, &ops, area);
    let (large, ..) = build(Kind::Columns, &params, &ops, big);
    let (a, b) = (small.arrange(area, 0.0), large.arrange(big, 0.0));
    let near = |p: f64, q: f64| (p - q).abs() < 1e-6;
    // Within half a pixel: both columns shown whole, nothing to expand
    // into, the second keeps its preset.
    let (first, second) = (a.tiles[0].rect, a.tiles[1].rect);
    assert!(first.x < 0.0 && first.x > -0.5, "{first:?}");
    assert!(near(second.w, 0.8276408086156924 * 3771.0), "{second:?}");
    assert!(near(second.x + second.w, 3771.0), "{second:?}");
    // Beyond it: only the second shown whole, which takes the whole width.
    let (first, second) = (b.tiles[0].rect, b.tiles[1].rect);
    assert!(near(second.x, 0.0) && near(second.w, 7542.0), "{second:?}");
    assert!(first.x + first.w <= 1e-6, "{first:?}");
}

// Found at 4096 cases, 2026-12-03 ------------------------------------------
//
// While I-F7 was looked for (`METATOR_PROPTEST_CASES=4096`, `model::`), the
// runs found these as well; each is the shrunk case, as it failed.

/// An output of the alphabet: a mode at a scale, beside another or at the
/// origin.
fn out_at(
    slot: usize,
    mode: (i32, i32),
    scale: f64,
    beside: Option<usize>,
    key: usize,
    identity: Option<usize>,
) -> super::arb::Step {
    let mut geom = super::arb::GeomSpec::moded(0, 0, mode, scale, 0, 0);
    geom.beside = beside;
    super::arb::Step::Output(super::arb::Out::Add {
        slot,
        geom,
        key,
        identity,
    })
}

fn fixed(n: usize) -> super::arb::Step {
    super::arb::Step::Config(super::arb::Cfg::Fixed(n))
}

/// I-F5 after a restart with fixed workspaces: a window a rule kept from
/// focus, nothing focused, a restart. The restart's state file says nothing
/// had focus, and the windows it brings back on the focused output's shown
/// workspace count as kept from focus then (`Model::resume`): but only on
/// a workspace made again for them, and a numbered workspace is not made
/// again (it is there from the start, `Model::restore_numbered`), so the
/// window counted as one that lost the focus.
#[test]
fn a_restart_with_fixed_workspaces_keeps_a_window_kept_from_focus_so() {
    let rule = metator::rules::Rule {
        app_id: Some(metator::rules::Pattern::parse("*").unwrap()),
        focus: Some(false),
        ..metator::rules::Rule::default()
    };
    holds(&[
        out_at(0, (640, 480), 1.0, None, 0, Some(0)),
        fixed(3),
        super::arb::Step::Config(super::arb::Cfg::Rules(vec![rule])),
        plain_open(),
        super::arb::Step::Restart,
    ]);
}

/// I-R3: a window that floats (a rule) opened while there was no output,
/// an output of no size came, the window was snapped to the left half of
/// nothing (a free geometry of 0 × 0 in place of the size it committed); a
/// restart gave it its committed size back.
///
/// Not a restart's defect but the running metator's: the window committed
/// 100 × 80 while there was no output to centre it on, so it is still "to
/// be centred" (`centre_on_commit`), and `model::sized` leaves any such
/// window's target of 0 × 0 as it is (meant for a floating window that has
/// committed nothing yet, I-G9). Its tag keeps `centre` only for a window
/// that has committed nothing, so the restarted metator's window is not
/// to be centred and its zone of no size takes the committed size, as I-G9
/// says of anything else of no size. The fix belongs in `sized` (leave
/// 0 × 0 only to a window to be centred that has committed nothing real);
/// left for its own change (2026-12-03: not one of the causes the leftovers work
/// fixed).
#[test]
#[ignore = "pending: sized() leaves 0 x 0 to a window still to be centred though it committed a size; a restart does not"]
fn a_restart_keeps_a_window_snapped_on_an_output_of_no_size() {
    use super::arb::{OpenSpec, Out, Step};
    let rule = metator::rules::Rule {
        app_id: Some(metator::rules::Pattern::parse("*").unwrap()),
        floating: Some(true),
        ..metator::rules::Rule::default()
    };
    holds(&[
        out_at(0, (640, 480), 1.0, None, 0, Some(0)),
        Step::Output(Out::Remove(0)),
        Step::Config(super::arb::Cfg::Rules(vec![rule])),
        Step::Open(OpenSpec {
            commit: Some(Size::new(100, 80)),
            ..plain_spec()
        }),
        plain_open(),
        out_at(0, (0, 0), 1.0, None, 0, None),
        Step::Close(1),
        Step::Command(Command::Snap(Direction::Left)),
        plain_open(),
        Step::Restart,
    ]);
}

/// I-R3: two columns on an output 160 × 100 at scale 2 beside a larger
/// one, the first resized by the pointer to the far edge, a third window,
/// tiling mode, a restart: the first column's width in the stashed columns
/// layout came back 0.3875 where it was 0.38749999999999996 (the property
/// shows widths in thousandths: 387 → 388; not a pixel, one unit in the
/// last place of the share, `0x1.8ccccccccccccp-2` → `…cdp-2`).
///
/// Not pixel rounding: the stash goes through the state file, JSON, and
/// serde_json without its `float_roundtrip` feature reads a float to the
/// nearest double only roughly (it writes it exactly). The fix is that
/// feature on metator's serde_json (Cargo.toml; nothing in Cargo.lock);
/// left for its own change (2026-12-03: not one of the causes the leftovers work
/// fixed).
#[test]
#[ignore = "pending: serde_json reads the state file's column share a unit in the last place off (no float_roundtrip)"]
fn a_restart_keeps_a_resized_column_width_on_a_scaled_output() {
    use super::arb::{At, DragEnd, DragSpec, OpenSpec, Step};
    use metator::layout::Horizontal;
    holds(&[
        out_at(0, (640, 480), 1.0, None, 0, Some(0)),
        out_at(1, (320, 200), 2.0, Some(0), 1, Some(1)),
        plain_open(),
        Step::Command(Command::FocusOutput(Horizontal::Right)),
        Step::Open(OpenSpec {
            min: Size::new(144, 100),
            ..plain_spec()
        }),
        Step::Commit(0, Size::new(100, 80)),
        Step::Drag(DragSpec {
            window: 13,
            action: PointerAction::Resize,
            grab: (0.3635931490971153, 0.40296491495253106),
            request: false,
            path: vec![At {
                slot: 1,
                fx: 0.999,
                fy: 0.0,
            }],
            end: DragEnd::Release,
        }),
        plain_open(),
        Step::Command(Command::ToggleMode),
        Step::Restart,
    ]);
}

/// I-R3 with fixed workspaces: two outputs, three fixed workspaces, the
/// first output replaced twice by outputs of no size (the first with the
/// second's monitor), a window dragged meanwhile, `focus-workspace 1`, a
/// restart: the output of no size had shown an empty unnumbered workspace
/// standing in, while numbered workspace 3, empty, was on the other output
/// and not shown; the restarted metator gives the output of no size that
/// free numbered workspace as the outputs come (`model::fixed`: an output
/// that appears takes the lowest-numbered empty workspace no output shows)
/// and the stand-in after it. Decided 2026-12-03 (the rule for the
/// stand-in): an output that found no numbered workspace free shows its
/// stand-in until the user switches, and a restart puts back what the
/// running metator had (`Model::place_numbered`).
#[test]
fn a_restart_with_fixed_workspaces_keeps_the_shown_empty_workspace_of_a_replaced_output() {
    use super::arb::{At, DragEnd, DragSpec, Step};
    holds(&[
        out_at(0, (640, 480), 1.0, None, 0, Some(0)),
        out_at(1, (320, 200), 1.1, Some(0), 1, Some(1)),
        plain_open(),
        fixed(3),
        out_at(0, (0, 0), 1.0, None, 0, Some(1)),
        plain_open(),
        Step::Drag(DragSpec {
            window: 0,
            action: PointerAction::Move,
            grab: (0.02, 0.02),
            request: false,
            path: vec![At {
                slot: 0,
                fx: 0.0,
                fy: 0.0,
            }],
            end: DragEnd::Release,
        }),
        out_at(0, (0, 0), 1.0, None, 1, None),
        Step::Command(Command::FocusWorkspace(1)),
        Step::Restart,
    ]);
}

/// I-W5 and I-W6 with fixed workspaces: an output, a second of no size on
/// the same connector, a named workspace, three fixed workspaces, the
/// first replaced by one of no size, a restart: two workspaces named
/// "web", and number 1 on two workspaces. The restart's `place_named`
/// took workspace 1 ("web") out of the output it had been dealt to put it
/// on the output the state file named, and tidied the model in between,
/// which made a new workspace 1 for the number it no longer saw. Numbers
/// are held by `Numbers` now, wherever the workspace is (no new one is made
/// for a number held), and fixed workspaces are put back by number.
#[test]
fn a_restart_with_fixed_workspaces_keeps_names_and_numbers_once_each() {
    holds(&[
        out_at(0, (640, 480), 1.0, None, 0, Some(0)),
        out_at(1, (0, 0), 1.0, None, 0, None),
        named(&[("web", None)]),
        fixed(3),
        out_at(0, (0, 0), 1.0, None, 0, None),
        super::arb::Step::Restart,
    ]);
}

/// I-R3 with fixed workspaces: ten fixed workspaces, number 4 shown, the
/// count lowered to three (4 is no longer numbered; empty and shown, it
/// stays until it is not), a restart: the shown empty workspace was not
/// shown again, the restart showed a numbered one. With fixed workspaces
/// the state file's place of an empty unnumbered shown workspace now makes
/// one stand in there again (`Model::resume`), as without them.
#[test]
fn a_restart_after_the_fixed_count_fell_keeps_the_shown_empty_workspace() {
    holds(&[
        out_at(0, (640, 480), 1.0, None, 0, Some(0)),
        fixed(10),
        super::arb::Step::Command(Command::FocusWorkspace(4)),
        fixed(3),
        super::arb::Step::Restart,
    ]);
}

fn plain_spec() -> super::arb::OpenSpec {
    match plain_open() {
        super::arb::Step::Open(spec) => spec,
        _ => unreachable!(),
    }
}

/// Fixed workspaces: an output that goes and another monitor that comes on
/// its connector. The second takes the lowest-numbered empty workspace no
/// output shows (`model::fixed`), which may be one the first output had:
/// by design, not a workspace "coming back to another monitor", which
/// `workspaces_come_back_with_their_output` asked of every workspace and
/// now asks of the others (found at 4096 cases).
#[test]
fn with_fixed_workspaces_another_monitor_takes_a_free_numbered_workspace() {
    use super::arb::{GeomSpec, Out, Step};
    let mut world = super::model::run(
        Mode::Scrolling,
        &[
            out_at(0, (640, 480), 1.0, None, 0, Some(0)),
            out_at(1, (320, 200), 1.1, Some(0), 1, Some(1)),
            fixed(3),
            named(&[("web", None), ("mail", None)]),
        ],
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let second = world.slots[1].clone().expect("added");
    let had: Vec<usize> = world
        .model
        .outputs()
        .iter()
        .find(|o| o.id == second.id)
        .expect("there")
        .workspaces
        .iter()
        .filter_map(|w| w.number())
        .collect();
    assert!(!had.is_empty());
    let geom: GeomSpec = second.spec();
    for step in [
        Step::Output(Out::Remove(1)),
        Step::Output(Out::Add {
            slot: 1,
            geom,
            key: 1,
            identity: Some(2),
        }),
    ] {
        super::model::play(&mut world, &step).unwrap_or_else(|e| panic!("{e}"));
    }
    let id = world.slots[1].as_ref().expect("added").id;
    let now = world.model.outputs().iter().find(|o| o.id == id).expect("there");
    let shown = now.active_workspace().expect("shows one");
    assert!(shown.windows.is_empty());
    let number = shown.number().expect("a numbered one");
    assert!(had.contains(&number), "{number}: one the first output had ({had:?})");
}

/// I-M2: fullscreen toggled twice on a column of the strip. From stacking
/// mode, scrolling mode, five windows (the fourth with a maximum of
/// 100 × 100, made fullscreen; a fifth opened after it), the fourth clicked
/// (focused, fullscreen, its column the strip's whole width): fullscreen
/// off and on again left the strip scrolled a column further (every column
/// 316 pixels to the left). Leaving fullscreen gave back the scroll from
/// before it (424), though the strip had moved since (to 740, the fifth
/// window opened beside it and took focus, then the click came back),
/// and taking it again kept 424. Now the strip is given back only while it
/// is where the full-width column put it (`ScrollBack::at`).
#[test]
fn fullscreen_toggled_twice_on_a_clicked_column_keeps_the_strip() {
    use super::arb::{OpenSpec, Step};
    let mut world = super::model::run(
        Mode::Stacking,
        &[
            out_at(0, (640, 480), 1.0, None, 0, Some(0)),
            Step::Command(Command::ToggleMode),
            plain_open(),
            plain_open(),
            Step::Commit(0, Size::new(100, 80)),
            plain_open(),
            Step::Open(OpenSpec {
                max: Size::new(100, 100),
                ..plain_spec()
            }),
            Step::Command(Command::ToggleFullscreen),
            plain_open(),
            Step::Click(3),
        ],
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(world.model.focus(), Some(w(4)));
    let before = super::model::arrangement(&world.targets());
    for _ in 0..2 {
        super::model::play(&mut world, &Step::Command(Command::ToggleFullscreen)).unwrap_or_else(|e| panic!("{e}"));
    }
    assert_eq!(before, super::model::arrangement(&world.targets()));
}
