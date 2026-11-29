//! The features beyond the first milestone, against the fake compositor:
//! the shell's socket, pointer moves and resizes, maximize and fullscreen,
//! dialogs, window rules, focus follows mouse, outputs known by connector.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use limen_protocols::window_management::server::limen_layer_v1::Layer;
use limen_protocols::window_management::server::limen_window_v1::Edges;
use metator::policy::ExtraConfig;
use serde_json::Value;
use victi_config::{MetatorConfig, Mode};

use super::*;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const KEY_RIGHT: u32 = 0xff53;
const CTRL: u32 = 4;
const MAXIMIZED: u32 = 1;
const FULLSCREEN: u32 = 2;
const RESIZING: u32 = 4;

fn stacking() -> MetatorConfig {
    MetatorConfig {
        mode: Mode::Stacking,
        ..MetatorConfig::default()
    }
}

/// A socket path short enough for every platform's limit.
fn socket_path(name: &str) -> PathBuf {
    PathBuf::from(format!("/tmp/metator-test-{}-{name}.sock", std::process::id()))
}

/// One connection to metator's socket.
struct Ipc {
    reader: BufReader<UnixStream>,
}

impl Ipc {
    fn connect(path: &Path) -> Ipc {
        let stream = UnixStream::connect(path).expect("metator's socket answers");
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        Ipc {
            reader: BufReader::new(stream),
        }
    }

    fn send(&mut self, line: &str) {
        writeln!(self.reader.get_mut(), "{line}").unwrap();
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).expect("a line from metator");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line:?}"))
    }

    fn request(&mut self, line: &str) -> Value {
        self.send(line);
        self.read()
    }
}

fn add_window_as(h: &mut Harness, name: &str, app_id: &str) -> LimenWindowV1 {
    let window = h.add_window(name);
    window.app_id(Some(app_id.into()));
    window
}

#[test]
fn the_shell_reads_state_follows_events_and_runs_actions() {
    let path = socket_path("ipc");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| o.ipc_socket = Some(socket));
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.update();

    let mut ipc = Ipc::connect(&path);
    let reply = ipc.request("state");
    assert_eq!(reply["ok"], true, "{reply}");
    let state = &reply["state"];
    assert_eq!(state["version"], 1);
    assert_eq!(state["mode"], "tiling");
    assert_eq!(state["layout"], "columns");
    let output = &state["outputs"][0];
    assert_eq!(output["name"], "wl_output-30");
    assert_eq!(output["focused"], true);
    assert_eq!(output["rect"], serde_json::json!([0, 0, 1920, 1080]));
    assert_eq!(output["usable_area"], serde_json::json!([0, 40, 1920, 1040]));
    let workspaces = output["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 2, "{workspaces:?}");
    assert_eq!(workspaces[0]["index"], 1);
    assert_eq!(workspaces[0]["active"], true);
    assert_eq!(workspaces[0]["occupied"], true);
    assert_eq!(workspaces[0]["focused"], true);
    assert_eq!(workspaces[0]["windows"], 2);
    assert_eq!(workspaces[0]["urgent"], false);
    assert_eq!(workspaces[1]["occupied"], false);
    assert_eq!(state["focus"]["window"], "w2");
    assert_eq!(state["focus"]["app_id"], "foot");
    assert_eq!(state["focus"]["title"], "w2 - foot");
    assert_eq!(state["focus"]["workspace"], 1);

    assert_eq!(ipc.request("version")["version"], 1);

    // The same through `metator msg`.
    let msg = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_metator"))
            .arg("msg")
            .arg("--socket")
            .arg(&path)
            .args(args)
            .output()
            .expect("running metator msg")
    };
    let out = msg(&["state"]);
    assert!(out.status.success(), "{out:?}");
    let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(printed["state"]["focus"]["window"], "w2");
    let out = msg(&["action", "no-such-thing"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown action"), "{out:?}");
    let bad = ipc.request("action no-such-thing");
    assert_eq!(bad["ok"], false);
    assert!(bad["error"].as_str().unwrap().contains("no-such-thing"), "{bad}");
    assert_eq!(ipc.request("bogus")["ok"], false);
    assert_eq!(ipc.request("action focus-workspace x")["ok"], false);

    let mut events = Ipc::connect(&path);
    assert_eq!(events.request("subscribe")["ok"], true);
    let first = events.read();
    assert_eq!(first["event"], "state");
    assert_eq!(first["state"]["focus"]["window"], "w2");

    // An action asks for an update and is applied in it.
    let dirty = h.fake.dirty_requests;
    assert_eq!(ipc.request("action toggle-mode")["ok"], true);
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), 0)), "{log:#?}");
    let mode = events.read();
    assert_eq!(mode["event"], "mode", "{mode}");
    assert_eq!(mode["mode"], "stacking");

    // The empty workspace: the windows are hidden, focus goes.
    assert_eq!(ipc.request("action focus-workspace 2")["ok"], true);
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty + 1);
    let log = h.update();
    assert!(
        log.contains(&Req::Hide(s("w1"))) && log.contains(&Req::ClearFocus),
        "{log:#?}"
    );
    let workspaces = events.read();
    assert_eq!(workspaces["event"], "workspaces", "{workspaces}");
    assert_eq!(workspaces["outputs"][0]["workspaces"][1]["active"], true);
    let focus = events.read();
    assert_eq!(focus["event"], "focus");
    assert_eq!(focus["focus"], Value::Null);

    // Window titles reach the shell.
    h.window("w1").title(Some("renamed".into()));
    assert_eq!(ipc.request("action focus-workspace 1")["ok"], true);
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty + 2);
    h.update();
    events.read();
    let focus = events.read();
    assert_eq!(focus["focus"]["window"], "w2");
    assert_eq!(ipc.request("action focus-left")["ok"], true);
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty + 3);
    h.update();
    assert_eq!(ipc.request("state")["state"]["focus"]["title"], "renamed");

    assert_eq!(h.finish(), Exit::Finished);
    assert!(!path.exists(), "the socket is removed on exit");
}

