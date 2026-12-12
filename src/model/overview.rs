//! What the overview asks of the model: which windows it draws, and windows
//! dropped onto another workspace, another place of their own, or between
//! two workspaces (a new one). The overview's geometry is the chrome's
//! (`chrome::zoom`); here is only what changes the model.

use super::{Model, Place, WindowId};
use crate::geom::{IRect, PointF, Rect};
use crate::model::OutputId;

impl Model {
    /// Whether the overview draws a window when it shows the window's
    /// workspace: not minimized (nor in the scratchpad), not hidden behind
    /// another by its layout (monocle, a tab), not one that places itself.
    pub fn shown_in_overview(&self, id: WindowId) -> bool {
        let Some(window) = self.windows.get(&id) else {
            return false;
        };
        if window.minimized || window.info.placed.is_some() {
            return false;
        }
        match self.locate(window.workspace) {
            Some(Place::Output(o, w)) => !self.covered(&self.outputs[o].workspaces[w], window),
            _ => false,
        }
    }

    /// Whether a window is placed freely (floating, or stacking mode), not
    /// by a layout.
    pub fn is_free(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|w| self.uses_free(w))
    }

    /// Whether the workspaces are fixed (`[workspaces] fixed`): none is
    /// made by a drop between two.
    pub fn fixed_workspaces(&self) -> bool {
        self.fixed > 0
    }

    /// Where a tiled window dragged over workspace `index` of `output`,
    /// with the pointer at the point `at` of it (as laid out when shown),
    /// would go: the layout's drop hint, in global coordinates of the
    /// workspace shown. `None` for a free window or nothing there.
    pub fn overview_hint(&self, id: WindowId, output: OutputId, index: usize, at: PointF) -> Option<Rect> {
        let window = self.windows.get(&id)?;
        if self.uses_free(window) {
            return None;
        }
        let o = self.outputs.iter().find(|o| o.id == output)?;
        let ws = o.workspaces.get(index)?;
        ws.layout.hint(id, o.area.to_rect(), ws.scroll, at).map(|h| h.rect)
    }

    /// A window dropped in the overview onto workspace `index` of `output`,
    /// with the point `at` of that workspace (as it is laid out when shown)
    /// under the pointer, or for a free window under its corner: a tiled
    /// window goes where the layout puts a window dropped there (a column
    /// between two, a place in a column, another's tile), within its
    /// workspace too; a free one goes there, kept on the output. What is
    /// shown does not change; the focus: `focus_after_drop`.
    pub(super) fn drop_window(&mut self, id: WindowId, output: OutputId, index: usize, at: PointF) {
        let Some(o) = self.outputs.iter().position(|x| x.id == output) else {
            return;
        };
        let Some(to) = self.outputs[o].workspaces.get(index).map(|w| w.id) else {
            return;
        };
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if window.minimized || window.info.placed.is_some() || !(at.x.is_finite() && at.y.is_finite()) {
            return;
        }
        let from = window.workspace;
        let free = self.uses_free(window);
        if self.grab.as_ref().is_some_and(|g| g.window == id) {
            self.cancel_grab();
        }
        let refocus = self.focus == Some(id);
        if free {
            if from != to {
                self.move_window(id, to, None, true);
            }
            let area = self.outputs[o].area;
            let window = self.windows.get_mut(&id).expect("window exists");
            window.sticky = false;
            if !window.maximized && !window.fullscreen {
                let size = window
                    .free
                    .map(|f| f.size())
                    .or(window.size)
                    .unwrap_or(crate::geom::Size::new(area.w / 2, area.h / 2));
                let rect = IRect::new(at.x.round() as i32, at.y.round() as i32, size.w, size.h);
                window.free = Some(rect.clamped_into(area));
                window.snapped = None;
            }
        } else {
            let area = self.outputs[o].area.to_rect();
            let ws = &self.outputs[o].workspaces[index];
            let hint = ws.layout.hint(id, area, ws.scroll, at).map(|h| h.insertion);
            if from == to {
                let Some(insertion) = hint else {
                    return;
                };
                let ws = &mut self.outputs[o].workspaces[index];
                ws.layout.remove(id);
                ws.layout.insert_at(id, insertion);
            } else {
                self.move_window(id, to, hint, true);
            }
        }
        self.focus_after_drop(id, refocus);
    }

    /// A window dropped in the overview between two workspaces of `output`:
    /// a new workspace is made at `before` (from 0) and takes it. With
    /// fixed workspaces nothing is made and nothing moves.
    pub(super) fn drop_window_new(&mut self, id: WindowId, output: OutputId, before: usize) {
        if self.fixed > 0 {
            return;
        }
        let Some(o) = self.outputs.iter().position(|x| x.id == output) else {
            return;
        };
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if window.minimized || window.info.placed.is_some() {
            return;
        }
        if self.grab.as_ref().is_some_and(|g| g.window == id) {
            self.cancel_grab();
        }
        let refocus = self.focus == Some(id);
        let ws = self.new_workspace();
        let new = ws.id;
        let out = &mut self.outputs[o];
        let shown = out.workspaces.get(out.active).map(|w| w.id);
        let before = before.min(out.workspaces.len());
        out.workspaces.insert(before, ws);
        out.active = shown
            .and_then(|s| out.workspaces.iter().position(|w| w.id == s))
            .unwrap_or(0);
        if let Some(window) = self.windows.get_mut(&id) {
            window.sticky = false;
        }
        // Into the new workspace; the one it left goes if it is now empty
        // and not shown (and the new one, if it ended up empty, with it).
        self.move_window(id, new, None, true);
        self.focus_after_drop(id, refocus);
    }

    /// The focus after a drop: a window dropped where it is shown (its own
    /// workspace, the shown one of any monitor) takes it, as a window
    /// dropped by the pointer does, and its monitor is the focused one; one
    /// dropped where it is not shown leaves the focus where it was, unless
    /// it had it: then what had it before it there takes it.
    fn focus_after_drop(&mut self, id: WindowId, had_focus: bool) {
        if self.is_visible(id) {
            self.set_focus(id);
            return;
        }
        if had_focus && self.focus == Some(id) {
            self.focus = None;
        }
        if self.focus.is_none() {
            self.focus_workspace_of_output(self.focused_output);
        }
    }
}
