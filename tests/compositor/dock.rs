//! What the shell's dock asks of metator over the socket, against the fake
//! compositor with the test stage: the overview of one program's windows
//! (`action overview --app ID`), which of metator's overlays are open
//! (`overlays`), and the actions on a window by its id.

use limen_protocols::window_management::server::limen_window_v1::LimenWindowV1;
use metator::chrome::stage::{Kind, Value};
use serde_json::{Value as Json, json};
use wayland_server::protocol::wl_compositor::WlCompositor;
use wayland_server::protocol::wl_seat::WlSeat;

use super::fake::{Fake, Req};
use super::features::{Ipc, socket_path};
use super::frames::Shared;
use super::{Harness, desktop, s};

const KEY_ESC: u32 = 1;
const KEY_ENTER: u32 = 28;
const KEY_RIGHT: u32 = 106;
/// `limen_window_v1` states.
const FULLSCREEN: u32 = 2;

/// The output's name as the socket says it (the fake has no `wl_output`).
const OUTPUT: &str = "wl_output-30";

impl Harness {
    /// metator with the test stage, a seat with a keyboard and the socket
    /// at `path`, on the usual desktop.
    fn with_dock(path: &std::path::Path) -> (Harness, Shared) {
        let mut h = Harness::new();
        h.handle.create_global::<Fake, WlCompositor, ()>(6, ());
        h.handle.create_global::<Fake, WlSeat, ()>(7, ());
        h.globals += 2;
        let shared = Shared::default();
        let socket = path.to_path_buf();
        h.connect_stage(shared.clone(), move |o| o.ipc_socket = Some(socket));
        desktop(&mut h);
        h.pump_until("metator to get a keyboard", |f| !f.keyboards.is_empty());
        (h, shared)
    }

    fn app_window(&mut self, name: &str, app_id: &str) -> LimenWindowV1 {
        let window = self.add_window(name);
        window.app_id(Some(app_id.into()));
        window
    }

    /// Sends an action that asks for an update, and runs it.
    fn act(&mut self, ipc: &mut Ipc, line: &str) -> (Json, Vec<Req>) {
        let dirty = self.fake.dirty_requests;
        let reply = ipc.request(line);
        assert_eq!(reply["ok"], true, "{line}: {reply}");
        self.pump_until("update_dirty", |f| f.dirty_requests > dirty);
        (reply, self.update())
    }

    /// A key on the surface that has the keyboard, and the update it asks
    /// for.
    fn key_on_overlay(&mut self, code: u32) -> Vec<Req> {
        let dirty = self.fake.dirty_requests;
        self.fake.keyboard_key(code, true);
        self.fake.keyboard_key(code, false);
        self.pump_until("update_dirty", |f| f.dirty_requests > dirty);
        let mut log = self.update();
        // The focus a pick asks for comes in the update after.
        log.extend(self.update());
        log
    }
}

/// The last value a scene got for a name.
fn last(stage: &Shared, name: &str) -> Option<Value> {
    stage
        .log
        .lock()
        .unwrap()
        .values
        .iter()
        .rev()
        .find(|(_, v)| v.name() == name)
        .map(|(_, v)| v.clone())
}

fn overviews(stage: &Shared) -> usize {
    stage.kinds().iter().filter(|k| **k == Kind::Overview).count()
}

/// The overlay's shell surface (the last one made) and its `wl_surface`.
fn overlay(log: &[Req]) -> (u32, u32) {
    log.iter()
        .rev()
        .find_map(|r| match r {
            Req::ShellSurface(n, surface) => Some((*n, *surface)),
            _ => None,
        })
        .expect("the overview's overlay")
}

fn scaled(log: &[Req], name: &str) -> bool {
    log.iter()
        .any(|r| matches!(r, Req::Scale(w, s) if w == name && *s < 1.0))
}

fn state(ipc: &mut Ipc) -> Json {
    ipc.request("state")["state"].clone()
}

fn shown_workspace(state: &Json) -> u64 {
    state["outputs"][0]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["active"] == true)
        .unwrap()["index"]
        .as_u64()
        .unwrap()
}

