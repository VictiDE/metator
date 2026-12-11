//! Window behaviour decided (2026-12-01) on questions a review
//! of the model raised: each test pins the decision (`docs/architecture.md`,
//! "Decided behaviour").

use metator::geom::{IRect, PointF, Size};
use metator::layout::{Horizontal, Kind, LayoutParams};
use metator::model::{Command, Input, Mode, Model, NamedWorkspace, OutputId, Request, SeatId, Vertical, WindowInfo};
use metator::rules::{Pattern, Rule};
use metator::stack::snap::Zone;

use super::{add, command, model, rect, visible, w};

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

fn press(model: &mut Model, n: u64, x: f64, y: f64) {
    model.apply(Input::PointerMoved {
        seat: SEAT,
        at: at(x, y),
    });
    model.apply(Input::Request {
        id: w(n),
        request: Request::Move { seat: SEAT },
    });
}

fn drag(model: &mut Model, dx: f64, dy: f64) {
    model.apply(Input::PointerOpMotion {
        seat: SEAT,
        delta: at(dx, dy),
    });
}

fn release(model: &mut Model) {
    model.apply(Input::PointerOpReleased {
        seat: SEAT,
        velocity: at(0.0, 0.0),
    });
}

fn workspace_of(model: &Model, n: u64) -> usize {
    let ws = model.window(w(n)).unwrap().workspace;
    let output = model.output_of(ws).unwrap();
    output.workspaces.iter().position(|x| x.id == ws).unwrap()
}

fn shown(model: &Model, o: usize) -> usize {
    model.outputs()[o].active
}

// 1. A minimized tiled window comes back next to the active window -------

/// Kept as it was: a tiled window brought back from being minimized opens
/// next to the layout's active window (a new column to its right), not
/// where it was before.
#[test]
fn a_minimized_tiled_window_comes_back_next_to_the_active_window() {
    let mut model = model(Mode::Scrolling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    let order = |model: &Model| {
        let ws = model.window(w(1)).unwrap().workspace;
        model.workspace(ws).unwrap().layout().windows()
    };
    assert_eq!(order(&model), [w(1), w(2), w(3)]);
    model.apply(Input::Request {
        id: w(1),
        request: Request::Minimize,
    });
    command(&mut model, Command::FocusWindow(w(2)));
    command(&mut model, Command::FocusWindow(w(1)));
    assert_eq!(order(&model), [w(2), w(1), w(3)], "beside 2, the active window");
    assert_eq!(model.focus(), Some(w(1)));
}

// 2. A press does not take a window out of maximized or snapped ----------

/// One free window of 800 × 600, maximized (`snap` = None) or snapped.
fn held(snap: Option<Zone>) -> Model {
    let mut model = model(Mode::Stacking);
    model.set_snap(metator::stack::snap::SnapSettings {
        magnet: 0,
        ..Default::default()
    });
    add(&mut model, 1);
    resized(&mut model, 1, 800, 600);
    model.targets();
    match snap {
        None => command(&mut model, Command::ToggleMaximize),
        Some(Zone::Left) => command(&mut model, Command::Snap(metator::layout::Direction::Left)),
        Some(_) => unreachable!(),
    }
    model.targets();
    model
}

fn still_held(model: &Model, snap: Option<Zone>) -> bool {
    let window = model.window(w(1)).unwrap();
    match snap {
        None => window.maximized,
        Some(z) => window.snapped.is_some_and(|s| s.zone == z),
    }
}

#[test]
fn a_click_on_the_title_bar_of_a_maximized_or_snapped_window_leaves_it_so() {
    for snap in [None, Some(Zone::Left)] {
        let mut model = held(snap);
        let before = model.targets();
        // The window's own title bar (a move request at the press).
        press(&mut model, 1, 400.0, 10.0);
        assert!(still_held(&model, snap), "{snap:?}: a press is not a drag");
        drag(&mut model, 2.0, 2.0);
        assert!(still_held(&model, snap), "{snap:?}: nor a few pixels");
        release(&mut model);
        assert!(still_held(&model, snap), "{snap:?}: a click");
        assert_eq!(model.targets().windows, before.windows, "{snap:?}");
    }
}

#[test]
fn a_cancelled_grab_leaves_a_maximized_or_snapped_window_so() {
    for snap in [None, Some(Zone::Left)] {
        // Ended before the window came out of its state.
        let mut model = held(snap);
        let before = model.targets();
        press(&mut model, 1, 400.0, 10.0);
        drag(&mut model, 3.0, 0.0);
        command(&mut model, Command::ToggleFullscreen);
        command(&mut model, Command::ToggleFullscreen);
        assert!(still_held(&model, snap), "{snap:?}");
        assert_eq!(model.targets().windows, before.windows, "{snap:?}");

        // Ended after it came out under the pointer: back as it was.
        let mut model = held(snap);
        let before = model.targets();
        press(&mut model, 1, 400.0, 10.0);
        drag(&mut model, 200.0, 150.0);
        assert!(!still_held(&model, snap), "{snap:?}: out once dragged");
        command(&mut model, Command::ToggleFullscreen);
        assert!(model.grab().is_none());
        command(&mut model, Command::ToggleFullscreen);
        assert!(still_held(&model, snap), "{snap:?}: the cancelled drag gave it back");
        assert_eq!(model.targets().windows, before.windows, "{snap:?}");
    }
}

/// A maximized tiled window (a column of the strip's whole width) is not
/// taken out of its state by a press or a plain click either.
#[test]
fn a_click_on_a_maximized_tiled_window_leaves_it_maximized() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    command(&mut model, Command::ToggleMaximize);
    let before = model.targets();
    press(&mut model, 2, 900.0, 10.0);
    assert!(model.window(w(2)).unwrap().maximized);
    drag(&mut model, 2.0, 0.0);
    release(&mut model);
    assert!(model.window(w(2)).unwrap().maximized);
    assert_eq!(model.targets().windows, before.windows);
}

