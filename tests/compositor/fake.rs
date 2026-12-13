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

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use limen_protocols::window_management::server::{
    limen_decoration_v1, limen_gesture_binding_v1, limen_key_binding_v1, limen_layer_v1, limen_node_v1,
    limen_output_v1, limen_pointer_binding_v1, limen_seat_v1, limen_shell_surface_v1, limen_view_v1,
    limen_window_effects_v1, limen_window_manager_v1, limen_window_shader_v1, limen_window_v1, limen_workspace_v1,
};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use wayland_server::protocol::wl_compositor::{self, WlCompositor};
use wayland_server::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_server::protocol::wl_output::{self, WlOutput};
use wayland_server::protocol::wl_seat::{self, WlSeat};
use wayland_server::protocol::wl_surface::{self, WlSurface};
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use limen_gesture_binding_v1::LimenGestureBindingV1;
use limen_key_binding_v1::LimenKeyBindingV1;
use limen_node_v1::LimenNodeV1;
use limen_pointer_binding_v1::LimenPointerBindingV1;
use limen_window_manager_v1::LimenWindowManagerV1;
use limen_window_v1::LimenWindowV1;

/// The button a wheel binding is kept under among the pointer bindings,
/// plus its step.
pub const WHEEL_BUTTON: u32 = 0x1_0000;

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
    /// `set_tag`.
    Tag(String, String),
    /// `set_secret`.
    Secret(String, u32),
    /// A view of this window (`get_view`), and its node's box: position,
    /// then size.
    View(String),
    ViewDestroyed(String),
    NodeDestroyed(String),
    WindowDestroyed(String),
    /// keysym, modifiers
    NewBinding(u32, u32),
    Enable(u32, u32),
    Disable(u32, u32),
    BindingDestroyed(u32, u32),
    /// button, modifiers
    NewPointerBinding(u32, u32),
    /// `get_wheel_binding`: step, modifiers. Kept among the pointer
    /// bindings with the button [`WHEEL_BUTTON`] + step.
    NewWheelBinding(u32, u32),
    /// `warp_pointer`: x, y.
    Warp(f64, f64),
    PointerEnable(u32, u32),
    /// kind, fingers, modifiers
    NewGestureBinding(u32, u32, u32),
    /// fingers
    GestureEnable(u32),
    StartPointerOp,
    EndPointerOp,
    BeginDirect(String),
    DirectPosition(String, f64, f64),
    EndDirect(String, f64, f64),
    Opacity(String, f64),
    /// A layer surface by namespace.
    LayerHide(String),
    LayerShow(String),
    /// A decoration was made for this window, on this surface.
    Decoration(String, u32),
    DecorationOffset(String, i32, i32),
    SyncNextCommit(String),
    DecorationDestroyed(String),
    /// A shell surface (by its number, from 1) on this surface.
    ShellSurface(u32, u32),
    ShellDestroyed(u32),
    FocusShell(u32),
    /// A wl_surface by its protocol id.
    SurfaceCommit(u32),
    SurfaceDestroyed(u32),
    Scale(String, f64),
    /// width, height, radii (top left, top right, bottom right, bottom left).
    Clip(String, i32, i32, [f64; 4]),
    PlaceBottom(String),
    PlaceBelow(String),
    UpdateFinish,
    UpdateDirty,
    ManagerDestroyed,
    /// A group (`get_group`) by its name (`group N`), where it is put, the
    /// group a node joined (`None`: left its group), and what a node is
    /// confined to (`set_output`: the output's limen object id, or `None`,
    /// and whether to its usable area).
    Group(String),
    GroupPosition(String, i32, i32),
    SetGroup(String, Option<String>),
    Confine(String, Option<u32>, bool),
    /// `set_keyboard_layout`.
    KeyboardLayout(u32),
    /// `set_switches` of a key binding (keysym, modifiers, flags).
    Switches(u32, u32, u32),
    /// `toggle_shortcuts_inhibitor`.
    ToggleInhibitor,
    /// `set_pointer_tracking` (0 none, 1 windows).
    PointerTracking(u32),
    /// `set_pointer_regions`: x, y, width, height of each.
    PointerRegions(Vec<[i32; 4]>),
    Other(String),
    /// `limen_window_v1.get_effects`.
    GetEffects(String),
    /// A request of a window's effects object, as text: `corner 10`,
    /// `shadow ff000000 24 0 6 0`, `blur 12 0 1`, `dim 0.3 ff000000`,
    /// `color 1 1 0`, `shader some` or `shader none`.
    Effect(String, String),
    /// `create_window_shader` of a source of this many bytes, animated or
    /// not.
    CreateShader(u32, bool),
}

/// User data of an effects object: its window.
pub struct EffectsData {
    pub window: String,
}

