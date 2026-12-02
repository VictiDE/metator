//! Moving and resizing windows with the pointer.
//!
//! A grab starts from a pointer binding (Super + drag by default) on the
//! window under the pointer, or from a window's own move or resize request
//! (its client-side title bar). Both go through [`Model::start_grab`]. The
//! model asks the connection to start a pointer operation on the seat and,
//! where the window follows the pointer, to put its node in direct mode;
//! each update then reports the pointer's total motion, and the model says
//! where the node goes. Releasing every button ends the grab.
//!
//! - **Free windows** (stacking mode, floating): a move follows the pointer
//!   exactly (direct mode) and lands where it is dropped, on the output
//!   under the pointer. A resize moves the grabbed edges (chosen by where
//!   the window was grabbed: a third of the way in from an edge takes that
//!   edge, the middle takes the nearest corner), within the window's size
//!   hints; the edges that are not dragged stay put, also when the client
//!   rounds the size it commits. Dragging a maximized or snapped window
//!   out of its state restores its size under the pointer, once the
//!   pointer has moved [`UNSTICK`] px: a press, a plain click or a double
//!   click on its title bar leaves it as it is, and so does a drag that
//!   is cancelled (the state it came out of is given back). Dragged against
//!   an output's edge, a free window snaps to a half, a quarter or the
//!   whole usable area ([`crate::stack::snap`]; [`Grab::snap`] says where,
//!   and the drop hint shows it); away from the edges its edges stick to
//!   the usable area's and the other windows' when they come near (also
//!   while resizing).
//! - **Tiled windows** (scrolling columns): a move drags the window out of
//!   its slot; the layout keeps the slot meanwhile and computes where the
//!   window would go ([`Grab::hint`]: a new column between two, or a place
//!   in a column), on whichever output the pointer is over. On release the
//!   window moves there and flies into its new slot with the pointer's
//!   velocity. A resize changes the column's width (horizontal motion) and
//!   the window's share of the column's height (vertical motion).
//!
//! A workspace switched to while a window is moved (a key, a swipe, the
//! bar) takes the window along ([`Model::carry_grabbed`]): it stays under
//! the pointer, seen, and the drop lands it there.

use crate::geom::{IRect, PointF, Rect, Size};
use crate::layout::{Hint, Message};
use crate::stack::interact::{self, Edges};
use crate::stack::snap::{self, Zone};

use super::{Effect, Model, OutputId, Place, SeatId, WindowId, WorkspaceId};

/// What a pointer binding does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerAction {
    Move,
    Resize,
}

/// What a grab does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrabKind {
    Move,
    Resize(Edges),
}

/// Where a dragged tiled window would land.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DropHint {
    pub output: OutputId,
    pub workspace: WorkspaceId,
    /// The position in that workspace's layout and where to draw it.
    pub hint: Hint,
}

/// Where a dragged free window would snap if dropped now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapHint {
    pub output: OutputId,
    pub zone: Zone,
    /// The zone's rectangle on that output (the usable area for
    /// maximized).
    pub rect: IRect,
}

/// What the drop hint shows during a drag: where a tiled window lands, or
/// where a free one snaps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Preview {
    pub output: OutputId,
    pub rect: Rect,
    /// A whole area (a snap zone), not a bar between windows.
    pub area: bool,
}

/// A pointer operation in progress.
#[derive(Debug, Clone, PartialEq)]
pub struct Grab {
    pub seat: SeatId,
    pub window: WindowId,
    pub kind: GrabKind,
    /// The window is in the tiled layout.
    pub tiled: bool,
    /// The pointer at the start.
    pub pointer: PointF,
    /// The window's rectangle at the start.
    pub start: IRect,
    /// Where the node's top-left corner was when direct mode began.
    pub origin: PointF,
    /// The pointer's total motion since the start.
    pub delta: PointF,
    /// For a free resize: the size asked for.
    pub size: Size,
    /// For a tiled move: where the window would land.
    pub hint: Option<DropHint>,
    /// For a free move: the zone the window would snap to.
    pub snap: Option<SnapHint>,
    /// For a tiled resize: the column's width and the window's share of
    /// its height at the start.
    start_width: f64,
    start_height: f64,
    /// Take the position limen reports in `direct_started` as the origin
    /// (not when the grab put the window somewhere new itself).
    adopt_direct_start: bool,
    /// The node is in direct mode.
    direct: bool,
    /// The direct position must be sent again.
    dirty: bool,
    /// A maximized or snapped free window held for a move: it stays so
    /// until the pointer has moved [`UNSTICK`] px, then comes out with this
    /// size under the pointer. A click or a double click on its title bar
    /// never takes it out by accident.
    unstick: Option<Size>,
    /// What a window that came out of its maximized or snapped state had
    /// before: given back when the grab is cancelled (I-M4).
    held: Option<Held>,
}