// 3. A dragged window goes along to the workspace shown meanwhile --------

#[test]
fn a_dragged_window_goes_along_to_the_workspace_switched_to() {
    for mode in [Mode::Stacking, Mode::Scrolling] {
        let mut model = model(mode);
        add(&mut model, 1);
        resized(&mut model, 1, 800, 600);
        add(&mut model, 3);
        resized(&mut model, 3, 300, 200);
        // Something on the second workspace too.
        command(&mut model, Command::SwitchWorkspace(Vertical::Down));
        add(&mut model, 2);
        command(&mut model, Command::SwitchWorkspace(Vertical::Up));
        model.targets();
        let start = model.shown_rect(w(1)).unwrap();
        let (x, y) = (f64::from(start.x) + 50.0, f64::from(start.y) + 50.0);
        press(&mut model, 1, x, y);
        assert_eq!(model.grab().map(|g| g.window), Some(w(1)), "{mode:?}");
        drag(&mut model, 100.0, 40.0);
        command(&mut model, Command::SwitchWorkspace(Vertical::Down));
        let targets = model.targets();
        assert_eq!(shown(&model, 0), 1, "{mode:?}");
        assert_eq!(workspace_of(&model, 1), 1, "{mode:?}: it travels with the pointer");
        assert!(visible(&targets, 1), "{mode:?}: and is seen while it is dragged");
        assert_eq!(model.grab().map(|g| g.window), Some(w(1)), "{mode:?}: still held");
        // The focus is where showing the workspace put it.
        assert_eq!(model.focus(), Some(w(2)), "{mode:?}");
        // By number too, onto the empty workspace at the end.
        command(&mut model, Command::FocusWorkspace(3));
        model.targets();
        assert_eq!(workspace_of(&model, 1), 2, "{mode:?}");
        drag(&mut model, 120.0, 60.0);
        release(&mut model);
        let targets = model.targets();
        assert!(model.grab().is_none());
        assert_eq!(workspace_of(&model, 1), 2, "{mode:?}: dropped there");
        assert_eq!(model.focus(), Some(w(1)), "{mode:?}: and focused");
        assert_eq!(shown(&model, 0), 2, "{mode:?}");
        assert!(visible(&targets, 1), "{mode:?}");
        assert_eq!(model.outputs()[0].workspaces[0].windows, [w(3)], "{mode:?}");
        assert_eq!(model.outputs()[0].workspaces[1].windows, [w(2)], "{mode:?}");
    }
}

// 4. A restart applies no rules to the windows it takes over -------------

fn rule(app: &str) -> Rule {
    Rule {
        app_id: Some(Pattern::parse(app).unwrap()),
        ..Rule::default()
    }
}