/// A workspace as metator describes it (`limen_workspace_v1`).
#[derive(Debug, Clone, Default)]
pub struct FakeWorkspace {
    pub resource: Option<limen_workspace_v1::LimenWorkspaceV1>,
    pub id: String,
    pub name: String,
    pub coordinates: Vec<u32>,
    pub state: u32,
    pub capabilities: u32,
    /// The output's limen object id.
    pub output: Option<u32>,
    pub destroyed: bool,
}

/// User data of a decoration: its window.
pub struct DecorationData {
    pub window: String,
    pub surface: u32,
}

/// User data of a shell surface: its number.
pub struct ShellData {
    pub number: u32,
    pub surface: u32,
}

/// User data of a window resource: the test's name for it.
pub struct WindowData {
    pub name: String,
}

/// User data of a node: the window it belongs to.
pub struct NodeData {
    pub window: String,
}

/// User data of a view: the window it shows.
pub struct ViewData {
    pub window: String,
}

impl Dispatch<limen_view_v1::LimenViewV1, ViewData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_view_v1::LimenViewV1,
        request: limen_view_v1::Request,
        data: &ViewData,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            limen_view_v1::Request::Destroy => state.record(Req::ViewDestroyed(data.window.clone())),
            limen_view_v1::Request::GetNode { id } => {
                // Its requests are recorded as of a node named so.
                init.init(
                    id,
                    NodeData {
                        window: format!("view {}", data.window),
                    },
                );
            }
            _ => {}
        }
    }
}

/// User data of a key binding: its index in [`Fake::bindings`].
pub struct BindingData {
    pub index: usize,
}

/// User data of a pointer binding: its index in [`Fake::pointer_bindings`].
pub struct PointerBindingData {
    pub index: usize,
}

/// User data of a gesture binding: its index in [`Fake::gesture_bindings`].
pub struct GestureBindingData {
    pub index: usize,
}

#[derive(Debug)]
pub struct GestureBindingState {
    pub resource: LimenGestureBindingV1,
    pub kind: u32,
    pub fingers: u32,
    pub modifiers: u32,
    pub enabled: bool,
}

/// User data of a layer surface: its namespace.
pub struct LayerData {
    pub namespace: String,
}

/// A wl_output global: the connector name it tells.
pub struct OutputGlobal {
    pub name: String,
}

#[derive(Debug)]
pub struct PointerBindingState {
    pub resource: LimenPointerBindingV1,
    pub button: u32,
    pub modifiers: u32,
    pub enabled: bool,
}

#[derive(Debug)]
pub struct WindowState {
    pub resource: LimenWindowV1,
    pub closed: bool,
    pub has_node: bool,
    /// The proposals not answered yet, oldest first: serial, width, height
    /// (`Harness::resize` answers them as a client acks configures).
    pub proposals: Vec<(u32, i32, i32)>,
}

#[derive(Debug)]
pub struct BindingState {
    pub resource: LimenKeyBindingV1,
    pub keysym: u32,
    pub modifiers: u32,
    pub enabled: bool,
    pub destroyed: bool,
    /// Its switches (`set_switches`): 1 when locked, 2 not inhibitable.
    pub switches: u32,
}

