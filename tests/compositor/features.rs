//! The features beyond the first milestone, against the fake compositor:
//! the shell's socket, pointer moves and resizes, maximize and fullscreen,
//! dialogs, window rules, focus follows mouse, outputs known by connector.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use limen_protocols::window_management::server::limen_layer_v1::Layer;
use limen_protocols::window_management::server::limen_window_v1::Edges;
use serde_json::Value;
use victi_config::{MetatorConfig, Mode};

use super::*;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const KEY_RIGHT: u32 = 0xff53;
const CTRL: u32 = 4;
const ALT: u32 = 8;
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
pub(super) fn socket_path(name: &str) -> PathBuf {
    PathBuf::from(format!("/tmp/metator-test-{}-{name}.sock", std::process::id()))
}

/// One connection to metator's socket.
pub(super) struct Ipc {
    reader: BufReader<UnixStream>,
}

impl Ipc {
    pub(super) fn connect(path: &Path) -> Ipc {
        let stream = UnixStream::connect(path).expect("metator's socket answers");
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        Ipc {
            reader: BufReader::new(stream),
        }
    }

    fn send(&mut self, line: &str) {
        writeln!(self.reader.get_mut(), "{line}").unwrap();
    }

    pub(super) fn read(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).expect("a line from metator");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line:?}"))
    }

    pub(super) fn request(&mut self, line: &str) -> Value {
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
    assert_eq!(state["mode"], "scrolling");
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
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unknown action"),
        "{out:?}"
    );
    let bad = ipc.request("action no-such-thing");
    assert_eq!(bad["ok"], false);
    assert!(bad["error"].as_str().unwrap().contains("no-such-thing"), "{bad}");
    assert_eq!(ipc.request("bogus")["ok"], false);
    assert_eq!(ipc.request("action focus-workspace 0")["ok"], false);

    let mut events = Ipc::connect(&path);
    assert_eq!(events.request("subscribe")["ok"], true);
    let first = events.read();
    assert_eq!(first["event"], "state");
    assert_eq!(first["state"]["focus"]["window"], "w2");

    // An action asks for an update and is applied in it.
    let dirty = h.fake.dirty_requests;
    assert_eq!(ipc.request("action set-mode stacking")["ok"], true);
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), 0)), "{log:#?}");
    let mode = events.read();
    assert_eq!(mode["event"], "mode", "{mode}");
    assert_eq!(mode["mode"], "stacking");
    // The windows are no longer tiled.
    let windows = events.read();
    assert_eq!(windows["event"], "windows", "{windows}");
    assert_eq!(windows["windows"][0]["tiled"], false);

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
    let windows = events.read();
    assert_eq!(windows["event"], "windows");
    assert_eq!(windows["windows"][0]["visible"], false, "hidden with their workspace");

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
    h.window("w1").move_requested(&h.seat(), 0.0, 0.0);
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
    h.window("w1").resize_requested(&h.seat(), Edges::Left, 0.0, 0.0);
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
    // A press alone leaves it maximized (a click is not a drag).
    assert!(!log.contains(&Req::States(s("w1"), 0)), "{log:#?}");
    h.drag(2.0, 2.0);
    let log = h.update();
    assert!(!log.contains(&Req::States(s("w1"), 0)), "under 4 px: {log:#?}");
    h.drag(0.0, 100.0);
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), 0)), "{log:#?}");
    assert!(log.contains(&Req::Propose(s("w1"), 800, 600)));
    // Its own size under the pointer, at the same place across, moved
    // as far as the pointer went.
    assert!(log.contains(&Req::DirectPosition(s("w1"), 560.0, 140.0)), "{log:#?}");
    assert_eq!(position(&log, "w1"), Some((560, 40)));
    h.release(0.0, 0.0, Some((BTN_LEFT, SUPER)));
    let log = h.update();
    assert!(log.contains(&Req::EndDirect(s("w1"), 0.0, 0.0)));
    assert_eq!(position(&log, "w1"), Some((560, 140)), "it lands where it was dropped");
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
app_id = "calc*"
floating = true
size = [400, 600]
opacity = 0.75

[[rules]]
app_id = "/^music$/"
workspace = 2
focus = false
"#;

