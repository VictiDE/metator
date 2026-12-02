//! What metator tells other clients through limen, and what they ask of it
//! that way, besides the shell's socket:
//!
//! - **Workspaces for bars** (capability `workspaces`): each workspace as a
//!   `limen_workspace_v1`, which limen serves as `ext-workspace-v1`
//!   (waybar's `ext/workspaces`, scaena's `workspaces` service). One group
//!   per output. Name: the settings' name, else the number people use
//!   (`focus-workspace N`: the index on its output, or the workspace's
//!   number with fixed workspaces); coordinates: that number less one, so
//!   bars sort by it. States: `active` (shown), `urgent`, and `hidden` for
//!   the empty workspace at the end of dynamic workspaces unless it is
//!   shown (a bar shows the workspaces in use; the empty one is there to
//!   be gone to). Id (`ext_workspace_handle_v1.id`, stable across
//!   sessions as the protocol asks): `number-N` with fixed workspaces,
//!   `named-NAME` for a named one, none for a dynamic one (temporary: the
//!   protocol's clients keep nothing for it). Each workspace keeps its one
//!   object while it exists, whatever its index becomes, so a bar's button
//!   follows it. Capabilities: `activate` (shows it where it is and
//!   focuses that output: [`Command::FocusWorkspaceId`]) and `assign`
//!   (moves it to that output, shown there:
//!   [`Command::MoveWorkspaceIdToOutput`]); not for the empty one at the
//!   end, nor an output's only fixed workspace. `remove`, `deactivate` and
//!   `create_workspace` are not offered: dynamic workspaces come and go by
//!   themselves, fixed ones stay, and each output always shows one.
//! - **Taskbars' requests** (capability `toplevel_management`):
//!   `limen_window_v1.taskbar_request` runs the actions the bindings run
//!   ([`taskbar_input`]), and windows tell taskbars they are minimized
//!   (the `minimized` state bit, `wire::states`).
//! - **Struts**: room kept free at each side of every output, from
//!   `[layout.struts]` and from `set-struts` on the shell's socket, held
//!   under a name by the process that asked while it runs (`Owner`); they
//!   add up per side,
//!   and the usable area windows are laid out in is what limen says
//!   (panels' exclusive zones) less them.

use std::collections::BTreeMap;

use limen_protocols::window_management::client::limen_window_manager_v1::Capabilities;
use limen_protocols::window_management::client::limen_window_v1::TaskbarRequest;
use limen_protocols::window_management::client::limen_workspace_v1::{self, LimenWorkspaceV1};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use crate::conn::{Pending, Wm};
use crate::model::{Command, Input, OutputId, Request, WindowId, WorkspaceId};

/// What a workspace was last described as.
#[derive(Debug, Clone, PartialEq)]
struct Facts {
    id: String,
    name: String,
    coordinate: u32,
    state: u32,
    capabilities: u32,
    output: Option<OutputId>,
}

struct Published {
    proxy: LimenWorkspaceV1,
    sent: Facts,
}

/// Who holds struts: the process that asked, while it runs, or, where
/// its process cannot be watched (no process id from the socket, or
/// metator's own, in tests), the connection, while it stays open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Process(i32),
    Connection(u64),
}

/// Struts a client asked for (`set-struts`).
#[derive(Debug, Clone, PartialEq)]
pub struct LiveStruts {
    pub owner: Owner,
    pub name: String,
    /// The output by connector name; `None` for every output.
    pub output: Option<String>,
    /// Left, top, right, bottom, logical pixels.
    pub sides: [u32; 4],
}

/// This part's state.
#[derive(Default)]
pub struct Clients {
    workspaces: BTreeMap<WorkspaceId, Published>,
    /// `[layout.struts]`: left, top, right, bottom.
    pub(crate) config_struts: [u32; 4],
    pub(crate) live_struts: Vec<LiveStruts>,
}

/// The most room struts keep on one side, whatever adds up.
const MAX_STRUT: u32 = victi_config::MAX_STRUT;