#[test]
fn super_drag_moves_and_resizes_a_free_window() {
    let mut h = Harness::new();
    h.connect(stacking(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.resize("w1", 800, 600);
    let log = h.update();
    // Pointer bindings on the seat: Super + left and right button.
    assert!(log.contains(&Req::PointerEnable(BTN_LEFT, SUPER)), "{log:#?}");
    assert!(log.contains(&Req::PointerEnable(BTN_RIGHT, SUPER)));
    // Centred in the usable area below the bar.
    assert_eq!(position(&log, "w1"), Some((560, 260)));

    // Super + left drag: the window follows the pointer exactly.
    h.pointer_at(600.0, 300.0);
    h.press_button(BTN_LEFT, SUPER);
    let log = h.update();
    assert!(
        log.contains(&Req::StartPointerOp) && log.contains(&Req::BeginDirect(s("w1"))),
        "{log:#?}"
    );
    assert_eq!(position(&log, "w1"), None);
    h.direct_started("w1", 560.0, 260.0);
    h.drag(100.0, -50.0);
    let log = h.update();
    assert_eq!(log, [Req::DirectPosition(s("w1"), 660.0, 210.0), Req::UpdateFinish]);
    h.drag(140.0, -60.0);
    let log = h.update();
    assert_eq!(log, [Req::DirectPosition(s("w1"), 700.0, 200.0), Req::UpdateFinish]);
    // Released: it lands where it was dropped.
    h.release(900.0, 0.0, Some((BTN_LEFT, SUPER)));
    let log = h.update();
    assert!(log.contains(&Req::EndDirect(s("w1"), 0.0, 0.0)), "{log:#?}");
    assert!(log.contains(&Req::EndPointerOp));
    assert_eq!(position(&log, "w1"), Some((700, 200)));
    assert!(h.fake.direct.is_empty() && !h.fake.pointer_op);

    // Super + right drag near the bottom-right corner: that corner moves.
    h.pointer_at(1450.0, 750.0);
    h.press_button(BTN_RIGHT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::StartPointerOp));
    assert!(log.contains(&Req::States(s("w1"), RESIZING)), "{log:#?}");
    h.drag(-100.0, 50.0);
    let log = h.update();
    assert!(log.contains(&Req::Propose(s("w1"), 700, 650)), "{log:#?}");
    h.resize("w1", 700, 650);
    let log = h.update();
    assert!(log.contains(&Req::DirectPosition(s("w1"), 700.0, 200.0)), "{log:#?}");
    h.release(0.0, 0.0, Some((BTN_RIGHT, SUPER)));
    let log = h.update();
    assert!(
        log.contains(&Req::States(s("w1"), 0)) && log.contains(&Req::EndPointerOp),
        "{log:#?}"
    );
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_window_asks_to_be_moved_and_resized() {
    let mut h = Harness::new();
    h.connect(stacking(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.resize("w1", 800, 600);
    h.update();

    // Its title bar: the same as Super + drag.
    h.pointer_at(700.0, 270.0);
    h.window("w1").move_requested(&h.seat());
    let log = h.update();
    assert!(
        log.contains(&Req::StartPointerOp) && log.contains(&Req::BeginDirect(s("w1"))),
        "{log:#?}"
    );
    h.drag(-60.0, 0.0);
    h.update();
    h.release(0.0, 0.0, None);
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((500, 260)));

    // Its left edge: the right edge stays where it is, also when the
    // client takes the size a little later.
    h.window("w1").resize_requested(&h.seat(), Edges::Left);
    let log = h.update();
    assert!(log.contains(&Req::BeginDirect(s("w1"))));
    h.direct_started("w1", 500.0, 260.0);
    h.drag(-100.0, 0.0);
    let log = h.update();
    assert!(log.contains(&Req::Propose(s("w1"), 900, 600)), "{log:#?}");
    assert!(log.contains(&Req::DirectPosition(s("w1"), 500.0, 260.0)));
    h.resize("w1", 900, 600);
    let log = h.update();
    assert_eq!(log, [Req::DirectPosition(s("w1"), 400.0, 260.0), Req::UpdateFinish]);
    h.release(0.0, 0.0, None);
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((400, 260)));
    assert!(log.contains(&Req::EndDirect(s("w1"), 0.0, 0.0)));
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_tiled_window_is_dragged_to_another_column() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.resize("w1", 948, 1024);
    h.resize("w2", 948, 1024);
    h.update();

    h.pointer_at(1400.0, 500.0);
    h.press_button(BTN_LEFT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::BeginDirect(s("w2"))), "{log:#?}");
    h.direct_started("w2", 964.0, 48.0);
    // Over the left edge of the first column: a new column before it.
    h.drag(-1300.0, 0.0);
    let log = h.update();
    assert_eq!(log, [Req::DirectPosition(s("w2"), -336.0, 48.0), Req::UpdateFinish]);
    h.release(-800.0, 0.0, Some((BTN_LEFT, SUPER)));
    let log = h.update();
    // It flies into its new slot with the pointer's velocity; w1 moves over.
    assert!(log.contains(&Req::EndDirect(s("w2"), -800.0, 0.0)), "{log:#?}");
    assert_eq!(position(&log, "w2"), Some((8, 48)));
    assert_eq!(position(&log, "w1"), Some((964, 48)));
    assert!(log.contains(&Req::EndPointerOp));

    // Super + right drag on w2's right edge widens its column.
    h.pointer_at(900.0, 500.0);
    h.press_button(BTN_RIGHT, SUPER);
    h.update();
    h.drag(192.0, 0.0);
    let log = h.update();
    // 0.6 of the width: 1139 wide, and w1 moves right of it.
    assert!(log.contains(&Req::Propose(s("w2"), 1139, 1024)), "{log:#?}");
    assert_eq!(position(&log, "w1"), Some((1155, 48)));
    h.release(0.0, 0.0, Some((BTN_RIGHT, SUPER)));
    let log = h.update();
    assert!(log.contains(&Req::EndPointerOp) && !log.iter().any(|r| matches!(r, Req::EndDirect(..))));
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn maximize_and_fullscreen_cover_the_screen_and_come_back() {
    let mut h = Harness::new();
    h.connect(stacking(), None);
    let output = h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_seat();
    h.add_layer("bar", &output, Layer::Top);
    h.add_layer("wallpaper", &output, Layer::Background);
    h.add_window("w1");
    h.resize("w1", 800, 600);
    h.update();

    h.window("w1").maximize_requested();
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((0, 40)));
    assert!(log.contains(&Req::Propose(s("w1"), 1920, 1040)));
    assert!(log.contains(&Req::States(s("w1"), MAXIMIZED)));
    h.resize("w1", 1920, 1040);
    h.update();
    h.window("w1").unmaximize_requested();
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((560, 260)), "the size and place it had");
    assert!(log.contains(&Req::Propose(s("w1"), 800, 600)));
    assert!(log.contains(&Req::States(s("w1"), 0)));

    // Fullscreen: the whole output, the bar hidden (not the wallpaper).
    h.window("w1").fullscreen_requested(None);
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((0, 0)));
    assert!(log.contains(&Req::Propose(s("w1"), 1920, 1080)));
    assert!(log.contains(&Req::States(s("w1"), FULLSCREEN)));
    assert!(log.contains(&Req::LayerHide(s("bar"))));
    assert!(!log.contains(&Req::LayerHide(s("wallpaper"))));
    h.window("w1").exit_fullscreen_requested();
    let log = h.update();
    assert!(log.contains(&Req::LayerShow(s("bar"))));
    assert_eq!(position(&log, "w1"), Some((560, 260)));

    // Dragging a maximized window out of its state.
    h.window("w1").maximize_requested();
    h.update();
    h.resize("w1", 1920, 1040);
    h.update();
    h.pointer_at(960.0, 60.0);
    h.press_button(BTN_LEFT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), 0)), "{log:#?}");
    assert!(log.contains(&Req::Propose(s("w1"), 800, 600)));
    // Its own size under the pointer, at the same place across.
    assert!(log.contains(&Req::DirectPosition(s("w1"), 560.0, 40.0)), "{log:#?}");
    assert_eq!(position(&log, "w1"), Some((560, 40)));
    h.release(0.0, 0.0, Some((BTN_LEFT, SUPER)));
    let log = h.update();
    assert!(log.contains(&Req::EndDirect(s("w1"), 0.0, 0.0)));
    assert_eq!(position(&log, "w1"), None, "it stays where it was dropped");
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn dialogs_and_fixed_size_windows_float_centred() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    let parent = h.add_window("w1");
    h.resize("w1", 948, 1024);
    h.update();

    let dialog = h.add_window("d1");
    dialog.parent(Some(&parent));
    let log = h.update();
    assert!(log.contains(&Req::States(s("d1"), 0)), "not tiled: {log:#?}");
    assert!(log.contains(&Req::Propose(s("d1"), 0, 0)), "it picks its own size");
    assert!(log.contains(&Req::Focus(s("d1"))));
    assert_eq!(position(&log, "w1"), None, "the parent keeps its column");
    h.resize("d1", 400, 300);
    let log = h.update();
    // Centred over the parent (8, 48, 948 × 1024).
    assert_eq!(position(&log, "d1"), Some((282, 410)));

    // Closed: focus goes back to the parent.
    h.close("d1");
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w1"))), "{log:#?}");

    // A window that cannot be resized floats centred on its output.
    let fixed = h.add_window("f1");
    fixed.size_hints(500, 400, 500, 400);
    let log = h.update();
    assert!(log.contains(&Req::States(s("f1"), 0)));
    assert!(log.contains(&Req::Propose(s("f1"), 500, 400)));
    assert_eq!(position(&log, "f1"), Some((710, 360)));
    // Floating windows stay above the tiled ones: a new tiled window (a
    // new node starts on top) goes below it.
    h.add_window("w2");
    let log = h.update();
    assert!(
        index(&log, &Req::PlaceTop(s("w2"))) < index(&log, &Req::PlaceTop(s("f1"))),
        "{log:#?}"
    );
    assert_eq!(h.finish(), Exit::Finished);
}