#[test]
fn window_rules_apply_when_a_window_opens() {
    let config: MetatorConfig = victi_config::load_str(Path::new("metator.toml"), RULES).expect("the rules are valid");
    let mut h = Harness::new();
    h.connect(config, None);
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
    let bad =
        victi_config::load_str::<MetatorConfig>(Path::new("x.toml"), "[[rules]]\napp_id = \"/\"\ntitle = \"//\"\n");
    assert!(bad.is_err());
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn focus_follows_the_mouse_when_asked() {
    let config: MetatorConfig =
        victi_config::load_str(Path::new("metator.toml"), "[focus]\nfollows_mouse = true\n").unwrap();
    let mut h = Harness::new();
    h.connect(config, None);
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

/// Focus follows the mouse through limen's pointer tracking: switched on
/// with `[focus] follows_mouse` (off by default, and then never asked
/// for), so a change of the window under the pointer starts an update by
/// itself; the window under the pointer then takes focus, without being
/// raised or moved. A window that comes under a pointer that did not move
/// (the strip scrolled, a window closed) takes nothing. Switched off again
/// by a reload.
#[test]
fn focus_follows_the_mouse_through_pointer_tracking() {
    let tracking = |log: &[Req]| -> Vec<u32> {
        log.iter()
            .filter_map(|r| match r {
                Req::PointerTracking(m) => Some(*m),
                _ => None,
            })
            .collect()
    };
    // Off by default: never asked for.
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    let log = h.update();
    assert_eq!(tracking(&log), Vec::<u32>::new(), "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);

    let (tx, rx) = mpsc::channel();
    let on: MetatorConfig =
        victi_config::load_str(Path::new("metator.toml"), "[focus]\nfollows_mouse = true\n").unwrap();
    let mut h = Harness::new();
    h.connect(on, Some(rx));
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    let log = h.update();
    assert_eq!(tracking(&log), vec![1], "tracking windows: {log:#?}");
    let log = h.update();
    assert_eq!(tracking(&log), Vec::<u32>::new(), "asked once");
    // w2 has focus (the newest); the pointer moves onto w1 (the left
    // column): limen reports the window and where the pointer is.
    h.pointer_window(Some("w1"));
    h.pointer_at(400.0, 400.0);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w1"))), "{log:#?}");
    assert_eq!(position(&log, "w1"), None, "nothing moves");
    // Something else comes under the pointer while it rests: no focus.
    h.pointer_window(Some("w2"));
    let log = h.update();
    assert!(!log.iter().any(|r| matches!(r, Req::Focus(_))), "{log:#?}");
    // Off again: tracking is switched off and the pointer is followed no
    // more.
    tx.send(ConfigEvent::Updated(MetatorConfig::default())).unwrap();
    h.pump_until("update_dirty", |f| f.dirty_requests > 0);
    let log = h.update();
    assert_eq!(tracking(&log), vec![0], "{log:#?}");
    h.pointer_at(1400.0, 400.0);
    let log = h.update();
    assert!(!log.iter().any(|r| matches!(r, Req::Focus(_))), "{log:#?}");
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
    // limen tells the connector names with the outputs: no wl_output needs
    // binding for them.
    h.update();
    assert!(h.fake.wl_outputs.is_empty());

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
    // connector. The window comes back in the first update.
    let (hdmi, _) = h.add_wl_output("HDMI-A-1");
    h.add_output(hdmi, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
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

#[test]
fn the_new_actions_run_from_their_default_keys() {
    use metator::bindings::keys::mask::{CTRL as KCTRL, MOD4, SHIFT as KSHIFT};
    const KEY_M: u32 = 0x6d;
    const KEY_F: u32 = 0x66;
    const KEY_1: u32 = 0x31;
    const KEY_2: u32 = 0x32;
    let mut h = Harness::new();
    h.connect(stacking(), None);
    h.add_output(30, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    h.add_output(31, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    h.add_seat();
    h.add_window("w1");
    h.resize("w1", 800, 600);
    h.update();

    // Super+M: toggle-maximize.
    h.press(KEY_M, MOD4);
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), MAXIMIZED)), "{log:#?}");
    h.resize("w1", 1920, 1080);
    h.update();
    h.press(KEY_M, MOD4);
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), 0)), "{log:#?}");
    h.resize("w1", 800, 600);
    h.update();

    // Super+Shift+F: toggle-fullscreen.
    h.press(KEY_F, MOD4 | KSHIFT);
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), FULLSCREEN)), "{log:#?}");
    h.press(KEY_F, MOD4 | KSHIFT);
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), 0)), "{log:#?}");

    // Super+2 shows the empty second workspace, Super+1 comes back.
    h.press(KEY_2, MOD4);
    let log = h.update();
    assert!(
        log.contains(&Req::Hide(s("w1"))) && log.contains(&Req::ClearFocus),
        "{log:#?}"
    );
    h.press(KEY_1, MOD4);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w1"))), "{log:#?}");

    // Super+Ctrl+Shift+Right: move-window-to-output-right.
    h.press(0xff53, MOD4 | KCTRL | KSHIFT);
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((2400, 240)), "{log:#?}");
    // And back with Super+Ctrl+Shift+Left.
    h.press(0xff51, MOD4 | KCTRL | KSHIFT);
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((480, 240)), "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_bound_focus_workspace_goes_to_the_workspace_it_names() {
    let config: MetatorConfig = victi_config::load_str(
        Path::new("metator.toml"),
        "[[bindings]]\nchord = \"Alt+X\"\naction = \"focus-workspace\"\nworkspace = 2\n",
    )
    .unwrap();
    let mut h = Harness::new();
    h.connect(config, None);
    desktop(&mut h);
    h.add_window("w1");
    h.update();
    h.press(0x78, 8);
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn rules_pointer_bindings_and_focus_options_reload_live() {
    let (tx, rx) = mpsc::channel();
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), Some(rx));
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    assert!(
        h.fake.pointer_binding(BTN_LEFT, SUPER).is_some(),
        "the default pointer bindings"
    );

    // Nothing follows the pointer yet.
    h.pointer_at(400.0, 400.0);
    let log = h.update();
    assert!(!log.iter().any(|r| matches!(r, Req::Focus(_))), "{log:#?}");

    // New rules, a pointer binding on another modifier, focus follows mouse.
    let load = |source: &str| -> MetatorConfig { victi_config::load_str(Path::new("metator.toml"), source).unwrap() };
    let config = load(
        "[focus]\nfollows_mouse = true\n\
         [[pointer_bindings]]\nchord = \"Alt+MouseLeft\"\naction = \"move-window\"\n\
         [[rules]]\napp_id = \"calc*\"\nfloating = true\nsize = [400, 600]\n",
    );
    tx.send(ConfigEvent::Updated(config.clone())).unwrap();
    h.pump_until("update_dirty", |f| f.dirty_requests > 0);
    let log = h.update();
    assert!(
        h.fake.pointer_binding(BTN_LEFT, SUPER).is_none(),
        "the old binding is gone"
    );
    assert!(
        h.fake.pointer_binding(BTN_LEFT, ALT).is_some(),
        "Alt + left is registered"
    );
    assert!(!log.is_empty());

    // Focus follows the mouse now: with the next update the window under it
    // (w1) gets focus.
    h.pointer_at(400.0, 400.0);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w1"))), "{log:#?}");

    // The new rule applies to the next window.
    add_window_as(&mut h, "calc", "calculator");
    let log = h.update();
    assert!(log.contains(&Req::Propose(s("calc"), 400, 600)), "{log:#?}");

    // A configuration whose regular expression does not compile is not
    // applied (it asks for no update); what was in force stays.
    let mut broken = config.clone();
    broken.rules.push(victi_config::Rule {
        title: Some(victi_config::Pattern::Regex("(".into())),
        floating: Some(false),
        ..victi_config::Rule::default()
    });
    broken.pointer_bindings.clear();
    tx.send(ConfigEvent::Updated(broken)).unwrap();
    // A good change after it shows the broken one did not apply.
    let mut next = config;
    next.rules.clear();
    tx.send(ConfigEvent::Updated(next)).unwrap();
    let dirty = h.fake.dirty_requests;
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    h.update();
    assert!(
        h.fake.pointer_binding(BTN_LEFT, ALT).is_some(),
        "the broken configuration was skipped"
    );
    assert_eq!(
        h.fake.dirty_requests,
        dirty + 1,
        "only the good one asked for an update"
    );

    // The rule is gone in the last one: a new window is not floated.
    add_window_as(&mut h, "calc", "calculator2");
    let log = h.update();
    assert!(!log.contains(&Req::Propose(s("calc"), 400, 600)), "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

/// A workspace's strip is a group confined to its output's usable area:
/// its tiled windows are in it, scrolling moves the group alone, a window
/// that floats leaves it (in the same update, with its place on screen
/// kept), and a workspace moved to another output takes its group along.
#[test]
fn a_strip_is_a_group_confined_to_its_output() {
    const KEY_LEFT: u32 = 0xff51;
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    let (left, _) = h.add_wl_output("DP-1");
    let (right, _) = h.add_wl_output("HDMI-A-1");
    let dp = h.add_output(left, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_output(right, (1920, 0, 1920, 1080), (1920, 0, 1920, 1080));
    h.add_seat();
    let log = h.update();
    let dp = dp.id().protocol_id();
    // Each output's workspace has its group, confined to its usable area.
    let groups: Vec<String> = log
        .iter()
        .filter_map(|r| match r {
            Req::Group(g) => Some(g.clone()),
            _ => None,
        })
        .collect();
    assert!(groups.len() >= 2, "{log:#?}");
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::Confine(_, Some(o), true) if *o == dp)),
        "{log:#?}"
    );
    for n in ["w1", "w2", "w3"] {
        h.add_window(n);
        let log = h.update();
        assert!(
            log.iter().any(|r| matches!(r, Req::SetGroup(w, Some(_)) if w == n)),
            "{n} joins its strip: {log:#?}"
        );
        h.resize(n, 948, 1000);
        h.update();
    }
    let group = h.fake.member_of["w1"].clone();
    // Scrolling back to w1 moves the group and nothing else.
    h.press(KEY_LEFT, SUPER);
    h.update();
    h.press(KEY_LEFT, SUPER);
    let log = h.update();
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::GroupPosition(g, _, 0) if *g == group)),
        "{log:#?}"
    );
    for n in ["w1", "w2", "w3"] {
        assert_eq!(position(&log, n), None, "{n} keeps its place in the strip: {log:#?}");
    }
    assert_eq!(h.fake.drawn("w1").map(|p| p.0), Some(8), "w1 at the left edge");
    // w3 is past the left output's edge: drawn only as far as limen's
    // confinement lets it (nothing of it on the right output); hidden it is
    // not.
    let w3 = h.fake.drawn("w3").unwrap();
    assert!(w3.0 > 1900, "{w3:?}");
    assert!(!log.contains(&Req::Hide(s("w3"))));
    // Super+F, floating: w1 leaves the strip in the same update, for its
    // workspace's free windows' group (which a switch of workspace moves).
    h.press(0x66, SUPER);
    let log = h.update();
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::SetGroup(w, Some(g)) if w == "w1" && *g != group)),
        "{log:#?}"
    );
    assert_ne!(h.fake.member_of.get("w1"), Some(&group));
    assert_eq!(h.finish(), Exit::Finished);
}

