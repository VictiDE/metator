//! The overview on screen (its geometry is [`super::zoom`]'s): every
//! workspace of each output zoomed out, one below the other, over the
//! wallpaper.
//!
//! - **The windows themselves are zoomed**, not pictures of them: each
//!   shown window's node gets the place and the scale its workspace's tile
//!   gives it (`chrome_prepare`, through [`Wm::zoom_prepare`]), and limen
//!   moves it there with the window spring. Nothing is captured or read
//!   back; what a window shows (a `secret` one, a protected prompt) is what
//!   it shows on the desktop. The windows of the workspaces an output does
//!   not show are shown for the overview: first put where a workspace
//!   switch would slide them from (an output's height above or below, at
//!   once), then zoomed with the others. Closing, they go back there and
//!   are hidden once the spring has brought them out of sight.
//! - **Three kinds of shell surfaces per output**, one scene
//!   (`wm/zoom/zoom.scn`, `zoom.layer`): the backdrop at the bottom of the
//!   stack (the wallpaper, which limen draws below every node, frosted and
//!   dimmed by its glass), a tile per workspace above it (the panel the
//!   workspace's windows sit on, its name, the focus ring), scaled with
//!   the windows by its node, and the overlay at the top, which takes the
//!   pointer and the keyboard and draws where a dragged window would go.
//!   The bar (a top layer) stays above them all, at its size, and usable.
//! - **Closed, nothing of it exists**: no surface, no scene, no work in an
//!   update.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use limen_protocols::window_management::client::limen_layer_v1::Layer;
use limen_protocols::window_management::client::limen_node_v1::{ConfineArea, Property};
use wayland_client::QueueHandle;

use super::stage::{Kind, Value};
use super::zoom::{self, Drop, Hit, Outcome, Place, Shown, Step, Tile};
use super::{Shell, changed, hold, keys::Key};
use crate::conn::{GroupKey, Pending, Wm};
use crate::geom::{IRect, Point, PointF, Rect};
use crate::model::{Command, Input, OutputId, Targets, Vertical, WindowId};
use crate::motion;

/// How long the overview's surfaces fade with reduced motion.
const FADE: Duration = Duration::from_millis(200);
/// The longest a closing overview keeps the other workspaces shown.
const CLOSING_AT_MOST: Duration = Duration::from_secs(3);
/// How far into a tile the band between two workspaces reaches, in
/// logical pixels on screen.
const GAP_SLACK: f64 = 10.0;
/// The overview's name for assistive technologies.
const ZOOM_NAME: &str = "Overview";

/// One of the overview's surfaces, and whether it was placed once (the
/// first update puts it where the windows start from, at once; the next
/// ones give it its spring and its target).
pub(crate) struct ZoomShell {
    shell: Shell,
    armed: bool,
    /// The size it was made at.
    size: (i32, i32),
}

/// The most windows a screen reader is told of on an output (the zones
/// `win.N` of `wm/zoom/zoom.scn`).
const SPOKEN_WINDOWS: usize = 32;

/// An output's surfaces.
#[derive(Default)]
pub(crate) struct ZoomShells {
    backdrop: Option<ZoomShell>,
    /// One per workspace, by index.
    tiles: Vec<Option<ZoomShell>>,
    overlay: Option<ZoomShell>,
}

/// Everything the overview keeps between updates.
#[derive(Default)]
pub(crate) struct ZoomState {
    pub(crate) zoom: zoom::Zoom,
    /// Closing: the other workspaces' windows stay shown until then.
    closing: Option<Instant>,
    shells: BTreeMap<OutputId, ZoomShells>,
    /// The overlay that holds the keyboard.
    focused: Option<OutputId>,
    pub(crate) hold: hold::KeyHold,
    /// What the targets of the last update laid out: windows top first,
    /// tiles of every output in order, at the progress the targets go to.
    shown: Vec<Shown>,
    tiles: Vec<Tile>,
    /// Each output's workspace in the middle (its shown one).
    centres: BTreeMap<OutputId, usize>,
    /// The scale of each window the overview zooms.
    pub(crate) scales: BTreeMap<WindowId, f64>,
    /// Windows shown for the overview that their output does not show.
    lifted: BTreeSet<WindowId>,
    /// Put somewhere at once in this update, before their targets (on
    /// screen, global): where a switch would slide them from.
    jumps: Vec<(WindowId, Point)>,
    /// Back where they are when the overview has closed, at once.
    restore: Vec<WindowId>,
    /// Windows whose motion was made instant (a swipe, motion off): their
    /// spring again when it moves by itself.
    instant: BTreeSet<WindowId>,
    /// The progress the windows were last sent at.
    sent_progress: Option<f64>,
    /// A surface was placed for the first time in this update.
    armed_now: bool,
}

impl ZoomState {
    fn active(&self) -> bool {
        self.zoom.open || self.zoom.tracking.is_some() || self.closing.is_some()
    }
}

/// The surface coordinates of the tile in a tile surface (its margin and
/// the band of its label above), for the zoom it is drawn at when open.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TileFrame {
    margin: f64,
    label: f64,
}

impl Wm {
    /// Whether the overview is open, being opened by fingers, or closing.
    pub(crate) fn zoom_active(&self) -> bool {
        self.chrome.zoom.active()
    }

    /// Open (or opening), as the shell's `overlays` says it.
    pub(crate) fn zoom_open(&self) -> bool {
        self.chrome.zoom.zoom.open
    }

    /// Where the overview is now, for a swipe that starts: open or not.
    pub(crate) fn zoom_progress_now(&self) -> f64 {
        self.chrome.zoom.zoom.progress()
    }

    fn zoom_params(&self) -> zoom::Params {
        let ui = super::sizes::ui(self.chrome.appearance.font_size);
        let sizes = &self.chrome.sizes.zoom;
        let label = sizes.label * ui;
        zoom::Params {
            zoom: self.config.overview.zoom,
            // Room for a workspace's name between two.
            gap: sizes.gap.max(label + 8.0),
        }
    }

    fn zoom_frame(&self) -> TileFrame {
        let ui = super::sizes::ui(self.chrome.appearance.font_size);
        let sizes = &self.chrome.sizes.zoom;
        TileFrame {
            margin: sizes.margin,
            label: sizes.label * ui,
        }
    }

    /// Motion off (`[motion] enabled = false`): everything at once.
    fn zoom_motion_off(&self) -> bool {
        !self.wire.motion.enabled
    }

    /// Reduced motion: the windows go at once, the overview fades.
    fn zoom_reduced(&self) -> bool {
        self.chrome.appearance.reduced_motion
    }

    /// The overview key, a hot corner, the shell's `action overview`.
    pub(crate) fn zoom_toggle(&mut self) {
        if self.chrome.zoom.zoom.open {
            self.zoom_leave(None);
        } else {
            self.zoom_enter();
        }
    }

