//! The strip's, the outputs' and the floating windows' commands that come
//! from niri's verbs (`docs/architecture.md`, "Actions of the strip"): a
//! flick that comes to rest on a snap point, focus and moves to the ends of
//! the strip, across its edges to the next output or workspace, between
//! floating and tiled windows, outputs above, below, next and previous, and
//! workspaces moved within their output.
//!
//! Each does what it says on the scrolling columns; in the list layouts it
//! does the nearest thing (the first or last window for the first or last
//! column), and what only a strip has (centring, the free width) does
//! nothing there, nor in stacking mode, as the other layout messages.

use crate::layout::{Direction, Horizontal, Message};

use super::{Command, Model, OutputId, OutputSide, Place, Vertical, WindowId, WorkspaceId};

impl Model {
    /// A swipe across the focused output's strip ended ([`Command::FlickStrip`]).
    pub(super) fn flick_strip(&mut self, moved: f64, projected: f64) {
        let Some(view) = self.strip_view() else {
            return;
        };
        if !(moved.is_finite() && projected.is_finite()) {
            return;
        }
        let Some(o) = self.focused_output_index() else {
            return;
        };
        let area = self.outputs[o].area.to_rect();
        let (at, to) = (view.scroll - moved, view.scroll - projected);
        let Some(ws) = self.workspace(view.workspace) else {
            return;
        };
        let Some((scroll, shown)) = ws.layout.flick(area, view.scroll, at, to) else {
            return;
        };
        // In the column that comes to rest: the window that had focus there
        // last.
        let column = ws.layout.group(shown);
        let pick = match self.focus {
            Some(f) if column.contains(&f) => f,
            _ => ws
                .history
                .iter()
                .rev()
                .copied()
                .find(|w| column.contains(w))
                .unwrap_or(shown),
        };
        if let Some(ws) = self.workspace_mut(view.workspace) {
            ws.scroll = scroll;
        }
        if self.focus != Some(pick) {
            self.choose(pick);
        }
        // The view is where the flick put it: nothing to go back to, and no
        // centring for where focus came from.
        if let Some(ws) = self.workspace_mut(view.workspace) {
            ws.layout.scrolled(scroll);
        }
    }