fn opened(model: &mut Model, n: u64, app: &str) {
    model.apply(Input::WindowOpened {
        id: w(n),
        info: WindowInfo {
            app_id: Some(app.into()),
            ..WindowInfo::default()
        },
    });
}

/// The windows of `old` taken over by a new metator with `rules`, as the
/// connection does it: each opens as there before metator (its tag says
/// where and how), then the focus.
pub(crate) fn restarted(old: &mut Model, rules: Vec<Rule>) -> Model {
    use metator::wire::{read_tag, write_tag};
    let targets = old.targets();
    let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
    model.apply(Input::Rules(rules));
    for o in old.outputs() {
        model.apply(Input::OutputAdded {
            id: o.id,
            key: o.key.clone(),
            area: o.area,
        });
    }
    for &id in &targets.stack {
        let window = old.window(id).unwrap();
        let tag = old.tag_of(id).map(|t| read_tag(&write_tag(&t)).unwrap()).unwrap();
        model.apply(Input::WindowAdopted {
            id,
            info: window.info.clone(),
        });
        model.apply(Input::Restore {
            id,
            place: Some((tag.output, tag.index)),
            name: tag.name,
            shown: targets.windows[&id].visible,
            minimized: tag.minimized,
            saved: tag.saved.map(Box::new),
        });
        if let Some(size) = window.size {
            model.apply(Input::WindowResized { id, size });
        }
    }
    if let Some(focus) = old.focus() {
        model.apply(Input::WindowClicked { id: focus });
    }
    model.apply(Input::Resume(Box::default()));
    model
}

#[test]
fn a_restart_applies_no_rules_to_the_windows_it_takes_over() {
    let pin = |opacity: f64| {
        vec![Rule {
            all_workspaces: Some(true),
            opacity: Some(opacity),
            layout: Some(Kind::Monocle),
            ..rule("pin")
        }]
    };
    let mut model = model(Mode::Scrolling);
    model.apply(Input::Rules(pin(0.5)));
    add(&mut model, 3);
    // Opened under the rule: on every workspace, half transparent; then
    // tiled by hand beside window 3. The empty workspace at the end shown.
    opened(&mut model, 1, "pin");
    assert!(model.window(w(1)).unwrap().sticky);
    command(&mut model, Command::ToggleFloating);
    assert!(!model.window(w(1)).unwrap().sticky);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    let before = model.targets();
    let strips = |model: &Model, t: &metator::model::Targets| {
        // Workspaces by their place, not their identifiers.
        t.windows
            .iter()
            .map(|(id, t)| (*id, t.rect, t.visible, t.tiled, t.opacity, workspace_of(model, id.0)))
            .collect::<Vec<_>>()
    };
    let was = strips(&model, &before);

    // The rules changed meanwhile (another opacity); no state file.
    let mut after = restarted(&mut model, pin(0.8));
    let targets = after.targets();
    let one = after.window(w(1)).unwrap();
    assert!(!one.sticky && !one.floating, "as it was, not as the rule says");
    assert_eq!(one.opacity, 0.5, "the opacity it had, not the rule's now");
    assert_eq!(strips(&after, &targets), was);
    assert_eq!(shown(&after, 0), 1);
    assert_eq!(
        after.outputs()[0].workspaces[1].layout().name(),
        "columns",
        "no rule chose the layout of the workspace it passed through"
    );

    // A window that opens after the restart has the rules.
    opened(&mut after, 4, "pin");
    let four = after.window(w(4)).unwrap();
    assert!(four.sticky);
    assert_eq!(four.opacity, 0.8);
}

// 5. Windows on all workspaces go back to their output ------------------