    /// Opens the overview (on every output).
    pub(crate) fn zoom_enter(&mut self) {
        if !self.chrome.active() || self.bindings.locked() || self.model.outputs().is_empty() {
            return;
        }
        self.close_menu();
        self.chrome.switcher.cancel();
        // The dock's overview of a program's windows gives way.
        self.leave_overview(None);
        self.chrome.zoom.zoom.open();
        self.chrome.zoom.closing = None;
        tracing::debug!("overview: open");
        self.manager.update_dirty();
    }

    /// Fingers hold the overview at `progress` (0 closed, 1 open).
    pub(crate) fn zoom_track(&mut self, progress: f64) {
        if !self.chrome.active() || self.bindings.locked() {
            return;
        }
        let z = &mut self.chrome.zoom;
        if z.zoom.tracking.is_none() && !z.active() && progress <= 0.0 {
            // Fingers that move the closed overview further closed: nothing
            // to make yet (it costs nothing while it is not there).
            return;
        }
        if z.zoom.tracking.is_none() && !z.zoom.open {
            // The first move of a swipe that opens it.
            self.close_menu();
            self.chrome.switcher.cancel();
            self.leave_overview(None);
        }
        let z = &mut self.chrome.zoom;
        z.zoom.tracking = Some(progress.clamp(0.0, 1.0));
        z.closing = None;
        self.manager.update_dirty();
    }

    /// The fingers lifted: open or closed with the spring from there.
    pub(crate) fn zoom_release(&mut self, open: bool) {
        if self.chrome.zoom.zoom.tracking.is_none() {
            return;
        }
        let at = self.chrome.zoom.zoom.progress();
        self.chrome.zoom.zoom.tracking = None;
        if open {
            let was = self.chrome.zoom.zoom.open;
            self.chrome.zoom.zoom.open = true;
            if !was {
                self.chrome.zoom.zoom.hovered = None;
            }
        } else {
            self.chrome.zoom.zoom.open = true;
            self.zoom_leave_from(None, at);
        }
        self.manager.update_dirty();
    }

    /// Leaves the overview, focusing a window if one was picked.
    pub(crate) fn zoom_leave(&mut self, pick: Option<WindowId>) {
        let at = self.chrome.zoom.zoom.progress();
        self.zoom_leave_from(pick, at);
    }

    fn zoom_leave_from(&mut self, pick: Option<WindowId>, from: f64) {
        if !self.chrome.zoom.zoom.open && self.chrome.zoom.zoom.tracking.is_none() {
            return;
        }
        self.chrome.zoom.zoom.close();
        if let Some(id) = pick {
            self.pending
                .push(Pending::Input(Input::Command(Command::FocusWindow(id))));
        }
        // The overlay goes at once: the pointer and the keys are the
        // windows' again while the workspaces zoom back.
        self.zoom_drop_overlays();
        let now = Instant::now();
        let until = if self.zoom_motion_off() {
            now
        } else if self.zoom_reduced() {
            now + FADE
        } else {
            // Until the spring has brought the furthest window out of
            // sight: the height of the outputs, times the workspaces
            // between it and the middle, scaled from where it was let go.
            let far = self
                .model
                .outputs()
                .iter()
                .map(|o| {
                    let c = o.active as f64;
                    let n = o.workspaces.len().saturating_sub(1) as f64;
                    f64::from(o.geometry.h) * (c.max(n - c) + 1.0)
                })
                .fold(0.0, f64::max);
            let spring = motion::WINDOW;
            let t = zoom::settle_seconds(far * from.clamp(0.0, 1.0).max(0.05), spring.stiffness);
            now + Duration::from_secs_f64(t).min(CLOSING_AT_MOST)
        };
        self.chrome.zoom.closing = Some(until);
        tracing::debug!("overview: closing");
        self.wake_at(until);
        self.manager.update_dirty();
    }

    /// Closed at once, surfaces and all (the session locked).
    fn zoom_cut(&mut self) {
        if !self.zoom_active() {
            return;
        }
        tracing::debug!("overview: closed at once");
        self.chrome.zoom.zoom.close();
        self.chrome.zoom.closing = Some(Instant::now());
        self.zoom_drop_overlays();
        self.manager.update_dirty();
    }

    fn zoom_drop_overlays(&mut self) {
        let overlays: Vec<ZoomShell> = self
            .chrome
            .zoom
            .shells
            .values_mut()
            .filter_map(|s| s.overlay.take())
            .collect();
        let had = self.chrome.zoom.focused.take().is_some();
        for o in overlays {
            self.destroy_shell(o.shell);
        }
        self.chrome.zoom.hold.reset();
        if had {
            self.unfocus_shell();
        }
    }

    /// The overview's overlay holds the keyboard (`sync_focus` sends no
    /// window focus while it does).
    pub(crate) fn zoom_has_keyboard(&self) -> bool {
        self.chrome.zoom.focused.is_some()
    }

    /// The overview is open and its overlay does not hold the keyboard
    /// yet: an Escape typed now is the overview's (`KeyBindings::set_escape`).
    pub(crate) fn zoom_waits_for_keys(&self) -> bool {
        self.chrome.zoom.zoom.open && self.chrome.zoom.hold.waits_for_keys()
    }

    // In `chrome_prepare` ------------------------------------------------------

