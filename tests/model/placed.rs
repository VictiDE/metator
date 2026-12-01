//! Windows that place themselves (`WindowInfo::placed`: X11
//! notifications, menus, override-redirect windows, Steam's toasts): shown
//! where they ask on either output, at their own size, never tiled,
//! focused, listed or placed anew; followed when they move.

use metator::geom::{IRect, Point, Size};
use metator::model::window::Placed;
use metator::model::{Command, Input, Mode, Model, OutputId, WindowInfo};
use metator::state_out;

use super::{add, close, command, model, rect, w};

const RIGHT: IRect = IRect::new(1920, 0, 1920, 1080);

/// Two 1920 × 1080 outputs side by side, a 40 pixel bar at the top of the
/// first, an ordinary window (1) with focus.
fn two(mode: Mode) -> Model {
    let mut m = model(mode);
    m.apply(Input::OutputChanged {
        id: OutputId(1),
        area: IRect::new(0, 40, 1920, 1040),
    });
    m.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "DP-2".into(),
        area: RIGHT,
    });
    m.apply(Input::OutputGeometry {
        id: OutputId(2),
        rect: RIGHT,
    });
    add(&mut m, 1);
    m.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(800, 600),
    });
    m.targets();
    assert_eq!(m.focus(), Some(w(1)));
    m
}

fn toast(at: Option<(i32, i32)>) -> WindowInfo {
    WindowInfo {
        identifier: Some("toast".into()),
        app_id: Some("steam".into()),
        title: Some("notificationtoasts_3_desktop".into()),
        placed: Some(Placed {
            at: at.map(|(x, y)| Point::new(x, y)),
            size: Some(Size::new(350, 90)),
        }),
        ..WindowInfo::default()
    }
}

fn open(m: &mut Model, n: u64, info: WindowInfo) {
    m.apply(Input::WindowOpened { id: w(n), info });
}

fn commit(m: &mut Model, n: u64, size: Size) {
    m.apply(Input::WindowResized { id: w(n), size });
}

fn listed(m: &Model, n: u64) -> bool {
    let id = format!("toast{n}");
    let state = state_out::snapshot(m);
    state.windows.iter().any(|e| e.id.as_deref() == Some(id.as_str()))
        || state
            .outputs
            .iter()
            .flat_map(|o| o.workspaces.iter())
            .any(|ws| ws.window_ids.iter().any(|i| i.as_deref() == Some(id.as_str())))
}

fn named(n: u64, at: Option<(i32, i32)>) -> WindowInfo {
    WindowInfo {
        identifier: Some(format!("toast{n}")),
        ..toast(at)
    }
}

#[test]
fn shown_where_it_asks_on_either_output_without_focus() {
    for mode in [Mode::Scrolling, Mode::Stacking] {
        let mut m = two(mode);
        // The second output's bottom-right corner.
        open(&mut m, 2, named(2, Some((3474, 974))));
        let t = m.targets();
        assert_eq!(rect(&t, 2), IRect::new(3474, 974, 350, 90), "{mode:?}");
        assert!(t.windows[&w(2)].visible);
        assert!(!t.windows[&w(2)].tiled);
        assert_eq!(m.focus(), Some(w(1)), "{mode:?}: focus stays");
        assert_eq!(t.stack.last(), Some(&w(2)), "on top");
        let window = m.window(w(2)).unwrap();
        assert!(window.floating && window.sticky && window.on_top);
        // On the second output's shown workspace.
        let ws = m.output_of(window.workspace).unwrap();
        assert_eq!(ws.id, OutputId(2));
        // The first output's corner, under the bar's area: where it asked.
        open(&mut m, 3, named(3, Some((1554, 974))));
        commit(&mut m, 3, Size::new(350, 90));
        let t = m.targets();
        assert_eq!(rect(&t, 3), IRect::new(1554, 974, 350, 90));
        assert_eq!(m.focus(), Some(w(1)));
    }
}

#[test]
fn never_focused_listed_or_remembered() {
    let mut m = two(Mode::Stacking);
    open(&mut m, 2, named(2, Some((1554, 974))));
    m.targets();
    m.apply(Input::WindowClicked { id: w(2) });
    m.apply(Input::Activation { id: w(2) });
    command(&mut m, Command::FocusWindow(w(2)));
    m.targets();
    assert_eq!(m.focus(), Some(w(1)));
    assert!(!listed(&m, 2), "not in the shell's state");
    let state = state_out::snapshot(&m);
    let first = &state.outputs[0].workspaces[0];
    assert_eq!(first.windows, 1, "counted: the ordinary window only");
    // Under the pointer it is nobody's target.
    assert_eq!(m.window_at(metator::geom::PointF::new(1600.0, 1000.0)), None);
    // Closed, it leaves no remembered place for its app.
    close(&mut m, 2);
    assert!(m.remembered().get("steam").is_none());
    // The ordinary window closed: nothing left to focus but toasts.
    open(&mut m, 3, named(3, Some((1554, 974))));
    close(&mut m, 1);
    m.targets();
    assert_eq!(m.focus(), None);
    assert_eq!(m.focus_lost(), None);
}

