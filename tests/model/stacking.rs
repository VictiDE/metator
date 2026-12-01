//! Free windows: snapping (pointer and keyboard), magnetic edges, cascade
//! placement, sizes and places remembered per app, keeping windows on
//! screen when an output changes, windows kept on top and windows on every
//! workspace.

use std::collections::BTreeMap;

use metator::geom::{IRect, Point, PointF, Size};
use metator::layout::Direction;
use metator::model::{Command, Effect, Input, Mode, Model, PointerAction, Remembered, SeatId, WindowInfo};
use metator::stack::interact::Edges;
use metator::stack::snap::{self, SnapSettings, Zone};

use super::{SCREEN, add, close, command, model, rect, visible, w};

const SEAT: SeatId = SeatId(1);

fn resized(model: &mut Model, n: u64, width: i32, height: i32) {
    model.apply(Input::WindowResized {
        id: w(n),
        size: Size::new(width, height),
    });
}

fn grab(model: &mut Model, x: f64, y: f64) {
    model.apply(Input::PointerMoved {
        seat: SEAT,
        at: PointF::new(x, y),
    });
    model.apply(Input::PointerBinding {
        seat: SEAT,
        action: PointerAction::Move,
    });
}

fn drag(model: &mut Model, dx: f64, dy: f64) {
    model.apply(Input::PointerOpMotion {
        seat: SEAT,
        delta: PointF::new(dx, dy),
    });
}

