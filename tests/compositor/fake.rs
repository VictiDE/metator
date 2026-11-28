//! A fake compositor: a minimal `limen_window_manager_v1` server for tests.
//!
//! It follows docs/window-management.md of limen-protocols strictly where a
//! window manager can get things wrong: update-state requests outside an
//! update and `update_finish` without an update are `sequence_order` errors
//! on the manager; `get_node` twice, negative sizes and invalid motion are
//! posted as the protocol says. Requests on a closed window (other than
//! destroy) are ignored, as limen would, but recorded as violations so tests
//! can assert metator never makes them.
//!
//! It only records what it is asked; it moves nothing.

use std::collections::BTreeMap;
use std::sync::Arc;

use limen_protocols::window_management::server::{
    limen_decoration_v1, limen_key_binding_v1, limen_layer_v1, limen_node_v1, limen_output_v1,
    limen_pointer_binding_v1, limen_seat_v1, limen_shell_surface_v1, limen_window_manager_v1, limen_window_v1,
};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use limen_key_binding_v1::LimenKeyBindingV1;
use limen_node_v1::LimenNodeV1;
use limen_window_manager_v1::LimenWindowManagerV1;
use limen_window_v1::LimenWindowV1;

/// One request the window manager made, with windows named as the test
/// named them.
#[derive(Debug, Clone, PartialEq)]
pub enum Req {
    GetNode(String),
    Position(String, i32, i32),
    Size(String, i32, i32),
    Propose(String, i32, i32),
    States(String, u32),
    Show(String),
    Hide(String),
    PlaceTop(String),
    Spring(String, u32, f64, f64),
    Focus(String),
    ClearFocus,
    Close(String),
    DecorationMode(String, u32),
    NodeDestroyed(String),
    WindowDestroyed(String),
    /// keysym, modifiers
    NewBinding(u32, u32),
    Enable(u32, u32),
    Disable(u32, u32),
    BindingDestroyed(u32, u32),
    UpdateFinish,
    UpdateDirty,
    ManagerDestroyed,
    Other(String),
}

/// User data of a window resource: the test's name for it.
pub struct WindowData {
    pub name: String,
}

/// User data of a node: the window it belongs to.
pub struct NodeData {
    pub window: String,
}

/// User data of a key binding: its index in [`Fake::bindings`].
pub struct BindingData {
    pub index: usize,
}

#[derive(Debug)]
pub struct WindowState {
    pub resource: LimenWindowV1,
    pub closed: bool,
    pub has_node: bool,
}

#[derive(Debug)]
pub struct BindingState {
    pub resource: LimenKeyBindingV1,
    pub keysym: u32,
    pub modifiers: u32,
    pub enabled: bool,
    pub destroyed: bool,
}

/// The compositor's state.
#[derive(Default)]
pub struct Fake {
    pub manager: Option<LimenWindowManagerV1>,
    pub in_update: bool,
    pub updates_started: u32,
    pub updates_finished: u32,
    pub dirty_requests: u32,
    /// Every request, in order; tests take slices of it.
    pub log: Vec<Req>,
    /// Protocol errors this server posted.
    pub errors: Vec<String>,
    /// Requests limen would ignore, which a correct window manager does not
    /// make.
    pub violations: Vec<String>,
    pub windows: BTreeMap<String, WindowState>,
    pub bindings: Vec<BindingState>,
}

impl Fake {
    fn record(&mut self, req: Req) {
        self.log.push(req);
    }

    fn sequence_error(&mut self, what: &str) {
        let message = format!("{what} outside an update");
        self.errors.push(format!("sequence_order: {message}"));
        if let Some(manager) = &self.manager {
            manager.post_error(limen_window_manager_v1::Error::SequenceOrder, message);
        }
    }

    /// For update-state requests: true if the request may be applied.
    fn update_state(&mut self, what: &str) -> bool {
        if self.in_update {
            true
        } else {
            self.sequence_error(what);
            false
        }
    }

    /// True if requests on this window are still applied.
    fn window_open(&mut self, name: &str, what: &str) -> bool {
        match self.windows.get(name) {
            Some(w) if !w.closed => true,
            _ => {
                self.violations.push(format!("{what} on closed window {name}"));
                false
            }
        }
    }

    /// The enabled binding with this keysym and modifiers.
    pub fn binding(&self, keysym: u32, modifiers: u32) -> Option<&BindingState> {
        self.bindings
            .iter()
            .rev()
            .find(|b| !b.destroyed && b.enabled && b.keysym == keysym && b.modifiers == modifiers)
    }

    pub fn live_bindings(&self) -> usize {
        self.bindings.iter().filter(|b| !b.destroyed).count()
    }
}

/// Client data that records nothing.
pub struct NoClientData;

