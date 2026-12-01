//! Free windows beyond moving and resizing: snapping with the keyboard,
//! magnetic edges, sizes and places remembered per app, keeping windows on
//! their output when it changes, windows kept on top and windows on every
//! workspace.
//!
//! - **Snapping** with the pointer is in `grab.rs` (the zone follows the
//!   pointer, the drop hint shows it); here, `snap-left` and the other
//!   arrows ([`crate::stack::snap::keyboard`]).
//! - **Remembered geometry**: when a free window closes, its size and its
//!   place on its output are kept by app id; the next window of that app
//!   opens there (unless a rule places it). The connection keeps them in a
//!   file when asked (`METATOR_STATE_FILE`).
//! - **On top**: such windows are stacked above every other window but
//!   fullscreen ones (and their own dialogs go above them).
//! - **On all workspaces**: a sticky window goes to the shown workspace of
//!   its output whenever another is shown.
//! - **The scratchpad**: windows put there are free and hidden;
//!   `toggle-scratchpad` brings the last one to the focused output's shown
//!   workspace, centred and focused, and hides it again.

use std::collections::BTreeMap;

use crate::geom::{IRect, Point, Size};
use crate::layout::Direction;
use crate::stack::snap::{self, Zone};

use super::window::Snapped;
use super::{Mode, Model, WindowId};

/// A size and place kept for an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remembered {
    /// The window's size (outer box).
    pub size: Size,
    /// Its top-left corner from the usable area's.
    pub at: Point,
    /// The output it was on, by key.
    pub output: String,
}

impl Model {
    /// The sizes and places kept per app id.
    pub fn remembered(&self) -> &BTreeMap<String, Remembered> {
        &self.remembered
    }

    /// Counts the changes of [`Model::remembered`], so the connection knows
    /// when to write it out.
    pub fn remembered_version(&self) -> u64 {
        self.remembered_version
    }

    /// Sizes and places read back (from the state file).
    pub fn set_remembered(&mut self, remembered: BTreeMap<String, Remembered>) {
        self.remembered = remembered;
    }

    /// Whether sizes and places are kept and used.
    pub fn set_remember(&mut self, on: bool) {
        self.external = true;
        self.remember = on;
    }

    pub fn set_snap(&mut self, settings: snap::SnapSettings) {
        self.external = true;
        self.snap = settings;
    }

    pub fn snap_settings(&self) -> &snap::SnapSettings {
        &self.snap
    }

    /// Keeps what a closing free window had for the next one of its app.
    pub(super) fn remember_window(&mut self, id: WindowId) {
        if !self.remember {
            return;
        }
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if !self.uses_free(window)
            || window.info.parent.is_some()
            || window.fullscreen
            || window.maximized
            || window.info.placed.is_some()
        {
            return;
        }
        let (Some(app_id), Some(free)) = (window.info.app_id.clone(), window.free) else {
            return;
        };
        // A snapped window is remembered as it was before.
        let free = window.snapped.map_or(free, |s| s.restore);
        let Some(output) = self.output_of(window.workspace) else {
            return;
        };
        let entry = Remembered {
            size: free.size(),
            at: Point::new(free.x - output.area.x, free.y - output.area.y),
            output: output.key.clone(),
        };
        if self.remembered.get(&app_id) != Some(&entry) {
            self.remembered.insert(app_id, entry);
            self.remembered_version += 1;
        }
    }

    /// Where a new window of an app that was seen before goes: its size, at
    /// its place on the usable area it opens in (kept inside it).
    pub(super) fn remembered_free(&self, app_id: Option<&str>, area: IRect) -> Option<IRect> {
        if !self.remember {
            return None;
        }
        let r = self.remembered.get(app_id?)?;
        Some(IRect::new(area.x + r.at.x, area.y + r.at.y, r.size.w, r.size.h).clamped_into(area))
    }

    /// `snap-left` and the others: the focused free window to a half, a
    /// quarter, maximized, or back.
    pub(super) fn snap_focused(&mut self, direction: Direction) {
        let Some(id) = self.focus else {
            return;
        };
        // A new window may not have its place yet.
        self.place_free_windows();
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if !self.uses_free(window) || window.fullscreen {
            return;
        }
        let Some(area) = self.area_of(window.workspace) else {
            return;
        };
        let from = if window.maximized {
            Some(Zone::Maximize)
        } else {
            window.snapped.map(|s| s.zone)
        };
        // Where it is now.
        let current = window.free;
        let Some(to) = snap::keyboard(from, direction) else {
            return;
        };
        if self.grab.as_ref().is_some_and(|g| g.window == id) {
            self.cancel_grab();
        }
        let window = self.windows.get_mut(&id).expect("checked");
        match to {
            None => {
                if window.maximized {
                    window.maximized = false;
                } else if let Some(s) = window.snapped.take() {
                    window.free = Some(s.restore.clamped_into(area));
                }
            }
            Some(Zone::Maximize) => window.maximized = true,
            Some(zone) => {
                window.maximized = false;
                let restore = window.snapped.map(|s| s.restore).or(current);
                window.free = Some(zone.rect(area));
                window.snapped = restore.map(|restore| Snapped { zone, restore });
            }
        }
    }