/// A free window's state before a drag took it out of maximized or snapped.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Held {
    maximized: bool,
    snapped: Option<super::window::Snapped>,
    free: Option<IRect>,
}

/// How far the pointer moves, holding a maximized or snapped window, before
/// the window comes out of that state.
pub const UNSTICK: f64 = 4.0;

impl Grab {
    pub fn is_resize(&self) -> bool {
        matches!(self.kind, GrabKind::Resize(_))
    }

    pub(super) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// The pointer now.
    pub fn pointer_now(&self) -> PointF {
        PointF::new(self.pointer.x + self.delta.x, self.pointer.y + self.delta.y)
    }

    /// What the drop hint shows now, if anything.
    pub fn preview(&self) -> Option<Preview> {
        if let Some(drop) = self.hint.filter(|_| self.tiled && !self.is_resize()) {
            return Some(Preview {
                output: drop.output,
                rect: drop.hint.rect,
                area: matches!(drop.hint.insertion, crate::layout::Insertion::At(_)),
            });
        }
        self.snap.map(|s| Preview {
            output: s.output,
            rect: s.rect.to_rect(),
            area: true,
        })
    }
}

impl Model {
    pub(super) fn pointer_binding(&mut self, seat: SeatId, action: PointerAction) {
        let Some(at) = self.pointer else {
            return;
        };
        let Some(id) = self.window_at(at) else {
            return;
        };
        self.start_grab(seat, id, action, None);
    }

    /// Starts moving or resizing a window. `edges` are the edges a resize
    /// takes; without them they follow from where the pointer holds the
    /// window.
    pub(super) fn start_grab(&mut self, seat: SeatId, id: WindowId, action: PointerAction, edges: Option<Edges>) {
        if self.grab.is_some() || !self.is_visible(id) {
            return;
        }
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if window.fullscreen {
            return;
        }
        self.arrange();
        let free = self.uses_free(&self.windows[&id]);
        let Some(start) = self.shown_rect(id) else {
            return;
        };
        let pointer = self.pointer.unwrap_or_else(|| {
            let (x, y) = start.centre2();
            PointF::new(x as f64 / 2.0, y as f64 / 2.0)
        });
        let kind = match action {
            PointerAction::Move => GrabKind::Move,
            PointerAction::Resize => {
                let edges = edges
                    .filter(|e| !e.is_none())
                    .unwrap_or_else(|| interact::edges_at(start, pointer));
                GrabKind::Resize(edges)
            }
        };

        // A maximized free window leaves that state: dragged (once the
        // pointer has moved, see `unstick`), it takes its own size under the
        // pointer; resized, it starts from the area it covers. A snapped one
        // too, with the size it had before.
        let adopt_direct_start = true;
        let mut unstick = None;
        if free && let Some(snapped) = self.windows[&id].snapped {
            match kind {
                GrabKind::Move => unstick = Some(snapped.restore.size()),
                GrabKind::Resize(_) => self.windows.get_mut(&id).expect("checked").snapped = None,
            }
        }
        if free && self.windows[&id].maximized {
            let window = self.windows.get_mut(&id).expect("checked");
            match kind {
                GrabKind::Move => {
                    unstick = Some(window.free.map(|f| f.size()).or(window.size).unwrap_or(start.size()));
                }
                GrabKind::Resize(_) => {
                    window.maximized = false;
                    window.free = Some(start);
                }
            }
        }

        let tiled = !free;
        let (start_width, start_height) = {
            let ws = self
                .workspace(self.windows[&id].workspace)
                .expect("visible window has a workspace");
            (
                ws.layout.column_width(id).unwrap_or(0.0),
                ws.layout.window_height(id).unwrap_or(1.0),
            )
        };
        self.set_focus(id);
        self.effects.push(Effect::StartPointerOp(seat));
        let direct = matches!(kind, GrabKind::Move) || free;
        if direct {
            self.effects.push(Effect::BeginDirect(id));
        }
        self.grab = Some(Grab {
            seat,
            window: id,
            kind,
            tiled,
            pointer,
            start,
            origin: PointF::new(start.x.into(), start.y.into()),
            delta: PointF::default(),
            size: start.size(),
            hint: None,
            snap: None,
            start_width,
            start_height,
            adopt_direct_start,
            direct,
            dirty: !adopt_direct_start,
            unstick,
            held: None,
        });
    }

