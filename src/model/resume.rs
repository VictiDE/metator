//! What a restarted metator takes back that the windows' tags cannot hold
//! (`saved.rs` is the rest): each workspace's earlier layouts
//! (`Workspace::stash`), the workspace each output showed before
//! (`focus-workspace-previous`), the focused output while no window has
//! focus, the mode while no window carries it, what a workspace without
//! windows keeps (its layout, where the shown one is), and the scroll a
//! maximized column gives back. The connection keeps
//! it in a small file in the runtime directory (`crate::resume_file`).
//!
//! Tags stay the source of truth for windows: this names windows only by
//! the compositor's identifier (`limen_window_v1.identifier`, the same for
//! the compositor's whole life) and workspaces by their name or by a window
//! on them, so a state written a moment before or after the tags never
//! moves a window. What it names that is not there is passed over.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::layout::{self, Kind, Placed};

use super::{Mode, Model, WindowId, WorkspaceId};

/// Everything a restarted metator takes back from the state file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Resume {
    /// The mode. The file says `tiling` for scrolling and tiling alike, as
    /// metators before scrolling was a mode of its own wrote it (with
    /// scrolling columns as the layouts), and `arrangement` which of the two
    /// it is: so an older metator that reads it finds what it knows.
    #[serde(with = "file_mode")]
    pub mode: Option<Mode>,
    /// Scrolling or tiling: the arrangement the layouts follow (in
    /// stacking mode, the one it came from). Without it (an older file),
    /// scrolling if the focused workspace has scrolling columns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrangement: Option<Mode>,
    /// The focused output's key.
    pub focused_output: Option<String>,
    #[serde(default)]
    pub outputs: Vec<OutputResume>,
}

/// `Resume::mode` as the file has it: `tiling` for scrolling too.
mod file_mode {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::Mode;

    pub fn serialize<S: Serializer>(mode: &Option<Mode>, s: S) -> Result<S::Ok, S::Error> {
        match mode {
            None => s.serialize_none(),
            Some(Mode::Stacking) => s.serialize_some("stacking"),
            Some(Mode::Scrolling | Mode::Tiling) => s.serialize_some("tiling"),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Mode>, D::Error> {
        Option::<Mode>::deserialize(d)
    }
}

/// One output's part, by its key.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OutputResume {
    pub key: String,
    /// The workspace it showed before the one it shows.
    pub previous: Option<WsRef>,
    /// Where the shown workspace is when it is an empty unnamed one (no
    /// window's tag says it was shown): a restart would otherwise show the
    /// first workspace, or the empty one at the end.
    pub shown_empty: Option<usize>,
    /// The name of the shown workspace when it is a named one without
    /// windows (no window's tag says it was shown).
    #[serde(default)]
    pub shown_named: Option<String>,
    /// The number of the shown workspace when it is a numbered one without
    /// windows (fixed workspaces; no window's tag says it was shown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_number: Option<usize>,
    #[serde(default)]
    pub workspaces: Vec<WsResume>,
}

/// A workspace, as a restarted metator finds it again: by name, as the
/// empty one at the end, as the shown empty one, or as the one a window of
/// it is on.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WsRef {
    pub name: Option<String>,
    #[serde(default)]
    pub last: bool,
    #[serde(default)]
    pub shown: bool,
    /// Identifiers of its windows.
    #[serde(default)]
    pub windows: Vec<String>,
    /// Its number, with fixed workspaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<usize>,
}

/// What one workspace keeps.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WsResume {
    pub at: WsRef,
    /// Its place on its output (from 0): where a named workspace without
    /// windows is put back, wherever the settings make it.
    #[serde(default)]
    pub index: Option<usize>,
    /// For a workspace without windows (no tag says it): its layout and the
    /// layout's own numbers (`Layout::shape`).
    pub layout: Option<String>,
    pub shape: Option<String>,
    /// Its earlier layouts, oldest first.
    #[serde(default)]
    pub stash: Vec<Stashed>,
    /// The scroll its strip had before each of its maximized tiled windows
    /// was maximized, by window: given back when it is not any more.
    #[serde(default)]
    pub before_max: Vec<(String, f64)>,
}

