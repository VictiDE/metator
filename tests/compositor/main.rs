//! metator against a fake compositor, over a socketpair, in one process.
//!
//! The fake (`fake.rs`) is a strict `limen_window_manager_v1` server. Each
//! test scripts it: announce objects, start an update, and look at what
//! metator asked for before `update_finish`.

#[path = "../children.rs"]
mod children;
mod clients;
mod corners;
mod dock;
mod effects;
mod fake;
mod features;
mod frames;
mod fullscreen;
mod gestures;
mod launch;
mod menu;
mod popups;
mod repeat;
mod restore;
mod rev5;
mod rev6;
mod script;
mod sizing;
#[path = "../skip/mod.rs"]
mod skip;
mod switch;
mod takeover;
mod wm2;

use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use limen_protocols::window_management::server::{
    limen_layer_v1::{self, LimenLayerV1},
    limen_output_v1::LimenOutputV1,
    limen_seat_v1::LimenSeatV1,
    limen_window_manager_v1::LimenWindowManagerV1,
    limen_window_v1::LimenWindowV1,
};
use metator::{Exit, Options};
use victi_config::{Binding, ConfigEvent, MetatorConfig};
use wayland_server::backend::GlobalId;
use wayland_server::protocol::wl_output::WlOutput;
use wayland_server::{Client, Display, DisplayHandle, Resource};

use fake::{Fake, LayerData, OutputGlobal, Req, WindowData, WindowState};

/// The variables a program was started with besides metator's environment.
type Vars = Vec<(String, String)>;

const SUPER: u32 = 64;
const KEY_SPACE: u32 = 0x20;
const KEY_Q: u32 = 0x71;
const KEY_RETURN: u32 = 0xff0d;
const KEY_T: u32 = 0x74;
const KEY_BRACKETLEFT: u32 = 0x5b;
/// tiled_left | tiled_right | tiled_top | tiled_bottom
const TILED: u32 = 8 | 16 | 32 | 64;

/// The revision of `limen_window_management_v1` the fake speaks: the
/// version of every object it makes.
const REVISION: u32 = limen_protocols::window_management::REVISION;

/// Which proposal a commit answers (`Harness::resize_as`).
#[derive(Debug, Clone, Copy)]
enum Ack {
    /// None: a size of the window's own (serial 0).
    None,
    /// The oldest proposal outstanding.
    Oldest,
    /// The newest proposal outstanding.
    Newest,
    /// The `k`-th outstanding, from the oldest.
    Nth(usize),
}

/// The fake compositor and a metator running against it in a thread.
struct Harness {
    display: Display<Fake>,
    handle: DisplayHandle,
    fake: Fake,
    client: Option<Client>,
    wm: Option<JoinHandle<Result<Exit, metator::Error>>>,
    spawned: Arc<Mutex<Vec<Vec<String>>>>,
    /// The variables each program was started with besides metator's
    /// environment, in the order of `spawned`.
    spawned_vars: Arc<Mutex<Vec<Vars>>>,
    /// Globals created so far; their protocol names are 1, 2, ... in order.
    globals: u32,
    seat: Option<LimenSeatV1>,
    /// Connector names of the wl_output globals, by their protocol name.
    connectors: std::collections::HashMap<u32, String>,
}

impl Harness {
    fn new() -> Harness {
        Harness::with_global_version(REVISION)
    }

    /// A fake whose window-management global is advertised at `version`
    /// (1: a compositor of a revision before the sixth).
    fn with_global_version(version: u32) -> Harness {
        let display = Display::<Fake>::new().expect("cannot create a display");
        let handle = display.handle();
        handle.create_global::<Fake, LimenWindowManagerV1, ()>(version, ());
        Harness {
            display,
            handle,
            fake: Fake::default(),
            client: None,
            wm: None,
            spawned: Arc::default(),
            spawned_vars: Arc::default(),
            globals: 1,
            seat: None,
            connectors: Default::default(),
        }
    }

    /// Starts metator on a new connection and waits until it has bound the
    /// global.
    fn connect(&mut self, config: MetatorConfig, config_events: Option<mpsc::Receiver<ConfigEvent<MetatorConfig>>>) {
        self.connect_with(config, config_events, |_| {});
    }

    /// Like [`Harness::connect`], with more options set by `setup`.
    fn connect_with(
        &mut self,
        config: MetatorConfig,
        config_events: Option<mpsc::Receiver<ConfigEvent<MetatorConfig>>>,
        setup: impl FnOnce(&mut Options) + Send + 'static,
    ) {
        let (client_socket, server_socket) = UnixStream::pair().unwrap();
        self.client = Some(
            self.handle
                .insert_client(server_socket, fake::client_data())
                .expect("cannot insert the client"),
        );
        let spawned = self.spawned.clone();
        let spawned_vars = self.spawned_vars.clone();
        self.wm = Some(thread::spawn(move || {
            let conn = wayland_client::Connection::from_socket(client_socket).expect("cannot use the socket");
            let mut options = Options::new(config);
            options.config_events = config_events;
            options.spawn = Box::new(move |command, vars| {
                spawned.lock().unwrap().push(command.to_vec());
                spawned_vars.lock().unwrap().push(vars.to_vec());
            });
            // Every update's requests are read: no update asked for by an
            // icon found in the background at any moment.
            options.chrome.icons_on_this_thread = true;
            // A switch of workspace is a cut, unless a test asks for its
            // transition (`switch.rs`).
            options.motion.workspace = victi_config::WorkspaceMotion::None;
            setup(&mut options);
            metator::run(conn, options)
        }));
        self.pump_until("metator to bind the global", |f| {
            f.manager.as_ref().is_some_and(|m| m.is_alive())
        });
    }