/// e1 and b1 on workspace 1, e2 on workspace 2 (e1 and e2 of the program
/// `ed`), workspace 1 shown with b1 focused.
fn three_windows(h: &mut Harness, ipc: &mut Ipc) {
    h.app_window("e1", "ed");
    h.add_window("b1");
    h.update();
    h.resize("e1", 944, 1020);
    h.resize("b1", 944, 1020);
    h.update();
    h.act(ipc, "action focus-workspace 2");
    h.app_window("e2", "ed");
    h.update();
    h.resize("e2", 944, 1020);
    h.update();
    h.act(ipc, "action focus-workspace 1");
    let st = state(ipc);
    assert_eq!(st["focus"]["window"], "b1", "{st}");
    assert_eq!(shown_workspace(&st), 1);
}

#[test]
fn the_overview_of_one_program_shows_its_windows_from_every_workspace() {
    let path = socket_path("dock-ov");
    let (mut h, stage) = Harness::with_dock(&path);
    let mut ipc = Ipc::connect(&path);
    three_windows(&mut h, &mut ipc);
    assert_eq!(state(&mut ipc)["overlays"]["overview"]["open"], false);

    let (reply, log) = h.act(&mut ipc, "action overview --app ed --name Editor");
    assert_eq!(
        reply,
        json!({"ok": true, "overview": "open", "output": OUTPUT, "windows": 2})
    );
    assert_eq!(overviews(&stage), 2, "backdrop and overlay");
    // Both of ed's windows on the grid, e2 shown from its hidden workspace;
    // b1, not ed's, hidden meanwhile.
    assert!(scaled(&log, "e1") && scaled(&log, "e2"), "{log:?}");
    assert!(log.contains(&Req::Show(s("e2"))), "{log:?}");
    assert!(log.contains(&Req::Hide(s("b1"))), "{log:?}");
    assert!(!scaled(&log, "b1"));
    assert_eq!(last(&stage, "ov.count"), Some(Value::fact("ov.count", 2)));
    assert_eq!(
        last(&stage, "ov.app_filter"),
        Some(Value::text("ov.app_filter", "Editor"))
    );
    assert_eq!(
        last(&stage, "ov.app_filtering"),
        Some(Value::fact("ov.app_filtering", true))
    );
    let st = state(&mut ipc);
    assert_eq!(
        st["overlays"]["overview"],
        json!({"open": true, "output": OUTPUT, "apps": ["ed"], "name": "Editor"})
    );
    assert_eq!(st["overlays"]["switcher"]["open"], false);
    assert_eq!(shown_workspace(&st), 1, "opening it switches nothing");

    // Escape leaves it as it was: workspace 1, b1 focused, e2 hidden.
    let (_, surface) = overlay(&log);
    h.fake.keyboard_enter(surface, 0);
    let log = h.key_on_overlay(KEY_ESC);
    assert!(log.contains(&Req::Hide(s("e2"))), "{log:?}");
    assert!(log.contains(&Req::Show(s("b1"))), "{log:?}");
    assert!(log.contains(&Req::Scale(s("e2"), 1.0)));
    assert!(log.iter().any(|r| *r == Req::Focus(s("b1"))), "{log:?}");
    let st = state(&mut ipc);
    assert_eq!(
        st["overlays"]["overview"],
        json!({"open": false, "output": null, "apps": [], "name": null})
    );
    assert_eq!(shown_workspace(&st), 1);
    assert_eq!(st["focus"]["window"], "b1");

    // Again, and Return on the second window (e2): its workspace is shown
    // and it has focus.
    let (_, log) = h.act(&mut ipc, "action overview --app ed");
    assert_eq!(
        last(&stage, "ov.app_filter"),
        Some(Value::text("ov.app_filter", "ed")),
        "named by its app id"
    );
    let (_, surface) = overlay(&log);
    h.fake.keyboard_enter(surface, 0);
    assert_eq!(last(&stage, "ov.sel"), Some(Value::fact("ov.sel", 0)));
    h.key_on_overlay(KEY_RIGHT);
    assert_eq!(last(&stage, "ov.sel"), Some(Value::fact("ov.sel", 1)));
    let log = h.key_on_overlay(KEY_ENTER);
    assert!(log.iter().any(|r| *r == Req::Focus(s("e2"))), "{log:?}");
    let st = state(&mut ipc);
    assert_eq!(shown_workspace(&st), 2);
    assert_eq!(st["focus"]["window"], "e2");
    assert_eq!(st["overlays"]["overview"]["open"], false);
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn the_overview_of_a_program_with_one_window_or_none() {
    let path = socket_path("dock-one");
    let (mut h, stage) = Harness::with_dock(&path);
    let mut ipc = Ipc::connect(&path);
    three_windows(&mut h, &mut ipc);
    h.act(&mut ipc, "action focus-workspace 2");

    // No window of it: nothing opens, and the reply says so.
    let reply = ipc.request("action overview --app no.such.App");
    assert_eq!(
        reply,
        json!({"ok": true, "overview": "none", "output": OUTPUT, "windows": 0})
    );
    h.update();
    assert_eq!(overviews(&stage), 0);
    // One: it is focused, wherever it is; no overview.
    let (reply, log) = h.act(&mut ipc, "action overview --app foot");
    assert_eq!(
        reply,
        json!({"ok": true, "overview": "focused", "output": OUTPUT, "windows": 1, "window": "b1"})
    );
    assert!(log.contains(&Req::Focus(s("b1"))), "{log:?}");
    assert_eq!(overviews(&stage), 0);
    assert_eq!(shown_workspace(&state(&mut ipc)), 1);
    // Several programs at once.
    let (reply, _) = h.act(&mut ipc, "action overview --app ed --app=foot");
    assert_eq!(reply["windows"], 3, "{reply}");
    assert_eq!(last(&stage, "ov.count"), Some(Value::fact("ov.count", 3)));
    assert_eq!(state(&mut ipc)["overlays"]["overview"]["apps"], json!(["ed", "foot"]));
    // Without programs: the overview of every workspace, as
    // toggle-overview; the program's overview gives way to it.
    let (reply, _) = h.act(&mut ipc, "action overview");
    assert_eq!(reply["windows"], 2, "{reply}");
    h.update();
    assert!(stage.kinds().contains(&Kind::Zoom), "{:?}", stage.kinds());
    let st = state(&mut ipc);
    assert_eq!(st["overlays"]["overview"]["open"], true, "{st}");
    assert_eq!(st["overlays"]["overview"]["apps"], json!([]), "{st}");
    // Wrong words and outputs are errors.
    assert_eq!(ipc.request("action overview --output DP-9")["ok"], false);
    assert_eq!(ipc.request("action overview --app")["ok"], false);
    assert_eq!(ipc.request("action overview ed")["ok"], false);
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn the_shell_sees_when_the_switcher_is_open() {
    let path = socket_path("dock-sw");
    let (mut h, _stage) = Harness::with_dock(&path);
    let mut ipc = Ipc::connect(&path);
    let mut events = Ipc::connect(&path);
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    assert_eq!(events.request("subscribe")["ok"], true);
    assert_eq!(
        events.read()["state"]["overlays"]["switcher"],
        json!({"open": false, "output": null})
    );
    h.press(0xff09, 8); // Alt+Tab
    h.update();
    let event = loop {
        let e = events.read();
        if e["event"] == "overlays" {
            break e;
        }
    };
    assert_eq!(event["overlays"]["switcher"], json!({"open": true, "output": OUTPUT}));
    assert_eq!(event["overlays"]["overview"]["open"], false);
    assert_eq!(event["overlays"]["menu"]["open"], false);
    // Opening the overview closes the switcher.
    h.act(&mut ipc, "action toggle-overview");
    let st = state(&mut ipc);
    assert_eq!(st["overlays"]["switcher"]["open"], false);
    assert_eq!(st["overlays"]["overview"]["open"], true);
    assert_eq!(st["overlays"]["overview"]["apps"], json!([]));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn the_dock_minimizes_and_brings_back_a_window_by_its_id() {
    let path = socket_path("dock-ids");
    let (mut h, _stage) = Harness::with_dock(&path);
    let mut ipc = Ipc::connect(&path);
    three_windows(&mut h, &mut ipc);
    let (_, log) = h.act(&mut ipc, "action minimize-window b1");
    assert!(log.contains(&Req::Hide(s("b1"))), "{log:?}");
    assert!(log.contains(&Req::Focus(s("e1"))), "{log:?}");
    let entry = |st: &Json, id: &str| {
        st["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["id"] == id)
            .unwrap()
            .clone()
    };
    let st = state(&mut ipc);
    assert_eq!(entry(&st, "b1")["minimized"], true);
    assert_eq!(entry(&st, "b1")["tiled"], false);
    // focus-window: back in the layout and focused.
    let (_, log) = h.act(&mut ipc, "action focus-window b1");
    assert!(log.contains(&Req::Show(s("b1"))), "{log:?}");
    assert!(log.contains(&Req::Focus(s("b1"))), "{log:?}");
    let st = state(&mut ipc);
    assert_eq!(entry(&st, "b1")["minimized"], false);
    assert!(entry(&st, "b1")["focused_at"].as_u64() > entry(&st, "e1")["focused_at"].as_u64());
    // A window on another workspace: it is shown.
    let (_, log) = h.act(&mut ipc, "action focus-window e2");
    assert!(
        log.contains(&Req::Show(s("e2"))) && log.contains(&Req::Focus(s("e2"))),
        "{log:?}"
    );
    assert_eq!(shown_workspace(&state(&mut ipc)), 2);
    // close-window ID asks that window.
    let (_, log) = h.act(&mut ipc, "action close-window e1");
    assert!(log.contains(&Req::Close(s("e1"))), "{log:?}");
    // An unknown id: nothing, and no error (it may have just gone).
    assert_eq!(ipc.request("action focus-window nope")["ok"], true);
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// The dock asks for a window while another one is fullscreen in its
/// column of the strip: that one stays fullscreen in its column (niri's
/// model), the window asked for is focused and seen, the bar's layer back.
#[test]
fn focus_window_beside_a_fullscreen_column_shows_it_and_keeps_the_column_fullscreen() {
    let path = socket_path("dock-fs");
    let (mut h, _stage) = Harness::with_dock(&path);
    let mut ipc = Ipc::connect(&path);
    h.app_window("e1", "ed");
    h.add_window("b1");
    h.update();
    h.resize("e1", 944, 1020);
    h.resize("b1", 944, 1020);
    h.update();
    // b1 fullscreen over the workspace, e1 beside it in the strip.
    h.window("b1").fullscreen_requested(None);
    let log = h.update();
    assert!(log.contains(&Req::States(s("b1"), FULLSCREEN)), "{log:?}");
    h.resize("b1", 1920, 1080);
    h.update();
    let entry = |st: &Json, id: &str| {
        st["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["id"] == id)
            .unwrap()
            .clone()
    };
    let st = state(&mut ipc);
    assert_eq!(entry(&st, "e1")["visible"], true, "on the workspace shown");
    // The dock asks for e1: it is focused and seen; b1 stays fullscreen.
    let (_, log) = h.act(&mut ipc, "action focus-window e1");
    let unfull = |log: &[Req]| {
        log.iter()
            .any(|r| matches!(r, Req::States(w, st) if w == "b1" && st & FULLSCREEN == 0))
    };
    assert!(!unfull(&log), "{log:?}");
    assert!(log.contains(&Req::Focus(s("e1"))), "{log:?}");
    let st = state(&mut ipc);
    assert_eq!(entry(&st, "b1")["fullscreen"], true);
    assert_eq!(st["focus"]["window"], "e1");
    let e1 = entry(&st, "e1");
    let x = e1["rect"][0].as_i64().unwrap();
    let w = e1["rect"][2].as_i64().unwrap();
    assert!(x >= 0 && x + w <= 1920, "e1 on screen: {e1}");
    // The fullscreen window itself, asked for, covers the output again.
    let (_, log) = h.act(&mut ipc, "action focus-window b1");
    assert!(!unfull(&log), "{log:?}");
    assert!(log.contains(&Req::Focus(s("b1"))), "{log:?}");
    let st = state(&mut ipc);
    assert_eq!(entry(&st, "b1")["fullscreen"], true);
    assert_eq!(entry(&st, "b1")["rect"], json!([0, 0, 1920, 1080]));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}
