//! What metator keeps with a window for the window manager that starts
//! after it (the window's tag, `limen_window_v1.set_tag`; `wire.rs` writes
//! and reads the text), and how a restarted model puts it back: the
//! workspace and whether its output showed it, the mode, the workspace's
//! layout, the window's place in it (column, row, widths, tabs), its free
//! geometry, floating, maximized, fullscreen, on top, on all workspaces,
//! the scratchpad, snapping, its opacity, the strip's scroll and the focus
//! history. A restart is then invisible: the same targets as before. The
//! window rules do not apply again to such a window
//! ([`super::Input::WindowAdopted`]): what they gave it when it opened is
//! in the tag, as the person may have changed it since.

use crate::geom::IRect;
use crate::layout::{Kind, Placed};
use crate::stack::snap::Zone;

use super::window::Snapped;
use super::{Mode, Model, Place, WindowId, WorkspaceId};

/// Everything a tag says about a window.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    /// The key of its workspace's output, and the workspace's place there
    /// (from 0).
    pub output: String,
    pub index: usize,
    pub minimized: bool,
    /// The name of its workspace, if it is a named one.
    pub name: Option<String>,
    /// The rest, from a metator that writes it (an older one wrote only the
    /// above).
    pub saved: Option<Saved>,
}

/// What a tag keeps besides the workspace.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Saved {
    /// Its workspace was the one its output showed.
    pub active: bool,
    /// Scrolling, tiling or stacking (one value for the whole system; every
    /// tag has it). A metator from before scrolling was a mode of its own
    /// wrote `tiling` for it, with `columns` as the layout:
    /// [`Saved::mode_and_arrangement`] reads that as scrolling.
    pub mode: Mode,
    /// The layout of its workspace, by name, and the layout's own numbers
    /// (`Layout::shape`).
    pub layout: Option<String>,
    pub shape: Option<String>,
    pub floating: bool,
    /// Its free geometry, from its output's usable area's corner.
    pub free: Option<IRect>,
    /// It has not committed a size yet and is centred when it does.
    pub centre: bool,
    /// It has committed a size: the first one a restarted metator learns
    /// is that one again, not a new choice of the window's.
    pub sized: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    pub on_top: bool,
    pub sticky: bool,
    pub scratch: bool,
    /// Its opacity, when it is not opaque (a rule gave it when it opened:
    /// a restarted metator applies no rules to the windows it takes over).
    pub opacity: Option<f64>,
    /// What `window-effect` set (`crate::effects::tag_text`).
    pub effects: Option<String>,
    /// Snapped to a zone, and the free geometry it had before (from the
    /// usable area's corner).
    pub snapped: Option<(Zone, IRect)>,
    /// Its place in its workspace's tiled layout.
    pub tile: Option<Placed>,
    /// The scroll offset of its workspace's strip.
    pub scroll: Option<f64>,
    /// Its place in its workspace's focus history (0 had focus first).
    pub seen: Option<usize>,
    /// Where the workspace its output shows is, when that one has no
    /// windows (no window's `active` says it): every window of the output
    /// carries it, so a restart shows an empty workspace in the middle
    /// where it was, and the workspaces after it keep their numbers (found
    /// in a soak run), even when the state file is older than the tags.
    pub shown_empty: Option<usize>,
    /// Its workspace's number, with fixed workspaces: a restart puts it
    /// back on that workspace, on the output the tag names.
    pub number: Option<usize>,
}

impl Saved {
    /// The mode the tag says, and the arrangement the layouts follow
    /// (scrolling or tiling; for stacking, which one the workspace's layout
    /// is of). An older metator's `tiling` with scrolling columns is
    /// scrolling.
    pub fn mode_and_arrangement(&self) -> (Mode, Mode) {
        let columns = self.layout.as_deref().is_none_or(|l| l == Kind::Columns.name());
        let tiled = if columns { Mode::Scrolling } else { Mode::Tiling };
        match self.mode {
            Mode::Stacking => (Mode::Stacking, tiled),
            Mode::Tiling if columns => (Mode::Scrolling, Mode::Scrolling),
            mode => (mode, mode),
        }
    }
}