    fn pump(&mut self) {
        self.display.dispatch_clients(&mut self.fake).expect("dispatch failed");
        self.display.flush_clients().expect("flush failed");
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&Fake) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            // Whether metator had exited before this pump, which then read
            // everything it sent: metator may send what is waited for and
            // exit (as after `finished`) between a pump and the check, and
            // that is no reason to give up.
            let exited = self.wm.as_ref().is_some_and(|wm| wm.is_finished());
            self.pump();
            assert!(self.fake.errors.is_empty(), "protocol errors: {:?}", self.fake.errors);
            if done(&self.fake) {
                return;
            }
            if exited {
                let result = self.wm.take().unwrap().join();
                panic!("metator exited while waiting for {what}: {result:?}");
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn manager(&self) -> LimenWindowManagerV1 {
        self.fake.manager.clone().expect("metator has bound the global")
    }

    fn client(&self) -> &Client {
        self.client.as_ref().expect("metator is connected")
    }

    /// State events may only be sent outside an update.
    fn between_updates(&self) {
        assert!(!self.fake.in_update, "the script sent state during an update");
    }

    /// [`Harness::add_output`] at a scale (in 120ths).
    fn add_output_scaled(
        &mut self,
        name: u32,
        geometry: (i32, i32, i32, i32),
        usable: (i32, i32, i32, i32),
        scale: u32,
    ) -> LimenOutputV1 {
        let output = self.add_output(name, geometry, usable);
        output.scale(scale);
        output
    }

    fn add_output(&mut self, name: u32, geometry: (i32, i32, i32, i32), usable: (i32, i32, i32, i32)) -> LimenOutputV1 {
        self.between_updates();
        let output = self
            .client()
            .create_resource::<LimenOutputV1, (), Fake>(&self.handle, REVISION, ())
            .unwrap();
        self.manager().output(&output);
        output.wl_output(name);
        // The connector name, for outputs made with `add_wl_output`; a fake
        // output without one checks the fallback key.
        if let Some(connector) = self.connectors.get(&name) {
            output.name(connector.clone());
        }
        output.identity(Some("Dell Inc.".into()), Some("DELL U2723QE".into()), None);
        output.geometry(geometry.0, geometry.1, geometry.2, geometry.3);
        output.scale(120);
        output.usable_area(usable.0, usable.1, usable.2, usable.3);
        output
    }

    fn add_seat(&mut self) -> LimenSeatV1 {
        self.between_updates();
        let seat = self
            .client()
            .create_resource::<LimenSeatV1, (), Fake>(&self.handle, REVISION, ())
            .unwrap();
        self.manager().seat(&seat);
        seat.wl_seat(7);
        self.seat = Some(seat.clone());
        seat
    }

    /// `focused_window` on the seat, as limen sends it in the first update
    /// after the window events.
    fn focused(&mut self, name: Option<&str>) {
        self.between_updates();
        let window = name.map(|n| self.fake.windows[n].resource.clone());
        self.seat.as_ref().expect("a seat").focused_window(window.as_ref());
    }

    /// A window a previous window manager placed: announced with what is
    /// kept of its node.
    fn add_placed_window(&mut self, name: &str, position: (i32, i32), shown: bool) -> LimenWindowV1 {
        let window = self.add_window(name);
        window.current_node(position.0, position.1, 0, 0, 1.0, 1.0, u32::from(shown));
        window
    }

    fn seat(&self) -> LimenSeatV1 {
        self.seat.clone().expect("a seat was added")
    }

    /// A wl_output global with a connector name; returns its protocol name
    /// (what `limen_output_v1.wl_output` sends) and its id. An output added
    /// with that name reports the connector with `limen_output_v1.name`.
    fn add_wl_output(&mut self, connector: &str) -> (u32, GlobalId) {
        let id = self
            .handle
            .create_global::<Fake, WlOutput, OutputGlobal>(4, OutputGlobal { name: connector.into() });
        self.globals += 1;
        self.connectors.insert(self.globals, connector.into());
        (self.globals, id)
    }

    /// A layer surface of `layer` on `output`.
    fn add_layer(&mut self, namespace: &str, output: &LimenOutputV1, layer: limen_layer_v1::Layer) -> LimenLayerV1 {
        self.between_updates();
        let resource = self
            .client()
            .create_resource::<LimenLayerV1, LayerData, Fake>(
                &self.handle,
                1,
                LayerData {
                    namespace: namespace.into(),
                },
            )
            .unwrap();
        self.manager().layer(&resource);
        resource.namespace(namespace.into());
        resource.output(output);
        resource.layer(layer);
        resource.keyboard_interactivity(limen_layer_v1::KeyboardInteractivity::None);
        resource.geometry(0, 0, 1920, 40);
        resource
    }

    fn window(&self, name: &str) -> LimenWindowV1 {
        self.fake.windows[name].resource.clone()
    }

    fn pointer_at(&mut self, x: f64, y: f64) {
        self.between_updates();
        self.seat().pointer_position(x, y);
    }

    /// Pointer tracking: the window under the pointer changed.
    fn pointer_window(&mut self, name: Option<&str>) {
        self.between_updates();
        let window = name.map(|n| self.window(n));
        self.seat().pointer_window(window.as_ref());
    }

    /// Presses the pointer binding of a button with modifiers.
    fn press_button(&mut self, button: u32, modifiers: u32) {
        self.between_updates();
        let binding = self
            .fake
            .pointer_binding(button, modifiers)
            .unwrap_or_else(|| panic!("no enabled pointer binding for {button:#x} + {modifiers}"));
        binding.resource.pressed(None, 0.0, 0.0);
    }

    /// A step of the wheel or the touchpad (`limen_seat_v1.wheel_step`)
    /// with modifiers: its binding's pressed and released.
    fn wheel(&mut self, step: u32, modifiers: u32) {
        self.between_updates();
        let binding = self
            .fake
            .pointer_binding(fake::WHEEL_BUTTON + step, modifiers)
            .unwrap_or_else(|| panic!("no enabled wheel binding for step {step} + {modifiers}"));
        binding.resource.pressed(None, 0.0, 0.0);
        binding.resource.released();
    }

    /// The pointer moved by this much since the pointer operation began.
    fn drag(&mut self, dx: f64, dy: f64) {
        self.between_updates();
        assert!(self.fake.pointer_op, "no pointer operation is in progress");
        self.seat().pointer_op_motion(dx, dy);
    }

    /// Every button is released, then the binding's button.
    fn release(&mut self, vx: f64, vy: f64, button: Option<(u32, u32)>) {
        self.between_updates();
        if self.fake.pointer_op {
            self.seat().pointer_op_release(vx, vy);
        }
        if let Some((button, modifiers)) = button
            && let Some(binding) = self.fake.pointer_binding(button, modifiers)
        {
            binding.resource.released();
        }
    }

    /// The node entered direct mode at this position.
    fn direct_started(&mut self, name: &str, x: f64, y: f64) {
        self.between_updates();
        assert!(self.fake.direct.contains(name), "{name} is not in direct mode");
        self.fake.nodes[name].direct_started(x, y);
    }

    fn add_window(&mut self, name: &str) -> LimenWindowV1 {
        self.between_updates();
        let window = self
            .client()
            .create_resource::<LimenWindowV1, WindowData, Fake>(
                &self.handle,
                REVISION,
                WindowData { name: name.into() },
            )
            .unwrap();
        self.manager().window(&window);
        window.identifier(name.into());
        window.app_id(Some("foot".into()));
        window.title(Some(format!("{name} - foot")));
        window.decoration_hint(
            limen_protocols::window_management::server::limen_window_v1::DecorationHint::PrefersServer,
        );
        self.fake.windows.insert(
            name.into(),
            WindowState {
                resource: window.clone(),
                closed: false,
                has_node: false,
                proposals: Vec::new(),
            },
        );
        window
    }

    /// The window commits a size, as a client that acks configures in
    /// order: the oldest proposal outstanding of that size if there is one
    /// (a late answer when newer ones are out), else the newest outstanding
    /// (rounded or clamped), else none (a size of its own, serial 0).
    fn resize(&mut self, name: &str, width: i32, height: i32) {
        let proposals = &self.fake.windows[name].proposals;
        let ack = match proposals.iter().position(|&(_, w, h)| (w, h) == (width, height)) {
            Some(k) => Ack::Nth(k),
            None if proposals.is_empty() => Ack::None,
            None => Ack::Newest,
        };
        self.resize_as(name, width, height, ack);
    }

    /// The window commits a size having acked `ack`: `dimensions` with that
    /// proposal's serial, the proposals up to it answered.
    fn resize_as(&mut self, name: &str, width: i32, height: i32, ack: Ack) {
        self.between_updates();
        let window = self.fake.windows.get_mut(name).unwrap();
        let k = match ack {
            Ack::None => None,
            Ack::Oldest => (!window.proposals.is_empty()).then_some(0),
            Ack::Newest => window.proposals.len().checked_sub(1),
            Ack::Nth(k) => Some(k),
        };
        let serial = match k {
            Some(k) => {
                let serial = window.proposals[k].0;
                window.proposals.drain(..=k);
                serial
            }
            None => 0,
        };
        window.resource.dimensions(width, height, serial);
    }

    fn close(&mut self, name: &str) {
        self.between_updates();
        let window = self.fake.windows.get_mut(name).unwrap();
        window.resource.closed();
        window.closed = true;
    }

    fn press(&mut self, keysym: u32, modifiers: u32) {
        self.between_updates();
        let binding = self
            .fake
            .binding(keysym, modifiers)
            .unwrap_or_else(|| panic!("no enabled binding for {keysym:#x} + {modifiers}"));
        binding.resource.pressed();
        binding.resource.released();
    }

    /// Runs one update: everything metator sent from the end of the last one
    /// up to and including `update_finish`.
    fn update(&mut self) -> Vec<Req> {
        self.between_updates();
        let start = self.fake.log.len();
        let finished = self.fake.updates_finished;
        self.fake.in_update = true;
        self.fake.updates_started += 1;
        self.manager().update_start();
        self.pump_until("update_finish", |f| f.updates_finished > finished);
        let mut log = self.fake.log[start..].to_vec();
        // What metator sent at once after the update may have been read with
        // it, and is no part of it: an `update_dirty` (a wake-up that came
        // during it: a window held for its frame), and the commit of a frame
        // the update gave up, which the stage's renderer finishes when it
        // does, out of step. Nothing else may follow `update_finish`.
        let finish = log
            .iter()
            .rposition(|r| *r == Req::UpdateFinish)
            .expect("the update finished");
        let after = log.split_off(finish + 1);
        assert!(
            after
                .iter()
                .all(|r| matches!(r, Req::UpdateDirty | Req::SurfaceCommit(_))),
            "sent after update_finish: {after:?}"
        );
        assert!(
            self.fake.violations.is_empty(),
            "violations: {:?}",
            self.fake.violations
        );
        log
    }

    /// Sends `finished` and waits for metator to exit.
    fn finish(&mut self) -> Exit {
        self.between_updates();
        self.manager().finished();
        self.pump_until("metator to destroy the manager", |f| {
            f.log.contains(&Req::ManagerDestroyed)
        });
        let wm = self.wm.take().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !wm.is_finished() {
            self.pump();
            assert!(Instant::now() < deadline, "metator did not exit");
            thread::sleep(Duration::from_millis(1));
        }
        wm.join().expect("metator panicked").expect("metator failed")
    }
}

fn s(name: &str) -> String {
    name.to_owned()
}

fn position(log: &[Req], name: &str) -> Option<(i32, i32)> {
    log.iter().rev().find_map(|r| match r {
        Req::Position(n, x, y) if n == name => Some((*x, *y)),
        _ => None,
    })
}

fn count(log: &[Req], matches: impl Fn(&Req) -> bool) -> usize {
    log.iter().filter(|r| matches(r)).count()
}

fn index(log: &[Req], req: &Req) -> usize {
    log.iter()
        .position(|r| r == req)
        .unwrap_or_else(|| panic!("{req:?} not in {log:#?}"))
}

/// One output of 1920 × 1080 with a 40 pixel bar at the top, one seat.
const CTRL: u32 = 4;

/// The default configuration with Super+Space going to stacking and
/// Super+Ctrl+Space back to scrolling (`set-mode`): the switch between a
/// strip and free windows these tests look at, which `toggle-mode` makes in
/// two presses (through tiling) since there are three modes.
fn to_stacking_and_back() -> MetatorConfig {
    use victi_config::{Action, Mode};
    let mut config = MetatorConfig::default();
    for b in &mut config.bindings {
        if b.chord == "Super+Space".parse().unwrap() {
            b.action = Action::SetMode { mode: Mode::Stacking };
        } else if b.chord == "Super+Ctrl+Space".parse().unwrap() {
            b.action = Action::SetMode { mode: Mode::Scrolling };
        }
    }
    config
}

/// With the default layout (columns of half the width, gaps 8), a column's
/// window is 948 × 1024 at y = 48; the first column at x = 8, the second at
/// x = 964.
fn desktop(h: &mut Harness) {
    h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_seat();
}

#[test]
fn metator_lays_out_windows_and_follows_bindings() {
    let mut h = Harness::new();
    h.connect(to_stacking_and_back(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");

    // First update: nodes, targets, springs, focus, bindings.
    let log = h.update();
    for name in ["w1", "w2"] {
        assert!(index(&log, &Req::GetNode(s(name))) < index(&log, &Req::Spring(s(name), 3, 800.0, 1.0)));
        assert!(log.contains(&Req::States(s(name), TILED)), "{name} is told it is tiled");
    }
    assert_eq!(position(&log, "w1"), Some((8, 48)));
    assert_eq!(position(&log, "w2"), Some((964, 48)));
    assert!(log.contains(&Req::Propose(s("w1"), 948, 1024)));
    assert!(log.contains(&Req::Propose(s("w2"), 948, 1024)));
    assert_eq!(count(&log, |r| matches!(r, Req::Focus(_))), 1);
    assert!(log.contains(&Req::Focus(s("w2"))), "the newest window has focus");
    // victi-config's defaults, the chords of metator's own actions included.
    let defaults = MetatorConfig::default().bindings.len();
    // And metator's own Escape, enabled only while an overview waits for
    // the keyboard (`KeyBindings::set_escape`).
    assert_eq!(count(&log, |r| matches!(r, Req::NewBinding(..))), defaults + 1);
    assert_eq!(count(&log, |r| matches!(r, Req::Enable(..))), defaults);
    assert!(log.contains(&Req::Enable(KEY_SPACE, SUPER)));
    assert!(log.contains(&Req::Enable(KEY_Q, SUPER)));
    // Nodes are made in the order the windows were announced, which is the
    // compositor's stacking order: nothing needs restacking.
    assert!(index(&log, &Req::GetNode(s("w1"))) < index(&log, &Req::GetNode(s("w2"))));
    assert_eq!(count(&log, |r| matches!(r, Req::PlaceTop(_))), 0);
    // Nothing else: the box follows the content, nodes start shown.
    assert_eq!(count(&log, |r| matches!(r, Req::Size(..) | Req::Hide(_))), 0);

    // The windows answer with the size they were given: nothing to change
    // but their tags (they have a size now).
    h.resize("w1", 948, 1024);
    h.resize("w2", 948, 1024);
    let log = h.update();
    assert!(
        log.iter().all(|r| matches!(r, Req::UpdateFinish | Req::Tag(..))),
        "{log:?}"
    );

    // Closing the first window moves the second into the first column.
    h.close("w1");
    let log = h.update();
    assert!(log.contains(&Req::NodeDestroyed(s("w1"))));
    assert!(log.contains(&Req::WindowDestroyed(s("w1"))));
    assert_eq!(position(&log, "w2"), Some((8, 48)));
    assert_eq!(
        count(&log, |r| matches!(r, Req::Propose(..) | Req::Focus(_))),
        0,
        "{log:#?}"
    );

    // Two more windows open to the right; the strip scrolls so the newest
    // is fully visible, which pushes w2 off the left edge.
    h.add_window("w3");
    h.add_window("w4");
    let log = h.update();
    // The strip scrolls as a whole: its group moves, w2 with it (drawn at
    // its own place in the group plus the group's).
    assert!(log.contains(&Req::GroupPosition(s("group 1"), -956, 0)), "{log:#?}");
    assert_eq!(position(&log, "w2"), None, "w2 does not move in its strip");
    assert_eq!(h.fake.drawn("w2"), Some((-948, 48)));
    assert_eq!(position(&log, "w3"), Some((8, 48)));
    assert_eq!(position(&log, "w4"), Some((964, 48)));
    assert!(log.contains(&Req::Focus(s("w4"))));

    // Super+Space (here set-mode stacking): stacking. Visible windows stay
    // where they are; w2 comes back on screen, centred, at the size it had
    // in its column.
    h.press(KEY_SPACE, SUPER);
    let log = h.update();
    assert_eq!(position(&log, "w2"), Some((486, 48)));
    // w3 and w4 leave the strip's group where they are drawn: their
    // targets in the new frame of reference are sent (limen keeps a node's
    // target when it changes groups), and they do not move.
    assert_eq!(position(&log, "w3"), Some((8, 48)));
    assert_eq!(position(&log, "w4"), Some((964, 48)));
    assert_eq!(h.fake.drawn("w3"), Some((8, 48)));
    assert_eq!(h.fake.drawn("w4"), Some((964, 48)));
    for name in ["w2", "w3", "w4"] {
        assert!(log.contains(&Req::States(s(name), 0)), "{name} is no longer tiled");
    }
    assert_eq!(
        count(&log, |r| matches!(r, Req::Propose(..) | Req::PlaceTop(_))),
        0,
        "{log:#?}"
    );

    // Super+Ctrl+Space (set-mode scrolling): back to the slots.
    h.press(KEY_SPACE, SUPER | CTRL);
    let log = h.update();
    assert_eq!(position(&log, "w2"), Some((-948, 48)));
    for name in ["w2", "w3", "w4"] {
        assert!(log.contains(&Req::States(s(name), TILED)));
    }

    // Super+Q asks the focused window to close; it goes when it says so.
    h.press(KEY_Q, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Close(s("w4"))));
    h.close("w4");
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w3"))));
    // The strip scrolls back (its group moves).
    assert_eq!(h.fake.drawn("w2"), Some((8, 48)));
    assert_eq!(h.fake.drawn("w3"), Some((964, 48)));

    // Super+Return spawns the default terminal (the shell's command finds
    // it in xdg-terminals.list), and changes nothing else.
    h.press(KEY_RETURN, SUPER);
    assert_eq!(h.update(), [Req::UpdateFinish]);
    assert_eq!(*h.spawned.lock().unwrap(), [vec![s("victi-shell"), s("terminal")]]);

    // Super+[ (consume-into-column-left) puts w3 below w2 in the first
    // column: both are as wide as a column and share the height.
    h.press(KEY_BRACKETLEFT, SUPER);
    let log = h.update();
    assert_eq!(position(&log, "w2"), None, "w2 stays where it is");
    assert_eq!(position(&log, "w3"), Some((8, 564)));
    assert!(log.contains(&Req::Propose(s("w2"), 948, 508)), "{log:#?}");
    assert!(log.contains(&Req::Propose(s("w3"), 948, 508)), "{log:#?}");

    // `finished`: metator destroys what it holds and exits cleanly.
    assert_eq!(h.finish(), Exit::Finished);
    assert_eq!(h.fake.live_bindings(), 0);
    assert!(h.fake.log.contains(&Req::NodeDestroyed(s("w2"))));
    assert!(h.fake.log.contains(&Req::WindowDestroyed(s("w3"))));
}

#[test]
fn configuration_changes_apply_live() {
    let (tx, rx): (Sender<ConfigEvent<MetatorConfig>>, _) = mpsc::channel();
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), Some(rx));
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    h.update();

