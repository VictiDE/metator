//! What the shell's dock asks of a window by its id (`focus-window ID`,
//! `close-window ID`, `minimize-window ID`; `docs/ipc.md`), in both modes,
//! and the most-recently-used order it reads (`windows[].focused_at`).

use metator::geom::{IRect, Size};
use metator::layout::Kind;
use metator::model::{Command, Effect, Input, Mode, Model, OutputId, Request};
use metator::state_out;

use super::{add, command, model, rect, visible, w};

fn minimize(model: &mut Model, n: u64) {
    model.apply(Input::Request {
        id: w(n),
        request: Request::Minimize,
    });
}

fn in_layout(model: &Model, n: u64) -> bool {
    let ws = model.window(w(n)).unwrap().workspace;
    model.workspace(ws).unwrap().layout().windows().contains(&w(n))
}

/// The active workspace's index (from 1) of output `o` (from 0).
fn shown(model: &Model, o: usize) -> usize {
    model.outputs()[o].active + 1
}

#[test]
fn minimize_window_works_in_tiling_mode_and_focus_window_brings_it_back() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    command(&mut model, Command::FocusWindow(w(2)));
    // Not the focused one: hidden, out of the layout, focus stays.
    minimize(&mut model, 1);
    assert!(model.window(w(1)).unwrap().minimized);
    assert!(!in_layout(&model, 1), "a minimized window leaves the tiled layout");
    assert!(!visible(&model.targets(), 1));
    assert_eq!(model.focus(), Some(w(2)));
    // The focused one: focus goes back as when it closes.
    minimize(&mut model, 2);
    assert!(!visible(&model.targets(), 2));
    assert_eq!(model.focus(), Some(w(3)));
    assert_eq!(
        model
            .workspace(model.window(w(3)).unwrap().workspace)
            .unwrap()
            .layout()
            .windows()
            .len(),
        1
    );
    // Brought back: in the layout again (next to the active window), shown
    // and focused.
    command(&mut model, Command::FocusWindow(w(1)));
    let targets = model.targets();
    assert!(!model.window(w(1)).unwrap().minimized);
    assert!(in_layout(&model, 1));
    assert!(visible(&targets, 1));
    assert_eq!(model.focus(), Some(w(1)));
    assert!(targets.windows[&w(1)].tiled);
}

#[test]
fn minimize_window_in_stacking_mode_keeps_the_place_focus_window_gives_back() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    add(&mut model, 2);
    for n in [1, 2] {
        model.apply(Input::WindowResized {
            id: w(n),
            size: Size::new(800, 600),
        });
    }
    let before = rect(&model.targets(), 1);
    minimize(&mut model, 1);
    assert!(!visible(&model.targets(), 1));
    assert_eq!(model.focus(), Some(w(2)));
    command(&mut model, Command::FocusWindow(w(1)));
    let targets = model.targets();
    assert!(visible(&targets, 1));
    assert_eq!(rect(&targets, 1), before, "back where it was");
    assert_eq!(model.focus(), Some(w(1)));
    assert_eq!(targets.stack.last(), Some(&w(1)), "raised");
    // Minimizing twice is minimizing once; focusing a shown window twice
    // changes nothing.
    minimize(&mut model, 1);
    minimize(&mut model, 1);
    command(&mut model, Command::FocusWindow(w(1)));
    command(&mut model, Command::FocusWindow(w(1)));
    assert_eq!(rect(&model.targets(), 1), before);
}

#[test]
fn close_window_id_is_the_same_in_both_modes() {
    for mode in [Mode::Scrolling, Mode::Stacking] {
        let mut model = model(mode);
        add(&mut model, 1);
        add(&mut model, 2);
        minimize(&mut model, 1);
        model.take_effects();
        // A minimized window too: it is asked, not brought back.
        command(&mut model, Command::CloseWindowId(w(1)));
        assert_eq!(model.take_effects(), [Effect::Close(w(1))], "{mode:?}");
        assert!(model.window(w(1)).unwrap().minimized);
        assert_eq!(model.focus(), Some(w(2)));
    }
}

#[test]
fn focus_window_shows_the_workspace_it_is_on() {
    for mode in [Mode::Scrolling, Mode::Stacking] {
        let mut model = model(mode);
        add(&mut model, 1);
        command(&mut model, Command::FocusWorkspace(2));
        add(&mut model, 2);
        assert_eq!(shown(&model, 0), 2);
        command(&mut model, Command::FocusWindow(w(1)));
        assert_eq!(shown(&model, 0), 1, "{mode:?}");
        assert_eq!(model.focus(), Some(w(1)));
        let targets = model.targets();
        assert!(visible(&targets, 1) && !visible(&targets, 2));
        // Minimized on a hidden workspace: shown and brought back at once.
        minimize(&mut model, 2);
        command(&mut model, Command::FocusWindow(w(2)));
        assert_eq!(shown(&model, 0), 2);
        assert_eq!(model.focus(), Some(w(2)));
        assert!(visible(&model.targets(), 2));
    }
}

