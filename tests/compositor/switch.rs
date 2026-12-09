//! Switching workspace drawn as one transition (`[motion] workspace`),
//! against the fake compositor: what limen is told when the shown
//! workspace changes, while it moves, when a second switch comes mid-way,
//! and once it has arrived (then nothing more: no wake-ups at rest).

use std::thread;
use std::time::{Duration, Instant};

use victi_config::{MetatorConfig, WorkspaceMotion};

use super::*;

const PAGE_UP: u32 = 0xff55;
const PAGE_DOWN: u32 = 0xff56;
const SHIFT: u32 = 1;

fn connect(h: &mut Harness, kind: WorkspaceMotion) {
    h.connect_with(MetatorConfig::default(), None, move |o| {
        o.motion.workspace = kind;
        // The look's spring: the groups move with it.
        o.motion.spring_stiffness = 500.0;
        o.motion.damping_ratio = 0.9;
    });
    desktop(h);
}

fn open(h: &mut Harness, name: &str) {
    h.add_window(name);
    h.update();
    h.resize(name, 948, 1024);
    h.update();
}

/// Updates as metator asks for them (its timer at the transition's end)
/// until one of them is `done`; that one's requests.
fn until(h: &mut Harness, done: impl Fn(&[Req]) -> bool) -> Vec<Req> {
    for _ in 0..20 {
        let dirty = h.fake.dirty_requests;
        h.pump_until("an update asked for", |f| f.dirty_requests > dirty);
        let log = h.update();
        if done(&log) {
            return log;
        }
    }
    panic!("the transition did not end");
}

/// The updates metator still asks for (the incoming workspace rests a
/// little after the outgoing one is gone), until it asks for none for a
/// second.
fn rest(h: &mut Harness) {
    for _ in 0..5 {
        let dirty = h.fake.dirty_requests;
        let until = Instant::now() + Duration::from_millis(1000);
        while Instant::now() < until && h.fake.dirty_requests == dirty {
            h.pump();
            thread::sleep(Duration::from_millis(5));
        }
        if h.fake.dirty_requests == dirty {
            return;
        }
        h.update();
    }
    panic!("metator kept asking for updates");
}

