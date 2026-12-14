//! Where a new window goes.
//!
//! 1. Window rules ([`crate::rules`]) are merged for the window's app id and
//!    title. Not for a window a previous metator left with its whole state
//!    in its tag ([`super::Input::WindowAdopted`], a restart): the rules
//!    applied once, when it first opened, and its tag says what it is now
//!    (its opacity too); a rule that puts windows on every workspace does
//!    not gather them again.
//! 2. The workspace: a dialog (a window with a parent) opens on its parent's
//!    workspace; otherwise a rule's output and workspace; else the shown
//!    workspace of the output its program was started from
//!    ([`WindowInfo::launched_on`], `crate::launch`), or of the focused
//!    output when it says none or one that is not there.
//! 3. Floating: a rule says so, or the window is a dialog or cannot be
//!    resized (minimum size = maximum size). Floating windows stay out of
//!    the tiled layout and above it.
//! 4. Free geometry: a rule's size and position; else, for an app seen
//!    before, the size and place its last free window had (`stacking.rs`);
//!    or, for a floating window
//!    whose size is not known yet, centred over its parent (or its output)
//!    once it commits its first size; it is proposed no size meanwhile, so
//!    it picks its own. Other windows get a cascade place when they first
//!    need one (`place_free_windows`).
//! 5. Focus: the new window takes focus if its workspace is shown and no
//!    rule says otherwise; on a hidden workspace it is remembered there.
//!    Without focus, the view stays where it is.

use crate::geom::{IRect, Size};
use crate::layout::Message;
use crate::rules::{self, Position, Resolved};

use super::{Model, Window, WindowId, WindowInfo, WorkspaceId};

impl Model {
    /// A window opens; with `rules`, the window rules apply (not to a
    /// window a previous metator left with its whole state in its tag:
    /// [`super::Input::WindowAdopted`]).
    pub(super) fn open_window(&mut self, id: WindowId, mut info: WindowInfo, rules: bool) {
        if self.windows.contains_key(&id) {
            // Said again: a parent that would make a loop is dropped, as
            // for `WindowInfo`.
            if self.descends_from(info.parent, id) {
                info.parent = None;
            }
            if let Some(window) = self.windows.get_mut(&id) {
                window.info = info;
            }
            return;
        }
        if info.placed.is_some() {
            return self.open_placed(id, info, rules);
        }
        // A parent that names this window as its own parent (down the
        // chain) would make a loop. That claim was made before this window
        // opened and pointed at nothing until now; this window's claim is
        // on one that is open, and it wins. Windows are announced to a
        // restarted metator in stacking order, every dialog above its
        // parent, so a window that names one announced after it as its
        // parent is one whose claim the old metator had dropped (a loop
        // the clients made): dropping it again keeps the dialogs where
        // they were (I-R3).
        if self.descends_from(info.parent, id) {
            match self.claim_on(info.parent, id) {
                Some(claimant) => {
                    if let Some(window) = self.windows.get_mut(&claimant) {
                        window.info.parent = None;
                    }
                }
                None => info.parent = None,
            }
        }
        let mut rule = if rules {
            rules::resolve(&self.rules, &info)
        } else {
            Resolved::default()
        };
        // Script rules after the configured ones: they override what they set.
        if rules && let Some(scripts) = &self.scripts {
            let secret = rules::is_secret(&self.rules, &info);
            scripts.apply_rules(id, &info, secret, &mut rule);
        }
        let parent = info.parent.filter(|p| self.windows.contains_key(p));
        let ws_id = self.workspace_for(&rule, parent, info.launched_on.as_deref());
        // On every workspace means free.
        let sticky = rule.all_workspaces.unwrap_or(false);
        let floating = sticky || rule.floating.unwrap_or(parent.is_some() || info.fixed_size().is_some());
        // The first window of a workspace may choose its tiling layout
        // (shown in tiling mode; scrolling columns leave it as it is).
        if let Some(kind) = rule.layout
            && self.workspace(ws_id).is_some_and(|w| w.is_empty())
        {
            self.set_tiling(ws_id, kind);
        }

        let mut window = Window::new(id, ws_id);
        window.floating = floating;
        window.opacity = rule.opacity.unwrap_or(1.0).clamp(0.0, 1.0);
        window.maximized = rule.maximized.unwrap_or(false);
        window.fullscreen = rule.fullscreen.unwrap_or(false);
        let (free, centre) = self.initial_free(&rule, &info, parent, ws_id, floating);
        window.free = free;
        window.centre_on_commit = centre;
        window.on_top = rule.always_on_top.unwrap_or(false);
        window.sticky = sticky;
        // Snapped from the start: the zone's rectangle, and what it had
        // otherwise (or the middle of the area) to go back to.
        if let (Some(zone), Some(area)) = (rule.snap, self.area_of(ws_id)) {
            if zone == crate::stack::snap::Zone::Maximize {
                window.maximized = true;
            } else {
                let restore = free
                    .filter(|_| !centre)
                    .unwrap_or_else(|| area.centred(crate::stack::place::fallback_size(area)));
                window.free = Some(zone.rect(area));
                window.centre_on_commit = false;
                window.snapped = Some(super::window::Snapped { zone, restore });
            }
        }
        window.info = info;
        let take_focus = rule.focus.unwrap_or(true);
        if !take_focus {
            self.kept_from_focus.insert(id);
        }

        let ws = self.workspace_mut(ws_id).expect("workspace for a new window exists");
        let was_active = ws.layout.active();
        ws.windows.push(id);
        if !floating {
            // New windows open next to the layout's active window, in both
            // modes, so that they have a slot when the mode switches.
            ws.layout.insert(id);
            if let Some(width) = rule.column_width {
                ws.layout.message(Message::SetColumnWidth(width));
            }
        }
        self.windows.insert(id, window);
        self.stack.push(id);
        self.normalize_all();

        if take_focus && (self.is_visible(id) || self.outputs.is_empty()) {
            self.set_focus(id);
            return;
        }
        let ws = self.workspace_mut(ws_id).expect("workspace for a new window exists");
        if let Some(active) = was_active.filter(|_| !floating) {
            ws.layout.set_active(active);
        }
        if take_focus {
            // Focused when its workspace is shown.
            ws.focused(id);
        } else if let Some(focus) = self.focus
            && let Some(at) = self.stack.iter().position(|&w| w == focus)
        {
            // Opened behind the focused window.
            self.stack.pop();
            self.stack.insert(at, id);
        }
    }

