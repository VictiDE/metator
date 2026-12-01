//! A fullscreen window and every way to another window (a user's report
//! on 0.2.3: "from a fullscreen window it is impossible to switch to
//! another one; in scrolling the same"). Before, a fullscreen window stayed
//! over its whole output whatever had focus: focus moved by the keys, the
//! switcher, a swipe or a new window went to a window under it, which was
//! never seen. Now a fullscreen window covers its output only while its
//! workspace's focus is on it (or on its dialog); a tiled one stays
//! fullscreen in its column or tile when focus goes elsewhere (niri's
//! fullscreen column), and a free one leaves fullscreen for a window the
//! user picks over it.

use metator::geom::IRect;
use metator::layout::{Direction, Horizontal, Kind, LayoutParams, Message};
use metator::model::{Command, Input, Mode, Model, OutputId, Request, Targets, Vertical, WindowInfo};
use metator::rules::{Pattern, Rule};

use super::{SCREEN, add, command, rect, w};

/// The usable area under a 32 pixel bar.
const AREA: IRect = IRect::new(0, 32, 1920, 1048);

/// One output with a bar, three tiled windows (columns of half the width),
/// the middle one fullscreen and focused.
fn setup(mode: Mode, layout: Option<Kind>) -> Model {
    let mut model = Model::new(mode, LayoutParams::default());
    model.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-1".into(),
        area: AREA,
    });
    model.apply(Input::OutputGeometry {
        id: OutputId(1),
        rect: SCREEN,
    });
    if let Some(kind) = layout {
        command(&mut model, Command::SetLayout(kind));
    }
    for n in 1..=3 {
        add(&mut model, n);
    }
    model.apply(Input::WindowClicked { id: w(2) });
    command(&mut model, Command::ToggleFullscreen);
    let targets = model.targets();
    assert_eq!(rect(&targets, 2), SCREEN);
    assert_eq!(targets.cover, [OutputId(1)]);
    model
}

/// The focused window is seen: shown, on top of everything that covers
/// its output, wholly on the output when it is a tiled column that fits.
fn seen(model: &Model, targets: &Targets, n: u64) {
    assert_eq!(model.focus(), Some(w(n)));
    let t = &targets.windows[&w(n)];
    assert!(t.visible, "{n} shown");
    for other in model.windows() {
        if other.id != w(n) && model.covers_output(other.id) {
            assert_eq!(
                model.window(w(n)).and_then(|x| x.info.parent),
                Some(other.id),
                "{n} under fullscreen {:?}",
                other.id
            );
        }
    }
    let drawn = model.drawn_rect(w(n)).expect("drawn");
    assert!(SCREEN.contains_rect(drawn), "{n} drawn at {drawn:?}");
}

/// A fullscreen window whose workspace's focus went elsewhere: still
/// fullscreen, proposed the whole output, at its own place, the bar back.
fn in_its_place(model: &Model, targets: &Targets, n: u64) {
    let t = &targets.windows[&w(n)];
    assert!(t.fullscreen, "{n} still fullscreen");
    assert_eq!(t.rect.map(|r| r.size()), Some(SCREEN.size()), "{n} proposed the output");
    assert!(!model.covers_output(w(n)), "{n} does not cover the output");
    assert!(targets.cover.is_empty(), "the bar is back");
}

#[test]
fn focus_right_shows_the_neighbour_and_back_is_fullscreen_again() {
    let mut model = setup(Mode::Scrolling, None);
    command(&mut model, Command::Focus(Direction::Right));
    let targets = model.targets();
    seen(&model, &targets, 3);
    in_its_place(&model, &targets, 2);
    // Its column is the strip's whole width: the view went a screen along,
    // and the column is cut to its slot.
    let slot = model.window(w(2)).and_then(|x| x.slot).expect("slot");
    assert_eq!(slot.w, AREA.w - 16, "a full-width column");
    assert_eq!(rect(&targets, 2).origin(), slot.origin());
    assert!(targets.windows[&w(2)].clip.is_some());
    assert_eq!(targets.stack.last(), Some(&w(3)), "nothing lifted over 3");

    command(&mut model, Command::Focus(Direction::Left));
    let targets = model.targets();
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(rect(&targets, 2), SCREEN, "fullscreen again");
    assert_eq!(targets.cover, [OutputId(1)]);
    assert_eq!(targets.stack.last(), Some(&w(2)));
}

