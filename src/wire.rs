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
//!   as [`Input::WindowInfo`].
//! - **Output identity.** limen names the wl_output global of each output.
//!   metator binds that wl_output (version 4) to learn its connector name
//!   (`DP-1`), which survives unplugging, and gives it to the model as the
//!   output's key ([`Input::OutputKey`]); until then the key is the global's
//!   name. The whole output's geometry goes in as [`Input::OutputGeometry`].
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
use std::sync::mpsc::Receiver;
use std::thread;

use limen_protocols::window_management::client::limen_layer_v1::Layer;
use limen_protocols::window_management::client::limen_node_v1::{self, LimenNodeV1};
use limen_protocols::window_management::client::limen_seat_v1;
use limen_protocols::window_management::client::limen_window_v1::{self, States};
use victi_config::ConfigEvent;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use crate::bindings::actions::Named;
use crate::bindings::pointer::PointerBindings;
use crate::conn::{Pending, Wm};
use crate::geom::{IRect, PointF};
use crate::inbox::{Inbound, Inbox};
use crate::ipc;
use crate::mirror::{LayerId, Mirror, MirrorWindow};
use crate::model::{Effect, Input, Model, OutputId, Request, SeatId, Targets, WindowId, WindowInfo, WindowTarget};
use crate::policy::{ExtraConfig, Policy};
use crate::stack::interact::Edges;
use crate::state_out;

/// The highest wl_output version metator binds (4 has `name`).
const WL_OUTPUT_VERSION: u32 = 4;

/// What a bound wl_output said about itself.
struct Identity {
    proxy: WlOutput,
    /// The connector name, from `wl_output.name`.
    name: Option<String>,
    /// The name as of the last `done`.
    done: Option<String>,
    /// The key last given to the model.
    fed: Option<String>,
}

/// The state of this part of the connection.
pub struct Wire {
    globals: GlobalList,
    pub(crate) pointer: PointerBindings,
    policy: Policy,
    extra: ExtraConfig,
    /// A new policy, applied at the next update.
    pending_policy: Option<Policy>,
    fed_info: BTreeMap<WindowId, WindowInfo>,
    fed_geometry: BTreeMap<OutputId, IRect>,
    identities: BTreeMap<OutputId, Identity>,
    sent_opacity: BTreeMap<WindowId, f64>,
    hidden_layers: BTreeSet<LayerId>,
    direct: BTreeSet<WindowId>,
    inbox: Inbox,
    ipc: Option<ipc::Server>,
}

/// What [`Wire::new`] needs from [`crate::Options`].
pub struct WireOptions {
    pub extra: ExtraConfig,
    pub extra_events: Option<Receiver<ConfigEvent<ExtraConfig>>>,
    pub ipc_socket: Option<PathBuf>,
}

impl Wire {
    pub fn new(globals: GlobalList, options: WireOptions, model: &mut Model) -> std::io::Result<Wire> {
        let policy = options.extra.policy().unwrap_or_else(|e| {
            tracing::warn!("metator-extra.toml: {e}; using the defaults");
            Policy::default()
        });
        model.apply(Input::Rules(policy.rules.clone()));
        model.apply(Input::Focus(policy.focus));
        let inbox = Inbox::new()?;
        if let Some(events) = options.extra_events {
            let sender = inbox.sender()?;
            thread::Builder::new().name("metator-extra".into()).spawn(move || {
                for event in events {
                    if !sender.send(Inbound::Extra(event)) {
                        return;
                    }
                }
            })?;
        }
        let ipc = match options.ipc_socket {
            Some(path) => match ipc::Server::start(&path, inbox.sender()?, state_out::snapshot(model)) {
                Ok(server) => Some(server),
                Err(e) => {
                    tracing::warn!("ipc: not listening on {}: {e}", path.display());
                    None
                }
            },
            None => None,
        };
        Ok(Wire {
            globals,
            pointer: PointerBindings::new(policy.pointer_bindings.clone()),
            policy,
            extra: options.extra,
            pending_policy: None,
            fed_info: BTreeMap::new(),
            fed_geometry: BTreeMap::new(),
            identities: BTreeMap::new(),
            sent_opacity: BTreeMap::new(),
            hidden_layers: BTreeSet::new(),
            direct: BTreeSet::new(),
            inbox,
            ipc,
        })
    }

    /// The socket the main loop polls for messages from other threads.
    pub fn inbox_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.inbox.fd()
    }

    pub fn ipc_path(&self) -> Option<&std::path::Path> {
        self.ipc.as_ref().map(|s| s.path())
    }
}