    pub(super) fn strip_command(&mut self, command: Command) {
        match command {
            Command::FocusColumnEnd(last) => {
                let heads = self.column_heads();
                let pick = if last { heads.last() } else { heads.first() };
                self.focus_tiled(pick.copied());
            }
            Command::FocusColumn(n) => {
                let pick = n.checked_sub(1).and_then(|i| self.column_heads().get(i).copied());
                self.focus_tiled(pick);
            }
            Command::FocusWrap(side) => {
                if !self.focus_is_tiled() {
                    return self.focus_direction(side.direction());
                }
                match self.neighbour_of_focus(side.direction()) {
                    Some(next) => self.choose(next),
                    None => {
                        let heads = self.column_heads();
                        let pick = match side {
                            Horizontal::Right => heads.first(),
                            Horizontal::Left => heads.last(),
                        };
                        self.focus_tiled(pick.copied());
                    }
                }
            }
            Command::FocusOrOutput(direction) => match self.neighbour_of_focus(direction) {
                Some(next) => self.choose(next),
                None => {
                    let side = match direction {
                        Direction::Left => OutputSide::Left,
                        Direction::Right => OutputSide::Right,
                        Direction::Up => OutputSide::Up,
                        Direction::Down => OutputSide::Down,
                    };
                    self.focus_output_to(side);
                }
            },
            Command::FocusOrWorkspace(vertical) => {
                let direction = match vertical {
                    Vertical::Up => Direction::Up,
                    Vertical::Down => Direction::Down,
                };
                match self.neighbour_of_focus(direction) {
                    Some(next) => self.choose(next),
                    None => self.switch_workspace(vertical),
                }
            }
            Command::FocusEither(first, then) => {
                if let Some(next) = self.neighbour_of_focus(first).or_else(|| self.neighbour_of_focus(then)) {
                    self.choose(next);
                }
            }
            Command::FocusRound(vertical) => {
                let direction = match vertical {
                    Vertical::Up => Direction::Up,
                    Vertical::Down => Direction::Down,
                };
                match self.neighbour_of_focus(direction) {
                    Some(next) => self.choose(next),
                    // Round to the other end of the column.
                    None => self.focus_column_edge(vertical == Vertical::Up),
                }
            }
            Command::FocusColumnEdge(bottom) => self.focus_column_edge(bottom),
            Command::FocusFloating => self.focus_floating(),
            Command::FocusTiling => self.focus_tiling(),
            Command::SwitchFocusFloatingTiling => {
                let floating = self
                    .focus
                    .and_then(|f| self.windows.get(&f))
                    .is_some_and(|w| w.floating);
                if floating {
                    self.focus_tiling();
                } else {
                    self.focus_floating();
                }
            }
            Command::FocusWindowPrevious => {
                let Some(focus) = self.focus else {
                    return;
                };
                let Some(ws) = self.workspace(self.windows[&focus].workspace) else {
                    return;
                };
                let previous = ws
                    .history
                    .iter()
                    .rev()
                    .copied()
                    .find(|&w| w != focus && self.windows.get(&w).is_some_and(|x| !x.minimized));
                if let Some(previous) = previous {
                    self.choose(previous);
                }
            }
            Command::SetFloating(on) => {
                let Some(focus) = self.focus else {
                    return;
                };
                if self.windows[&focus].floating != on {
                    self.toggle_floating();
                }
            }
            Command::MoveWindowOrToWorkspace(vertical) => {
                let direction = match vertical {
                    Vertical::Up => Direction::Up,
                    Vertical::Down => Direction::Down,
                };
                if !self.layout_message_changed(Message::Swap(direction)) {
                    self.move_window_to_workspace(vertical);
                }
            }
            Command::MoveColumnOrToOutput(side) => {
                if !self.layout_message_changed(Message::MoveColumn(side)) {
                    self.command(Command::MoveColumnToOutput(side));
                }
            }
            Command::FocusOutputTo(side) => self.focus_output_to(side),
            Command::MoveWindowToOutputTo(side) => {
                if let Some(to) = self.output_of_focus().and_then(|o| self.output_to(o, side)) {
                    self.move_window_to_output_id_focused(to);
                }
            }
            Command::MoveColumnToOutputTo(side) => {
                let Some(focus) = self.focus else {
                    return;
                };
                if let Some(to) = self.output_of_focus().and_then(|o| self.output_to(o, side)) {
                    self.move_column_to_output_id(focus, to);
                }
            }
            Command::MoveWorkspaceToOutputTo(side) => {
                let Some(o) = self.focused_output_index() else {
                    return;
                };
                if let Some(to) = self.output_to(self.outputs[o].id, side) {
                    self.move_workspace_to_output_id(to);
                }
            }
            Command::MoveWindowToOutputId(to) => self.move_window_to_output_id_focused(to),
            Command::MoveColumnToOutputId(to) => {
                if let Some(focus) = self.focus
                    && self.output_of_focus() != Some(to)
                {
                    self.move_column_to_output_id(focus, to);
                }
            }
            Command::MoveWorkspaceToOutputId(to) => self.move_workspace_to_output_id(to),
            Command::MoveWorkspace(vertical) => {
                let Some(o) = self.focused_output_index() else {
                    return;
                };
                let a = self.outputs[o].active;
                let to = match vertical {
                    Vertical::Up => a.checked_sub(1),
                    Vertical::Down => Some(a + 1),
                };
                if let Some(to) = to {
                    self.move_workspace_within(o, to);
                }
            }
            Command::MoveWorkspaceToIndex(n) => {
                if let (Some(o), Some(to)) = (self.focused_output_index(), n.checked_sub(1)) {
                    self.move_workspace_within(o, to);
                }
            }
            Command::MoveToWorkspace {
                output,
                workspace,
                column,
            } => self.move_to_workspace(output, workspace, column),
            Command::ResizeWindowHeight(delta) => {
                let Some(focus) = self.focus else {
                    return;
                };
                let Some(ws) = self.workspace(self.windows[&focus].workspace) else {
                    return;
                };
                if let Some(share) = ws.layout.window_height(focus)
                    && delta.is_finite()
                {
                    self.layout_message(Message::SetWindowHeight(share + delta));
                }
            }
            _ => {}
        }
    }