/// Every way to another column: the window is focused and seen, the
/// fullscreen column stays fullscreen in its place.
#[test]
fn every_way_to_another_column_keeps_the_fullscreen_column() {
    let ways: Vec<(&str, Input)> = vec![
        ("focus-left", Input::Command(Command::Focus(Direction::Left))),
        ("focus-column-first", Input::Command(Command::FocusColumnEnd(false))),
        ("focus-column-last", Input::Command(Command::FocusColumnEnd(true))),
        ("focus-column 3", Input::Command(Command::FocusColumn(3))),
        (
            "focus-column-right-or-first",
            Input::Command(Command::FocusWrap(Horizontal::Right)),
        ),
        (
            "focus-right-or-output",
            Input::Command(Command::FocusOrOutput(Direction::Right)),
        ),
        (
            "focus-down-or-left",
            Input::Command(Command::FocusEither(Direction::Down, Direction::Left)),
        ),
        ("focus-window-previous", Input::Command(Command::FocusWindowPrevious)),
        (
            "the switcher, the overview, the dock",
            Input::Command(Command::FocusWindow(w(3))),
        ),
        ("activation", Input::Activation { id: w(3) }),
        (
            "a three-finger swipe",
            Input::Command(Command::FlickStrip {
                moved: -300.0,
                projected: -900.0,
            }),
        ),
        ("a swipe the other way", Input::Command(Command::ScrollStrip(600.0))),
    ];
    for (way, input) in ways {
        let mut model = setup(Mode::Scrolling, None);
        model.apply(input);
        let targets = model.targets();
        let focus = model.focus().expect("focus").0;
        assert_ne!(focus, 2, "{way}: focus moved");
        seen(&model, &targets, focus);
        in_its_place(&model, &targets, 2);
    }
}

/// A window of the fullscreen window's own column takes it out of
/// fullscreen: a column shows one fullscreen window or none.
#[test]
fn a_window_of_the_same_column_takes_it_out_of_fullscreen() {
    let mut model = setup(Mode::Scrolling, None);
    command(&mut model, Command::ToggleFullscreen);
    command(&mut model, Command::FocusWindow(w(3)));
    command(
        &mut model,
        Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)),
    );
    command(&mut model, Command::FocusWindow(w(2)));
    command(&mut model, Command::ToggleFullscreen);
    assert_eq!(model.targets().cover, [OutputId(1)]);
    command(&mut model, Command::Focus(Direction::Down));
    let targets = model.targets();
    seen(&model, &targets, 3);
    assert!(!targets.windows[&w(2)].fullscreen, "2 left fullscreen");
}

/// The column takes the strip's whole width while fullscreen, and the
/// strip comes back as it was (I-M2).
#[test]
fn fullscreen_on_and_off_gives_the_strip_back() {
    let mut model = setup(Mode::Scrolling, None);
    command(&mut model, Command::ToggleFullscreen);
    let before = model.targets();
    command(&mut model, Command::ToggleFullscreen);
    command(&mut model, Command::Focus(Direction::Right));
    command(&mut model, Command::Focus(Direction::Left));
    command(&mut model, Command::ToggleFullscreen);
    assert_eq!(model.targets().windows, before.windows);
}

#[test]
fn a_new_window_opens_beside_it_and_is_shown() {
    let mut model = setup(Mode::Scrolling, None);
    add(&mut model, 4);
    let targets = model.targets();
    seen(&model, &targets, 4);
    in_its_place(&model, &targets, 2);
}

#[test]
fn a_window_a_rule_keeps_from_focus_opens_behind_it() {
    let mut model = setup(Mode::Scrolling, None);
    model.apply(Input::Rules(vec![Rule {
        app_id: Some(Pattern::parse("quiet").unwrap()),
        focus: Some(false),
        ..Rule::default()
    }]));
    model.apply(Input::WindowOpened {
        id: w(4),
        info: WindowInfo {
            app_id: Some("quiet".into()),
            ..WindowInfo::default()
        },
    });
    let targets = model.targets();
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(rect(&targets, 2), SCREEN, "still over the output");
    assert_eq!(targets.cover, [OutputId(1)]);
}

