//! What the shell needs to know, as plain data: outputs with their
//! workspaces (shown, occupied, urgent, layout), the focused window, the
//! mode, and every window with its geometry as drawn and its flags.
//!
//! [`snapshot`] reads it off the model after every update; the IPC
//! (`crate::ipc`) serves it as JSON and sends the parts that changed to
//! subscribers. The JSON shape is documented in `docs/ipc.md`.

use serde::Serialize;

use crate::geom::IRect;
use crate::model::{Mode, Model, WindowId};

/// The version of the IPC and of this state's shape.
pub const VERSION: u32 = 1;

/// Everything at once.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct State {
    pub version: u32,
    pub mode: &'static str,
    /// The layout of the focused output's shown workspace.
    pub layout: &'static str,
    /// Every layout `set-layout` takes.
    pub layouts: Vec<&'static str>,
    pub outputs: Vec<OutputState>,
    pub focus: Option<FocusState>,
    /// The windows that ask for attention (urgent, or rang the bell while
    /// another had focus), until they get focus.
    pub attention: Vec<WindowState>,
    /// Every window, output by output, workspace by workspace, in each in
    /// the layout's order and then the free ones.
    pub windows: Vec<WindowEntry>,
    /// The keyboard's layouts and the active one, once the compositor has
    /// said them (`limen_seat_v1.keyboard_layouts`).
    pub keyboard: Option<KeyboardState>,
    /// The seat's switches: a laptop's lid, tablet mode.
    pub switches: SwitchesState,
    /// How far the windows are from settling (`crate::settle`).
    pub settling: SettlingState,
    /// Which of metator's own overlays (the switcher, the overview, the
    /// window menu) are open, and on which output.
    pub overlays: OverlaysState,
    /// The hot corners: where they are, the one the pointer is in, how many
    /// ran (`crate::corners`). Not sent as an event.
    pub corners: crate::corners::CornersState,
    /// The open switcher's windows as it shows them (null while closed).
    /// Not sent as an event.
    pub switcher: Option<SwitcherState>,
    /// Fixed workspaces: how many (`[fixed_workspaces] count`); 0 for
    /// dynamic workspaces.
    pub fixed_workspaces: usize,
    /// Where the pointer was at the last update, and the output it was on.
    pub pointer: Option<PointerState>,
    /// The live captures of whole outputs and of single windows, as the
    /// compositor counts them (`limen_window_manager_v1.screen_capture`):
    /// what the shell shows the person (its privacy indicator).
    pub capture: CaptureState,
}

/// How many captures are live, of whole outputs and of single windows
/// (limen's capability `capture_state`; 0 and 0 on a compositor without
/// it). One client capturing one source counts once; a capture counts a
/// few seconds past its end, so a single screenshot is seen too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct CaptureState {
    pub outputs: u32,
    pub windows: u32,
}

impl State {
    /// The state as a plugin's program is told it: every window marked
    /// `secret` keeps its place, its program and its identifier, but its
    /// title is empty wherever it is said (the windows, the focus, the
    /// windows that ask for attention), as the shell tells a plugin.
    pub fn without_secret_titles(&self) -> State {
        let secret: std::collections::BTreeSet<&str> = self
            .windows
            .iter()
            .filter(|w| w.secret)
            .filter_map(|w| w.id.as_deref())
            .collect();
        let hidden = |id: &Option<String>| id.as_deref().is_some_and(|i| secret.contains(i));
        let mut out = self.clone();
        for w in out.windows.iter_mut().filter(|w| w.secret) {
            w.title = w.title.as_ref().map(|_| String::new());
        }
        let focused_secret = self.windows.iter().any(|w| w.focused && w.secret);
        if let Some(f) = out.focus.as_mut().filter(|f| focused_secret || hidden(&f.window)) {
            f.title = f.title.as_ref().map(|_| String::new());
        }
        for a in out.attention.iter_mut().filter(|a| hidden(&a.window)) {
            a.title = a.title.as_ref().map(|_| String::new());
        }
        out
    }
}

