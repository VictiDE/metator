//! Hot corners against the real limen: two headless monitors side by side
//! as on a common desk (HEADLESS-1 at 0,0 and HEADLESS-2 at 1920,0, the
//! same height), the pointer moved through limen's debug socket. metator
//! declares the corners (`set_pointer_regions`), limen says when the
//! pointer comes into one and what holds it, metator times the dwell and
//! runs the corner once per entry; never with a button held, over a
//! fullscreen window, or when the pointer just crosses to the other
//! monitor; the inner corner of an `inner = true` entry when the pointer
//! stops on its column.

use std::time::Duration;

use serde_json::Value;

use super::{BTN_LEFT, Session, Setup, binaries};

const TWO: &str = "1920x1080,1920x1080";

/// Every corner toggles the mode, which the state shows at once; the
/// corners' `last` says which one ran.
const CONFIG: &str = r#"
[hot_corners]
delay = 150

[[hot_corners.corner]]
corner = "top-left"
action = "toggle-mode"

[[hot_corners.corner]]
corner = "top-right"
on_output = "HEADLESS-1"
action = "toggle-mode"
inner = true

[[hot_corners.corner]]
corner = "bottom-left"
action = "toggle-mode"
in_fullscreen = true
"#;

fn owned(text: &str) -> String {
    text.to_owned()
}

fn corners(s: &Session) -> Value {
    s.ipc().request("state")["state"]["corners"].clone()
}

fn fired(s: &Session) -> u64 {
    corners(s)["fired"].as_u64().unwrap_or(0)
}

/// Moves the pointer and lets limen and metator take it in.
fn pointer(s: &mut Session, x: f64, y: f64) {
    s.debug(&format!("pointer {x} {y}"));
    s.settle();
}

/// Waits until `fired` reaches `n`, or says how far it got.
fn wait_fired(s: &mut Session, n: u64, what: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let now = fired(s);
        if now >= n {
            assert_eq!(now, n, "{what}: more corners ran than expected");
            return;
        }
        if std::time::Instant::now() > deadline {
            s.fail(&format!("{what}: {now} corners ran, waiting for {n}: {}", corners(s)));
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Waits well past every delay and checks that nothing more ran.
fn still(s: &mut Session, n: u64, what: &str) {
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let now = fired(s);
    if now != n {
        s.fail(&format!("{what}: {now} corners ran, expected {n}: {}", corners(s)));
    }
}

#[test]
fn hot_corners_run_once_per_entry_and_not_across_monitors() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!("skipping the end-to-end test against limen: {why}"));
            return;
        }
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            env: &[],
            name: "corners",
            limen_args: &[],
            config: CONFIG,
            scenes: None,
            files: &[],
            outputs: Some(TWO),
        },
    );
    pointer(&mut s, 800.0, 500.0);
    let c = corners(&s);
    assert_eq!(c["available"], true, "limen has pointer_regions: {c}");
    let rects: Vec<(String, String, Value)> = c["regions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["output"].as_str().unwrap().to_owned(),
                r["corner"].as_str().unwrap().to_owned(),
                r["rect"].clone(),
            )
        })
        .collect();
    // HEADLESS-1: top-left, its inner top-right (a column at x = 1919),
    // bottom-left; HEADLESS-2: its top-left and bottom-left are inner, and
    // those entries take none.
    assert_eq!(
        rects,
        [
            (owned("HEADLESS-1"), owned("top-left"), serde_json::json!([0, 0, 3, 3])),
            (
                owned("HEADLESS-1"),
                owned("top-right"),
                serde_json::json!([1919, 0, 1, 3])
            ),
            (
                owned("HEADLESS-1"),
                owned("bottom-left"),
                serde_json::json!([0, 1077, 3, 3])
            ),
        ],
        "{c}"
    );

    // Into the top-left corner (pushed past it: limen keeps the pointer in
    // the layout): runs once, after the delay.
    pointer(&mut s, -50.0, -50.0);
    wait_fired(&mut s, 1, "the top-left corner");
    assert_eq!(corners(&s)["last"]["corner"], "top-left");
    // toggle-mode: scrolling, then tiling.
    assert_eq!(s.ipc().request("state")["state"]["mode"], "tiling");
    // Resting and moving inside it: nothing more.
    pointer(&mut s, 1.0, 2.0);
    still(&mut s, 1, "resting in the corner");
    // Out and back: once more.
    pointer(&mut s, 400.0, 300.0);
    pointer(&mut s, 0.0, 0.0);
    wait_fired(&mut s, 2, "the top-left corner again");
    assert_eq!(s.ipc().request("state")["state"]["mode"], "stacking");

    // Across to the other monitor along the top, at the speed of a quick
    // hand (a step of 30 px every few milliseconds) and slowly (5 px a
    // step, the pointer in HEADLESS-1's last column for one step): nothing.
    pointer(&mut s, 1500.0, 1.0);
    // Each way passes x = 1919 (HEADLESS-1's last column) on one step.
    for (step, start) in [(30.0, 1799.0), (5.0, 1804.0)] {
        let mut x = start;
        while x <= 2100.0 {
            s.debug(&format!("pointer {x} 1"));
            std::thread::sleep(Duration::from_millis(4));
            x += step;
        }
        s.debug("pointer 1500 1");
    }
    still(&mut s, 2, "crossing between the monitors");

    // Stopped on HEADLESS-1's last column, under its top edge: the inner
    // top-right corner runs.
    pointer(&mut s, 1919.5, 0.0);
    wait_fired(&mut s, 3, "the inner top-right corner");
    assert_eq!(corners(&s)["last"]["corner"], "top-right");
    // HEADLESS-2's top-left (no entry takes inner corners there): nothing.
    pointer(&mut s, 1920.5, 0.0);
    still(&mut s, 3, "HEADLESS-2's inner top-left");

    // A button held on the way in (a drag): nothing, also once let go.
    pointer(&mut s, 400.0, 300.0);
    s.debug(&format!("button {BTN_LEFT} press"));
    pointer(&mut s, 0.0, 0.0);
    still(&mut s, 3, "a button held in the corner");
    s.debug(&format!("button {BTN_LEFT} release"));
    still(&mut s, 3, "the button let go in the corner");
    pointer(&mut s, 400.0, 300.0);

    // A fullscreen window on HEADLESS-1: its top-left corner does nothing;
    // its bottom-left corner (in_fullscreen = true) runs.
    s.open_window("game", "00ff00");
    s.ipc().request("action toggle-fullscreen");
    s.wait_for("the game fullscreen", |st| {
        super::rect(st, "game") == [0, 0, 1920, 1080]
    });
    let before = fired(&s);
    pointer(&mut s, 0.0, 0.0);
    still(&mut s, before, "a corner over the fullscreen game");
    pointer(&mut s, 400.0, 300.0);
    pointer(&mut s, 0.0, 1079.0);
    wait_fired(&mut s, before + 1, "the in_fullscreen corner");
    assert_eq!(corners(&s)["last"]["corner"], "bottom-left");

    // The socket's trigger, as the tests and scripts use it.
    let reply = s.ipc().request("corner trigger HEADLESS-1 top-left");
    assert_eq!(reply["fired"], false, "the game still covers HEADLESS-1: {reply}");
    s.ipc().request("action toggle-fullscreen");
    s.settle();
    let reply = s.ipc().request("corner trigger HEADLESS-1 top-left");
    assert_eq!(reply["fired"], true, "{reply}");
}
