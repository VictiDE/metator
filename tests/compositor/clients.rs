//! What metator tells bars and taskbars through limen, and does for them,
//! against the fake compositor (`src/clients.rs`): the workspaces as
//! `limen_workspace_v1` (served as `ext-workspace-v1`), a bar's activate,
//! a taskbar's requests running the bindings' actions, the minimized state
//! for taskbars, each output's transform and modes in the state, struts on
//! the socket held by the connection, the frames' palette pushed.

use limen_protocols::window_management::server::limen_window_v1::TaskbarRequest;
use serde_json::Value;
use victi_config::MetatorConfig;

use super::features::{Ipc, socket_path};
use super::*;

const MINIMIZED: u32 = 128;
/// `limen_workspace_v1.state`.
const ACTIVE: u32 = 1;
const HIDDEN: u32 = 4;

/// metator on a fake limen that serves bars and taskbars, with the socket
/// at `path`, on the usual desktop (its output object given back).
fn with_clients(path: &std::path::Path) -> (Harness, LimenOutputV1) {
    let mut h = Harness::new();
    h.fake.clients = true;
    let socket = path.to_path_buf();
    h.connect_with(MetatorConfig::default(), None, move |o| o.ipc_socket = Some(socket));
    let output = h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_seat();
    h.update();
    (h, output)
}

/// Waits until metator asked for an update after `ask` (it reached the
/// main loop), then runs it.
fn after(h: &mut Harness, ask: impl FnOnce()) -> Vec<Req> {
    let dirty = h.fake.dirty_requests;
    ask();
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    h.update()
}

fn state(ipc: &mut Ipc) -> Value {
    ipc.request("state")["state"].clone()
}

/// The workspaces as bars see them: one object per workspace, named by its
/// index, the shown one active, the empty one at the end hidden while not
/// shown; a bar's activate shows its workspace; each object stays with its
/// workspace while indices change.
#[test]
fn bars_see_the_workspaces_and_show_one() {
    let path = socket_path("clients-ws");
    let (mut h, _) = with_clients(&path);
    assert_ne!(h.fake.features & 16, 0, "output_details was not enabled");
    assert_ne!(h.fake.features & 8, 0, "toplevel_management was not enabled");
    h.add_window("w1");
    h.update();
    let one = h.fake.workspace_named("1").clone();
    let two = h.fake.workspace_named("2").clone();
    assert_eq!(one.state, ACTIVE);
    assert_eq!(two.state, HIDDEN, "the empty one at the end is hidden");
    assert_eq!(one.coordinates, [0]);
    assert_eq!(two.coordinates, [1]);
    assert!(one.output.is_some());
    assert_eq!(one.id, "", "a dynamic workspace has no id across sessions");
    assert_eq!(one.capabilities & 1, 1, "activate");
    assert_eq!(two.capabilities & 8, 0, "the empty one at the end cannot be assigned");

    // A bar asks to show workspace 2.
    two.resource.as_ref().unwrap().activate_requested();
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:?}");
    let two_now = h.fake.workspaces[&two.resource.as_ref().unwrap().id().protocol_id()].clone();
    assert_eq!(two_now.state, ACTIVE, "shown now, not hidden");
    // A window there: a new empty one at the end, hidden; 2 keeps its object.
    h.add_window("w2");
    h.update();
    let three = h.fake.workspace_named("3");
    assert_eq!(three.state, HIDDEN);
    assert!(!h.fake.workspace_named("2").destroyed);
    assert_eq!(
        h.fake.workspace_named("2").resource.as_ref().unwrap().id(),
        two.resource.as_ref().unwrap().id()
    );
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    let _ = std::fs::remove_file(&path);
}

/// Fixed workspaces have ids that last across sessions and are never hidden.
#[test]
fn fixed_workspaces_have_lasting_ids() {
    let mut h = Harness::new();
    h.fake.clients = true;
    let config = MetatorConfig {
        fixed_workspaces: victi_config::FixedWorkspacesConfig { count: 4 },
        ..MetatorConfig::default()
    };
    h.connect(config, None);
    desktop(&mut h);
    h.update();
    let names: Vec<String> = h.fake.live_workspaces().iter().map(|w| w.name.clone()).collect();
    assert_eq!(names, ["1", "2", "3", "4"]);
    assert_eq!(h.fake.workspace_named("3").id, "number-3");
    assert_eq!(h.fake.workspace_named("4").state & HIDDEN, 0);
}

/// A taskbar's requests run what the bindings run: minimize hides the
/// window (and tells taskbars it is minimized), activate brings it back
/// and focuses it, maximize and close as the actions do.
#[test]
fn taskbar_requests_run_the_bindings_actions() {
    let path = socket_path("clients-tb");
    let (mut h, _) = with_clients(&path);
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    h.window("w1").taskbar_request(TaskbarRequest::Minimize, None);
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:?}");
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::States(w, st) if w == "w1" && st & MINIMIZED != 0)),
        "taskbars are told: {log:?}"
    );
    h.window("w1").taskbar_request(TaskbarRequest::Activate, None);
    let log = h.update();
    assert!(log.contains(&Req::Show(s("w1"))), "{log:?}");
    assert!(log.contains(&Req::Focus(s("w1"))), "{log:?}");
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::States(w, st) if w == "w1" && st & MINIMIZED == 0)),
        "{log:?}"
    );
    h.window("w2").taskbar_request(TaskbarRequest::Close, None);
    let log = h.update();
    assert!(log.contains(&Req::Close(s("w2"))), "{log:?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    let _ = std::fs::remove_file(&path);
}

