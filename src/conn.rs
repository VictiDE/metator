//! The Wayland connection and the update sequence.
//!
//! [`run`] binds `limen_window_manager_v1` on any `wayland_client`
//! connection and serves it until the compositor sends `finished` or the
//! connection closes. The binary connects to `$WAYLAND_DISPLAY` and calls it;
//! tests call it on one end of a socketpair.
//!
//! The update sequence:
//!
//! 1. Between updates, event handlers only record: the [`Mirror`] keeps what
//!    the compositor says, and model inputs and triggered actions are queued
//!    in arrival order.
//! 2. On `update_start` the queue is applied to the [`Model`] (outputs that
//!    appeared or changed first, then everything else in order), bindings
//!    are registered on new seats and a pending configuration is applied.
//! 3. The model computes its [`Targets`]; only what differs from what was
//!    last sent goes out: new nodes, positions, proposed sizes, states,
//!    show / hide, stacking, focus. Then close requests.
//!
//! A metator that starts while windows exist takes them over as limen
//! reports them: windows come in stacking order, a placed window's node
//! keeps its place (`current_node`, so an unchanged position is not sent
//! again), and the focused window is the model's focus. Nothing is
//! restated that is already so.
//! 4. `update_finish`. Every "update state" request is made between
//!    `update_start` and `update_finish`, never outside.
//!
//! Requests that may be made at any time (object creation, destructors,
//! `update_dirty`) are made where they are needed.

use std::fmt;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use limen_protocols::window_management::client::limen_decoration_v1::LimenDecorationV1;
use limen_protocols::window_management::client::limen_layer_v1::LimenLayerV1;
use limen_protocols::window_management::client::limen_node_v1::{ConfineArea, LimenNodeV1, Property};
use limen_protocols::window_management::client::limen_output_v1::LimenOutputV1;
use limen_protocols::window_management::client::limen_seat_v1::LimenSeatV1;
use limen_protocols::window_management::client::limen_shell_surface_v1::LimenShellSurfaceV1;
use limen_protocols::window_management::client::limen_window_manager_v1::{self, LimenWindowManagerV1};
use limen_protocols::window_management::client::limen_window_v1::LimenWindowV1;
use rustix::event::{PollFd, PollFlags, poll};
use victi_config::{ConfigEvent, MetatorConfig};
use wayland_client::backend::WaylandError;
use wayland_client::globals::{BindError, GlobalError, GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, DispatchError, Proxy, QueueHandle};

use crate::bindings::{KeyBindings, actions};
use crate::chrome::{Chrome, ChromeOptions};
use crate::config;
use crate::geom::Point;
use crate::mirror::{Mirror, MirrorWindow, Sent};
use crate::model::{Input, Model, Targets, WindowId};
use crate::motion;
use crate::policy::Policy;
use crate::watchdog::Watchdog;
use crate::wire::{self, Wire, WireOptions};

/// Starts a program for the `spawn` action: the program, then its
/// arguments; and variables for its environment besides metator's (where
/// it was started from: [`crate::launch`]).
pub type Spawner = Box<dyn FnMut(&[String], &[(String, String)]) + Send>;

/// Starts a program a plugin's script asked for: the plugin's id, then the
/// program and its arguments, as the plugin's and never with the person's
/// session (`actions::spawn_for_plugin`).
pub type PluginSpawner = Box<dyn FnMut(&str, &[String]) + Send>;

/// A program to start after the update, with its variables ([`Spawner`]).
type Start = (Vec<String>, Vec<(String, String)>);

/// How metator is set up for one run.
pub struct Options {
    /// The configuration to start with.
    pub config: MetatorConfig,
    /// Later configurations, from `victi_config::watch_channel`.
    pub config_events: Option<Receiver<ConfigEvent<MetatorConfig>>>,
    /// Starts a program for the `spawn` action.
    pub spawn: Spawner,
    /// Starts a program a plugin's script asked for.
    pub plugin_spawn: PluginSpawner,
    /// Where the shell's socket listens (`crate::ipc::socket_path`); none
    /// without it.
    pub ipc_socket: Option<PathBuf>,
    /// Where what a restarted metator takes back is kept
    /// (`crate::resume_file`); none: nothing is kept.
    pub resume_file: Option<crate::resume_file::ResumeFile>,
    /// Frames, the switcher and the overview (`crate::chrome`); nothing is
    /// drawn without a scene runtime.
    pub chrome: ChromeOptions,
    /// The user's scripts (`crate::script`): where they are and how they
    /// run. Without a folder, none (but those of `script_texts`).
    pub scripts: crate::script::Settings,
    /// Scripts given as text, (name, source), instead of the folder's.
    pub script_texts: Vec<(String, String)>,
    /// Tests only: the main loop pauses this long between handling the
    /// events it has and preparing to read more, as a thread preempted
    /// there on a loaded machine does (see [`QueueBell`]).
    pub loop_pause: Option<Duration>,
    /// limen.toml's `[motion]`: how a switch of workspace is drawn
    /// (`crate::switch_motion`).
    pub motion: victi_config::MotionConfig,
    /// Later versions of limen.toml, from `victi_config::watch_channel`.
    pub motion_events: Option<Receiver<ConfigEvent<victi_config::LimenConfig>>>,
}

impl Options {
    /// The given configuration, no live changes, programs started for real,
    /// no socket for the shell.
    pub fn new(config: MetatorConfig) -> Options {
        Options {
            config,
            config_events: None,
            spawn: Box::new(actions::spawn),
            plugin_spawn: Box::new(actions::spawn_for_plugin),
            ipc_socket: None,
            resume_file: None,
            chrome: ChromeOptions::default(),
            scripts: crate::script::Settings::default(),
            script_texts: Vec::new(),
            loop_pause: None,
            motion: victi_config::MotionConfig::default(),
            motion_events: None,
        }
    }
}

/// Rings when an event is put in the main queue by whatever thread read it.
///
/// Other threads of metator's read its connection too (scaena's reader of
/// the connection, a scene's round trip), and the read that takes an event
/// for the main queue puts it there on that thread. The main loop handled
/// what its queue held, then prepared its own read and waited on the
/// connection's descriptor: an event put in its queue in between (read by
/// another thread while the main thread was not prepared to read) waited in
/// the queue, unseen, until something else woke the loop. An `update_start`
/// so left made limen wait for an update metator never began, and end it
/// 10 s later, with no line of metator's watchdog (it was not in an update):
/// in a soak run, and once in the end-to-end frames test under load. The
/// queue's waker (`EventQueue::poll_dispatch_pending`) writes to an eventfd
/// the loop waits on with the connection.
struct QueueBell(std::os::fd::OwnedFd);

impl QueueBell {
    fn new() -> io::Result<std::sync::Arc<QueueBell>> {
        use rustix::event::{EventfdFlags, eventfd};
        let fd = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
        Ok(std::sync::Arc::new(QueueBell(fd)))
    }

    /// Quiet again (what rang it is about to be handled).
    fn drain(&self) {
        let mut buf = [0u8; 8];
        let _ = rustix::io::read(&self.0, &mut buf);
    }
}

impl std::task::Wake for QueueBell {
    fn wake(self: std::sync::Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &std::sync::Arc<Self>) {
        let _ = rustix::io::write(&self.0, &1u64.to_ne_bytes());
    }
}

/// Why [`run`] returned without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The compositor sent `finished`.
    Finished,
    /// The connection closed.
    Disconnected,
}