fn release(model: &mut Model) {
    model.apply(Input::PointerOpReleased {
        seat: SEAT,
        velocity: PointF::default(),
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
fn the_zones_of_an_output() {
    let s = SnapSettings::default();
    let area = IRect::new(0, 40, 1920, 1040);
    let at = |x, y| snap::zone_at(SCREEN, area, PointF::new(x, y), &s);
    assert_eq!(at(2.0, 500.0), Some(Zone::Left));
    assert_eq!(at(1918.0, 500.0), Some(Zone::Right));
    assert_eq!(at(0.0, 100.0), Some(Zone::TopLeft));
    assert_eq!(at(1919.0, 1000.0), Some(Zone::BottomRight));
    // The top edge, also just below a bar.
    assert_eq!(at(900.0, 0.0), Some(Zone::Maximize));
    assert_eq!(at(900.0, 45.0), Some(Zone::Maximize));
    assert_eq!(at(900.0, 60.0), None);
    assert_eq!(at(500.0, 500.0), None);
    assert_eq!(
        snap::zone_at(
            SCREEN,
            area,
            PointF::new(0.0, 500.0),
            &SnapSettings { enabled: false, ..s }
        ),
        None
    );
    assert_eq!(Zone::Left.rect(area), IRect::new(0, 40, 960, 1040));
    assert_eq!(Zone::BottomRight.rect(area), IRect::new(960, 560, 960, 520));
    assert_eq!(Zone::Maximize.rect(area), area);
}

#[test]
fn the_arrows_move_between_the_zones() {
    use Direction::*;
    assert_eq!(snap::keyboard(None, Left), Some(Some(Zone::Left)));
    assert_eq!(snap::keyboard(None, Up), Some(Some(Zone::Maximize)));
    assert_eq!(snap::keyboard(None, Down), None);
    assert_eq!(snap::keyboard(Some(Zone::Left), Up), Some(Some(Zone::TopLeft)));
    assert_eq!(snap::keyboard(Some(Zone::TopLeft), Down), Some(Some(Zone::Left)));
    assert_eq!(snap::keyboard(Some(Zone::Left), Right), Some(None), "back");
    assert_eq!(snap::keyboard(Some(Zone::Maximize), Down), Some(None));
    assert_eq!(snap::keyboard(Some(Zone::Maximize), Left), Some(Some(Zone::Left)));
}

#[test]
fn edges_stick_to_the_area_and_to_windows_beside() {
    let area = IRect::new(0, 0, 1920, 1080);
    // 7 px from the left edge: stuck to it.
    assert_eq!(
        snap::magnet_move(IRect::new(7, 300, 400, 300), area, &[], 12),
        IRect::new(0, 300, 400, 300)
    );
    // Its right edge 10 px from another window's left edge, beside it.
    let other = IRect::new(1000, 200, 400, 400);
    assert_eq!(
        snap::magnet_move(IRect::new(590, 250, 400, 300), area, &[other], 12),
        IRect::new(600, 250, 400, 300)
    );
    // Not beside it (far below): no pull.
    assert_eq!(
        snap::magnet_move(IRect::new(590, 700, 400, 300), area, &[other], 12),
        IRect::new(590, 700, 400, 300)
    );
    // Off: nothing moves.
    assert_eq!(
        snap::magnet_move(IRect::new(7, 300, 400, 300), area, &[], 0),
        IRect::new(7, 300, 400, 300)
    );
    // A resize: the dragged right edge sticks, the left one stays.
    assert_eq!(
        snap::magnet_resize(IRect::new(100, 100, 891, 300), Edges::BOTTOM_RIGHT, area, &[other], 12),
        IRect::new(100, 100, 900, 300)
    );
}

#[test]
fn a_window_dragged_against_the_left_edge_takes_the_left_half() {
    let mut model = one_free_window();
    grab(&mut model, 600.0, 300.0);
    model.take_effects();
    drag(&mut model, -598.0, 0.0);
    let snap = model.grab().unwrap().snap.expect("a zone at the edge");
    assert_eq!((snap.zone, snap.rect), (Zone::Left, IRect::new(0, 0, 960, 1080)));
    let preview = model.grab().unwrap().preview().unwrap();
    assert!(preview.area);
    assert_eq!(preview.rect.round(), IRect::new(0, 0, 960, 1080));
    // Away from the edge: no zone.
    drag(&mut model, -300.0, 0.0);
    assert_eq!(model.grab().unwrap().snap, None);
    drag(&mut model, -598.0, 0.0);
    release(&mut model);
    assert_eq!(rect(&model.targets(), 1), IRect::new(0, 0, 960, 1080));
    assert_eq!(model.window(w(1)).unwrap().snapped.unwrap().zone, Zone::Left);
    resized(&mut model, 1, 960, 1080);

    // Pressed, it stays snapped; dragged away (past 4 px) it gets its
    // size back under the pointer.
    grab(&mut model, 480.0, 500.0);
    assert!(model.window(w(1)).unwrap().snapped.is_some(), "a press is not a drag");
    drag(&mut model, 0.0, 20.0);
    let t = model.targets();
    assert_eq!(rect(&t, 1), IRect::new(80, 200, 800, 600));
    assert_eq!(model.window(w(1)).unwrap().snapped, None);
    release(&mut model);
}

#[test]
fn the_top_edge_maximizes_and_a_corner_takes_a_quarter() {
    let mut model = one_free_window();
    grab(&mut model, 600.0, 300.0);
    drag(&mut model, 360.0, -298.0);
    assert_eq!(model.grab().unwrap().snap.unwrap().zone, Zone::Maximize);
    release(&mut model);
    let t = model.targets();
    assert!(t.windows[&w(1)].maximized);
    assert_eq!(rect(&t, 1), SCREEN);
    command(&mut model, Command::ToggleMaximize);
    let t = model.targets();
    assert_eq!(rect(&t, 1).size(), Size::new(800, 600), "its own size back");

    let mut model = one_free_window();
    grab(&mut model, 600.0, 300.0);
    drag(&mut model, 1315.0, 700.0);
    assert_eq!(model.grab().unwrap().snap.unwrap().zone, Zone::BottomRight);
    release(&mut model);
    assert_eq!(rect(&model.targets(), 1), IRect::new(960, 540, 960, 540));
}

#[test]
fn super_and_the_arrows_snap_from_the_keyboard() {
    let mut model = one_free_window();
    command(&mut model, Command::Snap(Direction::Left));
    assert_eq!(rect(&model.targets(), 1), IRect::new(0, 0, 960, 1080));
    command(&mut model, Command::Snap(Direction::Up));
    assert_eq!(rect(&model.targets(), 1), IRect::new(0, 0, 960, 540));
    command(&mut model, Command::Snap(Direction::Right));
    assert_eq!(
        rect(&model.targets(), 1),
        IRect::new(560, 240, 800, 600),
        "back where it was"
    );
    command(&mut model, Command::Snap(Direction::Up));
    assert!(model.targets().windows[&w(1)].maximized);
    command(&mut model, Command::Snap(Direction::Down));
    assert_eq!(rect(&model.targets(), 1), IRect::new(560, 240, 800, 600));

    // A tiled window does not snap.
    let mut tiled = model_with_tiled();
    command(&mut tiled, Command::Snap(Direction::Left));
    assert_eq!(rect(&tiled.targets(), 1), IRect::new(8, 8, 1904, 1064));
}

fn model_with_tiled() -> Model {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    command(
        &mut model,
        Command::Layout(metator::layout::Message::SetColumnWidth(1.0)),
    );
    model
}

#[test]
fn a_moved_window_sticks_to_the_edge_it_comes_near() {
    let mut model = one_free_window();
    grab(&mut model, 600.0, 300.0);
    model.take_effects();
    // 10 px from the left edge, the pointer well away from it.
    drag(&mut model, -550.0, 0.0);
    model.targets();
    assert!(
        model
            .take_effects()
            .contains(&Effect::DirectPosition(w(1), PointF::new(0.0, 240.0))),
        "stuck to the edge"
    );
    release(&mut model);
    assert_eq!(rect(&model.targets(), 1), IRect::new(0, 240, 800, 600));
    assert_eq!(model.window(w(1)).unwrap().snapped, None, "stuck, not snapped");
}

#[test]
fn new_free_windows_are_cascaded_not_piled() {
    let mut model = model(Mode::Stacking);
    for n in 1..=3 {
        add(&mut model, n);
        resized(&mut model, n, 600, 400);
    }
    let t = model.targets();
    let origins: Vec<_> = (1..=3).map(|n| rect(&t, n).origin()).collect();
    assert_eq!(origins[0], Point::new(660, 340), "the first centred");
    assert_eq!(origins[1], Point::new(692, 372));
    assert_eq!(origins[2], Point::new(724, 404));
}

fn open(model: &mut Model, n: u64, app_id: &str) {
    model.apply(Input::WindowOpened {
        id: w(n),
        info: WindowInfo {
            app_id: Some(app_id.into()),
            ..WindowInfo::default()
        },
    });
}

#[test]
fn an_app_opens_where_its_last_window_was() {
    let mut model = model(Mode::Stacking);
    open(&mut model, 1, "calc");
    resized(&mut model, 1, 400, 500);
    model.targets();
    grab(&mut model, 900.0, 500.0);
    drag(&mut model, -700.0, -200.0);
    release(&mut model);
    let was = rect(&model.targets(), 1);
    assert_eq!(was, IRect::new(60, 90, 400, 500));
    let version = model.remembered_version();
    close(&mut model, 1);
    assert_eq!(model.remembered_version(), version + 1);
    assert_eq!(
        model.remembered()["calc"],
        Remembered {
            size: Size::new(400, 500),
            at: Point::new(60, 90),
            output: "DP-1".into()
        }
    );
    // The next one of that app: there, at that size.
    open(&mut model, 2, "calc");
    assert_eq!(rect(&model.targets(), 2), was);
    // Another app: the cascade.
    open(&mut model, 3, "other");
    resized(&mut model, 3, 400, 500);
    assert_ne!(rect(&model.targets(), 3), was);

    // Read back from a file; kept inside the area.
    let mut model = self::model(Mode::Stacking);
    let mut kept = BTreeMap::new();
    kept.insert(
        "big".to_string(),
        Remembered {
            size: Size::new(800, 600),
            at: Point::new(1500, 900),
            output: "DP-1".into(),
        },
    );
    model.set_remembered(kept);
    open(&mut model, 1, "big");
    assert_eq!(rect(&model.targets(), 1), IRect::new(1120, 480, 800, 600));
    // Not when switched off.
    model.set_remember(false);
    open(&mut model, 2, "big");
    resized(&mut model, 2, 800, 600);
    assert_ne!(rect(&model.targets(), 2), IRect::new(1120, 480, 800, 600));
}

#[test]
fn windows_stay_on_an_output_that_shrinks() {
    let mut model = one_free_window();
    add(&mut model, 2);
    resized(&mut model, 2, 400, 300);
    command(&mut model, Command::Snap(Direction::Right));
    // w1 out towards the bottom right.
    command(&mut model, Command::FocusWindow(w(1)));
    grab(&mut model, 600.0, 300.0);
    drag(&mut model, 700.0, 300.0);
    release(&mut model);
    assert_eq!(rect(&model.targets(), 1), IRect::new(1260, 540, 800, 600));

    model.apply(Input::OutputChanged {
        id: metator::model::OutputId(1),
        area: IRect::new(0, 0, 1280, 720),
    });
    let t = model.targets();
    assert_eq!(rect(&t, 1), IRect::new(480, 120, 800, 600), "moved back onto it");
    assert_eq!(
        rect(&t, 2),
        IRect::new(640, 0, 640, 720),
        "the snapped one takes its zone"
    );
}

#[test]
fn a_window_kept_on_top_stays_above_the_focused_one() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::FocusWindow(w(1)));
    command(&mut model, Command::ToggleOnTop);
    command(&mut model, Command::FocusWindow(w(2)));
    let t = model.targets();
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(t.stack.last(), Some(&w(1)));
    // Fullscreen windows still go above it.
    command(&mut model, Command::ToggleFullscreen);
    assert_eq!(model.targets().stack.last(), Some(&w(2)));
    command(&mut model, Command::ToggleFullscreen);
    command(&mut model, Command::FocusWindow(w(1)));
    command(&mut model, Command::ToggleOnTop);
    command(&mut model, Command::FocusWindow(w(2)));
    assert_eq!(model.targets().stack.last(), Some(&w(2)));
}

#[test]
fn a_window_on_all_workspaces_follows_the_shown_one() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::ToggleSticky);
    let window = model.window(w(2)).unwrap();
    assert!(window.sticky && window.floating, "on every workspace means free");
    command(&mut model, Command::FocusWorkspace(2));
    let t = model.targets();
    assert!(visible(&t, 2) && !visible(&t, 1));
    let output = &model.outputs()[0];
    assert_eq!(output.workspaces[output.active].windows, [w(2)]);
    // Back: it comes along, and the workspace it left is not kept for it.
    command(&mut model, Command::FocusWorkspace(1));
    let t = model.targets();
    assert!(visible(&t, 1) && visible(&t, 2));
    assert_eq!(model.outputs()[0].workspaces.len(), 2);
    // Off again: it stays where it is now.
    command(&mut model, Command::FocusWindow(w(2)));
    command(&mut model, Command::ToggleSticky);
    command(&mut model, Command::FocusWorkspace(2));
    assert!(!visible(&model.targets(), 2));
}

