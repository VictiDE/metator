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
    h.connect_with(stacking(), None, move |o| {
        o.config.stacking.state_file = path.to_string_lossy().into_owned()
    });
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
    h.connect_with(stacking(), None, move |o| {
        o.config.stacking.state_file = path.to_string_lossy().into_owned()
    });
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
    use victi_config::WorkspaceConfig;
    let path = socket_path("named");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| {
        o.ipc_socket = Some(socket);
        o.config.workspaces = vec![WorkspaceConfig {
            name: "web".into(),
            output: None,
            layout: Some(victi_config::LayoutKind::Monocle),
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
    // opens there. Its layout is its tiling layout: scrolling mode shows
    // columns there too, tiling mode monocle.
    assert_eq!(
        (&ws[0]["name"], &ws[0]["layout"]),
        (&Value::from("web"), &Value::from("columns"))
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

fn from_toml(source: &str) -> MetatorConfig {
    victi_config::load_str(std::path::Path::new("metator.toml"), source).expect("valid configuration")
}

#[test]
fn layouts_workspaces_and_rules_come_from_the_configuration() {
    let path = socket_path("configured");
    let mut h = Harness::new();
    let socket = path.clone();
    let config = from_toml(
        "[layout]\ndefault = \"monocle\"\ncycle = [\"monocle\", \"grid\", \"master-stack\"]\n\
         [layout.master_stack]\nratio = 0.7\nmasters = 1\norientation = \"top\"\n\
         [[workspaces]]\nname = \"web\"\nlayout = \"grid\"\n\
         [[rules]]\napp_id = \"foot\"\nalways_on_top = true\nall_workspaces = true\n",
    );
    h.connect_with(config, None, move |o| o.ipc_socket = Some(socket));
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    let mut ipc = Ipc::connect(&path);
    let state = ipc.request("state")["state"].clone();
    let ws = &state["outputs"][0]["workspaces"];
    // The named workspace has its own layout.
    assert_eq!(
        (&ws[0]["name"], &ws[0]["layout"]),
        (&Value::from("web"), &Value::from("grid"))
    );
    // The rule's keys: on top and on every workspace.
    assert_eq!(state["windows"][0]["always_on_top"], true);
    assert_eq!(state["windows"][0]["all_workspaces"], true);

    // next-layout goes round the configured cycle: from grid to
    // master-stack, then back to monocle.
    h.press(KEY_SPACE, SUPER | SHIFT);
    h.update();
    let state = ipc.request("state")["state"].clone();
    assert_eq!(state["layout"], "master-stack");
    assert_eq!(workspace(&state)["layout_state"]["ratio"], 0.7);
    assert_eq!(workspace(&state)["layout_state"]["masters"], 1);
    assert_eq!(workspace(&state)["layout_state"]["orientation"], "top");
    h.press(KEY_SPACE, SUPER | SHIFT);
    h.update();
    assert_eq!(ipc.request("state")["state"]["layout"], "monocle");
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_changed_configuration_changes_layouts_and_named_workspaces_live() {
    let path = socket_path("configured-live");
    let (tx, rx): (Sender<ConfigEvent<MetatorConfig>>, _) = mpsc::channel();
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), Some(rx), move |o| o.ipc_socket = Some(socket));
    desktop(&mut h);
    h.add_window("w1");
    h.update();
    let mut ipc = Ipc::connect(&path);
    let ws = |ipc: &mut Ipc| ipc.request("state")["state"]["outputs"][0]["workspaces"].clone();
    assert_eq!(ws(&mut ipc).as_array().unwrap().len(), 2);

    // A name and a new default layout: the empty workspace at the end takes
    // the layout, the named one is made at the top.
    let dirty = h.fake.dirty_requests;
    tx.send(ConfigEvent::Updated(from_toml(
        "[layout]\ndefault = \"grid\"\ncycle = [\"grid\", \"columns\"]\n[[workspaces]]\nname = \"mail\"\nlayout = \"dwindle\"\n",
    )))
    .unwrap();
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    h.update();
    let list = ws(&mut ipc);
    assert_eq!(list[0]["name"], "mail");
    assert_eq!(list[0]["layout"], "dwindle");
    assert_eq!(list.as_array().unwrap().last().unwrap()["layout"], "grid");

    // The name goes from the file: the workspace is an ordinary one again.
    let dirty = h.fake.dirty_requests;
    tx.send(ConfigEvent::Updated(MetatorConfig::default())).unwrap();
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    h.update();
    let list = ws(&mut ipc);
    assert!(list.as_array().unwrap().iter().all(|w| w["name"].is_null()), "{list}");
    assert_eq!(h.finish(), Exit::Finished);
}