#[test]
fn its_own_dialog_comes_above_it() {
    let mut model = setup(Mode::Scrolling, None);
    model.apply(Input::WindowOpened {
        id: w(4),
        info: WindowInfo {
            parent: Some(w(2)),
            ..WindowInfo::default()
        },
    });
    let targets = model.targets();
    seen(&model, &targets, 4);
    assert_eq!(rect(&targets, 2), SCREEN, "still over the output");
    assert_eq!(targets.cover, [OutputId(1)]);
    assert_eq!(targets.stack.last(), Some(&w(4)));
}

#[test]
fn another_window_s_dialog_is_shown_over_it() {
    let mut model = setup(Mode::Scrolling, None);
    model.apply(Input::WindowOpened {
        id: w(4),
        info: WindowInfo {
            parent: Some(w(3)),
            ..WindowInfo::default()
        },
    });
    let targets = model.targets();
    seen(&model, &targets, 4);
    in_its_place(&model, &targets, 2);
}

/// Showing another workspace and coming back, focusing another output and
/// coming back: fullscreen again, as it was left.
#[test]
fn workspaces_and_outputs_come_back_to_it_fullscreen() {
    let mut model = setup(Mode::Scrolling, None);
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "DP-2".into(),
        area: IRect::new(1920, 0, 1920, 1080),
    });
    command(&mut model, Command::SwitchWorkspace(Vertical::Down));
    assert!(model.targets().cover.is_empty());
    command(&mut model, Command::SwitchWorkspace(Vertical::Up));
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(model.targets().cover, [OutputId(1)]);
    // The other output: focus goes there, 2 stays over its own output.
    command(&mut model, Command::FocusOutput(Horizontal::Right));
    add(&mut model, 9);
    let targets = model.targets();
    assert_eq!(model.focus(), Some(w(9)));
    assert_eq!(rect(&targets, 2), SCREEN);
    assert_eq!(targets.cover, [OutputId(1)]);
    command(&mut model, Command::FocusOutput(Horizontal::Left));
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(model.targets().cover, [OutputId(1)]);
}

/// The list layouts do as the strip: the fullscreen tile stays fullscreen
/// in its tile while focus is elsewhere (monocle hides it as any other).
#[test]
fn list_layouts_keep_the_fullscreen_window_in_its_tile() {
    for kind in [Kind::MasterStack, Kind::Monocle, Kind::Grid, Kind::Spiral] {
        let mut model = setup(Mode::Scrolling, Some(kind));
        command(&mut model, Command::FocusWindow(w(3)));
        let targets = model.targets();
        seen(&model, &targets, 3);
        assert!(targets.windows[&w(2)].fullscreen, "{kind:?}");
        assert!(targets.cover.is_empty(), "{kind:?}");
        command(&mut model, Command::FocusWindow(w(2)));
        assert_eq!(rect(&model.targets(), 2), SCREEN, "{kind:?}");
    }
}

/// A free fullscreen window (stacking mode, floating) has no tile to stand
/// in: a window the user picks over it takes it out of fullscreen.
#[test]
fn a_free_fullscreen_window_leaves_fullscreen_for_a_window_picked_over_it() {
    for (mode, floating) in [(Mode::Stacking, false), (Mode::Scrolling, true)] {
        let mut model = setup(mode, None);
        if floating {
            command(&mut model, Command::ToggleFullscreen);
            command(&mut model, Command::ToggleFloating);
            command(&mut model, Command::ToggleFullscreen);
        }
        command(&mut model, Command::FocusWindow(w(1)));
        let targets = model.targets();
        seen(&model, &targets, 1);
        assert!(!targets.windows[&w(2)].fullscreen, "{mode:?}");
        assert!(targets.cover.is_empty());
    }
}

/// A free fullscreen window that focus left by itself (a new window) keeps
/// its state and is shown at its own place, cut to its size there.
#[test]
fn a_free_fullscreen_window_a_new_window_opens_over_is_shown_in_its_place() {
    let mut model = setup(Mode::Stacking, None);
    let free = model.window(w(2)).and_then(|x| x.free).expect("free");
    add(&mut model, 4);
    let targets = model.targets();
    seen(&model, &targets, 4);
    in_its_place(&model, &targets, 2);
    assert_eq!(rect(&targets, 2).origin(), free.origin());
    assert_eq!(model.drawn_rect(w(2)).map(|r| r.size()), Some(free.size()));
}