const RULES: &str = r#"
[[rules]]
app-id = "calc*"
floating = true
size = [400, 600]
opacity = 0.75

[[rules]]
app-id = "/^music$/"
workspace = 2
focus = false
"#;

#[test]
fn window_rules_apply_when_a_window_opens() {
    let extra: ExtraConfig =
        victi_config::load_str(Path::new("metator-extra.toml"), RULES).expect("the rules are valid");
    let mut h = Harness::new();
    h.connect_with(MetatorConfig::default(), None, move |o| o.extra = extra);
    desktop(&mut h);
    h.add_window("w1");
    h.update();

    add_window_as(&mut h, "calc", "calculator");
    let log = h.update();
    assert!(log.contains(&Req::States(s("calc"), 0)), "floating: {log:#?}");
    assert!(log.contains(&Req::Propose(s("calc"), 400, 600)));
    assert_eq!(position(&log, "calc"), Some((760, 260)));
    assert!(log.contains(&Req::Opacity(s("calc"), 0.75)));
    assert!(log.contains(&Req::Focus(s("calc"))));

    // Opened on the second workspace, without focus and without showing it.
    add_window_as(&mut h, "music", "music");
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("music"))), "{log:#?}");
    assert!(!log.iter().any(|r| matches!(r, Req::Focus(_))));
    assert!(!log.iter().any(|r| matches!(r, Req::Opacity(..))));

    // An invalid rule is reported by the loader.
    let bad = victi_config::load_str::<ExtraConfig>(Path::new("x.toml"), "[[rules]]\napp-id = \"/(/\"\n");
    assert!(bad.is_err());
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn focus_follows_the_mouse_when_asked() {
    let extra: ExtraConfig =
        victi_config::load_str(Path::new("metator-extra.toml"), "[focus]\nfollows-mouse = true\n").unwrap();
    let mut h = Harness::new();
    h.connect_with(MetatorConfig::default(), None, move |o| o.extra = extra);
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    // The pointer position arrives with the next update, whatever starts it.
    h.pointer_at(400.0, 400.0);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w1"))), "{log:#?}");
    assert_eq!(position(&log, "w1"), None, "nothing moves");
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn outputs_are_known_by_connector_and_get_their_windows_back() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    let (dp, _) = h.add_wl_output("DP-1");
    let (hdmi, hdmi_global) = h.add_wl_output("HDMI-A-1");
    h.add_output(dp, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    let right = h.add_output(hdmi, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    h.add_seat();
    h.update();
    // metator asked each output its connector name, and an update to use it.
    h.pump_until("the wl_outputs", |f| f.wl_outputs.len() == 2 && f.dirty_requests >= 2);
    h.update();

    // A window on the right output.
    h.press(KEY_RIGHT, SUPER | CTRL);
    h.update();
    h.add_window("w1");
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((1928, 8)));

    // Unplugged: the window's workspace moves to DP-1 (not shown there).
    right.removed();
    h.handle.disable_global::<Fake>(hdmi_global);
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:#?}");

    // Plugged in again: a new global and a new output object, the same
    // connector. The window comes back once metator has its name.
    let (hdmi, _) = h.add_wl_output("HDMI-A-1");
    h.add_output(hdmi, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    let dirty = h.fake.dirty_requests;
    let log = h.update();
    assert!(!log.contains(&Req::Show(s("w1"))), "not before its name is known");
    h.pump_until("the new wl_output", |f| {
        f.wl_outputs.len() == 3 && f.dirty_requests > dirty
    });
    let log = h.update();
    assert!(log.contains(&Req::Show(s("w1"))), "{log:#?}");
    assert_eq!(position(&log, "w1"), Some((1928, 8)));
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_window_moves_to_another_output() {
    let path = socket_path("move");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(stacking(), None, move |o| o.ipc_socket = Some(socket));
    h.add_output(30, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    h.add_output(31, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    h.add_seat();
    h.add_window("w1");
    h.resize("w1", 800, 600);
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((560, 240)));

    let mut ipc = Ipc::connect(&path);
    assert_eq!(ipc.request("action move-window-to-output-right")["ok"], true);
    h.pump_until("update_dirty", |f| f.dirty_requests > 0);
    let log = h.update();
    // The same offset from the corner of the other output, kept inside it.
    assert_eq!(position(&log, "w1"), Some((2400, 240)));
    let state = ipc.request("state");
    assert_eq!(state["state"]["focus"]["output"], "wl_output-31");
    assert_eq!(state["state"]["outputs"][1]["focused"], true);
    assert_eq!(h.finish(), Exit::Finished);
}