#[test]
fn focus_window_on_another_output_moves_focus_there() {
    let mut model = model(Mode::Scrolling);
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "HDMI-A-1".into(),
        area: IRect::new(1920, 0, 1280, 1024),
    });
    add(&mut model, 1);
    command(&mut model, Command::FocusOutputId(OutputId(2)));
    add(&mut model, 2);
    command(&mut model, Command::FocusWorkspace(2));
    add(&mut model, 3);
    command(&mut model, Command::FocusOutputId(OutputId(1)));
    assert_eq!(model.focus(), Some(w(1)));
    // w2: on the second output's hidden workspace.
    command(&mut model, Command::FocusWindow(w(2)));
    assert_eq!(model.focused_output(), Some(OutputId(2)));
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(shown(&model, 1), 1);
    // The first output keeps what it showed.
    assert_eq!(shown(&model, 0), 1);
    assert!(visible(&model.targets(), 1));
}

#[test]
fn focus_window_on_a_fullscreen_window_shows_it_fullscreen() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    command(&mut model, Command::ToggleFullscreen);
    command(&mut model, Command::FocusWorkspace(2));
    add(&mut model, 2);
    assert!(model.targets().cover.is_empty(), "no fullscreen window shown");
    command(&mut model, Command::FocusWindow(w(1)));
    let targets = model.targets();
    assert_eq!(model.focus(), Some(w(1)));
    assert!(targets.windows[&w(1)].fullscreen, "it stays fullscreen");
    assert_eq!(rect(&targets, 1), super::SCREEN);
    assert_eq!(targets.cover, [OutputId(1)], "the bar hidden");
    // A minimized fullscreen window comes back fullscreen.
    minimize(&mut model, 1);
    assert!(model.targets().cover.is_empty());
    command(&mut model, Command::FocusWindow(w(1)));
    let targets = model.targets();
    assert!(targets.windows[&w(1)].fullscreen);
    assert_eq!(targets.cover, [OutputId(1)]);
}

#[test]
fn focus_window_under_a_fullscreen_window_takes_that_one_out_of_fullscreen() {
    // Another window of the workspace is fullscreen and free (stacking
    // mode, or floating): it has no tile to stand in and would cover the
    // window asked for, so it leaves fullscreen; that one is focused and
    // seen.
    for floating in [false, true] {
        let mode = if floating { Mode::Scrolling } else { Mode::Stacking };
        let mut model = model(mode);
        add(&mut model, 1);
        add(&mut model, 2);
        if floating {
            command(&mut model, Command::ToggleFloating);
        }
        command(&mut model, Command::ToggleFullscreen);
        assert_eq!(model.targets().cover, [OutputId(1)], "{mode:?}: w2 fullscreen");
        command(&mut model, Command::FocusWindow(w(1)));
        let targets = model.targets();
        assert_eq!(model.focus(), Some(w(1)), "{mode:?}");
        assert!(!targets.windows[&w(2)].fullscreen, "{mode:?}: w2 left fullscreen");
        assert!(targets.cover.is_empty(), "{mode:?}: the bar back");
        assert_ne!(rect(&targets, 2), super::SCREEN, "{mode:?}: w2 back in its place");
        if mode == Mode::Stacking {
            assert_eq!(targets.stack.last(), Some(&w(1)), "raised");
        }
        // Focusing the fullscreen window itself keeps it fullscreen.
        command(&mut model, Command::FocusWindow(w(2)));
        command(&mut model, Command::ToggleFullscreen);
        command(&mut model, Command::FocusWindow(w(2)));
        assert!(model.targets().windows[&w(2)].fullscreen, "{mode:?}");
    }
}