    /// Lays the overview over the targets: every window of a workspace on
    /// an output, at its place in its workspace's tile, scaled; the windows
    /// of the workspaces not shown shown too (and first put where they
    /// start from); the bar not hidden (the strips are confined to the
    /// whole output, `sync_strips`).
    pub(crate) fn zoom_prepare(&mut self, targets: &mut Targets) {
        let now = Instant::now();
        if self.bindings.locked() && self.chrome.zoom.active() {
            self.zoom_cut();
        }
        if let Some(until) = self.chrome.zoom.closing
            && now >= until
            && !self.chrome.zoom.zoom.open
            && self.chrome.zoom.zoom.tracking.is_none()
        {
            self.zoom_finish();
        }
        // Still closing: woken again when it ends. The chrome has one
        // timer, and one due earlier (a scene's hold of the keyboard) does
        // not bring this one back by itself.
        if let Some(until) = self.chrome.zoom.closing
            && now < until
        {
            self.wake_at(until);
        }
        if !self.chrome.zoom.active() {
            return;
        }
        let params = self.zoom_params();
        let p = self.chrome.zoom.zoom.progress();
        // Each workspace on an output: the output, its geometry, its index
        // and the one in the middle.
        let mut place_of = BTreeMap::new();
        let mut centres = BTreeMap::new();
        for o in self.model.outputs() {
            centres.insert(o.id, o.active);
            for (k, ws) in o.workspaces.iter().enumerate() {
                place_of.insert(ws.id, (o.id, o.geometry, k, o.active));
            }
        }
        let drag = self.chrome.zoom.zoom.drag.filter(|d| d.moving);
        let mut lifted = BTreeSet::new();
        let mut jumps = Vec::new();
        let mut scales = BTreeMap::new();
        let mut shown = BTreeMap::new();
        for (id, target) in targets.windows.iter_mut() {
            let Some(window) = self.model.window(*id) else {
                continue;
            };
            let Some(&(output, geometry, k, centre)) = place_of.get(&window.workspace) else {
                continue;
            };
            if !self.model.shown_in_overview(*id) {
                continue;
            }
            let Some(rect) = target.rect.as_mut() else {
                continue;
            };
            let insets = self
                .chrome
                .decided
                .get(id)
                .map_or(super::geometry::Insets::NONE, |d| d.insets);
            let place = Place::of(geometry, k, centre, p, &params);
            let inner = PointF::new(f64::from(rect.x), f64::from(rect.y));
            let mut at = place.map(inner);
            if let Some(d) = drag.filter(|d| d.window == *id) {
                // It follows the pointer, out of its strip, above the rest.
                let corner = d.corner();
                at = PointF::new(
                    corner.x + f64::from(insets.left) * place.scale,
                    corner.y + f64::from(insets.top) * place.scale,
                );
                target.strip = None;
                target.slides = None;
            }
            let outer = Rect::new(
                at.x - f64::from(insets.left) * place.scale,
                at.y - f64::from(insets.top) * place.scale,
                f64::from(rect.w + insets.left + insets.right) * place.scale,
                f64::from(rect.h + insets.top + insets.bottom) * place.scale,
            );
            if k != centre {
                // Not shown before (by the overview either): from where a
                // switch would slide it in.
                if !self.chrome.zoom.lifted.contains(id) && !self.chrome.zoom.scales.contains_key(id) {
                    // Where a switch would slide it from: an output's
                    // height away for each workspace between.
                    let from = Place::of(geometry, k, centre, 0.0, &params).map(inner);
                    jumps.push((*id, Point::new(from.x.round() as i32, from.y.round() as i32)));
                }
                lifted.insert(*id);
                // Kept hidden while its frame has not drawn (`chrome_prepare`).
                if !self.chrome.unseen.contains(id) && !self.chrome.held.contains_key(id) {
                    target.visible = true;
                }
            }
            rect.x = at.x.round() as i32;
            rect.y = at.y.round() as i32;
            scales.insert(*id, place.scale);
            if target.visible {
                shown.insert(
                    *id,
                    Shown {
                        window: *id,
                        output,
                        workspace: k,
                        rect: outer,
                    },
                );
            }
        }
        // Top first, as they are stacked; the dragged one above all.
        if let Some(d) = drag
            && let Some(i) = targets.stack.iter().position(|&w| w == d.window)
        {
            let w = targets.stack.remove(i);
            targets.stack.push(w);
        }
        let mut ordered: Vec<Shown> = targets.stack.iter().rev().filter_map(|id| shown.remove(id)).collect();
        ordered.extend(shown.into_values());
        let mut tiles = Vec::new();
        for o in self.model.outputs() {
            for k in 0..o.workspaces.len().min(zoom::MAX_TILES) {
                tiles.push(Tile {
                    output: o.id,
                    index: k,
                    rect: zoom::tile(o.geometry, k, o.active, p, &params),
                });
            }
        }
        let z = &mut self.chrome.zoom;
        // Gone from the overview (closed, moved, minimized): where they are
        // when shown, at once.
        for id in z.lifted.difference(&lifted) {
            if !scales.contains_key(id) && !z.restore.contains(id) {
                z.restore.push(*id);
            }
        }
        z.lifted = lifted;
        z.jumps = jumps;
        z.scales = scales;
        z.shown = ordered;
        z.tiles = tiles;
        z.centres = centres;
        // The bar stays above the overview, usable; leaving, a fullscreen
        // window that hid it hides it again at once.
        if self.chrome.zoom.zoom.open || self.chrome.zoom.zoom.tracking.is_some() {
            targets.cover.clear();
        }
    }

    /// The closing spring has brought the other workspaces out of sight:
    /// they are hidden and put back, the surfaces go.
    fn zoom_finish(&mut self) {
        let z = &mut self.chrome.zoom;
        z.closing = None;
        let lifted = std::mem::take(&mut z.lifted);
        z.restore.extend(lifted);
        z.scales.clear();
        z.shown.clear();
        z.tiles.clear();
        z.centres.clear();
        z.sent_progress = None;
        let shells: Vec<ZoomShells> = std::mem::take(&mut z.shells).into_values().collect();
        let had = z.focused.take().is_some();
        z.hold.reset();
        for s in shells {
            for shell in s
                .backdrop
                .into_iter()
                .chain(s.tiles.into_iter().flatten())
                .chain(s.overlay)
            {
                self.destroy_shell(shell.shell);
            }
        }
        if had {
            self.unfocus_shell();
        }
        tracing::debug!("overview: closed");
    }

    /// Before the windows are sent (`sync_windows`): the jumps of this
    /// update, at once, in the frame of the group each window goes to.
    pub(crate) fn zoom_jumps(&mut self, targets: &Targets) {
        let jumps = std::mem::take(&mut self.chrome.zoom.jumps);
        let restore = std::mem::take(&mut self.chrome.zoom.restore);
        if jumps.is_empty() && restore.is_empty() {
            return;
        }
        let back: Vec<(WindowId, Point)> = restore
            .into_iter()
            .filter_map(|id| Some((id, targets.windows.get(&id)?.rect?.origin())))
            .collect();
        for (id, at) in jumps.into_iter().chain(back) {
            let Some(target) = targets.windows.get(&id) else {
                continue;
            };
            let group = target
                .strip
                .map(GroupKey::strip)
                .or(target.slides.map(|ws| GroupKey { ws, free: true }))
                .and_then(|key| self.wire.groups.get(&key));
            let offset = group.and_then(|g| g.offset).unwrap_or_default();
            let slid = group.map_or(0, |g| g.slid);
            if self.wire.direct.contains(&id) {
                continue;
            }
            let Some(window) = self.mirror.windows.get_mut(&id) else {
                continue;
            };
            let Some(node) = window.node.as_ref() else {
                continue;
            };
            node.begin_direct();
            node.set_direct_position(f64::from(at.x - offset.x), f64::from(at.y - offset.y - slid));
            node.end_direct(0.0, 0.0);
            // The target is sent again after the jump (`sync_windows`).
            window.sent.position = None;
        }
    }

    // After the windows ----------------------------------------------------------