    /// The other free windows shown on the output of `id`'s workspace,
    /// where they are drawn: what its edges stick to.
    pub(super) fn magnet_others(&self, id: WindowId) -> Vec<IRect> {
        let Some(ws) = self.windows.get(&id).map(|w| w.workspace) else {
            return Vec::new();
        };
        let Some(output) = self.output_of(ws) else {
            return Vec::new();
        };
        let Some(shown) = output.active_workspace() else {
            return Vec::new();
        };
        shown
            .windows
            .iter()
            .copied()
            .filter(|&w| w != id && self.is_visible(w))
            .filter(|w| {
                self.windows
                    .get(w)
                    .is_some_and(|win| self.uses_free(win) && !win.fullscreen && win.info.placed.is_none())
            })
            .filter_map(|w| self.shown_rect(w))
            .collect()
    }

    /// `toggle-always-on-top`.
    pub(super) fn toggle_on_top(&mut self) {
        if let Some(window) = self.focus.and_then(|f| self.windows.get_mut(&f)) {
            window.on_top = !window.on_top;
        }
    }

    /// `toggle-on-all-workspaces`: a window on every workspace is free.
    pub(super) fn toggle_sticky(&mut self) {
        let Some(id) = self.focus else {
            return;
        };
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        window.sticky = !window.sticky;
        if window.sticky && !window.floating {
            if self.mode == Mode::Tiling {
                self.toggle_floating();
            } else {
                // Already free: out of the layout, so it has no slot to
                // go back to on another workspace.
                window.floating = true;
                window.slot = None;
                let ws = window.workspace;
                if let Some(ws) = self.workspace_mut(ws) {
                    ws.layout.remove(id);
                }
            }
        }
    }

    /// Moves the sticky windows of every output to its shown workspace.
    /// Returns whether any moved.
    pub(super) fn carry_sticky(&mut self) -> bool {
        let mut moves = Vec::new();
        for output in &self.outputs {
            let Some(shown) = output.active_workspace().map(|w| w.id) else {
                continue;
            };
            for ws in &output.workspaces {
                if ws.id == shown {
                    continue;
                }
                for id in &ws.windows {
                    if self.windows.get(id).is_some_and(|w| w.sticky) {
                        moves.push((*id, ws.id, shown));
                    }
                }
            }
        }
        for &(id, from, to) in &moves {
            if let Some(ws) = self.workspace_mut(from) {
                ws.forget(id);
                ws.layout.remove(id);
            }
            if let Some(ws) = self.workspace_mut(to) {
                ws.windows.push(id);
            }
            if let Some(window) = self.windows.get_mut(&id) {
                window.workspace = to;
            }
        }
        !moves.is_empty()
    }

    /// An output's usable area changed: free windows no longer wholly on it
    /// are moved (and if need be shrunk) back onto it; snapped windows take
    /// their zone of the new area.
    pub(super) fn keep_on_output(&mut self, output: usize, old: IRect) {
        let area = self.outputs[output].area;
        if area == old {
            return;
        }
        let ids: Vec<WindowId> = self.outputs[output]
            .workspaces
            .iter()
            .flat_map(|w| w.windows.iter().copied())
            .collect();
        for id in ids {
            let Some(window) = self.windows.get_mut(&id) else {
                continue;
            };
            if let Some(s) = window.snapped.as_mut() {
                s.restore = s.restore.clamped_into(area);
                window.free = Some(s.zone.rect(area));
                continue;
            }
            if let Some(free) = window.free.as_mut()
                && !area.contains_rect(*free)
            {
                *free = free.clamped_into(area);
            }
        }
    }

    /// `move-to-scratchpad`: the focused window leaves the layout and is
    /// hidden until `toggle-scratchpad`.
    pub(super) fn move_to_scratchpad(&mut self) {
        let Some(id) = self.focus else {
            return;
        };
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        window.scratch = true;
        window.sticky = false;
        window.fullscreen = false;
        window.maximized = false;
        let ws = window.workspace;
        if !window.floating {
            window.floating = true;
            window.slot = None;
            if let Some(ws) = self.workspace_mut(ws) {
                ws.layout.remove(id);
            }
        }
        self.scratchpad.retain(|&w| w != id);
        self.scratchpad.push(id);
        self.minimize(id);
    }

    /// `toggle-scratchpad`: hides a scratchpad window shown on the focused
    /// output, or shows the last one there, centred, on top, focused.
    pub(super) fn toggle_scratchpad(&mut self) {
        let Some(o) = self.focused_output_index() else {
            return;
        };
        let Some(shown_ws) = self.outputs[o].active_workspace().map(|w| w.id) else {
            return;
        };
        let shown = self.scratchpad.iter().rev().copied().find(|w| {
            self.windows
                .get(w)
                .is_some_and(|win| win.workspace == shown_ws && !win.minimized)
        });
        if let Some(id) = shown {
            self.minimize(id);
            return;
        }
        let Some(&id) = self.scratchpad.last() else {
            return;
        };
        let area = self.outputs[o].area;
        if self.windows[&id].workspace != shown_ws {
            self.move_window(id, shown_ws, None, false);
        }
        let window = self.windows.get_mut(&id).expect("in the scratchpad");
        window.minimized = false;
        let size = window
            .free
            .map(|f| f.size())
            .or(window.size)
            .unwrap_or_else(|| crate::stack::place::fallback_size(area));
        window.free = Some(area.centred(size).clamped_into(area));
        // The one shown goes to the end: toggled again, it comes again.
        self.scratchpad.retain(|&w| w != id);
        self.scratchpad.push(id);
        self.raise(id);
        self.set_focus(id);
    }
}
