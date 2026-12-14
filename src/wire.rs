//! The connection's side of everything newer than the first milestone:
//! what goes into the model besides the mirror's own inputs, the targets
//! `conn.rs` does not send itself, the model's effects, and the parts of
//! the main loop that are not Wayland (the inbox and the IPC).
//!
//! `conn.rs` calls in at fixed points of an update ([`Wm::feed`] before the
//! queue, [`Wm::enrich`] for each queued input, [`Wm::sync_more`] after
//! focus, [`Wm::effect`] for effects, [`Wm::publish_state`] after
//! `update_finish`), so the update sequence stays in one place.
//!
//! - **Window properties.** A new window reaches the model as
//!   [`Input::WindowOpened`] with what the mirror knows about it
//!   (identifier, app id, title, parent, size hints), all of which limen
//!   sends before the update that announces the window; later changes go in
//!   as [`Input::WindowInfo`]. A window a previous metator left with its
//!   whole state in its tag comes as [`Input::WindowAdopted`] instead: the
//!   window rules applied when it first opened, and do not again.
//! - **Output identity.** limen tells each output's connector name (`DP-1`,
//!   `limen_output_v1.name`), which survives unplugging; it is the output's
//!   key from the start ([`crate::mirror::MirrorOutput::key`]), and a name
//!   that changes later goes to the model as [`Input::OutputKey`]. Without
//!   a name the key is the wl_output global's name. The whole output's
//!   geometry goes in as [`Input::OutputGeometry`], its scale as
//!   [`Input::OutputScale`].
//! - **Extra targets.** States (maximized, fullscreen, resizing, tiled),
//!   opacity, and hiding top-layer surfaces (the bar) on outputs that show
//!   a fullscreen window: limen draws top layers above every node, and its
//!   protocol offers `limen_layer_v1.hide` for this.
//! - **Pointer operations.** Pointer bindings on every seat; the model's
//!   start / end of pointer operations and direct mode become seat and node
//!   requests. metator remembers which nodes are in direct mode, so a stray
//!   effect can never cause a `direct_state` error.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use limen_protocols::window_management::client::limen_layer_v1::Layer;
use limen_protocols::window_management::client::limen_node_v1::{self, LimenNodeV1};
use limen_protocols::window_management::client::limen_seat_v1;
use limen_protocols::window_management::client::limen_window_v1::{self, States};
use wayland_client::globals::GlobalList;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use crate::bindings::pointer::PointerBindings;
use crate::conn::{Pending, Wm};
use crate::geom::{IRect, PointF};
use crate::inbox::{Inbound, Inbox};
use crate::ipc;
use crate::mirror::{LayerId, Mirror, MirrorWindow};
use crate::model::{Effect, Input, Model, OutputId, Request, SeatId, Targets, WindowId, WindowInfo, WindowTarget};
use crate::policy::Policy;
use crate::stack::interact::Edges;
use crate::state_out;

/// The state of this part of the connection.
pub struct Wire {
    pub(crate) pointer: PointerBindings,
    /// The touchpad's gesture bindings and the gesture under way.
    pub(crate) gestures: crate::bindings::gesture::Gestures,
    policy: Policy,
    /// A new policy, applied at the next update.
    pub(crate) pending_policy: Option<Policy>,
    fed_info: BTreeMap<WindowId, WindowInfo>,
    /// How often each window's hints changed (`crate::hint_pace`).
    pub(crate) hint_pace: crate::hint_pace::HintPace,
    fed_geometry: BTreeMap<OutputId, IRect>,
    /// The output keys (connector names) the model was given.
    fed_keys: BTreeMap<OutputId, String>,
    sent_opacity: BTreeMap<WindowId, f64>,
    hidden_layers: BTreeSet<LayerId>,
    pub(crate) direct: BTreeSet<WindowId>,
    /// The last direct position sent for each node in direct mode (in the
    /// node's own frame: global, as nodes in direct mode are in no strip).
    pub(crate) last_direct: BTreeMap<WindowId, (f64, f64)>,
    /// Each workspace's strip and free windows: their group nodes, where
    /// they were sent, what they are confined to.
    pub(crate) groups: BTreeMap<crate::conn::GroupKey, crate::conn::Group>,
    /// Switching workspace drawn as one transition (`crate::switch_motion`).
    pub(crate) switches: crate::switch_motion::Switches,
    /// How (`[motion] workspace` of limen.toml and its spring, none with
    /// reduced motion), as of the last update.
    pub(crate) switch_params: crate::switch_motion::Params,
    /// limen.toml's `[motion]` (`Options::motion`, then its watcher).
    pub(crate) motion: victi_config::MotionConfig,
    /// The look's effects at limen's hooks (`crate::effect_hooks`).
    pub(crate) hooks: crate::effect_hooks::State,
    /// The transition due when the main loop last asked for an update to
    /// end it, so it asks once.
    pub(crate) switch_asked: Option<std::time::Duration>,
    /// Workspaces whose windows' opacity is put somewhere at once in this
    /// update (a fade's start, or back to opaque once hidden).
    pub(crate) fade_jumps: Vec<(crate::model::WorkspaceId, f64)>,
    /// Windows whose opacity moved at once in the last update: they get
    /// their spring back in this one.
    pub(crate) opacity_springs_due: BTreeSet<WindowId>,
    /// The output the overview was open on at the last update.
    pub(crate) overview_was: Option<OutputId>,
    /// The overview of every workspace was open (or closing) in the last
    /// update: a switch in the update that closes it is a cut as well.
    pub(crate) zoom_was: bool,
    /// A keyboard layout asked for from the shell's socket, sent in the
    /// next update.
    pub(crate) switch_layout: Option<crate::inbox::LayoutChoice>,
    /// `toggle-keyboard-shortcuts-inhibit` ran: sent in the next update
    /// (`limen_seat_v1.toggle_shortcuts_inhibitor`).
    pub(crate) toggle_inhibitor: bool,
    /// Inputs that follow the one just given to the model (where a window
    /// that was there before metator goes: [`Input::Restore`]).
    pub(crate) after: Vec<Input>,
    /// Bells rung since the last update, by window identifier (`None`: for
    /// no window), for the shell's socket.
    bells: Vec<Option<String>>,
    /// The newest proposal each window was sent (`crate::settle`): which
    /// proposal a committed size answers.
    pub(crate) proposals: BTreeMap<WindowId, crate::settle::Proposals>,
    /// The serials of `propose_size`.
    pub(crate) serials: crate::settle::Serials,
    /// The clock of `hint_pace`.
    epoch: std::time::Instant,
    inbox: Inbox,
    ipc: Option<ipc::Server>,
    /// X's windows: which windows place themselves (`crate::x11`).
    x11: crate::x11::X11,
    /// The hot corners (`crate::corners`).
    pub(crate) corners: crate::corners::Corners,
    /// `corner trigger OUTPUT CORNER` from the socket, run in the next
    /// update, with where the reply goes.
    corner_requests: Vec<(String, victi_config::Corner, std::sync::mpsc::Sender<serde_json::Value>)>,
    /// Workspaces for bars, taskbars' requests, struts (`crate::clients`).
    pub(crate) clients: crate::clients::Clients,
    /// Effects over windows (`crate::effects_wire`).
    pub(crate) effects: crate::effects_wire::EffectsWire,
}

