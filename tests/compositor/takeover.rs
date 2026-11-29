//! What a code review found on the boundary between the
//! model and the wire, against the fake compositor; and the events of one
//! update arriving in any order a compositor may send them
//! (tests/properties has the model's side).

use std::collections::BTreeMap;

use proptest::prelude::*;
use victi_config::MetatorConfig;

use super::*;

const KEY_RIGHT: u32 = 0xff53;
const CTRL: u32 = 4;

/// A node keeps the scale, opacity and clip the previous
/// window manager left (here: its overview, at a third of the size,
/// faded and clipped); the new one resets them when it makes the node.
#[test]
fn a_restarted_metator_resets_what_the_previous_one_left_on_a_node() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    let window = h.add_window("w1");
    window.current_node(300, 200, 0, 0, 0.3, 0.5, 1);
    window.current_clip(0, 0, 100, 100, 4.0, 4.0, 4.0, 4.0);
    h.focused(Some("w1"));
    let log = h.update();
    assert!(log.contains(&Req::Scale(s("w1"), 1.0)), "{log:#?}");
    assert!(log.contains(&Req::Opacity(s("w1"), 1.0)), "{log:#?}");
    assert!(log.contains(&Req::Clip(s("w1"), 0, 0, [0.0; 4])), "{log:#?}");

    // A node that was left as metator wants it gets nothing.
    let window = h.add_window("w2");
    window.current_node(964, 48, 0, 0, 1.0, 1.0, 1);
    let log = h.update();
    assert!(
        !log.iter()
            .any(|r| matches!(r, Req::Scale(n, _) | Req::Opacity(n, _) | Req::Clip(n, ..) if n == "w2")),
        "{log:#?}"
    );
    assert_eq!(h.finish(), Exit::Finished);
}

/// A monitor replugged between two updates (limen sends
/// the new output's events and the old one's removal before one
/// `update_start`) keeps its windows.
#[test]
fn a_monitor_replugged_between_two_updates_keeps_its_windows() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    let (dp, _) = h.add_wl_output("DP-1");
    let (hdmi, hdmi_global) = h.add_wl_output("HDMI-A-1");
    h.add_output(dp, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    let right = h.add_output(hdmi, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    h.add_seat();
    h.update();
    h.press(KEY_RIGHT, SUPER | CTRL);
    h.update();
    h.add_window("w1");
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((1928, 8)));

    // Gone and back before the next update.
    right.removed();
    h.handle.disable_global::<Fake>(hdmi_global);
    let (hdmi, _) = h.add_wl_output("HDMI-A-1");
    h.add_output(hdmi, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    let log = h.update();
    assert!(!log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    assert_eq!(position(&log, "w1"), None, "it stays where it is: {log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

/// A seat that goes away during a pointer operation
/// takes the operation along; the next one starts.
#[test]
fn a_seat_removed_during_a_drag_ends_it() {
    const BTN_LEFT: u32 = 0x110;
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.update();
    h.pointer_at(400.0, 400.0);
    h.press_button(BTN_LEFT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::StartPointerOp), "{log:#?}");
    h.seat().removed();
    h.update();
    h.fake.pointer_op = false;
    h.add_seat();
    h.update();
    h.pointer_at(400.0, 400.0);
    h.press_button(BTN_LEFT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::StartPointerOp), "a new drag starts: {log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

/// One group of events limen may send between two updates; the groups'
/// order is free, the events within one keep theirs.
#[derive(Debug, Clone, Copy)]
enum Group {
    Resize,
    Title,
    Close,
    Open,
    Area,
    Pointer,
}

/// Where every window ended up, the sizes they were proposed, and the
/// window with focus.
type Outcome = (
    BTreeMap<String, (i32, i32)>,
    BTreeMap<String, (i32, i32)>,
    Option<String>,
);

/// Runs the base session, then the groups in the given order, and says
/// where every window ended up and which had focus.
fn session(order: &[Group]) -> Outcome {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    let output = h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_seat();
    for name in ["w1", "w2", "w3"] {
        h.add_window(name);
        h.resize(name, 948, 1024);
    }
    h.update();
    for group in order {
        match group {
            Group::Resize => h.resize("w1", 500, 400),
            Group::Title => h.window("w2").title(Some("renamed".into())),
            Group::Close => h.close("w3"),
            Group::Open => {
                h.add_window("w4");
                h.resize("w4", 948, 1024);
            }
            Group::Area => output.usable_area(0, 0, 1920, 1080),
            Group::Pointer => h.pointer_at(400.0, 400.0),
        }
    }
    h.update();
    let log = h.fake.log.clone();
    let mut positions = BTreeMap::new();
    let mut sizes = BTreeMap::new();
    let mut focus = None;
    for r in &log {
        match r {
            Req::Position(n, x, y) => {
                positions.insert(n.clone(), (*x, *y));
            }
            Req::Propose(n, w, hh) => {
                sizes.insert(n.clone(), (*w, *hh));
            }
            Req::Focus(n) => focus = Some(n.clone()),
            Req::ClearFocus => focus = None,
            _ => {}
        }
    }
    positions.remove("w3");
    sizes.remove("w3");
    assert_eq!(h.finish(), Exit::Finished);
    (positions, sizes, focus)
}

proptest! {
    #![proptest_config(proptest::test_runner::Config {
        cases: std::env::var("METATOR_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(8),
        failure_persistence: Some(Box::new(proptest::test_runner::FileFailurePersistence::Off)),
        ..proptest::test_runner::Config::default()
    })]

    /// I-H1: the events of one update, in any order limen may send them,
    /// end in the same targets.
    #[test]
    fn the_order_of_events_within_an_update_does_not_matter(
        order in Just(vec![Group::Resize, Group::Title, Group::Close, Group::Open, Group::Area, Group::Pointer])
            .prop_shuffle(),
    ) {
        let canonical = session(&[Group::Resize, Group::Title, Group::Close, Group::Open, Group::Area, Group::Pointer]);
        prop_assert_eq!(session(&order), canonical, "{:?}", order);
    }
}