/// A fullscreen request of a window on a workspace that is not shown: it
/// covers the output when its workspace is shown and it gets focus.
#[test]
fn a_window_fullscreen_on_a_hidden_workspace_covers_once_focused() {
    let mut model = setup(Mode::Scrolling, None);
    command(&mut model, Command::ToggleFullscreen);
    command(&mut model, Command::MoveWindowToWorkspace(Vertical::Down));
    command(&mut model, Command::SwitchWorkspace(Vertical::Up));
    model.apply(Input::Request {
        id: w(2),
        request: Request::Fullscreen { output: None },
    });
    assert!(model.targets().cover.is_empty(), "not shown");
    command(&mut model, Command::FocusWindow(w(2)));
    let targets = model.targets();
    assert_eq!(rect(&targets, 2), SCREEN);
    assert_eq!(targets.cover, [OutputId(1)]);
}

/// Closing it or toggling it off: the strip as it was, the neighbour
/// focused or itself back in its column.
#[test]
fn closing_or_leaving_it_gives_the_strip_back() {
    let mut model = setup(Mode::Scrolling, None);
    command(&mut model, Command::ToggleFullscreen);
    let targets = model.targets();
    assert!(targets.cover.is_empty());
    assert_ne!(rect(&targets, 2), SCREEN);
    command(&mut model, Command::ToggleFullscreen);
    model.apply(Input::WindowClosed { id: w(2) });
    let targets = model.targets();
    assert!(targets.cover.is_empty());
    let focus = model.focus().expect("focus").0;
    seen(&model, &targets, focus);
}

/// Moving it moves a fullscreen column: along the strip, to another
/// workspace (shown there, still covering).
#[test]
fn moving_the_fullscreen_column_keeps_it_over_its_output() {
    let mut model = setup(Mode::Scrolling, None);
    command(&mut model, Command::MoveColumn(Horizontal::Right));
    let targets = model.targets();
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(rect(&targets, 2), SCREEN);
    command(&mut model, Command::MoveColumnToWorkspace(Vertical::Down));
    let targets = model.targets();
    assert_eq!(model.focus(), Some(w(2)));
    assert_eq!(rect(&targets, 2), SCREEN);
    assert_eq!(targets.cover, [OutputId(1)]);
}

/// The soak's finding (`victi-soak loop fullscreen 60 --seed 967`, steps
/// 18 to 57): a free window (floating, or any in stacking mode) made
/// fullscreen, then a new window opens and takes focus: the fullscreen one
/// no longer covers the output, and it must not be stacked over the new
/// window either (it was: floating windows go above tiled ones, and limen
/// drew it over the focused window). An unfocused free fullscreen window
/// goes below the others of its workspace, cut to its own place.
#[test]
fn a_new_window_over_a_free_fullscreen_window_is_stacked_above_it() {
    for (mode, floating, right) in [
        (Mode::Scrolling, true, false),
        (Mode::Scrolling, true, true),
        (Mode::Stacking, false, false),
        (Mode::Stacking, false, true),
    ] {
        let mut model = setup(mode, None);
        command(&mut model, Command::ToggleFullscreen);
        if floating {
            command(&mut model, Command::ToggleFloating);
        }
        command(&mut model, Command::ToggleFullscreen);
        assert_eq!(model.targets().cover, [OutputId(1)], "{mode:?}");
        if right {
            // Super+Right: nothing on that side of a window over the
            // whole output, or a window picked (which takes it out).
            command(&mut model, Command::Focus(Direction::Right));
        }
        add(&mut model, 4);
        let targets = model.targets();
        seen(&model, &targets, 4);
        let at = |w: u64| targets.stack.iter().position(|&x| x == super::w(w));
        assert!(
            at(4) > at(2),
            "{mode:?} {right}: the new window above 2: {:?}",
            targets.stack
        );
        if targets.windows[&super::w(2)].fullscreen {
            in_its_place(&model, &targets, 2);
        }
    }
}