/// The compositor's primary output (`limen_output_v1.primary`): the session
/// starts there (the first window opens on it, not on the first output
/// announced), and the shell's socket says which it is.
#[test]
fn the_session_starts_on_the_primary_output() {
    let path = socket_path("primary");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| o.ipc_socket = Some(socket));
    let (left, _) = h.add_wl_output("DP-1");
    let (right, _) = h.add_wl_output("HDMI-A-1");
    let first = h.add_output(left, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    let second = h.add_output(right, (1920, 0, 1920, 1080), (1920, 0, 1920, 1080));
    first.primary(0);
    second.primary(1);
    h.add_seat();
    h.update();
    h.add_window("w1");
    let log = h.update();
    let at = position(&log, "w1").expect("w1 is placed");
    assert!(at.0 >= 1920, "w1 opens on the primary output: {at:?}");
    let mut ipc = Ipc::connect(&path);
    let state = ipc.request("state");
    let primary: Vec<_> = state["state"]["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["primary"] == true)
        .map(|o| o["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(primary, ["HDMI-A-1"], "{state}");
    assert_eq!(h.finish(), Exit::Finished);
    let _ = std::fs::remove_file(&path);
}

/// The output the pointer is on (`outputs[].pointer`), from the position
/// limen sends before an update (a key binding's press comes in one), with
/// the focus following clicks only: the shell opens what a key summons
/// there. Subscribers hear it when the pointer crosses to another output,
/// not when it moves on one.
#[test]
fn the_shell_sees_the_output_the_pointer_is_on() {
    let path = socket_path("pointer");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| o.ipc_socket = Some(socket));
    let (left, _) = h.add_wl_output("DP-1");
    let (right, _) = h.add_wl_output("HDMI-A-1");
    h.add_output(left, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    h.add_output(right, (1920, 0, 1920, 1080), (1920, 0, 1920, 1080));
    h.add_seat();
    h.update();
    h.add_window("w1");
    h.update();
    let pointer_on = |state: &Value| -> Vec<String> {
        state["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| o["pointer"] == true)
            .map(|o| o["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut ipc = Ipc::connect(&path);
    let state = ipc.request("state");
    assert!(pointer_on(&state["state"]).is_empty(), "not said yet: {state}");

    h.pointer_at(100.0, 100.0);
    h.update();
    let state = ipc.request("state");
    assert_eq!(pointer_on(&state["state"]), ["DP-1"], "{state}");

    let mut events = Ipc::connect(&path);
    events.request("subscribe");
    events.read(); // the whole state
    h.pointer_at(2400.0, 500.0);
    h.update();
    let event = events.read();
    assert_eq!(event["event"], "workspaces", "{event}");
    assert_eq!(pointer_on(&event), ["HDMI-A-1"], "{event}");
    let focused: Vec<_> = event["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["focused"] == true)
        .map(|o| o["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(focused, ["DP-1"], "the focus stays with its window: {event}");

    // Moving on the same output says nothing.
    h.pointer_at(2600.0, 700.0);
    h.update();
    events
        .reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let mut line = String::new();
    assert!(
        events.reader.read_line(&mut line).is_err(),
        "no event for a move on one output: {line}"
    );
    assert_eq!(h.finish(), Exit::Finished);
    let _ = std::fs::remove_file(&path);
}

/// A program a key starts may ask for the state at once (`victi-shell msg
/// launcher toggle` asks where the pointer is, to open the launcher there):
/// it is started once the state of that key's update is published, so it
/// finds the pointer of that update, not of the one before.
#[test]
fn a_program_a_key_starts_finds_the_state_of_that_keys_update() {
    let path = socket_path("spawned");
    let mut h = Harness::new();
    let socket = path.clone();
    let asked = path.clone();
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen_by_program = seen.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| {
        o.ipc_socket = Some(socket);
        o.spawn = Box::new(move |_, _| {
            let state = Ipc::connect(&asked).request("state");
            seen_by_program.lock().unwrap().push(state);
        });
    });
    let (left, _) = h.add_wl_output("DP-1");
    let (right, _) = h.add_wl_output("HDMI-A-1");
    h.add_output(left, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    h.add_output(right, (1920, 0, 1920, 1080), (1920, 0, 1920, 1080));
    h.add_seat();
    h.update();
    h.add_window("w1");
    h.pointer_at(100.0, 100.0);
    h.update();
    // Super+Return (the terminal) pressed with the pointer on the other output.
    h.pointer_at(2400.0, 500.0);
    h.press(KEY_RETURN, SUPER);
    h.update();
    let state = seen.lock().unwrap().pop().expect("the program was started");
    let pointer_on: Vec<_> = state["state"]["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["pointer"] == true)
        .map(|o| o["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(pointer_on, ["HDMI-A-1"], "{state}");
    assert_eq!(h.finish(), Exit::Finished);
    let _ = std::fs::remove_file(&path);
}

/// The keyboard's layouts reach the shell (state and a `keyboard` event),
/// and `switch-layout next|N` from the socket switches it.
#[test]
fn the_shell_sees_and_switches_the_keyboard_layout() {
    let path = socket_path("layout");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| o.ipc_socket = Some(socket));
    desktop(&mut h);
    let seat = h.seat();
    seat.keyboard_layouts(2);
    seat.keyboard_layout_name(0, "English (US)".into());
    seat.keyboard_layout_name(1, "Russian".into());
    seat.keyboard_layout(0);
    h.update();
    let mut ipc = Ipc::connect(&path);
    let state = ipc.request("state");
    assert_eq!(
        state["state"]["keyboard"]["layouts"],
        serde_json::json!(["English (US)", "Russian"])
    );
    assert_eq!(state["state"]["keyboard"]["layout"], 0);
    assert_eq!(state["state"]["keyboard"]["name"], "English (US)");
    let mut events = Ipc::connect(&path);
    events.request("subscribe");
    events.read(); // the whole state

    let dirty = h.fake.dirty_requests;
    assert_eq!(ipc.request("action switch-layout next")["ok"], true);
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    let log = h.update();
    assert!(log.contains(&Req::KeyboardLayout(1)), "{log:#?}");
    // limen says it changed (and starts an update): the shell hears it.
    h.seat().keyboard_layout(1);
    h.update();
    let event = events.read();
    assert_eq!(event["event"], "keyboard", "{event}");
    assert_eq!(event["keyboard"]["name"], "Russian");
    let dirty = h.fake.dirty_requests;
    assert_eq!(ipc.request("action switch-layout 0")["ok"], true);
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    let log = h.update();
    assert!(log.contains(&Req::KeyboardLayout(0)), "{log:#?}");
    assert_eq!(ipc.request("action switch-layout sideways")["ok"], false);
    assert_eq!(ipc.request("action switch-layout 1 2")["ok"], false);
    assert_eq!(h.finish(), Exit::Finished);
    let _ = std::fs::remove_file(&path);
}

/// `switch-layout` bound to keys in `metator.toml`: the next layout (round
/// to the first after the last), or one by number, in the same update.
#[test]
fn a_binding_switches_the_keyboard_layout() {
    use metator::bindings::keys::mask::MOD4;
    const KEY_SPACE: u32 = 0x20;
    const KEY_1: u32 = 0x31;
    let config = victi_config::load_str::<MetatorConfig>(
        Path::new("metator.toml"),
        "[[bindings]]\nchord = \"Super+Space\"\naction = \"switch-layout\"\n\n\
         [[bindings]]\nchord = \"Super+1\"\naction = \"switch-layout\"\nkeyboard_layout = 1\n",
    )
    .unwrap();
    let mut h = Harness::new();
    h.connect(config, None);
    desktop(&mut h);
    let seat = h.seat();
    seat.keyboard_layouts(3);
    for (i, name) in ["English (US)", "German", "Russian"].into_iter().enumerate() {
        seat.keyboard_layout_name(i as u32, name.into());
    }
    seat.keyboard_layout(2);
    h.update();

    h.press(KEY_SPACE, MOD4);
    let log = h.update();
    assert!(
        log.contains(&Req::KeyboardLayout(0)),
        "after the last, the first: {log:#?}"
    );
    h.seat().keyboard_layout(0);
    h.update();
    h.press(KEY_SPACE, MOD4);
    let log = h.update();
    assert!(log.contains(&Req::KeyboardLayout(1)), "{log:#?}");
    h.press(KEY_1, MOD4);
    let log = h.update();
    assert!(log.contains(&Req::KeyboardLayout(1)), "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

/// Found in a soak run: a window that answers late. Maximized and back
/// before it answered, it commits the maximized size after metator has
/// proposed its own size again, then its own size. Before, metator took
/// the late answer for the window's choice and proposed it back, then the
/// other, for minutes; now neither commit is proposed back, and the
/// shell's socket counts what a window's commits alone made metator
/// propose (never more than `settle::LIMIT`).
#[test]
fn a_late_answer_is_not_proposed_back() {
    let path = socket_path("settle");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(stacking(), None, move |o| o.ipc_socket = Some(socket));
    h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_seat();
    h.add_window("w1");
    h.resize("w1", 800, 600);
    h.update();
    h.update();
    h.window("w1").maximize_requested();
    let log = h.update();
    assert!(log.contains(&Req::Propose(s("w1"), 1920, 1040)), "{log:#?}");
    h.window("w1").unmaximize_requested();
    let log = h.update();
    assert!(log.contains(&Req::Propose(s("w1"), 800, 600)), "{log:#?}");
    h.resize("w1", 1920, 1040);
    let log = h.update();
    assert!(
        !log.iter().any(|r| matches!(r, Req::Propose(..))),
        "the late answer: {log:#?}"
    );
    h.resize("w1", 800, 600);
    let log = h.update();
    assert!(!log.iter().any(|r| matches!(r, Req::Propose(..))), "{log:#?}");
    let mut ipc = Ipc::connect(&path);
    let settling = &ipc.request("state")["state"]["settling"];
    assert_eq!(settling["limit"], metator::settle::LIMIT, "{settling}");
    assert_eq!(settling["windows"], serde_json::json!({}), "{settling}");

    // Sizes of its own, one after another with nothing else changing:
    // followed `LIMIT` times, then drawn as they come.
    for i in 1..=5 {
        h.resize("w1", 800 + 10 * i, 600);
        let log = h.update();
        let proposed = log.iter().any(|r| matches!(r, Req::Propose(..)));
        assert_eq!(proposed, i <= metator::settle::LIMIT as i32, "commit {i}: {log:#?}");
    }
    let settling = &ipc.request("state")["state"]["settling"];
    assert_eq!(settling["windows"]["w1"], metator::settle::LIMIT, "{settling}");
    assert_eq!(h.finish(), Exit::Finished);
}

/// `[focus] warp_pointer`: a key binding that moves the focus sends the
/// pointer to the newly focused window with the same update, after the
/// focus; off (the default), never.
#[test]
fn a_key_binding_takes_the_pointer_along_with_the_focus() {
    const KEY_LEFT: u32 = 0xff51;
    const SUPER: u32 = 64;
    let warps = |log: &[Req]| -> Vec<(f64, f64)> {
        log.iter()
            .filter_map(|r| match r {
                Req::Warp(x, y) => Some((*x, *y)),
                _ => None,
            })
            .collect()
    };
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    h.press(KEY_LEFT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w1"))), "{log:#?}");
    assert!(warps(&log).is_empty(), "off by default: {log:#?}");
    assert_eq!(h.finish(), Exit::Finished);

    let on: MetatorConfig =
        victi_config::load_str(Path::new("metator.toml"), "[focus]\nwarp_pointer = true\n").unwrap();
    let mut h = Harness::new();
    h.connect(on, None);
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    h.press(KEY_LEFT, SUPER);
    let log = h.update();
    let focus = log.iter().position(|r| r == &Req::Focus(s("w1"))).expect("w1 focused");
    let warp = log.iter().position(|r| matches!(r, Req::Warp(..))).expect("a warp");
    assert!(focus < warp, "after the focus: {log:#?}");
    let [(x, y)] = warps(&log)[..] else {
        panic!("one warp: {log:#?}");
    };
    // w1 is the left half of the usable area (40 to 1080, gaps of 8).
    assert!((0.0..960.0).contains(&x), "{x}");
    assert!((y - 560.0).abs() < 1.0, "{y}");
    // The focus does not move (nothing further left): no warp.
    h.press(KEY_LEFT, SUPER);
    let log = h.update();
    assert!(warps(&log).is_empty(), "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

/// Wheel chords: made as wheel bindings (step and modifiers), a step runs
/// the action, and a step of the same binding within its cooldown (150 ms
/// by default) runs nothing; another binding (the wheel turned back) has
/// its own.
#[test]
fn wheel_chords_step_with_a_cooldown_per_binding() {
    const SUPER: u32 = 64;
    let config: MetatorConfig = victi_config::load_str(
        Path::new("metator.toml"),
        "[[bindings]]\nchord = \"Super+WheelScrollDown\"\naction = \"focus-right\"\n\n\
         [[bindings]]\nchord = \"Super+WheelUp\"\naction = \"focus-left\"\n",
    )
    .unwrap();
    let mut h = Harness::new();
    h.connect(config, None);
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.add_window("w3");
    let log = h.update();
    assert!(log.contains(&Req::NewWheelBinding(1, SUPER)), "{log:#?}");
    assert!(log.contains(&Req::NewWheelBinding(0, SUPER)), "{log:#?}");
    assert!(
        log.contains(&Req::PointerEnable(fake::WHEEL_BUTTON + 1, SUPER)),
        "{log:#?}"
    );
    // w3, the newest, has the focus: up is one to the left.
    h.wheel(0, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w2"))), "one step left: {log:#?}");
    // At once again: within the binding's cooldown, nothing.
    h.wheel(0, SUPER);
    let log = h.update();
    assert!(!log.contains(&Req::Focus(s("w1"))), "{log:#?}");
    // Turned back at once: another binding, its own cooldown.
    h.wheel(1, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w3"))), "back right: {log:#?}");
    std::thread::sleep(std::time::Duration::from_millis(200));
    h.wheel(0, SUPER);
    let log = h.update();
    assert!(
        log.contains(&Req::Focus(s("w2"))),
        "left again after the cooldown: {log:#?}"
    );
    assert_eq!(h.finish(), Exit::Finished);
}
