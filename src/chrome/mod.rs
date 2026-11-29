//! What metator draws itself: window frames, the window menu, the drop hint
//! of a tiled drag, the switcher and the overview. Each is a scene from
//! victi-shell's `wm/`, run by a [`Stage`] (scaena embedded as a library) on
//! surfaces of metator's own connection: frames on `limen_decoration_v1`
//! surfaces of their windows, the rest on `limen_shell_surface_v1`s.
//!
//! The parts:
//!
//! - [`geometry`]: insets, inner and outer boxes, where a decoration goes,
//!   the content's clip, buttons and hit zones.
//! - [`settings`]: `[frames]` of `metator.toml` as the chrome takes it, and
//!   the theme.
//! - [`switcher`], [`overview`], [`menu`]: their state and layout as plain
//!   data.
//! - [`stage`], [`scaena`]: the scene runtime.
//! - `input.rs`: the seat on metator's connection (pointer and keyboard on
//!   its surfaces), `bindings.rs`: the modifiers of the switcher's binding.
//!
//! How it fits into an update (`conn.rs`, `wire.rs`):
//!
//! 1. [`Wm::chrome_feed`], at the start: settings and theme that changed,
//!    the actions of the switcher and the overview, what the scenes asked
//!    for (close, maximize, move...) as model inputs.
//! 2. The model computes its targets in outer boxes (frames included).
//!    [`Wm::chrome_prepare`] decides each window's frame and turns the
//!    targets into inner boxes (what the client is told, where the node's
//!    content goes) and lays the overview over them.
//! 3. [`Wm::chrome_sync`], after focus: decoration mode, frames created,
//!    offset, clip, the frames redrawn at the size the windows committed
//!    with `sync_next_commit` in this same update, the shell surfaces
//!    placed and focused. It waits for the redrawn frames (200 ms at most)
//!    before `update_finish`, so a window and its frame change size in the
//!    same frame on screen.
//!
//! What windows report goes the other way: a committed size becomes an
//! outer size (plus the insets sent), size hints likewise, direct positions
//! get the offset of the content in the frame ([`Chrome::outer_size`],
//! [`Chrome::content_offset`]).

pub mod geometry;
pub mod keys;
pub mod menu;
pub mod overview;
pub mod scaena;
pub mod settings;
pub mod stage;
pub mod switcher;

mod bindings;
mod input;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use limen_protocols::window_management::client::limen_decoration_v1::{LimenDecorationV1, Placement as DecorationPlacement};
use limen_protocols::window_management::client::limen_node_v1::{LimenNodeV1, Property};
use limen_protocols::window_management::client::limen_shell_surface_v1::LimenShellSurfaceV1;
use limen_protocols::window_management::client::limen_view_v1::LimenViewV1;
use limen_protocols::window_management::client::limen_window_v1::{DecorationHint, DecorationMode};
use victi_config::{Appearance, ConfigEvent, SharedConfig};
use wayland_client::globals::GlobalList;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{self, XdgPositioner};
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};

use crate::conn::{Pending, Wm};
use crate::geom::{IRect, Point, Size};
use crate::model::{Command, Input, Mode, Request, SeatId, Targets, Vertical, WindowId};
use crate::motion;

use geometry::{ButtonLayout, Clip, Insets, Look, LookState, Metrics};
use settings::{ChromeAction, ChromeSettings, Hint};
use stage::{Committed, Kind, SceneId, Stage, StageEvent, Ticket, Value, View};

/// Makes the scene runtime once the connection is up.
pub type StageFactory = Box<dyn FnOnce(&Connection) -> Result<Box<dyn Stage>, String> + Send>;

/// The scene runtime of the binary: scaena, with the scenes of the
/// victi-shell checkout or installation at `root`.
pub fn scaena(root: PathBuf) -> StageFactory {
    Box::new(move |conn| scaena::ScaenaStage::new(conn, root).map(|s| Box::new(s) as Box<dyn Stage>))
}

/// How metator's own surfaces are set up for one run.
pub struct ChromeOptions {
    /// `None`: nothing is drawn; windows keep their own decorations and
    /// the switcher and the overview are not there.
    pub stage: Option<StageFactory>,
    pub settings: ChromeSettings,
    pub appearance: Appearance,
    pub appearance_events: Option<Receiver<ConfigEvent<SharedConfig>>>,
}

impl Default for ChromeOptions {
    fn default() -> ChromeOptions {
        ChromeOptions {
            stage: None,
            settings: ChromeSettings::default(),
            appearance: Appearance::default(),
            appearance_events: None,
        }
    }
}

/// A message for the chrome from another thread (through the inbox).
#[derive(Debug, Clone)]
pub enum ChromeMessage {
    Appearance(ConfigEvent<SharedConfig>),
}

/// What [`Wm::chrome_prepare`] decided for a window.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Decision {
    framed: bool,
    look: Option<Look>,
    insets: Insets,
}

/// One window's frame.
struct Frame {
    surface: WlSurface,
    decoration: LimenDecorationV1,
    scene: SceneId,
    /// Look, content size and scale it is drawn for.
    drawn: Option<(Look, Size, u64)>,
    offset: Option<Point>,
    clip: Option<Clip>,
    values: BTreeMap<String, Value>,
    /// The last redraw missed its update: the next one does not wait.
    catch_up: bool,
}

/// A shell surface showing a scene.
struct Shell {
    surface: WlSurface,
    shell: LimenShellSurfaceV1,
    node: LimenNodeV1,
    scene: SceneId,
    /// Where it is, in global coordinates.
    rect: IRect,
    placed: Option<Point>,
    values: BTreeMap<String, Value>,
}

/// A live thumbnail of a window (`limen_view_v1`) in the switcher's card.
struct Thumb {
    view: LimenViewV1,
    node: LimenNodeV1,
    /// The box it was last given.
    placed: Option<IRect>,
}

/// The window menu, while it is open.
struct Menu {
    window: WindowId,
    items: Vec<menu::Item>,
    selected: Option<usize>,
    card: menu::Card,
    /// Without xdg-shell on this connection, a shell surface metator
    /// places, focuses and dismisses itself.
    shell: Option<Shell>,
    /// With it, an xdg_popup of the window's frame, with a grab.
    popup: Option<PopupMenu>,
    /// Where the pointer was on the frame (surface coordinates), and the
    /// serial of the press that opened it.
    anchor: (i32, i32),
    serial: u32,
    rect: IRect,
    focused: bool,
}

/// The window menu as an `xdg_popup` whose parent is the window's frame
/// (`limen_decoration_v1.get_popup`): limen keeps it on the output, gives
/// it the keyboard with its grab and dismisses it (`popup_done`) on a press
/// anywhere else, the bare desktop included.
struct PopupMenu {
    surface: WlSurface,
    xdg_surface: XdgSurface,
    popup: XdgPopup,
    /// The size of its configure, once it came.
    size: Option<(i32, i32)>,
    /// Its scene, once the first configure was acked.
    scene: Option<SceneId>,
    values: BTreeMap<String, Value>,
}

/// The overview's surfaces: the backdrop below the windows and the overlay
/// above them, two copies of one scene (`ov.layer` says which is which).
struct OverviewSurfaces {
    backdrop: Shell,
    overlay: Shell,
    focused: bool,
}

/// The state of everything metator draws.
pub struct Chrome {
    stage: Option<Box<dyn Stage>>,
    compositor: Option<WlCompositor>,
    /// For the window menu as a popup of its frame.
    wm_base: Option<XdgWmBase>,
    pub(crate) settings: ChromeSettings,
    appearance: Appearance,
    metrics: Metrics,
    decided: BTreeMap<WindowId, Decision>,
    sent_insets: BTreeMap<WindowId, Insets>,
    sent_mode: BTreeMap<WindowId, bool>,
    sent_scale: BTreeMap<WindowId, f64>,
    clip_instant: BTreeMap<WindowId, ()>,
    frames: BTreeMap<WindowId, Frame>,
    menu: Option<Menu>,
    switcher: switcher::Switcher,
    switcher_shell: Option<Shell>,
    switcher_focused: bool,
    /// The thumbnails of the switcher's rows shown, by window.
    thumbs: BTreeMap<WindowId, Thumb>,
    overview: overview::Overview,
    overview_output: Option<crate::model::OutputId>,
    overview_surfaces: Option<OverviewSurfaces>,
    /// Nodes that were moved without motion (reduced motion) and get their
    /// spring back in the next update.
    restore_motion: Vec<WindowId>,
    springs_due: Vec<WindowId>,
    hint: Option<Shell>,
    /// Asked for, applied at the next update.
    pub(crate) actions: Vec<ChromeAction>,
    closes: Vec<WindowId>,
    pending_settings: Option<ChromeSettings>,
    pending_appearance: Option<Appearance>,
    theme_changed: bool,
    tickets: Vec<(WindowId, Box<dyn Ticket>)>,
    /// Redraws that do not wait (catching up), kept until they are done.
    catching_up: Vec<(WindowId, Box<dyn Ticket>)>,
    pub(crate) input: input::Input,
    bindings: bindings::ChromeBindings,
    /// Kept to be forwarded through the inbox (see [`Wm::chrome_start_watchers`]).
    watchers: Option<Option<Receiver<ConfigEvent<SharedConfig>>>>,
    lost_said: bool,
}

