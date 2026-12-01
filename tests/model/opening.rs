//! Where new windows go: dialogs, windows that cannot be resized, rules.

use metator::geom::{IRect, Point, Size};
use metator::model::{Command, Input, Mode, Model, OutputId, Vertical, WindowInfo};
use metator::rules::{Pattern, Position, Rule};

use super::{SCREEN, add, close, command, model, rect, visible, w};

fn open(model: &mut Model, n: u64, info: WindowInfo) {
    model.apply(Input::WindowOpened { id: w(n), info });
}

fn app(app_id: &str) -> WindowInfo {
    WindowInfo {
        app_id: Some(app_id.into()),
        ..WindowInfo::default()
    }
}

fn rule(app_id: &str) -> Rule {
    Rule {
        app_id: Some(Pattern::parse(app_id).unwrap()),
        ..Rule::default()
    }
}

#[test]
fn a_dialog_floats_centred_over_its_parent_once_its_size_is_known() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    open(
        &mut model,
        3,
        WindowInfo {
            parent: Some(w(1)),
            ..WindowInfo::default()
        },
    );
    let window = model.window(w(3)).unwrap();
    assert!(window.floating);
    assert!(!model.workspace(window.workspace).unwrap().layout().contains(w(3)));
    assert_eq!(model.focus(), Some(w(3)));
    // No size proposed: the dialog picks its own.
    assert_eq!(rect(&model.targets(), 3).size(), Size::new(0, 0));

    model.apply(Input::WindowResized {
        id: w(3),
        size: Size::new(400, 300),
    });
    let targets = model.targets();
    // Over window 1 (8, 8, 948 × 1064), not the focused window 2.
    assert_eq!(rect(&targets, 3), IRect::new(282, 390, 400, 300));
    // Above its parent and the tiled windows.
    assert_eq!(targets.stack, [w(1), w(2), w(3)]);

    // Later sizes are its own business.
    model.apply(Input::WindowResized {
        id: w(3),
        size: Size::new(500, 300),
    });
    assert_eq!(rect(&model.targets(), 3), IRect::new(282, 390, 500, 300));

    close(&mut model, 3);
    assert_eq!(
        model.focus(),
        Some(w(2)),
        "focus goes back where it was before the dialog"
    );
}

#[test]
fn a_dialog_opens_on_its_parent_s_workspace() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    open(
        &mut model,
        2,
        WindowInfo {
            parent: Some(w(1)),
            ..WindowInfo::default()
        },
    );
    assert_eq!(
        model.window(w(2)).unwrap().workspace,
        model.window(w(1)).unwrap().workspace
    );
    assert!(!visible(&model.targets(), 2));
    assert_eq!(model.focus(), None, "not focused on a hidden workspace");
    command(&mut model, Command::SwitchWorkspace(Vertical::Up));
    assert_eq!(model.focus(), Some(w(2)), "but remembered there");
}

#[test]
fn a_window_that_cannot_be_resized_floats_centred() {
    let mut model = model(Mode::Scrolling);
    open(
        &mut model,
        1,
        WindowInfo {
            min_size: Size::new(500, 400),
            max_size: Size::new(500, 400),
            ..WindowInfo::default()
        },
    );
    assert!(model.window(w(1)).unwrap().floating);
    assert_eq!(rect(&model.targets(), 1), IRect::new(710, 340, 500, 400));
}

#[test]
fn rules_float_size_and_place_a_window() {
    let mut model = model(Mode::Scrolling);
    model.apply(Input::Rules(vec![
        Rule {
            floating: Some(true),
            size: Some(Size::new(400, 600)),
            ..rule("org.gnome.*")
        },
        Rule {
            position: Some(Position::At(Point::new(10, 20))),
            opacity: Some(0.5),
            ..rule("/Calc/")
        },
    ]));
    open(&mut model, 1, app("org.gnome.Calculator"));
    let targets = model.targets();
    assert_eq!(
        rect(&targets, 1),
        IRect::new(10, 20, 400, 600),
        "the later rule's position, the first one's size"
    );
    assert_eq!(targets.windows[&w(1)].opacity, 0.5);
    assert!(!targets.windows[&w(1)].tiled);

    // Rules do not touch other windows.
    open(&mut model, 2, app("foot"));
    let targets = model.targets();
    assert!(targets.windows[&w(2)].tiled);
    assert_eq!(targets.windows[&w(2)].opacity, 1.0);

    // A size alone applies to the free geometry, used in stacking mode.
    model.apply(Input::Rules(vec![Rule {
        size: Some(Size::new(640, 480)),
        position: Some(Position::Centre),
        ..rule("foot")
    }]));
    open(&mut model, 3, app("foot"));
    super::toggle_stacking(&mut model);
    assert_eq!(rect(&model.targets(), 3), IRect::new(640, 300, 640, 480));
}