#[test]
fn windows_on_all_workspaces_go_back_to_their_output_when_it_comes_back() {
    let mut model = model(Mode::Stacking);
    let right = IRect::new(1920, 0, 1280, 1024);
    let plug = |model: &mut Model, id: u64| {
        model.apply(Input::OutputIdentity {
            id: OutputId(id),
            identity: Some("Dell U2720Q 123".into()),
        });
        model.apply(Input::OutputAdded {
            id: OutputId(id),
            key: "HDMI-A-1".into(),
            area: right,
        });
    };
    plug(&mut model, 2);
    command(&mut model, Command::FocusOutput(Horizontal::Right));
    add(&mut model, 1);
    resized(&mut model, 1, 600, 400);
    model.targets();
    command(&mut model, Command::ToggleSticky);
    // And a window of its own there, on another workspace.
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 2);
    model.targets();
    let free = model.window(w(1)).unwrap().free.unwrap();
    assert!(right.contains_rect(free));

    model.apply(Input::OutputRemoved { id: OutputId(2) });
    model.targets();
    let on = |model: &Model, n: u64| model.output_of(model.window(w(n)).unwrap().workspace).unwrap().id;
    assert_eq!(on(&model, 1), OutputId(1), "with the output left");

    plug(&mut model, 3);
    let targets = model.targets();
    assert_eq!(on(&model, 1), OutputId(3), "home again");
    assert_eq!(on(&model, 2), OutputId(3));
    assert_eq!(model.window(w(1)).unwrap().free, Some(free), "where it was");
    assert!(visible(&targets, 1));
    assert!(model.window(w(1)).unwrap().sticky);
}

// 6. focus-workspace N twice lands where it landed once -----------------

#[test]
fn focus_workspace_twice_lands_where_it_landed_once() {
    let mut model = model(Mode::Scrolling);
    // 1: window 1; 2: window 2; 3: window 3; 4: empty.
    add(&mut model, 1);
    for n in 2..=3 {
        command(&mut model, Command::SwitchWorkspace(Vertical::Down));
        add(&mut model, n);
    }
    // The second one shown and emptied: it stays while it is shown.
    command(&mut model, Command::FocusWorkspace(2));
    model.apply(Input::WindowClosed { id: w(2) });
    model.targets();
    assert_eq!(model.outputs()[0].workspaces.len(), 4);
    let third = model.outputs()[0].workspaces[2].id;

    command(&mut model, Command::FocusWorkspace(3));
    model.targets();
    assert_eq!(model.outputs()[0].active_workspace().unwrap().id, third);
    // The empty second one went: the third is the second now.
    assert_eq!(model.outputs()[0].workspaces.len(), 3);
    command(&mut model, Command::FocusWorkspace(3));
    model.targets();
    assert_eq!(
        model.outputs()[0].active_workspace().unwrap().id,
        third,
        "the same binding again lands on the same workspace"
    );
    assert_eq!(model.focus(), Some(w(3)));

    // Once another one was shown, numbers are counted as they are again.
    command(&mut model, Command::FocusWorkspace(1));
    command(&mut model, Command::FocusWorkspace(3));
    model.targets();
    assert_eq!(shown(&model, 0), 2);
    assert!(model.outputs()[0].active_workspace().unwrap().is_empty());
}

/// A place named on an output (a pager's click, the overview's pick,
/// `focus-workspace N OUTPUT`) is the workspace at that place now, also
/// right after the binding's N left the workspace before it empty and the
/// places moved up: only the binding again keeps what it showed.
#[test]
fn a_place_named_on_an_output_is_the_workspace_there_now() {
    let mut model = model(Mode::Scrolling);
    // 1: window 1; 2: empty and shown; 3: window 3; 4: empty.
    add(&mut model, 1);
    for n in 2..=3 {
        command(&mut model, Command::SwitchWorkspace(Vertical::Down));
        add(&mut model, n);
    }
    command(&mut model, Command::FocusWorkspace(2));
    model.apply(Input::WindowClosed { id: w(2) });
    model.targets();
    let third = model.outputs()[0].workspaces[2].id;
    let last = model.outputs()[0].workspaces[3].id;

    // The binding's 3: the third one, which is the second now.
    command(&mut model, Command::FocusWorkspace(3));
    model.targets();
    assert_eq!(model.outputs()[0].active_workspace().unwrap().id, third);
    assert_eq!(shown(&model, 0), 1);
    let place = |workspace| Command::FocusWorkspaceOn {
        output: OutputId(1),
        workspace,
    };
    // Place 3 of the output: the empty one at the end, which is there now.
    command(&mut model, place(3));
    model.targets();
    assert_eq!(model.outputs()[0].active_workspace().unwrap().id, last);
    assert_eq!(shown(&model, 0), 2);
    // And place 2: the one the binding showed; the same place again: nothing.
    for _ in 0..2 {
        command(&mut model, place(2));
        model.targets();
        assert_eq!(model.outputs()[0].active_workspace().unwrap().id, third);
        assert_eq!(model.focus(), Some(w(3)));
    }
}