impl Model {
    /// What to keep with a window for the next window manager; `None` for a
    /// window whose workspace has no output (it has nothing to go back to).
    pub fn tag_of(&self, id: WindowId) -> Option<Tag> {
        let window = self.windows.get(&id)?;
        let output = self.output_of(window.workspace)?;
        let index = output.workspaces.iter().position(|w| w.id == window.workspace)?;
        let ws = &output.workspaces[index];
        let origin = output.area.origin();
        let relative = |r: IRect| IRect::new(r.x - origin.x, r.y - origin.y, r.w, r.h);
        let tile = ws.layout.placed(id);
        let real_size = window
            .size
            .filter(|s| s.w > super::window::TINY && s.h > super::window::TINY);
        Some(Tag {
            output: output.key.clone(),
            index,
            minimized: window.minimized,
            name: ws.name.clone(),
            saved: Some(Saved {
                active: output.active == index,
                mode: self.mode,
                layout: Some(ws.layout.name().to_owned()),
                shape: ws.layout.shape(),
                floating: window.floating,
                free: window.free.map(relative),
                // Only one that has not committed yet (a size of nothing
                // is none): the size a restarted metator learns first is
                // then its first commit.
                centre: window.centre_on_commit && real_size.is_none(),
                sized: window.size.is_some(),
                maximized: window.maximized,
                fullscreen: window.fullscreen,
                on_top: window.on_top,
                sticky: window.sticky,
                scratch: window.scratch,
                opacity: (window.opacity < 1.0).then_some(window.opacity),
                effects: crate::effects::tag_text(&window.effect_override),
                snapped: window.snapped.map(|s| (s.zone, relative(s.restore))),
                scroll: tile.map(|_| ws.scroll),
                tile,
                seen: ws.history.iter().position(|&w| w == id),
                shown_empty: output
                    .workspaces
                    .get(output.active)
                    .filter(|w| w.is_empty())
                    .map(|_| output.active),
                number: ws.number().filter(|_| self.fixed > 0),
            }),
        })
    }

    /// A restored window, on its workspace already, takes back the rest of
    /// what its tag says.
    pub(super) fn apply_saved(&mut self, id: WindowId, saved: &Saved) {
        let Some(ws_id) = self.windows.get(&id).map(|w| w.workspace) else {
            return;
        };
        // The mode is the same in every tag: the first one sets it. Every
        // window's free geometry comes from its own tag, so nothing moves.
        // (Each workspace's layout comes from its tags; the ones of the
        // other arrangement are switched when the restore ends,
        // `Model::conform_layouts`.)
        if !self.restored_mode {
            (self.mode, self.arrangement) = saved.mode_and_arrangement();
        }
        self.restored_mode = true;
        if let Some(kind) = saved.layout.as_deref().and_then(Kind::from_name)
            && self.workspace(ws_id).is_some_and(|w| w.layout.name() != kind.name())
        {
            self.set_workspace_layout(ws_id, kind);
        }
        if let Some(shape) = saved.shape.as_deref()
            && let Some(ws) = self.workspace_mut(ws_id)
        {
            ws.layout.set_shape(shape);
        }
        let origin = self.area_of(ws_id).map(|a| a.origin());
        let absolute = |r: IRect| match origin {
            Some(o) => IRect::new(r.x + o.x, r.y + o.y, r.w, r.h),
            None => r,
        };
        let minimized = self.windows[&id].minimized;
        let was_floating = self.windows[&id].floating;
        {
            let window = self.windows.get_mut(&id).expect("checked");
            window.floating = saved.floating;
            // The free geometry it had, or none (it never was free); one of
            // no size yet is still to be centred on its first commit.
            window.free = saved.free.map(absolute);
            window.centre_on_commit = saved.centre;
            window.maximized = saved.maximized;
            window.fullscreen = saved.fullscreen;
            window.on_top = saved.on_top;
            window.sticky = saved.sticky;
            window.scratch = saved.scratch;
            window.opacity = saved.opacity.map_or(1.0, |o| o.clamp(0.0, 1.0));
            window.effect_override = saved
                .effects
                .as_deref()
                .map(crate::effects::from_tag)
                .unwrap_or_default();
            window.snapped = saved.snapped.map(|(zone, restore)| Snapped {
                zone,
                restore: absolute(restore),
            });
            if saved.floating {
                window.slot = None;
            }
        }
        if saved.scratch && !self.scratchpad.contains(&id) {
            self.scratchpad.push(id);
        } else if !saved.scratch {
            self.scratchpad.retain(|&w| w != id);
        }
        if let Some(ws) = self.workspace_mut(ws_id) {
            if saved.floating && !was_floating {
                ws.layout.remove(id);
            } else if !saved.floating && was_floating && !minimized {
                ws.layout.insert(id);
            }
        }
        if let Some(tile) = saved.tile {
            self.restored_tiles.insert(id, tile);
        }
        if let Some(seen) = saved.seen {
            self.restored_seen.insert(id, seen);
        }
        self.restored_full.insert(id);
        if saved.free.is_some() && saved.sized {
            self.restored_unsized.insert(id);
        }
        self.settle_restored(ws_id, saved.scroll);
    }

