//! Touchpad gestures (`limen_gesture_binding_v1`) against the fake
//! compositor: the bindings metator makes, three fingers across moving the
//! strip's group in direct mode and focusing the column the swipe leaves
//! in the middle, three fingers up and down switching workspaces, a
//! cancelled swipe springing back, and a layout without a strip. Four
//! fingers and the overview are in `frames.rs` (they need the scenes).

use super::*;

impl Harness {
    fn gesture(
        &self,
        fingers: u32,
    ) -> limen_protocols::window_management::server::limen_gesture_binding_v1::LimenGestureBindingV1 {
        self.fake
            .gesture_binding(fingers)
            .unwrap_or_else(|| panic!("no enabled swipe binding for {fingers} fingers"))
            .resource
            .clone()
    }

    pub(crate) fn swipe_begin(&mut self, fingers: u32) {
        self.between_updates();
        self.gesture(fingers).begin(None, 960.0, 540.0);
    }

    pub(crate) fn swipe_move(&mut self, fingers: u32, dx: f64, dy: f64) {
        self.between_updates();
        self.gesture(fingers).update(dx, dy, dx, dy, 1.0, 0.0);
    }

    pub(crate) fn swipe_end(&mut self, fingers: u32, cancelled: bool, vx: f64, vy: f64) {
        self.between_updates();
        self.gesture(fingers).end(u32::from(cancelled), vx, vy);
    }
}

/// Three windows in columns of half the width, the last one focused (the
/// view scrolled to it); returns the strip's group.
fn three_columns(h: &mut Harness) -> String {
    for n in ["w1", "w2", "w3"] {
        h.add_window(n);
        h.update();
        h.resize(n, 944, 1000);
        h.update();
    }
    h.fake.member_of["w1"].clone()
}

fn direct_positions(log: &[Req], group: &str) -> Vec<(f64, f64)> {
    log.iter()
        .filter_map(|r| match r {
            Req::DirectPosition(g, x, y) if g == group => Some((*x, *y)),
            _ => None,
        })
        .collect()
}

#[test]
fn metator_binds_three_and_four_finger_swipes() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    let log = h.update();
    for fingers in [3, 4] {
        assert!(log.contains(&Req::NewGestureBinding(0, fingers, 0)), "{log:#?}");
        assert!(log.contains(&Req::GestureEnable(fingers)), "{log:#?}");
    }
    assert_eq!(h.fake.gesture_bindings.len(), 2, "made once");
    h.update();
    assert_eq!(h.fake.gesture_bindings.len(), 2);
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    assert_eq!(h.finish(), Exit::Finished);
}

/// The strip follows three fingers across (its group in direct mode); on
/// release the column the swipe leaves in the middle has focus and the
/// group springs on from the fingers' speed to where the view settles.
#[test]
fn three_fingers_across_scroll_the_strip_and_focus_a_column() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    let group = three_columns(&mut h);
    let start = h.fake.group_at[&group];
    assert!(start.0 < 0, "scrolled to w3: {start:?}");

    h.swipe_begin(3);
    h.swipe_move(3, 4.0, 1.0);
    let log = h.update();
    assert!(
        !log.contains(&Req::BeginDirect(group.clone())),
        "no axis yet, nothing moves: {log:#?}"
    );
    h.swipe_move(3, 300.0, 10.0);
    let log = h.update();
    assert!(log.contains(&Req::BeginDirect(group.clone())), "{log:#?}");
    assert_eq!(
        direct_positions(&log, &group),
        [(f64::from(start.0) + 300.0, f64::from(start.1))],
        "the fingers moved 300 to the right: so did the strip"
    );
    assert!(
        !log.iter().any(|r| matches!(r, Req::Focus(_))),
        "focus waits for the release"
    );
    h.swipe_move(3, -start.0 as f64 + 40.0, 0.0);
    let log = h.update();
    assert_eq!(direct_positions(&log, &group), [(40.0, f64::from(start.1))]);

    h.swipe_end(3, false, 0.0, 0.0);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w1"))), "w1 is in the middle: {log:#?}");
    assert!(log.contains(&Req::EndDirect(group.clone(), 0.0, 0.0)), "{log:#?}");
    // The view settles at the strip's start, not beyond it.
    assert_eq!(h.fake.group_at[&group], (0, start.1));
    assert!(h.fake.direct.is_empty(), "nothing left in direct mode");

    // Back to the right with a flick: the speed carries the strip on and
    // is handed to its spring.
    h.swipe_begin(3);
    h.swipe_move(3, -500.0, 0.0);
    h.update();
    h.swipe_end(3, false, -2000.0, 0.0);
    let log = h.update();
    assert!(log.contains(&Req::EndDirect(group.clone(), -2000.0, 0.0)), "{log:#?}");
    assert!(
        log.contains(&Req::Focus(s("w2"))) || log.contains(&Req::Focus(s("w3"))),
        "{log:#?}"
    );
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    assert_eq!(h.finish(), Exit::Finished);
}