impl ClientData for NoClientData {
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

pub fn client_data() -> Arc<NoClientData> {
    Arc::new(NoClientData)
}

impl GlobalDispatch<LimenWindowManagerV1, ()> for Fake {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<LimenWindowManagerV1>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        let manager = init.init(resource, ());
        if state.manager.as_ref().is_some_and(|m| m.is_alive()) {
            state.errors.push("already_bound".into());
            manager.post_error(limen_window_manager_v1::Error::AlreadyBound, "a window manager is already bound");
            return;
        }
        state.manager = Some(manager);
        state.in_update = false;
    }
}

impl Dispatch<LimenWindowManagerV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        manager: &LimenWindowManagerV1,
        request: limen_window_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        use limen_window_manager_v1::Request;
        match request {
            Request::UpdateFinish => {
                if !state.in_update {
                    state.sequence_error("update_finish");
                    return;
                }
                state.in_update = false;
                state.updates_finished += 1;
                state.record(Req::UpdateFinish);
            }
            Request::UpdateDirty => {
                state.dirty_requests += 1;
                state.record(Req::UpdateDirty);
            }
            Request::Stop => {
                manager.finished();
                state.record(Req::Other("stop".into()));
            }
            Request::Destroy => {
                state.record(Req::ManagerDestroyed);
            }
            Request::GetShellSurface { id, surface: _ } => {
                init.init(id, ());
                state.record(Req::Other("get_shell_surface".into()));
            }
            Request::ExitSession => state.record(Req::Other("exit_session".into())),
            other => state.record(Req::Other(format!("{other:?}"))),
        }
    }
}

impl Dispatch<LimenWindowV1, WindowData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        window: &LimenWindowV1,
        request: limen_window_v1::Request,
        data: &WindowData,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        use limen_window_v1::Request;
        let name = data.name.clone();
        match request {
            Request::Destroy => state.record(Req::WindowDestroyed(name)),
            Request::GetNode { id } => {
                let node = init.init(id, NodeData { window: name.clone() });
                let has_node = state.windows.get(&name).is_some_and(|w| w.has_node);
                if has_node {
                    state.errors.push(format!("node_exists: {name}"));
                    window.post_error(limen_window_v1::Error::NodeExists, "the window already has a node");
                    return;
                }
                if let Some(w) = state.windows.get_mut(&name) {
                    w.has_node = true;
                }
                let _ = node;
                state.record(Req::GetNode(name));
            }
            Request::GetDecoration { id, .. } => {
                init.init(id, ());
                state.record(Req::Other(format!("get_decoration {name}")));
            }
            request => {
                if !state.update_state(&format!("window request {request:?}")) || !state.window_open(&name, "request") {
                    return;
                }
                match request {
                    Request::SetDecorationMode { mode } => {
                        let mode = mode.into_result().map(|m| m as u32).unwrap_or(u32::MAX);
                        state.record(Req::DecorationMode(name, mode));
                    }
                    Request::Close => state.record(Req::Close(name)),
                    Request::ProposeSize { width, height } => {
                        if width < 0 || height < 0 {
                            state.errors.push(format!("invalid_size: {name} {width}x{height}"));
                            window.post_error(limen_window_v1::Error::InvalidSize, "negative proposed size");
                            return;
                        }
                        state.record(Req::Propose(name, width, height));
                    }
                    Request::SetStates { states } => {
                        let bits = states.into_result().map(|s| s.bits()).unwrap_or(u32::MAX);
                        state.record(Req::States(name, bits));
                    }
                    other => state.record(Req::Other(format!("window {name} {other:?}"))),
                }
            }
        }
    }
}

impl Dispatch<LimenNodeV1, NodeData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        node: &LimenNodeV1,
        request: limen_node_v1::Request,
        data: &NodeData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_node_v1::Request;
        let name = data.window.clone();
        if let Request::Destroy = request {
            state.record(Req::NodeDestroyed(name));
            return;
        }
        if !state.update_state(&format!("node request {request:?}")) || !state.window_open(&name, "node request") {
            return;
        }
        match request {
            Request::SetPosition { x, y } => state.record(Req::Position(name, x, y)),
            Request::SetSize { width, height } => {
                if width < 0 || height < 0 {
                    state.errors.push(format!("invalid_size: node {name}"));
                    node.post_error(limen_node_v1::Error::InvalidSize, "negative size");
                    return;
                }
                state.record(Req::Size(name, width, height));
            }
            Request::SetMotionSpring {
                properties,
                stiffness,
                damping_ratio,
            } => {
                if stiffness <= 0.0 || damping_ratio <= 0.0 {
                    state.errors.push(format!("invalid_motion: {name}"));
                    node.post_error(limen_node_v1::Error::InvalidMotion, "spring parameters must be positive");
                    return;
                }
                let bits = properties.into_result().map(|p| p.bits()).unwrap_or(u32::MAX);
                state.record(Req::Spring(name, bits, stiffness, damping_ratio));
            }
            Request::Show => state.record(Req::Show(name)),
            Request::Hide => state.record(Req::Hide(name)),
            Request::PlaceTop => state.record(Req::PlaceTop(name)),
            other => state.record(Req::Other(format!("node {name} {other:?}"))),
        }
    }
}