    // The watcher's first event repeats the configuration in force: no
    // update is needed for it. A changed one asks for an update.
    tx.send(ConfigEvent::Updated(MetatorConfig::default())).unwrap();
    let mut config = MetatorConfig::default();
    config.columns.gap = 16.0;
    config.columns.outer_gap = 16.0;
    config.bindings = vec![
        Binding::new("Super+Space".parse().unwrap(), victi_config::Action::ToggleMode),
        Binding::new(
            "Super+T".parse().unwrap(),
            victi_config::Action::Spawn {
                command: vec![s("foot"), s("-e"), s("top")],
            },
        ),
    ];
    tx.send(ConfigEvent::Updated(config.clone())).unwrap();
    h.pump_until("update_dirty", |f| f.dirty_requests > 0);
    assert_eq!(h.fake.dirty_requests, 1);

    let log = h.update();
    // Every binding is made again, metator's own Escape among them
    // (`KeyBindings::set_escape`, disabled while no overview waits).
    assert_eq!(
        count(&log, |r| matches!(r, Req::BindingDestroyed(..))),
        MetatorConfig::default().bindings.len() + 1
    );
    assert!(log.contains(&Req::Enable(KEY_SPACE, SUPER)));
    assert!(log.contains(&Req::Enable(KEY_T, SUPER)));
    assert_eq!(h.fake.live_bindings(), 3);
    // Gaps of 16: columns of 952, windows 936 × 1008.
    assert_eq!(position(&log, "w1"), Some((16, 56)));
    assert_eq!(position(&log, "w2"), Some((968, 56)));
    assert!(log.contains(&Req::Propose(s("w1"), 936, 1008)));
    assert!(log.contains(&Req::Propose(s("w2"), 936, 1008)));

