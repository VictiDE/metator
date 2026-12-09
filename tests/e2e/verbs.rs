//! The strip's verbs under limen, run through metator's socket: a floating
//! window reached from the keyboard (`focus-floating`, `focus-tiling`,
//! `switch-focus-floating-tiling`), which `focus-left` and the like never
//! reach in tiling mode; and the view going back after a quick window.

use serde_json::Value;

use super::{Session, binaries, rect, window};

fn focused(st: &Value, name: &str) -> bool {
    window(st, name).is_some_and(|w| w["focused"] == true)
}

#[test]
fn a_floating_window_is_reached_from_the_keyboard() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!("skipping the end-to-end test of the strip's verbs: {why}"));
            return;
        }
    };
    let mut s = Session::start(&bin, "verbs");
    s.open_window("t1", "4060c8");
    s.open_window("t2", "40c860");
    // A rule of the e2e configuration floats `dialog*`.
    s.open_window("dialog1", "c86040");
    let mut ipc = s.ipc();
    s.wait_for("the floating window focused", |st| focused(st, "dialog1"));

    ipc.request("action focus-tiling");
    s.wait_for("the tiled window focused", |st| focused(st, "t2"));
    // From a tiled window, the keys that move focus stay in the strip.
    for action in ["focus-right", "focus-up", "focus-down"] {
        ipc.request(&format!("action {action}"));
    }
    let st = s.settle();
    assert!(focused(&st, "t2"), "{st}");

    ipc.request("action focus-floating");
    s.wait_for("the floating window focused again", |st| focused(st, "dialog1"));
    ipc.request("action switch-focus-floating-tiling");
    s.wait_for("back to the tiled one", |st| focused(st, "t2"));
    ipc.request("action switch-focus-floating-tiling");
    let st = s.wait_for("and to the floating one", |st| focused(st, "dialog1"));
    assert_eq!(ipc.request("state")["state"]["focus"]["app_id"], "dialog1", "{st}");
}

#[test]
fn the_view_goes_back_after_a_quick_window() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!("skipping the end-to-end test of the strip's verbs: {why}"));
            return;
        }
    };
    let mut s = Session::start(&bin, "goback");
    for name in ["q1", "q2", "q3"] {
        s.open_window(name, "4060c8");
    }
    let mut ipc = s.ipc();
    // The view on q1 and q2, q2 focused.
    ipc.request("action focus-column-first");
    s.wait_for("q1 focused at the left", |st| {
        focused(st, "q1") && rect(st, "q1")[0] == 8
    });
    ipc.request("action focus-right");
    let before = s.wait_for("q2 focused at the right", |st| {
        focused(st, "q2") && rect(st, "q1")[0] == 8
    });
    // A window opens right of q2 (the view follows it) and closes again.
    s.open_window("quick", "c8c840");
    s.wait_for("the view on the quick window", |st| {
        focused(st, "quick") && rect(st, "quick")[0] == 644
    });
    s.close_stub("quick");
    let after = s.wait_for("q2 focused with the view back", |st| {
        focused(st, "q2") && rect(st, "q1")[0] == 8
    });
    assert_eq!(rect(&after, "q2"), rect(&before, "q2"), "{after}");
}