/// One earlier layout of a workspace.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Stashed {
    pub layout: String,
    pub shape: Option<String>,
    pub scroll: f64,
    /// Its windows in its order, each with its place (`Layout::placed`).
    #[serde(default)]
    pub windows: Vec<StashedWindow>,
}

/// A window's place in an earlier layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StashedWindow {
    pub id: String,
    pub column: usize,
    pub row: usize,
    pub width: Option<f64>,
    pub weight: f64,
    #[serde(default)]
    pub tabbed: bool,
    #[serde(default)]
    pub column_active: bool,
    #[serde(default)]
    pub active: bool,
}

impl StashedWindow {
    fn of(id: String, p: Placed) -> StashedWindow {
        StashedWindow {
            id,
            column: p.column,
            row: p.row,
            width: p.width,
            weight: p.weight,
            tabbed: p.tabbed,
            column_active: p.column_active,
            active: p.active,
        }
    }

    fn placed(&self) -> Placed {
        Placed {
            column: self.column,
            row: self.row,
            width: self.width.filter(|w| w.is_finite()),
            weight: if self.weight.is_finite() && self.weight > 0.0 {
                self.weight
            } else {
                1.0
            },
            tabbed: self.tabbed,
            column_active: self.column_active,
            active: self.active,
        }
    }
}

impl Model {
    /// What the state file keeps now.
    pub fn resume_state(&self) -> Resume {
        let ident = |id: &WindowId| self.windows.get(id).and_then(|w| w.info.identifier.clone());
        let mut outputs = Vec::new();
        for output in &self.outputs {
            let last = output.workspaces.len().saturating_sub(1);
            let reference = |i: usize| {
                let ws = &output.workspaces[i];
                WsRef {
                    name: ws.name.clone(),
                    last: i == last && ws.is_disposable(),
                    shown: i == output.active && ws.is_disposable(),
                    windows: ws.windows.iter().filter_map(ident).collect(),
                    number: ws.number().filter(|_| self.fixed > 0),
                }
            };
            let previous = output
                .previous
                .and_then(|p| output.workspaces.iter().position(|w| w.id == p))
                .map(reference)
                .filter(|r| r.name.is_some() || r.last || r.shown || r.number.is_some() || !r.windows.is_empty());
            let shown_empty = output
                .workspaces
                .get(output.active)
                .is_some_and(|w| w.is_disposable())
                .then_some(output.active);
            let mut workspaces = Vec::new();
            for (i, ws) in output.workspaces.iter().enumerate() {
                let at = reference(i);
                let stash: Vec<Stashed> = ws
                    .stash
                    .iter()
                    .map(|(l, scroll)| Stashed {
                        layout: l.name().to_owned(),
                        shape: l.shape(),
                        scroll: if scroll.is_finite() { *scroll } else { 0.0 },
                        windows: l
                            .windows()
                            .iter()
                            .filter_map(|w| Some(StashedWindow::of(ident(w)?, l.placed(*w)?)))
                            .collect(),
                    })
                    .collect();
                // Its layout when no window's tag says it: a named one, or
                // the shown one (the empty one at the end, not shown, has
                // the default layout).
                let own = ws.is_empty() && (ws.name.is_some() || ws.number().is_some() || i == output.active);
                let (layout, shape) = if own {
                    (Some(ws.layout.name().to_owned()), ws.layout.shape())
                } else {
                    (None, None)
                };
                let before_max: Vec<(String, f64)> = ws
                    .scroll_before_max
                    .iter()
                    .filter(|(_, s)| s.before.is_finite())
                    .filter_map(|(w, s)| Some((ident(w)?, s.before)))
                    .collect();
                let findable = at.name.is_some() || at.shown || at.number.is_some() || !at.windows.is_empty();
                if findable && (layout.is_some() || !ws.is_empty() || !stash.is_empty()) {
                    workspaces.push(WsResume {
                        at,
                        index: Some(i),
                        layout,
                        shape,
                        stash,
                        before_max,
                    });
                }
            }
            let shown_named = output
                .workspaces
                .get(output.active)
                .filter(|w| w.windows.is_empty())
                .and_then(|w| w.name.clone());
            let shown_number = output
                .workspaces
                .get(output.active)
                .filter(|w| w.windows.is_empty() && self.fixed > 0)
                .and_then(|w| w.number());
            outputs.push(OutputResume {
                key: output.key.clone(),
                previous,
                shown_empty,
                shown_named,
                shown_number,
                workspaces,
            });
        }
        Resume {
            mode: Some(self.mode),
            arrangement: Some(self.arrangement),
            focused_output: self
                .focused_output
                .and_then(|o| self.outputs.iter().find(|x| x.id == o))
                .map(|o| o.key.clone()),
            outputs,
        }
    }

