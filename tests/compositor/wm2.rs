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

fn stacking() -> MetatorConfig {
    MetatorConfig {
        mode: victi_config::Mode::Stacking,
        ..MetatorConfig::default()
    }
}

const BTN_LEFT: u32 = 0x110;

#[test]
fn a_window_dragged_to_the_edge_snaps_and_its_place_is_kept_for_its_app() {
    let file = std::env::temp_dir().join(format!("metator-test-{}-state.json", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let mut h = Harness::new();
    let path = file.clone();
    h.connect_with(stacking(), None, move |o| o.seam.state_file = Some(path));
    desktop(&mut h);
    h.add_window("w1");
    h.resize("w1", 800, 600);
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((560, 260)));

    // Super + drag to the left edge: the left half of the usable area.
    h.pointer_at(600.0, 300.0);
    h.press_button(BTN_LEFT, SUPER);
    h.update();
    h.direct_started("w1", 560.0, 260.0);
    h.drag(-598.0, 0.0);
    let log = h.update();
    assert!(
        log.contains(&Req::DirectPosition(s("w1"), -38.0, 260.0)),
        "it follows the pointer: {log:?}"
    );
    h.release(0.0, 0.0, Some((BTN_LEFT, SUPER)));
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((0, 40)));
    assert!(log.contains(&Req::Propose(s("w1"), 960, 1040)), "{log:?}");
    h.resize("w1", 960, 1040);
    h.update();

    // The keyboard takes it back (Super+Alt+Right).
    h.press(0xff53, SUPER | ALT);
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((560, 260)));
    assert!(log.contains(&Req::Propose(s("w1"), 800, 600)));
    h.resize("w1", 800, 600);
    h.update();

    // Closed: its size and place are written for the next one of the app.
    h.close("w1");
    h.update();
    let text = std::fs::read_to_string(&file).expect("the state file");
    let kept: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(kept["windows"]["foot"]["x"], 560, "{text}");
    assert_eq!(kept["windows"]["foot"]["y"], 220, "from the usable area's corner");
    assert_eq!(h.finish(), Exit::Finished);

    // A new metator reads it: a foot window opens there.
    let mut h = Harness::new();
    let path = file.clone();
    h.connect_with(stacking(), None, move |o| o.seam.state_file = Some(path));
    desktop(&mut h);
    h.add_window("w2");
    let log = h.update();
    assert_eq!(position(&log, "w2"), Some((560, 260)));
    assert!(log.contains(&Req::Propose(s("w2"), 800, 600)));
    assert_eq!(h.finish(), Exit::Finished);
    let _ = std::fs::remove_file(&file);
}

const ALT: u32 = 8;

#[test]
fn named_workspaces_back_and_forth_and_a_workspace_to_another_output() {
    use metator::model::NamedWorkspace;
    let path = socket_path("named");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| {
        o.ipc_socket = Some(socket);
        o.seam.workspaces = vec![NamedWorkspace {
            name: "web".into(),
            output: None,
            layout: Some(metator::layout::Kind::Monocle),
        }];
    });
    desktop(&mut h);
    h.add_output(31, (1920, 0, 1920, 1080), (1920, 0, 1920, 1080));
    h.add_window("w1");
    h.update();
    let mut ipc = Ipc::connect(&path);
    let state = ipc.request("state")["state"].clone();
    let ws = &state["outputs"][0]["workspaces"];
    // The named workspace is the first: shown when the output comes, so w1
    // opens there.
    assert_eq!(
        (&ws[0]["name"], &ws[0]["layout"]),
        (&Value::from("web"), &Value::from("monocle"))
    );
    assert_eq!(ws[0]["windows"], 1);
    assert_eq!(ws[1]["name"], Value::Null);

    // Away and back by name.
    let log = action(&mut h, &mut ipc, "focus-workspace 2");
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:?}");
    let log = action(&mut h, &mut ipc, "focus-workspace web");
    assert!(log.contains(&Req::Show(s("w1"))), "{log:?}");
    // Super+grave: back to where it was, and again.
    h.press(0x60, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:?}");
    h.press(0x60, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Show(s("w1"))), "{log:?}");

    // The shown workspace (w1's) to the output on the right.
    let log = action(&mut h, &mut ipc, "move-workspace-to-output-right");
    assert_eq!(position(&log, "w1"), Some((1928, 8)), "{log:?}");
    let state = ipc.request("state")["state"].clone();
    assert_eq!(state["focus"]["output"], state["outputs"][1]["name"]);
    assert_eq!(state["outputs"][1]["workspaces"][0]["windows"], 1);
    assert_eq!(
        ipc.request("action focus-workspace nowhere")["ok"],
        true,
        "a name is taken as is"
    );
    assert_eq!(h.finish(), Exit::Finished);
}