/// Why [`run`] failed.
#[derive(Debug)]
pub enum Error {
    /// The compositor does not offer the window-management global.
    NoWindowManagement(BindError),
    /// The compositor offers the window-management global at a version
    /// below this metator's revision: it speaks an earlier revision of the
    /// protocol (the revisions before the sixth all had version 1).
    EarlierRevision(u32),
    Registry(GlobalError),
    /// A protocol error or a failure of the connection other than closing.
    Wayland(WaylandError),
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoWindowManagement(e) => {
                write!(f, "the compositor does not offer limen_window_manager_v1: {e}")
            }
            Error::EarlierRevision(version) => write!(
                f,
                "limen speaks an earlier revision of limen_window_management_v1 (global version {version}) \
                 than this metator (revision {}): limen and metator must come from the same release; \
                 restart the session after upgrading",
                limen_protocols::window_management::REVISION
            ),
            Error::Registry(e) => write!(f, "reading the registry: {e}"),
            Error::Wayland(e) => write!(f, "wayland: {e}"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

/// Something recorded between updates, applied at the next `update_start`.
#[derive(Debug, Clone)]
pub enum Pending {
    Input(Input),
    /// A window committed a size (`limen_window_v1.dimensions`), answering
    /// the proposal of `serial` (0: a size of its own). Which model input
    /// it becomes is the connection's to say (`crate::settle`).
    Committed {
        id: crate::model::WindowId,
        size: crate::geom::Size,
        serial: u32,
    },
    Action(victi_config::Action),
    /// An action a key binding ran (`bindings`): as [`Pending::Action`],
    /// and the pointer may follow the focus it moves (`[focus]
    /// warp_pointer`, `Input::KeyCommand`).
    Key(victi_config::Action),
    /// A script's binding or action (`crate::script`).
    Script(crate::script::Call),
    /// A touchpad gesture (`bindings::gesture`).
    Gesture(crate::bindings::gesture::GestureEvent),
    /// A held binding's repeated run (`bindings` module docs): dropped if
    /// the session locks before the update that would apply it.
    Repeat(crate::bindings::Bound),
}

/// How many of the model's last inputs the connection keeps for the log.
const RECENT: usize = 24;

/// The state file of `crate::resume_file`, as the connection keeps it.
#[derive(Default)]
struct Resuming {
    file: Option<crate::resume_file::ResumeFile>,
    /// What the previous metator kept, until the first update applies it.
    read: Option<crate::model::Resume>,
    written: Option<crate::model::Resume>,
    due: Option<Instant>,
    /// The mode a write was last asked for at once (`Wm::resume_changed`).
    mode_due: Option<crate::model::Mode>,
}

/// The window manager's state on one connection.
pub struct Wm {
    pub(crate) manager: LimenWindowManagerV1,
    pub(crate) mirror: Mirror,
    pub(crate) model: Model,
    pub(crate) bindings: KeyBindings,
    pub(crate) pending: Vec<Pending>,
    /// Everything newer than the first milestone (`wire.rs`).
    pub(crate) wire: Wire,
    /// What metator draws: frames, menu, switcher, overview (`chrome/`).
    pub(crate) chrome: Chrome,
    /// The scripts' side of the connection (`script/glue.rs`).
    pub(crate) script: crate::script::glue::Glue,
    /// Says, from a thread of its own, when the main loop (an update
    /// above all) runs too long, and in which step (`watchdog.rs`).
    pub(crate) watchdog: Watchdog,
    pub(crate) config: MetatorConfig,
    pending_config: Option<MetatorConfig>,
    pub(crate) spawn: Spawner,
    /// Starts what a plugin's script asked for ([`PluginSpawner`]).
    pub(crate) plugin_spawn: PluginSpawner,
    in_update: bool,
    /// Programs a binding (or a script) asked for during an update, started
    /// once the update's state is published: a program started by a key
    /// (`victi-shell msg launcher toggle`) that asks the socket at once must
    /// find the state of that key's update (where the pointer is), not the
    /// one before it.
    spawn_after: Vec<Start>,
    /// Updates finished so far.
    pub(crate) updates: u64,
    /// Where the remembered sizes and places (and the scripts' stores) go,
    /// and the versions written.
    state_file: Option<(PathBuf, (u64, u64))>,
    /// The state file a restarted metator reads (`crate::resume_file`):
    /// what was read from it, for the first update; what was written last;
    /// when the next write is due.
    resume: Resuming,
    /// The mirror's stacking order may differ from the compositor's: a node
    /// was made after the first update for a window placed before metator
    /// bound, which keeps its old place in the compositor's order. The next
    /// update states the whole order. (In the first update, nodes are made
    /// in the order windows were announced, which is their stacking order,
    /// so the mirror's order is the compositor's.)
    stack_unknown: bool,
    /// The model's last inputs, for the log when focus is found lost
    /// (`Model::focus_lost`), which is said once.
    recent: std::collections::VecDeque<Input>,
    focus_lost_said: bool,
    exit: Option<Exit>,
    /// The plugins' shortcuts the shell sent last (`plugin-keys`), until
    /// the next update registers them.
    pub(crate) plugin_keys: Option<Vec<(victi_config::Chord, String, String)>>,
    /// The plugins' key remap tables (`crate::remaps`).
    pub(crate) remaps: crate::remaps::Remaps,
}

impl Wm {
    fn new(
        manager: LimenWindowManagerV1,
        config: MetatorConfig,
        spawn: Spawner,
        chrome: Chrome,
        scripts: (crate::script::Settings, Vec<(String, String)>),
        wire: impl FnOnce(&mut Model) -> io::Result<Wire>,
    ) -> io::Result<Wm> {
        let mut model = Model::new(config::start_mode(&config), config::layout_params(&config));
        let (default_layout, cycle) = config::layouts(&config);
        model.set_layouts(default_layout, &cycle);
        model.set_snap(config::snap_settings(&config.stacking));
        model.set_named_workspaces(config::named_workspaces(&config.workspaces));
        model.set_fixed(config.fixed_workspaces.count as usize);
        model.set_remember(config.stacking.remember);
        // `[stacking] state_file`, else the one the environment names.
        let state_file = config::state_file(&config.stacking);
        if let Some(path) = &state_file {
            model.set_remembered(crate::state_file::load(path));
            tracing::info!("sizes and places of free windows kept in {}", path.display());
        }
        // The scripts, before the first update, with what they kept.
        let store = state_file
            .as_deref()
            .map(crate::state_file::load_scripts)
            .unwrap_or_default();
        let (settings, texts) = scripts;
        let scripts = if texts.is_empty() {
            crate::script::Scripts::new(settings, store)
        } else {
            let texts: Vec<(&str, &str)> = texts.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
            crate::script::Scripts::with_texts(settings, &texts, store)
        };
        model.set_scripts(Some(scripts));
        let mut wire = wire(&mut model)?;
        wire.corners.set_config(config::hot_corners(&config));
        wire.gestures
            .set_overview_fingers(config.overview.gesture_fingers.count());
        wire.clients.config_struts = config::struts(&config);
        Ok(Wm {
            manager,
            mirror: Mirror::default(),
            model,
            bindings: KeyBindings::new(config.bindings.clone()),
            pending: Vec::new(),
            wire,
            chrome,
            script: crate::script::glue::Glue::default(),
            watchdog: Watchdog::new(),
            plugin_keys: None,
            remaps: crate::remaps::Remaps::default(),
            config,
            pending_config: None,
            spawn,
            plugin_spawn: Box::new(actions::spawn_for_plugin),
            in_update: false,
            spawn_after: Vec::new(),
            updates: 0,
            state_file: state_file.map(|p| (p, (0, 0))),
            resume: Resuming::default(),
            stack_unknown: false,
            recent: std::collections::VecDeque::new(),
            focus_lost_said: false,
            exit: None,
        })
    }

    /// A new configuration from the watcher: kept until the next update,
    /// which is asked for.
    fn config_event(&mut self, event: ConfigEvent<MetatorConfig>) {
        match event {
            ConfigEvent::Updated(config) => {
                let current = self.pending_config.as_ref().unwrap_or(&self.config);
                if &config != current {
                    // Compiling the regular expressions of the rules is
                    // what victi-config leaves to us; a configuration they
                    // refuse is not applied, like any other invalid file.
                    let chrome = crate::chrome::settings::ChromeSettings::from_config(&config.frames);
                    match Policy::from_config(&config).and_then(|p| chrome.map(|c| (p, c))) {
                        Ok((policy, chrome)) => {
                            tracing::info!("configuration changed");
                            for note in &config.notices {
                                tracing::info!("metator.toml: {note}");
                            }
                            self.wire.pending_policy = Some(policy);
                            self.chrome_settings_changed(chrome);
                            self.pending_config = Some(config);
                            self.manager.update_dirty();
                        }
                        Err(e) => {
                            tracing::warn!("configuration not applied, keeping the last good one: {e}");
                        }
                    }
                }
            }
            ConfigEvent::Failed(e) => {
                tracing::warn!("configuration not applied, keeping the last good one: {e}");
            }
        }
    }

    /// One update: everything between `update_start` and `update_finish`.
    fn update(&mut self, qh: &QueueHandle<Wm>) {
        self.in_update = true;
        // A held binding's run waiting for this update is in `pending`.
        self.bindings.repeat_applied();
        self.watchdog.begin("update", "the configuration");

        if let Some(config) = self.pending_config.take() {
            self.apply_config(config, qh);
        }
        // A reload, script requests, timers; what the hooks compare with.
        self.watchdog.step("the scripts' start of the update");
        let before = self.scripts_begin();

        self.watchdog.step("the model's inputs");
        // The user did something: windows whose hints were held for
        // changing too often are taken again (`crate::hint_pace`).
        if self.pending.iter().any(|p| {
            matches!(
                p,
                Pending::Action(_)
                    | Pending::Key(_)
                    | Pending::Repeat(_)
                    | Pending::Gesture(_)
                    | Pending::Input(
                        Input::Command(_)
                            | Input::KeyCommand(_)
                            | Input::PointerBinding { .. }
                            | Input::PointerOpStarted { .. }
                    )
            )
        }) {
            self.wire.hint_pace.user_action();
        }
        self.sync_struts();
        for input in self.mirror.output_inputs() {
            self.model.apply(input);
        }
        self.feed();
        for pending in std::mem::take(&mut self.pending) {
            match pending {
                Pending::Input(_) | Pending::Committed { .. } => {
                    let input = match pending {
                        Pending::Input(input) => self.enrich(input),
                        Pending::Committed { id, size, serial } => self.committed(id, size, serial),
                        _ => unreachable!(),
                    };
                    let Some(input) = input else {
                        continue;
                    };
                    if self.recent.len() == RECENT {
                        self.recent.pop_front();
                    }
                    self.recent.push_back(input.clone());
                    self.model.apply(input);
                    for after in std::mem::take(&mut self.wire.after) {
                        self.model.apply(after);
                    }
                }
                Pending::Action(action) => self.run_action(action),
                Pending::Key(action) => self.run_action_from(action, true),
                Pending::Script(call) => self.scripts_call(&call),
                Pending::Gesture(event) => self.gesture_event(event),
                Pending::Repeat(crate::bindings::Bound::Action(action)) => self.run_action_from(action, true),
                Pending::Repeat(crate::bindings::Bound::Script(call)) => self.scripts_call(&call),
                Pending::Repeat(crate::bindings::Bound::Plugin { .. }) => {}
            }
        }
        // The first update brought back the windows the previous metator
        // left, by their tags, and which had focus: then what the state
        // file kept (with none, the layouts still take back their active
        // windows once the focus is known).
        if self.updates == 0 {
            let state = self.resume.read.take().unwrap_or_default();
            self.model.apply(Input::Resume(Box::new(state)));
        }
        // A hot corner whose dwell ended, or one the socket names.
        self.watchdog.step("the hot corners");
        self.corners_poll();
        // The scripts' hooks for what this update changed; their bindings.
        self.watchdog.step("the scripts' hooks");
        self.scripts_end(before, qh);
        self.plugin_keys_end(qh);
        self.watchdog.step("the targets");

        for (&id, seat) in &mut self.mirror.seats {
            if !seat.bindings_registered {
                self.bindings.register_seat(id, &seat.proxy, qh);
                seat.bindings_registered = true;
            }
        }

        self.watchdog.step("the focus");
        self.check_focus();
        // Outer boxes (frames included) become what the clients are told.
        let targets = self.model.targets();
        // The outgoing workspace's windows stay shown while it moves out
        // (frames included).
        self.watchdog.step("the workspaces' transitions");
        let targets = self.sync_switches(targets);
        self.watchdog.step("the frames' boxes");
        let targets = self.chrome_prepare(targets);
        self.watchdog.step("windows, stacking and focus");
        self.sync_strips(&targets, qh);
        self.sync_gesture();
        self.sync_hooks(&targets);
        // The overview's windows put where they start from, at once.
        self.zoom_jumps(&targets);
        self.sync_windows(&targets, qh);
        self.drop_strips();
        self.sync_stack(&targets);
        self.sync_focus(&targets);
        self.sync_remaps(&targets);
        self.sync_more(&targets, qh);
        self.watchdog.step("the model's effects");
        for effect in self.model.take_effects() {
            self.effect(effect);
        }
        let escape = self.overview_waits_for_keys();
        self.bindings.set_escape(escape);

        self.manager.update_finish();
        self.in_update = false;
        self.updates += 1;
        self.watchdog.end();
        self.watchdog.begin("main loop", "the state for the shell");
        self.publish_state();
        for (command, vars) in std::mem::take(&mut self.spawn_after) {
            (self.spawn)(&command, &vars);
        }
        self.watchdog.step("the scripts after the update");
        self.scripts_after();
        self.watchdog.step("the state file");
        self.save_state_file();
        self.resume_changed();
    }

    /// Nothing has focus while the focused output shows a window that can
    /// take it (`Model::focus_lost`; found in a soak run): that is a bug
    /// somewhere, said once with what led to it, and repaired (the window
    /// the workspace remembers takes focus).
    fn check_focus(&mut self) {
        let Some(id) = self.model.focus_lost() else {
            return;
        };
        if self.focus_lost_said {
            tracing::debug!("focus lost again, given to window {}", id.0);
        } else {
            self.focus_lost_said = true;
            let output = self
                .model
                .focused_output()
                .and_then(|o| self.model.outputs().iter().find(|x| x.id == o))
                .map(|o| o.key.clone());
            tracing::warn!(
                "nothing had focus while the focused output ({}) showed windows; window {} takes it (said once). The inputs before: {:?}",
                output.as_deref().unwrap_or("?"),
                id.0,
                self.recent
            );
        }
        self.model.repair_focus();
    }

    /// The state for a restarted metator changed: written a moment later
    /// (`resume_file::DEBOUNCE`), so a burst of changes is written once.
    fn resume_changed(&mut self) {
        if self.resume.file.is_none() || self.mode_due_now() || self.resume.due.is_some() {
            return;
        }
        let now = self.model.resume_state();
        if self.resume.written.as_ref() != Some(&now) {
            self.resume.due = Some(Instant::now() + crate::resume_file::DEBOUNCE);
        }
    }

    /// A new mode is written at once, as soon as the model has it (a
    /// binding or the socket's action, before the update that shows it):
    /// with no window, no tag carries it, and a metator that ends within the
    /// moment (killed, or thrown out by a protocol error before it could
    /// write at exit) left the old one. Whether it is due now.
    fn mode_due_now(&mut self) -> bool {
        if self.resume.file.is_none() {
            return false;
        }
        let mode = Some(self.model.mode());
        let written = self.resume.written.as_ref().and_then(|w| w.mode);
        if written != mode && self.resume.mode_due != mode {
            self.resume.mode_due = mode;
            self.resume.due = Some(Instant::now());
            return true;
        }
        false
    }

    /// How long the main loop may sleep before the state file is due.
    fn resume_timeout(&self) -> Option<Duration> {
        self.resume.due.map(|at| at.saturating_duration_since(Instant::now()))
    }

    /// Writes the state file when it is due (and now, with `force`).
    fn write_resume(&mut self, force: bool) {
        self.mode_due_now();
        let due = self.resume.due.is_some_and(|at| at <= Instant::now());
        if !(due || (force && self.resume.due.is_some())) {
            return;
        }
        self.resume.due = None;
        let Some(file) = &self.resume.file else {
            return;
        };
        let now = self.model.resume_state();
        if self.resume.written.as_ref() == Some(&now) {
            return;
        }
        match file.write(&now) {
            Ok(()) => self.resume.written = Some(now),
            Err(e) => tracing::warn!("state file {}: not written ({e})", file.path.display()),
        }
    }

    /// The variables that say a program started now was started from the
    /// focused output ([`crate::launch`]); none without an output.
    fn launch_vars(&self) -> Vec<(String, String)> {
        let focused = self.model.focused_output();
        self.model
            .outputs()
            .iter()
            .find(|o| Some(o.id) == focused)
            .map(|o| crate::launch::vars(&o.key, std::time::SystemTime::now()))
            .unwrap_or_default()
    }

    /// Runs an action (a binding's, the socket's, a script's).
    pub(crate) fn run_action(&mut self, action: victi_config::Action) {
        self.run_action_from(action, false);
    }

    /// Runs an action; `keys`: a key binding ran it, so a model command is
    /// [`Input::KeyCommand`] (the pointer may follow the focus it moves).
    pub(crate) fn run_action_from(&mut self, action: victi_config::Action, keys: bool) {
        let command_input = |command| {
            if keys {
                Input::KeyCommand(command)
            } else {
                Input::Command(command)
            }
        };
        match actions::dispatch(&action) {
            actions::Dispatch::Model(command) => self.model.apply(command_input(command)),
            // Started from the focused output, as it is now: its windows
            // open there (`crate::launch`), even if the focus moves before
            // they come.
            actions::Dispatch::Spawn(command) => {
                let vars = self.launch_vars();
                if self.in_update {
                    self.spawn_after.push((command, vars));
                } else {
                    (self.spawn)(&command, &vars);
                }
            }
            actions::Dispatch::Chrome(action) => self.chrome_action(action, None),
            actions::Dispatch::Named(named) => {
                if let Some(command) = actions::resolve(&self.model, &named) {
                    self.model.apply(command_input(command));
                }
            }
            actions::Dispatch::ShortcutsInhibitor => {
                // Update state: sent in this update (`sync_more`), or in
                // the next one when this runs after it.
                self.wire.toggle_inhibitor = true;
                if !self.in_update {
                    self.manager.update_dirty();
                }
            }
            actions::Dispatch::KeyboardLayout(choice) => {
                // Update state: sent in this update (`sync_more`), or in
                // the next one when this runs after it.
                self.wire.switch_layout = Some(choice);
                if !self.in_update {
                    self.manager.update_dirty();
                }
            }
        }
    }

    /// Writes the remembered sizes and places and the scripts' stores
    /// when they changed.
    fn save_state_file(&mut self) {
        let Some((path, written)) = &mut self.state_file else {
            return;
        };
        let (store, store_version) = self.model.scripts().map(|s| s.store()).unwrap_or_default();
        let version = (self.model.remembered_version(), store_version);
        if *written != version {
            *written = version;
            if let Err(e) = crate::state_file::save_all(path, self.model.remembered(), &store) {
                tracing::warn!("state file {}: not written ({e})", path.display());
            }
        }
    }

    fn apply_config(&mut self, config: MetatorConfig, qh: &QueueHandle<Wm>) {
        self.wire.corners.set_config(config::hot_corners(&config));
        self.wire
            .gestures
            .set_overview_fingers(config.overview.gesture_fingers.count());
        if config.columns != self.config.columns || config.layout != self.config.layout {
            self.model.apply(Input::Params(config::layout_params(&config)));
        }
        if config.layout.default != self.config.layout.default || config.layout.cycle != self.config.layout.cycle {
            let (default_layout, cycle) = config::layouts(&config);
            self.model.set_layouts(default_layout, &cycle);
        }
        // Another mode written in the file is a switch now (Settings writes
        // it); the same mode leaves the one the keys chose.
        if config.mode != self.config.mode {
            self.model
                .apply(Input::Command(crate::model::Command::SetMode(config::start_mode(
                    &config,
                ))));
        }
        if config.stacking != self.config.stacking {
            self.model.set_snap(config::snap_settings(&config.stacking));
            self.model.set_remember(config.stacking.remember);
            let file = config::state_file(&config.stacking);
            if file != self.state_file.as_ref().map(|(path, _)| path.clone()) {
                if let Some(path) = &file {
                    // What is there is what to remember; what is not is
                    // written to it with the next change.
                    let kept = crate::state_file::load(path);
                    if !kept.is_empty() {
                        self.model.set_remembered(kept);
                    }
                    tracing::info!("sizes and places of free windows kept in {}", path.display());
                }
                self.state_file = file.map(|path| (path, (0, 0)));
            }
        }
        if config.workspaces != self.config.workspaces {
            self.model
                .set_named_workspaces(config::named_workspaces(&config.workspaces));
        }
        if config.fixed_workspaces != self.config.fixed_workspaces {
            self.model.set_fixed(config.fixed_workspaces.count as usize);
        }
        self.wire.clients.config_struts = config::struts(&config);
        if config.bindings != self.config.bindings {
            let seats = self.mirror.seats.iter().map(|(&id, seat)| (id, &seat.proxy));
            self.bindings.replace(config.bindings.clone(), seats, qh);
        }
        // `mode` is the mode at start; a running session keeps its own.
        self.config = config;
    }

    /// Switching workspace (`crate::switch_motion`): what each output shows
    /// now against the last update, how a switch is drawn (limen.toml's
    /// `[motion] workspace`, none with reduced motion), and the outgoing
    /// workspace's windows kept shown while it moves out.
    fn sync_switches(&mut self, mut targets: Targets) -> Targets {
        use crate::switch_motion::{Kind, Params, Seen};
        let params = Params::from_config(&self.wire.motion, self.chrome_appearance());
        if params.kind != self.wire.switch_params.kind {
            tracing::info!("switching workspace: {:?}", params.kind);
            if params.kind == Kind::None {
                self.wire.switches.cut_all();
            }
        }
        let params = self.look_switch(params);
        self.wire.switch_params = params;
        // The overview lays the windows out itself: a switch while it is
        // open (or in the update that closes it) is a cut.
        let overview = self.chrome_overview_output();
        let mut quiet: Vec<_> = overview.into_iter().chain(self.wire.overview_was).collect();
        self.wire.overview_was = overview;
        // The overview of every workspace: on every output.
        let zoom = self.zoom_active();
        if zoom || self.wire.zoom_was {
            quiet.extend(self.model.outputs().iter().map(|o| o.id));
        }
        self.wire.zoom_was = zoom;
        let seen: Vec<Seen> = self
            .model
            .outputs()
            .iter()
            .filter_map(|o| {
                let active = o.workspaces.get(o.active)?.id;
                let g = o.geometry;
                // Far enough that every window of the two workspaces is out
                // of sight: the output's height, more for windows past its
                // top or bottom edge.
                let mut distance = g.h;
                for (id, target) in &targets.windows {
                    let Some(r) = target.rect else { continue };
                    if self
                        .model
                        .window(*id)
                        .is_some_and(|w| o.workspaces.iter().any(|ws| ws.id == w.workspace))
                    {
                        distance = distance.max(r.y + r.h - g.y).max(g.y + g.h - r.y);
                    }
                }
                Some(Seen {
                    output: o.id,
                    workspaces: o.workspaces.iter().map(|w| w.id).collect(),
                    active,
                    // (And a little more: an outgoing workspace counts as
                    // gone within a pixel of out of sight.)
                    distance: f64::from(distance) + 2.0,
                    quiet: quiet.contains(&o.id),
                })
            })
            .collect();
        let now = self.wire.now();
        for start in self.wire.switches.observe(now, &seen, params) {
            tracing::debug!(
                "switch on output {}: workspace {} → {} ({:?}, {})",
                start.output.0,
                start.from.0,
                start.to.0,
                start.kind,
                start.direction
            );
            let shown: Vec<WindowId> = self
                .mirror
                .windows
                .iter()
                .filter(|(id, w)| w.sent.visible && self.model.window(**id).is_some_and(|m| m.workspace == start.from))
                .map(|(id, _)| *id)
                .collect();
            self.wire.switches.hold(start.from, shown);
        }
        for (id, target) in targets.windows.iter_mut() {
            if !target.visible
                && let Some(w) = self.model.window(*id)
                && !w.minimized
                && self.wire.switches.held(w.workspace, *id)
            {
                target.visible = true;
            }
        }
        targets
    }

    /// When the main loop should start an update to end the transition
    /// under way (its spring arrived): how long from now, or `None`.
    pub(crate) fn switch_timeout(&mut self) -> Option<Duration> {
        let due = self.wire.switches.due()?;
        let now = self.wire.now();
        if due <= now {
            if self.wire.switch_asked != Some(due) {
                self.wire.switch_asked = Some(due);
                self.manager.update_dirty();
            }
            return None;
        }
        Some(due - now)
    }

    /// Each workspace's strip as a group node (`limen_window_manager_v1.
    /// get_group`): placed at the strip's scroll, so scrolling moves the
    /// group and not each window, and confined to its output's usable area
    /// (`set_output`), so a column past the edge is cut there and drawn on
    /// no other output, also while it moves. An output whose bar is hidden
    /// (`Targets::cover`: the overview is open there, its windows laid out
    /// over it, or a fullscreen window of the strip covers it) confines its
    /// strips to the whole output. A workspace without an output is
    /// confined to nothing.
    ///
    /// Each workspace also has a group for its free windows (at 0, 0, and
    /// confined to nothing at rest), so that a switch of workspace moves
    /// all of its windows by moving its two groups (`crate::switch_motion`):
    /// both are offset by the workspace's slide, and confined to the whole
    /// output while it moves. A slide's start (and its return to rest once
    /// out of sight) puts both groups there at once: a moment of direct mode.
    fn sync_strips(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        use crate::switch_motion::Kind;
        let mut jumps: Vec<(crate::model::WorkspaceId, f64)> = Vec::new();
        for (ws, kind, value) in self.wire.switches.take_jumps() {
            match kind {
                Kind::Slide => jumps.push((ws, value)),
                _ => self.wire.fade_jumps.push((ws, value)),
            }
        }
        for (ws, kind) in self.wire.switches.take_arrived() {
            match kind {
                Kind::Slide => jumps.push((ws, 0.0)),
                // Hidden in this update: their opacity back at once.
                _ => self.wire.fade_jumps.push((ws, 1.0)),
            }
        }
        let held = self.wire.gestures.held.map(|(ws, _)| ws);
        let zoom = self.zoom_active();
        // Workspaces with free windows: their group is made when needed.
        let free_windows: std::collections::BTreeSet<_> = targets.windows.values().filter_map(|t| t.slides).collect();
        for (&ws, strip) in &targets.strips {
            let moving = self.wire.switches.is_moving(ws);
            let slide = self.wire.switches.slide_target(ws).round() as i32;
            let jump = jumps.iter().find(|(w, _)| *w == ws).map(|(_, v)| v.round());
            for free in [false, true] {
                let key = GroupKey { ws, free };
                if free && !free_windows.contains(&ws) && !self.wire.groups.contains_key(&key) {
                    continue;
                }
                let group = self.wire.groups.entry(key).or_insert_with(|| {
                    let node = self.manager.get_group(qh, ());
                    let spring = motion::WINDOW;
                    node.set_motion_spring(Property::Position, spring.stiffness, spring.damping_ratio);
                    Group {
                        node,
                        offset: None,
                        slid: 0,
                        spring: None,
                        confined: None,
                    }
                });
                // The frame its members' positions are relative to.
                let frame = if free { Point::new(0, 0) } else { strip.offset };
                // A workspace's switch moves with the spring of `[motion]`
                // (which a look sets); scrolling with the window spring.
                let spring = if moving {
                    self.wire.switch_params.spring
                } else {
                    motion::WINDOW
                };
                if group.spring != Some(spring) && (moving || group.spring.is_some()) {
                    group
                        .node
                        .set_motion_spring(Property::Position, spring.stiffness, spring.damping_ratio);
                    group.spring = Some(spring);
                }
                if let Some(value) = jump
                    && !(held == Some(ws) && !free)
                {
                    // Where the slide starts (or rest, out of sight), at once.
                    group.node.begin_direct();
                    group
                        .node
                        .set_direct_position(f64::from(frame.x), f64::from(frame.y) + value);
                    group.node.end_direct(0.0, 0.0);
                    group.offset = None;
                }
                if group.offset != Some(frame) || group.slid != slide {
                    group.node.set_position(frame.x, frame.y + slide);
                    group.offset = Some(frame);
                    group.slid = slide;
                }
                // The overview zooms the workspaces over the whole output,
                // and keeps each output's to itself.
                let area = if moving || zoom || targets.cover.contains(&strip.output) {
                    ConfineArea::Output
                } else {
                    ConfineArea::UsableArea
                };
                // Free windows are confined only while their workspace moves
                // (or the overview has it).
                let confined = (!free || moving || zoom).then_some((strip.output, area));
                if group.confined != confined {
                    match confined.and_then(|(o, _)| self.mirror.outputs.get(&o)) {
                        Some(output) => {
                            group.node.set_output(Some(&output.proxy), area);
                            group.confined = confined;
                        }
                        None if confined.is_none() => {
                            group.node.set_output(None, ConfineArea::UsableArea);
                            group.confined = None;
                        }
                        None => {}
                    }
                }
            }
        }
        // A workspace that left its output (it is kept without one).
        for (key, group) in &mut self.wire.groups {
            if !targets.strips.contains_key(&key.ws) && group.confined.is_some() {
                group.node.set_output(None, ConfineArea::UsableArea);
                group.confined = None;
            }
        }
    }

    /// Groups of workspaces that no longer exist go (after their windows
    /// left them in this update).
    fn drop_strips(&mut self) {
        let gone: Vec<_> = self
            .wire
            .groups
            .keys()
            .copied()
            .filter(|key| self.model.workspace(key.ws).is_none())
            .collect();
        for key in gone {
            let in_use = self.mirror.windows.values().any(|w| w.sent.group == Some(key));
            if !in_use && let Some(group) = self.wire.groups.remove(&key) {
                group.node.destroy();
            }
        }
    }

    fn sync_windows(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        let offset_of = |groups: &std::collections::BTreeMap<GroupKey, Group>, key: Option<GroupKey>| {
            key.and_then(|key| groups.get(&key))
                .and_then(|g| g.offset)
                .unwrap_or_default()
        };
        // Where a workspace's slide has its groups now (0 at rest).
        let now = self.wire.now();
        let switches = &self.wire.switches;
        let slide_of = |key: Option<GroupKey>| key.map_or(0, |k| switches.slide_now(k.ws, now).round() as i32);
        for (id, window) in &mut self.mirror.windows {
            let Some(target) = targets.windows.get(id) else {
                continue;
            };
            if window.node.is_none() {
                window.node = Some(create_node(window, qh));
                window.sent = Sent::for_new_node(window.current.as_ref());
                if let Some(current) = window.current
                    && let Some(node) = &window.node
                {
                    // The node keeps the scale, opacity and clip the previous
                    // window manager left (the overview's, a frame's); what
                    // metator sends assumes 1, 1 and none.
                    if current.scale != 1.0 {
                        node.set_scale(1.0);
                    }
                    if current.opacity != 1.0 {
                        node.set_opacity(1.0);
                    }
                    if current.clip.is_some() {
                        node.set_clip(0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0);
                    }
                }
                if window.current.is_some() && self.updates > 0 {
                    self.stack_unknown = true;
                }
                self.mirror.stack.push(*id);
            }
            let node = window.node.as_ref().expect("node was just created");
            // Into its workspace's strip, or out of it (dragged, floating,
            // fullscreen): the node's own position is then in another frame
            // of reference, and is moved there without moving on screen.
            // Its strip, else its workspace's free windows' group.
            let group = target
                .strip
                .map(|ws| GroupKey { ws, free: false })
                .or(target.slides.map(|ws| GroupKey { ws, free: true }))
                .filter(|key| self.wire.groups.contains_key(key));
            if window.sent.group != group {
                let before = offset_of(&self.wire.groups, window.sent.group);
                let after = offset_of(&self.wire.groups, group);
                node.set_group(group.and_then(|key| self.wire.groups.get(&key)).map(|g| &g.node));
                // A window shown before and after stays where it is drawn
                // while the workspaces slide (moved to the next workspace and
                // followed there).
                let slid = if window.sent.visible && target.visible {
                    slide_of(window.sent.group) - slide_of(group)
                } else {
                    0
                };
                window.sent.group = group;
                let (dx, dy) = (before.x - after.x, before.y - after.y + slid);
                if (dx, dy) != (0, 0) {
                    if self.wire.direct.contains(id) {
                        // Dropped (or still held): where it is held, in the
                        // new frame.
                        if let Some(&(x, y)) = self.wire.last_direct.get(id) {
                            let (x, y) = (x + f64::from(dx), y + f64::from(dy));
                            node.set_direct_position(x, y);
                            self.wire.last_direct.insert(*id, (x, y));
                        }
                    } else if let Some(at) = window.sent.position {
                        // Where it is drawn now, in the new frame (a moment
                        // of direct mode sets the node's current position
                        // without moving it on screen); its target below
                        // then moves it on with its spring.
                        node.begin_direct();
                        node.set_direct_position(f64::from(at.x + dx), f64::from(at.y + dy));
                        node.end_direct(0.0, 0.0);
                        // Its target is still the one in the old frame (a
                        // group left or destroyed added its position to
                        // it): the target is sent below even where it is
                        // where the node now is, or the node springs to the
                        // old one (a fullscreen window at the output's
                        // corner, taken over by a restarted metator, went
                        // off by the strip's scroll).
                        window.sent.position = None;
                    }
                }
            }
            let origin_offset = offset_of(&self.wire.groups, group);
            if let Some(rect) = target.rect {
                let at = Point::new(rect.x - origin_offset.x, rect.y - origin_offset.y);
                if window.sent.position != Some(at) {
                    node.set_position(at.x, at.y);
                    window.sent.position = Some(at);
                }
                if window.sent.proposed != Some(rect.size()) {
                    let serial = self.wire.serials.next_serial();
                    window.proxy.propose_size(rect.w.max(0), rect.h.max(0), serial);
                    window.sent.proposed = Some(rect.size());
                    self.wire.proposals.entry(*id).or_default().proposed(serial);
                }
            }
            let states = wire::states_for(target, self.mirror.capabilities);
            if window.sent.states != Some(states.bits()) {
                window.proxy.set_states(states);
                window.sent.states = Some(states.bits());
            }
            if window.sent.visible != target.visible {
                if target.visible {
                    node.show();
                } else {
                    node.hide();
                }
                window.sent.visible = target.visible;
            }
        }
    }

    /// Brings the compositor's stacking order to the target order: every
    /// node from the first one out of place upwards is put on top, in order
    /// (every node, if the order is not known; see `stack_unknown`).
    fn sync_stack(&mut self, targets: &Targets) {
        let wanted: Vec<_> = targets
            .stack
            .iter()
            .copied()
            .filter(|id| self.mirror.stack.contains(id))
            .collect();
        let first_wrong = if std::mem::take(&mut self.stack_unknown) {
            0
        } else {
            wanted
                .iter()
                .zip(&self.mirror.stack)
                .position(|(a, b)| a != b)
                .unwrap_or(wanted.len().min(self.mirror.stack.len()))
        };
        for id in &wanted[first_wrong..] {
            if let Some(node) = self.mirror.windows.get(id).and_then(|w| w.node.as_ref()) {
                node.place_top();
            }
        }
        if first_wrong < wanted.len() {
            self.mirror.stack = wanted;
        }
    }

    fn sync_focus(&mut self, targets: &Targets) {
        // The switcher, the overview or the menu has the keyboard: the
        // focused window gets it when they give it back.
        if self.chrome_has_keyboard() {
            return;
        }
        let focus = targets.focus.filter(|id| self.mirror.windows.contains_key(id));
        for seat in self.mirror.seats.values_mut() {
            if seat.sent_focus == Some(focus) {
                continue;
            }
            match focus.and_then(|id| self.mirror.windows.get(&id)) {
                Some(window) => seat.proxy.focus_window(&window.proxy),
                None => seat.proxy.clear_focus(),
            }
            seat.sent_focus = Some(focus);
        }
    }

    /// Destroys every object, after `finished`.
    fn teardown(&mut self) {
        self.chrome_teardown();
        self.bindings.destroy_all();
        self.wire_teardown();
        let windows: Vec<_> = self.mirror.windows.keys().copied().collect();
        for id in windows {
            self.mirror.remove_window(id);
        }
        let outputs: Vec<_> = self.mirror.outputs.keys().copied().collect();
        for id in outputs {
            self.mirror.remove_output(id);
        }
        let seats: Vec<_> = self.mirror.seats.keys().copied().collect();
        for id in seats {
            self.mirror.remove_seat(id);
        }
        let layers: Vec<_> = self.mirror.layers.keys().copied().collect();
        for id in layers {
            self.mirror.remove_layer(id);
        }
        self.manager.destroy();
    }
}

/// One of a workspace's two groups: its strip of columns, or its free
/// windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroupKey {
    pub ws: crate::model::WorkspaceId,
    pub free: bool,
}

impl GroupKey {
    pub fn strip(ws: crate::model::WorkspaceId) -> GroupKey {
        GroupKey { ws, free: false }
    }
}

/// A workspace's group: its node, the frame its members' positions were
/// sent relative to (the strip's scroll; 0, 0 for free windows), the slide
/// sent on top of it, the spring it moves with when not the window
/// spring, and the output (and area) it was confined to.
pub(crate) struct Group {
    pub(crate) node: LimenNodeV1,
    pub(crate) offset: Option<Point>,
    pub(crate) slid: i32,
    pub(crate) spring: Option<motion::Spring>,
    pub(crate) confined: Option<(crate::model::OutputId, ConfineArea)>,
}

/// Creates a window's node and gives it the window spring.
fn create_node(window: &MirrorWindow, qh: &QueueHandle<Wm>) -> LimenNodeV1 {
    let node = window.proxy.get_node(qh, ());
    let spring = motion::WINDOW;
    node.set_motion_spring(
        Property::Position | Property::Size,
        spring.stiffness,
        spring.damping_ratio,
    );
    // The window's frame, if it gets one, is made in the same update by
    // `chrome::sync_frames`, once the node exists.
    node
}

impl wayland_client::Dispatch<LimenWindowManagerV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        _: &LimenWindowManagerV1,
        event: limen_window_manager_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        use limen_window_manager_v1::Event;