/// What limen says of the outputs beyond their area reaches the state; a
/// window moves to a workspace by id without following; struts held by a
/// connection go with it; a palette pushed reaches the frames' facts.
#[test]
fn the_socket_has_output_details_moves_by_id_struts_and_a_palette() {
    let path = socket_path("clients-ipc");
    let (mut h, output) = with_clients(&path);
    h.between_updates();
    output.transform(1);
    let modes: Vec<u8> = [[1920, 1080, 60000, 1], [1280, 720, 59940, 0]]
        .iter()
        .flatten()
        .flat_map(|v: &i32| v.to_ne_bytes())
        .collect();
    output.modes(modes);
    output.mode(1920, 1080, 60000);
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    let mut ipc = Ipc::connect(&path);
    let st = state(&mut ipc);
    let out = &st["outputs"][0];
    assert_eq!(out["transform"], "90");
    assert_eq!(out["scale"], 1.0);
    assert_eq!(out["mode"]["width"], 1920);
    assert_eq!(out["mode"]["refresh"], 60.0);
    assert_eq!(out["mode"]["preferred"], true);
    assert_eq!(out["modes"].as_array().unwrap().len(), 2);
    assert_eq!(out["modes"][1]["refresh"], 59.94);

    // w2 (focused) to workspace 2 by id, not following.
    let ws2 = st["outputs"][0]["workspaces"][1]["id"].as_u64().unwrap();
    let log = after(&mut h, || {
        let reply = ipc.request(&format!("action move-window-to-workspace id:{ws2} --window w2"));
        assert_eq!(reply["ok"], true, "{reply}");
    });
    assert!(log.contains(&Req::Hide(s("w2"))), "{log:?}");
    assert!(log.contains(&Req::Focus(s("w1"))), "{log:?}");
    let st = state(&mut ipc);
    assert_eq!(st["outputs"][0]["workspaces"][0]["active"], true, "the view stayed");

    // Struts from a connection of their own, then that connection closes.
    let before = st["outputs"][0]["usable_area"].clone();
    {
        let mut holder = Ipc::connect(&path);
        after(&mut h, || {
            let reply = holder.request("set-struts frame * 40 0 0 20");
            assert_eq!(reply["ok"], true, "{reply}");
        });
        let st = state(&mut ipc);
        let area = &st["outputs"][0]["usable_area"];
        assert_eq!(area[0], before[0].as_i64().unwrap() + 40, "{area}");
        assert_eq!(area[2], before[2].as_i64().unwrap() - 40, "{area}");
        assert_eq!(area[3], before[3].as_i64().unwrap() - 20, "{area}");
        let dirty = h.fake.dirty_requests;
        drop(holder);
        h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    }
    h.update();
    let st = state(&mut ipc);
    assert_eq!(
        st["outputs"][0]["usable_area"], before,
        "the struts went with their connection"
    );

    let reply = ipc.request("set-palette border_active=#ff0000 nonsense=#000000");
    assert_eq!(reply["ok"], false, "{reply}");
    let reply = ipc.request("set-palette border_active=#ff0000");
    assert_eq!(reply["ok"], true, "{reply}");
    let reply = ipc.request("set-palette reset");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    let _ = std::fs::remove_file(&path);
}

/// Struts asked for by another process (victi-hypr's form) are held while
/// that process runs, also after its connection closed, and go when it
/// ends.
#[test]
fn struts_go_with_the_process_that_asked() {
    if std::process::Command::new("python3").arg("--version").output().is_err() {
        crate::skip::skipped(format_args!("python3 is not installed; skipping"));
        return;
    }
    let path = socket_path("clients-proc");
    let (mut h, _) = with_clients(&path);
    let mut ipc = Ipc::connect(&path);
    let before = state(&mut ipc)["outputs"][0]["usable_area"].clone();
    // Asks, closes its connection, waits for its stdin to close, ends.
    let script = format!(
        "import socket,sys\ns=socket.socket(socket.AF_UNIX)\ns.connect({:?})\n\
         s.sendall(b'action set-struts 0 0 30 0\\n')\nprint(s.recv(100).decode().strip(), flush=True)\n\
         s.close()\nsys.stdin.read()\n",
        path.to_str().unwrap()
    );
    let mut child = crate::children::die_with_test(
        std::process::Command::new("python3")
            .args(["-c", &script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped()),
    )
    .spawn()
    .unwrap();
    let dirty = h.fake.dirty_requests;
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stdout.as_mut().unwrap()), &mut line).unwrap();
    assert!(line.contains("\"ok\":true"), "{line}");
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    h.update();
    let area = state(&mut ipc)["outputs"][0]["usable_area"].clone();
    assert_eq!(area[3], before[3].as_i64().unwrap() - 30, "{area}");
    // Its connection is closed; it still runs: the struts stay.
    h.update();
    assert_eq!(state(&mut ipc)["outputs"][0]["usable_area"], area);
    // It ends: they go.
    let dirty = h.fake.dirty_requests;
    drop(child.stdin.take());
    child.wait().unwrap();
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    h.update();
    assert_eq!(state(&mut ipc)["outputs"][0]["usable_area"], before);
    let _ = std::fs::remove_file(&path);
}