#[test]
fn rules_choose_the_workspace_output_and_column_width() {
    let mut model = model(Mode::Scrolling);
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "HDMI-A-1".into(),
        area: IRect::new(1920, 0, 1280, 1024),
    });
    model.apply(Input::Rules(vec![
        Rule {
            workspace: Some(2),
            focus: Some(false),
            ..rule("mail")
        },
        Rule {
            output: Some("HDMI-A-1".into()),
            column_width: Some(0.25),
            ..rule("music")
        },
    ]));
    add(&mut model, 1);
    open(&mut model, 2, app("mail"));
    let ws = model.window(w(2)).unwrap().workspace;
    let dp = &model.outputs()[0];
    assert_eq!(dp.workspaces[1].id, ws, "the second workspace, made for it");
    assert_eq!(dp.workspaces.len(), 3, "a new empty one at the end");
    assert_eq!(dp.active, 0, "the view stays");
    assert_eq!(model.focus(), Some(w(1)));

    open(&mut model, 3, app("music"));
    let targets = model.targets();
    // A quarter of HDMI-A-1's inner width: 318 less the gap.
    assert_eq!(rect(&targets, 3), IRect::new(1928, 8, 310, 1008));
    assert_eq!(model.focus(), Some(w(3)));
}

#[test]
fn rules_open_windows_maximized_or_fullscreen_and_without_focus() {
    let mut model = model(Mode::Stacking);
    model.apply(Input::Rules(vec![
        Rule {
            maximized: Some(true),
            ..rule("big")
        },
        Rule {
            fullscreen: Some(true),
            ..rule("video")
        },
        Rule {
            focus: Some(false),
            ..rule("quiet")
        },
    ]));
    open(&mut model, 1, app("big"));
    open(&mut model, 2, app("video"));
    let targets = model.targets();
    assert!(targets.windows[&w(1)].maximized);
    assert_eq!(rect(&targets, 2), SCREEN);
    assert!(targets.windows[&w(2)].fullscreen);

    open(&mut model, 3, app("quiet"));
    assert_eq!(model.focus(), Some(w(2)));
    let stack = model.targets().stack;
    let at = |n| stack.iter().position(|&x| x == w(n)).unwrap();
    assert!(at(3) < at(2), "it opens behind the focused window: {stack:?}");
}

#[test]
fn rules_choose_a_layout_on_top_all_workspaces_and_a_snap_zone() {
    use metator::layout::Kind;
    use metator::stack::snap::Zone;
    // Tiling mode, where a rule's layout is shown at once (modes.rs: in
    // scrolling mode it waits for tiling mode).
    let mut model = model(Mode::Tiling);
    model.apply(Input::Rules(vec![
        Rule {
            layout: Some(Kind::Monocle),
            ..rule("browser")
        },
        Rule {
            always_on_top: Some(true),
            all_workspaces: Some(true),
            ..rule("clock")
        },
        Rule {
            snap: Some(Zone::Right),
            floating: Some(true),
            ..rule("notes")
        },
        Rule {
            snap: Some(Zone::Maximize),
            floating: Some(true),
            ..rule("big")
        },
    ]));
    // The first window of a workspace chooses its layout; a later one does
    // not change it.
    open(&mut model, 1, app("browser"));
    assert_eq!(model.outputs()[0].workspaces[0].layout().name(), "monocle");
    command(&mut model, Command::SetLayout(Kind::Grid));
    open(&mut model, 2, app("browser"));
    assert_eq!(model.outputs()[0].workspaces[0].layout().name(), "grid");

    open(&mut model, 3, app("clock"));
    let clock = model.window(w(3)).unwrap();
    assert!(clock.on_top && clock.sticky && clock.floating);
    command(&mut model, Command::FocusWorkspace(2));
    assert!(visible(&model.targets(), 3), "on the other workspace too");
    command(&mut model, Command::FocusWorkspace(1));

    open(&mut model, 4, app("notes"));
    let t = model.targets();
    assert_eq!(rect(&t, 4), IRect::new(960, 0, 960, 1080));
    assert_eq!(model.window(w(4)).unwrap().snapped.unwrap().zone, Zone::Right);
    assert_eq!(t.stack.last(), Some(&w(3)), "the clock on top of it");

    open(&mut model, 5, app("big"));
    assert!(model.targets().windows[&w(5)].maximized);
}