    /// A layout message for the focused tiled window, as `layout_message`;
    /// whether it changed anything (false outside tiling mode or for a
    /// floating window).
    fn layout_message_changed(&mut self, message: Message) -> bool {
        let Some(focus) = self.focus else {
            return false;
        };
        if !self.focus_is_tiled() {
            return false;
        }
        let ws = self.windows[&focus].workspace;
        match self.workspace_mut(ws) {
            Some(ws) => {
                ws.layout.set_active(focus);
                ws.layout.message(message)
            }
            None => false,
        }
    }

    /// Whether the focused window is a tiled one (scrolling or tiling mode).
    fn focus_is_tiled(&self) -> bool {
        self.mode.tiled()
            && self
                .focus
                .and_then(|f| self.windows.get(&f))
                .is_some_and(|w| !w.floating && !w.minimized)
    }

    /// The workspace the strip's commands act on in scrolling and tiling
    /// mode: the
    /// focused window's, else the focused output's shown one.
    fn tiling_workspace(&self) -> Option<WorkspaceId> {
        self.mode.tiled().then(|| self.command_workspace()).flatten()
    }

    /// The window each column of that workspace's layout shows (its active
    /// row), in order; for list layouts every window.
    fn column_heads(&self) -> Vec<WindowId> {
        let Some(ws) = self.tiling_workspace().and_then(|id| self.workspace(id)) else {
            return Vec::new();
        };
        let mut heads: Vec<(usize, WindowId)> = ws
            .layout
            .windows()
            .into_iter()
            .filter_map(|w| ws.layout.placed(w).map(|p| (p, w)))
            .filter(|(p, _)| p.column_active)
            .map(|(p, w)| (p.column, w))
            .collect();
        heads.sort_by_key(|(c, _)| *c);
        heads.dedup_by_key(|(c, _)| *c);
        heads.into_iter().map(|(_, w)| w).collect()
    }

    /// Focuses a tiled window of the shown workspace, if there is one.
    fn focus_tiled(&mut self, window: Option<WindowId>) {
        if let Some(w) = window
            && self.is_visible(w)
        {
            self.choose(w);
        }
    }

    /// The top (or bottom) window of the focused window's column.
    fn focus_column_edge(&mut self, bottom: bool) {
        if !self.focus_is_tiled() {
            return;
        }
        let Some(focus) = self.focus else {
            return;
        };
        let Some(ws) = self.workspace(self.windows[&focus].workspace) else {
            return;
        };
        let column = ws.layout.group(focus);
        let pick = if bottom { column.last() } else { column.first() };
        if let Some(&pick) = pick
            && pick != focus
        {
            self.choose(pick);
        }
    }

    /// Scrolling and tiling mode: the topmost floating window of the focused output's
    /// shown workspace takes focus.
    fn focus_floating(&mut self) {
        if !self.mode.tiled() {
            return;
        }
        let Some(o) = self.focused_output_index() else {
            return;
        };
        let Some(ws) = self.outputs[o].active_workspace() else {
            return;
        };
        let top = self
            .stack
            .iter()
            .rev()
            .copied()
            .find(|w| ws.windows.contains(w) && self.windows.get(w).is_some_and(|x| x.floating && !x.minimized));
        if let Some(top) = top
            && self.focus != Some(top)
        {
            self.choose(top);
        }
    }

    /// Scrolling and tiling mode: the layout's active window of the focused output's shown
    /// workspace (the tiled window that had focus last) takes focus.
    fn focus_tiling(&mut self) {
        if !self.mode.tiled() {
            return;
        }
        let Some(o) = self.focused_output_index() else {
            return;
        };
        let active = self.outputs[o].active_workspace().and_then(|ws| ws.layout.active());
        if let Some(active) = active
            && self.focus != Some(active)
        {
            self.focus_tiled(Some(active));
        }
    }

    /// The output of the focused window, else the focused output.
    fn output_of_focus(&self) -> Option<OutputId> {
        self.focus
            .and_then(|f| self.windows.get(&f))
            .and_then(|w| self.output_of(w.workspace))
            .map(|o| o.id)
            .or(self.focused_output)
    }