/// The compositor's state.
#[derive(Default)]
pub struct Fake {
    /// Says it has `pointer_regions` (hot corners) when metator binds.
    pub pointer_regions: bool,
    /// Says it has `window_effects` when metator binds (off: a limen
    /// older than effects over windows).
    pub window_effects: bool,
    /// Window shaders made, by object id: `failed` sent to them answers
    /// with this message (None: `ready`).
    pub shader_answer: Option<String>,
    /// Says it has `workspaces`, `toplevel_management` and
    /// `output_details` (limen serves bars and taskbars) when metator binds.
    pub clients: bool,
    /// The features metator enabled (`enable_features`).
    pub features: u32,
    /// The workspaces metator describes (`get_workspace`), by object id.
    pub workspaces: BTreeMap<u32, FakeWorkspace>,
    /// Groups made so far, where each is, and the group each node is in:
    /// a member's `Position` is recorded where it is drawn (its own
    /// position plus its group's at the time).
    pub groups: u32,
    pub group_at: HashMap<String, (i32, i32)>,
    pub member_of: HashMap<String, String>,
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
    pub pointer_bindings: Vec<PointerBindingState>,
    pub gesture_bindings: Vec<GestureBindingState>,
    /// Window nodes, to send `direct_started` on.
    pub nodes: BTreeMap<String, LimenNodeV1>,
    /// Nodes in direct mode.
    pub direct: BTreeSet<String>,
    /// A pointer operation is in progress.
    pub pointer_op: bool,
    /// wl_output objects metator bound, by connector name.
    pub wl_outputs: Vec<String>,
    /// Surfaces that made `sync_next_commit` and have not committed since.
    pub syncs: BTreeSet<u32>,
    /// Shell surfaces made so far.
    pub shells: u32,
    /// Every `wl_surface` metator made, by protocol id.
    pub surfaces: HashMap<u32, WlSurface>,
    /// The keyboards metator got from a `wl_seat` (when the test offers one).
    pub keyboards: Vec<WlKeyboard>,
    pub serial: u32,
    /// The seat offers a pointer too (set before metator binds it).
    pub seat_pointer: bool,
    pub pointers: Vec<wayland_server::protocol::wl_pointer::WlPointer>,
    /// The surface the pointer is on (protocol id).
    pub pointer_on: Option<u32>,
    /// Serials of the presses (buttons, keys) sent to metator: what a popup
    /// grab may name (`popups.rs`).
    pub press_serials: Vec<u32>,
    /// xdg-shell (`popups.rs`): the bases bound, every popup made, the
    /// seat's grab (indices in `popups`, bottom to top), what happened.
    pub xdg_bases: Vec<wayland_protocols::xdg::shell::server::xdg_wm_base::XdgWmBase>,
    pub popups: Vec<super::popups::PopupState>,
    pub grab_stack: Vec<usize>,
    pub popup_log: super::popups::PopupLog,
    pub popup_violations: Vec<String>,
    /// A layer surface holds the keyboard exclusively: popup grabs are
    /// refused with `popup_done`, as limen refuses them.
    pub refuse_grabs: bool,
    /// The popup the keyboard is on (a grab gave it the keyboard).
    pub keyboard_on_popup: Option<usize>,
}

impl Fake {
    fn record(&mut self, req: Req) {
        self.log.push(req);
    }

    fn next_serial(&mut self) -> u32 {
        self.serial += 1;
        self.serial
    }

    /// The keyboard enters one of metator's surfaces, with these modifiers
    /// held (as a compositor sends them with `enter`).
    pub fn keyboard_enter(&mut self, surface: u32, mods_depressed: u32) {
        let surface = self.surfaces[&surface].clone();
        let serial = self.next_serial();
        for k in &self.keyboards {
            k.enter(serial, &surface, Vec::new());
            k.modifiers(serial, mods_depressed, 0, 0, 0);
        }
    }

