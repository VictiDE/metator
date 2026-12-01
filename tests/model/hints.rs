//! Size hints and sizes that make no sense, as clients send them: hints
//! that contradict each other or exceed the output, hints and committed
//! sizes of nothing (0 × 0 or 1 × 1, while a client starts), and outputs too
//! small for their windows.

use metator::geom::{IRect, Size};
use metator::layout::{Kind, LayoutParams};
use metator::model::window::WindowInfo;
use metator::model::{Command, Input, Mode, Model, OutputId};

use super::{SCREEN, command, model, rect, w};

fn hinted(min: (i32, i32), max: (i32, i32)) -> WindowInfo {
    WindowInfo {
        min_size: Size::new(min.0, min.1),
        max_size: Size::new(max.0, max.1),
        ..WindowInfo::default()
    }
}

fn open(model: &mut Model, n: u64, info: WindowInfo) {
    model.apply(Input::WindowOpened { id: w(n), info });
}

#[test]
fn hints_that_contradict_each_other_keep_the_minimum() {
    let info = hinted((800, 600), (400, 700));
    assert_eq!(info.hints(), (Size::new(800, 600), Size::new(0, 700)));
    assert_eq!(info.fixed_size(), None);
    assert_eq!(info.clamp(Size::new(100, 900)), Size::new(800, 700));
}

#[test]
fn hints_of_nothing_are_no_hints() {
    for (min, max) in [((1, 1), (1, 1)), ((0, 0), (1, 1)), ((1, 0), (0, 1))] {
        let info = hinted(min, max);
        assert_eq!(info.hints(), (Size::default(), Size::default()), "{min:?} {max:?}");
        assert_eq!(info.fixed_size(), None, "{min:?} {max:?}");
    }
    // A 1 × 1 "fixed size" while it starts: the window is tiled, not
    // floated as a window that cannot be resized.
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, hinted((1, 1), (1, 1)));
    assert!(!model.window(w(1)).unwrap().floating);
    let r = rect(&model.targets(), 1);
    assert!(r.w > 100 && r.h > 100, "{r:?}");
}

#[test]
fn hints_beyond_the_output_are_taken_at_its_size() {
    let area = IRect::new(0, 0, 1280, 720);
    let info = hinted((3000, 2000), (3000, 2000));
    assert_eq!(
        info.hints_within(Some(area)),
        (Size::new(1280, 720), Size::new(1280, 720))
    );
    assert_eq!(
        info.clamp_within(Size::new(5000, 100), Some(area)),
        Size::new(1280, 720)
    );
    // A window that cannot be resized and is larger than the output floats
    // over the whole of it, not beyond.
    let mut model = model(Mode::Scrolling);
    open(&mut model, 1, info);
    assert!(model.window(w(1)).unwrap().floating);
    let r = rect(&model.targets(), 1);
    assert!(SCREEN.contains_rect(r), "{r:?}");
}

#[test]
fn a_size_of_nothing_is_not_taken_for_the_windows_size() {
    let mut model = model(Mode::Stacking);
    open(&mut model, 1, WindowInfo::default());
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(640, 480),
    });
    let before = rect(&model.targets(), 1);
    assert_eq!(before.size(), Size::new(640, 480));
    for size in [Size::new(1, 1), Size::new(0, 0), Size::new(1, 480)] {
        model.apply(Input::WindowResized { id: w(1), size });
        assert_eq!(rect(&model.targets(), 1), before, "after a commit of {size:?}");
    }
    // A dialog still to be centred waits for a real size: it ends where
    // one that never committed nothing does.
    let dialog = |tiny: bool| {
        let mut model = super::model(Mode::Stacking);
        open(&mut model, 1, WindowInfo::default());
        model.apply(Input::WindowResized {
            id: w(1),
            size: Size::new(640, 480),
        });
        open(
            &mut model,
            2,
            WindowInfo {
                parent: Some(w(1)),
                ..WindowInfo::default()
            },
        );
        if tiny {
            model.apply(Input::WindowResized {
                id: w(2),
                size: Size::new(1, 1),
            });
            assert!(model.window(w(2)).unwrap().centre_on_commit);
        }
        model.apply(Input::WindowResized {
            id: w(2),
            size: Size::new(300, 200),
        });
        rect(&model.targets(), 2)
    };
    assert_eq!(dialog(true), dialog(false));
    assert_eq!(dialog(true).size(), Size::new(300, 200));
}

#[test]
fn twelve_windows_on_a_tiny_output_are_never_tiled_into_nothing() {
    for kind in Kind::ALL {
        for (w_, h_) in [(320, 200), (64, 48), (2, 2)] {
            let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
            model.apply(Input::OutputAdded {
                id: OutputId(1),
                key: "DP-1".into(),
                area: IRect::new(0, 0, w_, h_),
            });
            command(&mut model, Command::SetLayout(kind));
            for n in 1..=12 {
                open(&mut model, n, WindowInfo::default());
            }
            let targets = model.targets();
            for n in 1..=12 {
                let r = rect(&targets, n);
                assert!(r.w >= 1 && r.h >= 1, "{kind:?} on {w_}×{h_}: window {n} gets {r:?}");
            }
        }
    }
}
