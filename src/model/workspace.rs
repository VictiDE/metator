//! Outputs and their workspaces.
//!
//! Every output has its own list of workspaces, created as needed: there is
//! always exactly one empty workspace at the end, and empty ones elsewhere go
//! away once they are left. When an output goes away its workspaces move to
//! another one and remember where they came from, so they can go back.

use crate::geom::IRect;
use crate::layout::Layout;

use super::{OutputId, WindowId, WorkspaceId};

/// One workspace.
#[derive(Debug)]
pub struct Workspace {
    pub id: WorkspaceId,
    /// Every window on the workspace, tiled or floating, in the order they
    /// arrived.
    pub windows: Vec<WindowId>,
    /// The scroll offset of the tiled layout's strip.
    pub scroll: f64,
    /// The scroll offset before each tiled window was maximized or made
    /// fullscreen (its column takes the whole width, and the strip scrolls
    /// to it): given back when it is neither any more, if the strip is
    /// still where that column put it ([`ScrollBack`]).
    pub(crate) scroll_before_max: std::collections::BTreeMap<WindowId, ScrollBack>,
    /// The window that had focus here last, to give it back when the
    /// workspace is shown again.
    pub focus: Option<WindowId>,
    /// Windows of this workspace in the order they last had focus, the most
    /// recent last. When the focused window closes, the one before it takes
    /// focus.
    pub history: Vec<WindowId>,
    /// The key of the output this workspace was moved away from, if it was.
    pub origin: Option<String>,
    /// That output's identity, if it had one (`Input::OutputIdentity`).
    pub origin_identity: Option<String>,
    /// The usable area its windows' free geometry was laid out in, while it
    /// has no output; free geometry moves along when it finds one.
    pub free_area: Option<IRect>,
    pub(crate) layout: Box<dyn Layout>,
    /// The layouts this workspace had before, one per name, with their
    /// scroll offsets: switching back to one finds its own arrangement
    /// (columns, their widths, tabs) again, brought up to date with the
    /// windows the workspace has now.
    pub(crate) stash: Vec<(Box<dyn Layout>, f64)>,
    /// Tiled windows the layout's last arrangement covers wholly (monocle,
    /// the tabs of a tabbed column behind the shown one): hidden.
    pub(crate) hidden: Vec<WindowId>,
    /// Tiled windows the layout draws above the others, bottom to top.
    pub(crate) raised: Vec<WindowId>,
    /// A workspace named in the settings: it stays when empty.
    pub name: Option<String>,
    /// Its number, with fixed workspaces: given and taken back by
    /// [`Numbers`] only ([`Workspace::number`]).
    number: Option<usize>,
}

impl Workspace {
    pub fn new(id: WorkspaceId, layout: Box<dyn Layout>) -> Workspace {
        Workspace {
            id,
            windows: Vec::new(),
            scroll: 0.0,
            scroll_before_max: Default::default(),
            focus: None,
            history: Vec::new(),
            origin: None,
            origin_identity: None,
            free_area: None,
            layout,
            stash: Vec::new(),
            hidden: Vec::new(),
            raised: Vec::new(),
            name: None,
            number: None,
        }
    }

    /// Its number, with fixed workspaces (`[fixed_workspaces]`, 1 to N
    /// across all outputs): it stays when empty, and keeps the number
    /// wherever it goes. `None` with dynamic workspaces.
    pub fn number(&self) -> Option<usize> {
        self.number
    }

    /// Records that a window of this workspace got focus.
    pub(crate) fn focused(&mut self, id: WindowId) {
        self.focus = Some(id);
        self.history.retain(|&w| w != id);
        self.history.push(id);
    }

    /// Forgets a window that left the workspace.
    pub(crate) fn forget(&mut self, id: WindowId) {
        self.windows.retain(|&w| w != id);
        self.scroll_before_max.remove(&id);
        self.history.retain(|&w| w != id);
        if self.focus == Some(id) {
            self.focus = None;
        }
    }