    /// A move or resize from a frame, pressed at `from` (global): like a
    /// window's own request, a pointer operation of limen's, which takes the
    /// pointer from the frame and measures the motion from the press.
    pub(super) fn frame_grab(&mut self, seat: SeatId, id: WindowId, from: PointF, edges: Option<Edges>) {
        let (action, edges) = match edges {
            None => (PointerAction::Move, None),
            Some(e) => (PointerAction::Resize, Some(e)),
        };
        if self.grab.is_none() {
            // The resize edges and the hint follow from the press.
            self.pointer = Some(from);
        }
        self.start_grab(seat, id, action, edges);
        if let Some(grab) = self.grab.as_mut().filter(|g| g.window == id && g.seat == seat) {
            grab.pointer = from;
        }
    }

    /// limen says where the operation's motion is measured from: the press
    /// that began the drag, which may lie before the pointer position the
    /// grab started with.
    pub(super) fn grab_started(&mut self, seat: SeatId, at: PointF) {
        if let Some(grab) = self.grab.as_mut().filter(|g| g.seat == seat) {
            grab.pointer = at;
        }
    }

    pub(super) fn direct_started(&mut self, id: WindowId, at: PointF) {
        if let Some(grab) = &mut self.grab
            && grab.window == id
            && grab.adopt_direct_start
        {
            grab.origin = at;
            grab.dirty = true;
        }
    }

    pub(super) fn grab_motion(&mut self, seat: SeatId, delta: PointF) {
        let Some(grab) = self.grab.as_mut().filter(|g| g.seat == seat) else {
            return;
        };
        grab.delta = delta;
        grab.dirty = true;
        let grab = grab.clone();
        let id = grab.window;
        match (grab.kind, grab.tiled) {
            (GrabKind::Move, true) => {
                let hint = self.drop_hint(id, grab.pointer_now());
                self.grab.as_mut().expect("grab exists").hint = hint;
            }
            (GrabKind::Move, false) => {
                if let Some(size) = grab.unstick {
                    if delta.x.hypot(delta.y) < UNSTICK {
                        return;
                    }
                    // Far enough: out of the maximized or snapped state,
                    // its own size under the pointer where it was pressed.
                    let start = interact::unmaximized(grab.start, size, grab.pointer);
                    let held = self.windows.get(&id).map(|w| Held {
                        maximized: w.maximized,
                        snapped: w.snapped,
                        free: w.free,
                    });
                    if let Some(window) = self.windows.get_mut(&id) {
                        window.maximized = false;
                        window.snapped = None;
                        window.free = Some(start);
                    }
                    let g = self.grab.as_mut().expect("grab exists");
                    g.unstick = None;
                    g.held = held;
                    g.start = start;
                    g.origin = PointF::new(start.x.into(), start.y.into());
                    g.adopt_direct_start = false;
                }
                let snap = self.snap_hint(grab.pointer_now());
                self.grab.as_mut().expect("grab exists").snap = snap;
            }
            (GrabKind::Resize(edges), false) => {
                let info = self.windows[&id].info.clone();
                let within = self.area_of(self.windows[&id].workspace);
                let mut size = interact::resized(grab.start, edges, delta, |s| info.clamp_within(s, within));
                // Dragged edges stick to the edges near them.
                if let Some(area) = self.area_of(self.windows[&id].workspace) {
                    let at = interact::anchored(grab.origin, grab.start.size(), edges, size);
                    let rect = IRect::new(at.x.round() as i32, at.y.round() as i32, size.w, size.h);
                    let stuck = snap::magnet_resize(rect, edges, area, &self.magnet_others(id), self.snap.magnet);
                    // Never below the minimum, as without a magnet.
                    let s = info.clamp_within(stuck.size(), Some(area));
                    size = Size::new(s.w.max(interact::MIN_SIZE.w), s.h.max(interact::MIN_SIZE.h));
                }
                self.grab.as_mut().expect("grab exists").size = size;
            }
            (GrabKind::Resize(edges), true) => {
                let ws_id = self.windows[&id].workspace;
                let Some(area) = self.area_of(ws_id) else {
                    return;
                };
                let sign = |neg: bool, pos: bool| {
                    if pos {
                        1.0
                    } else if neg {
                        -1.0
                    } else {
                        0.0
                    }
                };
                let sx = sign(edges.left, edges.right);
                let sy = sign(edges.top, edges.bottom);
                let ws = self.workspace_mut(ws_id).expect("window's workspace exists");
                // The messages act on the active window; the view keeps
                // following the one that is active (focused) meanwhile.
                let active = ws.layout.active();
                ws.layout.set_active(id);
                if sx != 0.0 {
                    let width = grab.start_width + sx * delta.x / f64::from(area.w.max(1));
                    ws.layout.message(Message::SetColumnWidth(width));
                }
                if sy != 0.0 {
                    let height = grab.start_height + sy * delta.y / f64::from(area.h.max(1));
                    ws.layout.message(Message::SetWindowHeight(height));
                }
                if let Some(active) = active {
                    ws.layout.set_active(active);
                }
            }
        }
    }