    /// The keyboard leaves one of metator's surfaces.
    pub fn keyboard_leave(&mut self, surface: u32) {
        let surface = self.surfaces[&surface].clone();
        let serial = self.next_serial();
        for k in &self.keyboards {
            k.leave(serial, &surface);
        }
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

    /// Where a node is drawn as far as its requests say: its last position
    /// plus its group's now (a member's `Position` was recorded with the
    /// group's position of the time).
    pub fn drawn(&self, name: &str) -> Option<(i32, i32)> {
        let mut own = None;
        let mut group_of: Option<String> = None;
        let mut at = BTreeMap::new();
        for r in &self.log {
            match r {
                Req::GroupPosition(g, x, y) => {
                    at.insert(g.clone(), (*x, *y));
                }
                Req::SetGroup(n, g) if n == name => group_of = g.clone(),
                Req::Position(n, x, y) if n == name => {
                    let g = group_of.as_ref().and_then(|g| at.get(g)).copied().unwrap_or_default();
                    own = Some((x - g.0, y - g.1));
                }
                _ => {}
            }
        }
        let (x, y) = own?;
        let g = group_of.as_ref().and_then(|g| at.get(g)).copied().unwrap_or_default();
        Some((x + g.0, y + g.1))
    }

    /// True if requests on this window are still applied.
    fn window_open(&mut self, name: &str, what: &str) -> bool {
        if name.starts_with("shell ") || name.starts_with("group ") {
            return true;
        }
        // A view's node: its window must be open.
        let name = name.strip_prefix("view ").unwrap_or(name);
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

    /// The enabled pointer binding for a button and modifiers.
    pub fn pointer_binding(&self, button: u32, modifiers: u32) -> Option<&PointerBindingState> {
        self.pointer_bindings
            .iter()
            .rev()
            .find(|b| b.enabled && b.button == button && b.modifiers == modifiers)
    }

    /// The enabled swipe binding for this many fingers (without
    /// modifiers), the newest first, as limen picks.
    pub fn gesture_binding(&self, fingers: u32) -> Option<&GestureBindingState> {
        self.gesture_bindings
            .iter()
            .rev()
            .find(|b| b.enabled && b.kind == 0 && b.fingers == fingers && b.modifiers == 0)
    }

    fn direct_error(&mut self, node: &LimenNodeV1, what: String) {
        self.errors.push(format!("direct_state: {what}"));
        node.post_error(limen_node_v1::Error::DirectState, what);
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
        let revision = limen_protocols::window_management::REVISION;
        if manager.version() != revision {
            state.errors.push("revision".into());
            manager.post_error(
                limen_window_manager_v1::Error::Revision,
                format!(
                    "this compositor speaks revision {revision} of limen_window_management_v1; \
                     the window manager bound version {}",
                    manager.version()
                ),
            );
            return;
        }
        if state.manager.as_ref().is_some_and(|m| m.is_alive()) {
            state.errors.push("already_bound".into());
            manager.post_error(
                limen_window_manager_v1::Error::AlreadyBound,
                "a window manager is already bound",
            );
            return;
        }
        use limen_window_manager_v1::Capabilities as C;
        let mut caps = C::NestedPopups | C::SecretWindows | C::PointerWarp | C::WheelBindings;
        if state.pointer_regions {
            caps |= C::PointerRegions;
        }
        if state.clients {
            caps |= C::Workspaces | C::ToplevelManagement | C::OutputDetails;
        }
        if state.window_effects {
            caps |= C::WindowEffects | C::CaptureMarks;
        }
        manager.capabilities(caps);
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
                if !state.syncs.is_empty() {
                    let missing = std::mem::take(&mut state.syncs);
                    state.errors.push(format!("no_commit: surfaces {missing:?}"));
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
            Request::GetShellSurface { id, surface } => {
                state.shells += 1;
                let number = state.shells;
                let surface = surface.id().protocol_id();
                init.init(id, ShellData { number, surface });
                state.record(Req::ShellSurface(number, surface));
            }
            Request::ExitSession => state.record(Req::Other("exit_session".into())),
            Request::EnableFeatures { features } => {
                let bits = match features {
                    wayland_server::WEnum::Value(v) => v.bits(),
                    wayland_server::WEnum::Unknown(v) => v,
                };
                // Allowed with any capability that has features to enable:
                // the clients' ones, or capture_marks (offered with window
                // effects).
                if !state.clients && !state.window_effects {
                    state.errors.push("enable_features without the capability".into());
                }
                state.features |= bits;
            }
            Request::CreateWindowShader { id, size, flags, .. } => {
                if !state.window_effects {
                    state.errors.push("create_window_shader without the capability".into());
                }
                let animated = matches!(flags, wayland_server::WEnum::Value(f) if f.bits() & 1 != 0);
                let shader = init.init(id, ());
                state.record(Req::CreateShader(size, animated));
                match &state.shader_answer {
                    Some(message) => shader.failed(message.clone()),
                    None => shader.ready(),
                }
            }
            Request::GetWorkspace { id, workspace_id } => {
                if !state.clients {
                    state.errors.push("get_workspace without the capability".into());
                }
                let resource = init.init(id, ());
                state.workspaces.insert(
                    resource.id().protocol_id(),
                    FakeWorkspace {
                        resource: Some(resource),
                        id: workspace_id,
                        ..FakeWorkspace::default()
                    },
                );
            }
            Request::GetGroup { id } => {
                state.groups += 1;
                let name = format!("group {}", state.groups);
                init.init(id, NodeData { window: name.clone() });
                state.group_at.insert(name.clone(), (0, 0));
                state.record(Req::Group(name));
            }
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
                state.nodes.insert(name.clone(), node);
                state.record(Req::GetNode(name));
            }
            Request::GetDecoration { id, surface, .. } => {
                let surface = surface.id().protocol_id();
                init.init(
                    id,
                    DecorationData {
                        window: name.clone(),
                        surface,
                    },
                );
                state.record(Req::Decoration(name, surface));
            }
            Request::GetEffects { id } => {
                if !state.window_effects {
                    state.errors.push(format!("get_effects without the capability: {name}"));
                }
                init.init(id, EffectsData { window: name.clone() });
                state.record(Req::GetEffects(name));
            }
            // Not update state.
            Request::SetTag { tag } => state.record(Req::Tag(name, tag)),
            Request::SetSecret { secret } => state.record(Req::Secret(name, secret)),
            Request::GetView { id } => {
                init.init(id, ViewData { window: name.clone() });
                state.record(Req::View(name));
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
                    Request::ProposeSize { width, height, serial } => {
                        if width < 0 || height < 0 {
                            state.errors.push(format!("invalid_size: {name} {width}x{height}"));
                            window.post_error(limen_window_v1::Error::InvalidSize, "negative proposed size");
                            return;
                        }
                        if serial == 0 {
                            state.violations.push(format!("{name}: proposed with serial 0"));
                        }
                        if let Some(w) = state.windows.get_mut(&name) {
                            if w.proposals.last().is_some_and(|&(last, ..)| serial <= last) {
                                state.violations.push(format!("{name}: serial {serial} does not grow"));
                            }
                            w.proposals.push((serial, width, height));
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
            // A node destroyed in direct mode leaves it, as with end_direct
            // (limen_node_v1.destroy).
            state.direct.remove(&name);
            state.record(Req::NodeDestroyed(name));
            return;
        }
        if !state.update_state(&format!("node request {request:?}")) || !state.window_open(&name, "node request") {
            return;
        }
        match request {
            Request::SetPosition { x, y } if name.starts_with("group ") => {
                state.group_at.insert(name.clone(), (x, y));
                state.record(Req::GroupPosition(name, x, y));
            }
            Request::SetPosition { x, y } => {
                let (gx, gy) = state
                    .member_of
                    .get(&name)
                    .and_then(|g| state.group_at.get(g))
                    .copied()
                    .unwrap_or_default();
                state.record(Req::Position(name, x + gx, y + gy))
            }
            Request::SetGroup { group } => {
                let group = group.and_then(|g| g.data::<NodeData>().map(|d| d.window.clone()));
                if name.starts_with("group ") || group.as_ref().is_some_and(|g| !g.starts_with("group ")) {
                    state.errors.push(format!("invalid_group: {name} into {group:?}"));
                    return;
                }
                match &group {
                    Some(g) => state.member_of.insert(name.clone(), g.clone()),
                    None => state.member_of.remove(&name),
                };
                state.record(Req::SetGroup(name, group));
            }
            Request::SetOutput { output, area } => {
                let usable = matches!(area.into_result(), Ok(limen_node_v1::ConfineArea::UsableArea));
                state.record(Req::Confine(name, output.map(|o| o.id().protocol_id()), usable));
            }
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
                    node.post_error(
                        limen_node_v1::Error::InvalidMotion,
                        "spring parameters must be positive",
                    );
                    return;
                }
                let bits = properties.into_result().map(|p| p.bits()).unwrap_or(u32::MAX);
                state.record(Req::Spring(name, bits, stiffness, damping_ratio));
            }
            Request::Show => state.record(Req::Show(name)),
            Request::Hide => state.record(Req::Hide(name)),
            Request::PlaceTop => state.record(Req::PlaceTop(name)),
            Request::PlaceBottom => state.record(Req::PlaceBottom(name)),
            Request::PlaceBelow { other } => {
                let below = other.data::<NodeData>().map(|d| d.window.clone()).unwrap_or_default();
                state.record(Req::PlaceBelow(format!("{name} below {below}")));
            }
            Request::SetScale { scale } => {
                if scale <= 0.0 {
                    state.errors.push(format!("invalid_scale: {name}"));
                    node.post_error(limen_node_v1::Error::InvalidScale, "scale must be positive");
                    return;
                }
                state.record(Req::Scale(name, scale));
            }
            Request::SetClip {
                x: _,
                y: _,
                width,
                height,
                radius_top_left,
                radius_top_right,
                radius_bottom_right,
                radius_bottom_left,
            } => {
                let radii = [
                    radius_top_left,
                    radius_top_right,
                    radius_bottom_right,
                    radius_bottom_left,
                ];
                if width < 0 || height < 0 || radii.iter().any(|r| *r < 0.0) {
                    state.errors.push(format!("invalid_clip: {name}"));
                    node.post_error(limen_node_v1::Error::InvalidClip, "negative clip");
                    return;
                }
                state.record(Req::Clip(name, width, height, radii));
            }
            Request::SetOpacity { opacity } => {
                if !(0.0..=1.0).contains(&opacity) {
                    state.errors.push(format!("invalid_opacity: {name}"));
                    node.post_error(limen_node_v1::Error::InvalidOpacity, "opacity outside 0 to 1");
                    return;
                }
                state.record(Req::Opacity(name, opacity));
            }
            Request::BeginDirect => {
                if !state.direct.insert(name.clone()) {
                    state.direct_error(node, format!("begin_direct on {name} in direct mode"));
                    return;
                }
                state.record(Req::BeginDirect(name));
            }
            Request::SetDirectPosition { x, y } => {
                if !state.direct.contains(&name) {
                    state.direct_error(node, format!("set_direct_position on {name} outside direct mode"));
                    return;
                }
                state.record(Req::DirectPosition(name, x, y));
            }
            Request::EndDirect { velocity_x, velocity_y } => {
                if !state.direct.remove(&name) {
                    state.direct_error(node, format!("end_direct on {name} outside direct mode"));
                    return;
                }
                state.record(Req::EndDirect(name, velocity_x, velocity_y));
            }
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
                    switches: 0,
                });
                state.record(Req::NewBinding(keysym, modifiers));
            }
            Request::GetPointerBinding { id, button, modifiers } => {
                let modifiers = modifiers.into_result().map(|m| m.bits()).unwrap_or(u32::MAX);
                let index = state.pointer_bindings.len();
                let resource = init.init(id, PointerBindingData { index });
                state.pointer_bindings.push(PointerBindingState {
                    resource,
                    button,
                    modifiers,
                    enabled: false,
                });
                state.record(Req::NewPointerBinding(button, modifiers));
            }
            Request::GetWheelBinding { id, step, modifiers } => {
                let step = step.into_result().map(|s| s as u32).unwrap_or(u32::MAX);
                let modifiers = modifiers.into_result().map(|m| m.bits()).unwrap_or(u32::MAX);
                let index = state.pointer_bindings.len();
                let resource = init.init(id, PointerBindingData { index });
                state.pointer_bindings.push(PointerBindingState {
                    resource,
                    button: WHEEL_BUTTON + step,
                    modifiers,
                    enabled: false,
                });
                state.record(Req::NewWheelBinding(step, modifiers));
            }
            Request::GetGestureBinding {
                id,
                kind,
                fingers,
                modifiers,
            } => {
                let kind = kind.into_result().map(|k| k as u32).unwrap_or(u32::MAX);
                let modifiers = modifiers.into_result().map(|m| m.bits()).unwrap_or(u32::MAX);
                let index = state.gesture_bindings.len();
                let resource = init.init(id, GestureBindingData { index });
                state.gesture_bindings.push(GestureBindingState {
                    resource,
                    kind,
                    fingers,
                    modifiers,
                    enabled: false,
                });
                state.record(Req::NewGestureBinding(kind, fingers, modifiers));
            }
            request => {
                if !state.update_state(&format!("seat request {request:?}")) {
                    return;
                }
                match request {
                    Request::FocusWindow { window } => {
                        let name = window.data::<WindowData>().map(|d| d.name.clone()).unwrap_or_default();
                        if state.window_open(&name, "focus_window") {
                            state.record(Req::Focus(name));
                        }
                    }
                    Request::ClearFocus => state.record(Req::ClearFocus),
                    Request::SetKeyboardLayout { index } => state.record(Req::KeyboardLayout(index)),
                    Request::ToggleShortcutsInhibitor => state.record(Req::ToggleInhibitor),
                    Request::SetPointerTracking { mode } => {
                        let mode = match mode {
                            wayland_server::WEnum::Value(m) => m as u32,
                            wayland_server::WEnum::Unknown(m) => m,
                        };
                        state.record(Req::PointerTracking(mode));
                    }
                    Request::SetPointerRegions { regions } => {
                        let int = |b: &[u8]| i32::from_ne_bytes([b[0], b[1], b[2], b[3]]);
                        let rects = regions
                            .chunks_exact(16)
                            .map(|r| [int(&r[0..4]), int(&r[4..8]), int(&r[8..12]), int(&r[12..16])])
                            .collect();
                        state.record(Req::PointerRegions(rects));
                    }
                    Request::FocusShellSurface { shell_surface } => {
                        let number = shell_surface.data::<ShellData>().map_or(0, |d| d.number);
                        state.record(Req::FocusShell(number));
                    }
                    Request::StartPointerOp => {
                        state.pointer_op = true;
                        state.record(Req::StartPointerOp);
                    }
                    Request::EndPointerOp => {
                        state.pointer_op = false;
                        state.record(Req::EndPointerOp);
                    }
                    Request::WarpPointer { x, y } => state.record(Req::Warp(x, y)),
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
            Request::SetSwitches { flags } => {
                if state.update_state("key binding set_switches") {
                    let flags = match flags {
                        wayland_server::WEnum::Value(f) => f.bits(),
                        wayland_server::WEnum::Unknown(f) => f,
                    };
                    state.bindings[data.index].switches = flags;
                    state.record(Req::Switches(keysym, modifiers, flags));
                }
            }
            other => state.record(Req::Other(format!("binding {other:?}"))),
        }
    }
}

impl Dispatch<limen_layer_v1::LimenLayerV1, LayerData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_layer_v1::LimenLayerV1,
        request: limen_layer_v1::Request,
        data: &LayerData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_layer_v1::Request;
        let name = data.namespace.clone();
        match request {
            Request::Destroy => state.record(Req::Other("layer destroy".into())),
            request => {
                if state.update_state(&format!("layer request {request:?}")) {
                    match request {
                        Request::Hide => state.record(Req::LayerHide(name)),
                        Request::Show => state.record(Req::LayerShow(name)),
                        other => state.record(Req::Other(format!("layer {other:?}"))),
                    }
                }
            }
        }
    }
}