/// What [`Wire::new`] needs from [`crate::Options`].
pub struct WireOptions {
    /// The policy of the starting configuration.
    pub policy: Policy,
    pub ipc_socket: Option<PathBuf>,
}

impl Wire {
    pub fn new(_globals: GlobalList, options: WireOptions, model: &mut Model) -> std::io::Result<Wire> {
        let policy = options.policy;
        model.apply(Input::Rules(policy.rules.clone()));
        model.apply(Input::Effects(Box::new(policy.effects.clone())));
        model.apply(Input::Focus(policy.focus));
        let inbox = Inbox::new()?;
        let x11 = crate::x11::X11::new(std::env::var("DISPLAY").ok(), inbox.sender().ok());
        let ipc = match options.ipc_socket {
            Some(path) => match ipc::Server::start(&path, inbox.sender()?, state_out::snapshot(model)) {
                Ok(server) => {
                    // `kill -USR2`: the frames' GPU memory report next to the
                    // socket (`SOCKET.gpu-memory.txt`, `.json`), as `gpu-memory` says it.
                    pleamar::embed::gpu_memory_on_signal(&path);
                    Some(server)
                }
                Err(e) => {
                    tracing::warn!("ipc: not listening on {}: {e}", path.display());
                    None
                }
            },
            None => None,
        };
        Ok(Wire {
            pointer: PointerBindings::new(policy.pointer_bindings.clone()),
            gestures: Default::default(),
            policy,
            pending_policy: None,
            fed_info: BTreeMap::new(),
            hint_pace: crate::hint_pace::HintPace::default(),
            fed_geometry: BTreeMap::new(),
            fed_keys: BTreeMap::new(),
            sent_opacity: BTreeMap::new(),
            hidden_layers: BTreeSet::new(),
            direct: BTreeSet::new(),
            last_direct: BTreeMap::new(),
            groups: BTreeMap::new(),
            switches: Default::default(),
            switch_params: Default::default(),
            motion: Default::default(),
            hooks: Default::default(),
            switch_asked: None,
            fade_jumps: Vec::new(),
            opacity_springs_due: BTreeSet::new(),
            overview_was: None,
            zoom_was: false,
            switch_layout: None,
            toggle_inhibitor: false,
            after: Vec::new(),
            bells: Vec::new(),
            proposals: BTreeMap::new(),
            serials: Default::default(),
            epoch: std::time::Instant::now(),
            inbox,
            ipc,
            x11,
            corners: crate::corners::Corners::default(),
            corner_requests: Vec::new(),
            clients: Default::default(),
            effects: Default::default(),
        })
    }

    /// The time on the connection's clock (`crate::hint_pace`).
    pub(crate) fn now(&self) -> std::time::Duration {
        self.epoch.elapsed()
    }

    /// The socket the main loop polls for messages from other threads.
    pub fn inbox_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.inbox.fd()
    }

    /// A sending end of the inbox, for another thread.
    pub fn inbox_sender(&self) -> std::io::Result<crate::inbox::InboxSender> {
        self.inbox.sender()
    }

    pub fn ipc_path(&self) -> Option<&std::path::Path> {
        self.ipc.as_ref().map(|s| s.path())
    }

    /// The shell's socket, if it listens.
    pub(crate) fn ipc(&self) -> Option<&ipc::Server> {
        self.ipc.as_ref()
    }
}

/// What the mirror knows about a window, as the model takes it.
fn info_of(window: &MirrorWindow) -> WindowInfo {
    WindowInfo {
        identifier: window.identifier.clone(),
        app_id: window.app_id.clone(),
        title: window.title.clone(),
        parent: window.parent,
        modal: window.modal,
        min_size: window.size_hints.min,
        max_size: window.size_hints.max,
        pid: window.pid,
        launched_on: window.launched_on.clone(),
        // What X says (`crate::x11`), added by the connection.
        placed: None,
    }
}

/// What the mirror knows about a window, with its size hints for the outer
/// box (the frame's insets added).
fn framed_info(chrome: &crate::chrome::Chrome, id: WindowId, window: &MirrorWindow) -> WindowInfo {
    let mut info = info_of(window);
    info.min_size = chrome.outer_hint(id, info.min_size);
    info.max_size = chrome.outer_hint(id, info.max_size);
    info
}

/// The tag metator keeps with a window: its output, its workspace there
/// (from 0) and whether it is minimized, as `metator ws=DP-1:2 min`.
pub fn make_tag(output: &str, workspace: usize, minimized: bool) -> String {
    let min = if minimized { " min" } else { "" };
    format!("metator ws={output}:{workspace}{min}")
}

/// [`make_tag`] for a window on a named workspace: the name goes last, to
/// the end of the tag (it may have spaces), `metator ws=DP-1:0 name=web`.
pub fn make_named_tag(output: &str, workspace: usize, minimized: bool, name: Option<&str>) -> String {
    let tag = make_tag(output, workspace, minimized);
    match name {
        Some(name) => format!("{tag} name={name}"),
        None => tag,
    }
}

/// The workspace's name in a tag of [`make_named_tag`].
pub fn tag_name(tag: &str) -> Option<String> {
    parse_tag(tag)?;
    tag.split_once(" name=").map(|(_, name)| name.to_owned())
}

/// What [`make_tag`] wrote; `None` for a tag that is not metator's.
pub fn parse_tag(tag: &str) -> Option<(String, usize, bool)> {
    let t = read_tag(tag)?;
    Some((t.output, t.index, t.minimized))
}

/// The most a tag may hold (`limen_window_v1.set_tag`: more is a protocol
/// error).
pub const TAG_MAX: usize = 1024;