        match event {
            Event::Capabilities { capabilities } => {
                let bits = match capabilities {
                    wayland_client::WEnum::Value(c) => c.bits(),
                    wayland_client::WEnum::Unknown(bits) => bits,
                };
                tracing::debug!("the compositor's capabilities: {bits:#x}");
                wm.mirror.capabilities = bits;
                wm.wire
                    .corners
                    .set_available(bits & limen_window_manager_v1::Capabilities::PointerRegions.bits() != 0);
                // Each output's transform and modes for the shell's state,
                // and taskbars' requests as such (`crate::clients`).
                use limen_window_manager_v1::Capabilities as C;
                // And the windows being shared, to mark them
                // (`[effects] shadow_cast`), and how many captures are live,
                // for the shell's privacy indicator.
                let wanted = C::OutputDetails
                    | C::ToplevelManagement
                    | C::EffectHooks
                    | C::KeyRemaps
                    | C::CaptureIdentifiers
                    | C::CaptureMarks
                    | C::CaptureState;
                wm.bindings.set_wheel_able(bits & C::WheelBindings.bits() != 0);
                let have = C::from_bits_truncate(bits) & wanted;
                if !have.is_empty() {
                    wm.manager.enable_features(have);
                }
            }
            Event::Window { id } => {
                let id = wm.mirror.add_window(id);
                wm.pending.push(Pending::Input(Input::WindowAdded { id }));
            }
            Event::Output { id } => {
                wm.mirror.add_output(id);
            }
            Event::Seat { id } => {
                wm.mirror.add_seat(id);
            }
            Event::Layer { id } => {
                wm.mirror.add_layer(id);
            }
            Event::UpdateStart => {
                if wm.in_update {
                    tracing::warn!("update_start during an update; ignored");
                    return;
                }
                wm.update(qh);
            }
            Event::Finished => {
                tracing::info!("the compositor has finished with this window manager");
                wm.exit = Some(Exit::Finished);
            }
            Event::Bell { window } => {
                let id = window.as_ref().and_then(|w| wm.mirror.window_id(&w.id()));
                wm.bell(id);
            }
            Event::SessionLocked => {
                tracing::info!("session locked");
                // A repeat's run already queued for the update that brings
                // this event is not applied behind the lock
                // (found in a soak run), unless its binding works at the lock screen.
                if !wm.bindings.set_locked(true) {
                    wm.pending.retain(|p| !matches!(p, Pending::Repeat(_)));
                }
            }
            Event::EffectHooks { hooks } => {
                tracing::debug!("the look's effects ready at hooks {hooks:#x}");
                wm.wire.hooks.ready = hooks;
            }
            Event::SessionUnlocked => {
                tracing::info!("session unlocked");
                wm.bindings.set_locked(false);
            }
            Event::ScreenCapture { outputs, windows } => {
                tracing::debug!("captures live: {outputs} of outputs, {windows} of windows");
                wm.mirror.capture = [outputs, windows];
            }
            other => tracing::debug!("manager: ignored {other:?}"),
        }
    }

    wayland_client::event_created_child!(Wm, LimenWindowManagerV1, [
        limen_window_manager_v1::EVT_WINDOW_OPCODE => (LimenWindowV1, ()),
        limen_window_manager_v1::EVT_OUTPUT_OPCODE => (LimenOutputV1, ()),
        limen_window_manager_v1::EVT_SEAT_OPCODE => (LimenSeatV1, ()),
        limen_window_manager_v1::EVT_LAYER_OPCODE => (LimenLayerV1, ()),
    ]);
}