    /// Takes back what a previous metator kept in the state file, once the
    /// windows it left are back by their tags (the first update): the mode
    /// unless a tag said it, the focused output unless a window took
    /// focus, each workspace's earlier layouts, an empty workspace's own
    /// layout and place, the workspace each output showed before.
    pub(super) fn resume(&mut self, state: &Resume) {
        self.restoring = false;
        // The mode, unless a tag said it; an older file's `tiling` (or
        // `stacking`) without its arrangement is decided by the layouts
        // once they are back, below.
        let mut infer = false;
        if let Some(mode) = state.mode
            && !self.restored_mode
        {
            match (mode, state.arrangement.filter(|a| a.tiled())) {
                (Mode::Stacking, Some(a)) => (self.mode, self.arrangement) = (mode, a),
                (Mode::Stacking, None) => (self.mode, infer) = (mode, true),
                (Mode::Scrolling, _) => (self.mode, self.arrangement) = (mode, mode),
                (Mode::Tiling, Some(a)) => (self.mode, self.arrangement) = (a, a),
                (Mode::Tiling, None) => (self.mode, infer) = (mode, true),
            }
        }
        if !self.focus_chosen
            && let Some(o) = state
                .focused_output
                .as_ref()
                .and_then(|key| self.outputs.iter().find(|o| &o.key == key))
                .map(|o| o.id)
        {
            // Nothing had focus (limen told of no focused window): none
            // has it now either. The windows brought back that it shows
            // were kept from focus (a rule, when they opened; the rules may
            // have changed since): nothing having focus with them shown is
            // not focus lost (`Model::focus_lost`), whatever the restore
            // focused as it went.
            // (A numbered workspace is not made again, it is there from
            // the start: the ones shown windows came back to count too.)
            let restored: BTreeSet<WorkspaceId> = self.restored.values().chain(&self.restored_shown).copied().collect();
            let kept: Vec<WindowId> = self
                .outputs
                .iter()
                .find(|x| x.id == o)
                .and_then(|x| x.active_workspace())
                .filter(|ws| restored.contains(&ws.id))
                .map(|ws| ws.windows.clone())
                .unwrap_or_default();
            self.kept_from_focus.extend(kept);
            self.focus = None;
            self.focused_output = Some(o);
        }
        // Each column shows the tab its places say: a window that opened
        // as the windows came back (and took focus then) made itself its
        // column's shown tab, also where focus is now elsewhere.
        let mut by_ws: BTreeMap<WorkspaceId, Vec<(WindowId, Placed)>> = BTreeMap::new();
        for (id, p) in &self.restored_tiles {
            if let Some(w) = self.windows.get(id) {
                by_ws.entry(w.workspace).or_default().push((*id, *p));
            }
        }
        let focus = self.focus;
        for (ws_id, placed) in by_ws {
            if let Some(ws) = self.workspace_mut(ws_id) {
                ws.layout.restore(&placed);
                if let Some(f) = focus.filter(|f| ws.layout.contains(*f)) {
                    ws.layout.set_active(f);
                }
            }
        }
        // The focus is what it will be: each workspace's layout gets back
        // the active window its tags said, where the focus is not on one
        // of its tiled windows (a window focused while the restore went on,
        // before limen said which had focus, made itself active).
        let restored: Vec<WindowId> = self.restored_tiles.keys().copied().collect();
        for id in restored {
            self.settle_active(id);
        }
        let by_ident: BTreeMap<String, WindowId> = self
            .windows
            .values()
            .filter_map(|w| Some((w.info.identifier.clone()?, w.id)))
            .collect();
        if self.fixed > 0 {
            self.place_numbered(state);
        } else {
            self.place_named(state);
        }
        // The tags said where an empty shown workspace was: shown again
        // there, the workspaces after it keeping their numbers.
        let shows: Vec<(String, usize)> = std::mem::take(&mut self.restored_show).into_iter().collect();
        for (key, at) in &shows {
            // The state file says the shown one was an unnamed workspace
            // (not a named one without windows): a named one at that
            // place is not it.
            let unnamed = state
                .outputs
                .iter()
                .any(|o| &o.key == key && o.shown_empty.is_some() && o.shown_named.is_none());
            self.show_empty_restored(key, *at, unnamed);
        }
        for out in &state.outputs {
            let Some(o) = self.outputs.iter().position(|x| x.key == out.key) else {
                continue;
            };
            // The shown workspace was a named one without windows: shown
            // again, unless a window's tag says another was shown.
            if let Some(name) = &out.shown_named {
                let output = &mut self.outputs[o];
                let tagged = output
                    .active_workspace()
                    .is_some_and(|w| self.restored_shown.contains(&w.id));
                if !tagged && let Some(at) = output.workspaces.iter().position(|w| w.name.as_ref() == Some(name)) {
                    output.active = at;
                    self.normalize_all();
                }
            }
            // Fixed workspaces: the shown one was a numbered one without
            // windows: shown again on this output (brought here if it lives
            // elsewhere now), unless a window's tag says another was shown.
            if let Some(n) = out.shown_number
                && self.fixed > 0
            {
                let tagged = self.outputs[o]
                    .active_workspace()
                    .is_some_and(|w| self.restored_shown.contains(&w.id));
                if !tagged && let Some(ws) = self.workspace_numbered(n) {
                    self.bring_numbered(ws, o);
                }
            }
            // The shown workspace was an empty unnamed one: shown again
            // where it was, unless a window's tag says another was shown
            // (an empty one is shown now: a named one, the first, or the
            // empty one at the end), or where an empty one was (above).
            if let Some(at) = out.shown_empty
                && !shows.iter().any(|(k, _)| *k == out.key)
            {
                let output = &mut self.outputs[o];
                let last = output.workspaces.len().saturating_sub(1);
                if output.workspaces.get(output.active).is_some_and(|w| w.is_empty()) {
                    let from = if output.workspaces[output.active].is_disposable() {
                        output.active
                    } else {
                        last
                    };
                    if output.workspaces[from].is_disposable() {
                        let at = at.min(last);
                        let ws = output.workspaces.remove(from);
                        output.workspaces.insert(at, ws);
                        output.active = at;
                        self.normalize_all();
                    } else if self.fixed > 0 {
                        // Fixed workspaces keep no empty unnumbered one
                        // but the shown one (its number taken away by a
                        // lower count, or none free for its output): it
                        // stands in where it was again.
                        let at = at.min(output.workspaces.len());
                        let made = self.new_workspace();
                        let output = &mut self.outputs[o];
                        output.workspaces.insert(at, made);
                        output.active = at;
                        self.normalize_all();
                    }
                }
            }
            for saved in &out.workspaces {
                let Some(ws_id) = self.find_workspace(o, &saved.at, &by_ident) else {
                    continue;
                };
                if let Some(kind) = saved.layout.as_deref().and_then(Kind::from_name)
                    && self.workspace(ws_id).is_some_and(|w| w.is_empty())
                {
                    self.set_workspace_layout(ws_id, kind);
                    if let Some(shape) = &saved.shape
                        && let Some(ws) = self.workspace_mut(ws_id)
                    {
                        ws.layout.set_shape(shape);
                    }
                }
                let params = self.params;
                let Some(ws) = self.workspace_mut(ws_id) else {
                    continue;
                };
                let mut stash = Vec::new();
                for s in &saved.stash {
                    let Some(kind) = Kind::from_name(&s.layout) else {
                        continue;
                    };
                    if stash
                        .iter()
                        .any(|(l, _): &(Box<dyn layout::Layout>, f64)| l.name() == kind.name())
                    {
                        continue;
                    }
                    let mut l = layout::make(kind, &params);
                    let mut placed = Vec::new();
                    for w in &s.windows {
                        if let Some(&id) = by_ident.get(&w.id)
                            && ws.windows.contains(&id)
                            && !l.contains(id)
                        {
                            l.insert(id);
                            placed.push((id, w.placed()));
                        }
                    }
                    l.restore(&placed);
                    if let Some(shape) = &s.shape {
                        l.set_shape(shape);
                    }
                    let scroll = if s.scroll.is_finite() { s.scroll } else { 0.0 };
                    stash.push((l, scroll));
                }
                ws.stash = stash;
                for (w, scroll) in &saved.before_max {
                    if let Some(&id) = by_ident.get(w)
                        && ws.windows.contains(&id)
                        && scroll.is_finite()
                    {
                        ws.scroll_before_max
                            .insert(id, super::workspace::ScrollBack::new(*scroll));
                    }
                }
            }
            if let Some(prev) = &out.previous
                && let Some(ws) = self.find_workspace(o, prev, &by_ident)
            {
                let output = &mut self.outputs[o];
                if output.workspaces.get(output.active).is_none_or(|w| w.id != ws) {
                    output.previous = Some(ws);
                }
            }
        }
        if infer {
            // A file of a metator from before scrolling was a mode: its
            // tiling was scrolling where the focused workspace had
            // scrolling columns.
            let columns = self
                .focused_output_index()
                .and_then(|o| self.outputs[o].active_workspace())
                .is_none_or(|w| w.layout.name() == Kind::Columns.name());
            self.arrangement = if columns { Mode::Scrolling } else { Mode::Tiling };
            if self.mode.tiled() {
                self.mode = self.arrangement;
            }
        }
        // Every workspace's layout is the arrangement's: an older metator
        // let each workspace have any layout in tiling mode; the ones of
        // the other arrangement are kept for coming back to it.
        self.conform_layouts();
    }