/// The whole tag of a window: [`make_named_tag`]'s words, then (version 2)
/// the rest of its state, before the name, which stays last:
///
/// `metator ws=DP-1:2 v=2 on mode=scrolling lay=columns col=0,1 w=0.5 h=1 tab cact act sc=-12.5
/// float free=10,20,800,600 snap=left:0,0,640,480 max full top all scratch op=0.9 seen=3 name=web`
///
/// An older metator reads the workspace and `min` of it and passes over
/// the rest; [`read_tag`] reads an older tag as one without the rest. A
/// name that would make the tag longer than [`TAG_MAX`] is cut.
pub fn write_tag(tag: &crate::model::Tag) -> String {
    use std::fmt::Write;
    let mut out = make_tag(&tag.output, tag.index, tag.minimized);
    if let Some(s) = &tag.saved {
        out.push_str(" v=2");
        let mut flag = |on: bool, word: &str| {
            if on {
                out.push(' ');
                out.push_str(word);
            }
        };
        flag(s.active, "on");
        // An older metator reads any mode but stacking as its tiling, which
        // with `lay=columns` is what scrolling was.
        let _ = write!(out, " mode={}", s.mode.name());
        if let Some(layout) = s.layout.as_deref().filter(|l| word_safe(l)) {
            let _ = write!(out, " lay={layout}");
        }
        if let Some(shape) = s.shape.as_deref().filter(|l| word_safe(l)) {
            let _ = write!(out, " shape={shape}");
        }
        if let Some(p) = s.tile {
            let _ = write!(out, " col={},{} h={}", p.column, p.row, p.weight);
            if let Some(w) = p.width {
                let _ = write!(out, " w={w}");
            }
            if p.tabbed {
                out.push_str(" tab");
            }
            if p.column_active {
                out.push_str(" cact");
            }
            if p.active {
                out.push_str(" act");
            }
        }
        if let Some(scroll) = s.scroll {
            let _ = write!(out, " sc={scroll}");
        }
        let rect = |r: IRect| format!("{},{},{},{}", r.x, r.y, r.w, r.h);
        if s.floating {
            out.push_str(" float");
        }
        if let Some(free) = s.free {
            let _ = write!(out, " free={}", rect(free));
        }
        if s.centre {
            out.push_str(" centre");
        }
        if s.sized {
            out.push_str(" sized");
        }
        if let Some((zone, restore)) = s.snapped {
            let _ = write!(out, " snap={}:{}", zone.name(), rect(restore));
        }
        for (on, word) in [
            (s.maximized, "max"),
            (s.fullscreen, "full"),
            (s.on_top, "top"),
            (s.sticky, "all"),
            (s.scratch, "scratch"),
        ] {
            if on {
                out.push(' ');
                out.push_str(word);
            }
        }
        if let Some(opacity) = s.opacity {
            let _ = write!(out, " op={opacity}");
        }
        if let Some(effects) = &s.effects {
            let _ = write!(out, " fx={effects}");
        }
        if let Some(seen) = s.seen {
            let _ = write!(out, " seen={seen}");
        }
        if let Some(shown) = s.shown_empty {
            let _ = write!(out, " show={shown}");
        }
        if let Some(number) = s.number {
            let _ = write!(out, " num={number}");
        }
    }
    if let Some(name) = &tag.name {
        let room = TAG_MAX.saturating_sub(out.len() + " name=".len());
        if room > 0 {
            let mut cut = name.len().min(room);
            while !name.is_char_boundary(cut) {
                cut -= 1;
            }
            let _ = write!(out, " name={}", &name[..cut]);
        }
    }
    out
}

/// A word a tag can hold as it is.
fn word_safe(word: &str) -> bool {
    !word.is_empty() && !word.chars().any(char::is_whitespace)
}

/// What [`write_tag`] (or an older metator's [`make_named_tag`]) wrote;
/// `None` for a tag that is not metator's. Words it does not know are
/// passed over.
pub fn read_tag(tag: &str) -> Option<crate::model::Tag> {
    let (head, name) = match tag.split_once(" name=") {
        Some((head, name)) => (head, Some(name.to_owned())),
        None => (tag, None),
    };
    let mut words = head.split_whitespace();
    if words.next()? != "metator" {
        return None;
    }
    let (mut place, mut minimized) = (None, false);
    let mut saved = crate::model::Saved::default();
    let mut version = 1;
    let mut tile: Option<crate::layout::Placed> = None;
    let rect = |v: &str| -> Option<IRect> {
        let n: Vec<i32> = v.split(',').map(|n| n.parse().ok()).collect::<Option<_>>()?;
        match n[..] {
            [x, y, w, h] if w >= 0 && h >= 0 => Some(IRect::new(x, y, w, h)),
            _ => None,
        }
    };
    let number = |v: &str| v.parse::<f64>().ok().filter(|f| f.is_finite());
    for word in words {
        let (key, value) = word.split_once('=').unwrap_or((word, ""));
        match key {
            "ws" => {
                let (output, index) = value.rsplit_once(':')?;
                place = Some((output.to_owned(), index.parse().ok()?));
            }
            "min" => minimized = true,
            "v" => version = value.parse().unwrap_or(1),
            "on" => saved.active = true,
            "mode" => {
                // `tiling` with `lay=columns` from an older metator is
                // scrolling: `Saved::mode_and_arrangement`.
                saved.mode = crate::model::Mode::from_name(value).unwrap_or(crate::model::Mode::Tiling)
            }
            "lay" => saved.layout = Some(value.to_owned()),
            "shape" => saved.shape = Some(value.to_owned()),
            "centre" => saved.centre = true,
            "sized" => saved.sized = true,
            "col" => {
                let (c, r) = value.split_once(',')?;
                let t = tile.get_or_insert_with(Default::default);
                t.column = c.parse().ok()?;
                t.row = r.parse().ok()?;
            }
            "w" => tile.get_or_insert_with(Default::default).width = number(value),
            "h" => {
                if let Some(h) = number(value) {
                    tile.get_or_insert_with(Default::default).weight = h;
                }
            }
            "tab" => tile.get_or_insert_with(Default::default).tabbed = true,
            "cact" => tile.get_or_insert_with(Default::default).column_active = true,
            "act" => tile.get_or_insert_with(Default::default).active = true,
            "sc" => saved.scroll = number(value),
            "float" => saved.floating = true,
            "free" => saved.free = rect(value),
            "snap" => {
                saved.snapped = value
                    .split_once(':')
                    .and_then(|(zone, r)| Some((crate::stack::snap::Zone::from_name(zone)?, rect(r)?)))
            }
            "max" => saved.maximized = true,
            "full" => saved.fullscreen = true,
            "top" => saved.on_top = true,
            "all" => saved.sticky = true,
            "scratch" => saved.scratch = true,
            "op" => saved.opacity = number(value).map(|o| o.clamp(0.0, 1.0)),
            "fx" => saved.effects = Some(value.to_owned()),
            "seen" => saved.seen = value.parse().ok(),
            "show" => saved.shown_empty = value.parse().ok(),
            "num" => saved.number = value.parse().ok().filter(|n| *n > 0),
            _ => {}
        }
    }
    let (output, index) = place?;
    saved.tile = tile;
    Some(crate::model::Tag {
        output,
        index,
        minimized,
        name,
        saved: (version >= 2).then_some(saved),
    })
}

/// The states to tell a window: [`states`], with the minimized bit when the
/// compositor takes it (capability `toplevel_management`: taskbars).
pub fn states_for(target: &WindowTarget, capabilities: u32) -> States {
    use limen_protocols::window_management::client::limen_window_manager_v1::Capabilities;
    let mut s = states(target);
    if target.minimized && capabilities & Capabilities::ToplevelManagement.bits() != 0 {
        s |= States::Minimized;
    }
    s
}

/// The states to tell a window.
pub fn states(target: &WindowTarget) -> States {
    let mut states = if target.fullscreen {
        States::Fullscreen
    } else if target.tiled {
        States::TiledLeft | States::TiledRight | States::TiledTop | States::TiledBottom
    } else {
        States::None
    };
    if target.maximized {
        states |= States::Maximized;
    }
    if target.resizing {
        states |= States::Resizing;
    }
    states
}