impl wayland_client::Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wm {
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

wayland_client::delegate_noop!(Wm: LimenDecorationV1);
wayland_client::delegate_noop!(Wm: LimenShellSurfaceV1);

/// Forwards configuration events to the main loop and wakes it through a
/// socket.
struct ConfigFeed {
    events: Receiver<ConfigEvent<MetatorConfig>>,
    wake: UnixStream,
}

fn feed(source: Receiver<ConfigEvent<MetatorConfig>>) -> io::Result<ConfigFeed> {
    let (wake, mut waker) = UnixStream::pair()?;
    wake.set_nonblocking(true)?;
    let (tx, events) = mpsc::channel();
    thread::Builder::new().name("metator-config".into()).spawn(move || {
        for event in source {
            if tx.send(event).is_err() || waker.write_all(&[1]).is_err() {
                return;
            }
        }
    })?;
    Ok(ConfigFeed { events, wake })
}

/// An I/O error on the Wayland socket means the compositor is gone; a
/// protocol error is an error.
/// The compositor connection's descriptor, for [`connection_gone`].
static CONNECTION_FD: AtomicI32 = AtomicI32::new(-1);
/// [`run`] saw the connection go.
static GONE: AtomicBool = AtomicBool::new(false);

/// Whether metator's connection to the compositor is gone: closed, or
/// ended by a protocol error. What a scene's thread that fails now fails
/// of; read without a lock, from any thread (`main.rs`'s panic hook).
pub fn connection_gone() -> bool {
    if GONE.load(Ordering::SeqCst) {
        return true;
    }
    let fd = CONNECTION_FD.load(Ordering::SeqCst);
    if fd < 0 {
        return false;
    }
    // SAFETY: the descriptor is the connection's for as long as `run`
    // runs; polling it with no events and no wait only reads its state.
    let mut p = libc::pollfd {
        fd,
        events: 0,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut p, 1, 0) };
    ready == 1 && p.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
}