impl Clients {
    /// The struts of the output named `key`: the settings' and every
    /// client's for it (or for all outputs), side by side, added up.
    pub fn struts_for(&self, key: &str) -> [i32; 4] {
        let mut sides = self.config_struts;
        for live in &self.live_struts {
            if live.output.as_deref().is_none_or(|o| o == key) {
                for (s, add) in sides.iter_mut().zip(live.sides) {
                    *s = s.saturating_add(add);
                }
            }
        }
        sides.map(|s| s.min(MAX_STRUT) as i32)
    }

    /// `set-struts` from `owner`: it replaces what that name held for that
    /// output (or for every output); the latest owner holds it. All zero
    /// drops it. Returns whether anything changed.
    pub fn set_struts(&mut self, owner: Owner, name: String, output: Option<String>, sides: [u32; 4]) -> bool {
        let before = self.live_struts.clone();
        self.live_struts.retain(|s| !(s.name == name && s.output == output));
        if sides != [0; 4] {
            self.live_struts.push(LiveStruts {
                owner,
                name,
                output,
                sides,
            });
        }
        before != self.live_struts
    }

    /// `clear-struts NAME`: every output's.
    pub fn clear_struts(&mut self, name: &str) -> bool {
        let n = self.live_struts.len();
        self.live_struts.retain(|s| s.name != name);
        n != self.live_struts.len()
    }

    /// An owner went (its process ended, its connection closed): its
    /// struts go.
    pub fn owner_gone(&mut self, owner: Owner) -> bool {
        let n = self.live_struts.len();
        self.live_struts.retain(|s| s.owner != owner);
        n != self.live_struts.len()
    }
}

/// The model input for a taskbar's request of window `id`: what the
/// bindings and the socket run for it (`focus-window ID` to activate or
/// bring back, `close-window ID`, `minimize-window ID`, `toggle-maximize`
/// and `toggle-fullscreen` on it).
pub fn taskbar_input(id: WindowId, request: TaskbarRequest) -> Option<Input> {
    Some(match request {
        TaskbarRequest::Activate | TaskbarRequest::Unminimize => Input::Command(Command::FocusWindow(id)),
        TaskbarRequest::Close => Input::Command(Command::CloseWindowId(id)),
        TaskbarRequest::Minimize => Input::Request {
            id,
            request: Request::Minimize,
        },
        TaskbarRequest::Maximize => Input::Command(Command::SetMaximizedId(id, true)),
        TaskbarRequest::Unmaximize => Input::Command(Command::SetMaximizedId(id, false)),
        TaskbarRequest::Fullscreen => Input::Command(Command::SetFullscreenId(id, true)),
        TaskbarRequest::Unfullscreen => Input::Command(Command::SetFullscreenId(id, false)),
        _ => return None,
    })
}

const ACTIVE: u32 = 1;
const URGENT: u32 = 2;
const HIDDEN: u32 = 4;
const CAN_ACTIVATE: u32 = 1;
const CAN_ASSIGN: u32 = 8;

impl Wm {
    /// The struts the outputs have now go to the mirror, whose outputs then
    /// report the area that is left (before the model's inputs).
    pub(crate) fn sync_struts(&mut self) {
        for output in self.mirror.outputs.values_mut() {
            let struts = self.wire.clients.struts_for(&output.key());
            output.set_struts(struts);
        }
    }