    h.press(KEY_T, SUPER);
    h.update();
    assert_eq!(*h.spawned.lock().unwrap(), [vec![s("foot"), s("-e"), s("top")]]);

    // Another mode written in the file (the Settings app) switches now:
    // stacking, the windows free; the same mode again changes nothing.
    let mut stacking = config.clone();
    stacking.mode = victi_config::Mode::Stacking;
    tx.send(ConfigEvent::Updated(stacking.clone())).unwrap();
    h.pump_until("update_dirty", |f| f.dirty_requests > 1);
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), 0)), "w1 is free: {log:#?}");
    tx.send(ConfigEvent::Updated(stacking)).unwrap();
    h.pump();
    let log = h.update();
    assert!(!log.iter().any(|r| matches!(r, Req::States(..))), "{log:#?}");

    // Closing the channel (the watcher went away) does not stop metator.
    drop(tx);
    h.add_window("w3");
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w3"))));
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_restarted_metator_rebuilds_its_state_from_what_is_announced() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    let first = h.update();
    assert_eq!(h.finish(), Exit::Finished);

    assert_eq!(position(&first, "w1"), Some((8, 48)));
    assert_eq!(position(&first, "w2"), Some((964, 48)));

    // A new metator gets every existing object in its first update, in
    // stacking order, with where the nodes are and which window has focus
    // (here w1, which the user focused before the restart).
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_placed_window("w1", (8, 48), true);
    h.add_placed_window("w2", (964, 48), true);
    h.focused(Some("w1"));
    let second = h.update();
    // It takes the windows over where they are: nodes, but no position,
    // stacking or focus request, since all of it is already so.
    assert!(second.contains(&Req::GetNode(s("w1"))) && second.contains(&Req::GetNode(s("w2"))));
    assert_eq!(position(&second, "w1"), None, "{second:#?}");
    assert_eq!(position(&second, "w2"), None, "{second:#?}");
    assert_eq!(
        count(&second, |r| matches!(
            r,
            Req::PlaceTop(_) | Req::Focus(_) | Req::Show(_)
        )),
        0,
        "{second:#?}"
    );
    // The focus it adopted is the model's: a new window takes it from w1.
    h.add_window("w3");
    let third = h.update();
    assert!(third.contains(&Req::Focus(s("w3"))));
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_restarted_metator_moves_what_is_not_where_it_belongs() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    // The previous window manager left w2 below w1, hidden, and w1
    // somewhere else; focus on nothing. Nothing says why w2 was hidden (it
    // carries no tag of metator's), so it comes back minimized, off the
    // shown workspace, instead of covering it: w1 gets the first column.
    h.add_placed_window("w2", (964, 48), false);
    h.add_placed_window("w1", (300, 300), true);
    h.focused(None);
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((8, 48)), "{log:#?}");
    assert!(log.contains(&Req::Hide(s("w2"))), "{log:#?}");
    // The stacking is already the model's.
    assert_eq!(
        count(&log, |r| matches!(r, Req::PlaceTop(_) | Req::Show(_))),
        0,
        "{log:#?}"
    );
    // Nothing had focus: the model's choice, the newest window, is sent.
    assert!(log.contains(&Req::Focus(s("w1"))));
    assert_eq!(h.finish(), Exit::Finished);
}

