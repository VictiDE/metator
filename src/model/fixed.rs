//! Fixed workspaces (`[fixed_workspaces] count = N`), and the actions that
//! name a workspace or a window by its id (the socket's and the
//! compositor's: bars' `ext-workspace-v1` requests, taskbars' requests).
//!
//! # The fixed model
//!
//! With `N > 0` the desktop has exactly N workspaces, numbered 1 to N across
//! all outputs, as Hyprland numbers them: each workspace lives on one output
//! and keeps its number wherever it goes; empty ones stay. Each output's
//! list holds the workspaces living there, by number. An output that
//! appears takes the lowest-numbered empty workspace that no output shows
//! (moved from where it was; with none free, an unnumbered empty one
//! stands in, shown until the user switches: a numbered workspace that
//! becomes free later is not taken for it, decided 2026-12-03, and a
//! restart shows the stand-in again rather than dealing the numbered ones
//! out anew, `Model::place_numbered`; windows moved to the stand-in keep it
//! unnumbered, and a restart puts them on an unnumbered workspace of their
//! output again, never a numbered one, `Model::restore`); an output that
//! goes hands its workspaces to another output, which gives
//! them back when it returns (the same as dynamic workspaces). At start,
//! before any output, all N wait without one and the first output takes
//! them all.
//!
//! `focus-workspace K` shows workspace K where it lives and focuses that
//! output (Hyprland's default), whichever output had focus; with an output
//! named (`focus-workspace K OUTPUT`) the same, K being global. Moving a
//! window to workspace K moves it there, wherever K is. Reordering
//! workspaces (`move-workspace-*`, `move-workspace-to-index`) does nothing:
//! numbers are their order. Named workspaces (`[[workspaces]]`) name the
//! numbered ones in order (the first names workspace 1).
//!
//! A count lowered while running takes the numbers past it away: such
//! workspaces with windows stay, unnumbered, until they are empty; one
//! raised adds the missing ones on the primary output. `count = 0` takes
//! every number away: dynamic workspaces again.
//!
//! Numbers are given and taken back by [`super::workspace::Numbers`] only,
//! which gives one only while no workspace holds it: no number is ever on
//! two workspaces (I-W6), nor a name (I-W5).

use super::{Model, OutputId, Place, WindowId, Workspace, WorkspaceId};

impl Model {
    /// The number of fixed workspaces (0: dynamic workspaces).
    pub fn fixed_count(&self) -> usize {
        self.fixed
    }

    /// Fixed workspaces, N of them, or dynamic ones (0).
    pub fn set_fixed(&mut self, n: usize) {
        self.external = true;
        if n == self.fixed {
            return;
        }
        self.fixed = n;
        if n == 0 {
            let numbers = &mut self.numbers;
            for ws in self
                .outputs
                .iter_mut()
                .flat_map(|o| o.workspaces.iter_mut())
                .chain(self.homeless.iter_mut())
            {
                numbers.take(ws);
            }
            // The names of the settings again where they were made.
            for ws in self.workspaces_mut() {
                ws.name = None;
            }
            self.ensure_named();
        }
        self.normalize_all();
        if self.focus.is_none_or(|f| !self.is_visible(f)) {
            self.focus = None;
            self.focus_workspace_of_output(self.focused_output);
        }
    }

    /// The workspace numbered `n` (fixed workspaces), wherever it is.
    pub fn workspace_numbered(&self, n: usize) -> Option<WorkspaceId> {
        self.outputs
            .iter()
            .flat_map(|o| o.workspaces.iter())
            .chain(self.homeless.iter())
            .find(|w| w.number() == Some(n))
            .map(|w| w.id)
    }

    /// How a workspace at place `i` (from 0) of an output is counted for
    /// people and the socket: its number with fixed workspaces, else its
    /// place from 1.
    pub fn workspace_label(&self, ws: &Workspace, i: usize) -> usize {
        match (self.fixed, ws.number()) {
            (n, Some(k)) if n > 0 => k,
            _ => i + 1,
        }
    }

    /// The number a window's workspace is shown with (`workspace_label`),
    /// if the workspace is on an output (the switcher's cards).
    pub fn window_workspace_label(&self, id: super::WindowId) -> Option<usize> {
        let ws = self.windows.get(&id)?.workspace;
        self.outputs.iter().find_map(|o| {
            let i = o.workspaces.iter().position(|w| w.id == ws)?;
            Some(self.workspace_label(&o.workspaces[i], i))
        })
    }