/// A swipe cancelled (a finger more or less) changes nothing: the strip
/// goes back with its spring, focus stays.
#[test]
fn a_cancelled_swipe_springs_back() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    let group = three_columns(&mut h);
    let start = h.fake.group_at[&group];
    h.swipe_begin(3);
    h.swipe_move(3, 900.0, 0.0);
    h.update();
    h.swipe_end(3, true, 0.0, 0.0);
    let log = h.update();
    assert!(log.contains(&Req::EndDirect(group.clone(), 0.0, 0.0)), "{log:#?}");
    assert!(!log.iter().any(|r| matches!(r, Req::Focus(_))), "{log:#?}");
    assert_eq!(h.fake.group_at[&group], start);
    assert!(h.fake.direct.is_empty());
    assert_eq!(h.finish(), Exit::Finished);
}

/// Three fingers up: the workspace below; down: back up. Nothing follows
/// the fingers meanwhile.
#[test]
fn three_fingers_up_and_down_switch_workspaces() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    let group = three_columns(&mut h);
    h.swipe_begin(3);
    h.swipe_move(3, 10.0, -150.0);
    let log = h.update();
    assert!(!log.contains(&Req::BeginDirect(group.clone())), "{log:#?}");
    h.swipe_end(3, false, 0.0, -400.0);
    let log = h.update();
    for n in ["w1", "w2", "w3"] {
        assert!(log.contains(&Req::Hide(s(n))), "{n}: {log:#?}");
    }
    // A short swipe does nothing.
    h.swipe_begin(3);
    h.swipe_move(3, 0.0, 30.0);
    h.update();
    h.swipe_end(3, false, 0.0, 100.0);
    let log = h.update();
    assert!(!log.iter().any(|r| matches!(r, Req::Show(_))), "{log:#?}");
    // Down: the workspace above again.
    h.swipe_begin(3);
    h.swipe_move(3, 0.0, 200.0);
    h.update();
    h.swipe_end(3, false, 0.0, 0.0);
    let log = h.update();
    assert!(log.contains(&Req::Show(s("w3"))), "{log:#?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    assert_eq!(h.finish(), Exit::Finished);
}

/// In a layout without a strip, three fingers across focus the window on
/// the side the fingers bring in, once the swipe is long enough.
#[test]
fn three_fingers_across_without_a_strip_focus_a_neighbour() {
    let config = victi_config::load_str::<MetatorConfig>(
        std::path::Path::new("metator.toml"),
        "[layout]\ndefault = \"master-stack\"\n",
    )
    .unwrap();
    let mut h = Harness::new();
    h.connect(config, None);
    desktop(&mut h);
    for n in ["w1", "w2", "w3"] {
        h.add_window(n);
        h.update();
    }
    let focus_of = |log: &[Req]| {
        log.iter().rev().find_map(|r| match r {
            Req::Focus(w) => Some(w.clone()),
            _ => None,
        })
    };
    // Fingers to the right bring in what is on the left: the master.
    h.swipe_begin(3);
    h.swipe_move(3, 150.0, 0.0);
    let log = h.update();
    assert!(
        !log.iter().any(|r| matches!(r, Req::BeginDirect(_))),
        "no strip to move: {log:#?}"
    );
    h.swipe_end(3, false, 0.0, 0.0);
    let log = h.update();
    let focused = focus_of(&log).expect("focus moved");
    assert_ne!(focused, "w3", "{log:#?}");
    // Too short: nothing.
    h.swipe_begin(3);
    h.swipe_move(3, -40.0, 0.0);
    h.update();
    h.swipe_end(3, false, -100.0, 0.0);
    let log = h.update();
    assert_eq!(focus_of(&log), None, "{log:#?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    assert_eq!(h.finish(), Exit::Finished);
}