/// A seat event the model takes, if it is one.
pub fn seat_input(seat: crate::mirror::SeatId, event: &limen_seat_v1::Event) -> Option<Input> {
    use limen_seat_v1::Event;
    let seat = SeatId(seat.0);
    Some(match *event {
        Event::PointerPosition { x, y } => Input::PointerMoved {
            seat,
            at: PointF::new(x, y),
        },
        Event::PointerOpStarted { x, y } => Input::PointerOpStarted {
            seat,
            at: PointF::new(x, y),
        },
        Event::PointerOpMotion { dx, dy } => Input::PointerOpMotion {
            seat,
            delta: PointF::new(dx, dy),
        },
        Event::PointerOpRelease { velocity_x, velocity_y } => Input::PointerOpReleased {
            seat,
            velocity: PointF::new(velocity_x, velocity_y),
        },
        _ => return None,
    })
}

/// A window's request, if the event is one.
pub fn window_request(mirror: &Mirror, event: &limen_window_v1::Event) -> Option<Request> {
    use limen_window_v1::Event;
    let seat = |seat: &limen_protocols::window_management::client::limen_seat_v1::LimenSeatV1| {
        mirror.seat_id(&seat.id()).map(|s| SeatId(s.0))
    };
    Some(match event {
        Event::MoveRequested { seat: s, .. } => Request::Move { seat: seat(s)? },
        Event::ResizeRequested { seat: s, edges, .. } => {
            let bits = match edges {
                WEnum::Value(e) => e.bits(),
                WEnum::Unknown(bits) => *bits,
            };
            Request::Resize {
                seat: seat(s)?,
                edges: Edges::from_bits(bits),
            }
        }
        Event::MaximizeRequested => Request::Maximize,
        Event::UnmaximizeRequested => Request::Unmaximize,
        Event::FullscreenRequested { output } => Request::Fullscreen {
            output: output.as_ref().and_then(|o| mirror.output_id(&o.id())),
        },
        Event::ExitFullscreenRequested => Request::ExitFullscreen,
        Event::MinimizeRequested => Request::Minimize,
        _ => return None,
    })
}

impl Wm {
    /// At the start of an update, before the queue: a new policy, output
    /// geometry and identity, changed window properties.
    pub(crate) fn feed(&mut self) {
        // Frames, the switcher and the overview first: what they ask for
        // goes into the model like everything else (`chrome/`).
        self.chrome_feed();
        if let Some(policy) = self.wire.pending_policy.take() {
            if policy.rules != self.wire.policy.rules {
                self.model.apply(Input::Rules(policy.rules.clone()));
            }
            if policy.rules != self.wire.policy.rules || policy.effects != self.wire.policy.effects {
                self.model.apply(Input::Effects(Box::new(policy.effects.clone())));
                self.wire.effects.configuration_changed(&self.model.shaders().files);
            }
            if policy.focus != self.wire.policy.focus {
                self.model.apply(Input::Focus(policy.focus));
            }
            if policy.pointer_bindings != self.wire.policy.pointer_bindings {
                self.wire.pointer.replace(policy.pointer_bindings.clone());
            }
            self.wire.policy = policy;
        }

        let known: BTreeSet<OutputId> = self.model.outputs().iter().map(|o| o.id).collect();
        for (&id, output) in &self.mirror.outputs {
            if !known.contains(&id) {
                continue;
            }
            if let Some(geometry) = output.geometry
                && self.wire.fed_geometry.get(&id) != Some(&geometry)
            {
                self.model.apply(Input::OutputGeometry { id, rect: geometry });
                self.wire.fed_geometry.insert(id, geometry);
            }
            if self.model.outputs().iter().find(|o| o.id == id).map(|o| o.scale) != Some(output.scale120) {
                self.model.apply(Input::OutputScale {
                    id,
                    scale: output.scale120,
                });
            }
            if let Some(name) = &output.name
                && self.wire.fed_keys.get(&id) != Some(name)
            {
                // The model already has it as the key it was added with.
                self.model.apply(Input::OutputKey { id, key: name.clone() });
                self.wire.fed_keys.insert(id, name.clone());
            }
        }
        let gone: Vec<OutputId> = self
            .wire
            .fed_keys
            .keys()
            .filter(|id| !self.mirror.outputs.contains_key(id))
            .copied()
            .collect();
        for id in gone {
            self.wire.fed_keys.remove(&id);
            self.wire.fed_geometry.remove(&id);
        }

        let now = self.wire.now();
        self.wire.hint_pace.quiet(now);
        self.wire
            .x11
            .set_outputs(self.model.outputs().iter().map(|o| o.geometry));
        for (&id, window) in &self.mirror.windows {
            if self.model.window(id).is_none() {
                continue;
            }
            let mut info = framed_info(&self.chrome, id, window);
            info.placed = self.wire.x11.placed(id, &info, window.dimensions, false);
            // New hints at most so often (`crate::hint_pace`): held, the
            // model keeps the ones it took.
            if let Some(fed) = self.wire.fed_info.get(&id)
                && !self.wire.hint_pace.offer(id, info.hints(), fed.hints(), now)
            {
                info.min_size = fed.min_size;
                info.max_size = fed.max_size;
            }
            if self.wire.fed_info.get(&id) != Some(&info) {
                self.model.apply(Input::WindowInfo { id, info: info.clone() });
                self.wire.fed_info.insert(id, info);
            }
        }
    }

    /// A queued input, completed from the mirror: a new window comes with
    /// what it said about itself. `None` for a window that came and went
    /// between two updates: it never enters the model (the mirror forgot it
    /// at `closed`), and its closing is nothing to the model either.
    pub(crate) fn enrich(&mut self, input: Input) -> Option<Input> {
        Some(match input {
            Input::WindowAdded { id } => match self.mirror.windows.get(&id) {
                Some(window) => {
                    let mut info = framed_info(&self.chrome, id, window);
                    // An X11 window of the satellite's: what X says of it
                    // (it may wait a moment for X, `crate::x11`).
                    self.wire
                        .x11
                        .set_outputs(self.model.outputs().iter().map(|o| o.geometry));
                    info.placed = self.wire.x11.placed(id, &info, window.dimensions, true);
                    self.wire.fed_info.insert(id, info.clone());
                    // There before metator: back where the previous one had it.
                    let tag = window.tag.as_deref().and_then(read_tag);
                    let shown = window.current.is_none_or(|c| c.shown);
                    // With its whole state in the tag, the rules applied
                    // once already (the tag says what it is now).
                    let adopted = tag.as_ref().is_some_and(|t| t.saved.is_some());
                    if window.current.is_some() || tag.is_some() {
                        let (place, name, minimized, saved) = match tag {
                            Some(t) => (Some((t.output, t.index)), t.name, t.minimized, t.saved.map(Box::new)),
                            None => (None, None, false, None),
                        };
                        self.wire.after.push(Input::Restore {
                            id,
                            place,
                            name,
                            shown,
                            minimized,
                            saved,
                        });
                    }
                    if adopted {
                        Input::WindowAdopted { id, info }
                    } else {
                        Input::WindowOpened { id, info }
                    }
                }
                None => {
                    tracing::debug!("window {} closed before it was managed", id.0);
                    return None;
                }
            },
            Input::WindowClosed { id } => {
                self.wire.fed_info.remove(&id);
                self.wire.x11.forget(id);
                self.wire.hint_pace.forget(id);
                self.wire.proposals.remove(&id);
                self.wire.sent_opacity.remove(&id);
                self.wire.effects.forget(id);
                self.wire.hooks.forget(id);
                self.wire.direct.remove(&id);
                self.chrome_forget(id);
                self.model.window(id)?;
                input
            }
            // A window's size stated again (its frame's insets became
            // known): taken as its commit was (`crate::settle`).
            Input::WindowResized { id, size } => {
                let answer = self
                    .wire
                    .proposals
                    .get(&id)
                    .map_or(crate::settle::Answer::Own, |p| p.restated(size));
                self.answer_input(id, size, answer)
            }
            Input::WindowClicked { id } => {
                self.chrome_window_clicked(id);
                input
            }
            input => input,
        })
    }