/// The pointer as the compositor said it with the last update (global
/// logical coordinates). Not followed between updates: a move alone starts
/// none. A client that needs it live asks limen (`limen_pointer_position_v1`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PointerState {
    pub x: f64,
    pub y: f64,
    pub output: Option<String>,
}

/// The open switcher: how it is laid out (`list`, or `cards` where the look
/// asks for a row of cards), where (global logical coordinates), the
/// windows it shows in their order (each with its workspace's number, and
/// whether it is secret: a plain plate, no live picture), the selected one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SwitcherState {
    pub layout: &'static str,
    pub rect: [i32; 4],
    pub windows: Vec<SwitcherWindow>,
    pub selected: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SwitcherWindow {
    pub window: Option<String>,
    pub workspace: usize,
    pub secret: bool,
    /// Its card (or row), and its live picture (or plate) in it; null
    /// where there is none (a look's list, a window that has not drawn).
    pub rect: [i32; 4],
    pub picture: Option<[i32; 4]>,
}

/// metator's own overlays: what the shell hides its dock for.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct OverlaysState {
    /// The window switcher (Alt+Tab).
    pub switcher: OverlayState,
    pub overview: OverviewState,
    /// The window menu of a window's frame.
    pub menu: MenuState,
}

/// One overlay: open, and on which output (by name; null while closed).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct OverlayState {
    pub open: bool,
    pub output: Option<String>,
}

/// The overview: open, on which output, for which programs (app ids; empty
/// for the shown workspace's windows) and the name it shows for them.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct OverviewState {
    pub open: bool,
    pub output: Option<String>,
    pub apps: Vec<String>,
    pub name: Option<String>,
}

/// The window menu: open, on which output, of which window.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct MenuState {
    pub open: bool,
    pub output: Option<String>,
    pub window: Option<String>,
}

/// The proposals (a new size or new states) windows got since the last
/// external change (an output, the layout, the user, a window's request,
/// the settings): never more than `limit` (found in a soak run). A window at
/// the limit is one whose commits metator stopped following.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SettlingState {
    pub limit: u32,
    /// By window identifier, the windows that got any.
    pub windows: std::collections::BTreeMap<String, u32>,
}

/// The keyboard layouts of the (first) seat: their names as xkb gives them
/// (`English (US)`), the active one's index and name; whether Caps Lock and
/// Num Lock are on, as the keyboard's lights show them
/// (`limen_seat_v1.keyboard_locks`; off until the compositor says).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KeyboardState {
    pub layouts: Vec<String>,
    pub layout: u32,
    pub name: String,
    pub caps_lock: bool,
    pub num_lock: bool,
}

/// The seat's switches as the compositor last said them: `true` on (the
/// lid closed, in tablet mode), `false` off, `null` when no device has that
/// switch.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct SwitchesState {
    pub lid: Option<bool>,
    pub tablet_mode: Option<bool>,
}

/// One window with where it is drawn and what it is (`windows` in the
/// state; `docs/ipc.md`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WindowEntry {
    /// The compositor's identifier of the window.
    pub id: Option<String>,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub output: Option<String>,
    /// The workspace's index on its output, from 1, and its id.
    pub workspace: Option<usize>,
    pub workspace_id: u64,
    /// The box drawn on screen, frame included (x, y, width, height in
    /// global logical pixels); null while it has no place yet.
    pub rect: Option<[i32; 4]>,
    /// The window's own content inside its frame (the same as `rect`
    /// without a frame).
    pub content: Option<[i32; 4]>,
    /// On screen: its workspace shown, not minimized, not hidden by its
    /// layout (monocle, a tabbed column's other tabs).
    pub visible: bool,
    pub focused: bool,
    /// In the tiled layout (tiling mode, not floating).
    pub tiled: bool,
    pub floating: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    pub minimized: bool,
    pub urgent: bool,
    pub always_on_top: bool,
    pub all_workspaces: bool,
    /// The zone a free window is snapped to (`left`, `top-right`...), or
    /// null.
    pub snapped: Option<&'static str>,
    /// One of a tabbed column's tabs.
    pub tabbed: bool,
    /// In the scratchpad (hidden while `minimized`).
    pub scratchpad: bool,
    /// The process of the window's client, if the compositor said it.
    pub pid: Option<u32>,
    /// When it last had focus, as a count of focus changes: the larger,
    /// the more recent; 0 for a window that never had it. Sorting by it
    /// gives the most recently used order (across workspaces and outputs).
    pub focused_at: u64,
    /// Its content must never be shown or sampled by plugins: a window
    /// rule says `secret = true`, or it is a password, polkit or secret
    /// prompt or a portal picker (`crate::rules::is_secret`).
    pub secret: bool,
    /// The identifier the compositor's capture protocols give it
    /// (`limen_window_v1.capture_identifier`), for the shell's thumbnails;
    /// none until the compositor said it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture: Option<String>,
}