impl Dispatch<LimenPointerBindingV1, PointerBindingData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &LimenPointerBindingV1,
        request: limen_pointer_binding_v1::Request,
        data: &PointerBindingData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_pointer_binding_v1::Request;
        let (button, modifiers) = {
            let b = &state.pointer_bindings[data.index];
            (b.button, b.modifiers)
        };
        match request {
            Request::Destroy => state.pointer_bindings[data.index].enabled = false,
            Request::Enable => {
                if state.update_state("pointer binding enable") {
                    state.pointer_bindings[data.index].enabled = true;
                    state.record(Req::PointerEnable(button, modifiers));
                }
            }
            request => {
                if state.update_state("pointer binding request") {
                    state.record(Req::Other(format!("pointer binding {request:?}")));
                }
            }
        }
    }
}

impl Dispatch<LimenGestureBindingV1, GestureBindingData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &LimenGestureBindingV1,
        request: limen_gesture_binding_v1::Request,
        data: &GestureBindingData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_gesture_binding_v1::Request;
        let fingers = state.gesture_bindings[data.index].fingers;
        match request {
            Request::Destroy => state.gesture_bindings[data.index].enabled = false,
            Request::Enable => {
                if state.update_state("gesture binding enable") {
                    state.gesture_bindings[data.index].enabled = true;
                    state.record(Req::GestureEnable(fingers));
                }
            }
            Request::Disable => {
                if state.update_state("gesture binding disable") {
                    state.gesture_bindings[data.index].enabled = false;
                }
            }
            other => state.record(Req::Other(format!("gesture binding {other:?}"))),
        }
    }
}