    /// A window committed `size` answering the proposal of `serial`: the
    /// model's input for it. A late answer to a proposal replaced since is
    /// not the window's choice (`crate::settle`; found in a soak run).
    /// `None` for a window the model does not have (it came and went
    /// between two updates).
    pub(crate) fn committed(&mut self, id: WindowId, size: crate::geom::Size, serial: u32) -> Option<Input> {
        self.model.window(id)?;
        let answer = self.wire.proposals.entry(id).or_default().committed(size, serial);
        Some(self.answer_input(id, size, answer))
    }

    /// The model works in outer boxes: a committed content size gets the
    /// frame's insets.
    fn answer_input(&self, id: WindowId, size: crate::geom::Size, answer: crate::settle::Answer) -> Input {
        let size = self.chrome.outer_size(id, size);
        if answer.followed() {
            Input::WindowResized { id, size }
        } else {
            tracing::debug!("window {}: committed {}×{}, a late answer", id.0, size.w, size.h);
            Input::WindowAnswered { id, size }
        }
    }

    /// After focus: pointer bindings on new seats, opacity, the layers a
    /// fullscreen window covers, and each window's tag.
    pub(crate) fn sync_more(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        self.sync_tags();
        self.sync_secret();
        if let Some(choice) = self.wire.switch_layout.take() {
            for seat in self.mirror.seats.values() {
                let count = seat.layouts.len() as u32;
                let index = match choice {
                    crate::inbox::LayoutChoice::Next if count > 0 => (seat.layout.unwrap_or(0) + 1) % count,
                    crate::inbox::LayoutChoice::Next => continue,
                    crate::inbox::LayoutChoice::Index(n) => n,
                };
                seat.proxy.set_keyboard_layout(index);
            }
        }
        // The focused surface's shortcuts inhibitor let go, or taken
        // again: the compositor acts on whichever surface has the keyboard
        // once this update's focus is applied, on each seat.
        if std::mem::take(&mut self.wire.toggle_inhibitor) {
            for seat in self.mirror.seats.values() {
                seat.proxy.toggle_shortcuts_inhibitor();
            }
        }
        // A key binding moved the focus (`[focus] warp_pointer`): the
        // pointer goes to the window's centre with this update, after its
        // focus. The compositor refuses it while locked, during a drag or
        // under a pointer constraint.
        if let Some(at) = self.model.take_warp()
            && self.mirror.capabilities
                & limen_protocols::window_management::client::limen_window_manager_v1::Capabilities::PointerWarp.bits()
                != 0
        {
            for seat in self.mirror.seats.values() {
                seat.proxy.warp_pointer(at.x, at.y);
            }
        }
        // Focus follows the mouse: limen starts an update when the window
        // under the pointer changes, and reports where the pointer is with
        // it (a move alone starts none). Off, the window under the pointer
        // is not reported; the position still comes with every update (the
        // shell's `outputs[].pointer`).
        let follows = self.model.focus_policy().follows_mouse;
        for seat in self.mirror.seats.values_mut() {
            if seat.tracking.unwrap_or(false) != follows {
                seat.proxy.set_pointer_tracking(if follows {
                    limen_seat_v1::PointerTracking::Windows
                } else {
                    limen_seat_v1::PointerTracking::None
                });
                seat.tracking = Some(follows);
                if !follows {
                    seat.pointer_window = None;
                }
            }
        }
        self.sync_corners();
        self.watchdog.step("the workspaces for bars");
        self.sync_workspaces(qh);
        for (&id, seat) in &self.mirror.seats {
            if !self.wire.pointer.has_seat(id) {
                self.wire.pointer.register_seat(id, &seat.proxy, qh);
            }
            if !self.wire.gestures.has_seat(id) {
                self.wire.gestures.register_seat(id, &seat.proxy, qh);
            }
        }

        // Opacity: the window's own, times its workspace's fade
        // (`crate::switch_motion`). Where a fade starts (or a faded window,
        // hidden, is made opaque again) the opacity changes at once, and the
        // spring comes back in the next update.
        let spring = self.wire.switch_params.spring;
        let fade_jumps = std::mem::take(&mut self.wire.fade_jumps);
        let springs_due = std::mem::take(&mut self.wire.opacity_springs_due);
        for (id, window) in &self.mirror.windows {
            let (Some(target), Some(node)) = (targets.windows.get(id), &window.node) else {
                continue;
            };
            let ws = self.model.window(*id).map(|w| w.workspace);
            let jump = ws.and_then(|ws| fade_jumps.iter().find(|(w, _)| *w == ws).map(|(_, v)| *v));
            let fade = match jump {
                Some(v) => v,
                None => ws.map_or(1.0, |ws| self.wire.switches.fade_target(ws)),
            };
            let want = target.opacity * fade;
            let sent = self.wire.sent_opacity.get(id).copied().unwrap_or(1.0);
            // A workspace that fades: with the switch's spring.
            let fading = want != sent && ws.is_some_and(|ws| self.wire.switches.is_moving(ws));
            if jump.is_some() {
                node.set_motion_instant(limen_node_v1::Property::Opacity);
                self.wire.opacity_springs_due.insert(*id);
            } else if springs_due.contains(id) || fading {
                node.set_motion_spring(limen_node_v1::Property::Opacity, spring.stiffness, spring.damping_ratio);
            }
            if want != sent {
                node.set_opacity(want);
                self.wire.sent_opacity.insert(*id, want);
            }
        }
        if !self.wire.opacity_springs_due.is_empty() {
            // The fade's other half: the opacity's spring, and the target it
            // fades to.
            self.manager.update_dirty();
        }

        for (&id, layer) in &self.mirror.layers {
            let hide = layer.layer == Some(Layer::Top) && layer.output.is_some_and(|o| targets.cover.contains(&o));
            let hidden = self.wire.hidden_layers.contains(&id);
            if hide && !hidden {
                layer.proxy.hide();
                self.wire.hidden_layers.insert(id);
            } else if !hide && hidden {
                layer.proxy.show();
                self.wire.hidden_layers.remove(&id);
            }
        }
        let layers = &self.mirror.layers;
        self.wire.hidden_layers.retain(|id| layers.contains_key(id));

        self.watchdog.step("the effects over windows");
        self.sync_effects(targets, qh);
        self.watchdog.step("the frames, the menu, the switcher, the overview");
        self.chrome_sync(targets, qh);
    }