    /// Describes the workspaces to limen: new ones made, gone ones
    /// destroyed, what changed set (update state).
    pub(crate) fn sync_workspaces(&mut self, qh: &QueueHandle<Wm>) {
        if self.mirror.capabilities & Capabilities::Workspaces.bits() == 0 {
            return;
        }
        let fixed = self.model.fixed_count() > 0;
        let mut wanted: BTreeMap<WorkspaceId, Facts> = BTreeMap::new();
        let urgent = |ws: &crate::model::Workspace| {
            ws.windows
                .iter()
                .any(|w| self.model.window(*w).is_some_and(|w| w.urgent))
        };
        for output in self.model.outputs() {
            let n = output.workspaces.len();
            for (i, ws) in output.workspaces.iter().enumerate() {
                let label = self.model.workspace_label(ws, i);
                let active = i == output.active;
                let spare = !fixed && i + 1 == n && ws.is_disposable();
                let mut state = 0;
                if active {
                    state |= ACTIVE;
                }
                if urgent(ws) {
                    state |= URGENT;
                }
                if spare && !active {
                    state |= HIDDEN;
                }
                let movable = !ws.is_disposable() && !(fixed && n < 2);
                wanted.insert(
                    ws.id,
                    Facts {
                        id: workspace_id(ws, fixed),
                        name: ws.name.clone().unwrap_or_else(|| label.to_string()),
                        coordinate: label.saturating_sub(1) as u32,
                        state,
                        capabilities: CAN_ACTIVATE | if movable { CAN_ASSIGN } else { 0 },
                        output: Some(output.id),
                    },
                );
            }
        }
        let published = &mut self.wire.clients.workspaces;
        // Gone ones, and ones whose id changed (made again).
        published.retain(|ws, p| {
            let keep = wanted.get(ws).is_some_and(|f| f.id == p.sent.id);
            if !keep {
                p.proxy.destroy();
            }
            keep
        });
        for (ws, facts) in wanted {
            let output_proxy = facts.output.and_then(|o| self.mirror.outputs.get(&o)).map(|o| &o.proxy);
            match published.get_mut(&ws) {
                Some(p) => {
                    let old = &p.sent;
                    if old.name != facts.name {
                        p.proxy.set_name(facts.name.clone());
                    }
                    if old.coordinate != facts.coordinate {
                        p.proxy.set_coordinates(facts.coordinate.to_ne_bytes().to_vec());
                    }
                    if old.state != facts.state {
                        p.proxy
                            .set_state(limen_workspace_v1::State::from_bits_truncate(facts.state));
                    }
                    if old.capabilities != facts.capabilities {
                        p.proxy
                            .set_capabilities(limen_workspace_v1::Capabilities::from_bits_truncate(facts.capabilities));
                    }
                    if old.output != facts.output {
                        p.proxy.set_output(output_proxy);
                    }
                    p.sent = facts;
                }
                None => {
                    let proxy = self.manager.get_workspace(facts.id.clone(), qh, ws);
                    proxy.set_name(facts.name.clone());
                    proxy.set_coordinates(facts.coordinate.to_ne_bytes().to_vec());
                    proxy.set_state(limen_workspace_v1::State::from_bits_truncate(facts.state));
                    proxy.set_capabilities(limen_workspace_v1::Capabilities::from_bits_truncate(facts.capabilities));
                    proxy.set_output(output_proxy);
                    published.insert(ws, Published { proxy, sent: facts });
                }
            }
        }
    }

    /// Destroys the workspaces' objects (after `finished`).
    pub(crate) fn clients_teardown(&mut self) {
        for (_, p) in std::mem::take(&mut self.wire.clients.workspaces) {
            p.proxy.destroy();
        }
    }
}

/// The id a workspace has for bars (see the module documentation).
fn workspace_id(ws: &crate::model::Workspace, fixed: bool) -> String {
    match (ws.number(), &ws.name) {
        (Some(n), _) if fixed => format!("number-{n}"),
        (_, Some(name)) => format!("named-{name}"),
        _ => String::new(),
    }
}

impl Dispatch<LimenWorkspaceV1, WorkspaceId> for Wm {
    fn event(
        wm: &mut Self,
        _: &LimenWorkspaceV1,
        event: limen_workspace_v1::Event,
        ws: &WorkspaceId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use limen_workspace_v1::Event;
        let command = match event {
            Event::ActivateRequested => Command::FocusWorkspaceId(*ws),
            Event::AssignRequested { output } => match wm.mirror.output_id(&output.id()) {
                Some(o) => Command::MoveWorkspaceIdToOutput(*ws, o),
                None => return,
            },
            other => {
                tracing::debug!("workspace {}: ignored {other:?}", ws.0);
                return;
            }
        };
        tracing::debug!("a bar asked {command:?}");
        wm.pending.push(Pending::Input(Input::Command(command)));
    }
}

/// The request in a `taskbar_request` event, if known.
pub fn taskbar_request(request: WEnum<TaskbarRequest>) -> Option<TaskbarRequest> {
    match request {
        WEnum::Value(r) => Some(r),
        WEnum::Unknown(_) => None,
    }
}