impl GlobalDispatch<WlOutput, OutputGlobal> for Fake {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlOutput>,
        global: &OutputGlobal,
        init: &mut DataInit<'_, Self>,
    ) {
        let output = init.init(resource, ());
        if output.version() >= 4 {
            output.name(global.name.clone());
        }
        if output.version() >= 2 {
            output.done();
        }
        state.wl_outputs.push(global.name.clone());
    }
}

impl Dispatch<WlOutput, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlOutput,
        request: wl_output::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        state.record(Req::Other(format!("wl_output {request:?}")));
    }
}

impl Dispatch<limen_decoration_v1::LimenDecorationV1, DecorationData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_decoration_v1::LimenDecorationV1,
        request: limen_decoration_v1::Request,
        data: &DecorationData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_decoration_v1::Request;
        let name = data.window.clone();
        match request {
            Request::Destroy => {
                state.decoration_gone(&name);
                state.record(Req::DecorationDestroyed(name));
            }
            // "May be made at any time and takes effect at once."
            Request::GetPopup { popup } => {
                state.decoration_get_popup(&name, &popup);
                state.record(Req::Other(format!("decoration {name} get_popup")));
            }
            request => {
                if !state.update_state("decoration request") {
                    return;
                }
                if state.windows.get(&name).is_some_and(|w| w.closed) {
                    // Inert, as limen makes it; not a mistake of metator's.
                    return;
                }
                match request {
                    Request::SetOffset { x, y } => state.record(Req::DecorationOffset(name, x, y)),
                    Request::SyncNextCommit => {
                        state.syncs.insert(data.surface);
                        state.record(Req::SyncNextCommit(name));
                    }
                    other => state.record(Req::Other(format!("decoration {name} {other:?}"))),
                }
            }
        }
    }
}

