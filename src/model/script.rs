//! What scripts may ask of the model, addressed to a window or a
//! workspace rather than to whatever has focus (`crate::script`'s
//! commands: `metator.float(win)`, `metator.move_to_workspace(win, 3)`,
//! ...). Plain data in, the same model functions the bindings use.
//! A command about a window that is gone does nothing.

use crate::geom::{IRect, Point, Size};
use crate::layout::Kind;
use crate::transition;

use super::{Effect, Model, Place, WindowId, WorkspaceId, shown_in_slot};

/// A workspace, as a script names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// From 1, on the window's output (or the one named); past the last,
    /// the empty one at the end.
    Index(usize),
    /// A workspace named in the settings, wherever it is.
    Named(String),
    /// By its id (the state's `id`).
    Id(WorkspaceId),
}

/// One command of a script.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptCommand {
    /// Focus the window: shows its workspace, brings it back if minimized.
    Focus(WindowId),
    /// Ask it to close.
    Close(WindowId),
    /// Move it to a workspace (on the output named, else on its own),
    /// without following it.
    MoveToWorkspace {
        window: WindowId,
        workspace: Target,
        output: Option<String>,
    },
    /// Float it (out of the tiled layout) or tile it again.
    Float {
        window: WindowId,
        on: bool,
    },
    /// The size of its free geometry (used while it is free: floating, or
    /// in stacking mode), within its size hints.
    SetSize {
        window: WindowId,
        size: Size,
    },
    /// The place of its free geometry, from its usable area's top-left
    /// corner.
    SetPosition {
        window: WindowId,
        at: Point,
    },
    /// A workspace's layout (the focused one's without a workspace).
    SetLayout {
        workspace: Option<Target>,
        kind: Kind,
    },
    /// Maximize it, restore it (or toggle without `on`).
    Maximize {
        window: WindowId,
        on: Option<bool>,
    },
    Fullscreen {
        window: WindowId,
        on: Option<bool>,
    },
    Minimize(WindowId),
}

impl ScriptCommand {
    /// The window it acts on, if it acts on one.
    pub fn window(&self) -> Option<WindowId> {
        match self {
            ScriptCommand::Focus(w) | ScriptCommand::Close(w) | ScriptCommand::Minimize(w) => Some(*w),
            ScriptCommand::MoveToWorkspace { window, .. }
            | ScriptCommand::Float { window, .. }
            | ScriptCommand::SetSize { window, .. }
            | ScriptCommand::SetPosition { window, .. }
            | ScriptCommand::Maximize { window, .. }
            | ScriptCommand::Fullscreen { window, .. } => Some(*window),
            ScriptCommand::SetLayout { .. } => None,
        }
    }
}