fn closed_or_error(e: WaylandError) -> Result<Exit, Error> {
    match e {
        WaylandError::Io(e) => {
            tracing::info!("connection closed: {e}");
            Ok(Exit::Disconnected)
        }
        e => Err(Error::Wayland(e)),
    }
}

fn dispatch_error(e: DispatchError) -> Result<Exit, Error> {
    match e {
        DispatchError::Backend(e) => closed_or_error(e),
        DispatchError::BadMessage { .. } => Err(Error::Io(io::Error::new(io::ErrorKind::InvalidData, e.to_string()))),
    }
}

/// Binds the window-management global at this metator's revision, and only
/// if the compositor advertises it at that version or a later one (a later
/// limen refuses the bind with its `revision` error, whose message says so).
/// A global of an earlier revision is not bound: binding at a version above
/// the advertised one would end the connection with a registry error that
/// says nothing about revisions.
fn bind_window_manager(globals: &GlobalList, qh: &QueueHandle<Wm>) -> Result<LimenWindowManagerV1, Error> {
    use limen_protocols::window_management::REVISION;
    let advertised = globals.contents().with_list(|list| {
        list.iter()
            .filter(|g| g.interface == "limen_window_manager_v1")
            .map(|g| g.version)
            .max()
    });
    if let Some(version) = advertised
        && version < REVISION
    {
        return Err(Error::EarlierRevision(version));
    }
    globals
        .bind(qh, REVISION..=REVISION, ())
        .map_err(Error::NoWindowManagement)
}