    /// The zone a free window dragged with the pointer at `at` snaps to.
    fn snap_hint(&self, at: PointF) -> Option<SnapHint> {
        let output = &self.outputs[self.output_at(at)?];
        let zone = snap::zone_at(output.geometry, output.area, at, &self.snap)?;
        Some(SnapHint {
            output: output.id,
            zone,
            rect: zone.rect(output.area),
        })
    }

    /// Where a free window moved to `at` (its top-left corner) is put: its
    /// edges stuck to the edges near them.
    fn magnet_at(&self, id: WindowId, at: PointF, size: Size) -> PointF {
        let Some(area) = self
            .windows
            .get(&id)
            .and_then(|w| self.output_of(w.workspace))
            .map(|o| o.area)
        else {
            return at;
        };
        let rect = IRect::new(at.x.round() as i32, at.y.round() as i32, size.w, size.h);
        let stuck = snap::magnet_move(rect, area, &self.magnet_others(id), self.snap.magnet);
        if stuck == rect {
            at
        } else {
            PointF::new(stuck.x.into(), stuck.y.into())
        }
    }

    /// Where a dragged tiled window would land with the pointer at `at`.
    fn drop_hint(&self, id: WindowId, at: PointF) -> Option<DropHint> {
        let output = &self.outputs[self.output_at(at)?];
        let ws = output.active_workspace()?;
        let hint = ws.layout.hint(id, output.area.to_rect(), ws.scroll, at)?;
        Some(DropHint {
            output: output.id,
            workspace: ws.id,
            hint,
        })
    }

    pub(super) fn grab_release(&mut self, seat: SeatId, velocity: PointF) {
        let Some(grab) = self.grab.take_if(|g| g.seat == seat) else {
            return;
        };
        let id = grab.window;
        let still = PointF::default();
        match (grab.kind, grab.tiled) {
            // Never moved far enough: still maximized or snapped, where it was.
            (GrabKind::Move, false) if grab.unstick.is_some() => {
                self.effects.push(Effect::EndDirect(id, still));
            }
            (GrabKind::Move, false) => {
                let at = PointF::new(grab.origin.x + grab.delta.x, grab.origin.y + grab.delta.y);
                let size = self
                    .windows
                    .get(&id)
                    .and_then(|w| w.free)
                    .map(|f| f.size())
                    .unwrap_or(grab.start.size());
                let at = if grab.snap.is_some() {
                    at
                } else {
                    self.magnet_at(id, at, size)
                };
                if let Some(window) = self.windows.get_mut(&id) {
                    let dropped = IRect::new(at.x.round() as i32, at.y.round() as i32, size.w, size.h);
                    window.free = Some(dropped);
                    // Against an edge: snapped there, or maximized at the
                    // top (where it was dropped is what it comes back to).
                    match grab.snap {
                        Some(SnapHint {
                            zone: Zone::Maximize, ..
                        }) => window.maximized = true,
                        Some(snap) => {
                            window.free = Some(snap.rect);
                            window.snapped = Some(super::window::Snapped {
                                zone: snap.zone,
                                restore: IRect::from_parts(grab.start.origin(), size),
                            });
                        }
                        None => {}
                    }
                }
                // Dropped on another output: the window moves to its shown
                // workspace, where it lies now.
                if let Some(o) = self.output_at(grab.pointer_now()) {
                    let to = &self.outputs[o];
                    let to_ws = to.workspaces[to.active].id;
                    if self.windows.get(&id).is_some_and(|w| w.workspace != to_ws) {
                        self.move_window(id, to_ws, None, false);
                    }
                }
                // Focused where it lands (it was when it was taken; a
                // workspace shown meanwhile may have put the focus
                // elsewhere).
                if self.is_visible(id) {
                    self.set_focus(id);
                }
                self.effects.push(Effect::EndDirect(id, still));
            }
            (GrabKind::Resize(edges), false) => {
                // At the size asked for last; the commit that follows sets
                // the size the window really took.
                let window = self.windows.get_mut(&id).expect("grabbed window exists");
                let at = interact::anchored(grab.origin, grab.start.size(), edges, grab.size);
                window.free = Some(IRect::new(
                    at.x.round() as i32,
                    at.y.round() as i32,
                    grab.size.w,
                    grab.size.h,
                ));
                self.effects.push(Effect::EndDirect(id, still));
            }
            (GrabKind::Move, true) => {
                // Where it lands now: the workspace shown under the pointer
                // may have changed since the last motion.
                let hint = grab.hint.and_then(|_| self.drop_hint(id, grab.pointer_now()));
                if let Some(drop) = hint {
                    let from = self.windows[&id].workspace;
                    if from == drop.workspace {
                        let ws = self.workspace_mut(from).expect("window's workspace exists");
                        ws.layout.remove(id);
                        ws.layout.insert_at(id, drop.hint.insertion);
                    } else {
                        self.move_window(id, drop.workspace, Some(drop.hint.insertion), true);
                    }
                    self.set_focus(id);
                }
                self.effects.push(Effect::EndDirect(id, velocity));
            }
            (GrabKind::Resize(_), true) => {}
        }
        self.effects.push(Effect::EndPointerOp(seat));
    }