impl Dispatch<limen_shell_surface_v1::LimenShellSurfaceV1, ShellData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_shell_surface_v1::LimenShellSurfaceV1,
        request: limen_shell_surface_v1::Request,
        data: &ShellData,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        use limen_shell_surface_v1::Request;
        match request {
            Request::Destroy => state.record(Req::ShellDestroyed(data.number)),
            Request::GetNode { id } => {
                init.init(
                    id,
                    NodeData {
                        window: format!("shell {}", data.number),
                    },
                );
            }
            request => {
                if state.update_state("shell surface request") {
                    if let Request::SyncNextCommit = request {
                        state.syncs.insert(data.surface);
                    }
                    state.record(Req::Other(format!("shell surface {request:?}")));
                }
            }
        }
    }
}

impl GlobalDispatch<WlCompositor, ()> for Fake {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlCompositor>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

impl Dispatch<WlCompositor, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlCompositor,
        request: wl_compositor::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let wl_compositor::Request::CreateSurface { id } = request {
            let surface = init.init(id, ());
            state.surfaces.insert(surface.id().protocol_id(), surface);
        }
    }
}

impl Dispatch<WlSurface, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        surface: &WlSurface,
        request: wl_surface::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let id = surface.id().protocol_id();
        match request {
            wl_surface::Request::Commit => {
                state.syncs.remove(&id);
                state.record(Req::SurfaceCommit(id));
                state.popup_committed(id);
            }
            wl_surface::Request::Destroy => {
                if state.syncs.contains(&id) {
                    state.errors.push(format!(
                        "surface {id} destroyed between sync_next_commit and its commit"
                    ));
                }
                state.record(Req::SurfaceDestroyed(id));
            }
            _ => {}
        }
    }
}