    /// The windows' motion for this update (at once while fingers hold the
    /// overview or with motion reduced or off; the spring again after),
    /// then the surfaces.
    pub(crate) fn sync_zoom(&mut self, qh: &QueueHandle<Wm>) {
        let off = self.zoom_motion_off();
        let progress = self.chrome.zoom.zoom.progress();
        let moved = self.chrome.zoom.sent_progress != Some(progress);
        // The windows jump where the fingers hold them, and, with reduced
        // motion or motion off, to where the overview opens or closes; the
        // spring is theirs again in the next update (motion off: never).
        let jump = self.chrome.zoom.zoom.tracking.is_some() || ((off || self.zoom_reduced()) && moved);
        if self.chrome.zoom.active() || !self.chrome.zoom.instant.is_empty() {
            let spring = motion::WINDOW;
            let ids: Vec<WindowId> = self
                .chrome
                .zoom
                .scales
                .keys()
                .copied()
                .chain(self.chrome.zoom.instant.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            for id in ids {
                let Some(node) = self.mirror.windows.get(&id).and_then(|w| w.node.as_ref()) else {
                    self.chrome.zoom.instant.remove(&id);
                    continue;
                };
                let was = self.chrome.zoom.instant.contains(&id);
                if jump && !was {
                    node.set_motion_instant(Property::Position | Property::Scale);
                    self.chrome.zoom.instant.insert(id);
                } else if !jump && was {
                    if !off {
                        node.set_motion_spring(
                            Property::Position | Property::Size | Property::Scale,
                            spring.stiffness,
                            spring.damping_ratio,
                        );
                    }
                    self.chrome.zoom.instant.remove(&id);
                }
            }
        }
        if self.chrome.zoom.active() {
            self.chrome.zoom.sent_progress = Some(progress);
            self.sync_zoom_shells(qh);
        }
    }

    fn sync_zoom_shells(&mut self, qh: &QueueHandle<Wm>) {
        let params = self.zoom_params();
        let frame = self.zoom_frame();
        let zoom_open = params.zoom();
        let p = self.chrome.zoom.zoom.progress();
        let open = self.chrome.zoom.zoom.open || self.chrome.zoom.zoom.tracking.is_some();
        let tracking = self.chrome.zoom.zoom.tracking.is_some();
        let off = self.zoom_motion_off();
        let reduced = self.zoom_reduced();
        let outputs: Vec<(OutputId, IRect, usize, usize)> = self
            .model
            .outputs()
            .iter()
            .map(|o| (o.id, o.geometry, o.active, o.workspaces.len().min(zoom::MAX_TILES)))
            .collect();
        // Outputs gone: their surfaces go.
        let gone: Vec<OutputId> = self
            .chrome
            .zoom
            .shells
            .keys()
            .copied()
            .filter(|id| !outputs.iter().any(|o| o.0 == *id))
            .collect();
        for id in gone {
            if let Some(s) = self.chrome.zoom.shells.remove(&id) {
                if self.chrome.zoom.focused == Some(id) {
                    self.chrome.zoom.focused = None;
                    self.chrome.zoom.hold.reset();
                    self.unfocus_shell();
                }
                for shell in s
                    .backdrop
                    .into_iter()
                    .chain(s.tiles.into_iter().flatten())
                    .chain(s.overlay)
                {
                    self.destroy_shell(shell.shell);
                }
            }
        }
        let focused_output = self.model.focused_output().or_else(|| outputs.first().map(|o| o.0));
        let reached = |p: f64| if open { p } else { 0.0 };
        // How the surfaces move this update.
        let motion = |node: &limen_protocols::window_management::client::limen_node_v1::LimenNodeV1,
                      fade_only: bool| {
            if off || tracking {
                node.set_motion_instant(Property::Position | Property::Scale | Property::Opacity);
            } else if reduced {
                node.set_motion_instant(Property::Position | Property::Scale);
                node.set_motion_timed(Property::Opacity, FADE.as_millis() as u32, 0.0, 0.0, 1.0, 1.0);
            } else {
                let spring = motion::WINDOW;
                let what = if fade_only {
                    Property::Opacity
                } else {
                    Property::Position | Property::Scale | Property::Opacity
                };
                node.set_motion_spring(what, spring.stiffness, spring.damping_ratio);
            }
        };
        for (output, geometry, centre, count) in outputs {
            let scale = self.output_scale(output);
            let confine = self.mirror.outputs.get(&output).map(|o| o.proxy.clone());
            let wallpaper = self.config.overview.wallpaper
                && self
                    .mirror
                    .layers
                    .values()
                    .any(|l| l.output == Some(output) && l.layer == Some(Layer::Background));
            // The backdrop: the whole output, at the bottom.
            let mut back_values = vec![
                Value::fact("zoom.layer", "backdrop"),
                Value::fact("zoom.w", geometry.w),
                Value::fact("zoom.h", geometry.h),
                Value::fact("zoom.wallpaper", wallpaper),
                Value::fact("zoom.open", open),
                Value::fact("zoom.fade", reduced && !off),
            ];
            match self.config.overview.own_backdrop() {
                Some((dim, blur)) => {
                    back_values.push(Value::fact("zoom.own", true));
                    back_values.push(Value::fact("zoom.dim", dim));
                    back_values.push(Value::fact("zoom.blur", blur));
                }
                None => back_values.push(Value::fact("zoom.own", false)),
            }
            let size = (geometry.w, geometry.h);
            let backdrop = self.zoom_shell(output, ShellKind::Backdrop, size, scale, &back_values, qh);
            if let Some(b) = backdrop {
                let node = b.shell.node.clone();
                if !b.armed {
                    node.set_motion_instant(Property::Position | Property::Scale | Property::Opacity);
                    node.set_position(geometry.x, geometry.y);
                    node.set_opacity(0.0);
                    if let Some(proxy) = &confine {
                        node.set_output(Some(proxy), ConfineArea::Output);
                    }
                    self.zoom_arm(output, ShellKind::Backdrop);
                } else {
                    motion(&node, true);
                    node.set_position(geometry.x, geometry.y);
                    node.set_opacity(reached(p).clamp(0.0, 1.0));
                }
            }
            // The tiles, at the zoom they are drawn at when open.
            let (tw, th) = (
                (f64::from(geometry.w) * zoom_open).round() as i32,
                (f64::from(geometry.h) * zoom_open).round() as i32,
            );
            let m = frame.margin.round() as i32;
            let l = frame.label.round() as i32;
            let size = (tw + 2 * m, th + 2 * m + l);
            let ws_meta: Vec<(String, usize)> = self
                .model
                .outputs()
                .iter()
                .find(|o| o.id == output)
                .map(|o| {
                    o.workspaces
                        .iter()
                        .map(|w| (w.name.clone().unwrap_or_default(), w.windows.len()))
                        .collect()
                })
                .unwrap_or_default();
            for k in 0..count {
                let values = self.zoom_tile_values(
                    output,
                    geometry,
                    k,
                    centre,
                    focused_output,
                    size,
                    (m, l),
                    &ws_meta,
                    &params,
                );
                let Some(t) = self.zoom_shell(output, ShellKind::Tile(k), size, scale, &values, qh) else {
                    continue;
                };
                let node = t.shell.node.clone();
                let armed = t.armed;
                let at = |p: f64| {
                    let r = zoom::tile(geometry, k, centre, p, &params);
                    let q = zoom::scale_at(p, &params) / zoom_open;
                    (
                        (r.x - q * f64::from(m)).round() as i32,
                        (r.y - q * f64::from(m + l)).round() as i32,
                        q,
                    )
                };
                if !armed {
                    // Where the windows start from: their workspace's place
                    // at the progress they come from.
                    let from = if tracking { p } else { 0.0 };
                    let (x, y, q) = at(from);
                    node.set_motion_instant(Property::Position | Property::Scale | Property::Opacity);
                    node.set_position(x, y);
                    node.set_scale(q);
                    node.set_opacity(from);
                    if let Some(proxy) = &confine {
                        node.set_output(Some(proxy), ConfineArea::Output);
                    }
                    self.zoom_arm(output, ShellKind::Tile(k));
                } else {
                    let (x, y, q) = at(reached(p));
                    motion(&node, false);
                    node.set_position(x, y);
                    node.set_scale(q);
                    node.set_opacity(reached(p).clamp(0.0, 1.0));
                }
            }
            // Tiles of workspaces that went.
            let extra: Vec<ZoomShell> = self
                .chrome
                .zoom
                .shells
                .get_mut(&output)
                .map(|s| {
                    let mut out = Vec::new();
                    while s.tiles.len() > count {
                        if let Some(Some(t)) = s.tiles.pop() {
                            out.push(t);
                        }
                    }
                    out
                })
                .unwrap_or_default();
            for t in extra {
                self.destroy_shell(t.shell);
            }
            // The overlay, open only.
            if self.chrome.zoom.zoom.open || tracking {
                let values = self.zoom_overlay_values(output, geometry);
                let size = (geometry.w, geometry.h);
                if let Some(o) = self.zoom_shell(output, ShellKind::Overlay, size, scale, &values, qh) {
                    let node = o.shell.node.clone();
                    if !o.armed {
                        node.set_motion_instant(Property::Position);
                        if let Some(proxy) = &confine {
                            node.set_output(Some(proxy), ConfineArea::Output);
                        }
                        self.zoom_arm(output, ShellKind::Overlay);
                    }
                    node.set_position(geometry.x, geometry.y);
                }
                // AT-SPI's focus on the focused window's zone (`win.N`), or
                // with none on this output the shown workspace (`desk.K`):
                // a screen reader hears the arrows move it.
                let zone = match self.zoom_spoken(output).1 {
                    Some(i) => format!("win.{i}"),
                    None => format!("desk.{centre}"),
                };
                if let Some(stage) = self.chrome.stage.as_mut()
                    && let Some(o) = self
                        .chrome
                        .zoom
                        .shells
                        .get_mut(&output)
                        .and_then(|s| s.overlay.as_mut())
                {
                    super::tell_focus(stage.as_mut(), o.shell.scene, &mut o.shell.a11y_focus, Some(zone));
                }
            }
        }
        // Stacked: the tiles over the backdrop at the bottom, the overlays
        // on top (below the top and overlay layers: the bar stays usable).
        let z = &self.chrome.zoom;
        for s in z.shells.values() {
            for t in s.tiles.iter().rev().flatten() {
                t.shell.node.place_bottom();
            }
            if let Some(b) = &s.backdrop {
                b.shell.node.place_bottom();
            }
        }
        for s in z.shells.values() {
            if let Some(o) = &s.overlay {
                o.shell.node.place_top();
            }
        }
        if self.chrome.zoom.zoom.open {
            self.zoom_keyboard(focused_output);
        }
        // Placed at once in this update: their targets and springs in the
        // next, which is asked for now.
        if self.chrome.zoom.armed_now {
            self.chrome.zoom.armed_now = false;
            self.manager.update_dirty();
        }
    }

    /// Marks a surface placed once: its target and spring come next.
    fn zoom_arm(&mut self, output: OutputId, kind: ShellKind) {
        if let Some(s) = self.chrome.zoom.shells.get_mut(&output)
            && let Some(z) = slot(s, kind).as_mut()
        {
            z.armed = true;
            self.chrome.zoom.armed_now = true;
        }
    }

    /// An output's surface of this kind, made (or made again at a new
    /// size) if needed, its values sent. `None` if it cannot be made.
    fn zoom_shell(
        &mut self,
        output: OutputId,
        kind: ShellKind,
        size: (i32, i32),
        scale: f64,
        values: &[Value],
        qh: &QueueHandle<Wm>,
    ) -> Option<&ZoomShell> {
        let stale = self
            .chrome
            .zoom
            .shells
            .get_mut(&output)
            .and_then(|s| slot(s, kind).take_if(|z| z.size != size));
        if let Some(z) = stale {
            if kind == ShellKind::Overlay && self.chrome.zoom.focused == Some(output) {
                self.chrome.zoom.focused = None;
                self.chrome.zoom.hold.reset();
            }
            self.destroy_shell(z.shell);
        }
        let exists = self
            .chrome
            .zoom
            .shells
            .get_mut(&output)
            .is_some_and(|s| slot(s, kind).is_some());
        if !exists {
            let rect = IRect::new(0, 0, size.0, size.1);
            let a11y = (kind == ShellKind::Overlay).then_some((ZOOM_NAME, super::Role::Window));
            let (shell, _) = self.make_shells(Kind::Zoom, &[rect], scale, values, a11y, qh)?;
            if kind == ShellKind::Overlay {
                self.chrome.zoom.hold.made(Instant::now());
            }
            let s = self.chrome.zoom.shells.entry(output).or_default();
            *slot(s, kind) = Some(ZoomShell {
                shell,
                armed: false,
                size,
            });
        } else if let Some(s) = self.chrome.zoom.shells.get_mut(&output)
            && let Some(z) = slot(s, kind).as_mut()
        {
            let values = changed(&mut z.shell.values, values.to_vec());
            if !values.is_empty()
                && let Some(stage) = self.chrome.stage.as_mut()
            {
                stage.set(z.shell.scene, &values);
            }
        }
        let s = self.chrome.zoom.shells.get_mut(&output)?;
        slot(s, kind).as_ref()
    }

    #[allow(clippy::too_many_arguments)]
    fn zoom_tile_values(
        &self,
        output: OutputId,
        geometry: IRect,
        k: usize,
        centre: usize,
        focused_output: Option<OutputId>,
        size: (i32, i32),
        (m, l): (i32, i32),
        meta: &[(String, usize)],
        params: &zoom::Params,
    ) -> Vec<Value> {
        let z = &self.chrome.zoom;
        // The tile when open, and what is on it there, in the surface's
        // coordinates.
        let open = zoom::tile(geometry, k, centre, 1.0, params);
        let local = |r: Rect| -> Rect {
            let place = Place::of(geometry, k, centre, z.zoom.progress(), params);
            // From the targets' progress to the open place.
            let at_open = Place::of(geometry, k, centre, 1.0, params);
            let unzoomed = place.unmap(PointF::new(r.x, r.y));
            let o = at_open.map(unzoomed);
            let s = if place.scale > 0.0 {
                at_open.scale / place.scale
            } else {
                1.0
            };
            Rect::new(
                o.x - open.x + f64::from(m),
                o.y - open.y + f64::from(m + l),
                r.w * s,
                r.h * s,
            )
        };
        let focus = self.model.focus();
        let ring = z
            .shown
            .iter()
            .find(|s| Some(s.window) == focus && s.output == output && s.workspace == k)
            .map(|s| local(s.rect));
        let hover = z
            .zoom
            .hovered
            .filter(|h| Some(*h) != focus)
            .and_then(|h| {
                z.shown
                    .iter()
                    .find(|s| s.window == h && s.output == output && s.workspace == k)
            })
            .map(|s| local(s.rect));
        let drop = z
            .zoom
            .drag
            .filter(|d| d.moving)
            .and_then(|d| d.over)
            .is_some_and(|hit| match hit {
                Hit::Window {
                    output: o, workspace, ..
                }
                | Hit::Tile { output: o, workspace } => o == output && workspace == k,
                _ => false,
            });
        let (name, windows) = meta.get(k).cloned().unwrap_or_default();
        let shown_here = z
            .shown
            .iter()
            .filter(|s| s.output == output && s.workspace == k)
            .count();
        let mut v = vec![
            Value::fact("zoom.layer", "tile"),
            Value::fact("zoom.w", size.0),
            Value::fact("zoom.h", size.1),
            Value::fact("zoom.tx", m),
            Value::fact("zoom.ty", m + l),
            Value::fact("zoom.tw", size.0 - 2 * m),
            Value::fact("zoom.th", size.1 - 2 * m - l),
            Value::fact("zoom.label_h", l),
            Value::fact("zoom.num", k + 1),
            Value::fact("zoom.named", !name.is_empty()),
            Value::text("zoom.name", name),
            Value::fact("zoom.windows", windows.max(shown_here)),
            Value::fact("zoom.current", k == centre),
            Value::fact("zoom.focused", k == centre && focused_output == Some(output)),
            Value::fact("zoom.drop", drop),
            Value::fact("zoom.open", z.zoom.open || z.zoom.tracking.is_some()),
            Value::fact("zoom.fade", self.zoom_reduced() && !self.zoom_motion_off()),
        ];
        let rect = |v: &mut Vec<Value>, prefix: &str, r: Option<Rect>| {
            let r = r.map(|r| r.round());
            v.push(Value::fact(format!("zoom.{prefix}"), r.is_some()));
            let r = r.unwrap_or_default();
            v.push(Value::fact(format!("zoom.{prefix}x"), r.x));
            v.push(Value::fact(format!("zoom.{prefix}y"), r.y));
            v.push(Value::fact(format!("zoom.{prefix}w"), r.w));
            v.push(Value::fact(format!("zoom.{prefix}h"), r.h));
        };
        rect(&mut v, "ring", ring);
        rect(&mut v, "hover", hover);
        v
    }

    fn zoom_overlay_values(&self, output: OutputId, geometry: IRect) -> Vec<Value> {
        let z = &self.chrome.zoom;
        let origin = PointF::new(f64::from(geometry.x), f64::from(geometry.y));
        let local = |r: Rect| Rect::new(r.x - origin.x, r.y - origin.y, r.w, r.h).round();
        let drag = z.zoom.drag.filter(|d| d.moving);
        let over = drag.and_then(|d| d.over);
        // Between two workspaces: a bar where the new one would go.
        let gap = match over {
            Some(Hit::Gap { output: o, before }) if o == output && !self.model.fixed_workspaces() => {
                let tiles: Vec<&Tile> = z.tiles.iter().filter(|t| t.output == o).collect();
                tiles.iter().find(|t| t.index == before).map(|t| {
                    let above = tiles
                        .iter()
                        .find(|a| a.index + 1 == before)
                        .map_or(t.rect.y - self.zoom_params().gap, |a| a.rect.y + a.rect.h);
                    let mid = (above + t.rect.y) / 2.0;
                    Rect::new(t.rect.x, mid - 3.0, t.rect.w, 6.0)
                })
            }
            _ => None,
        };
        // Where a tiled window would go on a workspace.
        let hint = match (drag, over) {
            (
                Some(d),
                Some(
                    Hit::Window {
                        output: o, workspace, ..
                    }
                    | Hit::Tile { output: o, workspace },
                ),
            ) if o == output => self.zoom_unzoomed(o, workspace, d.at).and_then(|(place, at)| {
                self.model
                    .overview_hint(d.window, o, workspace, at)
                    .map(|r| place.map_rect(r))
            }),
            _ => None,
        };
        let mut v = vec![
            Value::fact("zoom.layer", "overlay"),
            Value::fact("zoom.w", geometry.w),
            Value::fact("zoom.h", geometry.h),
            Value::fact("zoom.open", z.zoom.open),
            Value::fact("zoom.drag", drag.is_some()),
        ];
        for (prefix, r) in [("gap", gap), ("hint", hint)] {
            let r = r.map(local);
            v.push(Value::fact(format!("zoom.{prefix}"), r.is_some()));
            let r = r.unwrap_or_default();
            v.push(Value::fact(format!("zoom.{prefix}x"), r.x));
            v.push(Value::fact(format!("zoom.{prefix}y"), r.y));
            v.push(Value::fact(format!("zoom.{prefix}w"), r.w));
            v.push(Value::fact(format!("zoom.{prefix}h"), r.h));
        }
        // For screen readers: the windows on this output (in reading order) by
        // title, the focused one selected; the workspaces by name.
        let (windows, sel) = self.zoom_spoken(output);
        v.push(Value::fact("zw.count", windows.len()));
        v.push(Value::fact("zw.sel", sel.map_or(-1, |i| i as i64)));
        for (i, (r, title)) in windows.into_iter().enumerate() {
            let r = local(r);
            v.push(Value::fact(format!("zw.{i}.x"), r.x));
            v.push(Value::fact(format!("zw.{i}.y"), r.y));
            v.push(Value::fact(format!("zw.{i}.w"), r.w));
            v.push(Value::fact(format!("zw.{i}.h"), r.h));
            v.push(Value::text(format!("zw.{i}.title"), title));
        }
        let names: Vec<String> = self
            .model
            .outputs()
            .iter()
            .find(|o| o.id == output)
            .map(|o| {
                o.workspaces
                    .iter()
                    .map(|w| w.name.clone().unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        let tiles: Vec<&Tile> = z.tiles.iter().filter(|t| t.output == output).collect();
        v.push(Value::fact("zd.count", tiles.len()));
        v.push(Value::fact("zd.active", z.centres.get(&output).copied().unwrap_or(0)));
        for t in tiles {
            let k = t.index;
            let r = local(t.rect);
            v.push(Value::fact(format!("zd.{k}.x"), r.x));
            v.push(Value::fact(format!("zd.{k}.y"), r.y));
            v.push(Value::fact(format!("zd.{k}.w"), r.w));
            v.push(Value::fact(format!("zd.{k}.h"), r.h));
            let name = names.get(k).filter(|n| !n.is_empty()).cloned();
            v.push(Value::text(
                format!("zd.{k}.name"),
                name.unwrap_or_else(|| format!("Workspace {}", k + 1)),
            ));
        }
        v
    }

    /// The windows a screen reader is told of on an output's overlay (at
    /// most as many as it has zones), in reading order (top to bottom,
    /// left to right on the screen): their boxes and titles
    /// (the app id without one), and which is the focused one.
    fn zoom_spoken(&self, output: OutputId) -> (Vec<(Rect, String)>, Option<usize>) {
        let focus = self.model.focus();
        let mut sel = None;
        // In reading order, not in the stacking order: focusing a free
        // window raises it, and its zone must change with the focus for a
        // screen reader to hear it move.
        let mut shown: Vec<_> = self.chrome.zoom.shown.iter().filter(|s| s.output == output).collect();
        shown.sort_by(|a, b| {
            (a.rect.y, a.rect.x)
                .partial_cmp(&(b.rect.y, b.rect.x))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.window.cmp(&b.window))
        });
        let windows = shown
            .into_iter()
            .take(SPOKEN_WINDOWS)
            .enumerate()
            .map(|(i, s)| {
                if Some(s.window) == focus {
                    sel = Some(i);
                }
                let title = self
                    .model
                    .window(s.window)
                    .map(|w| {
                        let title = w.info.title.clone().unwrap_or_default();
                        if title.is_empty() {
                            w.info.app_id.clone().unwrap_or_default()
                        } else {
                            title
                        }
                    })
                    .unwrap_or_default();
                (s.rect, title)
            })
            .collect();
        (windows, sel)
    }

    /// The keyboard for the focused output's overlay once it has drawn
    /// (`hold.rs`); the overview leaves if it never comes.
    fn zoom_keyboard(&mut self, focused_output: Option<OutputId>) {
        if self.chrome.zoom.focused.is_some() {
            return;
        }
        let Some(output) = focused_output else {
            return;
        };
        let Some((scene, shell)) = self
            .chrome
            .zoom
            .shells
            .get(&output)
            .and_then(|s| s.overlay.as_ref())
            .map(|o| (o.shell.scene, o.shell.shell.clone()))
        else {
            return;
        };
        match self.hold_verdict(scene, super::HoldOf::Zoom) {
            hold::Verdict::Focus => {
                self.chrome.zoom.focused = Some(output);
                self.focus_shell(&shell);
            }
            hold::Verdict::Close(why) => {
                tracing::warn!("the overview closes: {why}");
                self.zoom_leave(None);
            }
            hold::Verdict::Wait(_) | hold::Verdict::Keep => {}
        }
    }

    /// The overlay lost the keyboard (to a lock screen, an exclusive
    /// layer): it leaves.
    pub(crate) fn zoom_lost_keyboard(&mut self) {
        if self.chrome.zoom.zoom.open {
            tracing::debug!("the overview lost the keyboard: closed");
            self.chrome.zoom.focused = None;
            self.zoom_leave(None);
        }
    }

    /// Every scene of the overview, with its output.
    pub(super) fn zoom_scenes(&self) -> Vec<(super::SceneId, OutputId)> {
        let mut out = Vec::new();
        for (o, s) in &self.chrome.zoom.shells {
            for z in s.backdrop.iter().chain(s.tiles.iter().flatten()).chain(&s.overlay) {
                out.push((z.shell.scene, *o));
            }
        }
        out
    }

    /// A scene of the overview stopped: its surface goes, and is made again
    /// at the next update. Whether it had the keyboard.
    pub(super) fn zoom_let_go(&mut self, scene: super::SceneId) -> bool {
        let mut gone = None;
        let mut had = false;
        let focused = self.chrome.zoom.focused;
        for (o, s) in self.chrome.zoom.shells.iter_mut() {
            if s.overlay.as_ref().is_some_and(|z| z.shell.scene == scene) {
                gone = s.overlay.take();
                had = focused == Some(*o);
                break;
            }
            if s.backdrop.as_ref().is_some_and(|z| z.shell.scene == scene) {
                gone = s.backdrop.take();
                break;
            }
            if let Some(t) = s
                .tiles
                .iter_mut()
                .find(|t| t.as_ref().is_some_and(|z| z.shell.scene == scene))
            {
                gone = t.take();
                break;
            }
        }
        if had {
            self.chrome.zoom.focused = None;
            self.chrome.zoom.hold.reset();
        }
        if let Some(z) = gone {
            z.shell.node.destroy();
            z.shell.shell.destroy();
            z.shell.surface.destroy();
        }
        had
    }

    /// metator goes: the overview's surfaces with it.
    pub(super) fn zoom_teardown(&mut self) {
        let shells: Vec<ZoomShells> = std::mem::take(&mut self.chrome.zoom.shells).into_values().collect();
        for s in shells {
            for z in s
                .backdrop
                .into_iter()
                .chain(s.tiles.into_iter().flatten())
                .chain(s.overlay)
            {
                self.destroy_shell(z.shell);
            }
        }
    }

    // Input ----------------------------------------------------------------------

    /// Which output's overlay a surface is.
    pub(crate) fn zoom_owner_of(&self, surface: &wayland_client::protocol::wl_surface::WlSurface) -> Option<OutputId> {
        self.chrome.zoom.shells.iter().find_map(|(o, s)| {
            s.overlay
                .as_ref()
                .is_some_and(|z| &z.shell.surface == surface)
                .then_some(*o)
        })
    }

    pub(crate) fn zoom_scene_of(&self, output: OutputId) -> Option<super::SceneId> {
        self.chrome
            .zoom
            .shells
            .get(&output)
            .and_then(|s| s.overlay.as_ref())
            .map(|o| o.shell.scene)
    }

    /// A point on an output's overlay, global.
    fn zoom_global(&self, output: OutputId, local: (f64, f64)) -> Option<PointF> {
        let g = self.model.outputs().iter().find(|o| o.id == output)?.geometry;
        Some(PointF::new(f64::from(g.x) + local.0, f64::from(g.y) + local.1))
    }

    /// What is under a point, without the window being dragged.
    fn zoom_hit(&self, p: PointF) -> Hit {
        let z = &self.chrome.zoom;
        let dragged = z.zoom.drag.filter(|d| d.moving).map(|d| d.window);
        let windows: Vec<Shown> = z.shown.iter().copied().filter(|s| Some(s.window) != dragged).collect();
        zoom::hit(p, &windows, &z.tiles, self.zoom_params().gap, GAP_SLACK)
    }

    /// The place of a workspace as the targets have it, and the point of
    /// the workspace under `p`.
    fn zoom_unzoomed(&self, output: OutputId, index: usize, p: PointF) -> Option<(Place, PointF)> {
        let o = self.model.outputs().iter().find(|o| o.id == output)?;
        let place = Place::of(
            o.geometry,
            index,
            o.active,
            self.chrome.zoom.zoom.progress(),
            &self.zoom_params(),
        );
        Some((place, place.unmap(p)))
    }

    pub(crate) fn zoom_pointer_moved(&mut self, output: OutputId, local: (f64, f64)) {
        let Some(p) = self.zoom_global(output, local) else {
            return;
        };
        let hit = self.zoom_hit(p);
        let o = self.chrome.zoom.zoom.pointer(p, hit);
        self.zoom_outcome(o);
    }

    pub(crate) fn zoom_pressed(&mut self, output: OutputId, local: (f64, f64)) {
        let Some(p) = self.zoom_global(output, local) else {
            return;
        };
        let hit = self.zoom_hit(p);
        let corner = match hit {
            Hit::Window { window, .. } => self
                .chrome
                .zoom
                .shown
                .iter()
                .find(|s| s.window == window)
                .map(|s| PointF::new(s.rect.x, s.rect.y)),
            _ => None,
        };
        let o = self.chrome.zoom.zoom.press(p, hit, corner);
        self.zoom_outcome(o);
    }

    pub(crate) fn zoom_released(&mut self, output: OutputId, local: (f64, f64)) {
        let Some(p) = self.zoom_global(output, local) else {
            return;
        };
        // Where it lands, worked out before the drag is let go of: a free
        // window where its corner is, a tiled one where the pointer is.
        let decided = self.chrome.zoom.zoom.drag.filter(|d| d.moving).and_then(|mut d| {
            d.at = p;
            let free = self
                .model
                .window(d.window)
                .is_some_and(|_| self.model.is_free(d.window));
            match d.over? {
                Hit::Window { output, workspace, .. } | Hit::Tile { output, workspace } => {
                    let q = if free { d.corner() } else { d.at };
                    let (_, at) = self.zoom_unzoomed(output, workspace, q)?;
                    Some(Drop::Workspace {
                        output,
                        index: workspace,
                        at,
                    })
                }
                Hit::Gap { output, before } if !self.model.fixed_workspaces() => Some(Drop::New { output, before }),
                _ => None,
            }
        });
        let o = self.chrome.zoom.zoom.release(p, |_, _| decided);
        self.zoom_outcome(o);
    }

    pub(crate) fn zoom_scrolled(&mut self, output: OutputId, dx: f64, dy: f64, discrete: bool) {
        let o = self.chrome.zoom.zoom.scroll(output, dx, dy, discrete);
        self.zoom_outcome(o);
    }

    pub(crate) fn zoom_scroll_stop(&mut self) {
        self.chrome.zoom.zoom.scroll_stop();
    }

    /// A key on the overlay: arrows move the focus as the keys outside do
    /// (left and right along the row, up and down through the column and
    /// on to the workspaces), Return and Escape leave, typing leaves.
    pub(crate) fn zoom_key(&mut self, key: Option<Key>, text: Option<String>) {
        let command = match key {
            Some(Key::Escape) | Some(Key::Return) | Some(Key::Space) => {
                self.zoom_leave(None);
                return;
            }
            Some(Key::Left) => Command::Focus(crate::layout::Direction::Left),
            Some(Key::Right) => Command::Focus(crate::layout::Direction::Right),
            Some(Key::Up) => Command::FocusOrWorkspace(Vertical::Up),
            Some(Key::Down) => Command::FocusOrWorkspace(Vertical::Down),
            Some(Key::Home) => Command::FocusColumnEnd(false),
            Some(Key::End) => Command::FocusColumnEnd(true),
            _ if text.as_deref().is_some_and(|t| !t.trim().is_empty()) => {
                self.zoom_leave(None);
                return;
            }
            _ => return,
        };
        self.pending.push(Pending::Input(Input::Command(command)));
        self.manager.update_dirty();
    }

    fn zoom_outcome(&mut self, outcome: Outcome) {
        let command = |wm: &mut Wm, c: Command| {
            wm.pending.push(Pending::Input(Input::Command(c)));
        };
        match outcome {
            Outcome::None => return,
            Outcome::Changed => {}
            Outcome::Pick(id) => self.zoom_leave(Some(id)),
            Outcome::Leave => self.zoom_leave(None),
            Outcome::Show(output, k) => {
                command(
                    self,
                    Command::FocusWorkspaceOn {
                        output,
                        workspace: k + 1,
                    },
                );
                self.zoom_leave(None);
            }
            Outcome::Drop(window, Drop::Workspace { output, index, at }) => command(
                self,
                Command::OverviewDrop {
                    window,
                    output,
                    workspace: index,
                    at,
                },
            ),
            Outcome::Drop(window, Drop::New { output, before }) => {
                command(self, Command::OverviewDropNew { window, output, before })
            }
            Outcome::Step(output, step) => {
                let Some(o) = self.model.outputs().iter().find(|o| o.id == output) else {
                    return;
                };
                let (active, count) = (o.active, o.workspaces.len());
                let elsewhere = self.model.focused_output() != Some(output);
                match step {
                    Step::Workspace(d) => {
                        let to = (active as i64 + i64::from(d)).clamp(0, count as i64 - 1) as usize;
                        if to != active || elsewhere {
                            command(
                                self,
                                Command::FocusWorkspaceOn {
                                    output,
                                    workspace: to + 1,
                                },
                            );
                        }
                    }
                    Step::Column(d) => {
                        if elsewhere {
                            command(
                                self,
                                Command::FocusWorkspaceOn {
                                    output,
                                    workspace: active + 1,
                                },
                            );
                        }
                        let side = if d < 0 {
                            crate::layout::Direction::Left
                        } else {
                            crate::layout::Direction::Right
                        };
                        command(self, Command::Focus(side));
                    }
                }
            }
        }
        self.manager.update_dirty();
    }
}

/// Which of an output's surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellKind {
    Backdrop,
    Tile(usize),
    Overlay,
}

fn slot(s: &mut ZoomShells, kind: ShellKind) -> &mut Option<ZoomShell> {
    match kind {
        ShellKind::Backdrop => &mut s.backdrop,
        ShellKind::Overlay => &mut s.overlay,
        ShellKind::Tile(k) => {
            if s.tiles.len() <= k {
                s.tiles.resize_with(k + 1, || None);
            }
            &mut s.tiles[k]
        }
    }
}