    /// After a restored window's focus was decided: its workspace's layout
    /// gets back the active window its tag said, unless the focus is on a
    /// tiled window there (which is the active one then, as before).
    pub(super) fn settle_active(&mut self, id: WindowId) {
        let Some(ws_id) = self.windows.get(&id).map(|w| w.workspace) else {
            return;
        };
        let focus = self.focus;
        let tiles = &self.restored_tiles;
        let Some(ws) = (match self.locate(ws_id) {
            Some(Place::Output(o, w)) => self.outputs[o].workspaces.get_mut(w),
            Some(Place::Homeless(w)) => self.homeless.get_mut(w),
            None => None,
        }) else {
            return;
        };
        if focus.is_some_and(|f| ws.layout.contains(f)) {
            return;
        }
        let active = ws
            .windows
            .iter()
            .copied()
            .find(|w| tiles.get(w).is_some_and(|p| p.active) && ws.layout.contains(*w));
        if let Some(active) = active {
            ws.layout.set_active(active);
        }
    }

    /// Puts a workspace's restored windows back in their places in its
    /// layout and its focus history, among each other.
    fn settle_restored(&mut self, ws_id: WorkspaceId, scroll: Option<f64>) {
        let tiles = &self.restored_tiles;
        let seen = &self.restored_seen;
        let full = &self.restored_full;
        let Some(ws) = (match self.locate(ws_id) {
            Some(Place::Output(o, w)) => self.outputs[o].workspaces.get_mut(w),
            Some(Place::Homeless(w)) => self.homeless.get_mut(w),
            None => None,
        }) else {
            return;
        };
        let placed: Vec<(WindowId, Placed)> = ws
            .windows
            .iter()
            .filter_map(|w| tiles.get(w).map(|p| (*w, *p)))
            .collect();
        ws.layout.restore(&placed);
        if let Some(scroll) = scroll.filter(|s| s.is_finite()) {
            ws.scroll = scroll;
        }
        // The history: the windows it had, in its order; windows that
        // were never focused there are not in it.
        let mut history: Vec<(usize, WindowId)> = ws
            .windows
            .iter()
            .filter_map(|w| seen.get(w).map(|s| (*s, *w)))
            .collect();
        history.sort();
        let restored: Vec<WindowId> = history.into_iter().map(|(_, w)| w).collect();
        let unknown: Vec<WindowId> = ws.history.iter().copied().filter(|w| !full.contains(w)).collect();
        ws.history = unknown;
        ws.history.extend(restored);
        ws.focus = ws.history.last().copied();
    }
}