/// A tiled fullscreen window is a column of the strip (or a tile of a list
/// layout): the dock's window elsewhere is shown and focused, the bar comes
/// back, and the fullscreen one stays fullscreen in its place (niri's
/// model), covering the output again when it is focused again.
#[test]
fn focus_window_elsewhere_leaves_a_tiled_fullscreen_window_fullscreen_in_its_place() {
    for layout in [Kind::Columns, Kind::MasterStack] {
        let mut model = model(Mode::Scrolling);
        command(&mut model, Command::SetLayout(layout));
        add(&mut model, 1);
        add(&mut model, 2);
        command(&mut model, Command::ToggleFullscreen);
        assert_eq!(model.targets().cover, [OutputId(1)]);
        command(&mut model, Command::FocusWindow(w(1)));
        let targets = model.targets();
        assert_eq!(model.focus(), Some(w(1)), "{layout:?}");
        assert!(targets.windows[&w(2)].fullscreen, "{layout:?}: w2 stays fullscreen");
        assert!(targets.cover.is_empty(), "{layout:?}: the bar back");
        assert!(
            super::SCREEN.contains_rect(rect(&targets, 1)),
            "{layout:?}: w1 on screen"
        );
        let slot = model.window(w(2)).and_then(|x| x.slot).expect("w2's slot");
        assert_eq!(rect(&targets, 2).origin(), slot.origin(), "{layout:?}: w2 in its place");
        command(&mut model, Command::FocusWindow(w(2)));
        let targets = model.targets();
        assert_eq!(rect(&targets, 2), super::SCREEN, "{layout:?}");
        assert_eq!(targets.cover, [OutputId(1)], "{layout:?}");
    }
}

/// A fullscreen window on all workspaces comes along to the workspace a
/// `focus-window` shows: it leaves fullscreen at once, as a fullscreen
/// window of that workspace would, not only when the window is asked for a
/// second time (found by I-D2 in the property tests: stating it twice was
/// not stating it once).
#[test]
fn focus_window_on_another_workspace_lifts_a_fullscreen_window_on_all_workspaces() {
    use metator::model::Vertical;
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Down));
    command(&mut model, Command::FocusWindow(w(1)));
    command(&mut model, Command::ToggleSticky);
    command(&mut model, Command::ToggleFullscreen);
    assert!(model.targets().windows[&w(1)].fullscreen);
    command(&mut model, Command::FocusWindow(w(2)));
    let once = model.targets();
    assert_eq!(model.focus(), Some(w(2)));
    assert!(
        !once.windows[&w(1)].fullscreen,
        "w1 left fullscreen with the first focus-window"
    );
    assert!(once.cover.is_empty());
    command(&mut model, Command::FocusWindow(w(2)));
    assert_eq!(model.targets(), once, "the second is the first again");
}

#[test]
fn focus_window_leaves_fullscreen_windows_of_other_places_alone() {
    // A fullscreen window on another workspace of the output, or on another
    // output, is not in the way: it stays fullscreen.
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    command(&mut model, Command::ToggleFullscreen);
    command(&mut model, Command::FocusWorkspace(2));
    add(&mut model, 2);
    command(&mut model, Command::FocusWindow(w(2)));
    assert!(model.targets().windows[&w(1)].fullscreen, "on a workspace not shown");
    command(&mut model, Command::FocusWindow(w(1)));
    assert_eq!(model.focus(), Some(w(1)));
    assert!(model.targets().windows[&w(1)].fullscreen);
    // On another output: shown there, it is not over the window asked for.
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "HDMI-A-1".into(),
        area: IRect::new(1920, 0, 1280, 1024),
    });
    command(&mut model, Command::FocusOutputId(OutputId(2)));
    add(&mut model, 3);
    command(&mut model, Command::FocusWindow(w(3)));
    assert_eq!(model.focus(), Some(w(3)));
    assert!(model.targets().windows[&w(1)].fullscreen, "w1 on the other output");
}

#[test]
fn focused_at_orders_windows_by_their_last_focus() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    command(&mut model, Command::FocusWorkspace(2));
    add(&mut model, 4);
    command(&mut model, Command::FocusWindow(w(1)));
    let order = |model: &Model| {
        let mut windows: Vec<(u64, u64)> = model.windows().map(|w| (w.focused_at, w.id.0)).collect();
        windows.sort();
        windows.reverse();
        windows.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
    };
    assert_eq!(order(&model), [1, 4, 3, 2]);
    // The shell sees the same.
    let state = state_out::snapshot(&model);
    let mut by_state: Vec<u64> = state.windows.iter().map(|e| e.focused_at).collect();
    by_state.sort();
    let mut by_model: Vec<u64> = model.windows().map(|w| w.focused_at).collect();
    by_model.sort();
    assert_eq!(by_state, by_model);
    // Focused again while it is the last one: nothing changes.
    let before = model.window(w(1)).unwrap().focused_at;
    command(&mut model, Command::FocusWindow(w(1)));
    command(&mut model, Command::FocusWorkspace(1));
    assert_eq!(model.window(w(1)).unwrap().focused_at, before);
    // A window that never had focus is 0, and last.
    command(&mut model, Command::FocusWorkspace(2));
    model.apply(Input::WindowAdded { id: w(5) });
    command(&mut model, Command::FocusWindow(w(4)));
    let entry = |n: u64| model.window(w(n)).unwrap().focused_at;
    assert!(
        entry(4) > entry(5) && entry(5) > entry(1),
        "w5 had focus when it opened"
    );
}
