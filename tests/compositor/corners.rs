//! Hot corners against the fake compositor: what metator declares
//! (`set_pointer_regions`), the dwell timed by metator itself (an
//! `update_dirty` when it ends), the action run once per entry, and nothing
//! declared or woken for without corners or without the capability.

use limen_protocols::window_management::server::limen_seat_v1;
use victi_config::{Action, Corner, HotCorner, MetatorConfig, OverviewCorner};

use super::*;

/// Waits until metator asks for an update by itself after `from` (in the
/// fake's log).
fn wait_dirty(h: &mut Harness, from: usize, what: &str) {
    h.pump_until(what, |f| f.log[from..].contains(&Req::UpdateDirty));
}

/// These corners alone (not the overview's, `[overview] hot_corner`).
fn corners(entries: Vec<HotCorner>) -> MetatorConfig {
    let mut config = MetatorConfig::default();
    config.overview.hot_corner = OverviewCorner::None;
    config.hot_corners.delay = 120;
    config.hot_corners.corners = entries;
    config
}

fn launcher() -> Vec<String> {
    vec![s("victi-shell"), s("msg"), s("launcher"), s("toggle")]
}

fn declared(log: &[Req]) -> Option<Vec<[i32; 4]>> {
    log.iter().rev().find_map(|r| match r {
        Req::PointerRegions(rects) => Some(rects.clone()),
        _ => None,
    })
}

/// Two monitors side by side: HDMI-A-1 at 0,0 and
/// DP-1 at 1920,0, the same height.
fn two_monitors(h: &mut Harness) {
    h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_output(31, (1920, 0, 1920, 1080), (1920, 40, 1920, 1040));
    h.add_seat();
}