    /// The hot corners as the outputs are now, declared to the compositor
    /// when they changed (`limen_seat_v1.set_pointer_regions`, update state;
    /// nothing while no corner was ever wanted).
    fn sync_corners(&mut self) {
        let outputs = self
            .model
            .outputs()
            .iter()
            .map(|o| (o.key.clone(), o.geometry))
            .collect();
        self.wire.corners.set_outputs(outputs);
        if self.mirror.seats.is_empty() {
            return;
        }
        if let Some(rects) = self.wire.corners.to_declare() {
            let bytes = crate::corners::Corners::wire(&rects);
            for seat in self.mirror.seats.values() {
                seat.proxy.set_pointer_regions(bytes.clone());
            }
            tracing::debug!("hot corners: {} declared", rects.len());
            self.wire.corners.declared();
        }
    }

    /// What keeps a hot corner from running now, besides what the
    /// compositor says of the pointer.
    fn corner_blocks(&self) -> crate::corners::Blocks {
        crate::corners::Blocks::of(&self.model, self.bindings.locked(), self.chrome.switcher_or_menu_open())
    }

    /// In an update: the hot corner whose dwell ended runs its action (once
    /// per entry, `crate::corners`), and the corners the socket asked for.
    pub(crate) fn corners_poll(&mut self) {
        let requests = std::mem::take(&mut self.wire.corner_requests);
        let now = std::time::Instant::now();
        if requests.is_empty() && !self.wire.corners.ready(now) {
            // Nothing to run; an update asked for a dwell is this one.
            self.wire.corners.unask();
            return;
        }
        let blocks = self.corner_blocks();
        if let Some(fired) = self.wire.corners.poll(now, &blocks) {
            self.wire.hint_pace.user_action();
            self.run_action(fired.action);
        }
        for (output, corner, reply) in requests {
            let answer = match self.wire.corners.trigger(&output, corner, &blocks) {
                Ok(fired) => {
                    let action = crate::bindings::actions::name(&fired.action);
                    self.wire.hint_pace.user_action();
                    self.run_action(fired.action);
                    serde_json::json!({ "ok": true, "fired": true, "action": action })
                }
                Err(why) => serde_json::json!({ "ok": true, "fired": false, "why": why }),
            };
            let _ = reply.send(answer);
        }
    }

    /// Keeps with each window where it is (`set_tag`), for a metator that
    /// starts after this one.
    fn sync_tags(&mut self) {
        // Not while the pointer moves or resizes a window: its free geometry
        // changes with every update then; the tag follows when it ends.
        if self.model.grab().is_some() {
            return;
        }
        for (&id, window) in &mut self.mirror.windows {
            let Some(tag) = self.model.tag_of(id) else {
                continue;
            };
            let tag = write_tag(&tag);
            if window.sent_tag.as_ref() != Some(&tag) {
                window.proxy.set_tag(tag.clone());
                window.sent_tag = Some(tag);
            }
        }
    }

    /// Tells limen which windows are secret (`set_secret`, the window rules'
    /// `secret` and the protected prompts, `rules::is_secret`): their pixels
    /// never reach what limen samples of the screen's colours. Said in the
    /// update a window is first seen in, before it is shown, and again when
    /// its title or app id changes that; nothing is said of a window that
    /// never was secret.
    fn sync_secret(&mut self) {
        use limen_protocols::window_management::client::limen_window_manager_v1::Capabilities;
        let able = Capabilities::SecretWindows.bits();
        if self.mirror.capabilities & able == 0 {
            return;
        }
        let rules = self.model.rules();
        for (&id, window) in &mut self.mirror.windows {
            let Some(model) = self.model.window(id) else {
                continue;
            };
            let secret = crate::rules::is_secret(rules, &model.info);
            if window.sent_secret == Some(secret) {
                continue;
            }
            if secret || window.sent_secret.is_some() {
                window.proxy.set_secret(u32::from(secret));
            }
            window.sent_secret = Some(secret);
        }
    }

    /// A touchpad gesture's event, in the update it came before.
    pub(crate) fn gesture_event(&mut self, event: crate::bindings::gesture::GestureEvent) {
        use crate::bindings::gesture::{Gesture, GestureEvent, Outcome, SWIPE_FINGERS};
        use crate::model::Command;
        let overview = self.chrome_overview_output().is_some() || self.zoom_active();
        let fingers_of_overview = self.wire.gestures.overview_fingers();
        match event {
            GestureEvent::Begin { fingers } => {
                // The overview lays the windows out itself: no strip moves.
                let strip = if overview { None } else { self.model.strip_view() };
                self.wire.gestures.active = Some(Gesture::new(fingers, strip));
                self.wire.gestures.overview_from = None;
            }
            GestureEvent::Update { dx, dy } => {
                if let Some(g) = &mut self.wire.gestures.active {
                    g.moved(dx, dy);
                }
                // The overview's swipe: it follows the fingers one to one.
                if let Some(g) = self.wire.gestures.active.as_ref()
                    && g.is_overview(fingers_of_overview)
                {
                    let dy = g.dy;
                    let from = match self.wire.gestures.overview_from {
                        Some(from) => from,
                        None => {
                            let from = self.zoom_progress_now();
                            self.wire.gestures.overview_from = Some(from);
                            from
                        }
                    };
                    self.zoom_track(crate::chrome::zoom::swipe_progress(from, dy));
                }
            }
            GestureEvent::End { cancelled, vx, vy } => {
                let Some(g) = self.wire.gestures.active.take() else {
                    return;
                };
                if let Some(from) = self.wire.gestures.overview_from.take() {
                    // Let go: open or closed with its spring, from where the
                    // fingers left it; a cancelled swipe goes back.
                    let at = crate::chrome::zoom::swipe_progress(from, g.dy);
                    let open = if cancelled {
                        from >= 0.5
                    } else {
                        crate::chrome::zoom::swipe_opens(from, at, vy)
                    };
                    tracing::debug!(
                        "overview swipe let go at {at:.2}: {}",
                        if open { "open" } else { "closed" }
                    );
                    self.zoom_release(open);
                    return;
                }
                if let Some((ws, _)) = self.wire.gestures.held.take() {
                    // Handed to its spring with its speed (the fingers', less
                    // past its ends), towards where this update puts it.
                    self.wire.gestures.released = Some((ws, if cancelled { 0.0 } else { g.strip_speed(vx) }));
                }
                let outcome = g.ended(cancelled, vx, vy);
                tracing::debug!("gesture of {} fingers: {outcome:?}", g.fingers);
                // Over the overview or the switcher, three fingers do
                // nothing: they would move what is under them.
                if g.fingers == SWIPE_FINGERS && (overview || self.chrome_switcher_open()) {
                    return;
                }
                // Another number of fingers than the overview's opens
                // nothing (`Outcome::Overview` is the default's four).
                if g.fingers != SWIPE_FINGERS && fingers_of_overview != Some(g.fingers) {
                    return;
                }
                let command = match outcome {
                    Outcome::Nothing => None,
                    // Only on the strip it moved, if that is still the one
                    // shown on the focused output.
                    Outcome::Scroll { moved, projected } => (self.model.strip_view().map(|v| v.workspace)
                        == g.strip.map(|s| s.workspace))
                    .then_some(Command::FlickStrip { moved, projected }),
                    Outcome::Focus(side) => Some(Command::Focus(side.direction())),
                    Outcome::Workspace(side) => Some(Command::SwitchWorkspace(side)),
                    // (The overview's swipe ended above, as it followed the
                    // fingers; one too short to be decided does nothing.)
                    Outcome::Overview(_) => None,
                };
                if let Some(command) = command {
                    self.model.apply(Input::Command(command));
                }
            }
        }
    }