/// A window, as the shell names it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WindowState {
    /// The compositor's identifier of the window.
    pub window: Option<String>,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub output: Option<String>,
    /// The workspace's index on its output, from 1.
    pub workspace: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutputState {
    /// The connector name when the compositor tells it (`DP-1`), else a
    /// name of metator's own (`wl_output-NN`).
    pub name: String,
    /// The output new windows open on and keyboard focus is on.
    pub focused: bool,
    /// The compositor's primary output (limen.toml `[[output]] primary`):
    /// where the session starts and workspaces go when theirs leaves.
    pub primary: bool,
    /// The pointer is on it, as the compositor last said where the pointer
    /// is (with every update: a key binding's press among them); false
    /// everywhere until it said.
    pub pointer: bool,
    /// x, y, width, height in global logical pixels.
    pub rect: [i32; 4],
    pub usable_area: [i32; 4],
    /// Physical pixels per logical pixel (fractional: 1.25).
    pub scale: f64,
    /// How the content is turned on the monitor: `normal`, `90`, `180`,
    /// `270`, `flipped`, `flipped-90`, `flipped-180`, `flipped-270`.
    pub transform: &'static str,
    /// The current mode, once the compositor says it (limen: capability
    /// `output_details`), else null.
    pub mode: Option<ModeState>,
    /// Every mode the monitor offers (empty until the compositor says).
    pub modes: Vec<ModeState>,
    /// The current mode's refresh rate in Hz (0 until the compositor says).
    pub refresh: f64,
    pub workspaces: Vec<WorkspaceState>,
}

/// A mode of an output: its size in physical pixels (before the
/// transform), its refresh rate in Hz (0 for none) and whether it is the
/// monitor's preferred one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModeState {
    pub width: i32,
    pub height: i32,
    pub refresh: f64,
    pub preferred: bool,
}

impl ModeState {
    /// From limen's numbers: refresh in mHz, flags (1: preferred).
    pub fn of(width: i32, height: i32, refresh_mhz: i32, flags: i32) -> ModeState {
        ModeState {
            width,
            height,
            refresh: f64::from(refresh_mhz) / 1000.0,
            preferred: flags & 1 != 0,
        }
    }
}

/// A `wl_output.transform` value as the state names it.
pub fn transform_name(transform: i32) -> &'static str {
    match transform {
        1 => "90",
        2 => "180",
        3 => "270",
        4 => "flipped",
        5 => "flipped-90",
        6 => "flipped-180",
        7 => "flipped-270",
        _ => "normal",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkspaceState {
    /// From 1, top to bottom; what `focus-workspace N` takes. With fixed
    /// workspaces, the workspace's number (1 to N across all outputs).
    pub index: usize,
    /// Stable while the workspace exists (it is not reused).
    pub id: u64,
    /// Shown on its output.
    pub active: bool,
    /// Has windows. The last workspace of an output is always empty.
    pub occupied: bool,
    /// A window on it asks for attention.
    pub urgent: bool,
    /// Holds the focused window.
    pub focused: bool,
    pub windows: usize,
    /// Its layout's name.
    pub layout: &'static str,
    /// What its layout says about itself.
    pub layout_state: LayoutState,
    /// Its name, for a workspace named in the settings (`focus-workspace
    /// NAME`), else null.
    pub name: Option<String>,
    /// Its windows' `id`s, in the order of `windows`.
    pub window_ids: Vec<Option<String>>,
}

/// What a workspace's layout says about itself (`Layout::info`): the
/// fields a layout has no notion of are left out.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LayoutState {
    /// The active window's place in the layout, from 1 (for columns: the
    /// active column's); monocle shows window `index` of `count`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    /// Windows in the layout (for columns: columns).
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub masters: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orientation: Option<&'static str>,
    /// The active column shows its windows as tabs.
    pub tabbed: bool,
}

