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
//!    placed and focused. It waits for the redrawn frames (the frame wait,
//!    250 ms, for all of them together) before `update_finish`, so a window
//!    and its frame change size in the same frame on screen; a redraw not
//!    done by then is given up, unless its `sync_next_commit` went out, whose
//!    commit is then waited for (`Wm::wait_for_frames`). A new theme
//!    restyles a few frames an update (`Wm::pick_restyles`). Nothing in an
//!    update waits for a scene's thread (found in a soak run).
//!
//! What windows report goes the other way: a committed size becomes an
//! outer size (plus the insets sent), size hints likewise, direct positions
//! get the offset of the content in the frame ([`Chrome::outer_size`],
//! [`Chrome::content_offset`]).

pub mod geometry;
pub mod hold;
pub mod icons;
pub mod keymode;
pub mod keys;
pub mod look;
pub mod lookup;
pub mod menu;
pub mod overview;
pub mod revive;
pub mod scaena;
pub mod settings;
pub mod sizes;
pub mod stage;
pub mod switcher;
pub mod zoom;

mod bindings;
mod input;
mod zoomed;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use limen_protocols::window_management::client::limen_decoration_v1::{
    LimenDecorationV1, Placement as DecorationPlacement,
};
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
use crate::model::{Command, Input, Request, SeatId, Targets, Vertical, WindowId};
use crate::motion;

use geometry::{ButtonLayout, Clip, Insets, Look, LookState, Metrics};
use settings::{ChromeAction, ChromeSettings, Hint};
use stage::{Committed, Kind, Role, SceneId, Stage, StageEvent, Ticket, Value, View};

/// Makes the scene runtime once the connection is up, with metator's own
/// registry's globals: the runtime binds what it needs through them, so the
/// connection keeps one `wl_registry` (the protocol cannot destroy one, and
/// the compositor keeps every registry for as long as the connection lives).
pub type StageFactory = Box<dyn FnOnce(&Connection, &GlobalList) -> Result<Box<dyn Stage>, String> + Send>;

/// The scene runtime of the binary: scaena, with the scenes of the
/// victi-shell checkout or installation at `root`.
pub fn scaena(root: PathBuf) -> StageFactory {
    Box::new(move |conn, globals| scaena::ScaenaStage::new(conn, globals, root).map(|s| Box::new(s) as Box<dyn Stage>))
}

/// How metator's own surfaces are set up for one run.
#[derive(Default)]
pub struct ChromeOptions {
    /// `None`: nothing is drawn; windows keep their own decorations and
    /// the switcher and the overview are not there.
    pub stage: Option<StageFactory>,
    pub settings: ChromeSettings,
    pub appearance: Appearance,
    /// victi.toml's `[theme.palette]`: the frames' colours.
    pub palette: victi_config::Palette,
    pub appearance_events: Option<Receiver<ConfigEvent<SharedConfig>>>,
    /// Icons are looked up on the main thread (tests that read every
    /// update's requests: a background answer asks for an update at any
    /// time). Off by default: the lookup reads files, see `icons::Finder`.
    pub icons_on_this_thread: bool,
    /// victi.toml's `[look] id`: the look whose style the scenes are drawn
    /// in ([`look`]).
    pub look: String,
    /// How a look's style is found: the installed looks without one.
    pub style_of: Option<look::StyleOf>,
}

/// A message for the chrome from another thread (through the inbox).
#[derive(Debug, Clone)]
pub enum ChromeMessage {
    /// victi.toml read again (boxed: it is large, and rare).
    Appearance(Box<ConfigEvent<SharedConfig>>),
    /// A timer ran out: a stopped scene may start again, a window held
    /// for its frame waited long enough.
    Wake,
}

/// One of the parts metator draws, as far as starting its scene again
/// goes ([`revive`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Part {
    Frame(WindowId),
    Menu,
    Switcher,
    Backdrop,
    Overlay,
    Hint,
    Keymode,
    /// One of the overview's surfaces on an output ([`zoomed`]).
    Zoom(crate::model::OutputId),
}

impl std::fmt::Display for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Part::Frame(id) => write!(f, "frame of window {}", id.0),
            Part::Menu => f.write_str("window menu"),
            Part::Switcher => f.write_str("switcher"),
            Part::Backdrop => f.write_str("overview's backdrop"),
            Part::Overlay => f.write_str("overview's overlay"),
            Part::Hint => f.write_str("drop hint"),
            Part::Keymode => f.write_str("keyboard mode's surface"),
            Part::Zoom(o) => write!(f, "overview on output {}", o.0),
        }
    }
}

/// How long a new window is kept hidden at most while its frame's first
/// picture is late, from the window's first picture: past it the window
/// shows without its frame rather than not at all. A safety net for a frame
/// that never comes, not a bound on a slow renderer: first frames took up
/// to 7 s on lavapipe at a load of 27 (in a soak run), and a window must not show
/// bare for want of waiting (I-T4). Before, 1.5 s.
pub const HOLD_FOR_FRAME: Duration = Duration::from_secs(10);
/// How often a held window's frame is looked at.
const HELD_CHECK: Duration = Duration::from_millis(40);

/// What [`Wm::chrome_prepare`] decided for a window.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Decision {
    /// Server-side decorations: the window draws none of its own.
    framed: bool,
    /// What metator draws round it: a frame, or for a tiled window that
    /// draws its own decorations the tiled border alone (its focus ring).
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
    values: BTreeMap<String, Value>,
    /// The last redraw missed its update: the next one does not wait.
    catch_up: bool,
    /// Made for a window that has not been on screen yet: the window is
    /// shown only together with the frame's first picture at its size.
    fresh: bool,
    /// A picture at a real size was committed.
    shown: bool,
    /// Its window's name for assistive technologies, as last said.
    a11y_name: String,
    /// Where its surface is on the screen, as last said to them.
    a11y_at: Option<(i32, i32)>,
    /// The sizes it is drawn with: the chrome's, or until its turn to be
    /// drawn again after the theme or `[frames]` changed, the ones before
    /// ([`Wm::pick_restyles`]). Its window's insets follow them, so the
    /// window and its old frame keep fitting meanwhile.
    metrics: Metrics,
    /// The theme or `[frames]` changed since it was drawn: drawn again at
    /// its turn ([`RESTYLES_PER_UPDATE`] an update).
    stale: bool,
    /// Its turn has come: drawn again in this update with the theme.
    restyle: bool,
}

/// How many frames are drawn again for a new theme or `[frames]` in one
/// update; the others keep their look (and their window its insets) until a
/// later update. Fifty frames redrawn at once on a software renderer took
/// seconds, inside one update (found in a soak run).
pub const RESTYLES_PER_UPDATE: usize = 8;

/// Whether a redraw paired with an update sent its `sync_next_commit`.
///
/// scaena runs the closure a redraw in step is given right before that
/// frame's commit, on the scene's render thread. Once the closure has sent
/// `sync_next_commit`, the update must not finish before that commit (limen
/// ends the window manager otherwise); a closure that has not run yet when
/// the update stops waiting must send nothing. The claim decides it once,
/// whichever comes first: [`Claim::sync`] in the closure, [`Claim::abandon`]
/// in the update.
#[derive(Default)]
struct Claim(std::sync::atomic::AtomicU8);

impl Claim {
    const OPEN: u8 = 0;
    const SYNCED: u8 = 1;
    const ABANDONED: u8 = 2;