    fn workspace_for(&mut self, rule: &Resolved, parent: Option<WindowId>, launched_on: Option<&str>) -> WorkspaceId {
        if let Some(parent) = parent {
            return self.windows[&parent].workspace;
        }
        let at = |name: &str| self.outputs.iter().position(|o| o.key == name);
        // A rule's output, else the one the program was started from.
        let output = rule
            .output
            .as_deref()
            .and_then(&at)
            .or_else(|| launched_on.and_then(&at));
        let Some(o) = output.or_else(|| rule.workspace.and(self.focused_output_index())) else {
            return self.workspace_for_new_window();
        };
        let output = &self.outputs[o];
        match rule.workspace {
            // Fixed workspaces: the one numbered N, wherever it is.
            Some(n) if self.fixed > 0 => self
                .workspace_numbered(n)
                .unwrap_or(output.workspaces[output.active].id),
            Some(n) => output.workspaces[n.max(1).min(output.workspaces.len()) - 1].id,
            None => output.workspaces[output.active].id,
        }
    }

    /// The free geometry a new window starts with, and whether it is to be
    /// centred again once its size is known.
    fn initial_free(
        &self,
        rule: &Resolved,
        info: &WindowInfo,
        parent: Option<WindowId>,
        ws: WorkspaceId,
        floating: bool,
    ) -> (Option<IRect>, bool) {
        let Some(area) = self.area_of(ws) else {
            return (None, floating);
        };
        // An app seen before opens where its last window was, unless a rule
        // says where (dialogs go over their parent).
        if rule.size.is_none()
            && rule.position.is_none()
            && parent.is_none()
            && let Some(rect) = self.remembered_free(info.app_id.as_deref(), area)
        {
            return (Some(rect), false);
        }
        let size = rule
            .size
            .or(info.fixed_size())
            .map(|s| info.clamp_within(s, Some(area)));
        let over = parent.and_then(|p| self.drawn_rect(p)).unwrap_or(area);
        match (rule.position, size) {
            (Some(Position::At(at)), size) => {
                let size = size.unwrap_or_else(|| crate::stack::place::fallback_size(area));
                (Some(IRect::new(area.x + at.x, area.y + at.y, size.w, size.h)), false)
            }
            (Some(Position::Centre), Some(size)) => (Some(area.centred(size).clamped_into(area)), false),
            (None, Some(size)) => (Some(over.centred(size).clamped_into(area)), false),
            (Some(Position::Centre), None) => (Some(area.centred(Size::default())), true),
            (None, None) if floating => (Some(over.centred(Size::default()).clamped_into(area)), true),
            (None, None) => (None, false),
        }
    }
}