    /// Named workspaces without windows go back where the previous metator
    /// had them (no tag says it): the settings made them where they say
    /// (`ensure_named`: their own output, else the first), which need not
    /// be there (one made before its output came, one moved to another
    /// output, one whose output is not connected), or did not make them.
    /// One with windows is where their tags put it.
    fn place_named(&mut self, state: &Resume) {
        for out in &state.outputs {
            let Some(o) = self.outputs.iter().position(|x| x.key == out.key) else {
                continue;
            };
            for saved in &out.workspaces {
                let Some(name) = saved.at.name.as_deref() else {
                    continue;
                };
                let Some(entry) = self.named.iter().find(|n| n.name == name).cloned() else {
                    continue;
                };
                let found = self
                    .outputs
                    .iter()
                    .flat_map(|x| x.workspaces.iter())
                    .chain(self.homeless.iter())
                    .find(|w| w.name.as_deref() == Some(name))
                    .map(|w| (w.id, w.windows.is_empty()));
                let ws = match found {
                    // Here already, or with windows of its own elsewhere.
                    Some((id, empty)) => {
                        let here = self.outputs[o].workspaces.iter().any(|w| w.id == id);
                        if here || !empty {
                            continue;
                        }
                        let Some(ws) = self.detach_workspace(id) else {
                            continue;
                        };
                        ws
                    }
                    None => {
                        let mut ws = self.new_workspace();
                        ws.name = Some(entry.name.clone());
                        if let Some(kind) = entry.layout {
                            ws.layout = layout::make(kind, &self.params);
                        }
                        ws
                    }
                };
                let output = &mut self.outputs[o];
                let shown = output.workspaces.get(output.active).map(|w| w.id);
                let last = output.workspaces.len().saturating_sub(1);
                output.workspaces.insert(saved.index.unwrap_or(last).min(last), ws);
                output.active = shown
                    .and_then(|s| output.workspaces.iter().position(|w| w.id == s))
                    .unwrap_or(0);
                self.normalize_all();
            }
        }
    }