    /// The closure: whether it may send `sync_next_commit`.
    fn sync(&self) -> bool {
        use std::sync::atomic::Ordering;
        self.0
            .compare_exchange(Self::OPEN, Self::SYNCED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// The update: whether the closure will send nothing (it had not run).
    fn abandon(&self) -> bool {
        use std::sync::atomic::Ordering;
        self.0
            .compare_exchange(Self::OPEN, Self::ABANDONED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            || self.0.load(Ordering::Acquire) == Self::ABANDONED
    }
}

/// A redraw in step with an update: its window, the ticket, the claim.
type InStep = (WindowId, Box<dyn Ticket>, std::sync::Arc<Claim>);

/// How often the update looks at the redraws it waits for.
const POLL: Duration = Duration::from_millis(1);

/// `METATOR_TEST_SLOW_RENDER_MS=N` (tests): every redraw paired with an
/// update takes N ms longer to paint, one at a time in the whole process,
/// before its commit is decided: a software renderer on a loaded machine,
/// where frames queue up behind one another (found in a soak run, first frames
/// 6.5 to 7 s late on lavapipe at a load of 15 to 27).
fn slow_render() {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    static RENDERER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let ms = *MS.get_or_init(|| {
        std::env::var("METATOR_TEST_SLOW_RENDER_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    });
    if ms > 0 {
        let _one_at_a_time = RENDERER.lock().unwrap_or_else(|p| p.into_inner());
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// `METATOR_TEST_SLOW_UPDATE_MS=N` (tests): every update that waits for
/// frames takes N ms longer after its wait: metator kept from running on a
/// loaded machine while limen holds a new window's first buffer for the
/// update, past the 300 ms limen gives an update from its start (I-T4).
fn slow_update() {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let ms = *MS.get_or_init(|| {
        std::env::var("METATOR_TEST_SLOW_UPDATE_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    });
    if ms > 0 {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// Makes the update that waits for frames late when it goes
/// (`METATOR_TEST_SLOW_UPDATE_MS`).
struct SlowUpdate;

impl Drop for SlowUpdate {
    fn drop(&mut self) {
        slow_update();
    }
}

/// The names the window manager's other scenes have for assistive
/// technologies (the backdrop of the overview and the drop hint are not
/// told: they hold nothing to read or press).
const MENU_NAME: &str = "Window menu";
const SWITCHER_NAME: &str = "Switch windows";
const OVERVIEW_NAME: &str = "Overview";

/// A frame's window name for assistive technologies: "frame of" its
/// window's title (its app id while it has none).
fn frame_name(title: &str, app_id: &str) -> String {
    let of = [title, app_id]
        .into_iter()
        .find(|s| !s.trim().is_empty())
        .unwrap_or("a window");
    format!("frame of {of}")
}

/// A shell surface's parts: the surface, its role and its node.
type ShellParts = (WlSurface, LimenShellSurfaceV1, LimenNodeV1);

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
    /// The zone metator last said its own focus is on (`Stage::set_focus`).
    a11y_focus: Option<String>,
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
    /// Opened by the `window-menu` action, not a press on a frame: a shell
    /// surface metator places, focuses and dismisses itself, also for a
    /// window without a frame.
    free: bool,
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
    /// Its first configure was acked: a scene may draw on it.
    acked: bool,
    /// Its scene, once the first configure was acked.
    scene: Option<SceneId>,
    values: BTreeMap<String, Value>,
    /// The zone metator last said its own focus is on (`Stage::set_focus`).
    a11y_focus: Option<String>,
}

/// The overview's surfaces: the backdrop below the windows and the overlay
/// above them, two copies of one scene (`ov.layer` says which is which).
struct OverviewSurfaces {
    /// `None` while one is being started again ([`revive`]).
    backdrop: Option<Shell>,
    overlay: Option<Shell>,
    focused: bool,
}

/// Whose way to the keyboard (`hold.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoldOf {
    Switcher,
    Overview,
    Zoom,
}

/// An overview the shell asked for: on this output, for these programs
/// (none: the shown workspace's windows), with their name.
#[derive(Debug, Clone)]
struct OverviewFor {
    output: crate::model::OutputId,
    apps: Vec<String>,
    label: String,
}

/// The state of everything metator draws.
pub struct Chrome {
    stage: Option<Box<dyn Stage>>,
    compositor: Option<WlCompositor>,
    /// For the window menu as a popup of its frame.
    wm_base: Option<XdgWmBase>,
    pub(crate) settings: ChromeSettings,
    appearance: Appearance,
    /// The frames' palette: victi.toml's, and what a shell pushed over it
    /// (`set-palette`).
    palette_file: victi_config::Palette,
    palette_pushed: victi_config::Palette,
    metrics: Metrics,
    decided: BTreeMap<WindowId, Decision>,
    sent_insets: BTreeMap<WindowId, Insets>,
    sent_mode: BTreeMap<WindowId, bool>,
    sent_scale: BTreeMap<WindowId, f64>,
    clip_instant: BTreeMap<WindowId, ()>,
    frames: BTreeMap<WindowId, Frame>,
    menu: Option<Menu>,
    switcher: switcher::Switcher,
    /// Every window that had the focus, the one that had it last at the
    /// end, on every workspace (the switcher's `[switcher] windows = "all"`).
    recent: Vec<WindowId>,
    switcher_shell: Option<Shell>,
    switcher_focused: bool,
    /// The switcher's way to the keyboard, and the overview's overlay's
    /// (`hold.rs`).
    switcher_hold: hold::KeyHold,
    overview_hold: hold::KeyHold,
    /// The thumbnails of the switcher's rows shown, by window.
    thumbs: BTreeMap<WindowId, Thumb>,
    overview: overview::Overview,
    overview_output: Option<crate::model::OutputId>,
    overview_surfaces: Option<OverviewSurfaces>,
    /// The overview the shell asked for (`action overview`), opened at the
    /// next update.
    pending_overview: Option<OverviewFor>,
    /// Nodes that were moved without motion (reduced motion) and get their
    /// spring back in the next update.
    restore_motion: Vec<WindowId>,
    springs_due: Vec<WindowId>,
    hint: Option<Shell>,
    /// A plugin's keyboard mode ([`keymode`]).
    pub(crate) keymode: keymode::KeyMode,
    /// The overview: every workspace zoomed out ([`zoomed`]).
    zoom: zoomed::ZoomState,
    /// Asked for, applied at the next update.
    pub(crate) actions: Vec<ChromeAction>,
    closes: Vec<WindowId>,
    pending_settings: Option<ChromeSettings>,
    pending_appearance: Option<Appearance>,
    theme_changed: bool,
    tickets: Vec<InStep>,
    /// Redraws that do not wait (catching up), kept until they are done.
    catching_up: Vec<(WindowId, Box<dyn Ticket>)>,
    pub(crate) input: input::Input,
    bindings: bindings::ChromeBindings,
    /// Kept to be forwarded through the inbox (see [`Wm::chrome_start_watchers`]).
    watchers: Option<Option<Receiver<ConfigEvent<SharedConfig>>>>,
    /// The applied look ([`look`]) and how its style is found.
    look: String,
    style_of: look::StyleOf,
    /// What the scenes say about their sizes.
    sizes: sizes::Sizes,
    /// What the scenes can show beyond what every version of them has.
    can: Can,
    finder: icons::Finder,
    icons_on_this_thread: bool,
    /// The PNG written for each window's own icon, and which of its icons.
    icon_files: BTreeMap<WindowId, (u64, PathBuf)>,
    /// The clip last sent for each window's node.
    clips: BTreeMap<WindowId, Clip>,
    /// The decorations of frames whose scene stopped, kept with their last
    /// picture until the new frame has drawn one.
    retired: Vec<(WindowId, WlSurface, LimenDecorationV1)>,
    /// New windows kept hidden until their frame's first picture, since
    /// when (their own first picture).
    held: BTreeMap<WindowId, Instant>,
    /// Windows that came without a picture of their own and have not been
    /// on screen with their frame yet: hidden from their first update until
    /// their frame's first picture at their size is committed, in step with
    /// the update that shows them or before it (I-T4). Showing such a
    /// window's node before that would leave the window to limen's hold of
    /// its first buffer, which ends 300 ms into the update that reports it:
    /// an update longer than that (the frame wait and a loaded machine)
    /// showed the window bare for a frame.
    unseen: BTreeSet<WindowId>,
    /// Windows hidden in this update for want of their frame that the
    /// targets would show: shown at the end of the update if their frame
    /// has committed by then.
    to_show: BTreeSet<WindowId>,
    revival: revive::Revival<Part>,
    /// A wake-up asked for this time ([`ChromeMessage::Wake`]).
    timer: Option<Instant>,
}

/// What the scenes found can show that older ones cannot: newer facts are
/// only sent to a scene that declares them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Can {
    /// The frame draws a tabbed column's tabs (`frame.tabs`).
    pub tabs: bool,
    /// The drop hint draws a whole area lighter (`hint.area`).
    pub hint_area: bool,
    /// The overview shows what is typed (`ov.filter`), the workspace a
    /// dragged window would go to (`ws.drop`) and workspaces' names
    /// (`ws.N.name`).
    pub overview_filter: bool,
    pub overview_drop: bool,
    pub overview_names: bool,
    /// The overview names the program it was opened for
    /// (`ov.app_filter`).
    pub overview_app: bool,
    /// The frame rounds its bottom corners apart (`frame.radius_b`).
    pub radius_bottom: bool,
}

impl Can {
    fn read(stage: &mut dyn Stage) -> Can {
        Can {
            tabs: stage.declares(Kind::Frame, "frame.tabs"),
            hint_area: stage.declares(Kind::Hint, "hint.area"),
            overview_filter: stage.declares(Kind::Overview, "ov.filter"),
            overview_drop: stage.declares(Kind::Overview, "ws.drop"),
            overview_names: stage.declares(Kind::Overview, "ws.0.name"),
            overview_app: stage.declares(Kind::Overview, "ov.app_filter"),
            radius_bottom: stage.declares(Kind::Frame, "frame.radius_b"),
        }
    }
}

/// At most this many tabs are named in a frame.
pub const MAX_TABS: usize = 8;

/// How long an update waits for the frames redrawn at a new size: under
/// limen's hold of a window's new buffer (300 ms), so the window never shows
/// before its frame for want of waiting. `METATOR_FRAME_WAIT_MS` changes it
/// (for measurements).
fn frame_wait() -> Duration {
    static WAIT: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *WAIT.get_or_init(|| {
        let ms = std::env::var("METATOR_FRAME_WAIT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(250)
            // Under limen's 300 ms hold, whatever is asked.
            .min(280);
        Duration::from_millis(ms)
    })
}

/// Where windows' own icons are written for the scenes to read:
/// `$XDG_RUNTIME_DIR/metator-icons` (private to the user), made when first
/// needed.
fn icon_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("metator-icons");
    if !dir.is_dir() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&dir)
            .ok()?;
    }
    Some(dir)
}

/// Tells the scene where metator's own focus is (for AT-SPI) when it moved
/// since it was last told.
fn tell_focus(stage: &mut dyn Stage, scene: SceneId, told: &mut Option<String>, zone: Option<String>) {
    if *told != zone {
        stage.set_focus(scene, zone.as_deref());
        *told = zone;
    }
}

/// The content size, the look and the scale a frame is drawn for, with the
/// scale as a whole number of thousandths so it can be compared.
fn shape(look: Look, inner: Size, scale: f64) -> (Look, Size, u64) {
    (look, inner, (scale * 1000.0).round() as u64)
}

impl Chrome {
    /// The switcher or the window menu is open: what keeps a hot corner
    /// from running (`crate::corners`). The overview is not: a corner may
    /// close it as it opened it.
    pub(crate) fn switcher_or_menu_open(&self) -> bool {
        self.switcher.is_open() || self.menu.is_some()
    }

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
            (Some(make), Some(_)) => match make(conn, globals) {
                Ok(stage) => Some(stage),
                Err(e) => {
                    tracing::warn!("chrome: no scene runtime ({e}); windows keep their own decorations");
                    None
                }
            },
        };
        let input = input::Input::new(globals, qh, stage.is_some());
        // The scenes in the applied look's style.
        let style_of = options.style_of.unwrap_or_else(|| Box::new(look::installed_style));
        let mut stage = stage;
        if let Some(stage) = stage.as_mut() {
            stage.restyle(style_of(&options.look).as_ref());
        }
        // The sizes the scenes decide (`sizes.rs`), from their own lets.
        let sizes = match stage.as_mut() {
            Some(stage) => sizes::Sizes::read(|kind, name| stage.let_value(kind, name)),
            None => sizes::Sizes::default(),
        };
        tracing::debug!("chrome: sizes from the scenes: {sizes:?}");
        let can = match stage.as_mut() {
            Some(stage) => Can::read(stage.as_mut()),
            None => Can::default(),
        };
        tracing::info!("chrome: the scenes can show {can:?}");
        let metrics = Metrics::with(
            &sizes.frame,
            options.settings.title_height,
            options.appearance.font_size,
        );
        Chrome {
            stage,
            compositor,
            wm_base,
            bindings: bindings::ChromeBindings::default(),
            settings: options.settings,
            metrics,
            appearance: options.appearance,
            palette_file: options.palette,
            palette_pushed: victi_config::Palette::default(),
            decided: BTreeMap::new(),
            sent_insets: BTreeMap::new(),
            sent_mode: BTreeMap::new(),
            sent_scale: BTreeMap::new(),
            clip_instant: BTreeMap::new(),
            frames: BTreeMap::new(),
            menu: None,
            switcher: switcher::Switcher::default(),
            recent: Vec::new(),
            switcher_shell: None,
            switcher_focused: false,
            switcher_hold: hold::KeyHold::default(),
            overview_hold: hold::KeyHold::default(),
            thumbs: BTreeMap::new(),
            overview: overview::Overview::default(),
            overview_output: None,
            overview_surfaces: None,
            pending_overview: None,
            zoom: zoomed::ZoomState::default(),
            restore_motion: Vec::new(),
            springs_due: Vec::new(),
            hint: None,
            keymode: keymode::KeyMode::default(),
            actions: Vec::new(),
            closes: Vec::new(),
            pending_settings: None,
            pending_appearance: None,
            theme_changed: false,
            tickets: Vec::new(),
            catching_up: Vec::new(),
            input,
            watchers: Some(options.appearance_events),
            icons_on_this_thread: options.icons_on_this_thread,
            look: options.look,
            style_of,
            sizes,
            can,
            finder: icons::Finder::new(),
            icon_files: BTreeMap::new(),
            clips: BTreeMap::new(),
            retired: Vec::new(),
            held: BTreeMap::new(),
            unseen: BTreeSet::new(),
            to_show: BTreeSet::new(),
            revival: revive::Revival::default(),
            timer: None,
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

    /// The stage's other descriptor ([`Stage::wake_fd`]).
    pub fn wake_fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        self.stage.as_ref().and_then(|s| s.wake_fd())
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
    /// Where a window's content lies in its outer box (`outer`), when it
    /// has a frame.
    pub fn content_of(&self, id: WindowId, outer: IRect) -> Option<IRect> {
        let insets = self.decided.get(&id)?.insets;
        (insets != Insets::NONE).then(|| insets.inner_rect(outer))
    }

    pub fn outer_size(&self, id: WindowId, inner: Size) -> Size {
        // A size of nothing (0 or 1 in a dimension, as some clients commit
        // while they start) stays one: the model does not take it for the
        // window's size (`model::window::TINY`).
        let outer = self.insets(id).outer(inner);
        let keep = |v: i32, o: i32| if v <= crate::model::window::TINY { v } else { o };
        Size::new(keep(inner.w, outer.w), keep(inner.h, outer.h))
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
        let palette = self.palette();
        settings::theme_facts(&self.appearance)
            .into_iter()
            .chain(settings::palette_facts(&palette))
            .map(|(n, v, text)| if text { Value::text(n, v) } else { Value::fact(n, v) })
            .collect()
    }

    /// The frames' palette: what a shell pushed over victi.toml's.
    pub fn palette(&self) -> victi_config::Palette {
        self.palette_file.under(&self.palette_pushed)
    }

    /// Whether the scheme is dark (victi.toml's `[appearance]`).
    pub fn dark(&self) -> bool {
        self.appearance.scheme == victi_config::Scheme::Dark
    }
}

/// The values a frame scene shows, from scratch.
#[allow(clippy::too_many_arguments, reason = "what one frame shows; each is a plain value")]
fn frame_values(
    m: &Metrics,
    buttons: &ButtonLayout,
    look: Look,
    inner: Size,
    title: &str,
    app_id: &str,
    target: &crate::model::WindowTarget,
    focused: bool,
    urgent: bool,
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
        Value::fact("frame.urgent", urgent),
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
        // A maximized window's frame fills its area: square corners.
        Value::fact("frame.radius", if target.maximized { 0.0 } else { m.radius }),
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

/// The windows the overview of `output` may show, in order (see
/// `Wm::overview_windows`): for no programs the shown workspace's, else the
/// programs' windows on every workspace of the output.
fn overview_windows_of(model: &crate::model::Model, output: crate::model::OutputId, apps: &[String]) -> Vec<WindowId> {
    let Some(o) = model.outputs().iter().find(|x| x.id == output) else {
        return Vec::new();
    };
    let workspaces: Vec<&crate::model::Workspace> = if apps.is_empty() {
        o.active_workspace().into_iter().collect()
    } else {
        o.workspaces.iter().collect()
    };
    let mut out = Vec::new();
    for ws in workspaces {
        let mut order = ws.layout().windows();
        order.extend(
            ws.windows
                .iter()
                .filter(|w| !order.contains(w))
                .copied()
                .collect::<Vec<_>>(),
        );
        for id in order {
            if !ws.windows.contains(&id) {
                continue;
            }
            let Some(w) = model.window(id) else {
                continue;
            };
            // The scratchpad's hidden windows are its own; windows that
            // place themselves are nobody's (`model::placed`).
            if w.scratch && w.minimized || w.info.placed.is_some() {
                continue;
            }
            if overview::of_apps(apps, w.info.app_id.as_deref()) {
                out.push(id);
            }
        }
    }
    out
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
        // Icons are looked up off the main loop; an answer asks for an
        // update, in which the switcher and the overview ask again.
        if !self.chrome.icons_on_this_thread
            && let Ok(sender) = self.wire.inbox_sender()
        {
            self.chrome.finder = icons::Finder::in_background(move || {
                sender.send(crate::inbox::Inbound::Chrome(ChromeMessage::Wake));
            });
        }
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
                        if !sender.send(crate::inbox::Inbound::Chrome(ChromeMessage::Appearance(Box::new(e)))) {
                            return;
                        }
                    }
                }),
            );
        }
    }

    /// `set-palette` from the shell's socket: colours over victi.toml's
    /// (`default` takes one back), or none of them (`reset`).
    pub(crate) fn chrome_palette(&mut self, reset: bool, colors: &[(String, Option<victi_config::Color>)]) {
        let before = self.chrome.palette_pushed;
        if reset {
            self.chrome.palette_pushed = victi_config::Palette::default();
        }
        for (name, color) in colors {
            self.chrome.palette_pushed.set(name, *color);
        }
        if self.chrome.palette_pushed != before {
            tracing::info!("ipc: the frames' palette changed");
            self.palette_changed();
        }
        // The shell pushes the palette when a look is applied: the look may
        // be a new one under the same id.
        self.chrome_restyle();
    }

    /// The scenes in the applied look's style, again: when it changed,
    /// every part metator draws starts again on the scenes in the new
    /// style, with their sizes read again ([`look`]). A frame keeps its
    /// last picture until its new scene has drawn one.
    pub(crate) fn chrome_restyle(&mut self) {
        let style = (self.chrome.style_of)(&self.chrome.look);
        let Some(stage) = self.chrome.stage.as_mut() else {
            return;
        };
        if !stage.restyle(style.as_ref()) {
            return;
        }
        tracing::info!("chrome: the look's style changed: every part starts again");
        self.chrome.sizes = sizes::Sizes::read(|kind, name| stage.let_value(kind, name));
        self.chrome.can = Can::read(stage.as_mut());
        self.chrome.metrics = Metrics::with(
            &self.chrome.sizes.frame,
            self.chrome.settings.title_height,
            self.chrome.appearance.font_size,
        );
        for (scene, part) in self.running_parts() {
            self.let_go_of_part(scene, part);
        }
        self.chrome.theme_changed = true;
        self.manager.update_dirty();
    }

    /// Every part's running scene.
    fn running_parts(&self) -> Vec<(SceneId, Part)> {
        let c = &self.chrome;
        let mut out: Vec<(SceneId, Part)> = c.frames.iter().map(|(id, f)| (f.scene, Part::Frame(*id))).collect();
        if let Some(scene) = c.menu.as_ref().and_then(|m| m.popup.as_ref()).and_then(|p| p.scene) {
            out.push((scene, Part::Menu));
        }
        if let Some(s) = &c.switcher_shell {
            out.push((s.scene, Part::Switcher));
        }
        if let Some(o) = &c.overview_surfaces {
            if let Some(s) = &o.backdrop {
                out.push((s.scene, Part::Backdrop));
            }
            if let Some(s) = &o.overlay {
                out.push((s.scene, Part::Overlay));
            }
        }
        if let Some(h) = &c.hint {
            out.push((h.scene, Part::Hint));
        }
        out.extend(self.zoom_scenes().into_iter().map(|(scene, o)| (scene, Part::Zoom(o))));
        out
    }

    /// Every scene hears the palette again with the next update.
    fn palette_changed(&mut self) {
        self.chrome.theme_changed = true;
        for f in self.chrome.frames.values_mut() {
            f.stale = true;
        }
        self.manager.update_dirty();
    }

    /// A message from the inbox.
    pub(crate) fn chrome_message(&mut self, message: ChromeMessage) {
        // victi.toml read again, or (none) a wake-up.
        let appearance = match message {
            ChromeMessage::Appearance(e) => Some(*e),
            ChromeMessage::Wake => None,
        };
        match appearance {
            Some(ConfigEvent::Updated(shared)) => {
                // The plugins' scripts: loaded again in the next update when
                // what is enabled (or its options) changed.
                if let Some(scripts) = self.model.scripts().cloned()
                    && scripts.set_plugins(crate::script::plugin_scripts(&shared.plugins))
                {
                    tracing::info!("the plugins changed: loading the scripts again");
                    self.script.ask_reload();
                    self.manager.update_dirty();
                }
                if shared.appearance != self.chrome.appearance {
                    tracing::info!("the theme changed");
                    self.chrome.pending_appearance = Some(shared.appearance);
                    self.manager.update_dirty();
                }
                if shared.theme.palette != self.chrome.palette_file {
                    tracing::info!("the frames' palette changed");
                    self.chrome.palette_file = shared.theme.palette;
                    self.palette_changed();
                }
                if shared.look.id != self.chrome.look {
                    tracing::info!("the look changed: {}", shared.look.id);
                    self.chrome.look = shared.look.id;
                    self.chrome_restyle();
                }
            }
            Some(ConfigEvent::Failed(e)) => {
                tracing::warn!("victi.toml not applied, keeping the last good one: {e}")
            }
            None => {
                if self.chrome.timer.is_some_and(|t| t <= Instant::now()) {
                    self.chrome.timer = None;
                }
                self.manager.update_dirty();
            }
        }
    }

    /// Asks for an update at `at` (a stopped scene's pause, a held window's
    /// longest wait), through the inbox.
    fn wake_at(&mut self, at: Instant) {
        let now = Instant::now();
        if at <= now {
            self.manager.update_dirty();
            return;
        }
        if self.chrome.timer.is_some_and(|t| t > now && t <= at) {
            return;
        }
        let Ok(sender) = self.wire.inbox_sender() else {
            return;
        };
        self.chrome.timer = Some(at);
        let spawned = std::thread::Builder::new().name("metator-timer".into()).spawn(move || {
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            sender.send(crate::inbox::Inbound::Chrome(ChromeMessage::Wake));
        });
        if let Err(e) = spawned {
            tracing::warn!("chrome: no timer: {e}");
            self.chrome.timer = None;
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
        self.chrome
            .frames
            .iter()
            .find(|(_, f)| f.scene == scene)
            .map(|(id, _)| *id)
    }

    fn chrome_event(&mut self, scene: SceneId, event: StageEvent) {
        if let StageEvent::Lost(error) = &event {
            self.scene_lost(scene, error);
            return;
        }
        if let StageEvent::Cursor(name, shape) = event {
            self.chrome.input.set_cursor(name, shape);
            return;
        }
        if event == StageEvent::Committed {
            // A frame that missed its update has its picture now: a window
            // held for it can be shown.
            if self
                .frame_of(scene)
                .is_some_and(|id| self.chrome.held.contains_key(&id))
            {
                self.manager.update_dirty();
            }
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
                let request = if maximized {
                    Request::Unmaximize
                } else {
                    Request::Maximize
                };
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
            // A click on a tab of a tabbed column's frame: that window.
            StageEvent::Emitted(name, Some(value)) if name == "wm_tab" => {
                let to = self
                    .model
                    .tabs(id)
                    .and_then(|t| t.windows.get(value.max(0.0) as usize).copied());
                if let Some(to) = to {
                    self.pending
                        .push(Pending::Input(Input::Command(Command::FocusWindow(to))));
                    self.manager.update_dirty();
                }
            }
            StageEvent::Emitted(name, value) => tracing::debug!("frame {}: event {name} {value:?}", id.0),
            StageEvent::Cursor(..) | StageEvent::Lost(_) | StageEvent::Committed => {}
        }
    }

    /// Which part a scene draws.
    fn part_of(&self, scene: SceneId) -> Option<Part> {
        if let Some(id) = self.frame_of(scene) {
            return Some(Part::Frame(id));
        }
        let c = &self.chrome;
        if let Some(m) = &c.menu
            && (m.shell.as_ref().is_some_and(|s| s.scene == scene)
                || m.popup.as_ref().and_then(|p| p.scene) == Some(scene))
        {
            return Some(Part::Menu);
        }
        if c.switcher_shell.as_ref().is_some_and(|s| s.scene == scene) {
            return Some(Part::Switcher);
        }
        if let Some(o) = &c.overview_surfaces {
            if o.backdrop.as_ref().is_some_and(|s| s.scene == scene) {
                return Some(Part::Backdrop);
            }
            if o.overlay.as_ref().is_some_and(|s| s.scene == scene) {
                return Some(Part::Overlay);
            }
        }
        if c.hint.as_ref().is_some_and(|s| s.scene == scene) {
            return Some(Part::Hint);
        }
        if c.keymode.shell.as_ref().is_some_and(|s| s.scene == scene) {
            return Some(Part::Keymode);
        }
        if let Some((_, o)) = self.zoom_scenes().into_iter().find(|(s, _)| *s == scene) {
            return Some(Part::Zoom(o));
        }
        None
    }

    /// A scene stopped by itself (its render failed): the part it drew
    /// lets go of it and is started again at the next update, or after a
    /// pause if it keeps failing ([`revive`]). Each part keeps what it
    /// showed until then where it can: a frame's decoration keeps its last
    /// picture until the new frame has drawn one.
    fn scene_lost(&mut self, scene: SceneId, error: &str) {
        let Some(part) = self.part_of(scene) else {
            tracing::warn!("chrome: a scene stopped: {error}");
            return;
        };
        let now = Instant::now();
        let again = self.chrome.revival.failed(part, now);
        let failures = self.chrome.revival.failures(part);
        tracing::warn!(
            "chrome: the scene of the {part} stopped ({error}); starting it again {} (failure {failures} in a row)",
            match again.saturating_duration_since(now).as_millis() {
                0 => "now".to_owned(),
                ms => format!("in {ms} ms"),
            }
        );
        self.let_go_of_part(scene, part);
        self.wake_at(again);
    }

    /// A part lets go of its scene, which is stopped, and is started again
    /// at the next update (if [`revive`] lets it).
    fn let_go_of_part(&mut self, scene: SceneId, part: Part) {
        let now = Instant::now();
        // Its render has stopped: nothing draws on its surfaces any more,
        // which may go at once (below).
        if let Some(stage) = self.chrome.stage.as_mut() {
            stage.stop(scene, Box::new(|| {}));
        }
        // A part that had the keyboard loses its surface: the keyboard goes
        // back to the focused window (limen's focus was on the surface, which
        // `sync_focus` would otherwise take for the window's still).
        let mut had_keyboard = false;
        match part {
            Part::Frame(id) => {
                // Its window menu, a popup of the frame's decoration, goes
                // before the decoration may.
                if self.chrome.menu.as_ref().is_some_and(|m| m.window == id) {
                    self.close_menu();
                }
                if let Some(frame) = self.chrome.frames.remove(&id) {
                    self.chrome.tickets.retain(|(w, _, claim)| {
                        // Its decoration goes: nothing more is sent on it.
                        *w != id || {
                            claim.abandon();
                            false
                        }
                    });
                    self.chrome.catching_up.retain(|(w, _)| *w != id);
                    self.chrome.input.forget_frame(id);
                    // A window waiting for this frame's first picture waits
                    // for the new frame's.
                    if frame.fresh {
                        self.chrome.held.entry(id).or_insert(now);
                    }
                    if frame.shown {
                        self.chrome.retired.push((id, frame.surface, frame.decoration));
                    } else {
                        frame.decoration.destroy();
                        frame.surface.destroy();
                    }
                }
            }
            Part::Menu => {
                if let Some(m) = self.chrome.menu.as_mut() {
                    // The popup keeps its surface and its grab; a new scene
                    // starts on it.
                    if let Some(p) = m.popup.as_mut() {
                        p.scene = None;
                        p.values.clear();
                    }
                    if let Some(shell) = m.shell.take() {
                        had_keyboard |= m.focused;
                        m.focused = false;
                        shell.node.destroy();
                        shell.shell.destroy();
                        shell.surface.destroy();
                    }
                }
            }
            Part::Switcher => {
                if let Some(shell) = self.chrome.switcher_shell.take() {
                    shell.node.destroy();
                    shell.shell.destroy();
                    shell.surface.destroy();
                    had_keyboard |= self.chrome.switcher_focused;
                    self.chrome.switcher_focused = false;
                    self.chrome.switcher_hold.reset();
                }
            }
            Part::Backdrop | Part::Overlay => {
                if let Some(o) = self.chrome.overview_surfaces.as_mut() {
                    let gone = if part == Part::Backdrop {
                        o.backdrop.take()
                    } else {
                        o.overlay.take()
                    };
                    if part == Part::Overlay {
                        had_keyboard |= o.focused;
                        o.focused = false;
                        self.chrome.overview_hold.reset();
                    }
                    if let Some(shell) = gone {
                        shell.node.destroy();
                        shell.shell.destroy();
                        shell.surface.destroy();
                    }
                }
            }
            Part::Hint => {
                if let Some(h) = self.chrome.hint.take() {
                    h.node.destroy();
                    h.shell.destroy();
                    h.surface.destroy();
                }
            }
            // A mode is not started again: it ends.
            Part::Keymode => {
                if let Some(h) = self.chrome.keymode.shell.take() {
                    h.node.destroy();
                    h.shell.destroy();
                    h.surface.destroy();
                }
                self.chrome.keymode.ending = Some(keymode::Why::NoKeyboard);
            }
            // Made again at the next update, placed where it is then.
            Part::Zoom(_) => had_keyboard |= self.zoom_let_go(scene),
        }
        if had_keyboard {
            self.unfocus_shell();
        }
        self.manager.update_dirty();
    }

    /// Whether a part may be started (again) now; if not, a wake-up is
    /// asked for when it may.
    fn may_start(&mut self, part: Part) -> bool {
        let now = Instant::now();
        if self.chrome.revival.ready(part, now) {
            return true;
        }
        if let Some(at) = self.chrome.revival.next_due(now) {
            self.wake_at(at);
        }
        false
    }

    /// A window rang the bell: its frame flashes (the scene's `bell`
    /// event).
    pub(crate) fn chrome_bell(&mut self, id: WindowId) {
        if let (Some(stage), Some(frame)) = (self.chrome.stage.as_mut(), self.chrome.frames.get(&id)) {
            stage.emit(frame.scene, "bell", None);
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
        self.pending
            .push(Pending::Input(Input::FrameGrab { id, seat, from, edges }));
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
        self.note_recent();
        if let Some(settings) = self.chrome.pending_settings.take() {
            self.chrome.metrics = Metrics::with(
                &self.chrome.sizes.frame,
                settings.title_height,
                self.chrome.appearance.font_size,
            );
            self.chrome.settings = settings;
            // Every frame is drawn again with the new metrics, a few at a
            // time (`pick_restyles`).
            for f in self.chrome.frames.values_mut() {
                f.stale = true;
            }
        }
        if let Some(appearance) = self.chrome.pending_appearance.take() {
            self.chrome.metrics = Metrics::with(
                &self.chrome.sizes.frame,
                self.chrome.settings.title_height,
                appearance.font_size,
            );
            self.chrome.appearance = appearance;
            self.chrome.theme_changed = true;
            for f in self.chrome.frames.values_mut() {
                f.stale = true;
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
                    if self.chrome.overview.open || self.chrome.zoom.zoom.open {
                        continue;
                    }
                    self.close_menu();
                    let forward = action == ChromeAction::SwitcherNext;
                    let hold = self.chrome.bindings.hold_of(action);
                    let entries = self.switcher_entries();
                    let outcome = self.chrome.switcher.step(|| entries, forward, hold);
                    self.switcher_outcome(outcome);
                }
                // The overview of every workspace; the dock's overview of
                // a program's windows, open, leaves instead.
                ChromeAction::ToggleOverview => {
                    if self.chrome.overview.open {
                        self.leave_overview(None);
                    } else {
                        self.zoom_toggle();
                    }
                }
                // The focused window's menu, open or closed again.
                ChromeAction::WindowMenu => {
                    if self.chrome.menu.is_some() {
                        self.close_menu();
                    } else if !self.chrome.overview.open
                        && !self.chrome.zoom.zoom.open
                        && !self.chrome.switcher.is_open()
                    {
                        self.open_menu_free();
                    }
                }
            }
        }
        if let Some(asked) = self.chrome.pending_overview.take()
            && self.model.outputs().iter().any(|o| o.id == asked.output)
        {
            if asked.apps.is_empty() {
                self.zoom_enter();
            } else {
                self.zoom_leave(None);
                self.open_overview_on(asked.output, asked.apps, asked.label);
            }
        }
        // The switcher may hold windows that are gone: closed ones as soon
        // as limen says so (the mirror forgets them then; the model only
        // with this update's inputs, after this).
        let (model, mirror) = (&self.model, &self.mirror);
        let outcome = self
            .chrome
            .switcher
            .retain(|w| model.window(w).is_some() && mirror.windows.contains_key(&w));
        if outcome != switcher::Outcome::None {
            self.switcher_outcome(outcome);
        }
    }

    pub(crate) fn switcher_outcome(&mut self, outcome: switcher::Outcome) {
        match outcome {
            // Chosen with the keys: the pointer may follow the focus
            // (`[focus] warp_pointer`); clicked, it stays with the hand.
            switcher::Outcome::Commit(id) => {
                self.pending
                    .push(Pending::Input(Input::KeyCommand(Command::FocusWindow(id))));
                self.manager.update_dirty();
            }
            switcher::Outcome::Picked(id) => {
                self.pending
                    .push(Pending::Input(Input::Command(Command::FocusWindow(id))));
                self.manager.update_dirty();
            }
            switcher::Outcome::Changed | switcher::Outcome::Cancel => self.manager.update_dirty(),
            switcher::Outcome::None => {}
        }
    }

    /// Notes the window with the focus as the one focused last, and
    /// forgets the windows that are gone.
    fn note_recent(&mut self) {
        let model = &self.model;
        self.chrome.recent.retain(|&w| model.window(w).is_some());
        if let Some(f) = model.focus()
            && self.chrome.recent.last() != Some(&f)
        {
            self.chrome.recent.retain(|&w| w != f);
            self.chrome.recent.push(f);
        }
    }

    fn switcher_entries(&mut self) -> Vec<switcher::Entry> {
        let order = if self.config.switcher.windows == victi_config::SwitcherWindows::All {
            self.note_recent();
            let every: Vec<WindowId> = self
                .model
                .outputs()
                .iter()
                .flat_map(|o| o.workspaces.iter())
                .flat_map(|ws| ws.windows.iter().copied())
                .collect();
            switcher::order(&self.chrome.recent, &every)
        } else {
            self.shown_workspace_order()
        };
        order
            .into_iter()
            .filter_map(|id| {
                let w = self.model.window(id)?;
                // The scratchpad's hidden windows are its own; windows that
                // place themselves are nobody's (`model::placed`).
                if w.scratch && w.minimized || w.info.placed.is_some() {
                    return None;
                }
                Some(switcher::Entry {
                    window: id,
                    title: w.info.title.clone().unwrap_or_default(),
                    app_id: w.info.app_id.clone().unwrap_or_default(),
                    minimized: w.minimized,
                })
            })
            .collect()
    }

    /// The focused output's shown workspace's windows, the one focused last
    /// first.
    fn shown_workspace_order(&self) -> Vec<WindowId> {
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
    }

    /// A window's icon as the scenes take it (an absolute path, with a
    /// version after `?` so a new picture under the same name is read again,
    /// or an icon name; empty for none) and the letter shown without one
    /// (`icons.rs`).
    fn icon_of(&mut self, id: WindowId) -> (String, String) {
        let Some(w) = self.mirror.windows.get(&id) else {
            return (String::new(), String::new());
        };
        let app = w.app_id.clone().unwrap_or_default();
        let letter = icons::letter(&app, w.title.as_deref().unwrap_or_default());
        if let Some(image) = icons::best(&w.icon_images) {
            let serial = w.icon_serial;
            if self.chrome.icon_files.get(&id).map(|(s, _)| *s) != Some(serial)
                && let Some(dir) = icon_dir()
            {
                let name: String = w
                    .identifier
                    .clone()
                    .unwrap_or_else(|| format!("window-{}", id.0))
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let path = dir.join(format!("{name}.png"));
                match icons::write_png(&path, image) {
                    Ok(()) => {
                        self.chrome.icon_files.insert(id, (serial, path));
                    }
                    Err(e) => tracing::debug!("window {}: its icon not written to {}: {e}", id.0, path.display()),
                }
            }
            if let Some((serial, path)) = self.chrome.icon_files.get(&id) {
                return (format!("{}?{serial}", path.display()), letter);
            }
        }
        // The file of the window's own icon name, else of its desktop entry's
        // icon (scaena's lookup): else the letter.
        let named = w.icon.clone();
        if let Some(file) = named.and_then(|n| self.chrome.finder.icon(&n)) {
            return (file, letter);
        }
        let icon = self.chrome.finder.for_app(&app).unwrap_or_default();
        (icon, letter)
    }

    /// Decides each window's frame and turns the targets into inner boxes;
    /// lays the overview over them.
    pub(crate) fn chrome_prepare(&mut self, mut targets: Targets) -> Targets {
        self.poll_frames();
        self.release_held();
        self.pick_restyles(&targets);
        let active = self.chrome.active();
        let now = Instant::now();
        self.chrome.to_show.clear();
        let mut decided = BTreeMap::new();
        for (id, target) in targets.windows.iter_mut() {
            let info = self.model.window(*id).map(|w| &w.info);
            let hint = self
                .mirror
                .windows
                .get(id)
                .and_then(|w| w.decoration_hint)
                .map(|h| match h {
                    DecorationHint::OnlyClient => Hint::OnlyClient,
                    DecorationHint::PrefersClient => Hint::PrefersClient,
                    DecorationHint::PrefersServer => Hint::PrefersServer,
                    DecorationHint::NoPreference => Hint::NoPreference,
                    _ => Hint::OnlyClient,
                });
            let known = self.mirror.windows.contains_key(id);
            let framed = active && known && info.is_some_and(|i| self.chrome.settings.wants_frame(i, hint));
            let state = LookState {
                tiled: target.tiled,
                maximized: target.maximized,
                fullscreen: target.fullscreen,
            };
            // A tabbed column's windows have a title bar with the tabs.
            let tiled_look = if target.tiled && self.model.tabs(*id).is_some() {
                geometry::TiledLook::Title
            } else {
                self.chrome.settings.tiled
            };
            let look = if framed {
                Some(geometry::look_with(state, tiled_look, self.chrome.settings.free))
            } else if active && known && info.is_some_and(|i| self.chrome.settings.wants_ring(i)) {
                // Its own decorations, and the tiled border round them.
                Some(geometry::look(state, geometry::TiledLook::Border)).filter(|l| *l == Look::Border)
            } else {
                None
            };
            // The sizes its frame is drawn with (the old ones until its
            // turn to be drawn again comes).
            let metrics = self.chrome.frames.get(id).map_or(self.chrome.metrics, |f| f.metrics);
            let insets = look.map_or(Insets::NONE, |l| Insets::of(l, &metrics));
            if let Some(rect) = &mut target.rect {
                *rect = insets.inner_rect(*rect);
            }
            // A window first met is new: it waits for its frame's first
            // picture (I-T4), also when it comes with a picture of its own
            // (limen configured it itself, this metator being late for it).
            // One met in the first update with a picture was taken over from
            // a metator before: it is on screen already. With nothing of
            // ours round it, it waits for nothing.
            let has_picture = self
                .mirror
                .windows
                .get(id)
                .and_then(|w| w.dimensions)
                .is_some_and(|d| d.w > 0 && d.h > 0);
            let taken_over = self.updates == 0 && has_picture;
            if look.is_none() {
                self.chrome.unseen.remove(id);
            } else if !self.chrome.sent_insets.contains_key(id) && !taken_over {
                self.chrome.unseen.insert(*id);
            }
            // Its own picture is there and the frame's is not yet: the hold's
            // time runs from now (`release_held`).
            if self.chrome.unseen.contains(id) && has_picture {
                self.chrome.held.entry(*id).or_insert(now);
            }
            // Kept hidden until its frame has drawn (see `chrome_sync`).
            if look.is_some() && (self.chrome.held.contains_key(id) || self.chrome.unseen.contains(id)) {
                if target.visible {
                    self.chrome.to_show.insert(*id);
                }
                target.visible = false;
            }
            decided.insert(*id, Decision { framed, look, insets });
        }
        self.chrome.decided = decided;
        self.zoom_prepare(&mut targets);
        if self.chrome.overview.open {
            self.lay_out_overview(&mut targets);
            // A window dragged in the overview is drawn above the others.
            if let Some(drag) = self.chrome.overview.drag.filter(|d| d.moving)
                && let Some(i) = targets.stack.iter().position(|&w| w == drag.window)
            {
                let w = targets.stack.remove(i);
                targets.stack.push(w);
            }
            // The overview takes the whole output: the bar (top layer) is
            // hidden while it is open, as for a fullscreen window.
            // Notifications (overlay) stay above it.
            if let Some(o) = self.chrome.overview_output
                && !targets.cover.contains(&o)
            {
                targets.cover.push(o);
            }
        }
        targets
    }

    /// The output the overview is open on, if it is.
    /// victi.toml's appearance as metator has it (reduced motion).
    pub(crate) fn chrome_appearance(&self) -> &Appearance {
        &self.chrome.appearance
    }

    pub(crate) fn chrome_overview_output(&self) -> Option<crate::model::OutputId> {
        self.chrome.overview_output.filter(|_| self.chrome.overview.open)
    }

    /// After the theme or `[frames]` changed: the frames whose turn it is
    /// to be drawn again with it, [`RESTYLES_PER_UPDATE`] at most, those of
    /// windows shown first; the next update is asked for while some are left.
    /// The others keep their look and their sizes (and their windows their
    /// insets) meanwhile, so nothing is out of place, only not restyled yet.
    fn pick_restyles(&mut self, targets: &Targets) {
        let current = self.chrome.metrics;
        let shown = |id: &WindowId| targets.windows.get(id).is_some_and(|t| t.visible);
        let mut order: Vec<WindowId> = self
            .chrome
            .frames
            .iter()
            .filter(|(_, f)| f.stale || f.metrics != current)
            .map(|(id, _)| *id)
            .collect();
        if order.is_empty() {
            return;
        }
        order.sort_by_key(|id| !shown(id));
        for id in order.iter().take(RESTYLES_PER_UPDATE) {
            if let Some(f) = self.chrome.frames.get_mut(id) {
                f.metrics = current;
                f.stale = false;
                f.restyle = true;
                f.drawn = None;
            }
        }
        if order.len() > RESTYLES_PER_UPDATE {
            tracing::debug!(
                "chrome: {} frames drawn again with the new theme in this update, {} left",
                RESTYLES_PER_UPDATE,
                order.len() - RESTYLES_PER_UPDATE
            );
            self.manager.update_dirty();
        }
    }

    /// Windows held for their frame that waited long enough are shown
    /// without it; a wake-up is asked for the next one.
    fn release_held(&mut self) {
        let now = Instant::now();
        let late: Vec<WindowId> = self
            .chrome
            .held
            .iter()
            .filter(|(_, since)| now.saturating_duration_since(**since) >= HOLD_FOR_FRAME)
            .map(|(id, _)| *id)
            .collect();
        for id in late {
            tracing::warn!("window {}: shown without its frame, which has not drawn in time", id.0);
            self.chrome.held.remove(&id);
            self.chrome.unseen.remove(&id);
            if let Some(f) = self.chrome.frames.get_mut(&id) {
                f.fresh = false;
            }
        }
        if !self.chrome.held.is_empty() {
            self.wake_at(now + HELD_CHECK);
        }
    }

    /// After focus: frames, the menu, the switcher, the overview, the drop
    /// hint. Waits for the frames redrawn at a new size.
    pub(crate) fn chrome_sync(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        for id in std::mem::take(&mut self.chrome.closes) {
            if let Some(w) = self.mirror.windows.get(&id) {
                w.proxy.close();
            }
        }
        // A window that places itself has no decorations at all: it is told
        // the server draws them, so that xwayland-satellite draws no title
        // bar of its own on an override-redirect window (and takes none off
        // its height at every configure), and none is drawn. Told in its
        // first update, with frames or without (`--no-scenes`), so that its
        // first configure says so.
        for (&id, w) in &self.mirror.windows {
            if self.model.is_placed(id) && self.chrome.sent_mode.get(&id) != Some(&true) {
                w.proxy.set_decoration_mode(DecorationMode::Server);
                self.chrome.sent_mode.insert(id, true);
            }
        }
        if self.chrome.active() {
            self.watchdog.step("the frames");
            self.sync_frames(targets, qh);
            self.watchdog.step("the overview");
            self.sync_overview(targets, qh);
            self.sync_zoom(qh);
            self.watchdog.step("the window menu");
            self.sync_menu(qh);
            self.watchdog.step("the switcher");
            self.sync_switcher(qh);
            self.watchdog.step("the drop hint");
            self.sync_hint(qh);
            self.watchdog.step("the keyboard mode");
            self.sync_keymode(qh);
            self.chrome.theme_changed = false;
        }
        let mut refeed = false;
        for (id, d) in &self.chrome.decided {
            let before = self.chrome.sent_insets.insert(*id, d.insets);
            // The model works in outer boxes, and a window's size reached it
            // with the insets known then: none for a window whose size came
            // before its frame was first decided (every window a restarted
            // metator takes over). Told again, so it is not taken for smaller
            // than its slot (and centred in it). A later change of look is
            // not: the window is proposed a new size and commits it, and its
            // old size with the new insets would fight that commit.
            if before.is_none()
                && d.insets != Insets::NONE
                && let Some(size) = self.mirror.windows.get(id).and_then(|w| w.dimensions)
            {
                self.pending
                    .push(Pending::Input(Input::WindowResized { id: *id, size }));
                refeed = true;
            }
        }
        if refeed {
            // Applied in the update that follows this one.
            self.manager.update_dirty();
        }
        // Every redrawn frame is on the wire before the update finishes.
        for (id, outcome) in self.wait_for_frames() {
            // Unchanged: nothing was committed for this redraw, so the
            // frame is drawn at its size only if its last picture has it
            // (a scene that has not drawn yet must not count, or the
            // decoration it replaces goes first and the frame flashes).
            let in_step = match outcome {
                Committed::Synced => true,
                Committed::Unchanged => self.frame_presented(id),
                _ => false,
            };
            if let Some(f) = self.chrome.frames.get_mut(&id) {
                if in_step {
                    f.shown = true;
                    f.fresh = false;
                    // Its frame's picture is committed with this update: the
                    // window shows with it (below).
                    self.chrome.unseen.remove(&id);
                    self.chrome.held.remove(&id);
                } else if f.fresh {
                    // A window that has never been on screen waits for its
                    // frame's first picture: limen would show its first
                    // buffer with this update otherwise, without the frame.
                    if let std::collections::btree_map::Entry::Vacant(e) = self.chrome.held.entry(id) {
                        tracing::debug!("window {}: kept hidden until its frame has drawn", id.0);
                        e.insert(Instant::now());
                    }
                    if let Some(w) = self.mirror.windows.get_mut(&id)
                        && let Some(node) = &w.node
                        && w.sent.visible
                    {
                        node.hide();
                        w.sent.visible = false;
                    }
                    self.wake_at(Instant::now() + HELD_CHECK);
                }
            }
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
            if !in_step {
                tracing::debug!("frame of window {}: {outcome:?}", id.0);
            }
        }
        // Windows hidden at the start of this update for want of their
        // frame whose frame has committed now: shown with it, in this update.
        for id in std::mem::take(&mut self.chrome.to_show) {
            if self.chrome.held.contains_key(&id) || self.chrome.unseen.contains(&id) {
                continue;
            }
            if let Some(w) = self.mirror.windows.get_mut(&id)
                && let Some(node) = &w.node
                && !w.sent.visible
            {
                node.show();
                w.sent.visible = true;
            }
        }
        // The decorations of stopped frames go once the new frame has drawn
        // (in this update's commit, or before).
        let frames = &self.chrome.frames;
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.chrome.retired)
            .into_iter()
            .partition(|(id, _, _)| frames.get(id).is_some_and(|f| f.shown) || !self.mirror.windows.contains_key(id));
        self.chrome.retired = kept;
        for (_, surface, decoration) in gone {
            decoration.destroy();
            surface.destroy();
        }
    }

    /// Waits for this update's redraws in step, together, for the frame wait
    /// at most (250 ms): how each went.
    ///
    /// What is not done by then is either given up or waited for, and
    /// nothing longer: a redraw whose closure has not run is given up (its
    /// claim abandoned, it commits later as an ordinary frame and catches up
    /// at the next update); one whose closure has sent `sync_next_commit`
    /// owes limen its commit before `update_finish`, which scaena makes
    /// within its own bound (2 s, without a new buffer if the frame is not
    /// there by then). Those are waited for at the same time, each on a
    /// thread of its own for the update's duration, so the update waits
    /// for the slowest of them, not for their sum. Before, the redraws were
    /// waited for one after the other, each past the frame wait for as long
    /// as scaena's late path took: a theme change redrawing every frame
    /// on a slow renderer kept the update open more than 10 s, and limen
    /// ended metator (found in a soak run).
    fn wait_for_frames(&mut self) -> Vec<(WindowId, Committed)> {
        let tickets = std::mem::take(&mut self.chrome.tickets);
        if tickets.is_empty() {
            return Vec::new();
        }
        let _late = SlowUpdate;
        let started = Instant::now();
        let deadline = started + frame_wait();
        self.watchdog
            .step(format!("waiting for {} frames at their new size", tickets.len()));
        let mut waits: Vec<(InStep, Option<Committed>)> = tickets.into_iter().map(|t| (t, None)).collect();
        loop {
            let mut open = 0;
            for ((_, ticket, _), outcome) in waits.iter_mut().filter(|(_, o)| o.is_none()) {
                *outcome = ticket.poll();
                open += usize::from(outcome.is_none());
            }
            if open == 0 || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(POLL);
        }
        // Past the frame wait: given up, unless its closure ran first.
        let mut owed = 0;
        for ((_, _, claim), outcome) in waits.iter_mut().filter(|(_, o)| o.is_none()) {
            if claim.abandon() {
                *outcome = Some(Committed::TimedOut);
            } else {
                owed += 1;
            }
        }
        if owed > 0 {
            self.watchdog
                .step(format!("waiting for the commits of {owed} late frames"));
            std::thread::scope(|scope| {
                for ((_, ticket, _), outcome) in waits.iter_mut().filter(|(_, o)| o.is_none()) {
                    let late = move || *outcome = Some(ticket.wait(Duration::ZERO));
                    let spawned = std::thread::Builder::new()
                        .name("metator-late-frame".into())
                        .stack_size(256 << 10)
                        .spawn_scoped(scope, late);
                    if let Err(e) = spawned {
                        tracing::warn!("chrome: no thread to wait for a late frame ({e})");
                    }
                }
            });
            // A thread that could not be started: waited for here.
            for ((_, ticket, _), outcome) in waits.iter_mut().filter(|(_, o)| o.is_none()) {
                *outcome = Some(ticket.wait(Duration::ZERO));
            }
            tracing::debug!(
                "chrome: {owed} late frames committed {:.0} ms into the update's wait",
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
        waits
            .into_iter()
            .map(|((id, _, _), outcome)| {
                let outcome = outcome.unwrap_or(Committed::TimedOut);
                tracing::trace!("frame of window {}: {outcome:?}", id.0);
                (id, outcome)
            })
            .collect()
    }

    /// Redraws that missed their update and windows held for their frame:
    /// what has been drawn since. At the start of an update, before what is
    /// shown is decided.
    fn poll_frames(&mut self) {
        let mut done = Vec::new();
        self.chrome.catching_up.retain_mut(|(id, t)| match t.poll() {
            None => true,
            Some(outcome) => {
                tracing::debug!("frame of window {}: caught up: {outcome:?}", id.0);
                done.push((*id, outcome));
                false
            }
        });
        for (id, outcome) in done {
            // Dropped (a later redraw came first) or anything else that
            // did not commit: drawn only if the last picture has the size.
            if outcome == Committed::Synced || self.frame_presented(id) {
                if let Some(f) = self.chrome.frames.get_mut(&id) {
                    f.shown = true;
                }
            }
        }
        // A held window is shown once its frame's last picture has its size.
        let held: Vec<WindowId> = self.chrome.held.keys().copied().collect();
        for id in held {
            if self.frame_presented(id)
                && let Some(f) = self.chrome.frames.get_mut(&id)
            {
                tracing::debug!("window {}: its frame has drawn, shown", id.0);
                f.shown = true;
                f.fresh = false;
                self.chrome.held.remove(&id);
                self.chrome.unseen.remove(&id);
            }
        }
    }

    /// The frame's last picture has the size it was last redrawn at.
    fn frame_presented(&self, id: WindowId) -> bool {
        let (Some(f), Some(stage)) = (self.chrome.frames.get(&id), self.chrome.stage.as_ref()) else {
            return false;
        };
        let want = f.drawn.map(|(look, inner, _)| {
            let p = geometry::placement(look, &f.metrics, inner);
            (at_least_one(p.size.w), at_least_one(p.size.h))
        });
        want.is_some() && stage.presented(f.scene, 0) == want
    }

    fn sync_frames(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        let ids: Vec<WindowId> = self.mirror.windows.keys().copied().collect();
        for id in ids {
            let Some(target) = targets.windows.get(&id) else {
                continue;
            };
            let decision = self.chrome.decided.get(&id).copied().unwrap_or_default();
            let window = &self.mirror.windows[&id];
            let proxy = window.proxy.clone();
            // Who draws the decorations; a window that places itself is
            // told the server does, and gets nothing (`chrome_sync`).
            let bare = self.model.is_placed(id);
            let server = decision.framed || bare;
            let sent = self.chrome.sent_mode.get(&id).copied();
            let Some(node) = window.node.clone() else {
                continue;
            };
            let dims = window.dimensions.filter(|d| d.w > 0 && d.h > 0);
            if sent != Some(server) && (server || sent.is_some()) {
                proxy.set_decoration_mode(if server {
                    DecorationMode::Server
                } else {
                    DecorationMode::Client
                });
                self.chrome.sent_mode.insert(id, server);
            }
            let Some(look) = decision.look else {
                if self.chrome.frames.contains_key(&id) {
                    self.drop_frame(id);
                }
                // Square, where a tiled window is larger than its slot.
                let clip = target.clip.map(|size| Clip { size, radii: [0.0; 4] });
                if dims.is_some() {
                    self.send_clip(id, &node, clip);
                }
                continue;
            };
            if !self.chrome.frames.contains_key(&id) {
                if !self.may_start(Part::Frame(id)) {
                    continue;
                }
                // A window that has not been on screen yet (or is held for
                // its frame already) shows with the frame's first picture.
                let fresh = dims.is_none() || self.chrome.held.contains_key(&id) || self.chrome.unseen.contains(&id);
                self.make_frame(id, fresh, qh);
            }
            let scale = self.window_scale(id);
            let title = self.mirror.windows[&id].title.clone().unwrap_or_default();
            let app_id = self.mirror.windows[&id].app_id.clone().unwrap_or_default();
            let focused = targets.focus == Some(id);
            let urgent = self.model.window(id).is_some_and(|w| w.urgent);
            let tabs = if self.chrome.can.tabs {
                self.tab_values(id)
            } else {
                Vec::new()
            };
            // The theme goes with the frame's turn to be drawn again
            // (`pick_restyles`).
            let theme = if self.chrome.frames.get(&id).is_some_and(|f| f.restyle) {
                self.chrome.theme_values()
            } else {
                Vec::new()
            };
            let chrome = &mut self.chrome;
            let Some(frame) = chrome.frames.get_mut(&id) else {
                continue;
            };
            let Some(stage) = chrome.stage.as_mut() else {
                continue;
            };
            let name = frame_name(&title, &app_id);
            if frame.a11y_name != name {
                stage.set_accessible_name(frame.scene, &name);
                frame.a11y_name = name;
            }
            let Some(mut inner) = dims else {
                // Not committed yet: nothing to draw around.
                let values = changed(
                    &mut frame.values,
                    vec![Value::text("frame.title", title), Value::text("frame.app_id", app_id)],
                );
                stage.set(frame.scene, &values);
                continue;
            };
            // A tiled window larger than its slot: the frame goes round the
            // part that is shown.
            if let Some(c) = target.clip {
                let i = decision.insets;
                inner = Size::new(
                    inner.w.min(c.w - i.horizontal()).max(1),
                    inner.h.min(c.h - i.vertical()).max(1),
                );
            }
            frame.restyle = false;
            let metrics = frame.metrics;
            let mut values = frame_values(
                &metrics,
                &chrome.settings.buttons,
                look,
                inner,
                &title,
                &app_id,
                target,
                focused,
                urgent,
            );
            if chrome.can.radius_bottom {
                values.push(Value::fact(
                    "frame.radius_b",
                    if target.maximized { 0.0 } else { metrics.radius_bottom },
                ));
            }
            values.extend(theme);
            values.extend(tabs);
            let p = geometry::placement(look, &metrics, inner);
            if frame.offset != Some(p.offset) {
                frame.decoration.set_offset(p.offset.x, p.offset.y);
                frame.offset = Some(p.offset);
            }
            // Where the frame is on the screen: the content's corner (the
            // target is the content's box by now, `chrome_prepare`) and the
            // frame's offset from it.
            let at = target
                .rect
                .filter(|_| target.visible)
                .map(|content| (content.x + p.offset.x, content.y + p.offset.y));
            if frame.a11y_at != at {
                stage.set_screen_position(frame.scene, at);
                frame.a11y_at = at;
            }
            let now = shape(look, inner, scale);
            let values = changed(&mut frame.values, values);
            if frame.drawn != Some(now) {
                tracing::trace!("frame of window {}: redrawn round {}x{}", id.0, inner.w, inner.h);
                let size = (at_least_one(p.size.w), at_least_one(p.size.h));
                // Out of step after a redraw missed its update, and for as
                // long as that catch-up is still drawing: a redraw in step
                // now would replace it (Dropped) and wait behind it, miss
                // again and send the next one out of step, over and over
                // while the window keeps changing size (on a slow renderer
                // every other update then waited the whole frame wait).
                let catching_up = chrome.catching_up.iter().any(|(w, _)| *w == id);
                if std::mem::take(&mut frame.catch_up) || catching_up {
                    let ticket = stage.resize(frame.scene, 0, size, scale, &values, None);
                    // The one it replaces would only say Dropped.
                    chrome.catching_up.retain(|(w, _)| *w != id);
                    chrome.catching_up.push((id, ticket));
                } else {
                    let decoration = frame.decoration.clone();
                    let claim = std::sync::Arc::new(Claim::default());
                    let ours = claim.clone();
                    let ticket = stage.resize(
                        frame.scene,
                        0,
                        size,
                        scale,
                        &values,
                        Some(Box::new(move || {
                            slow_render();
                            // Only while the update still waits for it.
                            if ours.sync() {
                                decoration.sync_next_commit();
                            }
                        })),
                    );
                    chrome.tickets.push((id, ticket, claim));
                }
                frame.drawn = Some(now);
            } else if !values.is_empty() {
                stage.set(frame.scene, &values);
            }
            // The content's corners follow the frame's; without a frame
            // (maximized), only a window larger than its slot is clipped.
            let clip = geometry::clip(look, &metrics, inner)
                .map(|c| {
                    if target.maximized {
                        Clip { radii: [0.0; 4], ..c }
                    } else {
                        c
                    }
                })
                .or_else(|| {
                    target.clip.map(|_| Clip {
                        size: inner,
                        radii: [0.0; 4],
                    })
                });
            self.send_clip(id, &node, clip);
        }
    }

    /// The tabs a frame names: how many (0 for a window that is not in a
    /// tabbed column), which is shown, their titles.
    fn tab_values(&self, id: WindowId) -> Vec<Value> {
        let tabs = self.model.tabs(id);
        let count = tabs.as_ref().map_or(0, |t| t.windows.len().min(MAX_TABS));
        let mut v = vec![
            Value::fact("frame.tabs", count),
            Value::fact("frame.tab_sel", tabs.as_ref().map_or(0, |t| t.active)),
        ];
        for i in 0..MAX_TABS {
            let title = tabs
                .as_ref()
                .and_then(|t| t.windows.get(i))
                .and_then(|w| self.mirror.windows.get(w))
                .map(|w| w.title.clone().or(w.app_id.clone()).unwrap_or_default())
                .unwrap_or_default();
            v.push(Value::text(format!("frame.tab.{i}"), title));
        }
        v
    }

    /// Sets a window's node clip if it is not the one sent.
    fn send_clip(&mut self, id: WindowId, node: &LimenNodeV1, clip: Option<Clip>) {
        if self.chrome.clips.get(&id).copied() == clip {
            return;
        }
        if self.chrome.clip_instant.insert(id, ()).is_none() {
            node.set_motion_instant(Property::Clip);
        }
        match clip {
            Some(c) => {
                node.set_clip(0, 0, c.size.w, c.size.h, c.radii[0], c.radii[1], c.radii[2], c.radii[3]);
                self.chrome.clips.insert(id, c);
            }
            None => {
                node.set_clip(0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0);
                self.chrome.clips.remove(&id);
            }
        }
    }

    fn make_frame(&mut self, id: WindowId, fresh: bool, qh: &QueueHandle<Wm>) {
        let (Some(compositor), Some(window)) = (&self.chrome.compositor, self.mirror.windows.get(&id)) else {
            return;
        };
        let surface = compositor.create_surface(qh, ());
        let decoration = window
            .proxy
            .get_decoration(&surface, DecorationPlacement::Below, qh, ());
        let a11y_name = frame_name(
            window.title.as_deref().unwrap_or_default(),
            window.app_id.as_deref().unwrap_or_default(),
        );
        let scale = self.window_scale(id);
        let theme = self.chrome.theme_values();
        let Some(stage) = self.chrome.stage.as_mut() else {
            return;
        };
        self.watchdog
            .step(format!("starting the frame scene of window {}", id.0));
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
                // Its buttons (Close, Maximize, Minimize) and title bar
                // read and pressed over AT-SPI; on the bus only while an
                // assistive technology listens.
                stage.expose(scene, &a11y_name, Role::Window);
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
                        values,
                        catch_up: false,
                        fresh,
                        shown: false,
                        a11y_name,
                        a11y_at: None,
                        // Started with the theme and the sizes of now.
                        metrics: self.chrome.metrics,
                        stale: false,
                        restyle: false,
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

    /// Lets go of a window's frame: the role at once (the frame disappears
    /// with limen's next frame), the surface once the scene has let go of
    /// it (on the scene's own time: nothing here waits for it).
    fn drop_frame(&mut self, id: WindowId) {
        // A window held for its frame's first picture has none to wait for
        // now (it went fullscreen, or draws its own decorations).
        self.chrome.held.remove(&id);
        // The window menu is a popup of the frame: it goes first, never
        // outliving its parent (and a menu left without its frame would be
        // made again as a shell surface beside the popup).
        if self.chrome.menu.as_ref().is_some_and(|m| m.window == id) {
            self.close_menu();
        }
        if let Some(frame) = self.chrome.frames.remove(&id) {
            self.watchdog
                .step(format!("stopping the frame scene of window {}", id.0));
            frame.decoration.destroy();
            let surface = frame.surface;
            match self.chrome.stage.as_mut() {
                Some(stage) => stage.stop(frame.scene, Box::new(move || surface.destroy())),
                None => surface.destroy(),
            }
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
        self.chrome.clips.remove(&id);
        self.chrome.held.remove(&id);
        self.chrome.unseen.remove(&id);
        if let Some((_, path)) = self.chrome.icon_files.remove(&id) {
            let _ = std::fs::remove_file(path);
        }
        self.chrome.revival.forget(Part::Frame(id));
        self.chrome.tickets.retain(|(w, _, claim)| {
            // Its decoration goes: nothing more is sent on it.
            *w != id || {
                claim.abandon();
                false
            }
        });
        self.chrome.catching_up.retain(|(w, _)| *w != id);
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.chrome.retired)
            .into_iter()
            .partition(|(w, _, _)| *w == id);
        self.chrome.retired = kept;
        for (_, surface, decoration) in gone {
            decoration.destroy();
            surface.destroy();
        }
        if self.chrome.menu.as_ref().is_some_and(|m| m.window == id) {
            self.close_menu();
        }
    }

    /// The connection is gone: the scenes are left as they are, not
    /// stopped (stopping one joins its render thread, which may be stuck in
    /// the driver on a surface that went with the connection). The process
    /// ends next.
    pub(crate) fn chrome_abandon(&mut self) {
        if let Some(stage) = self.chrome.stage.take() {
            std::mem::forget(stage);
        }
    }

    /// Destroys everything, after `finished`.
    pub(crate) fn chrome_teardown(&mut self) {
        self.close_menu();
        self.destroy_switcher();
        self.destroy_overview_surfaces();
        self.zoom_teardown();
        self.destroy_hint();
        let ids: Vec<WindowId> = self.chrome.frames.keys().copied().collect();
        for id in ids {
            self.drop_frame(id);
        }
        for (_, surface, decoration) in std::mem::take(&mut self.chrome.retired) {
            decoration.destroy();
            surface.destroy();
        }
        for (_, (_, path)) in std::mem::take(&mut self.chrome.icon_files) {
            let _ = std::fs::remove_file(path);
        }
        self.chrome.input.teardown();
    }

    // Shell surfaces -------------------------------------------------------------

    /// A new shell surface with a scene on it: `sheets` surfaces of one
    /// scene, the first returned as a [`Shell`], the others as plain
    /// (surface, shell, node). With `a11y`, the scene is a window of
    /// metator's on AT-SPI by that name and role (while an assistive
    /// technology listens).
    fn make_shells(
        &mut self,
        kind: Kind,
        rects: &[IRect],
        scale: f64,
        values: &[Value],
        a11y: Option<(&str, Role)>,
        qh: &QueueHandle<Wm>,
    ) -> Option<(Shell, Vec<ShellParts>)> {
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
                size: (at_least_one(r.w), at_least_one(r.h)),
                scale,
            })
            .collect();
        let mut all = self.chrome.theme_values();
        all.extend_from_slice(values);
        self.watchdog.step(format!("starting the {} scene", kind.name()));
        let stage = self.chrome.stage.as_mut()?;
        match stage.start(kind, views, &all) {
            Ok(scene) => {
                if let Some((name, role)) = a11y {
                    stage.expose(scene, name, role);
                    stage.set_screen_position(scene, Some((rects[0].x, rects[0].y)));
                }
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
                        a11y_focus: None,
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

    /// Lets go of a shell surface: its node and role at once (it disappears
    /// with limen's next frame), the surface once the scene has let go of it.
    fn destroy_shell(&mut self, shell: Shell) {
        self.watchdog.step("stopping the scene of a shell surface");
        shell.node.destroy();
        shell.shell.destroy();
        let surface = shell.surface;
        match self.chrome.stage.as_mut() {
            Some(stage) => stage.stop(shell.scene, Box::new(move || surface.destroy())),
            None => surface.destroy(),
        }
    }

    /// One of metator's shell surfaces has the keyboard (the switcher, the
    /// overview, the window menu as a shell surface): until it gives it
    /// back ([`Wm::unfocus_shell`]), a change of the focused window is not
    /// sent (`sync_focus`). It would take the keyboard from it: the
    /// switcher would never see its modifiers released, Escape and the
    /// overview's filter would go to an application.
    pub(crate) fn chrome_has_keyboard(&self) -> bool {
        self.chrome.switcher_focused
            || self.chrome.overview_surfaces.as_ref().is_some_and(|s| s.focused)
            || self.chrome.menu.as_ref().is_some_and(|m| m.focused)
            || self.keymode_focused()
            || self.zoom_has_keyboard()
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
            .and_then(|o| {
                o.workspaces
                    .iter()
                    .position(|w| w.id == ws)
                    .map(|i| (i > 0, i + 1 < o.workspaces.len()))
            })
            .unwrap_or((false, false));
        let items = menu::with_flags(
            menu::items(
                window.maximized,
                window.floating,
                self.model.mode().tiled(),
                above,
                below,
            ),
            window.on_top,
            window.sticky,
        );
        // The press that asked for it: where it was on the frame and its
        // serial (the popup's grab names it). The scene asks on its own time,
        // and the pointer may have gone on meanwhile, to the menu an earlier
        // press opened or off the frame: before, such a menu was not opened
        // ("the pointer is not on its frame"), and three quick right clicks
        // could leave none (the e2e window menu test, once under load).
        let (on_frame, serial) = match self.chrome.input.frame_press(id) {
            Some((at, serial)) => (Some(at), serial),
            None => (self.chrome.input.pointer_on_frame(id), self.chrome.input.press_serial()),
        };
        let anchor = on_frame.map(|(x, y)| (x.round() as i32, y.round() as i32));
        // Where it was, in global coordinates.
        let at = on_frame.and_then(|(x, y)| {
            let pos = self.mirror.windows.get(&id)?.sent.position?;
            let off = self.chrome.frames.get(&id)?.offset?;
            Some(Point::new(
                pos.x + off.x + x.round() as i32,
                pos.y + off.y + y.round() as i32,
            ))
        });
        let Some(at) = at else {
            tracing::debug!(
                "window {}: no menu, no press on its frame (on the frame: {:?})",
                id.0,
                on_frame
            );
            return;
        };
        self.show_menu(id, items, at, anchor.unwrap_or_default(), serial, false);
    }

    /// The window menu of the focused window, from the `window-menu`
    /// action: under the pointer when it is on the window, else at the
    /// window's top left corner, inside it; for a window with or without a
    /// frame (vitrum's windows have none).
    fn open_menu_free(&mut self) {
        if !self.chrome.active() {
            return;
        }
        let Some(id) = self.model.focus() else {
            return;
        };
        let Some(window) = self.model.window(id) else {
            return;
        };
        let ws = window.workspace;
        let (above, below) = self
            .model
            .output_of(ws)
            .and_then(|o| {
                o.workspaces
                    .iter()
                    .position(|w| w.id == ws)
                    .map(|i| (i > 0, i + 1 < o.workspaces.len()))
            })
            .unwrap_or((false, false));
        let items = menu::with_flags(
            menu::items(
                window.maximized,
                window.floating,
                self.model.mode().tiled(),
                above,
                below,
            ),
            window.on_top,
            window.sticky,
        );
        let Some(rect) = self.model.drawn_rect(id) else {
            return;
        };
        let at = match self.model.pointer().filter(|p| rect.contains(*p)) {
            Some(p) => Point::new(p.x.round() as i32, p.y.round() as i32),
            None => Point::new(rect.x + 16, rect.y + 16),
        };
        self.show_menu(id, items, at, (0, 0), 0, true);
    }

    fn show_menu(
        &mut self,
        id: WindowId,
        items: Vec<menu::Item>,
        at: Point,
        anchor: (i32, i32),
        serial: u32,
        free: bool,
    ) {
        let Some(ws) = self.model.window(id).map(|w| w.workspace) else {
            return;
        };
        let area = self
            .model
            .output_of(ws)
            .map(|o| o.area)
            .unwrap_or(IRect::new(at.x, at.y, 400, 400));
        let card = menu::Card::menu_with(&self.chrome.sizes.menu, self.chrome.appearance.font_size);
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
            anchor,
            serial,
            rect,
            focused: false,
            free,
        });
        self.manager.update_dirty();
    }

    pub(crate) fn close_menu(&mut self) {
        if let Some(mut m) = self.chrome.menu.take() {
            if let Some(shell) = m.shell.take() {
                self.destroy_shell(shell);
            }
            if let Some(p) = m.popup.take() {
                // The popup goes now, in this order, before anything else is
                // sent: destroying it unmaps it and ends its grab, so a menu
                // opened next (a second right click, another window's frame)
                // grabs on the frame again and not beside a popup still
                // holding the grab, which the compositor answers with
                // `xdg_wm_base.not_the_topmost_popup` and the end of the
                // connection. Only the `wl_surface` waits for the scene to
                // let go of it: buffers committed to an xdg_surface's
                // surface after its role object is gone are only not shown.
                // A configure still on its way is for a destroyed object
                // and never acked.
                p.popup.destroy();
                p.xdg_surface.destroy();
                let surface = p.surface;
                match (self.chrome.stage.as_mut(), p.scene) {
                    (Some(stage), Some(scene)) => stage.stop(scene, Box::new(move || surface.destroy())),
                    _ => surface.destroy(),
                }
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
        if !m.free
            && let (Some(wm_base), Some(seat)) = (self.chrome.wm_base.clone(), self.chrome.input.wl_seat())
        {
            match decoration {
                Some(decoration) => self.sync_menu_popup(&wm_base, &decoration, &seat, qh),
                // A popup of a frame that is not there (any more): never a
                // shell surface beside it.
                None => self.close_menu(),
            }
            return;
        }
        let rect = m.rect;
        let values = Self::menu_values(m);
        let scale = self.window_scale(m.window);
        if m.shell.is_none() {
            if !self.may_start(Part::Menu) {
                return;
            }
            let made = self.make_shells(Kind::Menu, &[rect], scale, &values, Some((MENU_NAME, Role::Dialog)), qh);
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
        let zone = m.selected.map(|i| format!("row.{i}"));
        let shell = m.shell.as_mut().expect("made above");
        Self::place_shell(shell, rect);
        shell.node.place_top();
        let values = changed(&mut shell.values, values);
        if let Some(stage) = self.chrome.stage.as_mut() {
            stage.set(shell.scene, &values);
            tell_focus(stage.as_mut(), shell.scene, &mut shell.a11y_focus, zone);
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
    fn sync_menu_popup(
        &mut self,
        wm_base: &XdgWmBase,
        decoration: &LimenDecorationV1,
        seat: &WlSeat,
        qh: &QueueHandle<Wm>,
    ) {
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
            positioner.set_size(size.w.max(1), size.h.max(1));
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
                acked: false,
                scene: None,
                values: BTreeMap::new(),
                a11y_focus: None,
            });
            return;
        }
        let zone = m.selected.map(|i| format!("row.{i}"));
        let p = m.popup.as_mut().expect("checked");
        if let Some(scene) = p.scene {
            let values = changed(&mut p.values, values);
            if let Some(stage) = self.chrome.stage.as_mut() {
                stage.set(scene, &values);
                tell_focus(stage.as_mut(), scene, &mut p.a11y_focus, zone);
            }
        } else if p.acked {
            // Its scene stopped: a new one on the same surface.
            let xdg_surface = p.xdg_surface.clone();
            if self.may_start(Part::Menu) {
                self.menu_popup_configured(&xdg_surface);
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
            size: (at_least_one(w), at_least_one(h)),
            scale,
        };
        match stage.start(Kind::Menu, vec![view], &values) {
            Ok(scene) => {
                stage.expose(scene, MENU_NAME, Role::Dialog);
                // limen gives the popup the keyboard with its grab, which
                // may be before its scene started: told now, so the menu is
                // the active window for assistive technologies.
                if self.chrome.input.keyboard_on() == Some(input::Owner::Menu) {
                    stage.keyboard_focus(scene, 0, true);
                }
                let p = self
                    .chrome
                    .menu
                    .as_mut()
                    .and_then(|m| m.popup.as_mut())
                    .expect("checked");
                p.scene = Some(scene);
                // A new scene knows nothing of metator's focus yet.
                p.a11y_focus = None;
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
            menu::Item::OnTop | menu::Item::NotOnTop => Some(Input::Command(Command::ToggleOnTop)),
            menu::Item::AllWorkspaces | menu::Item::OneWorkspace => Some(Input::Command(Command::ToggleSticky)),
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

    fn switcher_layout(&self) -> switcher::Layout {
        switcher::Layout::new(&self.chrome.sizes.switcher, self.chrome.appearance.font_size)
    }

    fn switcher_area(&self) -> Option<(crate::model::OutputId, IRect)> {
        let o = self.model.focused_output()?;
        self.model.outputs().iter().find(|x| x.id == o).map(|x| (x.id, x.area))
    }

    /// How many windows (rows or cards) fit on the output, and the first
    /// one shown.
    fn switcher_rows(&self, area: IRect) -> (usize, usize) {
        let fit = self.switcher_layout().fit(area);
        let n = self.chrome.switcher.entries().len();
        let first = menu::first_shown(n, fit, self.chrome.switcher.selected().unwrap_or(0));
        (fit.min(n), first)
    }

    pub(crate) fn switcher_rect(&self) -> Option<IRect> {
        let (_, area) = self.switcher_area()?;
        let (rows, _) = self.switcher_rows(area);
        let size = self.switcher_layout().size(rows);
        Some(IRect::new(
            area.x + (area.w - size.w) / 2,
            area.y + (area.h - size.h) / 2,
            size.w,
            size.h,
        ))
    }

    fn sync_switcher(&mut self, qh: &QueueHandle<Wm>) {
        if !self.chrome.switcher.is_open() {
            self.destroy_switcher();
            return;
        }
        let (Some(rect), Some((output, area))) = (self.switcher_rect(), self.switcher_area()) else {
            return;
        };
        let layout = self.switcher_layout();
        let card = layout.list;
        let (rows, first) = self.switcher_rows(area);
        let entries: Vec<switcher::Entry> = self.chrome.switcher.entries().to_vec();
        let selected = self.chrome.switcher.selected().unwrap_or(0);
        let font_size = self.chrome.appearance.font_size;
        let sizes = self.chrome.sizes.switcher;
        let boxed = layout.thumb_box(&sizes, font_size, 0);
        let mut values = vec![
            Value::fact("sw.count", rows),
            Value::fact("sw.sel", selected as i64 - first as i64),
            Value::fact("sw.w", if layout.cards.is_some() { rect.w } else { card.width }),
            Value::fact("sw.row", card.row),
            Value::fact("sw.pad", card.pad),
            Value::fact("sw.total", entries.len()),
            Value::fact("sw.tx", boxed.x),
            Value::fact("sw.tw", boxed.w),
            Value::fact("sw.th", boxed.h),
        ];
        // A row of cards: each card's size and the gap, where the live
        // picture's box is in a card, the band for the title.
        if let Some(c) = layout.cards {
            values.extend([
                Value::fact("sw.cw", c.w),
                Value::fact("sw.ch", c.h),
                Value::fact("sw.gap", c.gap),
                Value::fact("sw.inset", c.inset),
                Value::fact("sw.ty", boxed.y),
                Value::fact("sw.title_h", c.title),
            ]);
        }
        // The chosen window's title (a row of cards shows it under the row).
        let chosen = entries.get(selected).map_or(String::new(), |e| {
            if e.title.is_empty() {
                e.app_id.clone()
            } else {
                e.title.clone()
            }
        });
        values.push(Value::text("sw.title", chosen));
        // Each row's live thumbnail goes into the box, fitted.
        let mut thumbs = Vec::new();
        for (i, e) in entries.iter().skip(first).take(rows).enumerate() {
            let title = if e.title.is_empty() {
                e.app_id.clone()
            } else {
                e.title.clone()
            };
            let (icon, letter) = self.icon_of(e.window);
            let urgent = self.model.window(e.window).is_some_and(|w| w.urgent);
            let content = self
                .mirror
                .windows
                .get(&e.window)
                .and_then(|w| w.dimensions)
                .filter(|d| d.w > 0 && d.h > 0);
            let row_box = layout.thumb_box(&sizes, font_size, i);
            // A switcher without miniatures (a look's list) has no box.
            let fitted = content
                .filter(|_| layout.has_thumbs(&sizes))
                .map(|c| switcher::fit(row_box, c));
            // In a row of cards, a secret window (a password manager, a
            // rule's `secret`) shows a plain plate of its shape, as in a
            // capture: no live picture. The list keeps its miniature, as
            // the overview shows the window as it is on the screen.
            let secret = layout.cards.is_some()
                && self
                    .model
                    .window(e.window)
                    .is_some_and(|w| crate::rules::is_secret(self.model.rules(), &w.info));
            let workspace = self.model.window_workspace_label(e.window).unwrap_or(0);
            values.push(Value::text(format!("sw.{i}.title"), title));
            values.push(Value::text(format!("sw.{i}.app"), e.app_id.clone()));
            values.push(Value::fact(format!("sw.{i}.has_icon"), !icon.is_empty()));
            values.push(Value::text(format!("sw.{i}.icon"), icon));
            values.push(Value::text(format!("sw.{i}.letter"), letter));
            values.push(Value::fact(format!("sw.{i}.minimized"), e.minimized));
            values.push(Value::fact(format!("sw.{i}.urgent"), urgent));
            values.push(Value::fact(format!("sw.{i}.fw"), fitted.map_or(0, |f| f.w)));
            values.push(Value::fact(format!("sw.{i}.fh"), fitted.map_or(0, |f| f.h)));
            values.push(Value::fact(format!("sw.{i}.secret"), secret));
            values.push(Value::fact(format!("sw.{i}.ws"), workspace));
            if let Some(f) = fitted.filter(|_| !secret) {
                thumbs.push((e.window, f.translated(rect.x, rect.y)));
            }
        }
        let scale = self.output_scale(output);
        if self.chrome.switcher_shell.is_none() {
            if !self.may_start(Part::Switcher) {
                return;
            }
            match self.make_shells(
                Kind::Switcher,
                &[rect],
                scale,
                &values,
                Some((SWITCHER_NAME, Role::Dialog)),
                qh,
            ) {
                Some((shell, _)) => {
                    self.chrome.switcher_shell = Some(shell);
                    self.chrome.switcher_hold.made(Instant::now());
                }
                None => {
                    self.chrome.switcher.cancel();
                    return;
                }
            }
        }
        // The selected row, for assistive technologies (`item.N` among the
        // rows shown, as `sw.sel` counts it).
        let zone = (!entries.is_empty()).then(|| format!("item.{}", selected.saturating_sub(first)));
        let shell = self.chrome.switcher_shell.as_mut().expect("made above");
        let resize = shell.rect.size() != rect.size();
        Self::place_shell(shell, rect);
        shell.node.place_top();
        let values = changed(&mut shell.values, values);
        if let Some(stage) = self.chrome.stage.as_mut() {
            if resize {
                let shell_proxy = shell.shell.clone();
                let claim = std::sync::Arc::new(Claim::default());
                let ours = claim.clone();
                let t = stage.resize(
                    shell.scene,
                    0,
                    (at_least_one(rect.w), at_least_one(rect.h)),
                    scale,
                    &values,
                    Some(Box::new(move || {
                        // Only while the update still waits for it.
                        if ours.sync() {
                            shell_proxy.sync_next_commit();
                        }
                    })),
                );
                self.chrome.tickets.push((WindowId(0), t, claim));
            } else {
                stage.set(shell.scene, &values);
            }
            tell_focus(stage.as_mut(), shell.scene, &mut shell.a11y_focus, zone);
        }
        let shell_node = shell.node.clone();
        // The keyboard once it has drawn; closed if it does not draw or the
        // keyboard does not come (`hold.rs`).
        let (scene, shell_proxy) = (shell.scene, shell.shell.clone());
        match self.hold_verdict(scene, HoldOf::Switcher) {
            hold::Verdict::Focus => {
                self.chrome.switcher_focused = true;
                self.focus_shell(&shell_proxy);
            }
            hold::Verdict::Close(why) => {
                tracing::warn!("the switcher closes: {why}");
                let o = self.chrome.switcher.cancel();
                self.switcher_outcome(o);
                self.destroy_switcher();
                return;
            }
            hold::Verdict::Wait(_) | hold::Verdict::Keep => {}
        }
        // Live thumbnails in the boxes the scene keeps for them: the
        // window's own content (a view of it), above the card.
        let radius = self.chrome.sizes.switcher.thumb_radius * sizes::ui(font_size);
        let mut keep = Vec::new();
        for (id, thumb) in thumbs {
            let Some(window) = self.mirror.windows.get(&id) else {
                continue;
            };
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
                thumb_state
                    .node
                    .set_clip(0, 0, thumb.w, thumb.h, radius, radius, radius, radius);
                thumb_state.placed = Some(thumb);
            }
            thumb_state.node.place_above(&shell_node);
        }
        let gone: Vec<WindowId> = self
            .chrome
            .thumbs
            .keys()
            .filter(|w| !keep.contains(w))
            .copied()
            .collect();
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
        self.chrome.switcher_hold.reset();
    }

    /// The row of the switcher at a point of its card.
    /// The open switcher as the state says it (`state_out::SwitcherState`).
    pub(crate) fn switcher_state(&self) -> Option<crate::state_out::SwitcherState> {
        if !self.chrome.switcher.is_open() {
            return None;
        }
        let rect = self.switcher_rect()?;
        let (_, area) = self.switcher_area()?;
        let (rows, first) = self.switcher_rows(area);
        let rules = self.model.rules();
        let ident = |id: WindowId| self.model.window(id).and_then(|w| w.info.identifier.clone());
        let entries = self.chrome.switcher.entries();
        let layout = self.switcher_layout();
        let sizes = &self.chrome.sizes.switcher;
        let font_size = self.chrome.appearance.font_size;
        let global = |r: IRect| [rect.x + r.x, rect.y + r.y, r.w, r.h];
        Some(crate::state_out::SwitcherState {
            layout: if layout.cards.is_some() { "cards" } else { "list" },
            rect: [rect.x, rect.y, rect.w, rect.h],
            windows: entries
                .iter()
                .skip(first)
                .take(rows)
                .enumerate()
                .map(|(i, e)| crate::state_out::SwitcherWindow {
                    rect: global(layout.item_rect(i, rect.w)),
                    picture: self
                        .mirror
                        .windows
                        .get(&e.window)
                        .and_then(|w| w.dimensions)
                        .filter(|d| d.w > 0 && d.h > 0 && layout.has_thumbs(sizes))
                        .map(|c| global(switcher::fit(layout.thumb_box(sizes, font_size, i), c))),
                    window: ident(e.window),
                    workspace: self.model.window_workspace_label(e.window).unwrap_or(0),
                    secret: layout.cards.is_some()
                        && self
                            .model
                            .window(e.window)
                            .is_some_and(|w| crate::rules::is_secret(rules, &w.info)),
                })
                .collect(),
            selected: self
                .chrome
                .switcher
                .selected()
                .and_then(|i| entries.get(i))
                .and_then(|e| ident(e.window)),
        })
    }

    pub(crate) fn switcher_row_at(&self, x: f64, y: f64) -> Option<usize> {
        let (_, area) = self.switcher_area()?;
        let (rows, first) = self.switcher_rows(area);
        self.switcher_layout().item_at(rows, x, y).map(|r| r + first)
    }

    // The overview --------------------------------------------------------------

    /// Opens the overview on an output: of its shown workspace, or, for
    /// programs (`apps`, by app id), of their windows on every workspace
    /// of the output, named `label`. Open already, it starts again with
    /// these.
    fn open_overview_on(&mut self, output: crate::model::OutputId, apps: Vec<String>, label: String) {
        self.close_menu();
        self.chrome.switcher.cancel();
        // Open already: what it showed goes back as well.
        let before = if self.chrome.overview.open {
            self.overview_moved()
        } else {
            Vec::new()
        };
        self.chrome.overview.close();
        self.chrome.overview.apps = apps;
        self.chrome.overview.label = label;
        self.chrome.overview_output = Some(output);
        let grid = self.overview_grid(output);
        self.chrome.overview.open(grid, self.model.focus());
        let mut moved = before;
        moved.extend(self.overview_moved());
        self.motion_for_overview(moved);
        self.manager.update_dirty();
    }

    /// Leaves the overview, focusing a window if one was picked.
    /// The overview is open and its overlay does not hold the keyboard yet
    /// (`hold.rs`): an Escape typed now would reach the focused window, so
    /// a binding of its own takes it (`KeyBindings::set_escape`).
    pub(crate) fn overview_waits_for_keys(&self) -> bool {
        (self.chrome.overview.open && self.chrome.overview_hold.waits_for_keys()) || self.zoom_waits_for_keys()
    }

    /// The Escape of `KeyBindings::set_escape` was pressed: the overview
    /// leaves, as an Escape in its overlay makes it (found in a soak run: an
    /// Escape right after the overview was asked for left it open).
    pub(crate) fn escape_pressed(&mut self) {
        if self.chrome.overview.open {
            tracing::debug!("Escape before the overview held the keyboard: the overview leaves");
            self.leave_overview(None);
        }
        if self.chrome.zoom.zoom.open {
            tracing::debug!("Escape before the overview held the keyboard: the overview leaves");
            self.zoom_leave(None);
        }
    }

    pub(crate) fn leave_overview(&mut self, pick: Option<WindowId>) {
        if !self.chrome.overview.open {
            return;
        }
        let moved = self.overview_moved();
        self.chrome.overview.close();
        self.chrome.overview_output = None;
        if let Some(id) = pick {
            self.pending
                .push(Pending::Input(Input::Command(Command::FocusWindow(id))));
        }
        self.motion_for_overview(moved);
        self.manager.update_dirty();
    }

    /// The windows the overview moves (or moved) onto its grid and back:
    /// its output's shown workspace's and those it lays out.
    fn overview_moved(&self) -> Vec<WindowId> {
        let mut ids: Vec<WindowId> = self
            .chrome
            .overview_output
            .or(self.model.focused_output())
            .and_then(|o| self.model.outputs().iter().find(|x| x.id == o))
            .and_then(|o| o.active_workspace())
            .map(|ws| ws.windows.clone())
            .unwrap_or_default();
        if self.chrome.overview.open {
            for c in &self.chrome.overview.grid.cells {
                if !ids.contains(&c.window) {
                    ids.push(c.window);
                }
            }
        }
        ids
    }

    /// With reduced motion, the windows go to and from the grid without
    /// flying: their position and scale change at once in this update and
    /// get their spring back in the next one.
    fn motion_for_overview(&mut self, windows: Vec<WindowId>) {
        if !self.chrome.appearance.reduced_motion {
            return;
        }
        // Sent in this update's sync (motion is update state).
        for id in windows {
            if !self.chrome.restore_motion.contains(&id) {
                self.chrome.restore_motion.push(id);
            }
        }
    }

    /// The windows the overview of an output may show, in order, before
    /// what is typed narrows them: the shown workspace's (in its layout's
    /// order, then the free ones), or, opened for programs, theirs on every
    /// workspace of the output, top to bottom. Not the scratchpad's hidden
    /// windows.
    fn overview_windows(&self, output: crate::model::OutputId) -> Vec<WindowId> {
        let apps = &self.chrome.overview.apps;
        overview_windows_of(&self.model, output, apps)
    }

    fn overview_grid(&self, output: crate::model::OutputId) -> overview::Grid {
        let Some(o) = self.model.outputs().iter().find(|x| x.id == output) else {
            return overview::Grid::default();
        };
        let filter = &self.chrome.overview.filter;
        let items: Vec<overview::Item> = self
            .overview_windows(output)
            .into_iter()
            .filter_map(|id| {
                let w = self.model.window(id)?;
                // Typed: only the windows whose title or app id has it.
                if !overview::matches(
                    filter,
                    w.info.title.as_deref().unwrap_or(""),
                    w.info.app_id.as_deref().unwrap_or(""),
                ) {
                    return None;
                }
                let size = self
                    .model
                    .shown_rect(id)
                    .map(|r| r.size())
                    .or(w.size)
                    .unwrap_or(Size::new(400, 300));
                Some(overview::Item { window: id, size })
            })
            .collect();
        let m = overview::Metrics::with(&self.chrome.sizes.overview, self.chrome.appearance.font_size);
        // The whole output: the bar is hidden under the overview.
        overview::layout(o.geometry, &items, o.workspaces.len(), &m)
    }

    /// Puts the windows of the overview's workspace (opened for programs:
    /// theirs, from any workspace of the output) on its grid; the shown
    /// workspace's others are hidden while it is open.
    fn lay_out_overview(&mut self, targets: &mut Targets) {
        let Some(output) = self.chrome.overview_output else {
            return;
        };
        let grid = self.overview_grid(output);
        self.chrome.overview.relayout(grid);
        for id in self.overview_moved() {
            let Some(target) = targets.windows.get_mut(&id) else {
                continue;
            };
            match self.chrome.overview.grid.cells.iter().find(|c| c.window == id) {
                Some(cell) => {
                    let insets = self.chrome.decided.get(&id).map_or(Insets::NONE, |d| d.insets);
                    // A window being dragged follows the pointer.
                    let (dx, dy) = self
                        .chrome
                        .overview
                        .drag
                        .filter(|d| d.window == id)
                        .map_or((0.0, 0.0), |d| d.offset());
                    let x = f64::from(cell.rect.x) + f64::from(insets.left) * cell.scale + dx;
                    let y = f64::from(cell.rect.y) + f64::from(insets.top) * cell.scale + dy;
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

    fn overview_values(&mut self, origin: Point) -> Vec<Value> {
        let icons: Vec<(String, String)> = self
            .chrome
            .overview
            .grid
            .cells
            .iter()
            .map(|c| c.window)
            .collect::<Vec<_>>()
            .into_iter()
            .map(|w| self.icon_of(w))
            .collect();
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
                .map(|w| {
                    (
                        w.info.title.clone().unwrap_or_default(),
                        w.info.app_id.clone().unwrap_or_default(),
                    )
                })
                .unwrap_or_default();
            v.push(Value::fact(format!("ov.{i}.x"), c.rect.x - origin.x));
            v.push(Value::fact(format!("ov.{i}.y"), c.rect.y - origin.y));
            v.push(Value::fact(format!("ov.{i}.w"), c.rect.w));
            v.push(Value::fact(format!("ov.{i}.h"), c.rect.h));
            v.push(Value::fact(format!("ov.{i}.ly"), c.label.y - origin.y));
            v.push(Value::fact(format!("ov.{i}.lx"), c.label.x - origin.x));
            v.push(Value::fact(format!("ov.{i}.lw"), c.label.w));
            v.push(Value::fact(format!("ov.{i}.lh"), c.label.h));
            v.push(Value::text(
                format!("ov.{i}.title"),
                if title.is_empty() { app.clone() } else { title },
            ));
            v.push(Value::text(format!("ov.{i}.app"), app));
            let (icon, letter) = icons.get(i).cloned().unwrap_or_default();
            v.push(Value::fact(format!("ov.{i}.has_icon"), !icon.is_empty()));
            v.push(Value::text(format!("ov.{i}.icon"), icon));
            v.push(Value::text(format!("ov.{i}.letter"), letter));
            let urgent = self.model.window(c.window).is_some_and(|w| w.urgent);
            v.push(Value::fact(format!("ov.{i}.urgent"), urgent));
        }
        let output = self
            .chrome
            .overview_output
            .and_then(|id| self.model.outputs().iter().find(|o| o.id == id));
        let active = output.map_or(0, |o| o.active);
        v.push(Value::fact("ws.count", o.grid.strip.len()));
        v.push(Value::fact("ws.active", active));
        if self.chrome.can.overview_filter {
            v.push(Value::text("ov.filter", o.filter.clone()));
            v.push(Value::fact("ov.filtering", !o.filter.is_empty()));
        }
        if self.chrome.can.overview_app {
            v.push(Value::text("ov.app_filter", o.label.clone()));
            v.push(Value::fact("ov.app_filtering", !o.apps.is_empty()));
        }
        if self.chrome.can.overview_drop {
            let over = o.drag.and_then(|d| d.over).map_or(-1, |k| k as i64);
            v.push(Value::fact("ws.drop", over));
        }
        if self.chrome.can.overview_names {
            for k in 0..overview::MAX_WORKSPACES {
                let name = output
                    .and_then(|o| o.workspaces.get(k))
                    .and_then(|w| w.name.clone())
                    .unwrap_or_default();
                v.push(Value::fact(format!("ws.{k}.named"), !name.is_empty()));
                v.push(Value::text(format!("ws.{k}.name"), name));
            }
        }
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
                .map(|c| c.scale)
                .or_else(|| self.chrome.zoom.scales.get(id).copied())
                .unwrap_or(1.0);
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
        // The selected window (`win.N`, the cell `ov.sel` names), or with
        // no window the shown workspace's pill (`desk.K`).
        let zone = if self.chrome.overview.grid.cells.is_empty() {
            let active = self
                .model
                .outputs()
                .iter()
                .find(|o| o.id == output)
                .map_or(0, |o| o.active);
            format!("desk.{active}")
        } else {
            format!("win.{}", self.chrome.overview.selected)
        };
        values.push(Value::fact("ov.w", geometry.w));
        values.push(Value::fact("ov.h", geometry.h));
        let scale = self.output_scale(output);
        let back_values = [
            Value::fact("ov.layer", "backdrop"),
            Value::fact("ov.w", geometry.w),
            Value::fact("ov.h", geometry.h),
        ];
        let mut over_values = vec![Value::fact("ov.layer", "overlay")];
        over_values.extend(values.iter().cloned());
        if self.chrome.overview_surfaces.is_none() {
            let back = self.make_shells(Kind::Overview, &[geometry], scale, &back_values, None, qh);
            let over = self.make_shells(
                Kind::Overview,
                &[geometry],
                scale,
                &over_values,
                Some((OVERVIEW_NAME, Role::Window)),
                qh,
            );
            match (back, over) {
                (Some((backdrop, _)), Some((overlay, _))) => {
                    self.chrome.overview_surfaces = Some(OverviewSurfaces {
                        backdrop: Some(backdrop),
                        overlay: Some(overlay),
                        focused: false,
                    });
                    self.chrome.overview_hold.made(Instant::now());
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
        // A side whose scene stopped is started again (`revive`).
        let missing = self
            .chrome
            .overview_surfaces
            .as_ref()
            .map_or((false, false), |s| (s.backdrop.is_none(), s.overlay.is_none()));
        if missing.0 && self.may_start(Part::Backdrop) {
            let made = self.make_shells(Kind::Overview, &[geometry], scale, &back_values, None, qh);
            if let Some(s) = self.chrome.overview_surfaces.as_mut() {
                s.backdrop = made.map(|(shell, _)| shell);
            }
        }
        if missing.1 && self.may_start(Part::Overlay) {
            let made = self.make_shells(
                Kind::Overview,
                &[geometry],
                scale,
                &over_values,
                Some((OVERVIEW_NAME, Role::Window)),
                qh,
            );
            if made.is_some() {
                self.chrome.overview_hold.made(Instant::now());
            }
            if let Some(s) = self.chrome.overview_surfaces.as_mut() {
                s.overlay = made.map(|(shell, _)| shell);
            }
        }
        let s = self.chrome.overview_surfaces.as_mut().expect("made above");
        if let Some(backdrop) = s.backdrop.as_mut() {
            Self::place_shell(backdrop, geometry);
            backdrop.node.place_bottom();
        }
        let Some(overlay) = s.overlay.as_mut() else {
            return;
        };
        Self::place_shell(overlay, geometry);
        overlay.node.place_top();
        let values = changed(&mut overlay.values, values);
        if let Some(stage) = self.chrome.stage.as_mut() {
            stage.set(overlay.scene, &values);
            tell_focus(stage.as_mut(), overlay.scene, &mut overlay.a11y_focus, Some(zone));
        }
        let (scene, shell) = (overlay.scene, overlay.shell.clone());
        // The keyboard once the overlay has drawn; the overview leaves if
        // it does not draw or the keyboard does not come (`hold.rs`).
        match self.hold_verdict(scene, HoldOf::Overview) {
            hold::Verdict::Focus => {
                if let Some(s) = self.chrome.overview_surfaces.as_mut() {
                    s.focused = true;
                }
                self.focus_shell(&shell);
            }
            hold::Verdict::Close(why) => {
                tracing::warn!("the overview closes: {why}");
                self.leave_overview(None);
            }
            hold::Verdict::Wait(_) | hold::Verdict::Keep => {}
        }
    }

    /// What the switcher (`overview` false) or the overview's overlay may
    /// do with the keyboard now; asks to be woken while it waits.
    fn hold_verdict(&mut self, scene: SceneId, of: HoldOf) -> hold::Verdict {
        let drawn = self
            .chrome
            .stage
            .as_ref()
            .and_then(|stage| stage.presented(scene, 0))
            .is_some_and(|(w, h)| w > 0 && h > 0);
        let keyboard = self.chrome.input.has_keyboard();
        let now = Instant::now();
        let hold = match of {
            HoldOf::Overview => &mut self.chrome.overview_hold,
            HoldOf::Switcher => &mut self.chrome.switcher_hold,
            HoldOf::Zoom => &mut self.chrome.zoom.hold,
        };
        let verdict = hold.check(now, drawn, keyboard);
        match verdict {
            hold::Verdict::Wait(at) => {
                // Its first picture is looked for as a new frame's is.
                let soon = if hold.focus_sent() {
                    at
                } else {
                    at.min(now + HELD_CHECK)
                };
                self.wake_at(soon);
            }
            // Looked at again when the keyboard should have come.
            hold::Verdict::Focus if keyboard => self.wake_at(now + hold::KeyHold::ENTER),
            _ => {}
        }
        verdict
    }

    /// The keyboard entered one of metator's surfaces: the switcher or the
    /// overview's overlay holds it now.
    pub(crate) fn chrome_keyboard_entered(&mut self, owner: Option<input::Owner>) {
        match owner {
            Some(input::Owner::Switcher) => self.chrome.switcher_hold.entered(),
            Some(input::Owner::Overview) => self.chrome.overview_hold.entered(),
            Some(input::Owner::Zoom(_)) => self.chrome.zoom.hold.entered(),
            Some(input::Owner::Keymode) => self.keymode_entered(),
            _ => {}
        }
    }

    /// The overview's overlay lost the keyboard (to a lock screen, an
    /// exclusive layer): without it Escape and typing go elsewhere, so it
    /// leaves.
    pub(crate) fn chrome_overview_lost_keyboard(&mut self) {
        if self.chrome.overview.open {
            tracing::debug!("the overview lost the keyboard: closed");
            self.leave_overview(None);
        }
    }

    fn destroy_overview_surfaces(&mut self) {
        if let Some(s) = self.chrome.overview_surfaces.take() {
            for shell in s.backdrop.into_iter().chain(s.overlay) {
                self.destroy_shell(shell);
            }
            if s.focused {
                self.unfocus_shell();
            }
        }
        self.chrome.overview_hold.reset();
    }

    pub(crate) fn overview_outcome(&mut self, outcome: overview::Outcome) {
        match outcome {
            overview::Outcome::None => {}
            overview::Outcome::Changed => self.manager.update_dirty(),
            overview::Outcome::Pick(id) => self.leave_overview(Some(id)),
            overview::Outcome::Leave => self.leave_overview(None),
            overview::Outcome::Workspace(k) => {
                // The overview's output (the shell may open it on one that
                // does not have focus).
                // A place picked on screen is the workspace drawn there,
                // never the one a binding's number showed before.
                let command = match self.chrome.overview_output.or(self.model.focused_output()) {
                    Some(output) => Command::FocusWorkspaceOn {
                        output,
                        workspace: k + 1,
                    },
                    None => Command::FocusWorkspace(k + 1),
                };
                self.pending.push(Pending::Input(Input::Command(command)));
                self.manager.update_dirty();
            }
            overview::Outcome::MoveTo(window, workspace) => {
                self.pending.push(Pending::Input(Input::Command(Command::MoveWindowTo {
                    window,
                    workspace,
                })));
                self.manager.update_dirty();
            }
            overview::Outcome::Close(window) => {
                self.chrome.closes.push(window);
                self.manager.update_dirty();
            }
        }
    }

    /// The shell's `action overview [--app ID]... [--output NAME] [--name
    /// TEXT]`: the overview of an output (the focused one without
    /// `--output`), for programs if given. Answered at once: for programs
    /// with no window there nothing opens, with one that window is focused
    /// (no overview for one), else it opens at the next update.
    pub(crate) fn chrome_overview_request(&mut self, request: crate::inbox::OverviewRequest) -> serde_json::Value {
        use serde_json::json;
        if !self.chrome.active() {
            return json!({ "ok": false, "error": "metator draws nothing here (no scenes): there is no overview" });
        }
        let output = match &request.output {
            Some(name) => match self.model.outputs().iter().find(|o| &o.key == name) {
                Some(o) => o.id,
                None => return json!({ "ok": false, "error": format!("no output named \"{name}\"") }),
            },
            None => match self
                .model
                .focused_output()
                .or_else(|| self.model.outputs().first().map(|o| o.id))
            {
                Some(o) => o,
                None => return json!({ "ok": false, "error": "no output" }),
            },
        };
        let key = self
            .model
            .outputs()
            .iter()
            .find(|o| o.id == output)
            .map(|o| o.key.clone())
            .unwrap_or_default();
        let windows = overview_windows_of(&self.model, output, &request.apps);
        let ident = |id: WindowId| self.model.window(id).and_then(|w| w.info.identifier.clone());
        if !request.apps.is_empty() {
            match windows.as_slice() {
                [] => {
                    tracing::info!("ipc: overview of {:?} on {key}: no window", request.apps);
                    return json!({ "ok": true, "overview": "none", "output": key, "windows": 0 });
                }
                [one] => {
                    let one = *one;
                    let window = ident(one);
                    self.leave_overview(None);
                    self.pending
                        .push(Pending::Input(Input::Command(Command::FocusWindow(one))));
                    self.manager.update_dirty();
                    return json!({ "ok": true, "overview": "focused", "output": key, "windows": 1, "window": window });
                }
                _ => {}
            }
        }
        let label = request
            .name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| request.apps.join(", "));
        let shown = windows.len().min(overview::MAX_WINDOWS);
        self.chrome.pending_overview = Some(OverviewFor {
            output,
            apps: request.apps,
            label,
        });
        self.manager.update_dirty();
        json!({ "ok": true, "overview": "open", "output": key, "windows": shown })
    }

    /// Which of metator's own overlays are open, and where (the shell's
    /// `overlays`).
    pub(crate) fn chrome_overlays(&self) -> crate::state_out::OverlaysState {
        use crate::state_out::{MenuState, OverlayState, OverviewState};
        let key = |id: Option<crate::model::OutputId>| {
            id.and_then(|id| self.model.outputs().iter().find(|o| o.id == id))
                .map(|o| o.key.clone())
        };
        let switcher = self.chrome.switcher.is_open();
        let overview = &self.chrome.overview;
        let menu = self.chrome.menu.as_ref().map(|m| m.window);
        crate::state_out::OverlaysState {
            switcher: OverlayState {
                open: switcher,
                output: if switcher {
                    key(self.switcher_area().map(|(o, _)| o))
                } else {
                    None
                },
            },
            overview: OverviewState {
                open: overview.open || self.zoom_open(),
                output: if overview.open {
                    key(self.chrome.overview_output)
                } else if self.zoom_open() {
                    key(self.model.focused_output())
                } else {
                    None
                },
                apps: if overview.open {
                    overview.apps.clone()
                } else {
                    Vec::new()
                },
                name: (overview.open && !overview.apps.is_empty()).then(|| overview.label.clone()),
            },
            menu: MenuState {
                open: menu.is_some(),
                output: key(menu
                    .and_then(|w| self.model.window(w))
                    .and_then(|w| self.model.output_of(w.workspace))
                    .map(|o| o.id)),
                window: menu
                    .and_then(|w| self.model.window(w))
                    .and_then(|w| w.info.identifier.clone()),
            },
        }
    }

    /// The overview's origin on screen (its output's top-left corner).
    pub(crate) fn overview_origin(&self) -> Option<Point> {
        let output = self.chrome.overview_output?;
        self.model
            .outputs()
            .iter()
            .find(|o| o.id == output)
            .map(|o| o.geometry.origin())
    }

    // The drop hint -------------------------------------------------------------

    fn sync_hint(&mut self, qh: &QueueHandle<Wm>) {
        // Where a tiled window lands, or where a free one snaps.
        let drop = self.model.grab().and_then(|g| g.preview().map(|p| (g.window, p)));
        let Some((window, drop)) = drop else {
            if self.chrome.hint.is_some() {
                // Faded out by the scene, then gone at the next update.
                let gone = self
                    .chrome
                    .hint
                    .as_ref()
                    .is_some_and(|h| h.values.get("hint.on") == Some(&Value::fact("hint.on", false)));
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
        // bar is at least 16 px thick, centred on it. A snap zone or a
        // list layout's place is drawn whole.
        let r = drop.rect.round();
        let (w, h) = (r.w.max(16), r.h.max(16));
        let mut values = vec![
            Value::fact("hint.on", true),
            Value::fact("hint.x", r.x + r.w / 2 - w / 2 - geometry.x),
            Value::fact("hint.y", r.y + r.h / 2 - h / 2 - geometry.y),
            Value::fact("hint.w", w),
            Value::fact("hint.h", h),
        ];
        if self.chrome.can.hint_area {
            values.push(Value::fact("hint.area", drop.area));
        }
        let scale = self.output_scale(drop.output);
        if self.chrome.hint.as_ref().is_some_and(|h| h.rect != geometry) {
            self.destroy_hint();
        }
        if self.chrome.hint.is_none() {
            if !self.may_start(Part::Hint) {
                return;
            }
            match self.make_shells(Kind::Hint, &[geometry], scale, &values, None, qh) {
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
        if self
            .chrome
            .switcher_shell
            .as_ref()
            .is_some_and(|s| &s.surface == surface)
        {
            return Some(input::Owner::Switcher);
        }
        if let Some(s) = &self.chrome.overview_surfaces {
            if s.overlay.as_ref().is_some_and(|o| &o.surface == surface) {
                return Some(input::Owner::Overview);
            }
            if s.backdrop.as_ref().is_some_and(|b| &b.surface == surface) {
                return Some(input::Owner::Backdrop);
            }
        }
        if self.chrome.hint.as_ref().is_some_and(|s| &s.surface == surface) {
            return Some(input::Owner::Hint);
        }
        if let Some(o) = self.zoom_owner_of(surface) {
            return Some(input::Owner::Zoom(o));
        }
        if self
            .chrome
            .keymode
            .shell
            .as_ref()
            .is_some_and(|s| &s.surface == surface)
        {
            return Some(input::Owner::Keymode);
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
            input::Owner::Overview => self
                .chrome
                .overview_surfaces
                .as_ref()
                .and_then(|s| s.overlay.as_ref())
                .map(|s| (s.scene, 0)),
            input::Owner::Backdrop => self
                .chrome
                .overview_surfaces
                .as_ref()
                .and_then(|s| s.backdrop.as_ref())
                .map(|s| (s.scene, 0)),
            input::Owner::Hint => self.chrome.hint.as_ref().map(|s| (s.scene, 0)),
            input::Owner::Keymode => self.chrome.keymode.shell.as_ref().map(|s| (s.scene, 0)),
            input::Owner::Zoom(o) => self.zoom_scene_of(o).map(|s| (s, 0)),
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
    /// The window switcher is open.
    pub(crate) fn chrome_switcher_open(&self) -> bool {
        self.chrome.switcher.is_open()
    }

    /// The switcher's surface lost the keyboard (something else took it):
    /// the switcher closes without choosing.
    pub(crate) fn chrome_switcher_lost_keyboard(&mut self) {
        if self.chrome.switcher.is_open() {
            tracing::debug!("the switcher lost the keyboard: closed");
            let o = self.chrome.switcher.cancel();
            self.switcher_outcome(o);
        }
    }

    /// limen says a window was pressed (`window_interaction`).
    pub(crate) fn chrome_window_clicked(&mut self, id: WindowId) {
        // The press on a frame that opens its window's menu is one too, and
        // its report may come after the scene asked for the menu: that
        // menu stays. A press anywhere else while the menu is a grabbing
        // popup is limen's to answer (`popup_done`); without xdg-shell the
        // menu is a shell surface that only this closes.
        let opened_by_it =
            self.chrome.wm_base.is_some() && self.chrome.menu.as_ref().is_some_and(|m| m.window == id && !m.free);
        if self.chrome.menu.is_some() && !opened_by_it {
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
            if let Some(p) = wm.chrome.menu.as_mut().and_then(|m| m.popup.as_mut())
                && &p.xdg_surface == xdg_surface
            {
                p.acked = true;
            }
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
            xdg_popup::Event::PopupDone if ours(wm) => {
                tracing::debug!("the window menu was dismissed (popup_done)");
                wm.close_menu();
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

/// A size for a scene's sheet or a positioner, in whole logical pixels: never
/// less than 1 (a box that collapsed, or went negative while it shrank, must
/// not turn into a huge `u32` or an empty surface scaena cannot draw).
fn at_least_one(v: i32) -> u32 {
    v.max(1) as u32
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_sheet_is_never_smaller_than_one_pixel() {
        assert_eq!(super::at_least_one(640), 640);
        assert_eq!(super::at_least_one(0), 1);
        assert_eq!(super::at_least_one(-12), 1);
    }
}