/// How long an update waits for the frames redrawn at a new size: under
/// limen's hold of a window's new buffer (300 ms), so the window never shows
/// before its frame for want of waiting. `METATOR_FRAME_WAIT_MS` changes it
/// (for measurements).
fn frame_wait() -> Duration {
    static WAIT: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *WAIT.get_or_init(|| {
        let ms = std::env::var("METATOR_FRAME_WAIT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(250);
        Duration::from_millis(ms)
    })
}

/// The content size, the look and the scale a frame is drawn for, with the
/// scale as a whole number of thousandths so it can be compared.
fn shape(look: Look, inner: Size, scale: f64) -> (Look, Size, u64) {
    (look, inner, (scale * 1000.0).round() as u64)
}

impl Chrome {
    /// Binds what the chrome needs on the connection and starts the scene
    /// runtime. Anything missing leaves the part it is for out, with a line
    /// in the log; metator works without any of it.
    pub fn new(globals: &GlobalList, qh: &QueueHandle<Wm>, conn: &Connection, options: ChromeOptions) -> Chrome {
        let compositor: Option<WlCompositor> = globals.bind(qh, 4..=6, ()).ok();
        let wm_base: Option<XdgWmBase> = globals.bind(qh, 1..=6, ()).ok();
        let stage = match (options.stage, &compositor) {
            (None, _) => None,
            (Some(_), None) => {
                tracing::warn!("chrome: no wl_compositor on this connection; windows keep their own decorations");
                None
            }
            (Some(make), Some(_)) => match make(conn) {
                Ok(stage) => Some(stage),
                Err(e) => {
                    tracing::warn!("chrome: no scene runtime ({e}); windows keep their own decorations");
                    None
                }
            },
        };
        let input = input::Input::new(globals, qh, stage.is_some());
        let metrics = Metrics::new(options.settings.title_height, options.appearance.font_size);
        Chrome {
            stage,
            compositor,
            wm_base,
            bindings: bindings::ChromeBindings::default(),
            settings: options.settings,
            metrics,
            appearance: options.appearance,
            decided: BTreeMap::new(),
            sent_insets: BTreeMap::new(),
            sent_mode: BTreeMap::new(),
            sent_scale: BTreeMap::new(),
            clip_instant: BTreeMap::new(),
            frames: BTreeMap::new(),
            menu: None,
            switcher: switcher::Switcher::default(),
            switcher_shell: None,
            switcher_focused: false,
            thumbs: BTreeMap::new(),
            overview: overview::Overview::default(),
            overview_output: None,
            overview_surfaces: None,
            restore_motion: Vec::new(),
            springs_due: Vec::new(),
            hint: None,
            actions: Vec::new(),
            closes: Vec::new(),
            pending_settings: None,
            pending_appearance: None,
            theme_changed: false,
            tickets: Vec::new(),
            catching_up: Vec::new(),
            input,
            watchers: Some(options.appearance_events),
            lost_said: false,
        }
    }

    /// Whether anything is drawn at all.
    pub fn active(&self) -> bool {
        self.stage.is_some()
    }

    /// The file descriptor the main loop polls for the scenes' events.
    pub fn fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        self.stage.as_ref().and_then(|s| s.fd())
    }

    /// The insets a window has (those last sent, or what it would get now).
    fn insets(&self, id: WindowId) -> Insets {
        self.sent_insets
            .get(&id)
            .or_else(|| self.decided.get(&id).map(|d| &d.insets))
            .copied()
            .unwrap_or(Insets::NONE)
    }

    /// A content size the window reported, as an outer size.
    pub fn outer_size(&self, id: WindowId, inner: Size) -> Size {
        self.insets(id).outer(inner)
    }

    /// A content size hint, as an outer one.
    pub fn outer_hint(&self, id: WindowId, hint: Size) -> Size {
        self.insets(id).outer_hint(hint)
    }

    /// Where the content's top-left corner lies from the outer box's.
    pub fn content_offset(&self, id: WindowId) -> (f64, f64) {
        let i = self.insets(id);
        (f64::from(i.left), f64::from(i.top))
    }

    fn theme_values(&self) -> Vec<Value> {
        settings::theme_facts(&self.appearance)
            .into_iter()
            .map(|(n, v, text)| if text { Value::text(n, v) } else { Value::fact(n, v) })
            .collect()
    }
}

/// The values a frame scene shows, from scratch.
fn frame_values(
    m: &Metrics,
    buttons: &ButtonLayout,
    look: Look,
    inner: Size,
    title: &str,
    app_id: &str,
    target: &crate::model::WindowTarget,
    focused: bool,
) -> Vec<Value> {
    let insets = Insets::of(look, m);
    let reach = geometry::reach(look, m);
    let p = geometry::placement(look, m, inner);
    let outer = insets.outer(inner);
    let placed = geometry::buttons(look, m, buttons, outer.w);
    let x_of = |b: geometry::Button| placed.iter().find(|(p, _)| *p == b).map_or(-1, |(_, r)| r.x);
    let (t0, t1) = geometry::title_span(look, m, buttons, outer.w);
    vec![
        Value::text("frame.title", title),
        Value::text("frame.app_id", app_id),
        Value::fact("frame.look", look.name()),
        Value::fact("frame.focused", focused),
        Value::fact("frame.maximized", target.maximized),
        Value::fact("frame.fullscreen", target.fullscreen),
        Value::fact("frame.resizing", target.resizing),
        Value::fact("frame.tiled", target.tiled),
        Value::fact("frame.width", p.size.w),
        Value::fact("frame.height", p.size.h),
        Value::fact("frame.reach", reach),
        Value::fact("frame.left", insets.left),
        Value::fact("frame.top", insets.top),
        Value::fact("frame.right", insets.right),
        Value::fact("frame.bottom", insets.bottom),
        Value::fact("frame.radius", m.radius),
        Value::fact("frame.corner", m.corner()),
        Value::fact("frame.grip", geometry::TOP_GRIP),
        Value::fact("frame.button", m.button),
        Value::fact("frame.button_y", reach + (m.title - m.button) / 2),
        Value::fact("frame.close_x", x_of(geometry::Button::Close)),
        Value::fact("frame.max_x", x_of(geometry::Button::Maximize)),
        Value::fact("frame.min_x", x_of(geometry::Button::Minimize)),
        Value::fact("frame.title_x0", t0),
        Value::fact("frame.title_x1", t1),
    ]
}

/// The values of `new` that differ from `sent`, which takes them.
fn changed(sent: &mut BTreeMap<String, Value>, new: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::new();
    for v in new {
        if sent.get(v.name()) != Some(&v) {
            sent.insert(v.name().to_owned(), v.clone());
            out.push(v);
        }
    }
    out
}

impl Wm {
    fn chrome_seat(&self) -> Option<SeatId> {
        self.mirror.seats.keys().next().map(|s| SeatId(s.0))
    }

    /// The scale of the output a window is on.
    fn window_scale(&self, id: WindowId) -> f64 {
        self.model
            .window(id)
            .and_then(|w| self.model.output_of(w.workspace))
            .and_then(|o| self.mirror.outputs.get(&o.id))
            .map_or(1.0, |o| o.scale.max(0.1))
    }

    fn output_scale(&self, id: crate::model::OutputId) -> f64 {
        self.mirror.outputs.get(&id).map_or(1.0, |o| o.scale.max(0.1))
    }