    /// Ends a grab early (the window changed mode or place), leaving the
    /// window where its target is. A move that took a maximized or snapped
    /// window out of that state gives it back (a cancelled drag leaves it
    /// as it was, I-M4).
    pub(super) fn cancel_grab(&mut self) {
        if let Some(grab) = self.grab.take() {
            if let Some(held) = grab.held
                && let Some(window) = self.windows.get_mut(&grab.window)
            {
                window.maximized = held.maximized;
                window.snapped = held.snapped;
                window.free = held.free;
            }
            if grab.direct {
                self.effects.push(Effect::EndDirect(grab.window, PointF::default()));
            }
            self.effects.push(Effect::EndPointerOp(grab.seat));
        }
    }

    /// A window being moved goes along to the workspace its output shows
    /// now, when another was shown during the drag (a key, a swipe, the
    /// bar, a window chosen there): it stays under the pointer, seen there,
    /// and the drop lands it on that workspace (and focuses it). The focus
    /// stays where showing the workspace put it meanwhile; on a workspace
    /// with nothing to focus, it is the window's.
    pub(super) fn carry_grabbed(&mut self) {
        let Some(id) = self.grab.as_ref().filter(|g| !g.is_resize()).map(|g| g.window) else {
            return;
        };
        let Some(window) = self.windows.get(&id).filter(|w| !w.minimized) else {
            return;
        };
        let Some(Place::Output(o, w)) = self.locate(window.workspace) else {
            return;
        };
        let output = &self.outputs[o];
        if output.active == w {
            return;
        }
        let to = output.workspaces[output.active].id;
        self.move_window(id, to, None, false);
        // A focused window on all workspaces is shown too: it is carried to
        // its output's shown workspace right after (`settle_sticky`). A
        // modal dialog of a window `focus-window` showed is one: taken for
        // nothing focused, it lost the focus to the dragged window (I-F7).
        match self.focus.filter(|&f| self.is_visible(f) || self.is_carried(f)) {
            // A modal dialog that came along takes the focus from its
            // parent (I-F4).
            Some(f) if self.modal_dialog(f).is_some() => self.set_focus(f),
            // It joined the layout as its active window: the focused one
            // stays that (the view follows it).
            Some(f) => {
                if self.windows.get(&f).is_some_and(|w| w.workspace == to)
                    && let Some(ws) = self.workspace_mut(to)
                {
                    ws.layout.set_active(f);
                }
            }
            None => self.set_focus(id),
        }
    }

    /// The direct position of a grabbed window, once per update when it
    /// changed.
    pub(super) fn grab_effects(&mut self) {
        let Some(grab) = self
            .grab
            .as_mut()
            .filter(|g| g.direct && g.dirty && g.unstick.is_none())
        else {
            return;
        };
        grab.dirty = false;
        let grab = grab.clone();
        let at = match grab.kind {
            GrabKind::Move => {
                let at = PointF::new(grab.origin.x + grab.delta.x, grab.origin.y + grab.delta.y);
                if grab.tiled || grab.snap.is_some() {
                    at
                } else {
                    let (id, size) = (grab.window, grab.start.size());
                    let size = self.windows.get(&id).and_then(|w| w.free).map_or(size, |f| f.size());
                    self.magnet_at(id, at, size)
                }
            }
            GrabKind::Resize(edges) => {
                let committed = self
                    .windows
                    .get(&grab.window)
                    .and_then(|w| w.size)
                    .unwrap_or(grab.start.size());
                interact::anchored(grab.origin, grab.start.size(), edges, committed)
            }
        };
        let id = grab.window;
        self.effects.push(Effect::DirectPosition(id, at));
    }
}