    /// Fixed workspaces: each output gets back the numbered workspaces
    /// without windows the previous metator had on it (the tags put those
    /// with windows), and one left with none the unnumbered stand-in it
    /// showed (shown again where it was below). As the outputs came, the
    /// numbered workspaces were dealt out again (the first output takes them
    /// all, each further one the lowest-numbered empty one that no output
    /// shows), which is not what the running metator had once an output had
    /// found none free and shown a stand-in: the running metator never takes
    /// a numbered workspace for such an output later (`fix_workspaces` deals
    /// to outputs without any), and a restart is invisible (I-R3). Nothing
    /// is tidied until every workspace is where it goes, so no output is
    /// left without one in between, to be dealt one again.
    fn place_numbered(&mut self, state: &Resume) {
        let mut moved = false;
        for out in &state.outputs {
            let Some(o) = self.outputs.iter().position(|x| x.key == out.key) else {
                continue;
            };
            for saved in &out.workspaces {
                let Some(ws) = saved
                    .at
                    .number
                    .filter(|&k| k <= self.fixed)
                    .and_then(|k| self.workspace_numbered(k))
                else {
                    continue;
                };
                let here = self.outputs[o].workspaces.iter().any(|w| w.id == ws);
                if here || self.workspace(ws).is_none_or(|w| !w.is_empty()) {
                    continue;
                }
                if let Some(taken) = self.take_workspace(ws) {
                    self.outputs[o].workspaces.push(taken);
                    moved = true;
                }
            }
        }
        if !moved {
            return;
        }
        for o in 0..self.outputs.len() {
            if self.outputs[o].workspaces.is_empty() {
                let made = self.new_workspace();
                self.outputs[o].workspaces.push(made);
                self.outputs[o].active = 0;
            }
        }
        self.normalize_all();
    }