/// Nothing is asked for for `how_long`: at rest, no frames.
fn quiet_for(h: &mut Harness, how_long: Duration) {
    let dirty = h.fake.dirty_requests;
    let until = Instant::now() + how_long;
    while Instant::now() < until {
        h.pump();
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(h.fake.dirty_requests, dirty, "an update asked for at rest");
}

fn group_positions(log: &[Req], group: &str) -> Vec<(i32, i32)> {
    log.iter()
        .filter_map(|r| match r {
            Req::GroupPosition(g, x, y) if g == group => Some((*x, *y)),
            _ => None,
        })
        .collect()
}

fn direct_positions(log: &[Req], node: &str) -> Vec<(f64, f64)> {
    log.iter()
        .filter_map(|r| match r {
            Req::DirectPosition(g, x, y) if g == node => Some((*x, *y)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_switch_slides_both_workspaces_as_one_and_then_rests() {
    let mut h = Harness::new();
    connect(&mut h, WorkspaceMotion::Slide);
    open(&mut h, "w1");
    let one = h.fake.member_of["w1"].clone();

    // Down to the empty workspace below: w1's strip goes up by the
    // output's height (and 2 px), w1 stays shown while it does.
    h.press(PAGE_DOWN, SUPER);
    let log = h.update();
    assert!(!log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    let moved = group_positions(&log, &one);
    assert!(moved.len() == 1 && moved[0].1 == -1082, "{log:#?}");
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::Spring(g, _, k, z) if *g == one && *k == 500.0 && (z - 0.9).abs() < 0.01)),
        "the look's spring: {log:#?}"
    );
    // Confined to the whole output while it moves (it passes the bar).
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::Confine(g, Some(_), false) if *g == one)),
        "{log:#?}"
    );
    // The incoming one starts below, at once, then springs to rest.
    let two = log
        .iter()
        .find_map(|r| match r {
            Req::BeginDirect(g) if g.starts_with("group ") && *g != one => Some(g.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the incoming strip jumps to its start: {log:#?}"));
    assert_eq!(direct_positions(&log, &two), [(0.0, 1082.0)]);
    assert_eq!(group_positions(&log, &two).last().map(|p| p.1), Some(0));

    // Arrived: w1 hidden, its strip back at rest out of sight, confined to
    // the usable area again.
    let log = until(&mut h, |log| log.contains(&Req::Hide(s("w1"))));
    assert_eq!(direct_positions(&log, &one), [(0.0, 0.0)], "{log:#?}");
    assert_eq!(group_positions(&log, &one).iter().map(|p| p.1).collect::<Vec<_>>(), [0]);
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::Confine(g, Some(_), true) if *g == one)),
        "{log:#?}"
    );
    rest(&mut h);
    quiet_for(&mut h, Duration::from_millis(1500));
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_second_switch_mid_way_turns_round_without_a_jump() {
    let mut h = Harness::new();
    connect(&mut h, WorkspaceMotion::Slide);
    open(&mut h, "w1");
    let one = h.fake.member_of["w1"].clone();
    h.press(PAGE_DOWN, SUPER);
    let log = h.update();
    let two = log
        .iter()
        .find_map(|r| match r {
            Req::BeginDirect(g) if g.starts_with("group ") && *g != one => Some(g.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{log:#?}"));
    // Back up at once: w1's strip turns round where it is; nothing jumps.
    h.press(PAGE_UP, SUPER);
    let log = h.update();
    assert!(!log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    assert!(!log.contains(&Req::Show(s("w1"))), "it never went: {log:#?}");
    assert!(direct_positions(&log, &one).is_empty(), "{log:#?}");
    assert!(direct_positions(&log, &two).is_empty(), "{log:#?}");
    assert_eq!(group_positions(&log, &one).iter().map(|p| p.1).collect::<Vec<_>>(), [0]);
    assert_eq!(
        group_positions(&log, &two).iter().map(|p| p.1).collect::<Vec<_>>(),
        [1082]
    );
    // The strip below goes back down; out of sight, it rests at 0 again.
    let log = until(&mut h, |log| !direct_positions(log, &two).is_empty());
    assert!(!log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    rest(&mut h);
    quiet_for(&mut h, Duration::from_millis(1000));
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_window_moved_along_stays_where_it_is_while_the_workspaces_slide() {
    let mut h = Harness::new();
    connect(&mut h, WorkspaceMotion::Slide);
    open(&mut h, "w1");
    open(&mut h, "w2");
    let before = h.fake.drawn("w2").unwrap();
    // Super+Shift+Page_Down: w2 to the workspace below, followed there.
    h.press(PAGE_DOWN, SUPER | SHIFT);
    let log = h.update();
    assert_ne!(h.fake.member_of["w2"], h.fake.member_of["w1"], "{log:#?}");
    assert!(!log.contains(&Req::Hide(s("w2"))), "{log:#?}");
    // Where it is drawn now: as before (it then springs to its new place).
    // Its new strip jumped to its start in this update, below by 1082.
    let at = direct_positions(&log, "w2");
    assert_eq!(at.len(), 1, "{log:#?}");
    let group = h.fake.member_of["w2"].clone();
    assert_eq!(direct_positions(&log, &group), [(0.0, 1082.0)], "{log:#?}");
    assert_eq!((at[0].0 as i32, at[0].1 as i32 + 1082), before, "{log:#?}");
    until(&mut h, |log| log.contains(&Req::Hide(s("w1"))));
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_fade_takes_the_windows_opacity_through_zero_and_back() {
    let mut h = Harness::new();
    connect(&mut h, WorkspaceMotion::Fade);
    open(&mut h, "w1");
    h.press(PAGE_DOWN, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Opacity(s("w1"), 0.0)), "{log:#?}");
    assert!(!log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    assert!(
        log.iter().all(|r| !matches!(r, Req::GroupPosition(_, _, y) if *y != 0)),
        "a fade moves nothing: {log:#?}"
    );
    // Arrived: hidden, then opaque again at once (no one sees it).
    let log = until(&mut h, |log| log.contains(&Req::Hide(s("w1"))));
    assert!(log.contains(&Req::Opacity(s("w1"), 1.0)), "{log:#?}");
    // Back: w1 comes in from transparent.
    h.press(PAGE_UP, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Show(s("w1"))), "{log:#?}");
    assert!(log.contains(&Req::Opacity(s("w1"), 0.0)), "{log:#?}");
    let log = h.update();
    assert!(log.contains(&Req::Opacity(s("w1"), 1.0)), "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn none_and_reduced_motion_switch_at_once() {
    let mut h = Harness::new();
    connect(&mut h, WorkspaceMotion::None);
    open(&mut h, "w1");
    h.press(PAGE_DOWN, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    assert!(log.iter().all(|r| !matches!(r, Req::GroupPosition(_, _, y) if *y != 0)));
    quiet_for(&mut h, Duration::from_millis(500));
    assert_eq!(h.finish(), Exit::Finished);

    let mut h = Harness::new();
    h.connect_with(MetatorConfig::default(), None, |o| {
        o.motion.workspace = WorkspaceMotion::Slide;
        o.chrome.appearance.reduced_motion = true;
    });
    desktop(&mut h);
    open(&mut h, "w1");
    h.press(PAGE_DOWN, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    quiet_for(&mut h, Duration::from_millis(500));
    assert_eq!(h.finish(), Exit::Finished);
}