    /// Starts forwarding the settings and theme watchers to the inbox.
    pub(crate) fn chrome_start_watchers(&mut self) {
        let Some(appearance) = self.chrome.watchers.take() else {
            return;
        };
        let spawn = |name: &str, f: Box<dyn FnOnce() + Send>| {
            if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
                tracing::warn!("chrome: cannot start {name}: {e}");
            }
        };
        if let Some(events) = appearance
            && let Ok(sender) = self.wire.inbox_sender()
        {
            spawn(
                "metator-theme",
                Box::new(move || {
                    for e in events {
                        if !sender.send(crate::inbox::Inbound::Chrome(ChromeMessage::Appearance(e))) {
                            return;
                        }
                    }
                }),
            );
        }
    }

    /// A message from the inbox.
    pub(crate) fn chrome_message(&mut self, message: ChromeMessage) {
        match message {
            ChromeMessage::Appearance(ConfigEvent::Updated(shared)) => {
                if shared.appearance != self.chrome.appearance {
                    tracing::info!("the theme changed");
                    self.chrome.pending_appearance = Some(shared.appearance);
                    self.manager.update_dirty();
                }
            }
            ChromeMessage::Appearance(ConfigEvent::Failed(e)) => {
                tracing::warn!("victi.toml not applied, keeping the last good one: {e}")
            }
        }
    }

    /// New `[frames]` settings from `metator.toml`, applied at the next
    /// update.
    pub(crate) fn chrome_settings_changed(&mut self, settings: ChromeSettings) {
        if settings != self.chrome.settings {
            self.chrome.pending_settings = Some(settings);
            self.manager.update_dirty();
        }
    }

    /// One of the chrome's actions, from a key binding with the modifiers
    /// `mask` (held, they keep the switcher open), or from the shell's
    /// socket (`None`: nothing held).
    pub(crate) fn chrome_action(&mut self, action: ChromeAction, mask: Option<u32>) {
        match mask {
            Some(mask) => self.chrome.bindings.fired(action, mask),
            None => self.chrome.bindings.forget_mask(action),
        }
        self.chrome.actions.push(action);
        self.manager.update_dirty();
    }

    /// The scenes' events: the main loop saw the stage's descriptor.
    pub(crate) fn chrome_wake(&mut self) {
        let Some(stage) = &mut self.chrome.stage else {
            return;
        };
        let events = stage.drain();
        for (scene, event) in events {
            self.chrome_event(scene, event);
        }
    }

    fn frame_of(&self, scene: SceneId) -> Option<WindowId> {
        self.chrome.frames.iter().find(|(_, f)| f.scene == scene).map(|(id, _)| *id)
    }

    fn chrome_event(&mut self, scene: SceneId, event: StageEvent) {
        if let StageEvent::Lost(error) = &event {
            if !self.chrome.lost_said {
                tracing::warn!("chrome: a scene stopped: {error}");
                self.chrome.lost_said = true;
            }
            return;
        }
        if let StageEvent::Cursor(name, shape) = event {
            self.chrome.input.set_cursor(name, shape);
            return;
        }
        let Some(id) = self.frame_of(scene) else {
            tracing::trace!("chrome: {event:?} from a scene that is not a frame");
            return;
        };
        let seat = self.chrome_seat();
        let maximized = self.model.window(id).is_some_and(|w| w.maximized);
        tracing::debug!("frame of window {}: {event:?}", id.0);
        match event {
            StageEvent::Close => {
                self.chrome.closes.push(id);
                self.manager.update_dirty();
            }
            StageEvent::Maximize => {
                let request = if maximized { Request::Unmaximize } else { Request::Maximize };
                self.pending.push(Pending::Input(Input::Request { id, request }));
                self.manager.update_dirty();
            }
            StageEvent::Minimize => {
                self.pending.push(Pending::Input(Input::Request {
                    id,
                    request: Request::Minimize,
                }));
                self.manager.update_dirty();
            }
            StageEvent::Fullscreen => {
                self.pending.push(Pending::Input(Input::Request {
                    id,
                    request: Request::Fullscreen { output: None },
                }));
                self.manager.update_dirty();
            }
            StageEvent::Move => {
                if let Some(seat) = seat
                    && self.chrome.input.arm_move(id)
                {
                    // The pointer is already far enough: start now.
                    self.start_frame_grab(id, seat, None);
                }
            }
            StageEvent::Resize(edges) => {
                if let Some(seat) = seat
                    && self.chrome.input.button_held_on_frame(id)
                {
                    self.start_frame_grab(id, seat, Some(edges));
                }
            }
            StageEvent::Menu => self.open_menu(id),
            StageEvent::Emitted(name, value) => tracing::debug!("frame {}: event {name} {value:?}", id.0),
            StageEvent::Cursor(..) | StageEvent::Lost(_) => {}
        }
    }

    /// A move (no edges) or a resize from the frame: a pointer operation of
    /// limen's, from the press (see `input.rs`).
    pub(crate) fn start_frame_grab(&mut self, id: WindowId, seat: SeatId, edges: Option<u32>) {
        let Some(from) = self.press_point(id) else {
            return;
        };
        let edges = edges.map(crate::stack::interact::Edges::from_bits);
        self.chrome.input.grab_started();
        self.pending.push(Pending::Input(Input::FrameGrab { id, seat, from, edges }));
        self.manager.update_dirty();
    }

    /// Where the left button went down on a window's frame, in global
    /// coordinates.
    fn press_point(&self, id: WindowId) -> Option<crate::geom::PointF> {
        let (x, y) = self.chrome.input.press_on(id)?;
        let pos = self.mirror.windows.get(&id)?.sent.position?;
        let off = self.chrome.frames.get(&id)?.offset?;
        Some(crate::geom::PointF::new(
            f64::from(pos.x + off.x) + x,
            f64::from(pos.y + off.y) + y,
        ))
    }

    // The update ---------------------------------------------------------------

    /// At the start of an update: new settings and theme, the actions of
    /// the switcher and the overview, frame requests.
    pub(crate) fn chrome_feed(&mut self) {
        if let Some(settings) = self.chrome.pending_settings.take() {
            self.chrome.metrics = Metrics::new(settings.title_height, self.chrome.appearance.font_size);
            self.chrome.settings = settings;
            // Every frame is drawn again with the new metrics.
            for f in self.chrome.frames.values_mut() {
                f.drawn = None;
            }
        }
        if let Some(appearance) = self.chrome.pending_appearance.take() {
            self.chrome.metrics = Metrics::new(self.chrome.settings.title_height, appearance.font_size);
            self.chrome.appearance = appearance;
            self.chrome.theme_changed = true;
            for f in self.chrome.frames.values_mut() {
                f.drawn = None;
            }
        }
        if !self.chrome.active() {
            // Nothing to show a switcher or an overview with: no bindings.
            self.chrome.actions.clear();
            return;
        }
        for action in std::mem::take(&mut self.chrome.actions) {
            match action {
                ChromeAction::SwitcherNext | ChromeAction::SwitcherPrevious => {
                    if self.chrome.overview.open {
                        continue;
                    }
                    self.close_menu();
                    let forward = action == ChromeAction::SwitcherNext;
                    let hold = self.chrome.bindings.hold_of(action);
                    let entries = self.switcher_entries();
                    let outcome = self.chrome.switcher.step(|| entries, forward, hold);
                    self.switcher_outcome(outcome);
                }
                ChromeAction::ToggleOverview => {
                    if self.chrome.overview.open {
                        self.leave_overview(None);
                    } else {
                        self.open_overview();
                    }
                }
            }
        }
        // The switcher may hold windows that are gone.
        let model = &self.model;
        let outcome = self.chrome.switcher.retain(|w| model.window(w).is_some());
        if outcome != switcher::Outcome::None {
            self.switcher_outcome(outcome);
        }
    }

    pub(crate) fn switcher_outcome(&mut self, outcome: switcher::Outcome) {
        match outcome {
            switcher::Outcome::Commit(id) => {
                self.pending.push(Pending::Input(Input::Command(Command::FocusWindow(id))));
                self.manager.update_dirty();
            }
            switcher::Outcome::Changed | switcher::Outcome::Cancel => self.manager.update_dirty(),
            switcher::Outcome::None => {}
        }
    }

    fn switcher_entries(&self) -> Vec<switcher::Entry> {
        let Some(output) = self
            .model
            .focused_output()
            .and_then(|o| self.model.outputs().iter().find(|x| x.id == o))
            .or_else(|| self.model.outputs().first())
        else {
            return Vec::new();
        };
        let Some(ws) = output.active_workspace() else {
            return Vec::new();
        };
        switcher::order(&ws.history, &ws.windows)
            .into_iter()
            .filter_map(|id| {
                let w = self.model.window(id)?;
                Some(switcher::Entry {
                    window: id,
                    title: w.info.title.clone().unwrap_or_default(),
                    app_id: w.info.app_id.clone().unwrap_or_default(),
                    minimized: w.minimized,
                })
            })
            .collect()
    }

    /// Decides each window's frame and turns the targets into inner boxes;
    /// lays the overview over them.
    pub(crate) fn chrome_prepare(&mut self, mut targets: Targets) -> Targets {
        let active = self.chrome.active();
        let mut decided = BTreeMap::new();
        for (id, target) in targets.windows.iter_mut() {
            let framed = active
                && self.mirror.windows.get(id).is_some_and(|w| {
                    let hint = w.decoration_hint.map(|h| match h {
                        DecorationHint::OnlyClient => Hint::OnlyClient,
                        DecorationHint::PrefersClient => Hint::PrefersClient,
                        DecorationHint::PrefersServer => Hint::PrefersServer,
                        DecorationHint::NoPreference => Hint::NoPreference,
                        _ => Hint::OnlyClient,
                    });
                    self.model
                        .window(*id)
                        .is_some_and(|mw| self.chrome.settings.wants_frame(&mw.info, hint))
                });
            let look = framed.then(|| {
                geometry::look(
                    LookState {
                        tiled: target.tiled,
                        maximized: target.maximized,
                        fullscreen: target.fullscreen,
                    },
                    self.chrome.settings.tiled,
                )
            });
            let insets = look.map_or(Insets::NONE, |l| Insets::of(l, &self.chrome.metrics));
            if let Some(rect) = &mut target.rect {
                *rect = insets.inner_rect(*rect);
            }
            decided.insert(*id, Decision { framed, look, insets });
        }
        self.chrome.decided = decided;
        if self.chrome.overview.open {
            self.lay_out_overview(&mut targets);
        }
        targets
    }

    /// After focus: frames, the menu, the switcher, the overview, the drop
    /// hint. Waits for the frames redrawn at a new size.
    pub(crate) fn chrome_sync(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        for id in std::mem::take(&mut self.chrome.closes) {
            if let Some(w) = self.mirror.windows.get(&id) {
                w.proxy.close();
            }
        }
        if self.chrome.active() {
            self.sync_frames(targets, qh);
            self.sync_overview(targets, qh);
            self.sync_menu(qh);
            self.sync_switcher(qh);
            self.sync_hint(qh);
            self.chrome.theme_changed = false;
        }
        for (id, d) in &self.chrome.decided {
            self.chrome.sent_insets.insert(*id, d.insets);
        }
        self.chrome.catching_up.retain_mut(|(id, t)| match t.poll() {
            None => true,
            Some(outcome) => {
                tracing::debug!("frame of window {}: caught up: {outcome:?}", id.0);
                false
            }
        });
        // Every redrawn frame is on the wire before the update finishes.
        let deadline = Instant::now() + frame_wait();
        for (id, mut ticket) in std::mem::take(&mut self.chrome.tickets) {
            let left = deadline.saturating_duration_since(Instant::now());
            let outcome = ticket.wait(left);
            tracing::trace!(
                "frame of window {}: {outcome:?} after {:.1} ms",
                id.0,
                (Instant::now() - (deadline - frame_wait())).as_secs_f64() * 1000.0
            );
            match outcome {
                Committed::Synced | Committed::Unchanged | Committed::Late => {}
                // Taken back: it catches up at the next update without
                // waiting (out of step for that while; retrying in step
                // could miss again and again on a slow renderer).
                Committed::TimedOut | Committed::Dropped => {
                    if let Some(f) = self.chrome.frames.get_mut(&id) {
                        f.drawn = None;
                        f.catch_up = true;
                        f.values.clear();
                    }
                    self.manager.update_dirty();
                }
            }
            if outcome != Committed::Synced && outcome != Committed::Unchanged {
                tracing::debug!("frame of window {}: {outcome:?}", id.0);
            }
        }
    }

    fn sync_frames(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        let ids: Vec<WindowId> = self.mirror.windows.keys().copied().collect();
        for id in ids {
            let Some(target) = targets.windows.get(&id) else {
                continue;
            };
            let decision = self.chrome.decided.get(&id).copied().unwrap_or_default();
            let window = &self.mirror.windows[&id];
            let Some(node) = window.node.clone() else {
                continue;
            };
            let proxy = window.proxy.clone();
            // Who draws the decorations.
            let sent = self.chrome.sent_mode.get(&id).copied();
            if sent != Some(decision.framed) && (decision.framed || sent.is_some()) {
                proxy.set_decoration_mode(if decision.framed { DecorationMode::Server } else { DecorationMode::Client });
                self.chrome.sent_mode.insert(id, decision.framed);
            }
            if !decision.framed {
                if self.chrome.frames.contains_key(&id) {
                    self.drop_frame(id);
                }
                if self.chrome.frames.get(&id).is_none()
                    && self.chrome.clip_instant.contains_key(&id)
                    && let Some(f) = self.chrome.decided.get(&id)
                    && !f.framed
                {
                    node.set_clip(0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0);
                    self.chrome.clip_instant.remove(&id);
                }
                continue;
            }
            let look = decision.look.unwrap_or(Look::None);
            if !self.chrome.frames.contains_key(&id) {
                self.make_frame(id, qh);
            }
            let scale = self.window_scale(id);
            let dims = self.mirror.windows[&id].dimensions;
            let title = self.mirror.windows[&id].title.clone().unwrap_or_default();
            let app_id = self.mirror.windows[&id].app_id.clone().unwrap_or_default();
            let focused = targets.focus == Some(id);
            let theme = if self.chrome.theme_changed { self.chrome.theme_values() } else { Vec::new() };
            let chrome = &mut self.chrome;
            let Some(frame) = chrome.frames.get_mut(&id) else {
                continue;
            };
            let Some(stage) = chrome.stage.as_mut() else {
                continue;
            };
            let Some(inner) = dims.filter(|d| d.w > 0 && d.h > 0) else {
                // Not committed yet: nothing to draw around.
                let values = changed(
                    &mut frame.values,
                    vec![Value::text("frame.title", title), Value::text("frame.app_id", app_id)],
                );
                stage.set(frame.scene, &values);
                continue;
            };
            let mut values = frame_values(
                &chrome.metrics,
                &chrome.settings.buttons,
                look,
                inner,
                &title,
                &app_id,
                target,
                focused,
            );
            values.extend(theme);
            let p = geometry::placement(look, &chrome.metrics, inner);
            if frame.offset != Some(p.offset) {
                frame.decoration.set_offset(p.offset.x, p.offset.y);
                frame.offset = Some(p.offset);
            }
            let now = shape(look, inner, scale);
            let values = changed(&mut frame.values, values);
            if frame.drawn != Some(now) {
                tracing::trace!("frame of window {}: redrawn round {}x{}", id.0, inner.w, inner.h);
                let size = (p.size.w as u32, p.size.h as u32);
                if std::mem::take(&mut frame.catch_up) {
                    let ticket = stage.resize(frame.scene, 0, size, scale, &values, None);
                    chrome.catching_up.push((id, ticket));
                } else {
                    let decoration = frame.decoration.clone();
                    let ticket = stage.resize(
                        frame.scene,
                        0,
                        size,
                        scale,
                        &values,
                        Some(Box::new(move || decoration.sync_next_commit())),
                    );
                    chrome.tickets.push((id, ticket));
                }
                frame.drawn = Some(now);
            } else if !values.is_empty() {
                stage.set(frame.scene, &values);
            }
            // The content's corners follow the frame's.
            let clip = geometry::clip(look, &chrome.metrics, inner);
            if frame.clip != clip {
                if chrome.clip_instant.insert(id, ()).is_none() {
                    node.set_motion_instant(Property::Clip);
                }
                match clip {
                    Some(c) => node.set_clip(
                        0,
                        0,
                        c.size.w,
                        c.size.h,
                        c.radii[0],
                        c.radii[1],
                        c.radii[2],
                        c.radii[3],
                    ),
                    None => node.set_clip(0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0),
                }
                frame.clip = clip;
            }
        }
    }

    fn make_frame(&mut self, id: WindowId, qh: &QueueHandle<Wm>) {
        let (Some(compositor), Some(window)) = (&self.chrome.compositor, self.mirror.windows.get(&id)) else {
            return;
        };
        let surface = compositor.create_surface(qh, ());
        let decoration = window.proxy.get_decoration(&surface, DecorationPlacement::Below, qh, ());
        let scale = self.window_scale(id);
        let theme = self.chrome.theme_values();
        let Some(stage) = self.chrome.stage.as_mut() else {
            return;
        };
        // A frame of 1 × 1 until the window has a size: its first real
        // size is then a change, committed with the update that reports it.
        let started = stage.start(
            Kind::Frame,
            vec![View {
                surface: surface.clone(),
                index: 0,
                size: (1, 1),
                scale,
            }],
            &theme,
        );
        match started {
            Ok(scene) => {
                tracing::debug!("frame for window {}", id.0);
                let mut values = BTreeMap::new();
                for v in theme {
                    values.insert(v.name().to_owned(), v);
                }
                self.chrome.frames.insert(
                    id,
                    Frame {
                        surface,
                        decoration,
                        scene,
                        drawn: None,
                        offset: None,
                        clip: None,
                        values,
                        catch_up: false,
                    },
                );
            }
            Err(e) => {
                tracing::warn!("chrome: no frame for window {}: {e}", id.0);
                decoration.destroy();
                surface.destroy();
                // Without its scene it would never get one: let the window
                // draw its own.
                self.chrome.settings.enabled = self.chrome.settings.enabled && !e.contains("wm/frame");
            }
        }
    }

    /// Lets go of a window's frame: the scene first, then the role and the
    /// surface.
    fn drop_frame(&mut self, id: WindowId) {
        if let Some(frame) = self.chrome.frames.remove(&id) {
            if let Some(stage) = self.chrome.stage.as_mut() {
                stage.stop(frame.scene);
            }
            frame.decoration.destroy();
            frame.surface.destroy();
            self.chrome.input.forget_frame(id);
        }
    }

    /// A window closed (or was destroyed): its frame goes, in any order
    /// with the window (limen makes the decoration inert when the window
    /// closes).
    pub(crate) fn chrome_forget(&mut self, id: WindowId) {
        self.drop_frame(id);
        self.chrome.decided.remove(&id);
        self.chrome.sent_insets.remove(&id);
        self.chrome.sent_mode.remove(&id);
        self.chrome.sent_scale.remove(&id);
        self.chrome.clip_instant.remove(&id);
        self.chrome.tickets.retain(|(w, _)| *w != id);
        self.chrome.catching_up.retain(|(w, _)| *w != id);
        if self.chrome.menu.as_ref().is_some_and(|m| m.window == id) {
            self.close_menu();
        }
    }

    /// Destroys everything, after `finished`.
    pub(crate) fn chrome_teardown(&mut self) {
        self.close_menu();
        self.destroy_switcher();
        self.destroy_overview_surfaces();
        self.destroy_hint();
        let ids: Vec<WindowId> = self.chrome.frames.keys().copied().collect();
        for id in ids {
            self.drop_frame(id);
        }
        self.chrome.input.teardown();
    }

    // Shell surfaces -------------------------------------------------------------

    /// A new shell surface with a scene on it: `sheets` surfaces of one
    /// scene, the first returned as a [`Shell`], the others as plain
    /// (surface, shell, node).
    fn make_shells(
        &mut self,
        kind: Kind,
        rects: &[IRect],
        scale: f64,
        values: &[Value],
        qh: &QueueHandle<Wm>,
    ) -> Option<(Shell, Vec<(WlSurface, LimenShellSurfaceV1, LimenNodeV1)>)> {
        let compositor = self.chrome.compositor.as_ref()?;
        let mut made = Vec::new();
        for _ in rects {
            let surface = compositor.create_surface(qh, ());
            let shell = self.manager.get_shell_surface(&surface, qh, ());
            let node = shell.get_node(qh, ());
            made.push((surface, shell, node));
        }
        let views = made
            .iter()
            .zip(rects)
            .enumerate()
            .map(|(i, ((surface, _, _), r))| View {
                surface: surface.clone(),
                index: i,
                size: (r.w.max(1) as u32, r.h.max(1) as u32),
                scale,
            })
            .collect();
        let mut all = self.chrome.theme_values();
        all.extend_from_slice(values);
        let stage = self.chrome.stage.as_mut()?;
        match stage.start(kind, views, &all) {
            Ok(scene) => {
                let mut rest = made.into_iter();
                let (surface, shell, node) = rest.next()?;
                let mut sent = BTreeMap::new();
                for v in all {
                    sent.insert(v.name().to_owned(), v);
                }
                Some((
                    Shell {
                        surface,
                        shell,
                        node,
                        scene,
                        rect: rects[0],
                        placed: None,
                        values: sent,
                    },
                    rest.collect(),
                ))
            }
            Err(e) => {
                tracing::warn!("chrome: cannot show {}: {e}", kind.path());
                for (surface, shell, node) in made {
                    node.destroy();
                    shell.destroy();
                    surface.destroy();
                }
                None
            }
        }
    }

    fn destroy_shell(&mut self, shell: Shell) {
        if let Some(stage) = self.chrome.stage.as_mut() {
            stage.stop(shell.scene);
        }
        shell.node.destroy();
        shell.shell.destroy();
        shell.surface.destroy();
    }

    /// Gives the keyboard to one of metator's shell surfaces.
    fn focus_shell(&mut self, shell: &LimenShellSurfaceV1) {
        for seat in self.mirror.seats.values_mut() {
            seat.proxy.focus_shell_surface(shell);
        }
    }

    /// Gives the keyboard back to the focused window at the next update.
    fn unfocus_shell(&mut self) {
        for seat in self.mirror.seats.values_mut() {
            seat.sent_focus = None;
        }
        self.manager.update_dirty();
    }

    fn place_shell(shell: &mut Shell, rect: IRect) {
        if shell.placed != Some(rect.origin()) {
            if shell.placed.is_none() {
                shell.node.set_motion_instant(Property::Position | Property::Size);
            }
            shell.node.set_position(rect.x, rect.y);
            shell.placed = Some(rect.origin());
        }
        shell.rect = rect;
    }

    // The window menu -----------------------------------------------------------

    fn open_menu(&mut self, id: WindowId) {
        if !self.chrome.active() {
            return;
        }
        let Some(window) = self.model.window(id) else {
            return;
        };
        let ws = window.workspace;
        let (above, below) = self
            .model
            .output_of(ws)
            .and_then(|o| o.workspaces.iter().position(|w| w.id == ws).map(|i| (i > 0, i + 1 < o.workspaces.len())))
            .unwrap_or((false, false));
        let items = menu::items(
            window.maximized,
            window.floating,
            self.model.mode() == Mode::Tiling,
            above,
            below,
        );
        let anchor = self.chrome.input.pointer_on_frame(id).map(|(x, y)| (x.round() as i32, y.round() as i32));
        let serial = self.chrome.input.press_serial();
        // Where the pointer is on the frame, in global coordinates.
        let at = self.chrome.input.pointer_on_frame(id).and_then(|(x, y)| {
            let pos = self.mirror.windows.get(&id)?.sent.position?;
            let off = self.chrome.frames.get(&id)?.offset?;
            Some(Point::new(pos.x + off.x + x.round() as i32, pos.y + off.y + y.round() as i32))
        });
        let Some(at) = at else {
            return;
        };
        let area = self
            .model
            .output_of(ws)
            .map(|o| o.area)
            .unwrap_or(IRect::new(at.x, at.y, 400, 400));
        let card = menu::Card::menu(self.chrome.appearance.font_size);
        let rect = menu::place(at, card.size(items.len()), area);
        if self.chrome.menu.is_some() {
            self.close_menu();
        }
        self.chrome.menu = Some(Menu {
            window: id,
            items,
            selected: None,
            card,
            shell: None,
            popup: None,
            anchor: anchor.unwrap_or_default(),
            serial,
            rect,
            focused: false,
        });
        self.manager.update_dirty();
    }

    pub(crate) fn close_menu(&mut self) {
        if let Some(mut m) = self.chrome.menu.take() {
            if let Some(shell) = m.shell.take() {
                self.destroy_shell(shell);
            }
            if let Some(p) = m.popup.take() {
                // The scene lets go of the surface first; destroying the
                // popup ends its grab.
                if let (Some(stage), Some(scene)) = (self.chrome.stage.as_mut(), p.scene) {
                    stage.stop(scene);
                }
                p.popup.destroy();
                p.xdg_surface.destroy();
                p.surface.destroy();
            }
            if m.focused {
                self.unfocus_shell();
            }
            self.manager.update_dirty();
        }
    }

    fn menu_values(m: &Menu) -> Vec<Value> {
        let mut v = vec![
            Value::fact("menu.count", m.items.len()),
            Value::fact("menu.sel", m.selected.map_or(-1, |s| s as i64)),
            Value::fact("menu.w", m.card.width),
            Value::fact("menu.row", m.card.row),
            Value::fact("menu.pad", m.card.pad),
        ];
        for (i, item) in m.items.iter().enumerate() {
            v.push(Value::text(format!("menu.{i}.label"), item.label()));
            v.push(Value::fact(format!("menu.{i}.danger"), item.danger()));
        }
        v
    }

    fn sync_menu(&mut self, qh: &QueueHandle<Wm>) {
        let Some(m) = &self.chrome.menu else {
            return;
        };
        let decoration = self.chrome.frames.get(&m.window).map(|f| f.decoration.clone());
        if let (Some(wm_base), Some(decoration), Some(seat)) =
            (self.chrome.wm_base.clone(), decoration, self.chrome.input.wl_seat())
        {
            self.sync_menu_popup(&wm_base, &decoration, &seat, qh);
            return;
        }
        let rect = m.rect;
        let values = Self::menu_values(m);
        let scale = self.window_scale(m.window);
        if m.shell.is_none() {
            let made = self.make_shells(Kind::Menu, &[rect], scale, &values, qh);
            let Some(m) = self.chrome.menu.as_mut() else {
                return;
            };
            match made {
                Some((shell, _)) => m.shell = Some(shell),
                None => {
                    self.chrome.menu = None;
                    return;
                }
            }
        }
        let Some(m) = self.chrome.menu.as_mut() else {
            return;
        };
        let shell = m.shell.as_mut().expect("made above");
        Self::place_shell(shell, rect);
        shell.node.place_top();
        let values = changed(&mut shell.values, values);
        if let Some(stage) = self.chrome.stage.as_mut() {
            stage.set(shell.scene, &values);
        }
        if !m.focused {
            m.focused = true;
            let s = shell.shell.clone();
            self.focus_shell(&s);
        }
    }

    /// The window menu as a popup of the frame: made once, its scene
    /// started once its first configure is acked
    /// ([`Wm::menu_popup_configured`]), its values kept up to date.
    fn sync_menu_popup(&mut self, wm_base: &XdgWmBase, decoration: &LimenDecorationV1, seat: &WlSeat, qh: &QueueHandle<Wm>) {
        let Some(compositor) = self.chrome.compositor.clone() else {
            return;
        };
        let values = Self::menu_values(self.chrome.menu.as_ref().expect("checked"));
        let m = self.chrome.menu.as_mut().expect("checked");
        if m.popup.is_none() {
            let size = m.card.size(m.items.len());
            let surface = compositor.create_surface(qh, ());
            let xdg_surface = wm_base.get_xdg_surface(&surface, qh, ());
            let positioner = wm_base.create_positioner(qh, ());
            positioner.set_size(size.w, size.h);
            positioner.set_anchor_rect(m.anchor.0, m.anchor.1, 1, 1);
            positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
            positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
            positioner.set_constraint_adjustment(
                xdg_positioner::ConstraintAdjustment::SlideX
                    | xdg_positioner::ConstraintAdjustment::SlideY
                    | xdg_positioner::ConstraintAdjustment::FlipY,
            );
            let popup = xdg_surface.get_popup(None, &positioner, qh, ());
            positioner.destroy();
            decoration.get_popup(&popup);
            // The keyboard, and dismissal by a press elsewhere.
            popup.grab(seat, m.serial);
            surface.commit();
            m.popup = Some(PopupMenu {
                surface,
                xdg_surface,
                popup,
                size: None,
                scene: None,
                values: BTreeMap::new(),
            });
            return;
        }
        let p = m.popup.as_mut().expect("checked");
        if let Some(scene) = p.scene {
            let values = changed(&mut p.values, values);
            if let Some(stage) = self.chrome.stage.as_mut() {
                stage.set(scene, &values);
            }
        }
    }

    /// The popup's configure was acked: its scene starts at that size.
    fn menu_popup_configured(&mut self, xdg_surface: &XdgSurface) {
        let Some(m) = self.chrome.menu.as_ref() else {
            return;
        };
        let Some(p) = m.popup.as_ref().filter(|p| &p.xdg_surface == xdg_surface) else {
            return;
        };
        if p.scene.is_some() {
            return;
        }
        let (w, h) = p.size.unwrap_or_else(|| {
            let s = m.card.size(m.items.len());
            (s.w, s.h)
        });
        let surface = p.surface.clone();
        let scale = self.window_scale(m.window);
        let mut values = self.chrome.theme_values();
        values.extend(Self::menu_values(m));
        let Some(stage) = self.chrome.stage.as_mut() else {
            return;
        };
        let view = View {
            surface,
            index: 0,
            size: (w.max(1) as u32, h.max(1) as u32),
            scale,
        };
        match stage.start(Kind::Menu, vec![view], &values) {
            Ok(scene) => {
                let p = self.chrome.menu.as_mut().and_then(|m| m.popup.as_mut()).expect("checked");
                p.scene = Some(scene);
                for v in values {
                    p.values.insert(v.name().to_owned(), v);
                }
            }
            Err(e) => {
                tracing::warn!("chrome: cannot show the window menu: {e}");
                self.close_menu();
            }
        }
    }

    /// A menu entry was chosen.
    pub(crate) fn menu_pick(&mut self, index: usize) {
        let Some(m) = &self.chrome.menu else {
            return;
        };
        let (id, Some(item)) = (m.window, m.items.get(index).copied()) else {
            return;
        };
        self.close_menu();
        self.pending.push(Pending::Input(Input::WindowClicked { id }));
        let input = match item {
            menu::Item::Minimize => Some(Input::Request {
                id,
                request: Request::Minimize,
            }),
            menu::Item::Maximize => Some(Input::Request {
                id,
                request: Request::Maximize,
            }),
            menu::Item::Restore => Some(Input::Request {
                id,
                request: Request::Unmaximize,
            }),
            menu::Item::Fullscreen => Some(Input::Request {
                id,
                request: Request::Fullscreen { output: None },
            }),
            menu::Item::Float | menu::Item::Tile => Some(Input::Command(Command::ToggleFloating)),
            menu::Item::WorkspaceUp => Some(Input::Command(Command::MoveWindowToWorkspace(Vertical::Up))),
            menu::Item::WorkspaceDown => Some(Input::Command(Command::MoveWindowToWorkspace(Vertical::Down))),
            menu::Item::Close => {
                self.chrome.closes.push(id);
                None
            }
        };
        if let Some(input) = input {
            self.pending.push(Pending::Input(input));
        }
        self.manager.update_dirty();
    }

    pub(crate) fn menu_select(&mut self, selected: Option<usize>) {
        if let Some(m) = self.chrome.menu.as_mut()
            && m.selected != selected
        {
            m.selected = selected;
            self.manager.update_dirty();
        }
    }

    pub(crate) fn menu_key(&mut self, key: keys::Key) {
        let Some(m) = &self.chrome.menu else {
            return;
        };
        let n = m.items.len();
        let sel = m.selected;
        match key {
            keys::Key::Escape => self.close_menu(),
            keys::Key::Return | keys::Key::Space => {
                if let Some(i) = sel {
                    self.menu_pick(i);
                }
            }
            keys::Key::Down | keys::Key::Tab => self.menu_select(Some(sel.map_or(0, |s| (s + 1) % n))),
            keys::Key::Up => self.menu_select(Some(sel.map_or(n - 1, |s| (s + n - 1) % n))),
            keys::Key::Home => self.menu_select(Some(0)),
            keys::Key::End => self.menu_select(Some(n - 1)),
            _ => {}
        }
    }

    // The switcher --------------------------------------------------------------

    fn switcher_card(&self) -> menu::Card {
        menu::Card::switcher(self.chrome.appearance.font_size)
    }

    fn switcher_area(&self) -> Option<(crate::model::OutputId, IRect)> {
        let o = self.model.focused_output()?;
        self.model.outputs().iter().find(|x| x.id == o).map(|x| (x.id, x.area))
    }

    /// How many rows fit on the output, and the first one shown.
    fn switcher_rows(&self, area: IRect) -> (usize, usize) {
        let card = self.switcher_card();
        let fit = ((area.h - 96 - 2 * card.pad) / card.row).max(1) as usize;
        let n = self.chrome.switcher.entries().len();
        let first = menu::first_shown(n, fit, self.chrome.switcher.selected().unwrap_or(0));
        (fit.min(n), first)
    }

    pub(crate) fn switcher_rect(&self) -> Option<IRect> {
        let (_, area) = self.switcher_area()?;
        let card = self.switcher_card();
        let (rows, _) = self.switcher_rows(area);
        let size = card.size(rows);
        Some(IRect::new(area.x + (area.w - size.w) / 2, area.y + (area.h - size.h) / 2, size.w, size.h))
    }

    fn sync_switcher(&mut self, qh: &QueueHandle<Wm>) {
        if !self.chrome.switcher.is_open() {
            self.destroy_switcher();
            return;
        }
        let (Some(rect), Some((output, area))) = (self.switcher_rect(), self.switcher_area()) else {
            return;
        };
        let card = self.switcher_card();
        let (rows, first) = self.switcher_rows(area);
        let entries = self.chrome.switcher.entries();
        let selected = self.chrome.switcher.selected().unwrap_or(0);
        let mut values = vec![
            Value::fact("sw.count", rows),
            Value::fact("sw.sel", selected as i64 - first as i64),
            Value::fact("sw.w", card.width),
            Value::fact("sw.row", card.row),
            Value::fact("sw.pad", card.pad),
            Value::fact("sw.total", entries.len()),
        ];
        for (i, e) in entries.iter().skip(first).take(rows).enumerate() {
            let title = if e.title.is_empty() { e.app_id.clone() } else { e.title.clone() };
            values.push(Value::text(format!("sw.{i}.title"), title));
            values.push(Value::text(format!("sw.{i}.app"), e.app_id.clone()));
            values.push(Value::fact(format!("sw.{i}.minimized"), e.minimized));
        }
        let scale = self.output_scale(output);
        if self.chrome.switcher_shell.is_none() {
            match self.make_shells(Kind::Switcher, &[rect], scale, &values, qh) {
                Some((shell, _)) => self.chrome.switcher_shell = Some(shell),
                None => {
                    self.chrome.switcher.cancel();
                    return;
                }
            }
        }
        let shell = self.chrome.switcher_shell.as_mut().expect("made above");
        let resize = shell.rect.size() != rect.size();
        Self::place_shell(shell, rect);
        shell.node.place_top();
        let values = changed(&mut shell.values, values);
        if let Some(stage) = self.chrome.stage.as_mut() {
            if resize {
                let shell_proxy = shell.shell.clone();
                let t = stage.resize(
                    shell.scene,
                    0,
                    (rect.w as u32, rect.h as u32),
                    scale,
                    &values,
                    Some(Box::new(move || shell_proxy.sync_next_commit())),
                );
                self.chrome.tickets.push((WindowId(0), t));
            } else {
                stage.set(shell.scene, &values);
            }
        }
        let shell_node = shell.node.clone();
        if !self.chrome.switcher_focused {
            self.chrome.switcher_focused = true;
            let s = shell.shell.clone();
            self.focus_shell(&s);
        }
        // Live thumbnails where the scene leaves a square for each row's
        // icon: the window's own content (a view of it), fitted into the
        // square, above the card.
        let shown: Vec<(usize, WindowId)> = self
            .chrome
            .switcher
            .entries()
            .iter()
            .skip(first)
            .take(rows)
            .enumerate()
            .map(|(i, e)| (i, e.window))
            .collect();
        let mut keep = Vec::new();
        for (i, id) in shown {
            let Some(window) = self.mirror.windows.get(&id) else {
                continue;
            };
            let Some(content) = window.dimensions.filter(|d| d.w > 0 && d.h > 0) else {
                continue;
            };
            let thumb = switcher::thumbnail(&card, rect, i, content);
            keep.push(id);
            let thumb_state = self.chrome.thumbs.entry(id).or_insert_with(|| {
                let view = window.proxy.get_view(qh, ());
                let node = view.get_node(qh, ());
                node.set_motion_instant(Property::all());
                Thumb {
                    view,
                    node,
                    placed: None,
                }
            });
            if thumb_state.placed != Some(thumb) {
                thumb_state.node.set_position(thumb.x, thumb.y);
                thumb_state.node.set_size(thumb.w, thumb.h);
                let r = switcher::THUMB_RADIUS;
                thumb_state.node.set_clip(0, 0, thumb.w, thumb.h, r, r, r, r);
                thumb_state.placed = Some(thumb);
            }
            thumb_state.node.place_above(&shell_node);
        }
        let gone: Vec<WindowId> = self.chrome.thumbs.keys().filter(|w| !keep.contains(w)).copied().collect();
        for id in gone {
            if let Some(t) = self.chrome.thumbs.remove(&id) {
                t.node.destroy();
                t.view.destroy();
            }
        }
    }

    fn destroy_switcher(&mut self) {
        for (_, t) in std::mem::take(&mut self.chrome.thumbs) {
            t.node.destroy();
            t.view.destroy();
        }
        if let Some(shell) = self.chrome.switcher_shell.take() {
            self.destroy_shell(shell);
        }
        if std::mem::take(&mut self.chrome.switcher_focused) {
            self.unfocus_shell();
        }
    }

    /// The row of the switcher at a point of its card.
    pub(crate) fn switcher_row_at(&self, x: f64, y: f64) -> Option<usize> {
        let (_, area) = self.switcher_area()?;
        let (rows, first) = self.switcher_rows(area);
        self.switcher_card().row_at(rows, x, y).map(|r| r + first)
    }

    // The overview --------------------------------------------------------------

    fn open_overview(&mut self) {
        let Some(output) = self.model.focused_output().or_else(|| self.model.outputs().first().map(|o| o.id)) else {
            return;
        };
        self.close_menu();
        self.chrome.switcher.cancel();
        self.chrome.overview_output = Some(output);
        let grid = self.overview_grid(output);
        self.chrome.overview.open(grid, self.model.focus());
        self.motion_for_overview();
        self.manager.update_dirty();
    }

    /// Leaves the overview, focusing a window if one was picked.
    pub(crate) fn leave_overview(&mut self, pick: Option<WindowId>) {
        if !self.chrome.overview.open {
            return;
        }
        self.chrome.overview.close();
        self.chrome.overview_output = None;
        if let Some(id) = pick {
            self.pending.push(Pending::Input(Input::Command(Command::FocusWindow(id))));
        }
        self.motion_for_overview();
        self.manager.update_dirty();
    }

    /// With reduced motion, the windows go to and from the grid without
    /// flying: their position and scale change at once in this update and
    /// get their spring back in the next one.
    fn motion_for_overview(&mut self) {
        if !self.chrome.appearance.reduced_motion {
            return;
        }
        let Some(ws) = self
            .chrome
            .overview_output
            .or(self.model.focused_output())
            .and_then(|o| self.model.outputs().iter().find(|x| x.id == o))
            .and_then(|o| o.active_workspace())
        else {
            return;
        };
        // Sent in this update's sync (motion is update state).
        self.chrome.restore_motion.extend(ws.windows.iter().copied());
    }

    fn overview_grid(&self, output: crate::model::OutputId) -> overview::Grid {
        let Some(o) = self.model.outputs().iter().find(|x| x.id == output) else {
            return overview::Grid::default();
        };
        let Some(ws) = o.active_workspace() else {
            return overview::Grid::default();
        };
        let mut order = ws.layout().windows();
        order.extend(ws.windows.iter().filter(|w| !order.contains(w)).copied().collect::<Vec<_>>());
        let items: Vec<overview::Item> = order
            .into_iter()
            .filter(|id| ws.windows.contains(id))
            .filter_map(|id| {
                let w = self.model.window(id)?;
                let size = self
                    .model
                    .shown_rect(id)
                    .map(|r| r.size())
                    .or(w.size)
                    .unwrap_or(Size::new(400, 300));
                Some(overview::Item { window: id, size })
            })
            .collect();
        let m = overview::Metrics::new(self.chrome.appearance.font_size);
        overview::layout(o.area, &items, o.workspaces.len(), &m)
    }

    /// Puts the windows of the overview's workspace on its grid.
    fn lay_out_overview(&mut self, targets: &mut Targets) {
        let Some(output) = self.chrome.overview_output else {
            return;
        };
        let grid = self.overview_grid(output);
        self.chrome.overview.relayout(grid);
        let ws_windows: Vec<WindowId> = self
            .model
            .outputs()
            .iter()
            .find(|o| o.id == output)
            .and_then(|o| o.active_workspace())
            .map(|w| w.windows.clone())
            .unwrap_or_default();
        for id in ws_windows {
            let Some(target) = targets.windows.get_mut(&id) else {
                continue;
            };
            match self.chrome.overview.grid.cells.iter().find(|c| c.window == id) {
                Some(cell) => {
                    let insets = self.chrome.decided.get(&id).map_or(Insets::NONE, |d| d.insets);
                    let x = f64::from(cell.rect.x) + f64::from(insets.left) * cell.scale;
                    let y = f64::from(cell.rect.y) + f64::from(insets.top) * cell.scale;
                    if let Some(rect) = &mut target.rect {
                        rect.x = x.round() as i32;
                        rect.y = y.round() as i32;
                    }
                    target.visible = true;
                }
                None => target.visible = false,
            }
        }
    }

    fn overview_values(&self, origin: Point) -> Vec<Value> {
        let o = &self.chrome.overview;
        let mut v = vec![
            Value::fact("ov.count", o.grid.cells.len()),
            Value::fact("ov.sel", o.selected),
            Value::fact("ov.hover", o.hovered.map_or(-1, |h| h as i64)),
            Value::fact("ov.open", true),
        ];
        for (i, c) in o.grid.cells.iter().enumerate() {
            let (title, app) = self
                .model
                .window(c.window)
                .map(|w| (w.info.title.clone().unwrap_or_default(), w.info.app_id.clone().unwrap_or_default()))
                .unwrap_or_default();
            v.push(Value::fact(format!("ov.{i}.x"), c.rect.x - origin.x));
            v.push(Value::fact(format!("ov.{i}.y"), c.rect.y - origin.y));
            v.push(Value::fact(format!("ov.{i}.w"), c.rect.w));
            v.push(Value::fact(format!("ov.{i}.h"), c.rect.h));
            v.push(Value::fact(format!("ov.{i}.ly"), c.label.y - origin.y));
            v.push(Value::fact(format!("ov.{i}.lx"), c.label.x - origin.x));
            v.push(Value::fact(format!("ov.{i}.lw"), c.label.w));
            v.push(Value::text(format!("ov.{i}.title"), if title.is_empty() { app.clone() } else { title }));
            v.push(Value::text(format!("ov.{i}.app"), app));
        }
        let output = self
            .chrome
            .overview_output
            .and_then(|id| self.model.outputs().iter().find(|o| o.id == id));
        let active = output.map_or(0, |o| o.active);
        v.push(Value::fact("ws.count", o.grid.strip.len()));
        v.push(Value::fact("ws.active", active));
        for (k, r) in o.grid.strip.iter().enumerate() {
            let windows = output.and_then(|o| o.workspaces.get(k)).map_or(0, |w| w.windows.len());
            v.push(Value::fact(format!("ws.{k}.x"), r.x - origin.x));
            v.push(Value::fact(format!("ws.{k}.y"), r.y - origin.y));
            v.push(Value::fact(format!("ws.{k}.w"), r.w));
            v.push(Value::fact(format!("ws.{k}.h"), r.h));
            v.push(Value::fact(format!("ws.{k}.windows"), windows));
        }
        v
    }

    fn sync_overview(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        // With reduced motion the windows go to the grid and back without
        // flying: instant in this update, their springs again in the next.
        let instant = std::mem::take(&mut self.chrome.restore_motion);
        let spring = motion::WINDOW;
        for id in std::mem::take(&mut self.chrome.springs_due) {
            if instant.contains(&id) {
                continue;
            }
            if let Some(node) = self.mirror.windows.get(&id).and_then(|w| w.node.as_ref()) {
                node.set_motion_spring(
                    Property::Position | Property::Size | Property::Scale,
                    spring.stiffness,
                    spring.damping_ratio,
                );
            }
        }
        for id in &instant {
            if let Some(node) = self.mirror.windows.get(id).and_then(|w| w.node.as_ref()) {
                node.set_motion_instant(Property::Position | Property::Scale);
            }
        }
        if !instant.is_empty() {
            self.chrome.springs_due = instant.clone();
            self.manager.update_dirty();
        }
        let open = self.chrome.overview.open;
        for (id, window) in &self.mirror.windows {
            let Some(node) = &window.node else {
                continue;
            };
            let scale = self
                .chrome
                .overview
                .grid
                .cells
                .iter()
                .find(|c| open && c.window == *id)
                .map_or(1.0, |c| c.scale);
            let sent = self.chrome.sent_scale.get(id).copied();
            if (scale - sent.unwrap_or(1.0)).abs() > 1e-4 {
                if sent.is_none() && !instant.contains(id) {
                    // The scale moves like the rest of the window.
                    node.set_motion_spring(Property::Scale, spring.stiffness, spring.damping_ratio);
                }
                node.set_scale(scale);
                self.chrome.sent_scale.insert(*id, scale);
            }
        }
        let _ = targets;

        if !self.chrome.overview.open {
            self.destroy_overview_surfaces();
            return;
        }
        let Some(output) = self.chrome.overview_output else {
            return;
        };
        let Some(geometry) = self.model.outputs().iter().find(|o| o.id == output).map(|o| o.geometry) else {
            self.leave_overview(None);
            return;
        };
        let mut values = self.overview_values(geometry.origin());
        values.push(Value::fact("ov.w", geometry.w));
        values.push(Value::fact("ov.h", geometry.h));
        let scale = self.output_scale(output);
        if self.chrome.overview_surfaces.is_none() {
            let back_values = [
                Value::fact("ov.layer", "backdrop"),
                Value::fact("ov.w", geometry.w),
                Value::fact("ov.h", geometry.h),
            ];
            let back = self.make_shells(Kind::Overview, &[geometry], scale, &back_values, qh);
            let mut over_values = vec![Value::fact("ov.layer", "overlay")];
            over_values.extend(values.iter().cloned());
            let over = self.make_shells(Kind::Overview, &[geometry], scale, &over_values, qh);
            match (back, over) {
                (Some((backdrop, _)), Some((overlay, _))) => {
                    self.chrome.overview_surfaces = Some(OverviewSurfaces {
                        backdrop,
                        overlay,
                        focused: false,
                    });
                }
                (back, over) => {
                    for (shell, _) in back.into_iter().chain(over) {
                        self.destroy_shell(shell);
                    }
                    self.chrome.overview.close();
                    return;
                }
            }
        }
        let s = self.chrome.overview_surfaces.as_mut().expect("made above");
        Self::place_shell(&mut s.backdrop, geometry);
        s.backdrop.node.place_bottom();
        Self::place_shell(&mut s.overlay, geometry);
        s.overlay.node.place_top();
        let values = changed(&mut s.overlay.values, values);
        if let Some(stage) = self.chrome.stage.as_mut() {
            stage.set(s.overlay.scene, &values);
        }
        if !s.focused {
            s.focused = true;
            let shell = s.overlay.shell.clone();
            self.focus_shell(&shell);
        }
    }

    fn destroy_overview_surfaces(&mut self) {
        if let Some(s) = self.chrome.overview_surfaces.take() {
            self.destroy_shell(s.backdrop);
            self.destroy_shell(s.overlay);
            if s.focused {
                self.unfocus_shell();
            }
        }
    }

    pub(crate) fn overview_outcome(&mut self, outcome: overview::Outcome) {
        match outcome {
            overview::Outcome::None => {}
            overview::Outcome::Changed => self.manager.update_dirty(),
            overview::Outcome::Pick(id) => self.leave_overview(Some(id)),
            overview::Outcome::Leave => self.leave_overview(None),
            overview::Outcome::Workspace(k) => {
                self.pending
                    .push(Pending::Input(Input::Command(Command::FocusWorkspace(k + 1))));
                self.manager.update_dirty();
            }
        }
    }

    /// The overview's origin on screen (its output's top-left corner).
    pub(crate) fn overview_origin(&self) -> Option<Point> {
        let output = self.chrome.overview_output?;
        self.model.outputs().iter().find(|o| o.id == output).map(|o| o.geometry.origin())
    }

    // The drop hint -------------------------------------------------------------

    fn sync_hint(&mut self, qh: &QueueHandle<Wm>) {
        let drop = self
            .model
            .grab()
            .filter(|g| g.tiled && !g.is_resize())
            .and_then(|g| g.hint.map(|h| (g.window, h)));
        let Some((window, drop)) = drop else {
            if self.chrome.hint.is_some() {
                // Faded out by the scene, then gone at the next update.
                let gone = self.chrome.hint.as_ref().is_some_and(|h| {
                    h.values.get("hint.on") == Some(&Value::fact("hint.on", false))
                });
                if gone {
                    self.destroy_hint();
                } else if let Some(h) = self.chrome.hint.as_mut() {
                    let values = changed(&mut h.values, vec![Value::fact("hint.on", false)]);
                    if let Some(stage) = self.chrome.stage.as_mut() {
                        stage.set(h.scene, &values);
                    }
                    self.manager.update_dirty();
                }
            }
            return;
        };
        let Some(output) = self.model.outputs().iter().find(|o| o.id == drop.output) else {
            return;
        };
        let geometry = output.geometry;
        // The layout's hint is a thin line between columns or windows; the
        // bar is at least 16 px thick, centred on it.
        let r = drop.hint.rect.round();
        let (w, h) = (r.w.max(16), r.h.max(16));
        let values = vec![
            Value::fact("hint.on", true),
            Value::fact("hint.x", r.x + r.w / 2 - w / 2 - geometry.x),
            Value::fact("hint.y", r.y + r.h / 2 - h / 2 - geometry.y),
            Value::fact("hint.w", w),
            Value::fact("hint.h", h),
        ];
        let scale = self.output_scale(drop.output);
        if self.chrome.hint.as_ref().is_some_and(|h| h.rect != geometry) {
            self.destroy_hint();
        }
        if self.chrome.hint.is_none() {
            match self.make_shells(Kind::Hint, &[geometry], scale, &values, qh) {
                Some((shell, _)) => self.chrome.hint = Some(shell),
                None => return,
            }
        }
        let h = self.chrome.hint.as_mut().expect("made above");
        Self::place_shell(h, geometry);
        // Above the other windows, below the one being dragged.
        match self.mirror.windows.get(&window).and_then(|w| w.node.as_ref()) {
            Some(node) => h.node.place_below(node),
            None => h.node.place_top(),
        }
        let values = changed(&mut h.values, values);
        if let Some(stage) = self.chrome.stage.as_mut() {
            stage.set(h.scene, &values);
        }
    }

    fn destroy_hint(&mut self) {
        if let Some(h) = self.chrome.hint.take() {
            self.destroy_shell(h);
        }
    }

    /// Which of metator's surfaces this is.
    pub(crate) fn owner_of(&self, surface: &WlSurface) -> Option<input::Owner> {
        if let Some((id, _)) = self.chrome.frames.iter().find(|(_, f)| &f.surface == surface) {
            return Some(input::Owner::Frame(*id));
        }
        if let Some(m) = &self.chrome.menu
            && (m.shell.as_ref().is_some_and(|s| &s.surface == surface)
                || m.popup.as_ref().is_some_and(|p| &p.surface == surface))
        {
            return Some(input::Owner::Menu);
        }
        if self.chrome.switcher_shell.as_ref().is_some_and(|s| &s.surface == surface) {
            return Some(input::Owner::Switcher);
        }
        if let Some(s) = &self.chrome.overview_surfaces {
            if &s.overlay.surface == surface {
                return Some(input::Owner::Overview);
            }
            if &s.backdrop.surface == surface {
                return Some(input::Owner::Backdrop);
            }
        }
        if self.chrome.hint.as_ref().is_some_and(|s| &s.surface == surface) {
            return Some(input::Owner::Hint);
        }
        None
    }

    /// The scene and sheet of an owner, to hand it input.
    pub(crate) fn scene_of(&self, owner: input::Owner) -> Option<(SceneId, usize)> {
        match owner {
            input::Owner::Frame(id) => self.chrome.frames.get(&id).map(|f| (f.scene, 0)),
            input::Owner::Menu => {
                let m = self.chrome.menu.as_ref()?;
                m.shell
                    .as_ref()
                    .map(|s| s.scene)
                    .or(m.popup.as_ref().and_then(|p| p.scene))
                    .map(|s| (s, 0))
            }
            input::Owner::Switcher => self.chrome.switcher_shell.as_ref().map(|s| (s.scene, 0)),
            input::Owner::Overview => self.chrome.overview_surfaces.as_ref().map(|s| (s.overlay.scene, 0)),
            input::Owner::Backdrop => self.chrome.overview_surfaces.as_ref().map(|s| (s.backdrop.scene, 0)),
            input::Owner::Hint => self.chrome.hint.as_ref().map(|s| (s.scene, 0)),
        }
    }

    /// A press anywhere outside the menu closes it.
    pub(crate) fn chrome_press_elsewhere(&mut self, on: Option<input::Owner>) {
        if self.chrome.menu.is_some() && on != Some(input::Owner::Menu) {
            self.close_menu();
        }
    }

    /// A window was clicked (`window_interaction`): menus close, the switcher
    /// gives up.
    pub(crate) fn chrome_window_clicked(&mut self) {
        if self.chrome.menu.is_some() {
            self.close_menu();
        }
        if self.chrome.switcher.is_open() {
            let o = self.chrome.switcher.cancel();
            self.switcher_outcome(o);
        }
        // A live window clicked before the overlay took the pointer (its
        // first frame not shown yet): that one is chosen.
        if self.chrome.overview.open {
            self.leave_overview(None);
        }
    }

    pub(crate) fn menu_row_at(&self, x: f64, y: f64) -> Option<usize> {
        let m = self.chrome.menu.as_ref()?;
        m.card.row_at(m.items.len(), x, y)
    }


    /// Touch every switcher and overview element up through the stage (for
    /// a pointer on them), from `input.rs`.
    pub(crate) fn stage_mut(&mut self) -> Option<&mut Box<dyn Stage>> {
        self.chrome.stage.as_mut()
    }
}

