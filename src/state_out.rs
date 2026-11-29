//! What the shell needs to know, as plain data: outputs with their
//! workspaces (shown, occupied, urgent), the focused window and the mode.
//!
//! [`snapshot`] reads it off the model after every update; the IPC
//! (`crate::ipc`) serves it as JSON and sends the parts that changed to
//! subscribers. The JSON shape is documented in `docs/ipc.md`.

use serde::Serialize;

use crate::model::{Mode, Model};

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
    /// x, y, width, height in global logical pixels.
    pub rect: [i32; 4],
    pub usable_area: [i32; 4],
    pub workspaces: Vec<WorkspaceState>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkspaceState {
    /// From 1, top to bottom; what `focus-workspace N` takes.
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

/// The state of a model.
pub fn snapshot(model: &Model) -> State {
    let focus = model.focus().and_then(|id| model.window(id));
    let focused_ws = focus.map(|w| w.workspace);
    let outputs = model
        .outputs()
        .iter()
        .map(|output| OutputState {
            name: output.key.clone(),
            focused: model.focused_output() == Some(output.id),
            rect: rect(output.geometry),
            usable_area: rect(output.area),
            workspaces: output
                .workspaces
                .iter()
                .enumerate()
                .map(|(i, ws)| WorkspaceState {
                    index: i + 1,
                    id: ws.id.0,
                    active: i == output.active,
                    occupied: !ws.is_empty(),
                    urgent: ws.windows.iter().any(|w| model.window(*w).is_some_and(|w| w.urgent)),
                    focused: focused_ws == Some(ws.id),
                    windows: ws.windows.len(),
                    layout: ws.layout().name(),
                    layout_state: LayoutState::of(&ws.layout().info()),
                    name: ws.name.clone(),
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
                    .map(|i| i + 1)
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
                        .map(|i| i + 1)
                }),
            }
        })
        .collect();
    State {
        version: VERSION,
        mode: match model.mode() {
            Mode::Tiling => "tiling",
            Mode::Stacking => "stacking",
        },
        layout: model
            .outputs()
            .iter()
            .find(|o| Some(o.id) == model.focused_output())
            .or(model.outputs().first())
            .and_then(|o| o.active_workspace())
            .map_or(model.default_layout().name(), |w| w.layout().name()),
        layouts: crate::layout::Kind::names(),
        outputs,
        focus,
        attention,
    }
}

fn rect(r: crate::geom::IRect) -> [i32; 4] {
    [r.x, r.y, r.w, r.h]
}
