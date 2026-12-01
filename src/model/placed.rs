//! Windows that place themselves ([`WindowInfo::placed`]): X11
//! notifications, tooltips, menus and override-redirect windows that
//! xwayland-satellite shows as toplevels, and Steam's toasts
//! (`crate::x11` says which they are and where they asked to be).
//!
//! Such a window is not managed: it is never tiled, framed, focused,
//! remembered, listed (the dock, the bar, the switcher, the overview), a
//! magnet for other windows or a target of the pointer's bindings. It is
//! shown where it asked, its top-left corner there, at the size it
//! commits, kept on the output it asked for (moved in, never shrunk), on
//! top of the other windows and on every workspace of that output. It is
//! put there again at every update ([`Model::settle_placed`]), so a window
//! that commits a new size is not placed anew (not centred, not
//! cascaded), one that moves itself is followed, and one that turns out
//! to place itself after it opened (its X properties came late) leaves the
//! layout and gives focus back.

use crate::geom::{IRect, Point, Size};

use super::window::{Placed, TINY};
use super::{Model, Window, WindowId, WindowInfo};

/// How far from the usable area's edges a window that places itself but
/// did not say where goes (the bottom-right corner).
pub const CORNER_MARGIN: i32 = 16;

impl Model {
    /// Whether a window places itself ([`WindowInfo::placed`]).
    pub fn is_placed(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|w| w.info.placed.is_some())
    }

    /// A new window that places itself: free, on top, on every workspace,
    /// without focus, on the focused output's shown workspace until
    /// [`Model::settle_placed`] finds the output it asked for. Of the
    /// rules only the opacity applies, and not to a window a restart adopts
    /// (`rules` false: its tag keeps its opacity). Adopted, it is placed as
    /// it asks too: what its tag says of its place, tiling or focus is put
    /// right at the next targets.
    pub(super) fn open_placed(&mut self, id: WindowId, info: WindowInfo, rules: bool) {
        let opacity = if rules {
            crate::rules::resolve(&self.rules, &info).opacity
        } else {
            None
        };
        let ws_id = self.workspace_for_new_window();
        let mut window = Window::new(id, ws_id);
        window.opacity = opacity.unwrap_or(1.0).clamp(0.0, 1.0);
        window.info = info;
        window.floating = true;
        window.sticky = true;
        window.on_top = true;
        self.kept_from_focus.insert(id);
        if let Some(ws) = self.workspace_mut(ws_id) {
            ws.windows.push(id);
        }
        self.windows.insert(id, window);
        self.stack.push(id);
        self.normalize_all();
        self.settle_one(id);
    }

    /// Puts every window that places itself where it asked (at the start
    /// of every update's targets).
    pub(super) fn settle_placed(&mut self) {
        let ids: Vec<WindowId> = self
            .windows
            .values()
            .filter(|w| w.info.placed.is_some())
            .map(|w| w.id)
            .collect();
        for id in ids {
            self.settle_one(id);
        }
    }

    fn settle_one(&mut self, id: WindowId) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        let Some(placed) = window.info.placed else {
            return;
        };
        let size = window
            .size
            .filter(|s| s.w > TINY && s.h > TINY)
            .or(placed.size)
            .unwrap_or(Size::new(1, 1));
        let Some((o, rect)) = self.placed_rect(placed, size) else {
            return;
        };
        // Out of the layout, out of every state a managed window has.
        let ws_id = window.workspace;
        if !window.floating
            && let Some(ws) = self.workspace_mut(ws_id)
        {
            ws.layout.remove(id);
        }
        if let Some(ws) = self.workspace_mut(ws_id) {
            ws.history.retain(|&w| w != id);
            if ws.focus == Some(id) {
                ws.focus = None;
            }
        }
        self.scratchpad.retain(|&w| w != id);
        self.kept_from_focus.insert(id);
        let w = self.windows.get_mut(&id).expect("checked");
        w.floating = true;
        w.slot = None;
        w.sticky = true;
        w.on_top = true;
        w.minimized = false;
        w.maximized = false;
        w.fullscreen = false;
        w.snapped = None;
        w.scratch = false;
        w.centre_on_commit = false;
        w.urgent = false;
        w.free = Some(rect);
        // On the shown workspace of the output it asked for.
        if let Some(to) = self.outputs[o].active_workspace().map(|ws| ws.id)
            && to != ws_id
        {
            self.move_window(id, to, None, false);
        }
        if self.focus == Some(id) {
            self.focus = None;
            self.focus_workspace_of_output(self.focused_output);
        }
    }

    /// The output a window that places itself is on, and its rectangle
    /// there: where it asked (else the bottom-right corner of the focused
    /// output's usable area), moved onto the output under its centre (else
    /// the nearest) as far as it fits, never shrunk.
    fn placed_rect(&self, placed: Placed, size: Size) -> Option<(usize, IRect)> {
        let at = match placed.at {
            Some(at) => at,
            None => {
                let o = self
                    .focused_output_index()
                    .or((!self.outputs.is_empty()).then_some(0))?;
                let area = self.outputs[o].area;
                Point::new(
                    area.right() - size.w - CORNER_MARGIN,
                    area.bottom() - size.h - CORNER_MARGIN,
                )
            }
        };
        let rect = IRect::from_parts(at, size);
        let (cx, cy) = rect.centre2();
        let distance = |g: IRect| {
            let dx = (2 * i64::from(g.x) - cx).max(cx - 2 * i64::from(g.right())).max(0);
            let dy = (2 * i64::from(g.y) - cy).max(cy - 2 * i64::from(g.bottom())).max(0);
            dx * dx + dy * dy
        };
        let o = (0..self.outputs.len()).min_by_key(|&o| distance(self.outputs[o].geometry))?;
        let g = self.outputs[o].geometry;
        let x = rect.x.clamp(g.x, (g.right() - rect.w).max(g.x));
        let y = rect.y.clamp(g.y, (g.bottom() - rect.h).max(g.y));
        Some((o, IRect::new(x, y, rect.w, rect.h)))
    }
}