wayland_client::delegate_noop!(Wm: ignore LimenViewV1);
wayland_client::delegate_noop!(Wm: ignore XdgPositioner);

impl Dispatch<XdgWmBase, ()> for Wm {
    fn event(_: &mut Self, base: &XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for Wm {
    fn event(
        wm: &mut Self,
        xdg_surface: &XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            wm.menu_popup_configured(xdg_surface);
        }
    }
}

impl Dispatch<XdgPopup, ()> for Wm {
    fn event(wm: &mut Self, popup: &XdgPopup, event: xdg_popup::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let ours = |wm: &Wm| {
            wm.chrome
                .menu
                .as_ref()
                .and_then(|m| m.popup.as_ref())
                .is_some_and(|p| &p.popup == popup)
        };
        match event {
            xdg_popup::Event::Configure { width, height, .. } => {
                if let Some(p) = wm.chrome.menu.as_mut().and_then(|m| m.popup.as_mut())
                    && &p.popup == popup
                {
                    p.size = Some((width, height));
                }
            }
            // A press elsewhere (limen's grab), or the grab was refused.
            xdg_popup::Event::PopupDone => {
                if ours(wm) {
                    wm.close_menu();
                }
            }
            _ => {}
        }
    }
}

impl std::fmt::Debug for Chrome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chrome")
            .field("active", &self.active())
            .field("frames", &self.frames.len())
            .finish()
    }
}