/// What the mirror knows about a window, as the model takes it.
fn info_of(window: &MirrorWindow) -> WindowInfo {
    WindowInfo {
        identifier: window.identifier.clone(),
        app_id: window.app_id.clone(),
        title: window.title.clone(),
        parent: window.parent,
        min_size: window.size_hints.min,
        max_size: window.size_hints.max,
    }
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
        Event::MoveRequested { seat: s } => Request::Move { seat: seat(s)? },
        Event::ResizeRequested { seat: s, edges } => {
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
    pub(crate) fn feed(&mut self, qh: &QueueHandle<Wm>) {
        if let Some(policy) = self.wire.pending_policy.take() {
            if policy.rules != self.wire.policy.rules {
                self.model.apply(Input::Rules(policy.rules.clone()));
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
            if let Some(name) = output.wl_output
                && !self.wire.identities.contains_key(&id)
            {
                let global = self.wire.globals.contents().with_list(|list| {
                    list.iter()
                        .find(|g| g.name == name && g.interface == "wl_output")
                        .map(|g| g.version)
                });
                if let Some(version) = global {
                    let proxy: WlOutput =
                        self.wire
                            .globals
                            .registry()
                            .bind(name, version.min(WL_OUTPUT_VERSION), qh, id);
                    self.wire.identities.insert(
                        id,
                        Identity {
                            proxy,
                            name: None,
                            done: None,
                            fed: None,
                        },
                    );
                }
            }
            if !known.contains(&id) {
                continue;
            }
            if let Some(geometry) = output.geometry
                && self.wire.fed_geometry.get(&id) != Some(&geometry)
            {
                self.model.apply(Input::OutputGeometry { id, rect: geometry });
                self.wire.fed_geometry.insert(id, geometry);
            }
            if let Some(identity) = self.wire.identities.get_mut(&id)
                && let Some(name) = identity.done.clone()
                && identity.fed.as_ref() != Some(&name)
            {
                self.model.apply(Input::OutputKey { id, key: name.clone() });
                identity.fed = Some(name);
            }
        }
        let gone: Vec<OutputId> = self
            .wire
            .identities
            .keys()
            .filter(|id| !self.mirror.outputs.contains_key(id))
            .copied()
            .collect();
        for id in gone {
            if let Some(identity) = self.wire.identities.remove(&id)
                && identity.proxy.version() >= 3
            {
                identity.proxy.release();
            }
            self.wire.fed_geometry.remove(&id);
        }

        for (&id, window) in &self.mirror.windows {
            if self.model.window(id).is_none() {
                continue;
            }
            let info = info_of(window);
            if self.wire.fed_info.get(&id) != Some(&info) {
                self.model.apply(Input::WindowInfo { id, info: info.clone() });
                self.wire.fed_info.insert(id, info);
            }
        }
    }

    /// A queued input, completed from the mirror: a new window comes with
    /// what it said about itself.
    pub(crate) fn enrich(&mut self, input: Input) -> Input {
        match input {
            Input::WindowAdded { id } => match self.mirror.windows.get(&id) {
                Some(window) => {
                    let info = info_of(window);
                    self.wire.fed_info.insert(id, info.clone());
                    Input::WindowOpened { id, info }
                }
                None => input,
            },
            Input::WindowClosed { id } => {
                self.wire.fed_info.remove(&id);
                self.wire.sent_opacity.remove(&id);
                self.wire.direct.remove(&id);
                input
            }
            input => input,
        }
    }

    /// After focus: pointer bindings on new seats, opacity, and the layers
    /// a fullscreen window covers.
    pub(crate) fn sync_more(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        for (&id, seat) in &self.mirror.seats {
            if !self.wire.pointer.has_seat(id) {
                self.wire.pointer.register_seat(id, &seat.proxy, qh);
            }
        }

        for (id, window) in &self.mirror.windows {
            let (Some(target), Some(node)) = (targets.windows.get(id), &window.node) else {
                continue;
            };
            let sent = self.wire.sent_opacity.get(id).copied().unwrap_or(1.0);
            if target.opacity != sent {
                node.set_opacity(target.opacity);
                self.wire.sent_opacity.insert(*id, target.opacity);
            }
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
                    node.set_direct_position(at.x, at.y);
                }
            }
            Effect::EndDirect(id, velocity) => {
                if let Some(node) = node(self, id)
                    && self.wire.direct.remove(&id)
                {
                    node.end_direct(velocity.x, velocity.y);
                }
            }
        }
    }

    /// After `update_finish`: the shell learns the new state.
    pub(crate) fn publish_state(&mut self) {
        if let Some(server) = &self.wire.ipc {
            server.publish(state_out::snapshot(&self.model));
        }
    }

    /// The inbox has messages: queue actions and policy changes for the
    /// next update and ask for it.
    pub(crate) fn wake(&mut self) {
        let mut dirty = false;
        for message in self.wire.inbox.drain() {
            match message {
                Inbound::Action(Named::Config(action)) => {
                    self.pending.push(Pending::Action(action));
                    dirty = true;
                }
                Inbound::Action(Named::Command(command)) => {
                    self.pending.push(Pending::Input(Input::Command(command)));
                    dirty = true;
                }
                Inbound::Extra(ConfigEvent::Updated(extra)) => {
                    if extra == self.wire.extra {
                        continue;
                    }
                    match extra.policy() {
                        Ok(policy) => {
                            tracing::info!("metator-extra.toml changed");
                            self.wire.pending_policy = Some(policy);
                            self.wire.extra = extra;
                            dirty = true;
                        }
                        Err(e) => tracing::warn!("metator-extra.toml not applied: {e}"),
                    }
                }
                Inbound::Extra(ConfigEvent::Failed(e)) => {
                    tracing::warn!("metator-extra.toml not applied, keeping the last good one: {e}");
                }
            }
        }
        if dirty {
            self.manager.update_dirty();
        }
    }

    /// Destroys this part's objects, after `finished`.
    pub(crate) fn wire_teardown(&mut self) {
        self.wire.pointer.destroy_all();
        for (_, identity) in std::mem::take(&mut self.wire.identities) {
            if identity.proxy.version() >= 3 {
                identity.proxy.release();
            }
        }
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
                wm.pending.push(Pending::Input(Input::DirectStarted {
                    id,
                    at: PointF::new(x, y),
                }));
            }
        }
    }
}

impl Dispatch<WlOutput, OutputId> for Wm {
    fn event(
        wm: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        id: &OutputId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(identity) = wm.wire.identities.get_mut(id) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => identity.name = Some(name),
            wl_output::Event::Done if identity.done != identity.name => {
                identity.done = identity.name.clone();
                // The model learns the name in the next update.
                wm.manager.update_dirty();
            }
            _ => {}
        }
    }
}