    /// After the strips: the strip a gesture moves follows the fingers
    /// (its group in direct mode), and one it let go of goes on with its
    /// spring.
    pub(crate) fn sync_gesture(&mut self) {
        let gestures = &mut self.wire.gestures;
        let want = gestures.active.as_ref().and_then(|g| g.strip_scroll());
        use crate::conn::GroupKey;
        if let Some((ws, _)) = gestures.held
            && want.map(|(w, _)| w) != Some(ws)
        {
            if let Some(group) = self.wire.groups.get(&GroupKey::strip(ws)) {
                group.node.end_direct(0.0, 0.0);
            }
            gestures.held = None;
        }
        if let Some((ws, vx)) = gestures.released.take()
            && let Some(group) = self.wire.groups.get(&GroupKey::strip(ws))
        {
            group.node.end_direct(vx, 0.0);
        }
        if let Some((ws, scroll)) = want
            && let Some(group) = self.wire.groups.get(&GroupKey::strip(ws))
        {
            if gestures.held.is_none() {
                group.node.begin_direct();
            }
            if gestures.held.map(|(_, s)| s) != Some(scroll) {
                let y = group.offset.map_or(0, |o| o.y) + group.slid;
                group.node.set_direct_position(-scroll, f64::from(y));
            }
            gestures.held = Some((ws, scroll));
        }
    }

    /// One of the model's effects other than closing a window.
    pub(crate) fn effect(&mut self, effect: Effect) {
        let seat = |wm: &Wm, id: SeatId| {
            wm.mirror
                .seats
                .get(&crate::mirror::SeatId(id.0))
                .map(|s| s.proxy.clone())
        };
        let node = |wm: &Wm, id: WindowId| wm.mirror.windows.get(&id).and_then(|w| w.node.clone());
        match effect {
            Effect::Close(id) => {
                if let Some(window) = self.mirror.windows.get(&id) {
                    window.proxy.close();
                }
            }
            Effect::StartPointerOp(id) => {
                if let Some(seat) = seat(self, id) {
                    seat.start_pointer_op();
                }
            }
            Effect::EndPointerOp(id) => {
                if let Some(seat) = seat(self, id) {
                    seat.end_pointer_op();
                }
            }
            Effect::BeginDirect(id) => {
                if let Some(node) = node(self, id)
                    && self.wire.direct.insert(id)
                {
                    node.begin_direct();
                }
            }
            Effect::DirectPosition(id, at) => {
                if let Some(node) = node(self, id)
                    && self.wire.direct.contains(&id)
                {
                    // The model places the outer box; the node is the content.
                    let (dx, dy) = self.chrome.content_offset(id);
                    node.set_direct_position(at.x + dx, at.y + dy);
                    self.wire.last_direct.insert(id, (at.x + dx, at.y + dy));
                }
            }
            Effect::EndDirect(id, velocity) => {
                if let Some(node) = node(self, id)
                    && self.wire.direct.remove(&id)
                {
                    node.end_direct(velocity.x, velocity.y);
                }
                self.wire.last_direct.remove(&id);
            }
        }
    }

    /// A plugin's shortcut was pressed: its subscribers (the shell) hear
    /// the action's name.
    pub(crate) fn tell_plugin_key(&self, plugin: &str, action: &str) {
        tracing::debug!("plugin shortcut: {plugin} {action}");
        if let Some(server) = &self.wire.ipc {
            server.plugin_key(plugin, action);
        }
    }

    /// An event for the shell alone (a plugin's keyboard mode,
    /// `chrome::keymode`), to every subscriber at once.
    pub(crate) fn tell_shell(&self, event: serde_json::Value) {
        if let Some(server) = &self.wire.ipc {
            server.plugin_event(event);
        }
    }

    /// After `update_finish`: the shell learns the new state, and the
    /// bells rung.
    pub(crate) fn publish_state(&mut self) {
        let bells = std::mem::take(&mut self.wire.bells);
        if let Some(server) = &self.wire.ipc {
            let chrome = &self.chrome;
            let mut state = state_out::snapshot_with(&self.model, |id, outer| chrome.content_of(id, outer));
            state.keyboard = self.mirror.seats.values().find_map(|seat| {
                let layout = seat.layout?;
                Some(state_out::KeyboardState {
                    name: seat.layouts.get(layout as usize).cloned().unwrap_or_default(),
                    layouts: seat.layouts.clone(),
                    layout,
                    caps_lock: seat.locks & 1 != 0,
                    num_lock: seat.locks & 2 != 0,
                })
            });
            state.overlays = self.chrome_overlays();
            state.corners = self.wire.corners.state();
            state.switcher = self.switcher_state();
            let [outputs, windows] = self.mirror.capture;
            state.capture = state_out::CaptureState { outputs, windows };
            // Each window's name in the capture protocols, for the shell's
            // thumbnails (capability `capture_identifiers`).
            for entry in &mut state.windows {
                entry.capture = self
                    .mirror
                    .windows
                    .values()
                    .find(|w| w.identifier.is_some() && w.identifier == entry.id)
                    .and_then(|w| w.capture_id.clone());
            }
            // What limen says of each output beyond the model's (capability
            // `output_details`).
            for output in &mut state.outputs {
                let Some(mirror) = self.mirror.outputs.values().find(|o| o.key() == output.name) else {
                    continue;
                };
                output.transform = state_out::transform_name(mirror.transform);
                output.mode = mirror.mode.map(|[w, h, r]| {
                    let preferred = mirror.modes.iter().any(|m| m[..3] == [w, h, r] && m[3] & 1 != 0);
                    state_out::ModeState::of(w, h, r, i32::from(preferred))
                });
                output.refresh = output.mode.as_ref().map_or(0.0, |m| m.refresh);
                output.modes = mirror
                    .modes
                    .iter()
                    .map(|&[w, h, r, f]| state_out::ModeState::of(w, h, r, f))
                    .collect();
            }
            server.publish(state);
            for window in bells {
                server.bell(window);
            }
        }
    }

    /// A client rang the bell (`limen_window_manager_v1.bell`), for a window
    /// or for none: the window's frame flashes, a window without focus asks
    /// for attention, and the shell hears it (a `bell` event).
    pub(crate) fn bell(&mut self, id: Option<WindowId>) {
        let name = id
            .and_then(|id| self.mirror.windows.get(&id))
            .and_then(|w| w.identifier.clone());
        tracing::debug!("bell for {}", name.as_deref().unwrap_or("no window"));
        self.wire.bells.push(name);
        if let Some(id) = id {
            self.pending.push(Pending::Input(Input::Bell { id }));
            self.chrome_bell(id);
        }
        // limen starts an update for a ring; asked for all the same.
        self.manager.update_dirty();
    }