/// Runs the window manager on a connection until the compositor is done
/// with it.
pub fn run(conn: Connection, options: Options) -> Result<Exit, Error> {
    let (globals, mut queue) = registry_queue_init::<Wm>(&conn).map_err(Error::Registry)?;
    let qh = queue.handle();
    let manager = bind_window_manager(&globals, &qh)?;
    tracing::info!(
        "bound limen_window_manager_v1, revision {}",
        limen_protocols::window_management::REVISION
    );

    let policy = Policy::from_config(&options.config).unwrap_or_else(|e| {
        tracing::warn!("{e}; using the default rules, focus and pointer settings");
        Policy::default()
    });
    let wire_options = WireOptions {
        policy,
        ipc_socket: options.ipc_socket,
    };
    let chrome = Chrome::new(&globals, &qh, &conn, options.chrome);
    let scripts = (options.scripts, options.script_texts);
    let mut wm = Wm::new(manager, options.config, options.spawn, chrome, scripts, |model| {
        Wire::new(globals, wire_options, model)
    })
    .map_err(Error::Io)?;
    wm.plugin_spawn = options.plugin_spawn;
    if let Some(file) = options.resume_file {
        wm.resume.read = file.load();
        // What it says now is what it said: nothing to write until a change.
        wm.resume.written = wm.resume.read.clone();
        wm.resume.file = Some(file);
    }
    wm.chrome_start_watchers();
    wm.wire.motion = options.motion;
    if let Some(events) = options.motion_events
        && let Ok(sender) = wm.wire.inbox_sender()
    {
        let started = std::thread::Builder::new()
            .name("metator-motion".into())
            .spawn(move || {
                for e in events {
                    if !sender.send(crate::inbox::Inbound::Motion(Box::new(e))) {
                        return;
                    }
                }
            });
        if let Err(e) = started {
            tracing::warn!("limen.toml's [motion] will not apply live: {e}");
        }
    }
    if let Some(scripts) = wm.model.scripts().cloned() {
        wm.script = crate::script::glue::Glue::start(&scripts, || wm.wire.inbox_sender());
    }
    let mut feed = options.config_events.map(feed).transpose().map_err(Error::Io)?;

    // Where to look whether the connection is gone (`connection_gone`).
    CONNECTION_FD.store(conn.backend().poll_fd().as_raw_fd(), Ordering::SeqCst);
    let bell = QueueBell::new().map_err(Error::Io)?;
    let waker = std::task::Waker::from(bell.clone());
    let loop_pause = options.loop_pause;
    let mut serve = || -> Result<Exit, Error> {
        loop {
            // Watched up to the wait for something to happen: everything
            // else of the loop holds up the next update as much as an update
            // does (preparing a read waits for another thread's read of the
            // connection to be dispatched).
            wm.watchdog.begin("main loop", "the compositor's events");
            // Everything in the queue, then the bell rings for what another
            // thread's read puts there from now on (`QueueBell`).
            bell.drain();
            let mut cx = std::task::Context::from_waker(&waker);
            if let std::task::Poll::Ready(Err(e)) = queue.poll_dispatch_pending(&mut cx, &mut wm) {
                wm.watchdog.end();
                return dispatch_error(e);
            }
            // A held binding's run, once the events read are dispatched: a
            // `session_locked` read with them is known first.
            wm.watchdog.step("a held binding, the state file");
            wm.repeat_binding();
            wm.write_resume(false);
            if let Some(exit) = wm.exit {
                wm.watchdog.end();
                wm.write_resume(true);
                wm.teardown();
                let _ = conn.flush();
                return Ok(exit);
            }

            // When a workspace's transition arrives (an update asked for at
            // once, if it has: sent with the rest below).
            let switch = wm.switch_timeout();
            wm.watchdog.step("sending the requests");
            let mut want_write = false;
            match conn.flush() {
                Ok(()) => {}
                Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => want_write = true,
                Err(e) => {
                    wm.watchdog.end();
                    return closed_or_error(e);
                }
            }

            if let Some(pause) = loop_pause {
                std::thread::sleep(pause);
            }
            wm.watchdog.step("preparing to read the compositor's events");
            let guard = queue.prepare_read();
            wm.watchdog.end();
            let Some(guard) = guard else {
                continue;
            };
            let (wayland_ready, wake_ready, inbox_ready, chrome_ready) = {
                let mut flags = PollFlags::IN;
                if want_write {
                    flags |= PollFlags::OUT;
                }
                let mut fds = vec![
                    PollFd::from_borrowed_fd(guard.connection_fd(), flags),
                    PollFd::from_borrowed_fd(wm.wire.inbox_fd(), PollFlags::IN),
                    // Events another thread read for the main queue.
                    PollFd::from_borrowed_fd(bell.0.as_fd(), PollFlags::IN),
                ];
                let chrome_at = wm.chrome.fd().map(|fd| {
                    fds.push(PollFd::from_borrowed_fd(fd, PollFlags::IN));
                    fds.len() - 1
                });
                let chrome_wake_at = wm.chrome.wake_fd().map(|fd| {
                    fds.push(PollFd::from_borrowed_fd(fd, PollFlags::IN));
                    fds.len() - 1
                });
                let feed_at = feed.as_ref().map(|feed| {
                    fds.push(PollFd::from_borrowed_fd(feed.wake.as_fd(), PollFlags::IN));
                    fds.len() - 1
                });
                // Until the state file is due, or a held binding's next
                // run, at the latest.
                let repeat = wm
                    .bindings
                    .repeat_due()
                    .map(|at| at.saturating_duration_since(Instant::now()));
                // Or a window whose hints are held is quiet long enough.
                let hints = wm.wire.hint_pace.due().map(|at| at.saturating_sub(wm.wire.now()));
                // Or the pointer has rested in a hot corner long enough.
                let corner = wm
                    .wire
                    .corners
                    .due()
                    .map(|at| at.saturating_duration_since(Instant::now()));
                // Or a workspace's transition arrives (`switch`).
                let timeout = [wm.resume_timeout(), repeat, hints, corner, switch]
                    .into_iter()
                    .flatten()
                    .min();
                let timeout = timeout.map(|d| rustix::event::Timespec {
                    tv_sec: d.as_secs() as _,
                    tv_nsec: d.subsec_nanos() as _,
                });
                match poll(&mut fds, timeout.as_ref()) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(e) => return Err(Error::Io(e.into())),
                }
                let wayland = fds[0].revents();
                let inbox = !fds[1].revents().is_empty();
                let wake = feed_at.is_some_and(|i| !fds[i].revents().is_empty());
                let chrome = chrome_at
                    .into_iter()
                    .chain(chrome_wake_at)
                    .any(|i| !fds[i].revents().is_empty());
                (
                    wayland.intersects(PollFlags::IN | PollFlags::ERR | PollFlags::HUP),
                    wake,
                    inbox,
                    chrome,
                )
            };

            if wayland_ready {
                // Reading waits for every other thread that prepared to
                // read this connection (scaena's): watched like the rest.
                wm.watchdog.begin("main loop", "reading the compositor's events");
                let read = guard.read();
                wm.watchdog.end();
                match read {
                    Ok(_) => {}
                    Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) => return closed_or_error(e),
                }
            } else {
                drop(guard);
            }

            if inbox_ready {
                wm.watchdog.begin("main loop", "the shell's socket and timers");
                wm.wake();
                // A mode the socket asked for is kept at once.
                wm.write_resume(false);
                wm.watchdog.end();
            }
            if chrome_ready {
                wm.watchdog.begin("main loop", "the scenes' events");
                wm.chrome_wake();
                wm.watchdog.end();
            }

            // A held window was quiet long enough: its hold ends here, and
            // an update takes its newest hints.
            let now = wm.wire.now();
            if wm.wire.hint_pace.quiet(now) {
                wm.manager.update_dirty();
            }
            // A hot corner's dwell ended: the update runs it.
            if wm.wire.corners.due().is_some_and(|at| at <= Instant::now()) {
                wm.wire.corners.ask();
                wm.manager.update_dirty();
            }

            if wake_ready && let Some(current) = &feed {
                let mut buf = [0u8; 64];
                let closed = loop {
                    match (&current.wake).read(&mut buf) {
                        Ok(0) => break true,
                        Ok(_) => continue,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break false,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break true,
                    }
                };
                for event in current.events.try_iter() {
                    wm.config_event(event);
                }
                if closed {
                    // The watcher is gone; live changes stop, the session goes on.
                    tracing::info!("configuration watcher stopped");
                    feed = None;
                }
            }
        }
    };
    let result = serve();
    // What changed in the last moment is kept for the next metator.
    wm.write_resume(true);
    if matches!(result, Ok(Exit::Disconnected) | Err(Error::Wayland(_))) {
        // The scenes drew on this connection: their surfaces went with it.
        // They are not stopped in order (a render thread that noticed may
        // be stuck in the driver, and dropping a scene joins it); the
        // process ends soon and the session starts metator again.
        GONE.store(true, Ordering::SeqCst);
        wm.chrome_abandon();
    }
    result
}
