//! Maximize and fullscreen, in both modes.

use metator::geom::{IRect, Size};
use metator::layout::Direction;
use metator::model::{Command, Input, Mode, OutputId, Request};

use super::{SCREEN, add, command, model, rect, w};

fn resized(model: &mut metator::model::Model, n: u64, width: i32, height: i32) {
    model.apply(Input::WindowResized {
        id: w(n),
        size: Size::new(width, height),
    });
}

#[test]
fn a_maximized_free_window_covers_the_usable_area_and_comes_back() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    resized(&mut model, 1, 800, 600);
    let before = rect(&model.targets(), 1);
    assert_eq!(before, IRect::new(560, 240, 800, 600));

    command(&mut model, Command::ToggleMaximize);
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), SCREEN);
    assert!(targets.windows[&w(1)].maximized);
    // The size it commits while maximized is not its own.
    resized(&mut model, 1, 1920, 1080);
    command(&mut model, Command::ToggleMaximize);
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), before);
    assert!(!targets.windows[&w(1)].maximized);
}

#[test]
fn a_maximized_tiled_window_s_column_takes_the_full_width() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    model.apply(Input::Request {
        id: w(2),
        request: Request::Maximize,
    });
    let targets = model.targets();
    assert_eq!(rect(&targets, 2), IRect::new(8, 8, 1904, 1064));
    assert_eq!(rect(&targets, 1), IRect::new(-948, 8, 948, 1064));
    let target = targets.windows[&w(2)];
    assert!(target.maximized && target.tiled);

    // Its neighbour is a column away, as always.
    command(&mut model, Command::Focus(Direction::Left));
    assert_eq!(rect(&model.targets(), 1), IRect::new(8, 8, 948, 1064));

    model.apply(Input::Request {
        id: w(2),
        request: Request::Unmaximize,
    });
    command(&mut model, Command::Focus(Direction::Right));
    assert_eq!(rect(&model.targets(), 2), IRect::new(964, 8, 948, 1064));
}

#[test]
fn a_fullscreen_window_covers_its_output_above_everything() {
    for mode in [Mode::Scrolling, Mode::Stacking] {
        let mut model = model(mode);
        model.apply(Input::OutputChanged {
            id: OutputId(1),
            area: IRect::new(0, 40, 1920, 1040),
        });
        model.apply(Input::OutputGeometry {
            id: OutputId(1),
            rect: SCREEN,
        });
        add(&mut model, 1);
        add(&mut model, 2);
        command(&mut model, Command::ToggleFloating);
        model.apply(Input::WindowClicked { id: w(1) });
        let before = rect(&model.targets(), 1);

        command(&mut model, Command::ToggleFullscreen);
        let targets = model.targets();
        assert_eq!(rect(&targets, 1), SCREEN, "{mode:?}");
        assert!(targets.windows[&w(1)].fullscreen && !targets.windows[&w(1)].tiled);
        assert_eq!(
            targets.stack.last(),
            Some(&w(1)),
            "above the floating window too ({mode:?})"
        );
        assert_eq!(targets.cover, [OutputId(1)]);

        model.apply(Input::Request {
            id: w(1),
            request: Request::ExitFullscreen,
        });
        let targets = model.targets();
        assert_eq!(rect(&targets, 1), before);
        assert!(targets.cover.is_empty());
    }
}

#[test]
fn a_fullscreen_window_on_a_hidden_workspace_covers_nothing() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    command(&mut model, Command::ToggleFullscreen);
    assert_eq!(model.targets().cover, [OutputId(1)]);
    command(&mut model, Command::SwitchWorkspace(metator::model::Vertical::Down));
    assert!(model.targets().cover.is_empty());
}

#[test]
fn fullscreen_on_a_given_output_moves_the_window_there() {
    let mut model = model(Mode::Scrolling);
    model.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "HDMI-A-1".into(),
        area: IRect::new(1920, 0, 1280, 1024),
    });
    add(&mut model, 1);
    model.apply(Input::Request {
        id: w(1),
        request: Request::Fullscreen {
            output: Some(OutputId(2)),
        },
    });
    let targets = model.targets();
    assert_eq!(rect(&targets, 1), IRect::new(1920, 0, 1280, 1024));
    assert_eq!(targets.cover, [OutputId(2)]);
    assert_eq!(model.focus(), Some(w(1)));
}

#[test]
fn the_output_s_geometry_does_not_follow_its_usable_area() {
    // A bar appears after the output: the usable area shrinks, the output
    // does not.
    let mut model = model(Mode::Stacking);
    model.apply(Input::OutputGeometry {
        id: OutputId(1),
        rect: SCREEN,
    });
    model.apply(Input::OutputChanged {
        id: OutputId(1),
        area: IRect::new(0, 32, 1920, 1048),
    });
    add(&mut model, 1);
    command(&mut model, Command::ToggleFullscreen);
    assert_eq!(rect(&model.targets(), 1), SCREEN);
}