    /// The inbox has messages: queue actions and policy changes for the
    /// next update and ask for it.
    pub(crate) fn wake(&mut self) {
        let mut dirty = false;
        for message in self.wire.inbox.drain() {
            match message {
                // From the shell's socket: no modifier keeps the switcher open.
                Inbound::Action(action) => match crate::chrome::settings::ChromeAction::of(&action) {
                    Some(action) => self.chrome_action(action, None),
                    None => {
                        self.pending.push(Pending::Action(action));
                        dirty = true;
                    }
                },
                Inbound::OnOutput(request) => {
                    use crate::inbox::OutputRequest;
                    use crate::model::Command;
                    let id = |name: &str| self.model.outputs().iter().find(|o| o.key == name).map(|o| o.id);
                    let window = |ident: &str| {
                        self.model
                            .windows()
                            .find(|w| w.info.identifier.as_deref() == Some(ident))
                            .map(|w| w.id)
                    };
                    let input = match &request {
                        OutputRequest::FocusWorkspace { workspace, output } => id(output).map(|output| {
                            Input::Command(Command::FocusWorkspaceOn {
                                output,
                                workspace: *workspace,
                            })
                        }),
                        OutputRequest::Focus(output) => id(output).map(|o| Input::Command(Command::FocusOutputId(o))),
                        OutputRequest::FocusWindow(w) => window(w).map(|w| Input::Command(Command::FocusWindow(w))),
                        OutputRequest::CloseWindow(w) => window(w).map(|w| Input::Command(Command::CloseWindowId(w))),
                        OutputRequest::MinimizeWindow(w) => window(w).map(|id| Input::Request {
                            id,
                            request: crate::model::Request::Minimize,
                        }),
                        OutputRequest::MoveWindow {
                            window: w,
                            workspace,
                            follow,
                        } => window(w).and_then(|id| {
                            let to = self.workspace_target(id, workspace)?;
                            Some(Input::Command(Command::MoveWindowToWorkspaceId {
                                window: id,
                                workspace: to,
                                follow: *follow,
                            }))
                        }),
                    };
                    match input {
                        Some(input) => {
                            self.pending.push(Pending::Input(input));
                            dirty = true;
                        }
                        None => tracing::info!("ipc: {request:?}: no such output or window"),
                    }
                }
                Inbound::Overview(request, reply) => {
                    let answer = self.chrome_overview_request(request);
                    tracing::debug!("ipc: overview: {answer}");
                    let _ = reply.send(answer);
                }
                Inbound::Chrome(message) => self.chrome_message(message),
                Inbound::X11 => {
                    self.wire.x11.woken();
                    dirty = true;
                }
                Inbound::Corner(output, corner, reply) => {
                    self.wire.corner_requests.push((output, corner, reply));
                    dirty = true;
                }
                Inbound::Struts {
                    owner,
                    name,
                    output,
                    sides,
                } => {
                    tracing::info!(
                        "ipc: struts {name} on {}: {sides:?}",
                        output.as_deref().unwrap_or("every output")
                    );
                    dirty |= self.wire.clients.set_struts(owner, name, output, sides);
                }
                Inbound::ClearStruts(name) => dirty |= self.wire.clients.clear_struts(&name),
                Inbound::OwnerGone(owner) => {
                    if self.wire.clients.owner_gone(owner) {
                        tracing::info!("ipc: a client that kept struts went ({owner:?}); they go with it");
                        dirty = true;
                    }
                }
                Inbound::Palette { reset, colors } => self.chrome_palette(reset, &colors),
                Inbound::WindowEffect { window, key, value } => {
                    let id = window.as_deref().map(|ident| {
                        self.model
                            .windows()
                            .find(|w| w.info.identifier.as_deref() == Some(ident))
                            .map(|w| w.id)
                    });
                    match id {
                        Some(None) => tracing::warn!("ipc: window-effect: no window {}", window.unwrap_or_default()),
                        id => {
                            tracing::info!("ipc: window-effect {key} {value}");
                            self.pending.push(Pending::Input(Input::WindowEffect {
                                id: id.flatten(),
                                key,
                                value,
                            }));
                            dirty = true;
                        }
                    }
                }
                Inbound::Motion(event) => match *event {
                    victi_config::ConfigEvent::Updated(config) => {
                        if config.motion != self.wire.motion {
                            tracing::info!("limen.toml's [motion] changed");
                            self.wire.motion = config.motion;
                            dirty = true;
                        }
                    }
                    victi_config::ConfigEvent::Failed(e) => {
                        tracing::warn!("limen.toml not applied, keeping the last good [motion]: {e}");
                    }
                },
                Inbound::PluginMode(request, reply) => {
                    self.keymode_request(request, reply);
                    dirty = true;
                }
                Inbound::PluginKeys(keys) => {
                    tracing::info!("ipc: {} plugin shortcuts", keys.len());
                    self.plugin_keys = Some(keys);
                    dirty = true;
                }
                Inbound::PluginRemaps(tables) => {
                    tracing::info!("ipc: {} plugin key remap tables", tables.len());
                    self.remaps.set(tables);
                    dirty = true;
                }
                message @ (Inbound::ScriptsChanged | Inbound::ScriptTimer | Inbound::Script(..)) => {
                    dirty |= self.scripts_inbound(message);
                }
            }
        }
        if dirty {
            self.manager.update_dirty();
        }
    }

    /// The workspace a socket request names for window `id` (its place on
    /// the window's output, or the number with fixed workspaces; past the
    /// last, the last; a name; an id).
    fn workspace_target(
        &self,
        id: WindowId,
        target: &crate::ipc::WorkspaceTarget,
    ) -> Option<crate::model::WorkspaceId> {
        use crate::ipc::WorkspaceTarget;
        match target {
            WorkspaceTarget::Index(n) if self.model.fixed_count() > 0 => self.model.workspace_numbered(*n),
            WorkspaceTarget::Index(n) => {
                let ws = self.model.window(id)?.workspace;
                let output = self.model.output_of(ws)?;
                let list = &output.workspaces;
                Some(list[(*n).max(1).min(list.len()) - 1].id)
            }
            WorkspaceTarget::Name(name) => {
                let (output, i) = self.model.named_workspace(name)?;
                let output = self.model.outputs().iter().find(|o| o.id == output)?;
                Some(output.workspaces[i].id)
            }
            WorkspaceTarget::Id(k) => {
                let ws = crate::model::WorkspaceId(*k);
                self.model.workspace(ws).map(|_| ws)
            }
        }
    }

    /// Destroys this part's objects, after `finished`.
    pub(crate) fn wire_teardown(&mut self) {
        self.clients_teardown();
        self.wire.pointer.destroy_all();
        self.wire.gestures.destroy_all();
    }
}

impl Dispatch<LimenNodeV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        proxy: &LimenNodeV1,
        event: limen_node_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let limen_node_v1::Event::DirectStarted { x, y } = event {
            let window = wm
                .mirror
                .windows
                .iter()
                .find(|(_, w)| w.node.as_ref().is_some_and(|n| n.id() == proxy.id()))
                .map(|(id, _)| *id);
            if let Some(id) = window {
                let (dx, dy) = wm.chrome.content_offset(id);
                wm.pending.push(Pending::Input(Input::DirectStarted {
                    id,
                    at: PointF::new(x - dx, y - dy),
                }));
            }
        }
    }
}