/// metator keeps with every window where it is: a tag (`set_tag`) that
/// limen tells the next window manager, which puts the window back there
/// (the model's side is in `tests/model/workspaces.rs`). A window that
/// comes with such a tag goes to its workspace.
#[test]
fn windows_carry_where_they_are_to_the_next_metator() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    let log = h.update();
    let tag_of = |log: &[Req], name: &str| {
        log.iter().rev().find_map(|r| match r {
            Req::Tag(w, t) if w == name => metator::wire::read_tag(t),
            _ => None,
        })
    };
    let t = tag_of(&log, "w1").expect("w1 has a tag");
    assert_eq!((t.output.as_str(), t.index, t.minimized), ("wl_output-30", 0, false));
    assert!(t.saved.as_ref().is_some_and(|s| s.active), "{t:?}");
    h.add_window("w2");
    let log = h.update();
    let t = tag_of(&log, "w2").expect("w2 has a tag");
    assert_eq!((t.output.as_str(), t.index), ("wl_output-30", 0));
    // Only a change is sent again.
    let log = h.update();
    assert!(!log.iter().any(|r| matches!(r, Req::Tag(..))), "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);

    // The next metator: w1 was on the second workspace, w2 on the shown
    // first one.
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_placed_window("w1", (8, 48), false);
    h.window("w1").tag(s("metator ws=wl_output-30:1"));
    h.add_placed_window("w2", (8, 48), true);
    h.window("w2").tag(s("metator ws=wl_output-30:0"));
    h.focused(Some("w2"));
    let log = h.update();
    assert!(
        log.contains(&Req::Hide(s("w1"))),
        "w1 is on a workspace not shown: {log:#?}"
    );
    assert!(!log.contains(&Req::Hide(s("w2"))), "{log:#?}");
    // The older tags are written again in full, saying the same places.
    assert_eq!(tag_of(&log, "w1").map(|t| t.index), Some(1), "{log:#?}");
    assert_eq!(tag_of(&log, "w2").map(|t| t.index), Some(0), "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

/// limen is told which windows are secret (the protected prompts here) in
/// the update they are first seen in, again when that changes, and nothing
/// of the others.
#[test]
fn secret_windows_are_marked_for_limen() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    let prompt = h.add_window("w2");
    prompt.app_id(Some("pinentry-qt".into()));
    let log = h.update();
    let secret = |log: &[Req]| -> Vec<(String, u32)> {
        log.iter()
            .filter_map(|r| match r {
                Req::Secret(w, s) => Some((w.clone(), *s)),
                _ => None,
            })
            .collect()
    };
    assert_eq!(secret(&log), [(s("w2"), 1)], "{log:#?}");
    assert!(secret(&h.update()).is_empty(), "only a change is said again");
    // w1 becomes a prompt, w2 stops being one.
    h.window("w1").app_id(Some("gcr-prompter".into()));
    h.window("w2").app_id(Some("foot".into()));
    let mut log = secret(&h.update());
    log.sort();
    assert_eq!(log, [(s("w1"), 1), (s("w2"), 0)]);
    assert_eq!(h.finish(), Exit::Finished);
}

/// What no window's tag can hold goes to the state file in the runtime
/// directory (`resume_file.rs`): written a moment after a change (not in
/// the update), private, and taken back by the next metator of the same
/// compositor session. Here the mode with no window at all: stacking, set
/// by the first metator, is the second one's (its configuration says
/// scrolling), so its first window is free, not tiled. A file of another
/// session is not taken.
#[test]
fn the_state_no_tag_holds_reaches_the_next_metator() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("metator-resume-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("wayland-test"), "").unwrap();
    let file = metator::resume_file::ResumeFile::for_display(&dir, "wayland-test").unwrap();
    let path = file.path.clone();

    let mut h = Harness::new();
    let f = file.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| o.resume_file = Some(f));
    desktop(&mut h);
    h.update();
    // Stacking (Super+Space twice: scrolling, tiling, stacking), with no
    // window to carry it in a tag.
    h.press(KEY_SPACE, SUPER);
    h.update();
    h.press(KEY_SPACE, SUPER);
    h.update();
    let deadline = Instant::now() + Duration::from_secs(5);
    let written = loop {
        if let Ok(state) = file.read()
            && state.mode == Some(metator::model::Mode::Stacking)
        {
            break state;
        }
        assert!(Instant::now() < deadline, "the state file was not written");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(written.focused_output.as_deref(), Some("wl_output-30"), "{written:?}");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "private");
    assert_eq!(h.finish(), Exit::Finished);

    // The next metator of this session: stacking, so a new window is free.
    let f = file.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| o.resume_file = Some(f));
    desktop(&mut h);
    h.update();
    h.add_window("w1");
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), 0)), "w1 is free: {log:#?}");
    assert_eq!(h.finish(), Exit::Finished);

    // A compositor that bound the socket anew: another session, whose
    // metator does not take the file, and tiles.
    thread::sleep(Duration::from_millis(20));
    std::fs::remove_file(dir.join("wayland-test")).unwrap();
    std::fs::write(dir.join("wayland-test"), "").unwrap();
    let other = metator::resume_file::ResumeFile::for_display(&dir, "wayland-test").unwrap();
    assert_ne!(other.session, file.session);
    h.connect_with(MetatorConfig::default(), None, move |o| o.resume_file = Some(other));
    desktop(&mut h);
    h.update();
    h.add_window("w1");
    let log = h.update();
    assert!(log.contains(&Req::States(s("w1"), TILED)), "w1 is tiled: {log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn activation_and_urgency_from_limen_reach_the_model() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.add_window("w2");
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w2"))));
    // limen accepted w1's activation request: on the focused output, it is
    // focused (the default policy).
    h.window("w1").activation_requested(None);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w1"))), "{log:#?}");
    // w2 asks for attention; nothing moves, nothing is focused.
    h.window("w2").urgent(1);
    let log = h.update();
    assert_eq!(
        count(&log, |r| matches!(r, Req::Focus(_) | Req::Position(..))),
        0,
        "{log:#?}"
    );
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn metator_exits_cleanly_when_the_connection_closes() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.update();
    // The compositor goes away: dropping the display closes every socket.
    let wm = h.wm.take().unwrap();
    drop(h);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !wm.is_finished() {
        assert!(
            Instant::now() < deadline,
            "metator did not notice the closed connection"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(wm.join().unwrap().unwrap(), Exit::Disconnected);
}

/// The fake compositor itself: a client that breaks the update sequence
/// gets `sequence_order`.
mod strictness {
    use super::*;

    use limen_protocols::window_management::client::limen_node_v1::LimenNodeV1 as CNode;
    use limen_protocols::window_management::client::limen_window_manager_v1::{
        self as c_manager, LimenWindowManagerV1 as CManager,
    };
    use limen_protocols::window_management::client::limen_window_v1::LimenWindowV1 as CWindow;
    use wayland_client::globals::GlobalListContents;
    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch, QueueHandle};

    #[derive(Default)]
    struct Raw {
        windows: Vec<CWindow>,
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Raw {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<CManager, ()> for Raw {
        fn event(
            state: &mut Self,
            _: &CManager,
            event: c_manager::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let c_manager::Event::Window { id } = event {
                state.windows.push(id);
            }
        }

        wayland_client::event_created_child!(Raw, CManager, [
            c_manager::EVT_WINDOW_OPCODE => (CWindow, ()),
        ]);
    }

    wayland_client::delegate_noop!(Raw: ignore CWindow);
    wayland_client::delegate_noop!(Raw: ignore CNode);

    /// Connects a raw client, runs `misbehave` on it in a thread, and
    /// returns the protocol error code it got.
    fn raw_client(
        h: &mut Harness,
        announce: impl FnOnce(&mut Harness),
        misbehave: impl FnOnce(&CManager, &mut Raw, &QueueHandle<Raw>) + Send + 'static,
    ) -> u32 {
        let (client_socket, server_socket) = UnixStream::pair().unwrap();
        h.client = Some(h.handle.insert_client(server_socket, fake::client_data()).unwrap());
        let (bound_tx, bound_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let thread = thread::spawn(move || {
            let conn = Connection::from_socket(client_socket).unwrap();
            let (globals, mut queue) = wayland_client::globals::registry_queue_init::<Raw>(&conn).unwrap();
            let qh = queue.handle();
            let manager: CManager = globals.bind(&qh, REVISION..=REVISION, ()).unwrap();
            let mut raw = Raw::default();
            queue.roundtrip(&mut raw).unwrap();
            bound_tx.send(()).unwrap();
            go_rx.recv().unwrap();
            queue.roundtrip(&mut raw).unwrap();
            misbehave(&manager, &mut raw, &qh);
            let _ = queue.roundtrip(&mut raw);
            conn.protocol_error().map(|e| e.code)
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while bound_rx.try_recv().is_err() {
            h.pump();
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        announce(h);
        go_tx.send(()).unwrap();
        while !thread.is_finished() {
            h.pump();
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        thread.join().unwrap().expect("the raw client got no protocol error")
    }

    #[test]
    fn update_finish_without_an_update_is_a_sequence_error() {
        let mut h = Harness::new();
        let code = raw_client(&mut h, |_| {}, |manager, _, _| manager.update_finish());
        assert_eq!(code, 1, "sequence_order");
        assert_eq!(h.fake.errors.len(), 1);
    }

    #[test]
    fn a_target_outside_an_update_is_a_sequence_error() {
        let mut h = Harness::new();
        let code = raw_client(
            &mut h,
            |h| {
                h.add_window("w1");
            },
            |_, raw, qh| {
                let node = raw.windows[0].get_node(qh, ());
                node.set_position(0, 0);
            },
        );
        assert_eq!(code, 1, "sequence_order");
        assert!(
            h.fake.log.contains(&Req::GetNode(s("w1"))),
            "get_node is allowed at any time"
        );
        assert!(h.fake.errors[0].contains("SetPosition"), "{:?}", h.fake.errors);
    }
}