    /// The most recently focused window still here.
    pub fn last_focused(&self) -> Option<WindowId> {
        self.history.last().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    /// Empty, not named and not numbered: such a workspace goes away once
    /// it is left.
    pub fn is_disposable(&self) -> bool {
        self.windows.is_empty() && self.name.is_none() && self.number.is_none()
    }

    /// The tiled layout of this workspace.
    pub fn layout(&self) -> &dyn Layout {
        self.layout.as_ref()
    }

    /// The layouts it had before, with their scroll offsets, oldest first
    /// (switching back to one finds it again).
    pub fn stashed(&self) -> impl Iterator<Item = (&dyn Layout, f64)> {
        self.stash.iter().map(|(l, s)| (l.as_ref(), *s))
    }

    /// Whether the layout's last arrangement hides a tiled window behind
    /// another (monocle, a tabbed column).
    pub fn covers(&self, id: WindowId) -> bool {
        self.hidden.contains(&id)
    }
}

/// What a strip gives back when a maximized or fullscreen tiled window is
/// neither any more.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScrollBack {
    /// The scroll before the window was.
    pub(crate) before: f64,
    /// The scroll its full-width column was first arranged at. The strip
    /// is given back only while it is still there: one that moved since
    /// (focus went to a column beside it, a window opened there and took
    /// focus, and came back; a swipe) gives nothing back and stays where
    /// it is, so that leaving the state and taking it again changes nothing
    /// (I-M2). Before, the scroll from before the state was given back
    /// whatever the strip had done since: fullscreen off and on again on a
    /// column the strip had come back to after a window opened beside it
    /// left the strip a column further than it was (the property tests,
    /// 2026-12-03).
    pub(crate) at: Option<f64>,
}

impl ScrollBack {
    pub(crate) fn new(before: f64) -> ScrollBack {
        ScrollBack { before, at: None }
    }
}

/// The numbers of fixed workspaces and the workspace that holds each: the
/// one place a workspace gets or loses its number. A number is given only
/// while no workspace holds it, wherever that workspace is (on an output,
/// without one, or taken out of its list for a moment to be put elsewhere),
/// so no number is ever on two workspaces (I-W6), nor, as fixed workspaces
/// take the settings' names by their numbers, a name (I-W5). Before, the
/// free numbers were whatever the workspaces in the lists did not hold: a
/// restart that took a numbered workspace out of its output to put it on
/// another (by its name, `place_named`) tidied the model in between, which
/// made a new workspace for the number it no longer saw, and the one taken
/// out came back with it (found at 4096 cases: two workspaces numbered 1,
/// both named "web"). A number goes back only when it is taken away (a
/// lower count, dynamic workspaces); numbered workspaces are never dropped.
#[derive(Debug, Default)]
pub(crate) struct Numbers(std::collections::BTreeMap<usize, WorkspaceId>);

impl Numbers {
    /// Gives `ws` number `k` unless another workspace holds it (then
    /// nothing changes); whether `ws` has it now. A number `ws` had before
    /// goes back.
    pub(crate) fn give(&mut self, ws: &mut Workspace, k: usize) -> bool {
        if self.0.get(&k).is_some_and(|&holder| holder != ws.id) {
            return false;
        }
        self.take(ws);
        self.0.insert(k, ws.id);
        ws.number = Some(k);
        true
    }

    /// Takes `ws`'s number back, if it has one.
    pub(crate) fn take(&mut self, ws: &mut Workspace) {
        if let Some(k) = ws.number.take()
            && self.0.get(&k) == Some(&ws.id)
        {
            self.0.remove(&k);
        }
    }

    /// Whether a workspace holds number `k`.
    pub(crate) fn held(&self, k: usize) -> bool {
        self.0.contains_key(&k)
    }
}

/// An output as the model sees it.
#[derive(Debug)]
pub struct Output {
    pub id: OutputId,
    /// A name that stays the same when the output goes away and comes back.
    pub key: String,
    /// The usable area: where windows are laid out.
    pub area: IRect,
    /// The whole output, which fullscreen windows cover. The usable area
    /// until the compositor reports it.
    pub geometry: IRect,
    /// Physical pixels per logical pixel, in 120ths (`crate::grid`): tiles
    /// go on the grid of whole physical pixels it makes.
    pub scale: u32,
    pub workspaces: Vec<Workspace>,
    /// Index of the shown workspace.
    pub active: usize,
    /// The workspace shown before the one shown now
    /// (`focus-workspace-previous`), and the one shown at the last update.
    pub previous: Option<WorkspaceId>,
    pub(crate) last_shown: Option<WorkspaceId>,
    /// The last `focus-workspace N` and the workspace it showed, while that
    /// one is shown (`Model::focus_workspace_numbered`).
    pub(crate) numbered: Option<Numbered>,
}