/// The binding's N again changes nothing only while the places are the
/// ones its first press left: once they moved for another reason (a
/// workspace before it emptied and went), N is the workspace there now.
#[test]
fn focus_workspace_again_after_the_places_moved_is_the_place_now() {
    let mut model = model(Mode::Scrolling);
    // 1: window 1; 2: window 2, shown by the binding; 3: empty.
    add(&mut model, 1);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 2);
    command(&mut model, Command::FocusWorkspace(1));
    command(&mut model, Command::FocusWorkspace(2));
    model.targets();
    let second = model.outputs()[0].workspaces[1].id;
    let last = model.outputs()[0].workspaces[2].id;
    command(&mut model, Command::FocusWorkspace(2));
    model.targets();
    assert_eq!(model.outputs()[0].active_workspace().unwrap().id, second);

    // The first one empties while it is not shown and goes: the one shown
    // is the first now, the empty one the second.
    model.apply(Input::WindowClosed { id: w(1) });
    model.targets();
    assert_eq!(model.outputs()[0].workspaces.len(), 2);
    assert_eq!(shown(&model, 0), 0);
    command(&mut model, Command::FocusWorkspace(2));
    model.targets();
    assert_eq!(model.outputs()[0].active_workspace().unwrap().id, last);
    assert_eq!(shown(&model, 0), 1);
}

/// A sticky window alone on the workspace the binding leaves comes along,
/// and that workspace, empty now, goes: the binding again still lands
/// where it landed (found by the property that stating a fact twice is
/// stating it once). Its places are those left once the window came along.
#[test]
fn focus_workspace_twice_lands_where_it_landed_with_a_sticky_window_along() {
    let mut model = model(Mode::Scrolling);
    // 1: window 1, sticky, shown; 2: window 2; 3: empty.
    add(&mut model, 1);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    add(&mut model, 2);
    command(&mut model, Command::FocusWorkspace(1));
    command(&mut model, Command::FocusWindow(w(1)));
    command(&mut model, Command::ToggleSticky);
    model.targets();
    assert!(model.window(w(1)).unwrap().sticky);
    let second = model.outputs()[0].workspaces[1].id;

    command(&mut model, Command::FocusWorkspace(2));
    model.targets();
    assert_eq!(model.outputs()[0].active_workspace().unwrap().id, second);
    // The first one, left empty by the sticky window, went.
    assert_eq!(model.outputs()[0].workspaces.len(), 2);
    command(&mut model, Command::FocusWorkspace(2));
    let targets = model.targets();
    assert_eq!(
        model.outputs()[0].active_workspace().unwrap().id,
        second,
        "the same binding again lands on the same workspace"
    );
    assert!(visible(&targets, 1) && visible(&targets, 2));
}

// 7. No tile collapses to nothing ---------------------------------------

/// A narrow output with large gaps: columns of a tenth of its width would
/// be narrower than a gap. Each column is at least the minimum tile
/// width, so the strip goes past the edge and scrolls; no window is
/// proposed less.
#[test]
fn a_column_narrower_than_the_gap_keeps_the_minimum_width_and_scrolls() {
    let mut model = Model::new(
        Mode::Scrolling,
        LayoutParams {
            gap: 24.0,
            outer_gap: 24.0,
            default_width: 0.1,
            ..LayoutParams::default()
        },
    );
    model.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-1".into(),
        area: IRect::new(0, 0, 200, 600),
    });
    for n in 1..=8 {
        add(&mut model, n);
    }
    let targets = model.targets();
    let min = metator::layout::MIN_TILE as i32;
    for n in 1..=8 {
        let r = rect(&targets, n);
        assert!(r.w >= min && r.h >= min, "{n}: {r:?}");
    }
    // The strip is wider than the output: the first column scrolled off.
    assert!(rect(&targets, 1).x < 0, "{:?}", rect(&targets, 1));
    let last = rect(&targets, 8);
    assert!(last.x >= 0 && last.right() <= 200, "the focused one is shown: {last:?}");
}