    /// Restores the rules of fixed workspaces after anything moved them:
    /// numbers 1 to N each on one workspace, every output with at least one
    /// workspace, each output's list by number, the settings' names on the
    /// numbered ones. Called by `normalize_all`.
    pub(super) fn fix_workspaces(&mut self) {
        let n = self.fixed;
        if n == 0 {
            return;
        }
        let numbers = &mut self.numbers;
        for ws in self
            .outputs
            .iter_mut()
            .flat_map(|o| o.workspaces.iter_mut())
            .chain(self.homeless.iter_mut())
        {
            if ws.number().is_some_and(|k| k > n) {
                numbers.take(ws);
            }
        }
        // The numbers no workspace holds, wherever it is (`Numbers`).
        let mut missing = (1..=n).filter(|&k| !numbers.held(k)).collect::<Vec<_>>().into_iter();
        // Workspaces with windows, or shown, but no number take the free
        // numbers first (dynamic workspaces turned fixed keep their order
        // and what is shown), then new ones are made.
        for output in &mut self.outputs {
            let active = output.active;
            for (i, ws) in output.workspaces.iter_mut().enumerate() {
                if ws.number().is_none() && (!ws.windows.is_empty() || i == active) {
                    match missing.next() {
                        Some(k) => {
                            numbers.give(ws, k);
                        }
                        None => break,
                    }
                }
            }
        }
        for ws in &mut self.homeless {
            if ws.number().is_none() && !ws.windows.is_empty() {
                match missing.next() {
                    Some(k) => {
                        numbers.give(ws, k);
                    }
                    None => break,
                }
            }
        }
        let made: Vec<usize> = missing.collect();
        if !made.is_empty() {
            let home = self
                .primary
                .and_then(|p| self.outputs.iter().position(|o| o.id == p))
                .or((!self.outputs.is_empty()).then_some(0));
            for k in made {
                let mut ws = self.new_workspace();
                self.numbers.give(&mut ws, k);
                match home {
                    Some(o) => self.outputs[o].workspaces.push(ws),
                    None => self.homeless.push(ws),
                }
            }
        }
        // Every output shows one: an output without any takes the
        // lowest-numbered empty one that no output shows (Hyprland gives a
        // new monitor the lowest workspace not in use); with none, an
        // unnumbered empty one stands in (windows are never taken from
        // another output for it).
        for o in 0..self.outputs.len() {
            if !self.outputs[o].workspaces.is_empty() {
                continue;
            }
            let free = self
                .outputs
                .iter()
                .flat_map(|x| {
                    x.workspaces
                        .iter()
                        .enumerate()
                        .filter(move |(i, _)| *i != x.active)
                        .map(|(_, w)| w)
                })
                .chain(self.homeless.iter())
                .filter(|w| w.is_empty())
                .filter_map(|w| w.number().map(|k| (k, w.id)))
                .min();
            let ws = match free.and_then(|(_, id)| self.take_workspace(id)) {
                Some(ws) => ws,
                None => self.new_workspace(),
            };
            let output = &mut self.outputs[o];
            output.workspaces.push(ws);
            output.active = 0;
        }
        // The settings' names, in order, on the numbered ones.
        let names: Vec<String> = self.named.iter().map(|e| e.name.clone()).collect();
        for ws in self.workspaces_mut() {
            ws.name = ws.number().and_then(|k| names.get(k - 1).cloned());
        }
        // Numbers taken away above leave empty unnumbered ones to go.
        for output in &mut self.outputs {
            output.normalize_fixed();
        }
        self.homeless.retain(|w| !w.is_disposable());
        // Each list by number, the unnumbered last.
        for output in &mut self.outputs {
            let active = output.workspaces.get(output.active).map(|w| w.id);
            output
                .workspaces
                .sort_by_key(|w| (w.number().is_none(), w.number().unwrap_or(0)));
            output.active = active
                .and_then(|id| output.workspaces.iter().position(|w| w.id == id))
                .unwrap_or(0);
        }
        self.homeless
            .sort_by_key(|w| (w.number().is_none(), w.number().unwrap_or(0)));
    }

    /// Takes a workspace out of where it is, keeping its output's shown
    /// workspace (no normalizing: the caller puts it somewhere).
    pub(super) fn take_workspace(&mut self, id: WorkspaceId) -> Option<Workspace> {
        match self.locate(id)? {
            Place::Output(o, w) => {
                let output = &mut self.outputs[o];
                let shown = output.workspaces.get(output.active).map(|x| x.id);
                let ws = output.workspaces.remove(w);
                output.active = shown
                    .and_then(|s| output.workspaces.iter().position(|x| x.id == s))
                    .unwrap_or(0);
                if output.previous == Some(id) {
                    output.previous = None;
                }
                Some(ws)
            }
            Place::Homeless(h) => Some(self.homeless.remove(h)),
        }
    }

    /// `focus-workspace K` with fixed workspaces: workspace K shown where
    /// it lives, its output focused.
    pub(super) fn focus_workspace_fixed(&mut self, k: usize) {
        if let Some(ws) = self.workspace_numbered(k) {
            self.focus_workspace_id(ws);
        }
    }

    /// Shows a workspace on its output and focuses that output, with what
    /// had focus there (a bar's `activate`).
    pub(super) fn focus_workspace_id(&mut self, ws: WorkspaceId) {
        let Some(Place::Output(o, w)) = self.locate(ws) else {
            return;
        };
        let id = self.outputs[o].id;
        let shown = self.outputs[o].active == w;
        if shown && self.focused_output == Some(id) {
            return;
        }
        if !shown {
            self.outputs[o].active = w;
        }
        self.focused_output = Some(id);
        self.normalize_all();
        self.focus = None;
        self.focus_workspace_of_output(Some(id));
    }

