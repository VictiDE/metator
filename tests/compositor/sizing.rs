//! Tiled windows sized by their size hints, over the protocol: hints that
//! change while a window is open, answered late or not, and a frame's
//! insets (the hints are for the content, the layout places the outer box).

use victi_config::MetatorConfig;

use super::fake::Req;
use super::frames::Shared;
use super::{Harness, count, desktop};

fn proposed(log: &[Req], name: &str) -> Option<(i32, i32)> {
    log.iter().rev().find_map(|r| match r {
        Req::Propose(w, x, y) if w == name => Some((*x, *y)),
        _ => None,
    })
}

fn proposals(log: &[Req], name: &str) -> usize {
    count(log, |r| matches!(r, Req::Propose(w, ..) if w == name))
}

#[test]
fn hints_that_change_while_a_window_is_open_resize_its_column_once() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    let log = h.update();
    assert_eq!(proposed(&log, "w2"), Some((948, 1024)));
    h.resize("w1", 948, 1024);
    h.resize("w2", 948, 1024);
    h.update();

    // w2 learns what it shows and wants more room (GTK windows do, a
    // moment after they map): its column widens to it.
    h.window("w2").size_hints(1300, 0, 0, 0);
    let log = h.update();
    assert_eq!(proposed(&log, "w2"), Some((1300, 1024)), "{log:#?}");
    assert_eq!(proposed(&log, "w1"), None, "the other column keeps its size");

    // Before it answers, it wants even more: proposed at once.
    h.window("w2").size_hints(1400, 0, 0, 0);
    let log = h.update();
    assert_eq!(proposed(&log, "w2"), Some((1400, 1024)));
    // The late answer to the replaced proposal is drawn, not proposed back,
    // and the answer to the newest settles it.
    h.resize("w2", 1300, 1024);
    let log = h.update();
    assert_eq!(proposals(&log, "w2"), 0, "{log:#?}");
    h.resize("w2", 1400, 1024);
    let log = h.update();
    assert_eq!(proposals(&log, "w2"), 0, "{log:#?}");
    // A commit that breaks its own minimum is drawn (centred), not fought.
    h.resize("w2", 900, 1024);
    let log = h.update();
    assert_eq!(proposals(&log, "w2"), 0, "{log:#?}");

    // A maximum: w1's column narrows to it.
    h.window("w1").size_hints(0, 0, 600, 0);
    let log = h.update();
    assert_eq!(proposed(&log, "w1"), Some((600, 1024)));
    // The hints go: the columns are what they were.
    h.window("w1").size_hints(0, 0, 0, 0);
    h.window("w2").size_hints(0, 0, 0, 0);
    let log = h.update();
    assert_eq!(proposed(&log, "w1"), Some((948, 1024)));
    assert_eq!(proposed(&log, "w2"), Some((948, 1024)));
    assert!(h.fake.violations.is_empty(), "{:?}", h.fake.violations);
}

#[test]
fn a_framed_windows_hints_are_for_its_content() {
    let (mut h, _stage): (Harness, Shared) = Harness::with_stage();
    h.add_window("w1");
    let log = h.update();
    // Tiled with the 2 px border: the content is the slot less 4.
    assert_eq!(proposed(&log, "w1"), Some((944, 1020)));
    h.resize("w1", 944, 1020);
    h.update();

    // A minimum content width: the outer box takes the border too, and the
    // content is proposed exactly its minimum.
    h.window("w1").size_hints(1300, 0, 0, 0);
    let log = h.update();
    assert_eq!(proposed(&log, "w1"), Some((1300, 1020)), "{log:#?}");
    h.resize("w1", 1300, 1020);
    // A maximum content size: proposed exactly, not a pixel more.
    h.window("w1").size_hints(0, 0, 600, 500);
    let log = h.update();
    assert_eq!(proposed(&log, "w1"), Some((600, 500)), "{log:#?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}
