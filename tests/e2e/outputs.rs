//! Several outputs of real limen (headless, `--outputs`): workspaces per
//! output, moving windows and focus between outputs, fullscreen on its own
//! output, a monitor unplugged (its windows move over) and plugged in
//! again (they come back, by connector name, or by make, model and serial
//! number on another connector), and windows dragged across outputs in
//! tiling and stacking mode.

use serde_json::Value;

use super::{BTN_LEFT, Binaries, CONFIG, Session, Setup, binaries, rect, window};

/// HEADLESS-1 at 0,0 (1280 × 720), HEADLESS-2 right of it at scale 1.5
/// (1280 × 720 logical), with a serial number so it can be recognised on
/// another connector.
const TWO: &str = "1280x720,1920x1080@1.5:make=Acme:model=Wide:serial=A1";

fn start(bin: &Binaries, name: &str, outputs: &str, config: &str) -> Session {
    Session::start_with(
        bin,
        Setup {
            env: &[],
            name,
            limen_args: &[],
            config,
            scenes: None,
            files: &[],
            outputs: Some(outputs),
        },
    )
}

/// Whether a window's box lies wholly in an output's area.
fn inside(state: &Value, app_id: &str, area: [i64; 4]) -> bool {
    let [x, y, w, h] = rect(state, app_id);
    x >= area[0] && y >= area[1] && x + w <= area[0] + area[2] && y + h <= area[1] + area[3]
}

fn visible(state: &Value, app_id: &str) -> bool {
    window(state, app_id).is_some_and(|w| w["visible"] == true)
}

const LEFT: [i64; 4] = [0, 0, 1280, 720];
const RIGHT: [i64; 4] = [1280, 0, 1280, 720];

/// metator's view of the outputs: name → (windows on the shown workspace,
/// number of workspaces, focused).
fn metator_outputs(s: &Session) -> Vec<(String, u64, usize, bool)> {
    let state = s.ipc().request("state")["state"].clone();
    state["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| {
            let workspaces = o["workspaces"].as_array().unwrap();
            let shown = workspaces
                .iter()
                .find(|w| w["active"] == true)
                .and_then(|w| w["windows"].as_u64())
                .unwrap_or(0);
            (
                o["name"].as_str().unwrap_or_default().to_string(),
                shown,
                workspaces.len(),
                o["focused"] == true,
            )
        })
        .collect()
}

/// Waits until metator's view of the outputs satisfies `ready` (actions
/// from the socket take effect with metator's next update).
fn wait_outputs(
    s: &mut Session,
    what: &str,
    ready: impl Fn(&[(String, u64, usize, bool)]) -> bool,
) -> Vec<(String, u64, usize, bool)> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        s.settle();
        let outputs = metator_outputs(s);
        if ready(&outputs) {
            return outputs;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}: {outputs:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn windows_and_workspaces_live_on_their_outputs() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            eprintln!("skipping the end-to-end test against limen: {why}");
            return;
        }
    };
    let mut s = start(&bin, "outputs", TWO, CONFIG);
    let st = s.settle();
    assert_eq!(st["outputs"].as_array().unwrap().len(), 2);
    let mut ipc = s.ipc();

    // New windows open on the focused output.
    s.open_window("a", "ff0000");
    let st = s.settle();
    assert!(inside(&st, "a", LEFT), "{:?}", rect(&st, "a"));
    ipc.request("action focus-output-right");
    wait_outputs(&mut s, "HEADLESS-2 focused", |o| o[1].3);
    s.open_window("b", "0000ff");
    let st = s.settle();
    assert!(inside(&st, "b", RIGHT), "{:?}", rect(&st, "b"));
    let outputs = metator_outputs(&s);
    assert_eq!(outputs[0].0, "HEADLESS-1");
    assert_eq!(outputs[1].0, "HEADLESS-2");
    assert_eq!((outputs[0].1, outputs[1].1), (1, 1));
    assert!(outputs[1].3, "HEADLESS-2 has the focus");

    // Each output shows its own workspace.
    ipc.request("action focus-workspace 2 HEADLESS-2");
    let st = s.wait_for("b hidden", |st| !visible(st, "b"));
    assert!(visible(&st, "a"), "HEADLESS-1's workspace stays shown");
    ipc.request("action focus-workspace 1 HEADLESS-2");
    s.wait_for("b back", |st| visible(st, "b"));

    // The focused window to the output on the left and back.
    ipc.request("action focus-output HEADLESS-2");
    ipc.request("action move-window-to-output-left");
    let st = s.wait_for("b on HEADLESS-1", |st| inside(st, "b", LEFT));
    assert!(window(&st, "b").unwrap()["focused"] == true, "focus follows");
    assert!(inside(&st, "a", LEFT));
    ipc.request("action move-window-to-output-right");
    s.wait_for("b on HEADLESS-2", |st| inside(st, "b", RIGHT));

    // Fullscreen covers HEADLESS-2 only.
    ipc.request("action toggle-fullscreen");
    let st = s.wait_for("b fullscreen", |st| rect(st, "b") == RIGHT);
    assert!(inside(&st, "a", LEFT));
    ipc.request("action toggle-fullscreen");
    s.wait_for("b back", |st| inside(st, "b", RIGHT) && rect(st, "b") != RIGHT);

    // Unplugged: b's workspace moves to HEADLESS-1, b with it.
    s.debug("output-remove HEADLESS-2");
    let st = s.wait_for("HEADLESS-2 gone", |st| st["outputs"].as_array().unwrap().len() == 1);
    assert!(window(&st, "b").is_some(), "b is still there");
    // b's workspace came along (not shown).
    wait_outputs(&mut s, "b's workspace on HEADLESS-1", |o| o.len() == 1 && o[0].2 >= 3);
    // Plugged in again: b goes back, shown.
    s.debug("output-add 1920x1080@1.5:name=HEADLESS-2:make=Acme:model=Wide:serial=A1");
    let st = s.wait_for("b back on HEADLESS-2", |st| visible(st, "b") && inside(st, "b", RIGHT));
    assert!(inside(&st, "a", LEFT));

    // The same monitor on another connector: recognised by make, model and
    // serial number.
    s.debug("output-remove HEADLESS-2");
    s.wait_for("HEADLESS-2 gone", |st| st["outputs"].as_array().unwrap().len() == 1);
    s.debug("output-add 1920x1080@1.5:name=DP-7:make=Acme:model=Wide:serial=A1");
    s.wait_for("b on DP-7", |st| visible(st, "b") && inside(st, "b", RIGHT));
    // Another monitor on that connector does not take b.
    s.debug("output-remove DP-7");
    s.wait_for("DP-7 gone", |st| st["outputs"].as_array().unwrap().len() == 1);
    s.debug("output-add 1920x1080@1.5:name=DP-7:make=Acme:model=Wide:serial=B2");
    let st = s.wait_for("the other monitor", |st| st["outputs"].as_array().unwrap().len() == 2);
    assert!(
        !(visible(&st, "b") && inside(&st, "b", RIGHT)),
        "another monitor took b's workspace"
    );
}