    /// Moves a workspace to another output, where it is shown (a bar's
    /// `assign`); its windows' free geometry comes along. Not the empty
    /// workspace at the end of dynamic workspaces, nor an output's last.
    pub(super) fn move_workspace_id_to_output(&mut self, ws: WorkspaceId, to_id: OutputId) {
        let Some(Place::Output(o, w)) = self.locate(ws) else {
            return;
        };
        let Some(to) = self.outputs.iter().position(|x| x.id == to_id) else {
            return;
        };
        if o == to {
            return;
        }
        let source = &self.outputs[o];
        if source.workspaces[w].is_disposable() || (self.fixed > 0 && source.workspaces.len() < 2) {
            return;
        }
        self.cancel_grab();
        let (from_area, to_area) = (self.outputs[o].area, self.outputs[to].area);
        let Some(moved) = self.take_workspace(ws) else {
            return;
        };
        let windows = moved.windows.clone();
        self.carry_free(&windows, from_area, to_area);
        self.outputs[to].adopt(vec![moved]);
        let target = &mut self.outputs[to];
        target.active = target.workspaces.iter().position(|x| x.id == ws).unwrap_or(0);
        self.focused_output = Some(to_id);
        self.normalize_all();
        let keep = self.focus.filter(|f| windows.contains(f));
        match keep {
            Some(f) => self.set_focus(f),
            None => {
                self.focus = None;
                self.focus_workspace_of_output(Some(to_id));
            }
        }
    }

    /// Moves a window (by id) to a workspace (by id), wherever both are;
    /// with `follow` the workspace is shown and the window keeps (or
    /// takes) focus, else what is shown stays and, if it had focus, what
    /// had it before it there takes it.
    pub(super) fn move_window_to_workspace_id(&mut self, window: WindowId, to: WorkspaceId, follow: bool) {
        let Some(from) = self
            .windows
            .get(&window)
            .filter(|w| w.info.placed.is_none() && !w.sticky)
            .map(|w| w.workspace)
        else {
            return;
        };
        if self.locate(to).is_none() {
            return;
        }
        if from != to {
            if self.grab.as_ref().is_some_and(|g| g.window == window) {
                self.cancel_grab();
            }
            let other_output = self.output_of(from).map(|o| o.id) != self.output_of(to).map(|o| o.id);
            let refocus = self.focus == Some(window);
            self.move_window(window, to, None, other_output);
            if !follow {
                match self.focus {
                    // Focus stays, shown whole as the layout closed up.
                    Some(f) if !refocus && self.is_visible(f) => self.set_focus(f),
                    // It left: what had focus before it there takes it
                    // (or it, come to the shown workspace where nothing
                    // had focus).
                    _ => {
                        self.focus = None;
                        self.focus_workspace_of_output(self.focused_output);
                    }
                }
            }
        }
        if follow {
            if let Some(Place::Output(o, w)) = self.locate(to) {
                self.outputs[o].active = w;
                self.focused_output = Some(self.outputs[o].id);
                self.normalize_all();
            }
            self.bring(window);
        }
    }

    /// A restarted metator puts a window back on workspace `k` (its tag's
    /// number), which goes to output `o` (the tag's) if it lives
    /// elsewhere, and is shown there if the window's workspace was.
    pub(super) fn restore_numbered(&mut self, id: WindowId, o: usize, k: usize, shows: bool) {
        self.normalize_all();
        let Some(to) = self.workspace_numbered(k) else {
            return;
        };
        // The window first: a workspace with a window in it is not the one
        // an output left without any takes back.
        if self.windows.get(&id).is_some_and(|w| w.workspace != to) {
            self.move_window(id, to, None, false);
        }
        if !matches!(self.locate(to), Some(Place::Output(x, _)) if x == o)
            && let Some(ws) = self.take_workspace(to)
        {
            self.outputs[o].workspaces.push(ws);
            self.normalize_all();
        }
        if shows
            && let Some(Place::Output(x, w)) = self.locate(to)
            && !self
                .restored_shown
                .contains(&self.outputs[x].workspaces[self.outputs[x].active].id)
        {
            self.outputs[x].active = w;
            self.normalize_all();
        }
        if shows {
            self.restored_shown.insert(to);
        }
    }

    /// Shows workspace `ws` on output `o`, moving it there if it lives
    /// elsewhere (a restart puts back what an output showed).
    pub(super) fn bring_numbered(&mut self, ws: WorkspaceId, o: usize) {
        if !matches!(self.locate(ws), Some(Place::Output(x, _)) if x == o)
            && let Some(moved) = self.take_workspace(ws)
        {
            self.outputs[o].workspaces.push(moved);
        }
        if let Some(i) = self.outputs[o].workspaces.iter().position(|w| w.id == ws) {
            self.outputs[o].active = i;
        }
        self.normalize_all();
    }
}