#[test]
fn a_corner_runs_once_per_entry_after_its_delay() {
    let mut h = Harness::new();
    h.fake.pointer_regions = true;
    let entry = HotCorner::new(Corner::TopLeft, Action::Spawn { command: launcher() });
    h.connect(corners(vec![entry]), None);
    two_monitors(&mut h);
    h.pointer_at(500.0, 500.0);
    let log = h.update();
    // Only the outer top-left corner of the left monitor: the right one's
    // top-left touches the left monitor (an inner corner).
    assert_eq!(declared(&log), Some(vec![[0, 0, 3, 3]]));
    // Declared once: the next update says nothing of it.
    assert_eq!(declared(&h.update()), None);

    // The pointer comes in: nothing at once.
    h.pointer_at(1.0, 1.0);
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    assert!(h.spawned.lock().unwrap().is_empty());
    // metator wakes by itself when the delay is over and asks for an update.
    let from = h.fake.log.len();
    wait_dirty(&mut h, from, "metator to ask for the dwell's update");
    h.update();
    assert_eq!(*h.spawned.lock().unwrap(), [launcher()]);
    // Resting there: never again.
    std::thread::sleep(Duration::from_millis(300));
    h.update();
    h.update();
    assert_eq!(h.spawned.lock().unwrap().len(), 1);

    // Out and in again: once more.
    h.seat().pointer_region(0, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    std::thread::sleep(Duration::from_millis(200));
    h.update();
    assert_eq!(h.spawned.lock().unwrap().len(), 2);

    // Left before the delay: nothing.
    h.seat().pointer_region(0, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    h.seat().pointer_region(0, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    std::thread::sleep(Duration::from_millis(200));
    h.update();
    assert_eq!(h.spawned.lock().unwrap().len(), 2);

    // A button pressed in the corner during the dwell (a drag let go
    // there): the entry is spent, also after the release.
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::Buttons);
    h.update();
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    std::thread::sleep(Duration::from_millis(200));
    h.update();
    assert_eq!(h.spawned.lock().unwrap().len(), 2);
}

#[test]
fn the_socket_lists_and_triggers_corners() {
    let path = features::socket_path("corners");
    let mut h = Harness::new();
    h.fake.pointer_regions = true;
    let socket = path.clone();
    let mut inner = HotCorner::new(Corner::TopRight, Action::ToggleMode);
    inner.inner = true;
    h.connect_with(
        corners(vec![HotCorner::new(Corner::BottomLeft, Action::ToggleMode), inner]),
        None,
        move |o| o.ipc_socket = Some(socket),
    );
    two_monitors(&mut h);
    let log = h.update();
    // The left monitor's inner top-right corner cut to the last column
    // before the right monitor, its bottom-left corner, and the right
    // monitor's outer top-right corner (its bottom-left is inner, and that
    // entry does not take inner corners).
    assert_eq!(
        declared(&log),
        Some(vec![[1919, 0, 1, 3], [0, 1077, 3, 3], [3837, 0, 3, 3]])
    );
    let mut ipc = features::Ipc::connect(&path);
    let corners = ipc.request("corners");
    assert_eq!(corners["ok"], true, "{corners}");
    assert_eq!(corners["corners"]["available"], true);
    assert_eq!(corners["corners"]["regions"].as_array().unwrap().len(), 3);
    assert_eq!(corners["corners"]["regions"][0]["inner"], true);
    assert_eq!(corners["corners"]["regions"][0]["action"], "toggle-mode");
    assert_eq!(corners["corners"]["regions"][1]["corner"], "bottom-left");

    // Triggered from the socket: runs in the next update (toggle-mode).
    let output = corners["corners"]["regions"][1]["output"].as_str().unwrap().to_owned();
    std::thread::spawn({
        let path = path.clone();
        move || {
            let mut ipc = features::Ipc::connect(&path);
            ipc.request(&format!("corner trigger {output} bottom-left"))
        }
    });
    let from = h.fake.log.len();
    wait_dirty(&mut h, from, "the trigger's update");
    h.update();
    let state = ipc.request("state");
    // toggle-mode: from scrolling to tiling.
    assert_eq!(state["state"]["mode"], "tiling", "{state}");
    assert_eq!(state["state"]["corners"]["fired"], 1);
    let bad = ipc.request("corner trigger nowhere top-left");
    assert_eq!(bad["ok"], false);
}

#[test]
fn nothing_is_declared_without_corners_or_without_the_capability() {
    // No corner configured, the overview's turned off: nothing is
    // declared, ever.
    let mut h = Harness::new();
    h.fake.pointer_regions = true;
    h.connect(corners(Vec::new()), None);
    two_monitors(&mut h);
    assert_eq!(declared(&h.update()), None);
    assert_eq!(declared(&h.update()), None);

    // A compositor without pointer_regions is never sent the request.
    let mut h = Harness::new();
    h.connect(
        corners(vec![HotCorner::new(Corner::TopLeft, Action::ToggleOverview)]),
        None,
    );
    two_monitors(&mut h);
    assert_eq!(declared(&h.update()), None);
}

/// By default the top-left corner opens the overview, as in niri: the outer
/// one only (the right monitor's top left touches the left monitor); an
/// entry of one's own for that corner wins.
#[test]
fn the_top_left_corner_opens_the_overview_by_default() {
    let mut h = Harness::new();
    h.fake.pointer_regions = true;
    h.connect(MetatorConfig::default(), None);
    two_monitors(&mut h);
    assert_eq!(declared(&h.update()), Some(vec![[0, 0, 3, 3]]));

    let mut config = MetatorConfig::default();
    config.overview.hot_corner = OverviewCorner::BottomRight;
    let mut h = Harness::new();
    h.fake.pointer_regions = true;
    h.connect(config, None);
    two_monitors(&mut h);
    assert_eq!(declared(&h.update()), Some(vec![[3837, 1077, 3, 3]]));

    // One's own top-left corner: the overview's is not added.
    let mut config = corners(vec![HotCorner::new(Corner::TopLeft, Action::ToggleMode)]);
    config.overview.hot_corner = OverviewCorner::TopLeft;
    let mut h = Harness::new();
    h.fake.pointer_regions = true;
    h.connect(config, None);
    two_monitors(&mut h);
    assert_eq!(declared(&h.update()), Some(vec![[0, 0, 3, 3]]));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// limen starts the pointer at the layout's top-left corner: there when the
/// corners are first declared, it was not brought there and runs nothing
/// (the overview does not open at login). Out and in again, it runs.
#[test]
fn a_corner_the_pointer_starts_in_does_not_run() {
    let mut h = Harness::new();
    h.fake.pointer_regions = true;
    let entry = HotCorner::new(Corner::TopLeft, Action::Spawn { command: launcher() });
    h.connect(corners(vec![entry]), None);
    two_monitors(&mut h);
    h.pointer_at(0.0, 0.0);
    let log = h.update();
    assert_eq!(declared(&log), Some(vec![[0, 0, 3, 3]]));
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    std::thread::sleep(Duration::from_millis(300));
    h.update();
    h.update();
    assert!(h.spawned.lock().unwrap().is_empty(), "it was there already");

    h.pointer_at(400.0, 300.0);
    h.seat().pointer_region(0, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    h.pointer_at(1.0, 1.0);
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    let from = h.fake.log.len();
    wait_dirty(&mut h, from, "metator to ask for the dwell's update");
    h.update();
    assert_eq!(*h.spawned.lock().unwrap(), [launcher()]);
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// metator started again with the pointer resting in a corner: limen says
/// the region it is in but no place (the pointer did not move). Not brought
/// there, it runs nothing; out and in again, it runs.
#[test]
fn a_corner_found_without_a_move_after_a_restart_does_not_run() {
    let mut h = Harness::new();
    h.fake.pointer_regions = true;
    let entry = HotCorner::new(Corner::TopLeft, Action::Spawn { command: launcher() });
    h.connect(corners(vec![entry]), None);
    two_monitors(&mut h);
    let log = h.update();
    assert_eq!(declared(&log), Some(vec![[0, 0, 3, 3]]));
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    std::thread::sleep(Duration::from_millis(300));
    h.update();
    h.update();
    assert!(h.spawned.lock().unwrap().is_empty(), "it was there already");

    h.pointer_at(400.0, 300.0);
    h.seat().pointer_region(0, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    h.pointer_at(1.0, 1.0);
    h.seat().pointer_region(1, limen_seat_v1::PointerRegionBlock::None);
    h.update();
    let from = h.fake.log.len();
    wait_dirty(&mut h, from, "metator to ask for the dwell's update");
    h.update();
    assert_eq!(*h.spawned.lock().unwrap(), [launcher()]);
}
