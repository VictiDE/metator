//! What the second round of window management added, against the fake
//! compositor: layouts per workspace and their state on the shell's socket.

use serde_json::Value;
use victi_config::MetatorConfig;

use super::features::{Ipc, socket_path};
use super::*;

const SHIFT: u32 = 1;

/// Runs an action from the shell's socket in the next update.
fn action(h: &mut Harness, ipc: &mut Ipc, line: &str) -> Vec<Req> {
    let dirty = h.fake.dirty_requests;
    let reply = ipc.request(&format!("action {line}"));
    assert_eq!(reply["ok"], true, "{line}: {reply}");
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    h.update()
}

fn workspace(state: &Value) -> &Value {
    &state["outputs"][0]["workspaces"][0]
}

#[test]
fn layouts_are_chosen_per_workspace_and_told_to_the_shell() {
    let path = socket_path("layouts");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| o.ipc_socket = Some(socket));
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    let mut ipc = Ipc::connect(&path);
    let state = ipc.request("state")["state"].clone();
    assert_eq!(state["layout"], "columns");
    assert_eq!(
        state["layouts"],
        serde_json::json!(["columns", "master-stack", "monocle", "grid", "spiral", "dwindle"])
    );
    assert_eq!(workspace(&state)["layout"], "columns");
    assert_eq!(workspace(&state)["layout_state"]["count"], 2);
    let mut events = Ipc::connect(&path);
    events.request("subscribe");
    events.read();

    // Monocle: the focused window covers the usable area, the other is
    // hidden; the bar learns which of how many is shown.
    let log = action(&mut h, &mut ipc, "set-layout monocle");
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    assert_eq!(position(&log, "w2"), Some((8, 48)));
    assert!(log.contains(&Req::Propose(s("w2"), 1904, 1024)));
    let state = ipc.request("state")["state"].clone();
    assert_eq!(state["layout"], "monocle");
    let ws = workspace(&state);
    assert_eq!(ws["layout"], "monocle");
    assert_eq!(ws["layout_state"]["index"], 2);
    assert_eq!(ws["layout_state"]["count"], 2);
    let event = events.read();
    assert_eq!(event["event"], "workspaces", "{event}");
    let event = events.read();
    assert_eq!(
        (&event["event"], &event["layout"]),
        (&Value::from("mode"), &Value::from("monocle"))
    );

    // Focus moves to the other window, which is shown instead.
    let log = action(&mut h, &mut ipc, "focus-left");
    assert!(
        log.contains(&Req::Show(s("w1"))) && log.contains(&Req::Hide(s("w2"))),
        "{log:#?}"
    );
    assert!(log.contains(&Req::Focus(s("w1"))));

    // Super+Shift+Space: the next layout (grid), every window shown again.
    h.press(KEY_SPACE, SUPER | SHIFT);
    let log = h.update();
    assert!(log.contains(&Req::Show(s("w2"))), "{log:#?}");
    assert_eq!(position(&log, "w2"), Some((964, 48)));
    assert_eq!(ipc.request("state")["state"]["layout"], "grid");

    // Master and stack with a ratio the shell sees.
    action(&mut h, &mut ipc, "set-layout master-stack");
    let log = action(&mut h, &mut ipc, "grow-column");
    assert!(
        log.iter().any(|r| matches!(r, Req::Propose(n, 1235, _) if n == "w1")),
        "{log:#?}"
    );
    let state = ipc.request("state")["state"].clone();
    assert_eq!(workspace(&state)["layout_state"]["ratio"], 0.65);
    assert_eq!(workspace(&state)["layout_state"]["masters"], 1);
    assert_eq!(workspace(&state)["layout_state"]["orientation"], "left");
    assert_eq!(ipc.request("action set-layout nope")["ok"], false);
    assert_eq!(h.finish(), Exit::Finished);
}