    /// The output on `side` of `of`: beside it (by left edges), above or
    /// below it (by top edges), or the next or previous one in the order of
    /// their places, round.
    pub(super) fn output_to(&self, of: OutputId, side: OutputSide) -> Option<OutputId> {
        let me = self.outputs.iter().find(|o| o.id == of)?;
        match side {
            OutputSide::Left => self.output_beside(of, Horizontal::Left),
            OutputSide::Right => self.output_beside(of, Horizontal::Right),
            OutputSide::Up => self
                .outputs
                .iter()
                .filter(|o| o.area.y < me.area.y)
                .max_by_key(|o| (o.area.y, std::cmp::Reverse(o.id)))
                .map(|o| o.id),
            OutputSide::Down => self
                .outputs
                .iter()
                .filter(|o| o.area.y > me.area.y)
                .min_by_key(|o| (o.area.y, o.id))
                .map(|o| o.id),
            OutputSide::Next | OutputSide::Previous => {
                let mut order: Vec<_> = self.outputs.iter().map(|o| (o.area.x, o.area.y, o.id)).collect();
                order.sort();
                let n = order.len();
                if n < 2 {
                    return None;
                }
                let i = order.iter().position(|o| o.2 == of)?;
                let j = if side == OutputSide::Next {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                };
                Some(order[j].2)
            }
        }
    }

    fn focus_output_to(&mut self, side: OutputSide) {
        if let Some(to) = self.focused_output.and_then(|f| self.output_to(f, side)) {
            self.focus_output_id(to);
        }
    }

    /// Moves the focused window to the shown workspace of an output; focus
    /// follows.
    fn move_window_to_output_id_focused(&mut self, to: OutputId) {
        let Some(focus) = self.focus else {
            return;
        };
        if self.output_of_focus() == Some(to) {
            return;
        }
        self.move_window_to_output_id(focus, to);
        self.set_focus(focus);
    }

    /// Moves the shown workspace of output `o` to place `to` of its list:
    /// never the empty one at the end, nor past it.
    fn move_workspace_within(&mut self, o: usize, to: usize) {
        // Fixed workspaces: their numbers are their order.
        if self.fixed > 0 {
            return;
        }
        let output = &mut self.outputs[o];
        let a = output.active;
        let n = output.workspaces.len();
        if output.workspaces.get(a).is_none_or(|w| w.is_disposable()) {
            return;
        }
        // The empty one at the end stays the last.
        let last = if output.workspaces.last().is_some_and(|w| w.is_disposable()) {
            n.saturating_sub(2)
        } else {
            n.saturating_sub(1)
        };
        let to = to.min(last);
        if to == a {
            return;
        }
        let ws = output.workspaces.remove(a);
        output.workspaces.insert(to, ws);
        output.active = to;
        self.normalize_all();
    }

    /// Moves the focused window (or its column) to workspace `n` (from 1)
    /// of an output, shows it there and keeps focus on it.
    fn move_to_workspace(&mut self, output: Option<OutputId>, n: usize, column: bool) {
        let Some(focus) = self.focus else {
            return;
        };
        let Some(output) = output.or_else(|| self.output_of_focus()) else {
            return;
        };
        let Some(o) = self.outputs.iter().position(|x| x.id == output) else {
            return;
        };
        let list = &self.outputs[o].workspaces;
        // Fixed workspaces: N is the workspace numbered N, wherever it is.
        let to = if self.fixed > 0 {
            let Some(to) = self.workspace_numbered(n) else {
                return;
            };
            to
        } else {
            list[n.max(1).min(list.len()) - 1].id
        };
        let other_output = self.output_of(to).map(|x| x.id) != Some(output);
        if self.windows[&focus].workspace == to {
            return;
        }
        if self.grab.is_some() {
            self.cancel_grab();
        }
        if column {
            if !self.move_column(focus, to) {
                return;
            }
        } else {
            self.move_window(focus, to, None, true);
        }
        if let Some(Place::Output(o, w)) = self.locate(to) {
            self.outputs[o].active = w;
            if other_output {
                self.focused_output = Some(self.outputs[o].id);
            }
        }
        self.normalize_all();
        self.set_focus(focus);
    }
}