#[test]
fn the_scratchpad_hides_a_window_and_brings_it_where_one_is() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    resized(&mut model, 2, 600, 400);
    command(&mut model, Command::MoveToScratchpad);
    let t = model.targets();
    assert!(!visible(&t, 2), "hidden");
    assert_eq!(model.focus(), Some(w(1)), "focus goes back");
    assert_eq!(rect(&t, 1), IRect::new(8, 8, 948, 1064), "out of the layout");
    let entry = metator::state_out::snapshot(&model)
        .windows
        .into_iter()
        .find(|e| e.minimized)
        .unwrap();
    assert!(entry.scratchpad);

    // Shown on another workspace: there, centred, focused, above.
    command(&mut model, Command::FocusWorkspace(2));
    command(&mut model, Command::ToggleScratchpad);
    let t = model.targets();
    assert!(visible(&t, 2));
    assert_eq!(rect(&t, 2), IRect::new(660, 340, 600, 400));
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(model.outputs()[0].active, 1);
    // Again: hidden again.
    command(&mut model, Command::ToggleScratchpad);
    assert!(!visible(&model.targets(), 2));
    // Tiled again, it leaves the scratchpad.
    command(&mut model, Command::ToggleScratchpad);
    command(&mut model, Command::ToggleFloating);
    command(&mut model, Command::ToggleScratchpad);
    assert!(visible(&model.targets(), 2), "nothing in the scratchpad to hide");
}