impl Model {
    /// Why what a plugin's script asked (`script::Order::Plugin`) is not
    /// applied now, if it is not: while a secret window (a password,
    /// polkit or secret prompt, a portal picker, a window marked secret:
    /// `rules::is_secret`) has the focus, nothing a plugin asks moves the
    /// focus, a window or a workspace, so what the person types stays in
    /// that window; and nothing a plugin asks names a secret window.
    pub fn plugin_order_refused(&self, window: Option<WindowId>) -> Option<&'static str> {
        let secret = |id: WindowId| {
            self.windows
                .get(&id)
                .is_some_and(|w| crate::rules::is_secret(&self.rules, &w.info))
        };
        if self.focus.is_some_and(secret) {
            return Some("a secret window (a password prompt, a window marked secret) has the focus");
        }
        if window.is_some_and(secret) {
            return Some("its window is a secret one (a password prompt, a window marked secret)");
        }
        None
    }

    /// Applies a script's command.
    pub fn script_command(&mut self, command: ScriptCommand) {
        // A script's command counts as the user's (`Model::settling`).
        self.external = true;
        match command {
            ScriptCommand::Focus(id) => self.bring(id),
            ScriptCommand::Close(id) => {
                if self.windows.contains_key(&id) {
                    self.effects.push(Effect::Close(id));
                }
            }
            ScriptCommand::MoveToWorkspace {
                window,
                workspace,
                output,
            } => self.move_to_target(window, &workspace, output.as_deref()),
            ScriptCommand::Float { window, on } => self.set_floating(window, on),
            ScriptCommand::SetSize { window, size } => self.set_free(window, Some(size), None),
            ScriptCommand::SetPosition { window, at } => self.set_free(window, None, Some(at)),
            ScriptCommand::SetLayout { workspace, kind } => {
                let ws = match workspace {
                    Some(target) => self.target_workspace(None, &target),
                    None => self.command_workspace(),
                };
                if let Some(ws) = ws {
                    self.set_layout_of(ws, kind);
                }
            }
            ScriptCommand::Maximize { window, on } => {
                if let Some(w) = self.windows.get(&window) {
                    let on = on.unwrap_or(!w.maximized);
                    self.set_maximized(window, on);
                }
            }
            ScriptCommand::Fullscreen { window, on } => {
                if let Some(w) = self.windows.get(&window) {
                    let on = on.unwrap_or(!w.fullscreen);
                    self.set_fullscreen(window, on);
                }
            }
            ScriptCommand::Minimize(id) => self.minimize(id),
        }
    }

    /// The workspace a target names: an index on `output` (by key), else
    /// on the focused output.
    fn target_workspace(&self, output: Option<usize>, target: &Target) -> Option<WorkspaceId> {
        match target {
            Target::Id(id) => self.locate(*id).map(|_| *id),
            Target::Named(name) => self
                .outputs
                .iter()
                .flat_map(|o| o.workspaces.iter())
                .chain(self.homeless.iter())
                .find(|w| w.name.as_deref() == Some(name.as_str()))
                .map(|w| w.id),
            Target::Index(n) => {
                let o = output.or_else(|| self.focused_output_index())?;
                let list = &self.outputs.get(o)?.workspaces;
                if list.is_empty() {
                    return None;
                }
                list.get((*n).max(1).min(list.len()) - 1).map(|w| w.id)
            }
        }
    }

    fn move_to_target(&mut self, id: WindowId, target: &Target, output: Option<&str>) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        let own = match self.locate(window.workspace) {
            Some(Place::Output(o, _)) => Some(o),
            _ => None,
        };
        let o = match output {
            Some(key) => match self.outputs.iter().position(|o| o.key == key) {
                Some(o) => Some(o),
                None => return,
            },
            None => own,
        };
        let Some(to) = self.target_workspace(o, target) else {
            return;
        };
        if self.windows[&id].workspace == to {
            return;
        }
        if self.grab.as_ref().is_some_and(|g| g.window == id) {
            self.cancel_grab();
        }
        let refocus = self.focus == Some(id);
        self.move_window(id, to, None, true);
        if refocus {
            // It left: what had focus before it there takes it.
            self.focus = None;
            self.focus_workspace_of_output(self.focused_output);
        }
    }

    /// Floats a window or tiles it again, as `toggle-floating` does for
    /// the focused one, without moving focus.
    fn set_floating(&mut self, id: WindowId, on: bool) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if window.floating == on {
            return;
        }
        if self.grab.as_ref().is_some_and(|g| g.window == id) {
            self.cancel_grab();
        }
        self.arrange();
        let ws_id = self.windows[&id].workspace;
        let area = self.area_of(ws_id);
        let occupied = self.free_origins(ws_id, id);
        let window = self.windows.get_mut(&id).expect("checked");
        window.floating = on;
        let minimized = window.minimized;
        if on {
            if window.free.is_none()
                && let Some(area) = area
            {
                let shown = window.slot.map(|slot| shown_in_slot(slot, window.size));
                let free = transition::free_from_slot(shown, area, &occupied);
                window.free = Some(transition::within_hints(window, free, area));
            }
            window.slot = None;
        } else {
            window.sticky = false;
            window.snapped = None;
            window.scratch = false;
            self.scratchpad.retain(|&w| w != id);
        }
        if let Some(ws) = self.workspace_mut(ws_id) {
            if on {
                ws.layout.remove(id);
            } else if !minimized {
                ws.layout.insert(id);
            }
        }
    }

    /// Sets the size or the place of a window's free geometry.
    fn set_free(&mut self, id: WindowId, size: Option<Size>, at: Option<Point>) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        let area = self.area_of(window.workspace);
        let window = self.windows.get_mut(&id).expect("checked");
        let current = window.free.or_else(|| {
            area.map(|a| {
                let s = window.size.unwrap_or_else(|| crate::stack::place::fallback_size(a));
                a.centred(s)
            })
        });
        let Some(mut rect) = current else {
            return;
        };
        if let Some(size) = size {
            let size = window.info.clamp_within(size, area);
            rect = IRect::new(rect.x, rect.y, size.w, size.h);
        }
        if let (Some(at), Some(area)) = (at, area) {
            rect = IRect::new(area.x + at.x, area.y + at.y, rect.w, rect.h);
        }
        window.free = Some(rect);
        window.centre_on_commit = false;
        window.snapped = None;
    }
}