impl LayoutState {
    pub fn of(info: &crate::layout::LayoutInfo) -> LayoutState {
        LayoutState {
            index: info.index.map(|i| i + 1),
            count: info.count,
            // Two decimals are what a bar shows.
            ratio: info.ratio.map(|r| (r * 100.0).round() / 100.0),
            masters: info.masters,
            orientation: info.orientation.map(|o| o.name()),
            tabbed: info.tabbed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FocusState {
    /// The compositor's identifier of the window.
    pub window: Option<String>,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub output: Option<String>,
    /// The workspace's index on its output, from 1.
    pub workspace: Option<usize>,
    pub floating: bool,
    pub maximized: bool,
    pub fullscreen: bool,
}

/// The state of a model, with the windows' content where their box is (no
/// frames known).
pub fn snapshot(model: &Model) -> State {
    snapshot_with(model, |_, _| None)
}

/// The state of a model; `content` says where a window's content lies in
/// its outer box (from its frame), if it is not the whole box.
pub fn snapshot_with(model: &Model, content: impl Fn(WindowId, IRect) -> Option<IRect>) -> State {
    let focus = model.focus().and_then(|id| model.window(id));
    let focused_ws = focus.map(|w| w.workspace);
    let outputs = model
        .outputs()
        .iter()
        .map(|output| OutputState {
            name: output.key.clone(),
            focused: model.focused_output() == Some(output.id),
            primary: model.primary() == Some(output.id),
            pointer: model.pointer_output() == Some(output.id),
            rect: rect(output.geometry),
            usable_area: rect(output.area),
            scale: f64::from(output.scale) / 120.0,
            transform: "normal",
            mode: None,
            modes: Vec::new(),
            refresh: 0.0,
            workspaces: output
                .workspaces
                .iter()
                .enumerate()
                .map(|(i, ws)| WorkspaceState {
                    index: model.workspace_label(ws, i),
                    id: ws.id.0,
                    active: i == output.active,
                    // Windows that place themselves (X11 notifications) are
                    // not listed, nor counted (`model::placed`).
                    occupied: ws.windows.iter().any(|w| !model.is_placed(*w)),
                    urgent: ws.windows.iter().any(|w| model.window(*w).is_some_and(|w| w.urgent)),
                    focused: focused_ws == Some(ws.id),
                    windows: ws.windows.iter().filter(|w| !model.is_placed(**w)).count(),
                    layout: ws.layout().name(),
                    layout_state: LayoutState::of(&ws.layout().info()),
                    name: ws.name.clone(),
                    window_ids: ordered(ws)
                        .into_iter()
                        .filter(|w| !model.is_placed(*w))
                        .filter_map(|w| model.window(w))
                        .map(|w| w.info.identifier.clone())
                        .collect(),
                })
                .collect(),
        })
        .collect();
    let focus = focus.map(|window| {
        let output = model.output_of(window.workspace);
        FocusState {
            window: window.info.identifier.clone(),
            app_id: window.info.app_id.clone(),
            title: window.info.title.clone(),
            output: output.map(|o| o.key.clone()),
            workspace: output.and_then(|o| {
                o.workspaces
                    .iter()
                    .position(|w| w.id == window.workspace)
                    .map(|i| model.workspace_label(&o.workspaces[i], i))
            }),
            floating: window.floating,
            maximized: window.maximized,
            fullscreen: window.fullscreen,
        }
    });
    let attention = model
        .windows()
        .filter(|w| w.urgent)
        .map(|window| {
            let output = model.output_of(window.workspace);
            WindowState {
                window: window.info.identifier.clone(),
                app_id: window.info.app_id.clone(),
                title: window.info.title.clone(),
                output: output.map(|o| o.key.clone()),
                workspace: output.and_then(|o| {
                    o.workspaces
                        .iter()
                        .position(|w| w.id == window.workspace)
                        .map(|i| model.workspace_label(&o.workspaces[i], i))
                }),
            }
        })
        .collect();
    let mut windows = Vec::new();
    for output in model.outputs() {
        for (i, ws) in output.workspaces.iter().enumerate() {
            for id in ordered(ws) {
                let Some(window) = model.window(id).filter(|w| w.info.placed.is_none()) else {
                    continue;
                };
                let rect = model.drawn_rect(id);
                let tabbed = model.tabs(id).is_some();
                windows.push(WindowEntry {
                    id: window.info.identifier.clone(),
                    app_id: window.info.app_id.clone(),
                    title: window.info.title.clone(),
                    output: Some(output.key.clone()),
                    workspace: Some(model.workspace_label(ws, i)),
                    workspace_id: ws.id.0,
                    rect: rect.map(self::rect),
                    content: rect.map(|r| self::rect(content(id, r).unwrap_or(r))),
                    visible: model.is_shown(id),
                    focused: model.focus() == Some(id),
                    tiled: model.mode().tiled() && !window.floating && !window.minimized,
                    floating: window.floating,
                    maximized: window.maximized,
                    fullscreen: window.fullscreen,
                    minimized: window.minimized,
                    urgent: window.urgent,
                    always_on_top: window.on_top,
                    all_workspaces: window.sticky,
                    snapped: window.snapped.map(|s| s.zone.name()),
                    tabbed,
                    scratchpad: window.scratch,
                    pid: window.info.pid,
                    focused_at: window.focused_at,
                    secret: crate::rules::is_secret(model.rules(), &window.info),
                    capture: None,
                });
            }
        }
    }
    State {
        version: VERSION,
        mode: model.mode().name(),
        layout: model
            .outputs()
            .iter()
            .find(|o| Some(o.id) == model.focused_output())
            .or(model.outputs().first())
            .and_then(|o| o.active_workspace())
            .map_or(
                match model.arrangement() {
                    Mode::Tiling => model.default_layout().name(),
                    _ => crate::layout::Kind::Columns.name(),
                },
                |w| w.layout().name(),
            ),
        layouts: model.layout_names(),
        outputs,
        focus,
        attention,
        windows,
        keyboard: None,
        switches: SwitchesState {
            lid: model.switch(crate::model::SwitchKind::Lid),
            tablet_mode: model.switch(crate::model::SwitchKind::TabletMode),
        },
        settling: SettlingState {
            limit: crate::settle::LIMIT,
            windows: model
                .windows()
                .filter(|w| model.settling(w.id) > 0)
                .map(|w| {
                    let id = w.info.identifier.clone().unwrap_or_else(|| format!("{}", w.id.0));
                    (id, model.settling(w.id))
                })
                .collect(),
        },
        overlays: OverlaysState::default(),
        corners: Default::default(),
        switcher: None,
        fixed_workspaces: model.fixed_count(),
        capture: CaptureState::default(),
        pointer: model.pointer().map(|p| PointerState {
            x: p.x,
            y: p.y,
            output: model
                .pointer_output()
                .and_then(|o| model.outputs().iter().find(|x| x.id == o))
                .map(|o| o.key.clone()),
        }),
    }
}

/// A workspace's windows: the layout's order, then the others in the
/// order they came.
fn ordered(ws: &crate::model::Workspace) -> Vec<WindowId> {
    let mut order = ws.layout().windows();
    let rest: Vec<WindowId> = ws.windows.iter().copied().filter(|w| !order.contains(w)).collect();
    order.extend(rest);
    order.retain(|w| ws.windows.contains(w));
    order
}

fn rect(r: crate::geom::IRect) -> [i32; 4] {
    [r.x, r.y, r.w, r.h]
}