/// A `wl_seat` with a keyboard, for the keyboard on metator's own surfaces.
impl GlobalDispatch<WlSeat, ()> for Fake {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlSeat>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        let seat = init.init(resource, ());
        let mut capabilities = wl_seat::Capability::Keyboard;
        if state.seat_pointer {
            capabilities |= wl_seat::Capability::Pointer;
        }
        seat.capabilities(capabilities);
    }
}

impl Dispatch<WlSeat, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlSeat,
        request: wl_seat::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_seat::Request::GetKeyboard { id } => {
                let keyboard = init.init(id, ());
                state.keyboards.push(keyboard);
            }
            wl_seat::Request::GetPointer { id } => {
                let pointer = init.init(id, ());
                state.pointers.push(pointer);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Fake {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlKeyboard,
        _: wl_keyboard::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<limen_workspace_v1::LimenWorkspaceV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &limen_workspace_v1::LimenWorkspaceV1,
        request: limen_workspace_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_workspace_v1::Request;
        let key = resource.id().protocol_id();
        if !matches!(request, Request::Destroy) && !state.in_update {
            state.sequence_error("a workspace request");
            return;
        }
        let Some(ws) = state.workspaces.get_mut(&key) else {
            return;
        };
        match request {
            Request::Destroy => ws.destroyed = true,
            Request::SetName { name } => ws.name = name,
            Request::SetCoordinates { coordinates } => {
                ws.coordinates = coordinates
                    .chunks_exact(4)
                    .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
                    .collect()
            }
            Request::SetState { state: s } => {
                ws.state = match s {
                    wayland_server::WEnum::Value(v) => v.bits(),
                    wayland_server::WEnum::Unknown(v) => v,
                }
            }
            Request::SetCapabilities { capabilities } => {
                ws.capabilities = match capabilities {
                    wayland_server::WEnum::Value(v) => v.bits(),
                    wayland_server::WEnum::Unknown(v) => v,
                }
            }
            Request::SetOutput { output } => ws.output = output.map(|o| o.id().protocol_id()),
            _ => {}
        }
    }
}

impl Fake {
    /// The workspaces metator describes now, by name.
    pub fn live_workspaces(&self) -> Vec<&FakeWorkspace> {
        let mut list: Vec<&FakeWorkspace> = self.workspaces.values().filter(|w| !w.destroyed).collect();
        list.sort_by_key(|w| (w.output, w.coordinates.clone()));
        list
    }

    /// The live workspace named `name`.
    pub fn workspace_named(&self, name: &str) -> &FakeWorkspace {
        self.live_workspaces()
            .into_iter()
            .find(|w| w.name == name)
            .unwrap_or_else(|| panic!("no workspace named {name}: {:?}", self.live_workspaces()))
    }
}

impl Dispatch<limen_window_effects_v1::LimenWindowEffectsV1, EffectsData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &limen_window_effects_v1::LimenWindowEffectsV1,
        request: limen_window_effects_v1::Request,
        data: &EffectsData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use limen_window_effects_v1::Request;
        let name = data.window.clone();
        if !matches!(request, Request::Destroy) && !state.in_update {
            state.violations.push(format!("an effect outside an update: {name}"));
        }
        let text = match request {
            Request::Destroy => "destroy".to_owned(),
            Request::SetCornerRadius { top_left, .. } => format!("corner {top_left}"),
            Request::SetShadow {
                color,
                radius,
                dx,
                dy,
                spread,
            } => format!("shadow {color:08x} {radius} {dx} {dy} {spread}"),
            Request::SetBlur {
                sigma,
                tint,
                saturation,
            } => format!("blur {sigma} {tint:08x} {saturation}"),
            Request::SetDim { amount, color } => format!("dim {amount} {color:08x}"),
            Request::SetColor {
                saturation,
                brightness,
                tint,
            } => format!("color {saturation} {brightness} {tint:08x}"),
            Request::SetShader { shader } => format!("shader {}", if shader.is_some() { "some" } else { "none" }),
            other => format!("{other:?}"),
        };
        state.record(Req::Effect(name, text));
    }
}

impl Dispatch<limen_window_shader_v1::LimenWindowShaderV1, ()> for Fake {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &limen_window_shader_v1::LimenWindowShaderV1,
        _: limen_window_shader_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}