/// Found in a soak run: a client that commits every size it is proposed
/// times 1.25 (an X11 window on outputs of mixed scales, before limen
/// reported its size with the viewport) grows until its output's usable
/// area and no further, however often something else changes meanwhile.
#[test]
fn a_window_that_grows_every_size_it_is_told_stops_at_its_output() {
    let mut model = one_free_window();
    let mut proposed = rect(&model.targets(), 1).size();
    for _ in 0..12 {
        let grown = Size::new(proposed.w * 5 / 4, proposed.h * 5 / 4);
        resized(&mut model, 1, grown.w, grown.h);
        // An external change each round (a click): the settling bound
        // below starts again.
        model.apply(Input::WindowClicked { id: w(1) });
        proposed = rect(&model.targets(), 1).size();
    }
    assert_eq!(proposed, Size::new(SCREEN.w, SCREEN.h));
    // A size of its own, smaller, is followed again.
    resized(&mut model, 1, 700, 500);
    assert_eq!(rect(&model.targets(), 1).size(), Size::new(700, 500));
}

/// Found in a soak run: with nothing else changing, a window's commits alone
/// get it at most `settle::LIMIT` proposals; what it commits after that is
/// drawn, not followed, until something else changes.
#[test]
fn commits_alone_get_a_window_a_bounded_number_of_proposals() {
    let mut model = one_free_window();
    let start = rect(&model.targets(), 1).size();
    let mut proposed = start;
    let mut sizes = vec![start];
    for _ in 0..12 {
        let grown = Size::new(proposed.w + 10, proposed.h + 10);
        resized(&mut model, 1, grown.w, grown.h);
        proposed = rect(&model.targets(), 1).size();
        if sizes.last() != Some(&proposed) {
            sizes.push(proposed);
        }
    }
    assert_eq!(sizes.len(), 1 + metator::settle::LIMIT as usize, "{sizes:?}");
    assert_eq!(model.settling(w(1)), metator::settle::LIMIT);
    let window = model.window(w(1)).unwrap();
    assert_eq!(
        window.size,
        Some(Size::new(start.w + 40, start.h + 40)),
        "what it draws"
    );
    // Something else changes: followed again, counted from nothing.
    model.apply(Input::WindowClicked { id: w(1) });
    model.targets();
    assert_eq!(model.settling(w(1)), 0);
    resized(&mut model, 1, 700, 500);
    assert_eq!(rect(&model.targets(), 1).size(), Size::new(700, 500));
    assert_eq!(model.settling(w(1)), 1);
}

/// Found in a soak run: a late answer to a proposal metator has replaced
/// since is what the window draws, not its choice: its free size stays
/// what it was proposed last, and nothing is proposed back.
#[test]
fn a_late_answer_keeps_the_free_size() {
    let mut model = one_free_window();
    let before = rect(&model.targets(), 1);
    model.apply(Input::WindowAnswered {
        id: w(1),
        size: Size::new(before.w + 100, before.h - 50),
    });
    let after = rect(&model.targets(), 1);
    assert_eq!(after, before);
    assert_eq!(model.settling(w(1)), 0);
    assert_eq!(
        model.window(w(1)).unwrap().size,
        Some(Size::new(before.w + 100, before.h - 50))
    );
}

/// A commit far beyond the output (a buffer of 20000 pixels) is proposed
/// back at the output's usable area, in each dimension.
#[test]
fn a_size_beyond_the_output_is_cut_to_it() {
    let mut model = one_free_window();
    resized(&mut model, 1, 21832, 14387);
    assert_eq!(rect(&model.targets(), 1).size(), Size::new(SCREEN.w, SCREEN.h));
    resized(&mut model, 1, 2400, 600);
    assert_eq!(rect(&model.targets(), 1).size(), Size::new(SCREEN.w, 600));
}