#[test]
fn keeps_its_place_at_any_size_on_its_output() {
    let mut m = two(Mode::Scrolling);
    open(&mut m, 2, named(2, Some((3474, 974))));
    commit(&mut m, 2, Size::new(350, 90));
    assert_eq!(rect(&m.targets(), 2), IRect::new(3474, 974, 350, 90));
    // Grows past the bottom: moved up, its left edge where it was.
    commit(&mut m, 2, Size::new(350, 200));
    assert_eq!(rect(&m.targets(), 2), IRect::new(3474, 880, 350, 200));
    // Smaller again: where it asked.
    commit(&mut m, 2, Size::new(300, 60));
    assert_eq!(rect(&m.targets(), 2), IRect::new(3474, 974, 300, 60));
}

#[test]
fn follows_its_own_moves_across_outputs() {
    let mut m = two(Mode::Scrolling);
    open(&mut m, 2, named(2, Some((3474, 974))));
    commit(&mut m, 2, Size::new(350, 90));
    m.targets();
    m.apply(Input::WindowInfo {
        id: w(2),
        info: named(2, Some((1500, 500))),
    });
    let t = m.targets();
    assert_eq!(rect(&t, 2), IRect::new(1500, 500, 350, 90));
    let window = m.window(w(2)).unwrap();
    assert_eq!(m.output_of(window.workspace).unwrap().id, OutputId(1));
    assert_eq!(m.focus(), Some(w(1)));
}

#[test]
fn on_every_workspace_of_its_output() {
    let mut m = two(Mode::Scrolling);
    open(&mut m, 2, named(2, Some((1554, 974))));
    m.targets();
    command(&mut m, Command::FocusWorkspace(2));
    let t = m.targets();
    assert!(t.windows[&w(2)].visible, "shown on the workspace shown now");
    assert!(!t.windows[&w(1)].visible);
    // It does not make a workspace of its own in the shell's state.
    let state = state_out::snapshot(&m);
    let shown = state.outputs[0].workspaces.iter().find(|ws| ws.active).unwrap();
    assert!(!shown.occupied);
}

#[test]
fn without_a_place_the_focused_outputs_corner() {
    let mut m = two(Mode::Scrolling);
    open(&mut m, 2, named(2, None));
    commit(&mut m, 2, Size::new(350, 90));
    // The usable area of the first output (focused): 16 from its edges.
    assert_eq!(
        rect(&m.targets(), 2),
        IRect::new(1920 - 16 - 350, 1080 - 16 - 90, 350, 90)
    );
}

#[test]
fn placing_itself_found_late_leaves_the_layout_and_focus() {
    let mut m = two(Mode::Scrolling);
    let plain = WindowInfo {
        identifier: Some("toast2".into()),
        app_id: Some("x11pop".into()),
        title: Some("toast".into()),
        ..WindowInfo::default()
    };
    open(&mut m, 2, plain.clone());
    commit(&mut m, 2, Size::new(350, 90));
    let t = m.targets();
    assert!(t.windows[&w(2)].tiled);
    assert_eq!(m.focus(), Some(w(2)));
    m.apply(Input::WindowInfo {
        id: w(2),
        info: WindowInfo {
            placed: Some(Placed {
                at: Some(Point::new(1554, 974)),
                size: None,
            }),
            ..plain
        },
    });
    let t = m.targets();
    assert!(!t.windows[&w(2)].tiled);
    assert_eq!(rect(&t, 2), IRect::new(1554, 974, 350, 90));
    assert_eq!(m.focus(), Some(w(1)), "focus back to the window that had it");
    assert!(!listed(&m, 2));
}

#[test]
fn a_restart_adopts_it_as_placing_itself() {
    let mut old = two(Mode::Scrolling);
    open(&mut old, 2, named(2, Some((3474, 974))));
    commit(&mut old, 2, Size::new(350, 90));
    old.targets();
    let mut m = super::decisions::restarted(&mut old, Vec::new());
    let t = m.targets();
    assert!(m.is_placed(w(2)));
    assert_eq!(rect(&t, 2), IRect::new(3474, 974, 350, 90));
    assert!(!t.windows[&w(2)].tiled);
    assert_eq!(m.focus(), Some(w(1)));
    assert!(!listed(&m, 2));
    let window = m.window(w(2)).unwrap();
    assert!(window.floating && window.sticky && window.on_top);
}

#[test]
fn not_brought_home_with_the_windows_on_all_workspaces() {
    // Its output goes and comes back: it stays where it asks, on the
    // output under that place, whatever the windows on all workspaces do.
    let mut m = two(Mode::Scrolling);
    open(&mut m, 2, named(2, Some((1554, 974))));
    commit(&mut m, 2, Size::new(350, 90));
    m.targets();
    m.apply(Input::OutputRemoved { id: OutputId(1) });
    m.targets();
    m.apply(Input::OutputAdded {
        id: OutputId(3),
        key: "DP-1".into(),
        area: IRect::new(0, 0, 1920, 1080),
    });
    let t = m.targets();
    assert_eq!(rect(&t, 2), IRect::new(1554, 974, 350, 90));
    let window = m.window(w(2)).unwrap();
    assert_eq!(m.output_of(window.workspace).unwrap().id, OutputId(3));
}