impl Dispatch<limen_output_v1::LimenOutputV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_output_v1::LimenOutputV1,
        request: limen_output_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        state.record(Req::Other(format!("output {request:?}")));
    }
}

impl Dispatch<limen_seat_v1::LimenSeatV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_seat_v1::LimenSeatV1,
        request: limen_seat_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        use limen_seat_v1::Request;
        match request {
            Request::Destroy => state.record(Req::Other("seat destroy".into())),
            Request::GetKeyBinding { id, keysym, modifiers } => {
                let modifiers = modifiers.into_result().map(|m| m.bits()).unwrap_or(u32::MAX);
                let index = state.bindings.len();
                let resource = init.init(id, BindingData { index });
                state.bindings.push(BindingState {
                    resource,
                    keysym,
                    modifiers,
                    enabled: false,
                    destroyed: false,
                });
                state.record(Req::NewBinding(keysym, modifiers));
            }
            Request::GetPointerBinding { id, .. } => {
                init.init(id, ());
                state.record(Req::Other("get_pointer_binding".into()));
            }
            request => {
                if !state.update_state(&format!("seat request {request:?}")) {
                    return;
                }
                match request {
                    Request::FocusWindow { window } => {
                        let name = window
                            .data::<WindowData>()
                            .map(|d| d.name.clone())
                            .unwrap_or_default();
                        if state.window_open(&name, "focus_window") {
                            state.record(Req::Focus(name));
                        }
                    }
                    Request::ClearFocus => state.record(Req::ClearFocus),
                    other => state.record(Req::Other(format!("seat {other:?}"))),
                }
            }
        }
    }
}

impl Dispatch<LimenKeyBindingV1, BindingData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &LimenKeyBindingV1,
        request: limen_key_binding_v1::Request,
        data: &BindingData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_key_binding_v1::Request;
        let (keysym, modifiers) = {
            let b = &state.bindings[data.index];
            (b.keysym, b.modifiers)
        };
        match request {
            Request::Destroy => {
                state.bindings[data.index].destroyed = true;
                state.record(Req::BindingDestroyed(keysym, modifiers));
            }
            Request::Enable => {
                if state.update_state("key binding enable") {
                    state.bindings[data.index].enabled = true;
                    state.record(Req::Enable(keysym, modifiers));
                }
            }
            Request::Disable => {
                if state.update_state("key binding disable") {
                    state.bindings[data.index].enabled = false;
                    state.record(Req::Disable(keysym, modifiers));
                }
            }
            other => state.record(Req::Other(format!("binding {other:?}"))),
        }
    }
}

impl Dispatch<limen_layer_v1::LimenLayerV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_layer_v1::LimenLayerV1,
        request: limen_layer_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_layer_v1::Request;
        match request {
            Request::Destroy => state.record(Req::Other("layer destroy".into())),
            request => {
                if state.update_state(&format!("layer request {request:?}")) {
                    state.record(Req::Other(format!("layer {request:?}")));
                }
            }
        }
    }
}

impl Dispatch<limen_pointer_binding_v1::LimenPointerBindingV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_pointer_binding_v1::LimenPointerBindingV1,
        request: limen_pointer_binding_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_pointer_binding_v1::Request;
        match request {
            Request::Destroy => {}
            request => {
                if state.update_state("pointer binding request") {
                    state.record(Req::Other(format!("pointer binding {request:?}")));
                }
            }
        }
    }
}

impl Dispatch<limen_decoration_v1::LimenDecorationV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_decoration_v1::LimenDecorationV1,
        request: limen_decoration_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_decoration_v1::Request;
        match request {
            Request::Destroy => {}
            request => {
                if state.update_state("decoration request") {
                    state.record(Req::Other(format!("decoration {request:?}")));
                }
            }
        }
    }
}

impl Dispatch<limen_shell_surface_v1::LimenShellSurfaceV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_shell_surface_v1::LimenShellSurfaceV1,
        request: limen_shell_surface_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        use limen_shell_surface_v1::Request;
        match request {
            Request::Destroy => {}
            Request::GetNode { id } => {
                init.init(id, NodeData { window: "shell".into() });
            }
            request => {
                if state.update_state("shell surface request") {
                    state.record(Req::Other(format!("shell surface {request:?}")));
                }
            }
        }
    }
}