    /// Shows the workspace at `at` of the output with key `key`, which the
    /// tags say was shown and empty: the empty one there (named, or the one
    /// at the end; not a named one when the state file says the shown one
    /// was `unnamed`), else an empty one made there, before the first
    /// workspace made again for a greater index.
    fn show_empty_restored(&mut self, key: &str, at: usize, unnamed: bool) {
        let Some(o) = self.outputs.iter().position(|x| x.key == key) else {
            return;
        };
        // A window's tag says that index has windows: those tags are newer.
        if self.restored.contains_key(&(key.to_owned(), at)) {
            return;
        }
        let restored = &self.restored;
        let output = &self.outputs[o];
        // Shown already as it should be: a shown window's tag said it (a
        // workspace with windows that is shown only because it came first,
        // its windows' tags saying they were not shown, is not).
        if output
            .active_workspace()
            .is_some_and(|w| !w.is_empty() && self.restored_shown.contains(&w.id))
        {
            return;
        }
        let w = if output
            .workspaces
            .get(at)
            .is_some_and(|w| w.is_empty() && !(unnamed && w.name.is_some()))
        {
            at
        } else {
            let last = output.workspaces.len().saturating_sub(1);
            let p = output.workspaces[..last]
                .iter()
                .position(|w| restored.iter().any(|((k, i), r)| *r == w.id && k == key && *i > at))
                .unwrap_or(last);
            let made = self.new_workspace();
            self.outputs[o].workspaces.insert(p, made);
            p
        };
        self.outputs[o].active = w;
        self.normalize_all();
    }

    /// A workspace of output `o` (or, by name, of any output) that a
    /// reference names.
    fn find_workspace(&self, o: usize, r: &WsRef, by_ident: &BTreeMap<String, WindowId>) -> Option<WorkspaceId> {
        // By number, with fixed workspaces.
        if let Some(n) = r.number
            && self.fixed > 0
            && let Some(ws) = self.workspace_numbered(n)
        {
            return Some(ws);
        }
        let output = &self.outputs[o];
        // By name, while the settings still name it; else as any other.
        if let Some(name) = &r.name
            && let Some(ws) = self
                .outputs
                .iter()
                .flat_map(|x| x.workspaces.iter())
                .find(|w| w.name.as_ref() == Some(name))
        {
            return Some(ws.id);
        }
        if let Some(id) = r.windows.iter().find_map(|i| by_ident.get(i)) {
            return self.windows.get(id).map(|w| w.workspace);
        }
        if r.shown {
            return output
                .workspaces
                .get(output.active)
                .filter(|w| w.is_disposable())
                .map(|w| w.id);
        }
        if r.last {
            return output.workspaces.last().filter(|w| w.is_disposable()).map(|w| w.id);
        }
        None
    }
}