/// What a binding's `focus-workspace N` left: the workspace it showed and
/// the output's workspaces in order, as they were then.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Numbered {
    pub n: usize,
    pub workspace: WorkspaceId,
    pub places: Vec<WorkspaceId>,
}

impl Output {
    pub fn new(id: OutputId, key: String, area: IRect) -> Output {
        Output {
            id,
            key,
            area,
            geometry: area,
            scale: crate::grid::DEFAULT_SCALE,
            workspaces: Vec::new(),
            active: 0,
            previous: None,
            last_shown: None,
            numbered: None,
        }
    }

    pub fn active_workspace(&self) -> Option<&Workspace> {
        self.workspaces.get(self.active)
    }

    /// Restores the rules: no empty workspace except the shown one, named
    /// ones and one at the end, and exactly one empty (unnamed) workspace at
    /// the end.
    pub fn normalize(&mut self, mut make: impl FnMut() -> Workspace) {
        let active = self.workspaces.get(self.active).map(|w| w.id);
        let last = self.workspaces.len().saturating_sub(1);
        let mut index = 0;
        self.workspaces.retain(|w| {
            let keep = !w.is_disposable() || Some(w.id) == active || index == last;
            index += 1;
            keep
        });
        let n = self.workspaces.len();
        if n >= 2 && self.workspaces[n - 1].is_disposable() && self.workspaces[n - 2].is_disposable() {
            // The shown workspace is empty and second to last: it serves as
            // the empty one at the end.
            self.workspaces.pop();
        }
        if self.workspaces.last().is_none_or(|w| !w.is_disposable()) {
            self.workspaces.push(make());
        }
        self.active = active
            .and_then(|id| self.workspaces.iter().position(|w| w.id == id))
            .unwrap_or(0);
    }

    /// [`Output::normalize`] with fixed workspaces: only empty, unnamed,
    /// unnumbered workspaces that are not shown go (a leftover of dynamic
    /// workspaces, or of an output that had none); nothing is added (the
    /// model sees to the numbered ones, `Model::fix_workspaces`).
    pub fn normalize_fixed(&mut self) {
        let active = self.workspaces.get(self.active).map(|w| w.id);
        self.workspaces.retain(|w| !w.is_disposable() || Some(w.id) == active);
        self.active = active
            .and_then(|id| self.workspaces.iter().position(|w| w.id == id))
            .unwrap_or(0);
    }

    /// Puts moved-in workspaces before the empty one at the end.
    pub fn adopt(&mut self, workspaces: Vec<Workspace>) {
        let at = self.workspaces.len().saturating_sub(1);
        let active = self.workspaces.get(self.active).map(|w| w.id);
        self.workspaces.splice(at..at, workspaces);
        self.active = active
            .and_then(|id| self.workspaces.iter().position(|w| w.id == id))
            .unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::{Numbers, Workspace};
    use crate::layout::{self, Kind, LayoutParams};
    use crate::model::WorkspaceId;

    fn ws(id: u64) -> Workspace {
        Workspace::new(WorkspaceId(id), layout::make(Kind::Columns, &LayoutParams::default()))
    }

    /// A number is on one workspace however the workspaces come and go
    /// from the lists: held by one, it is not given to another until it is
    /// taken back.
    #[test]
    fn a_number_is_given_to_one_workspace_only() {
        let mut numbers = Numbers::default();
        let (mut a, mut b) = (ws(1), ws(2));
        assert!(numbers.give(&mut a, 1));
        assert!(!numbers.give(&mut b, 1), "held by the first");
        assert_eq!((a.number(), b.number()), (Some(1), None));
        assert!(numbers.give(&mut a, 1), "its own again");
        // Another number for the first: its old one goes back.
        assert!(numbers.give(&mut a, 2));
        assert!(!numbers.held(1));
        assert!(numbers.give(&mut b, 1));
        numbers.take(&mut a);
        assert_eq!(a.number(), None);
        assert!(!numbers.held(2) && numbers.held(1));
    }
}
