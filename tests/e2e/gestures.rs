//! Touchpad gestures under limen, injected through its debug socket
//! (`gesture swipe begin|update|end`): three fingers across move the strip
//! with the fingers and focus the column they leave in the middle, three
//! fingers up show the workspace below. And the windows' pids as limen
//! tells them, on metator's socket.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Session, TIMEOUT, binaries, rect, window};

/// Polls limen's state until `ready` holds, settled or not (a strip held
/// by the fingers is in direct mode).
fn until(s: &mut Session, what: &str, ready: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let state = s.debug("state");
        if ready(&state) {
            return state;
        }
        if Instant::now() > deadline {
            let state = serde_json::to_string_pretty(&state).unwrap();
            s.fail(&format!("timed out waiting for {what}; last state:\n{state}"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn gestures_under_limen() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            eprintln!("skipping the end-to-end gesture test against limen: {why}");
            return;
        }
    };
    let mut s = Session::start(&bin, "gestures");
    for name in ["g1", "g2", "g3"] {
        s.open_window(name, "4060c8");
    }
    let mut ipc = s.ipc();
    let state = ipc.request("state");
    assert_eq!(state["state"]["focus"]["app_id"], "g3");

    // Each window's pid is its stub's.
    for (name, child) in &s.stubs {
        let w = state["state"]["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["app_id"] == name.as_str())
            .unwrap_or_else(|| panic!("no {name}: {state}"));
        assert_eq!(w["pid"], child.id(), "{name}: {w}");
    }

    // Columns of 640: g3 shown at the right, g1 off the left edge.
    let st = s.settle();
    let g1 = rect(&st, "g1");
    assert!(g1[0] < 0, "{st}");

    // Three fingers to the right: the strip follows them.
    s.debug("gesture swipe begin 3");
    s.debug("gesture swipe update 200 0");
    until(&mut s, "the strip to follow the fingers", |st| {
        rect(st, "g1")[0] == g1[0] + 200
    });
    // The debug socket's updates are deltas (as libinput's): 1100 in all.
    s.debug("gesture swipe update 900 0");
    until(&mut s, "the strip to follow further", |st| {
        rect(st, "g1")[0] == g1[0] + 1100
    });
    // Released with g1 in the middle: g1 has focus, the view at the strip's
    // start.
    s.debug("gesture swipe end");
    let st = s.wait_for("g1 focused at the left edge", |st| {
        window(st, "g1").is_some_and(|w| w["focused"] == true) && rect(st, "g1")[0] == 8
    });
    assert_eq!(rect(&st, "g2")[0], 644, "{st}");
    assert_eq!(ipc.request("state")["state"]["focus"]["app_id"], "g1");

    // Three fingers up: the (empty) workspace below.
    s.debug("gesture swipe begin 3");
    s.debug("gesture swipe update 0 -150");
    s.debug("gesture swipe end");
    s.wait_for("the workspace below", |st| {
        ["g1", "g2", "g3"]
            .iter()
            .all(|n| window(st, n).is_some_and(|w| w["visible"] == false))
    });
    // Down: back.
    s.debug("gesture swipe begin 3");
    s.debug("gesture swipe update 0 150");
    s.debug("gesture swipe end");
    s.wait_for("the workspace above", |st| {
        window(st, "g1").is_some_and(|w| w["visible"] == true)
    });
}
