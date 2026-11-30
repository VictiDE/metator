//! A fullscreen column among others, against the fake compositor (the
//! user's report on 0.2.3: "from a fullscreen window it is impossible to
//! switch to another one; in scrolling the same"): what limen is told when
//! focus leaves a fullscreen column by the keys and by a swipe, and comes
//! back. The column stays in its strip's group, which is confined to the
//! whole output while the window covers it (the bar hidden) and to the
//! usable area again when focus is elsewhere; the window keeps its
//! fullscreen state (no new size, no new states). (It is cut to its slot
//! by its node's clip, which the frames send: `tests/model/fullscreen.rs`
//! has the clip, `tests/e2e/fullscreen.rs` the pixels.)

use super::*;

const FULLSCREEN: u32 = 2;
const KEY_LEFT: u32 = 0xff51;
const KEY_RIGHT: u32 = 0xff53;

/// The last confinement of a group in the log: true for the usable area,
/// false for the whole output.
fn confined_to_usable(log: &[Req], group: &str) -> Option<bool> {
    log.iter().rev().find_map(|r| match r {
        Req::Confine(g, Some(_), usable) if g == group => Some(*usable),
        _ => None,
    })
}

fn state_changes(log: &[Req], name: &str) -> Vec<u32> {
    log.iter()
        .filter_map(|r| match r {
            Req::States(n, st) if n == name => Some(*st),
            _ => None,
        })
        .collect()
}

/// The default desktop with a bar, three columns, w2 fullscreen and
/// focused; returns the strip's group.
fn fullscreen_column(h: &mut Harness) -> String {
    h.connect(MetatorConfig::default(), None);
    let output = h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_seat();
    h.add_layer("bar", &output, limen_layer_v1::Layer::Top);
    for n in ["w1", "w2", "w3"] {
        h.add_window(n);
        h.update();
        h.resize(n, 944, 1000);
        h.update();
    }
    h.press(KEY_LEFT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w2"))), "{log:#?}");
    let group = h.fake.member_of["w2"].clone();
    h.window("w2").fullscreen_requested(None);
    let log = h.update();
    assert_eq!(state_changes(&log, "w2"), [FULLSCREEN], "{log:#?}");
    assert!(log.contains(&Req::Propose(s("w2"), 1920, 1080)));
    assert!(log.contains(&Req::LayerHide(s("bar"))));
    assert_eq!(confined_to_usable(&h.fake.log, &group), Some(false), "the whole output");
    assert_eq!(h.fake.member_of.get("w2"), Some(&group), "still in the strip");
    h.resize("w2", 1920, 1080);
    h.update();
    assert_eq!(h.fake.drawn("w2"), Some((0, 0)));
    group
}

#[test]
fn focus_right_from_a_fullscreen_column_shows_the_neighbour_and_back_covers_again() {
    let mut h = Harness::new();
    let group = fullscreen_column(&mut h);

    h.press(KEY_RIGHT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w3"))), "{log:#?}");
    assert!(log.contains(&Req::LayerShow(s("bar"))), "the bar back: {log:#?}");
    assert_eq!(confined_to_usable(&h.fake.log, &group), Some(true));
    assert!(state_changes(&log, "w2").is_empty(), "w2 stays fullscreen: {log:#?}");
    assert!(
        !log.iter().any(|r| matches!(r, Req::Propose(n, ..) if n == "w2")),
        "w2 keeps its size: {log:#?}"
    );
    let (x, y) = h.fake.drawn("w3").expect("w3 placed");
    assert!(x >= 0 && x + 944 <= 1920 && y >= 40, "w3 on screen at {x},{y}");
    // Stacked above w2 (nothing lifted over it any more).
    let top = |log: &[Req], a: &str, b: &str| {
        let at = |n: &str| log.iter().rposition(|r| *r == Req::PlaceTop(s(n)));
        at(a) > at(b)
    };
    assert!(top(&h.fake.log, "w3", "w2"), "{:#?}", h.fake.log);

    h.press(KEY_LEFT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w2"))), "{log:#?}");
    assert!(log.contains(&Req::LayerHide(s("bar"))), "{log:#?}");
    assert_eq!(confined_to_usable(&h.fake.log, &group), Some(false));
    assert!(state_changes(&log, "w2").is_empty(), "{log:#?}");
    assert_eq!(h.fake.drawn("w2"), Some((0, 0)), "over the whole output again");
    assert!(top(&h.fake.log, "w2", "w3"));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_swipe_scrolls_past_a_fullscreen_column_and_back() {
    let mut h = Harness::new();
    let group = fullscreen_column(&mut h);

    // The fullscreen column moves with the fingers (it is in the group).
    h.swipe_begin(3);
    h.swipe_move(3, -400.0, 0.0);
    let log = h.update();
    assert!(log.contains(&Req::BeginDirect(group.clone())), "{log:#?}");
    h.swipe_end(3, false, -3000.0, 0.0);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w3"))), "carried to w3: {log:#?}");
    assert!(log.contains(&Req::LayerShow(s("bar"))), "{log:#?}");
    assert!(state_changes(&log, "w2").is_empty(), "{log:#?}");
    assert!(h.fake.direct.is_empty());

    h.swipe_begin(3);
    h.swipe_move(3, 400.0, 0.0);
    h.update();
    h.swipe_end(3, false, 3000.0, 0.0);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w2"))), "back to w2: {log:#?}");
    assert!(log.contains(&Req::LayerHide(s("bar"))), "{log:#?}");
    assert_eq!(confined_to_usable(&h.fake.log, &group), Some(false));
    assert_eq!(h.fake.drawn("w2"), Some((0, 0)));
    assert!(h.fake.direct.is_empty());
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    assert_eq!(h.finish(), Exit::Finished);
}