/// In the other layouts a tile is held at the minimum where its cell is
/// smaller, inside the usable area (over its neighbours if need be).
#[test]
fn a_list_layout_holds_its_tiles_at_the_minimum() {
    let mut model = model(Mode::Scrolling);
    command(&mut model, Command::SetLayout(Kind::Spiral));
    for n in 1..=14 {
        add(&mut model, n);
    }
    let targets = model.targets();
    let min = metator::layout::MIN_TILE as i32;
    for n in 1..=14 {
        let r = rect(&targets, n);
        assert!(r.w >= min && r.h >= min, "{n}: {r:?}");
        assert!(IRect::new(0, 0, 1920, 1080).contains_rect(r), "{n}: {r:?}");
    }
}

// 8. A named workspace without an output: the first without one ----------

fn named(name: &str, output: Option<&str>) -> NamedWorkspace {
    NamedWorkspace {
        name: name.into(),
        output: output.map(Into::into),
        layout: None,
    }
}

#[test]
fn a_named_workspace_without_an_output_goes_to_the_first_output_without_one() {
    // As metator starts: the settings first, then the outputs in one
    // update.
    let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
    model.set_named_workspaces(vec![
        named("web", None),
        named("mail", None),
        named("side", Some("DP-1")),
        named("chat", None),
    ]);
    for (id, key, x) in [(1, "DP-1", 0), (2, "HDMI-A-1", 1920), (3, "DP-2", 3840)] {
        model.apply(Input::OutputAdded {
            id: OutputId(id),
            key: key.into(),
            area: IRect::new(x, 0, 1920, 1080),
        });
    }
    model.targets();
    // DP-1 has its own ("side"): "web" goes to the next without one, and
    // so on.
    assert_eq!(model.named_workspace("side"), Some((OutputId(1), 0)));
    assert_eq!(model.named_workspace("web"), Some((OutputId(2), 0)));
    assert_eq!(model.named_workspace("mail"), Some((OutputId(3), 0)));
    // Every output has one: the first output.
    assert_eq!(model.named_workspace("chat").map(|(o, _)| o), Some(OutputId(1)));

    // Settings given later, with the outputs there: the same.
    let mut model = model_with_two();
    model.set_named_workspaces(vec![named("web", None), named("mail", None)]);
    assert_eq!(model.named_workspace("web"), Some((OutputId(1), 0)));
    assert_eq!(model.named_workspace("mail"), Some((OutputId(2), 0)));
}

fn model_with_two() -> Model {
    let mut model = model(Mode::Scrolling);
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "HDMI-A-1".into(),
        area: IRect::new(1920, 0, 1920, 1080),
    });
    model
}

/// Found in a soak run: six windows in dwindle on 1536 × 864 at 1.25 made a
/// tile 1 × 24 (`s11 [1525, 832, 1, 24]`), on 819 × 614 at 1.25 one 1 × 16,
/// on 931 × 698 at 1.1 one 17 × 50: each split halved what was left, with
/// no smallest size. With the minimum tile (I-L10) every tile of dwindle and
/// spiral is at least the minimum each way, to the output's pixel grid (its
/// snapped edges may take two grid steps), inside the output, however many
/// windows the splits are asked for.
#[test]
fn dwindle_and_spiral_make_no_tile_below_the_minimum() {
    for (width, height, scale) in [(1536, 864, 150), (819, 614, 150), (931, 698, 132)] {
        for kind in [Kind::Dwindle, Kind::Spiral] {
            for windows in [6, 9, 14] {
                let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
                model.apply(Input::OutputAdded {
                    id: OutputId(1),
                    key: "HEADLESS-1".into(),
                    area: IRect::new(0, 0, width, height),
                });
                model.apply(Input::OutputScale { id: OutputId(1), scale });
                command(&mut model, Command::SetLayout(kind));
                for n in 1..=windows {
                    add(&mut model, n);
                }
                let targets = model.targets();
                let step = metator::grid::step_of(scale);
                let least = metator::layout::MIN_TILE as i32 - 2 * step - 1;
                for n in 1..=windows {
                    let r = rect(&targets, n);
                    assert!(
                        r.w >= least && r.h >= least,
                        "{kind:?}, {windows} windows on {width} × {height} at {scale}/120: window {n} at {r:?}"
                    );
                    assert!(
                        IRect::new(0, 0, width, height).contains_rect(r),
                        "{kind:?}, {windows} windows: window {n} at {r:?} leaves the output"
                    );
                }
            }
        }
    }
}