/// Three outputs of different sizes and scales: focus walks across them;
/// a window dragged with Super + left from one output to another lands on
/// the output under the pointer, in tiling mode in a slot of that output's
/// layout, in stacking mode exactly where it was dropped.
#[test]
fn windows_are_dragged_across_outputs() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            eprintln!("skipping the end-to-end test against limen: {why}");
            return;
        }
    };
    let mut s = start(&bin, "outputs-drag", "1280x720,1920x1080@1.5,800x600", CONFIG);
    let st = s.settle();
    let third = [2560, 0, 800, 600];
    assert_eq!(
        st["outputs"][2]["rect"],
        serde_json::json!(third),
        "HEADLESS-3 right of HEADLESS-2"
    );
    let mut ipc = s.ipc();
    s.open_window("a", "ff0000");
    s.open_window("b", "00ff00");
    ipc.request("action focus-output-right");
    ipc.request("action focus-output-right");
    wait_outputs(&mut s, "HEADLESS-3 focused", |o| o[2].3);
    s.open_window("c", "0000ff");
    let st = s.settle();
    assert!(inside(&st, "c", third), "{:?}", rect(&st, "c"));
    ipc.request("action focus-output-left");
    wait_outputs(&mut s, "HEADLESS-2 focused", |o| o[1].3);

    // Tiling: a from HEADLESS-1 onto HEADLESS-2.
    let [x, y, w, h] = rect(&st, "a");
    let from = ((x + w / 2) as f64, (y + h / 2) as f64);
    let st = s.super_drag(BTN_LEFT, from, (1900.0, 360.0));
    assert!(
        inside(&st, "a", RIGHT),
        "a did not land on HEADLESS-2: {:?}",
        rect(&st, "a")
    );
    assert!(inside(&st, "b", LEFT));
    wait_outputs(&mut s, "a on HEADLESS-2", |o| (o[0].1, o[1].1, o[2].1) == (1, 1, 1));

    // Stacking: b from HEADLESS-1 onto HEADLESS-3, exactly where dropped.
    ipc.request("action set-mode stacking");
    s.settle();
    let st = s.settle();
    let [x, y, w, h] = rect(&st, "b");
    let from = ((x + w / 2) as f64, (y + h / 2) as f64);
    let to = (2900.0, 300.0);
    let st = s.super_drag(BTN_LEFT, from, to);
    let moved = rect(&st, "b");
    assert_eq!(
        [moved[0], moved[1]],
        [x + (to.0 - from.0) as i64, y + (to.1 - from.1) as i64],
        "b did not land where it was dropped"
    );
    wait_outputs(&mut s, "b on HEADLESS-3's workspace", |o| o[2].1 == 2);
}
