//! metator's own state: plain data and functions, no Wayland types.
//!
//! The connection turns compositor events into [`Input`]s and feeds them to
//! [`Model::apply`] at the start of an update; [`Model::targets`] then says
//! where every window should be. Given the same inputs, the model always
//! produces the same targets.
//!
//! - `open.rs`: where a new window goes (window rules, dialogs).
//! - `grab.rs`: moving and resizing with the pointer.
//! - `focus.rs`: focus policy and focus by direction.

mod fixed;
pub mod focus;
pub mod grab;
pub mod mode;
mod open;
mod overview;
mod placed;
pub mod resume;
pub mod saved;
mod script;
mod stacking;
mod strip;
pub mod window;
pub mod workspace;

use std::collections::{BTreeMap, BTreeSet};

use crate::geom::{IRect, Point, PointF, Size};
use crate::layout::{self, Direction, Horizontal, Insertion, Kind, LayoutParams, Message};
use crate::rules::Rule;
use crate::stack::interact::Edges;
use crate::stack::place;
use crate::transition;

pub use focus::{Activation, FocusPolicy};
pub use grab::{DropHint, Grab, GrabKind, PointerAction};
pub use mode::Mode;
pub use resume::Resume;
pub use saved::{Saved, Tag};
pub use script::{ScriptCommand, Target};
pub use stacking::Remembered;
pub use window::{Window, WindowInfo};
pub use workspace::{Output, Workspace};

/// A window, named by the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub u64);

/// An output, named by the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputId(pub u64);

/// A workspace, named by the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkspaceId(pub u64);

/// A seat, named by the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeatId(pub u64);

/// Up or down the list of workspaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Vertical {
    Up,
    Down,
}

/// A switch of the seat's input devices (`limen_seat_v1.switch_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SwitchKind {
    /// A laptop's lid: on while it is closed.
    Lid,
    /// A convertible's tablet mode: on while it is in tablet mode.
    TabletMode,
}

impl SwitchKind {
    /// Its name on the shell's socket and in scripts.
    pub fn name(self) -> &'static str {
        match self {
            SwitchKind::Lid => "lid",
            SwitchKind::TabletMode => "tablet_mode",
        }
    }
}

/// Which output, from another one: beside it, above or below it, or the
/// next or previous one in the order of their places (left to right, then
/// top to bottom, round).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputSide {
    Left,
    Right,
    Up,
    Down,
    Next,
    Previous,
}

/// What a window asked for itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Request {
    /// An interactive move (xdg_toplevel.move).
    Move {
        seat: SeatId,
    },
    /// An interactive resize from these edges (xdg_toplevel.resize).
    Resize {
        seat: SeatId,
        edges: Edges,
    },
    Maximize,
    Unmaximize,
    /// Fullscreen, on the given output if it has a preference.
    Fullscreen {
        output: Option<OutputId>,
    },
    ExitFullscreen,
    /// Hide the window until it is focused again.
    Minimize,
}

/// Something that happened, as far as the model is concerned.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// An output appeared. `key` stays the same if it goes away and comes
    /// back; `area` is its usable area.
    OutputAdded {
        id: OutputId,
        key: String,
        area: IRect,
    },
    /// An output's usable area changed.
    OutputChanged {
        id: OutputId,
        area: IRect,
    },
    OutputRemoved {
        id: OutputId,
    },
    /// The whole area of an output, which fullscreen windows cover.
    OutputGeometry {
        id: OutputId,
        rect: IRect,
    },
    /// An output's scale, in 120ths (`limen_output_v1.scale`): the grid of
    /// whole physical pixels tiles go on (`crate::grid`).
    OutputScale {
        id: OutputId,
        scale: u32,
    },
    /// What monitor an output is (make, model and serial number, joined),
    /// when the compositor says it with a serial number; `None` when it
    /// cannot tell monitors apart. May come before the output's
    /// [`Input::OutputAdded`]. A known identity beats the key when
    /// workspaces come back: they follow the monitor to another connector,
    /// and do not go to another monitor on their old one.
    OutputIdentity {
        id: OutputId,
        identity: Option<String>,
    },
    /// Whether an output is the primary one (`limen_output_v1.primary`,
    /// the user's choice in limen.toml): where the first workspace and new
    /// windows go before anything else says where, and where workspaces
    /// go when their output leaves and no other has focus.
    OutputPrimary {
        id: OutputId,
        primary: bool,
    },
    /// A better key for an output became known (its connector name, which
    /// the connection learns some time after the output appeared).
    /// Workspaces that came from an output with that key come back.
    OutputKey {
        id: OutputId,
        key: String,
    },
    /// A window appeared and nothing is known about it.
    WindowAdded {
        id: WindowId,
    },
    /// A window appeared with what it says about itself; window rules
    /// apply.
    WindowOpened {
        id: WindowId,
        info: WindowInfo,
    },
    /// A window a previous metator left, whose tag keeps its whole state
    /// ([`Saved`]): opened without the window rules (they applied once,
    /// when it first opened; the tag says what it is now), followed by its
    /// [`Input::Restore`]. A window without such a tag (none, or an older
    /// metator's) opens as [`Input::WindowOpened`].
    WindowAdopted {
        id: WindowId,
        info: WindowInfo,
    },
    /// What a window says about itself changed.
    WindowInfo {
        id: WindowId,
        info: WindowInfo,
    },
    /// A window committed content of a new size: its choice, or the size
    /// it was proposed last.
    WindowResized {
        id: WindowId,
        size: Size,
    },
    /// A window committed content of a new size that answers a proposal
    /// metator has replaced since (`crate::settle`): what it draws for the
    /// moment, not its choice. A free window keeps its free size, and it
    /// is never proposed back (found in a soak run).
    WindowAnswered {
        id: WindowId,
        size: Size,
    },
    WindowClosed {
        id: WindowId,
    },
    /// The user clicked or touched a window.
    WindowClicked {
        id: WindowId,
    },
    /// A window asked for something.
    Request {
        id: WindowId,
        request: Request,
    },
    /// Where the pointer is (reported with an update when it moved).
    PointerMoved {
        seat: SeatId,
        at: PointF,
    },
    /// A pointer binding was pressed.
    PointerBinding {
        seat: SeatId,
        action: PointerAction,
    },
    /// A pointer binding's button was released.
    PointerBindingReleased {
        seat: SeatId,
    },
    /// A pointer operation started; its motion is measured from `at` (the
    /// press that began the drag).
    PointerOpStarted {
        seat: SeatId,
        at: PointF,
    },
    /// The pointer's total motion since the pointer operation started.
    PointerOpMotion {
        seat: SeatId,
        delta: PointF,
    },
    /// Every button was released during a pointer operation.
    PointerOpReleased {
        seat: SeatId,
        velocity: PointF,
    },
    /// A window's node entered direct mode at this position.
    DirectStarted {
        id: WindowId,
        at: PointF,
    },
    /// A move (no edges) or resize of a window from its frame, pressed at
    /// `from` (global): a pointer operation of limen's, as for a window's
    /// own request.
    FrameGrab {
        id: WindowId,
        seat: SeatId,
        from: PointF,
        edges: Option<Edges>,
    },
    /// Where a window was under the previous window manager, for one that
    /// was there before metator started: on workspace `workspace` (from 0)
    /// of the output with key `output`, as metator kept it with the window
    /// (`limen_window_v1.set_tag`); minimized. Applied right after the
    /// window opened. Without a place (no tag), only `minimized` counts.
    /// A window that was on a named workspace goes back to the workspace of
    /// that name on the output (the index may have changed with the
    /// settings or the order outputs came in). `saved`, from a tag a newer
    /// metator wrote, is the rest of the window's state ([`Saved`]): its
    /// `active` then says whether its workspace was shown, instead of
    /// `shown`.
    Restore {
        id: WindowId,
        place: Option<(String, usize)>,
        name: Option<String>,
        shown: bool,
        minimized: bool,
        saved: Option<Box<Saved>>,
    },
    /// What the metator before this one kept in the state file ([`Resume`]):
    /// given once, after the windows it left are back ([`Input::Restore`])
    /// and limen said which had focus.
    Resume(Box<Resume>),
    /// A window asked to be activated (xdg-activation).
    Activation {
        id: WindowId,
    },
    /// A window asks for attention, or no longer does.
    Urgent {
        id: WindowId,
        urgent: bool,
    },
    /// A window is being shared on its own, or no longer is.
    Cast {
        id: WindowId,
        cast: bool,
    },
    /// A window rang the bell (`xdg_system_bell_v1`): one that does not
    /// have focus asks for attention until it gets it.
    Bell {
        id: WindowId,
    },
    /// A switch of a seat's input devices changed (`limen_seat_v1.switch_toggled`):
    /// a laptop's lid closed (`on`) or opened, a convertible put in tablet
    /// mode or out of it. metator only keeps it, for the shell and the
    /// scripts' `switch` hook; the compositor acts on it by its own policy.
    Switch {
        kind: SwitchKind,
        on: bool,
    },
    Command(Command),
    /// A command a key binding ran: as [`Input::Command`], and when it
    /// moved the focus to another window and `[focus] warp_pointer` is on,
    /// the pointer goes to that window's centre ([`Model::take_warp`]). A
    /// command from the shell's socket is not one: a click on the dock or
    /// the bar asks for it, and the pointer stays with the hand.
    KeyCommand(Command),
    /// New layout parameters from the configuration.
    Params(LayoutParams),
    /// New window rules.
    Rules(Vec<Rule>),
    /// New `[effects]` (`crate::effects`).
    Effects(Box<victi_config::EffectsConfig>),
    /// `window-effect KEY VALUE` for a window (the focused one when
    /// `None`), checked already.
    WindowEffect {
        id: Option<WindowId>,
        key: String,
        value: String,
    },
    /// A new focus policy.
    Focus(FocusPolicy),
}

/// What the user asked for through a binding or the shell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    CloseWindow,
    /// Ask this window to close (the shell's dock, by its identifier).
    CloseWindowId(WindowId),
    Focus(Direction),
    MoveColumn(Horizontal),
    /// The next mode: scrolling, tiling, stacking, scrolling again.
    ToggleMode,
    /// Switch to this mode.
    SetMode(Mode),
    ToggleFloating,
    SwitchWorkspace(Vertical),
    /// Move the focused window to the next workspace up or down on its
    /// output; the view and focus follow it.
    MoveWindowToWorkspace(Vertical),
    /// Focus the nearest output to the left or right (by position on the
    /// desktop).
    FocusOutput(Horizontal),
    /// Move the focused window to the shown workspace of the nearest output
    /// to the left or right; focus follows it.
    MoveWindowToOutput(Horizontal),
    /// Show a workspace of the focused output, counted from 1; past the
    /// last one, the empty one at the end. The binding's command: the
    /// same N again keeps what it showed (`Model::focus_workspace_numbered`).
    FocusWorkspace(usize),
    /// Focuses an output and shows its workspace N (from 1), as the
    /// workspaces are numbered now.
    FocusWorkspaceOn {
        output: OutputId,
        workspace: usize,
    },
    /// Focuses an output.
    FocusOutputId(OutputId),
    ToggleMaximize,
    ToggleFullscreen,
    /// Focus this window: shows its workspace and brings it back if it is
    /// minimized (the switcher and the overview).
    FocusWindow(WindowId),
    /// Any other layout message.
    Layout(Message),
    /// The focused window's workspace (or the focused output's shown one)
    /// takes this tiling layout, in tiling mode (switched to when it is not
    /// on); its tiled windows keep their order. Scrolling columns switch to
    /// scrolling mode.
    SetLayout(Kind),
    /// Tiling mode: the next (true) or previous layout of the cycle on that
    /// workspace. Nothing in the other modes.
    CycleLayout(bool),
    /// Snap the focused free window to the side of its output in a
    /// direction (Super + an arrow): halves, quarters, maximized, back.
    Snap(Direction),
    /// Move the focused output's shown workspace to the output to the left
    /// or right, where it is shown; focus follows.
    MoveWorkspaceToOutput(Horizontal),
    /// Show the workspace that was shown before the one shown now, on the
    /// focused output (back and forth).
    FocusWorkspacePrevious,
    /// Move a window to workspace `workspace` (from 0) of its output,
    /// without following it (the overview's strip).
    MoveWindowTo {
        window: WindowId,
        workspace: usize,
    },
    /// Put the focused window in the scratchpad (hidden, free).
    MoveToScratchpad,
    /// Show the scratchpad's last window on the focused output, or hide it
    /// again if it is shown there.
    ToggleScratchpad,
    /// Keep the focused window above the others, or not.
    ToggleOnTop,
    /// Show the focused window on every workspace of its output, or not.
    ToggleSticky,
    /// Move the focused window's column (its group in the layout: the
    /// windows of its column) to the workspace above or below; the view
    /// and focus follow.
    MoveColumnToWorkspace(Vertical),
    /// Move the focused window's column to the shown workspace of the
    /// output to the left or right; focus follows.
    MoveColumnToOutput(Horizontal),
    /// A swipe across the focused output's strip of columns ended: the
    /// strip moved this many pixels (positive: to the right, as the
    /// fingers) from where it was. The view stays where the swipe left it,
    /// within the strip, and the column at its centre takes focus (its
    /// window that had focus last); the view then shows that column whole.
    /// Nothing in other layouts or in stacking mode. The same as
    /// `FlickStrip { moved: d, projected: d }`.
    ScrollStrip(f64),
    /// A swipe across the focused output's strip of columns ended: the
    /// fingers left it `moved` pixels from where it was (positive: to the
    /// right) and their speed would carry it `projected` pixels. It comes to
    /// rest at the snap point nearest to that (`layout::view`), and the
    /// furthest column it then shows whole in the swipe's direction takes
    /// focus (its window that had focus last). Nothing in other layouts or
    /// in stacking mode.
    FlickStrip {
        moved: f64,
        projected: f64,
    },
    /// The first (false) or last (true) column of the strip takes focus;
    /// in the list layouts the first or last window.
    FocusColumnEnd(bool),
    /// Column N of the strip (from 1) takes focus; in the list layouts
    /// window N.
    FocusColumn(usize),
    /// The neighbour on that side; with none, the column at the other end.
    FocusWrap(Horizontal),
    /// The neighbour in a direction; with none, the output on that side.
    FocusOrOutput(Direction),
    /// The neighbour above or below; with none, the workspace there.
    FocusOrWorkspace(Vertical),
    /// The neighbour in the first direction; with none, in the second.
    FocusEither(Direction, Direction),
    /// The neighbour below (above); from the bottom (top) of the column, its
    /// top (bottom).
    FocusRound(Vertical),
    /// The top (false) or bottom (true) window of the focused column.
    FocusColumnEdge(bool),
    /// Tiling mode: the topmost floating window of the shown workspace.
    FocusFloating,
    /// Tiling mode: the layout's active window.
    FocusTiling,
    /// Tiling mode: the tiled window from a floating one, else a floating one.
    SwitchFocusFloatingTiling,
    /// The window that had focus before the focused one, on its workspace.
    FocusWindowPrevious,
    /// The focused window floats (true) or is tiled (false).
    SetFloating(bool),
    /// Up or down in the column; from its top or bottom, to the workspace
    /// above or below (followed).
    MoveWindowOrToWorkspace(Vertical),
    /// The column one place along; from the strip's end, to the output on
    /// that side.
    MoveColumnOrToOutput(Horizontal),
    /// Focus another output.
    FocusOutputTo(OutputSide),
    /// Move the focused window, its column or the shown workspace to
    /// another output (focus follows).
    MoveWindowToOutputTo(OutputSide),
    MoveColumnToOutputTo(OutputSide),
    MoveWorkspaceToOutputTo(OutputSide),
    /// The same to an output by its id (the socket's names, resolved).
    MoveWindowToOutputId(OutputId),
    MoveColumnToOutputId(OutputId),
    MoveWorkspaceToOutputId(OutputId),
    /// The shown workspace one place up or down on its output (not past
    /// the empty one at the end).
    MoveWorkspace(Vertical),
    /// The shown workspace to place N (from 1) on its output.
    MoveWorkspaceToIndex(usize),
    /// The focused window (or its column) to workspace N (from 1) of an
    /// output (its own when `None`); past the last, the empty one at the
    /// end. It is shown there and keeps focus.
    MoveToWorkspace {
        output: Option<OutputId>,
        workspace: usize,
        column: bool,
    },
    /// Change the focused window's share of its column's height by this
    /// much.
    ResizeWindowHeight(f64),
    /// Show this workspace on its output and focus that output (a bar's
    /// click: `ext_workspace_handle_v1.activate`).
    FocusWorkspaceId(WorkspaceId),
    /// Move this workspace to that output, where it is shown (a bar's
    /// `assign`).
    MoveWorkspaceIdToOutput(WorkspaceId, OutputId),
    /// Move a window to a workspace, both by id, wherever they are; with
    /// `follow` the workspace is shown and the window focused, else what
    /// is shown stays (`move-window-to-workspace ... --window ID`).
    MoveWindowToWorkspaceId {
        window: WindowId,
        workspace: WorkspaceId,
        follow: bool,
    },
    /// Maximize (true) or restore (false) a window by its id, as
    /// `toggle-maximize` does the focused one (a taskbar's request).
    SetMaximizedId(WindowId, bool),
    /// The same for fullscreen (`toggle-fullscreen`).
    SetFullscreenId(WindowId, bool),
    /// A window dropped in the overview onto workspace `workspace` (from
    /// 0) of `output`, with the point `at` of that workspace, as it is laid
    /// out when shown, under the pointer (a free window: under its
    /// corner). A tiled window goes where the layout puts a window dropped
    /// there, on its own workspace too; a free one goes to that point.
    /// What is shown stays.
    OverviewDrop {
        window: WindowId,
        output: OutputId,
        workspace: usize,
        at: PointF,
    },
    /// A window dropped in the overview between two workspaces of `output`:
    /// it goes to a new workspace made at `before` (from 0). Nothing with
    /// fixed workspaces.
    OverviewDropNew {
        window: WindowId,
        output: OutputId,
        before: usize,
    },
}

/// Where the focused output's strip of columns is, for a swipe that moves
/// it with the fingers ([`Model::strip_view`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StripView {
    pub workspace: WorkspaceId,
    /// The strip's scroll offset (its group is at minus that).
    pub scroll: f64,
    /// The scroll offsets the strip may rest at (`Layout::scroll_range`):
    /// a swipe moves it freely between them and holds it back past them.
    pub min: f64,
    pub max: f64,
    /// The width of the view (the output's usable area).
    pub width: f64,
}

/// What the model wants done that is not a target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    /// Ask the window to close.
    Close(WindowId),
    /// Start a pointer operation on the seat.
    StartPointerOp(SeatId),
    /// End the pointer operation on the seat.
    EndPointerOp(SeatId),
    /// Put the window's node position in direct mode.
    BeginDirect(WindowId),
    /// Put the node at this position now (direct mode).
    DirectPosition(WindowId, PointF),
    /// Leave direct mode with this velocity, in pixels per second.
    EndDirect(WindowId, PointF),
}

/// Where one window should be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowTarget {
    /// Position and proposed size. `None` while the window has nowhere to be
    /// (no output yet). While a window is resized from its left or top
    /// edge, the position follows the size it commits (in direct mode), so
    /// the origin and the size here need not belong together.
    pub rect: Option<IRect>,
    /// Shown or hidden (on a workspace that is not shown).
    pub visible: bool,
    /// In the tiled layout (as opposed to free geometry).
    pub tiled: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    /// Being resized with the pointer.
    pub resizing: bool,
    /// Minimized (told to taskbars where the compositor takes it).
    pub minimized: bool,
    pub opacity: f64,
    /// Effects over the window (`crate::effects`), colours still to be
    /// resolved against the palette.
    pub effects: crate::effects::Effects,
    /// A tiled window that keeps a larger size than its slot's shows only
    /// this much of itself, from its top-left corner (the node's clip): it
    /// never covers its neighbours. A smaller one is centred in its slot
    /// instead (the position of `rect`), and this is `None`.
    pub clip: Option<Size>,
    /// The workspace whose strip the window is part of ([`Targets::strips`]):
    /// drawn relative to the strip's group and only inside its output's
    /// usable area, so a column scrolled past the output's edge is cut
    /// there and drawn on no other output (nor under the bar, unless a
    /// window covers the output: `Targets::cover`). A fullscreen window of
    /// the layout is in it too, so its column scrolls away and back with
    /// the others. `None` for windows that may cross outputs: free windows
    /// and a window being moved with the pointer (the drop decides the
    /// output). `rect` stays in global coordinates either way.
    pub strip: Option<WorkspaceId>,
    /// The workspace whose switch moves a window that is in no strip: a
    /// free window of a workspace on an output, drawn relative to that
    /// workspace's group of free windows (`crate::switch_motion`), which is
    /// at rest at 0, 0 and confined to nothing then. `None` for windows on
    /// every workspace (they stay where they are when the workspace
    /// changes), a window being moved with the pointer, and windows of no
    /// output.
    pub slides: Option<WorkspaceId>,
}

/// A workspace's strip of tiled windows: one group node that the windows
/// are drawn relative to, confined to the output's usable area. Scrolling
/// moves the group, not the windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strip {
    /// The output it is on.
    pub output: OutputId,
    /// Where the group is: the strip's scroll (global coordinates; a
    /// member's position in the group is its `rect` origin less this).
    pub offset: Point,
}

/// Where everything should be after an update.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Targets {
    pub windows: BTreeMap<WindowId, WindowTarget>,
    /// The strip of every workspace that is on an output.
    pub strips: BTreeMap<WorkspaceId, Strip>,
    /// Every window, bottom to top.
    pub stack: Vec<WindowId>,
    pub focus: Option<WindowId>,
    /// Outputs that a fullscreen window covers ([`Model::covers_output`]):
    /// the bar's layer (the top layer) on them is hidden, and their strips
    /// are confined to the whole output.
    pub cover: Vec<OutputId>,
}

/// A workspace named in the settings (`[[workspaces]]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedWorkspace {
    pub name: String,
    /// The output it is made on, by key (connector name); the first output
    /// without one.
    pub output: Option<String>,
    /// Its layout, if not the default one.
    pub layout: Option<Kind>,
}

/// Where a workspace is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// On an output (index), at a workspace index.
    Output(usize, usize),
    /// Without an output, at an index of `homeless`.
    Homeless(usize),
}

/// The whole window-management state.
#[derive(Debug)]
pub struct Model {
    mode: Mode,
    /// Scrolling or tiling: what the workspaces' layouts follow (the mode,
    /// or in stacking mode the one it came from).
    arrangement: Mode,
    params: LayoutParams,
    windows: BTreeMap<WindowId, Window>,
    /// In the order they appeared.
    outputs: Vec<Output>,
    /// Workspaces with no output to be on (before the first output appears,
    /// or after the last one went away).
    homeless: Vec<Workspace>,
    focus: Option<WindowId>,
    /// How many times focus went to another window ([`Window::focused_at`]).
    focus_count: u64,
    /// The switches the compositor said, as it last said them
    /// ([`Input::Switch`]); a kind no device has is not here.
    switches: BTreeMap<SwitchKind, bool>,
    /// Every switch change in order, numbered from 1 (the last 64): the
    /// scripts' `switch` hook hears each, also a lid closed and opened
    /// again within one update.
    switch_log: std::collections::VecDeque<(u64, SwitchKind, bool)>,
    switch_count: u64,
    focused_output: Option<OutputId>,
    /// The primary output ([`Input::OutputPrimary`]).
    primary: Option<OutputId>,
    /// Every window, bottom to top.
    stack: Vec<WindowId>,
    next_workspace: u64,
    effects: Vec<Effect>,
    rules: Vec<Rule>,
    /// `[effects]`, and the window shader files named anywhere.
    effects_config: victi_config::EffectsConfig,
    shaders: crate::effects::Shaders,
    focus_policy: FocusPolicy,
    /// The window a key binding moved the focus to, whose centre the
    /// pointer goes to (`[focus] warp_pointer`; [`Model::take_warp`]).
    warp: Option<WindowId>,
    /// The last pointer position reported.
    pointer: Option<PointF>,
    grab: Option<Grab>,
    /// Free geometry of windows whose workspace was moved off its output,
    /// as it was there, with that output's usable area: given back when
    /// the workspace returns (moved along if the area is not the same).
    saved_free: BTreeMap<WindowId, (IRect, IRect)>,
    /// Windows on all workspaces whose output went, by the key and identity
    /// of that output, with their free geometry and its usable area there:
    /// they go back to it when it comes back ([`Model::reclaim`]).
    sticky_home: BTreeMap<WindowId, StickyHome>,
    /// Named workspaces without an output of their own made since the
    /// last targets ([`Model::place_fresh_named`]).
    named_fresh: BTreeSet<WorkspaceId>,
    /// Workspaces made again for windows a previous window manager left
    /// ([`Input::Restore`]): by output key and the index they had there.
    restored: BTreeMap<(String, usize), WorkspaceId>,
    /// Of those, the ones a shown window was restored to.
    restored_shown: BTreeSet<WorkspaceId>,
    /// Where the tags said each output's shown workspace was, by output key,
    /// when it had no windows ([`Saved::shown_empty`]).
    restored_show: BTreeMap<String, usize>,
    /// The mode was taken from a tag.
    restored_mode: bool,
    /// Windows a previous window manager left are being restored: from
    /// the first [`Input::Restore`] to [`Input::Resume`], which ends the
    /// first update.
    restoring: bool,
    /// A window was focused as if picked (limen's `focused_window` in the
    /// first update, a click): a restarted metator then keeps that focus
    /// rather than the focused output the state file says ([`Resume`]).
    focus_chosen: bool,
    /// Restored windows' places in their layouts and focus histories, from
    /// their tags, and the windows whose tags said all of it.
    restored_tiles: BTreeMap<WindowId, layout::Placed>,
    restored_seen: BTreeMap<WindowId, usize>,
    restored_full: BTreeSet<WindowId>,
    /// Of those, the ones whose first size after the restart is still to
    /// come: it says what the window draws, not where it goes (its free
    /// geometry came with the tag).
    restored_unsized: BTreeSet<WindowId>,
    /// Outputs' identities ([`Input::OutputIdentity`]).
    identities: BTreeMap<OutputId, String>,
    /// The tiling layout new workspaces get.
    default_layout: Kind,
    /// The layouts `next-layout` and `previous-layout` go through in tiling
    /// mode.
    layout_cycle: Vec<Kind>,
    /// Snapping and magnetic edges of free windows.
    snap: crate::stack::snap::SnapSettings,
    /// The scratchpad's windows, the one shown last at the end.
    scratchpad: Vec<WindowId>,
    /// Workspaces named in the settings, made when their output appears.
    named: Vec<NamedWorkspace>,
    /// Sizes and places are kept per app id and used.
    remember: bool,
    remembered: BTreeMap<String, Remembered>,
    remembered_version: u64,
    /// The user's scripts (`crate::script`): scripted layouts, rules.
    scripts: Option<crate::script::Scripts>,
    /// Something other than the windows' own commits changed since the
    /// last targets (an output, the layout, the user, a window's request,
    /// the settings): the windows' settling counts start again.
    external: bool,
    /// What each window was proposed last and how many proposals it got
    /// since the last external change (`crate::settle`, [`Model::settling`]).
    settle: BTreeMap<WindowId, Settling>,
    /// Windows a rule kept from taking focus when they opened, until they
    /// have it ([`Model::focus_lost`] leaves them alone).
    kept_from_focus: BTreeSet<WindowId>,
    /// Fixed workspaces: how many (0: dynamic workspaces; `fixed.rs`).
    fixed: usize,
    /// Which workspace holds each number of the fixed workspaces.
    numbers: workspace::Numbers,
}

/// Where a window on all workspaces was when its output went.
#[derive(Debug, Clone, PartialEq)]
struct StickyHome {
    key: String,
    identity: Option<String>,
    /// Its free geometry there, and that output's usable area.
    free: Option<(IRect, IRect)>,
}

/// One window's proposals since the last external change.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Settling {
    /// The size and states it was proposed last.
    proposed: Option<(Size, [bool; 4])>,
    /// Proposals since the last external change.
    count: u32,
}

impl Model {
    pub fn new(mode: Mode, params: LayoutParams) -> Model {
        Model {
            mode,
            arrangement: if mode.tiled() { mode } else { Mode::Scrolling },
            params,
            windows: BTreeMap::new(),
            outputs: Vec::new(),
            homeless: Vec::new(),
            focus: None,
            focused_output: None,
            primary: None,
            stack: Vec::new(),
            next_workspace: 0,
            effects: Vec::new(),
            rules: Vec::new(),
            effects_config: Default::default(),
            shaders: Default::default(),
            focus_policy: FocusPolicy::default(),
            warp: None,
            pointer: None,
            grab: None,
            saved_free: BTreeMap::new(),
            sticky_home: BTreeMap::new(),
            named_fresh: BTreeSet::new(),
            restored: BTreeMap::new(),
            restored_shown: BTreeSet::new(),
            restored_show: BTreeMap::new(),
            restored_mode: false,
            restoring: false,
            focus_chosen: false,
            focus_count: 0,
            switches: BTreeMap::new(),
            switch_log: std::collections::VecDeque::new(),
            switch_count: 0,
            restored_tiles: BTreeMap::new(),
            restored_seen: BTreeMap::new(),
            restored_full: BTreeSet::new(),
            restored_unsized: BTreeSet::new(),
            identities: BTreeMap::new(),
            default_layout: Kind::MasterStack,
            layout_cycle: Kind::TILING.to_vec(),
            snap: crate::stack::snap::SnapSettings::default(),
            named: Vec::new(),
            scratchpad: Vec::new(),
            remember: true,
            remembered: BTreeMap::new(),
            remembered_version: 0,
            scripts: None,
            external: true,
            settle: BTreeMap::new(),
            kept_from_focus: BTreeSet::new(),
            fixed: 0,
            numbers: workspace::Numbers::default(),
        }
    }

    /// The scripts scripted layouts and script rules ask (none: scripted
    /// layouts use their fallback, script rules do nothing).
    pub fn set_scripts(&mut self, scripts: Option<crate::script::Scripts>) {
        self.external = true;
        self.scripts = scripts;
    }

    pub fn scripts(&self) -> Option<&crate::script::Scripts> {
        self.scripts.as_ref()
    }

    /// Every layout `set-layout` takes now: the built-in ones, then the
    /// ones the scripts define.
    pub fn layout_names(&self) -> Vec<&'static str> {
        let mut names = Kind::names();
        if let Some(scripts) = &self.scripts {
            names.extend(scripts.layouts().into_iter().map(|(n, _)| n));
        }
        names
    }

    /// The layouts `next-layout` goes through: the configured cycle; when
    /// it is the built-in one, followed by the scripted layouts that do not
    /// leave it (`cycle = false`).
    fn cycle(&self) -> Vec<Kind> {
        let mut cycle = self.layout_cycle.clone();
        if cycle == Kind::TILING
            && let Some(scripts) = &self.scripts
        {
            cycle.extend(
                scripts
                    .layouts()
                    .into_iter()
                    .filter(|(_, c)| *c)
                    .map(|(n, _)| Kind::Script(n)),
            );
        }
        cycle
    }

    /// The tiling layout new workspaces get, and the layouts the cycle
    /// goes through in tiling mode (all of them when empty; scrolling
    /// columns are not among them, they are scrolling mode's). Workspaces
    /// that exist keep theirs.
    pub fn set_layouts(&mut self, default: Kind, cycle: &[Kind]) {
        self.external = true;
        self.default_layout = if default.is_tiling() {
            default
        } else {
            Kind::MasterStack
        };
        let cycle: Vec<Kind> = cycle.iter().copied().filter(|k| k.is_tiling()).collect();
        self.layout_cycle = if cycle.is_empty() { Kind::TILING.to_vec() } else { cycle };
        // The empty workspaces at the end are new ones still.
        let (params, default, tiling) = (self.params, self.default_layout, self.arrangement == Mode::Tiling);
        for output in &mut self.outputs {
            if let Some(last) = output.workspaces.last_mut()
                && last.is_empty()
            {
                last.stash.retain(|(l, _)| !Kind::script(l.name()).is_tiling());
                if tiling && last.layout.name() != default.name() {
                    last.layout = layout::make(default, &params);
                    last.scroll = 0.0;
                }
            }
        }
    }

    /// The tiling layout new workspaces get.
    pub fn default_layout(&self) -> Kind {
        self.default_layout
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The arrangement the workspaces' layouts follow: scrolling or tiling
    /// (the mode, or in stacking mode the one it came from: going back to
    /// either finds every window's slot).
    pub fn arrangement(&self) -> Mode {
        self.arrangement
    }

    pub fn params(&self) -> &LayoutParams {
        &self.params
    }

    pub fn focus(&self) -> Option<WindowId> {
        self.focus
    }

    /// A switch's state as the compositor last said it (on: the lid
    /// closed, tablet mode), `None` when it said nothing of that kind.
    pub fn switch(&self, kind: SwitchKind) -> Option<bool> {
        self.switches.get(&kind).copied()
    }

    /// How many switch changes there have been.
    pub fn switch_count(&self) -> u64 {
        self.switch_count
    }

    /// The switch changes after the first `count`, in order (at most the
    /// last 64).
    pub fn switch_changes_since(&self, count: u64) -> impl Iterator<Item = (SwitchKind, bool)> + '_ {
        self.switch_log
            .iter()
            .filter(move |(n, ..)| *n > count)
            .map(|&(_, k, on)| (k, on))
    }

    pub fn focused_output(&self) -> Option<OutputId> {
        self.focused_output
    }

    /// The primary output, as the compositor says.
    pub fn primary(&self) -> Option<OutputId> {
        self.primary.filter(|p| self.outputs.iter().any(|o| o.id == *p))
    }

    /// Where the compositor last said the pointer is (with an update);
    /// `None` before it said.
    pub fn pointer(&self) -> Option<PointF> {
        self.pointer
    }

    /// The output the pointer is on (else the nearest), where the
    /// compositor last said the pointer is; `None` before it said.
    pub fn pointer_output(&self) -> Option<OutputId> {
        self.output_at(self.pointer?).map(|o| self.outputs[o].id)
    }

    fn set_primary(&mut self, id: OutputId, primary: bool) {
        if primary {
            self.primary = Some(id);
        } else if self.primary == Some(id) {
            self.primary = None;
        }
        // Before any window, the session starts on the primary output:
        // its first workspace takes the first windows.
        if primary && self.windows.is_empty() && self.outputs.iter().any(|o| o.id == id) {
            self.focused_output = Some(id);
        }
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.get(&id)
    }

    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        self.windows.values()
    }

    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    pub fn homeless(&self) -> &[Workspace] {
        &self.homeless
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn focus_policy(&self) -> FocusPolicy {
        self.focus_policy
    }

    /// The pointer operation in progress, if any.
    pub fn grab(&self) -> Option<&Grab> {
        self.grab.as_ref()
    }

    /// The workspace a window is on.
    pub fn workspace(&self, id: WorkspaceId) -> Option<&Workspace> {
        match self.locate(id)? {
            Place::Output(o, w) => Some(&self.outputs[o].workspaces[w]),
            Place::Homeless(h) => Some(&self.homeless[h]),
        }
    }

    /// The output a workspace is on.
    pub fn output_of(&self, ws: WorkspaceId) -> Option<&Output> {
        match self.locate(ws)? {
            Place::Output(o, _) => Some(&self.outputs[o]),
            Place::Homeless(_) => None,
        }
    }

    /// Where the pointer goes now, if a key binding moved the focus to
    /// another window since the last call and `[focus] warp_pointer` is on:
    /// the centre of that window as it is drawn (after [`Model::targets`]),
    /// also on another output (as niri's `warp-mouse-to-focus`). None while
    /// the pointer moves or resizes a window, or when the window is not
    /// shown (it went away, minimized, the focus moved on).
    pub fn take_warp(&mut self) -> Option<PointF> {
        let id = self.warp.take()?;
        if self.grab.is_some() || self.focus != Some(id) || !self.is_shown(id) {
            return None;
        }
        let r = self.drawn_rect(id)?;
        Some(PointF::new(
            f64::from(r.x) + f64::from(r.w) / 2.0,
            f64::from(r.y) + f64::from(r.h) / 2.0,
        ))
    }

    /// Effects produced since the last call.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// Applies one input.
    pub fn apply(&mut self, input: Input) {
        // What the windows commit and say about themselves is not an
        // external change (`settling`); everything else is, and new size
        // hints are (below).
        if !matches!(
            input,
            Input::WindowResized { .. }
                | Input::WindowAnswered { .. }
                | Input::WindowInfo { .. }
                | Input::Urgent { .. }
                | Input::Cast { .. }
                | Input::Bell { .. }
                | Input::Switch { .. }
        ) {
            self.external = true;
        }
        match input {
            Input::OutputAdded { id, key, area } => self.add_output(id, key, area),
            Input::OutputChanged { id, area } => {
                if let Some(o) = self.outputs.iter().position(|o| o.id == id) {
                    let old = std::mem::replace(&mut self.outputs[o].area, area);
                    self.keep_on_output(o, old);
                }
            }
            Input::OutputRemoved { id } => self.remove_output(id),
            Input::OutputGeometry { id, rect } => {
                if let Some(output) = self.outputs.iter_mut().find(|o| o.id == id) {
                    output.geometry = rect;
                }
            }
            Input::OutputScale { id, scale } => {
                if let Some(output) = self.outputs.iter_mut().find(|o| o.id == id) {
                    output.scale = scale.max(1);
                }
            }
            Input::OutputKey { id, key } => self.rekey_output(id, key),
            Input::OutputIdentity { id, identity } => self.set_output_identity(id, identity),
            Input::OutputPrimary { id, primary } => self.set_primary(id, primary),
            Input::WindowAdded { id } => self.open_window(id, WindowInfo::default(), true),
            Input::WindowOpened { id, info } => self.open_window(id, info, true),
            Input::WindowAdopted { id, info } => self.open_window(id, info, false),
            Input::WindowInfo { id, mut info } => {
                // A parent that is the window's own dialog (or further down)
                // would make a loop: such a window has none.
                if self.descends_from(info.parent, id) {
                    info.parent = None;
                }
                if let Some(window) = self.windows.get_mut(&id) {
                    // New size hints are the window's request (a column may
                    // take another width, a column's rows other heights):
                    // an external change, as its other requests are.
                    if window.info.hints() != info.hints() {
                        self.external = true;
                    }
                    window.info = info;
                }
            }
            Input::WindowResized { id, size } => self.window_resized(id, size, false),
            Input::WindowAnswered { id, size } => self.window_resized(id, size, true),
            Input::WindowClosed { id } => self.remove_window(id),
            Input::WindowClicked { id } => {
                // Only a window that is seen can be clicked: nothing to
                // take out of the way (and limen's focused window at a
                // takeover comes this way too, which must change nothing:
                // a window that had focus with a modal dialog open, which a
                // rule kept from focus, keeps it, I-R3).
                if self.is_visible(id) {
                    self.focus_chosen = true;
                    if self.restoring {
                        self.focus_exactly(id, true);
                    } else {
                        self.set_focus(id);
                    }
                }
            }
            Input::Request { id, request } => self.request(id, request),
            Input::PointerMoved { seat: _, at } => self.pointer_moved(at),
            Input::PointerBinding { seat, action } => self.pointer_binding(seat, action),
            Input::PointerBindingReleased { seat } => self.grab_release(seat, PointF::default()),
            Input::PointerOpStarted { seat, at } => self.grab_started(seat, at),
            Input::PointerOpMotion { seat, delta } => self.grab_motion(seat, delta),
            Input::PointerOpReleased { seat, velocity } => self.grab_release(seat, velocity),
            Input::DirectStarted { id, at } => self.direct_started(id, at),
            Input::FrameGrab { id, seat, from, edges } => self.frame_grab(seat, id, from, edges),
            Input::Restore {
                id,
                place,
                name,
                shown,
                minimized,
                saved,
            } => self.restore(id, place, name.as_deref(), shown, minimized, saved.as_deref()),
            Input::Resume(state) => self.resume(&state),
            Input::Activation { id } => self.activation(id),
            Input::Urgent { id, urgent } => {
                let focused = self.focus == Some(id);
                if let Some(window) = self.windows.get_mut(&id) {
                    window.urgent = urgent && !focused;
                }
            }
            Input::Cast { id, cast } => {
                if let Some(window) = self.windows.get_mut(&id) {
                    window.cast = cast;
                }
            }
            Input::Bell { id } => {
                let focused = self.focus == Some(id);
                if let Some(window) = self.windows.get_mut(&id) {
                    window.urgent |= !focused;
                }
            }
            Input::Switch { kind, on } => {
                self.switches.insert(kind, on);
                self.switch_count += 1;
                if self.switch_log.len() == 64 {
                    self.switch_log.pop_front();
                }
                self.switch_log.push_back((self.switch_count, kind, on));
            }
            Input::Command(command) => self.command(command),
            Input::KeyCommand(command) => {
                let before = self.focus;
                self.command(command);
                if self.focus_policy.warp_pointer && self.focus.is_some() && self.focus != before {
                    self.warp = self.focus;
                }
            }
            Input::Params(params) => {
                self.params = params;
                for ws in self.workspaces_mut() {
                    ws.layout.set_params(&params);
                }
            }
            Input::Rules(rules) => {
                self.rules = rules;
                self.intern_shaders();
            }
            Input::Effects(config) => {
                self.effects_config = *config;
                self.intern_shaders();
            }
            Input::WindowEffect { id, key, value } => {
                if let Some(window) = id.or(self.focus).and_then(|id| self.windows.get_mut(&id)) {
                    let _ = crate::effects::set_override(&mut window.effect_override, &key, &value);
                }
                self.intern_shaders();
            }
            Input::Focus(policy) => self.focus_policy = policy,
        }
    }

    /// Lays everything out and says where every window should be.
    pub fn targets(&mut self) -> Targets {
        self.named_fresh.clear();
        self.carry_grabbed();
        self.settle_placed();
        self.settle_sticky();
        self.note_shown();
        self.arrange();
        self.place_free_windows();
        self.forget_scrolls_before_max();

        let mut targets = Targets {
            focus: self.focus,
            ..Targets::default()
        };
        for output in &self.outputs {
            for (i, ws) in output.workspaces.iter().enumerate() {
                let shown = i == output.active;
                targets.strips.insert(
                    ws.id,
                    Strip {
                        output: output.id,
                        offset: Point::new(-(ws.scroll.round() as i32), 0),
                    },
                );
                for id in &ws.windows {
                    let window = &self.windows[id];
                    let covered = self.covered(ws, window);
                    targets.windows.insert(
                        *id,
                        self.window_target(window, Some(output), shown && !window.minimized && !covered),
                    );
                    // A minimized fullscreen window covers nothing, nor a
                    // column of the strip that focus has left.
                    if shown && !window.minimized && self.fullscreen_on(window) && !targets.cover.contains(&output.id) {
                        targets.cover.push(output.id);
                    }
                }
            }
        }
        for ws in &self.homeless {
            for id in &ws.windows {
                targets
                    .windows
                    .insert(*id, self.window_target(&self.windows[id], None, false));
            }
        }
        targets.stack = self.stacking();
        self.grab_effects();
        self.count_proposals(&targets);
        targets
    }

    /// Whether the layout hides a tiled window behind another (monocle, a
    /// tabbed column); never a window in direct use (floating, fullscreen,
    /// stacking mode, being moved with the pointer). One being resized
    /// stays in its slot, and hidden there.
    fn covered(&self, ws: &Workspace, window: &Window) -> bool {
        ws.covers(window.id)
            && !self.uses_free(window)
            && !self.fullscreen_on(window)
            && self
                .grab
                .as_ref()
                .is_none_or(|g| g.window != window.id || g.is_resize())
    }

    fn window_target(&self, window: &Window, output: Option<&Output>, visible: bool) -> WindowTarget {
        let free = self.uses_free(window);
        let mut rect = self.target_rect(window, output);
        let resizing = self
            .grab
            .as_ref()
            .is_some_and(|g| g.window == window.id && g.is_resize());
        if resizing
            && free
            && let (Some(r), Some(grab)) = (&mut rect, &self.grab)
        {
            // Propose the size the drag asks for.
            r.w = grab.size.w;
            r.h = grab.size.h;
        }
        let rect = rect.map(|r| sized(r, window, output.map(|o| o.area)));
        let tiled = !free && !window.fullscreen;
        // A tiled window larger than its slot, and a fullscreen window
        // shown in its own place (`fullscreen_on`) at its fullscreen size
        // until it commits one, show only that much of themselves.
        let (place, size) = if window.fullscreen && !self.fullscreen_on(window) {
            (self.own_place(window), window.size.or(rect.map(|r| r.size())))
        } else if tiled {
            (window.slot, window.size)
        } else {
            (None, None)
        };
        let clip = match (place, size) {
            (Some(p), Some(size)) if size.w > p.w || size.h > p.h => Some(Size::new(size.w.min(p.w), size.h.min(p.h))),
            _ => None,
        };
        let moved = self
            .grab
            .as_ref()
            .is_some_and(|g| g.window == window.id && !g.is_resize());
        // A fullscreen window of the layout stays in the strip (its column
        // scrolls away and back with it); the strip is confined to the
        // whole output while a window covers it (`Targets::cover`).
        let strip = output.filter(|_| !free && !moved).map(|_| window.workspace);
        let slides = output
            .filter(|_| strip.is_none() && !moved && !window.sticky)
            .map(|_| window.workspace);
        let (opacity, effects) = crate::effects::decide(
            &self.effects_config,
            &crate::rules::resolve_effects(&self.rules, &window.info),
            &window.effect_override,
            crate::effects::WindowState {
                focused: self.focus == Some(window.id),
                covering: window.fullscreen && self.fullscreen_on(window),
                placed: window.info.placed.is_some(),
                free,
                cast: window.cast,
                opacity: window.opacity,
            },
            &self.shaders,
        );
        WindowTarget {
            rect,
            visible,
            tiled,
            maximized: window.maximized && !window.fullscreen,
            fullscreen: window.fullscreen,
            resizing,
            minimized: window.minimized,
            opacity,
            effects,
            clip,
            strip,
            slides,
        }
    }

    /// The window shader files the configuration and the windows'
    /// overrides name, made into ids.
    fn intern_shaders(&mut self) {
        let rules: Vec<&crate::effects::EffectRule> = self
            .rules
            .iter()
            .map(|r| &r.effects)
            .chain(self.windows.values().map(|w| &w.effect_override))
            .collect();
        self.shaders = crate::effects::shaders_of(&self.effects_config, &rules);
    }

    /// `[effects]` as the model has it.
    pub fn effects_config(&self) -> &victi_config::EffectsConfig {
        &self.effects_config
    }

    /// The window shader files, by id.
    pub fn shaders(&self) -> &crate::effects::Shaders {
        &self.shaders
    }

    /// The place a fullscreen window is shown in while it does not cover
    /// its output ([`Model::fullscreen_on`]): its slot when it is tiled,
    /// its free geometry when it is free (where a new free window would go
    /// while it has none of any size).
    fn own_place(&self, window: &Window) -> Option<IRect> {
        if self.uses_free(window) {
            // One still to commit its first size (a dialog to be centred)
            // has no free size yet: where a new free window would go.
            window.free.filter(|f| f.w > 0 && f.h > 0).or_else(|| {
                self.area_of(window.workspace)
                    .map(|a| a.centred(place::fallback_size(a)))
            })
        } else {
            window.slot
        }
    }

    /// Where a window should be: the whole output when fullscreen, the
    /// usable area when maximized and free, its free geometry or its slot
    /// (with the window centred in it if it keeps a smaller size, see
    /// [`centred_in_slot`]). A tiled window is proposed its slot's size, at
    /// most its maximum size ([`tiled_size`]).
    fn target_rect(&self, window: &Window, output: Option<&Output>) -> Option<IRect> {
        let free = self.uses_free(window);
        match output {
            Some(output) if self.fullscreen_on(window) => Some(output.geometry),
            // One whose workspace's focus is elsewhere: at its own place,
            // still proposed the whole output (cut to the place, `clip`), so
            // the client does not change size on the way past.
            Some(output) if window.fullscreen => Some(match self.own_place(window) {
                Some(p) => IRect::new(p.x, p.y, output.geometry.w, output.geometry.h),
                None => output.geometry,
            }),
            Some(output) if window.maximized && free => Some(output.area),
            _ if free => window.free,
            _ => window.slot.map(|slot| {
                let size = tiled_size(slot, window, output.map(|o| o.area));
                let at = centred_in_slot(slot, window.size.or(Some(size)));
                IRect::new(at.x, at.y, size.w, size.h)
            }),
        }
    }

    /// Where a window is drawn, as far as the model knows: its target
    /// position with the size it committed.
    pub fn shown_rect(&self, id: WindowId) -> Option<IRect> {
        let window = self.windows.get(&id)?;
        let output = self.output_of(window.workspace);
        let mut rect = self.target_rect(window, output)?;
        if let Some(size) = window.size {
            rect.w = size.w;
            rect.h = size.h;
        }
        Some(rect)
    }

    /// Where a window is drawn (its outer box, frame included): where it is
    /// shown, and for a tiled window larger than its slot only the slot's
    /// size of it (the rest is clipped). Outside the overview.
    pub fn drawn_rect(&self, id: WindowId) -> Option<IRect> {
        let window = self.windows.get(&id)?;
        let mut rect = self.shown_rect(id)?;
        if window.fullscreen
            && !self.fullscreen_on(window)
            && let Some(place) = self.own_place(window)
        {
            rect.w = rect.w.min(place.w);
            rect.h = rect.h.min(place.h);
        }
        if !self.uses_free(window) && !self.fullscreen_on(window) {
            if let Some(slot) = window.slot {
                rect.w = rect.w.min(slot.w);
                rect.h = rect.h.min(slot.h);
            }
            // The strip is drawn only on its output (`WindowTarget::strip`):
            // a column scrolled out of it is drawn nowhere.
            let moved = self.grab.as_ref().is_some_and(|g| g.window == id && !g.is_resize());
            if !moved && let Some(output) = self.output_of(window.workspace) {
                rect = rect.intersection(output.area)?;
            }
        }
        Some(rect)
    }

    /// Whether a window is shown: on a shown workspace, not minimized, not
    /// hidden by its layout (monocle, a tabbed column).
    pub fn is_shown(&self, id: WindowId) -> bool {
        let Some(window) = self.windows.get(&id) else {
            return false;
        };
        self.is_visible(id)
            && self
                .workspace(window.workspace)
                .is_none_or(|ws| !self.covered(ws, window))
    }

    /// The topmost shown window under a point: where it is drawn (a tiled
    /// window larger than its slot only over its slot), not hidden by its
    /// layout.
    pub fn window_at(&self, at: PointF) -> Option<WindowId> {
        self.stacking()
            .into_iter()
            .rev()
            .filter(|&id| self.is_shown(id) && !self.is_placed(id))
            .find(|&id| self.drawn_rect(id).is_some_and(|r| r.contains(at)))
    }

    /// The stacking order, bottom to top: in tiling mode tiled windows
    /// below floating ones; dialogs above their parents; windows that cover
    /// their output ([`Model::covers_output`]) above everything, with their
    /// dialogs; a fullscreen window that does not cover its output below
    /// everything.
    pub fn stacking(&self) -> Vec<WindowId> {
        let order: Vec<WindowId> = match self.mode {
            Mode::Scrolling | Mode::Tiling => {
                let (floating, mut tiled): (Vec<_>, Vec<_>) =
                    self.stack.iter().partition(|id| self.windows[*id].floating);
                // What a layout draws above the rest (a maximized window in
                // a list layout, monocle's shown one) goes up.
                let raised: Vec<WindowId> = self
                    .outputs
                    .iter()
                    .flat_map(|o| o.workspaces.iter())
                    .flat_map(|w| w.raised.iter().copied())
                    .filter(|id| tiled.contains(id))
                    .collect();
                tiled.retain(|id| !raised.contains(id));
                tiled.into_iter().chain(raised).chain(floating).collect()
            }
            Mode::Stacking => self.stack.clone(),
        };
        // Windows kept on top above the rest.
        let (top, rest): (Vec<_>, Vec<_>) = order.into_iter().partition(|id| self.windows[id].on_top);
        let order: Vec<WindowId> = rest.into_iter().chain(top).collect();
        // A fullscreen window its workspace's focus left (a new window took
        // it, say) goes below everything: it no longer covers the output,
        // and above the window with focus it would hide it (a floating one
        // is above every tiled window otherwise, a maximized tile of a list
        // layout above the other tiles). Its dialogs stay above it.
        let (sunk, rest): (Vec<_>, Vec<_>) = order.into_iter().partition(|id| {
            let w = &self.windows[id];
            w.fullscreen && !self.fullscreen_on(w)
        });
        let mut order: Vec<WindowId> = sunk.into_iter().chain(rest).collect();
        self.lift_children(&mut order);
        let (fullscreen, rest): (Vec<_>, Vec<_>) = order.into_iter().partition(|id| self.covers_output(*id));
        let mut order: Vec<WindowId> = rest.into_iter().chain(fullscreen).collect();
        self.lift_children(&mut order);
        order
    }

    /// Whether `window` is `id` or one of its dialogs, or theirs.
    pub(super) fn descends_from(&self, window: Option<WindowId>, id: WindowId) -> bool {
        let mut at = window;
        // Parents form no loops (this keeps it so); the bound only guards:
        // a chain through every window and one that is not there yet.
        for _ in 0..self.windows.len() + 2 {
            match at {
                Some(w) if w == id => return true,
                Some(w) => at = self.windows.get(&w).and_then(|w| w.info.parent),
                None => return false,
            }
        }
        true
    }

    /// Carries the sticky windows to their output's shown workspace
    /// ([`Model::carry_sticky`]) and, if any moved, settles focus: a
    /// workspace shown with nothing to focus focuses the window that came
    /// along; a modal dialog that came along takes focus from its parent.
    fn settle_sticky(&mut self) {
        if !self.carry_sticky() {
            return;
        }
        self.normalize_all();
        match self.focus {
            Some(f) if self.is_visible(f) => {
                if self.modal_dialog(f).is_some() {
                    self.set_focus(f);
                }
            }
            _ => self.focus_workspace_of_output(self.focused_output),
        }
    }

    /// The open window down the chain of parents from `window` that names
    /// `id`, a window not open yet, as its parent.
    pub(super) fn claim_on(&self, window: Option<WindowId>, id: WindowId) -> Option<WindowId> {
        let mut at = window?;
        for _ in 0..self.windows.len() + 1 {
            let parent = self.windows.get(&at)?.info.parent?;
            if parent == id {
                return Some(at);
            }
            at = parent;
        }
        None
    }

    /// Moves every window with a parent to just above its parent, if it is
    /// below it.
    fn lift_children(&self, order: &mut Vec<WindowId>) {
        let mut i = 0;
        // Parents form no loops; the bound only guards against a bug.
        let mut moves = order.len() * order.len();
        while i < order.len() && moves > 0 {
            let id = order[i];
            let parent = self.windows[&id].info.parent;
            if let Some(p) = parent.and_then(|p| order.iter().position(|&w| w == p))
                && p > i
            {
                order.remove(i);
                order.insert(p, id);
                moves -= 1;
                continue;
            }
            i += 1;
        }
    }

    // Outputs ----------------------------------------------------------------

    fn add_output(&mut self, id: OutputId, key: String, area: IRect) {
        if self.outputs.iter().any(|o| o.id == id) {
            self.apply(Input::OutputChanged { id, area });
            return;
        }
        let output = Output::new(id, key, area);
        self.outputs.push(output);
        let index = self.outputs.len() - 1;
        self.reclaim(index);

        // Workspaces without any output come along too.
        let rest: Vec<Workspace> = std::mem::take(&mut self.homeless)
            .into_iter()
            .filter(|w| !w.is_disposable())
            .collect();
        for ws in &rest {
            if let Some(from) = ws.free_area {
                self.carry_free(&ws.windows.clone(), from, area);
            }
        }
        let output = &mut self.outputs[index];
        output.workspaces.extend(rest.into_iter().map(|mut w| {
            w.free_area = None;
            w
        }));
        output.active = 0;

        self.place_fresh_named();
        self.ensure_named();
        self.normalize_all();
        self.bring_sticky_home(index);
        if self.focused_output.is_none() || (self.primary == Some(id) && self.windows.is_empty()) {
            self.focused_output = Some(id);
        }
        if self.focus.is_none_or(|f| !self.is_visible(f)) {
            self.focus_workspace_of_output(self.focused_output);
        }
    }

    /// Takes back the workspaces that came from the output at `index` (by
    /// its key) from the other outputs (unless shown there) and from the
    /// homeless ones, with the free geometry their windows had on it.
    fn reclaim(&mut self, index: usize) {
        let area = self.outputs[index].area;
        let mut restored = Vec::new();
        // Which workspaces come back, decided before any moves.
        let returning: BTreeSet<WorkspaceId> = self
            .outputs
            .iter()
            .flat_map(|o| o.workspaces.iter())
            .chain(self.homeless.iter())
            .filter(|w| self.comes_back(w, index))
            .map(|w| w.id)
            .collect();
        for (o, other) in self.outputs.iter_mut().enumerate() {
            if o == index {
                continue;
            }
            let active = other.workspaces.get(other.active).map(|w| w.id);
            let (back, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut other.workspaces)
                .into_iter()
                .partition(|w| returning.contains(&w.id) && Some(w.id) != active);
            other.workspaces = stay;
            other.active = active
                .and_then(|id| other.workspaces.iter().position(|w| w.id == id))
                .unwrap_or(0);
            restored.extend(back.into_iter().map(|w| (w, Some(other.area))));
        }
        let (back, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.homeless)
            .into_iter()
            .partition(|w| returning.contains(&w.id));
        self.homeless = rest;
        restored.extend(back.into_iter().map(|w| {
            let from = w.free_area;
            (w, from)
        }));
        if restored.is_empty() {
            return;
        }
        let mut list = Vec::new();
        for (mut ws, from) in restored {
            for id in ws.windows.clone() {
                match self.saved_free.remove(&id) {
                    Some((free, was)) => {
                        if let Some(window) = self.windows.get_mut(&id) {
                            window.free = Some(free);
                        }
                        // The output may come back with another resolution
                        // or in another place.
                        self.carry_free(&[id], was, area);
                    }
                    None => {
                        if let Some(from) = from {
                            self.carry_free(&[id], from, area);
                        }
                    }
                }
            }
            ws.origin = None;
            ws.origin_identity = None;
            ws.free_area = None;
            list.push(ws);
        }
        let output = &mut self.outputs[index];
        let at = output
            .workspaces
            .iter()
            .rposition(|w| !w.is_disposable())
            .map_or(0, |i| i + 1);
        // An output showing nothing shows what came back.
        let active = output
            .workspaces
            .get(output.active)
            .filter(|w| !w.is_empty())
            .map(|w| w.id)
            .or_else(|| list.first().map(|w| w.id));
        output.workspaces.splice(at..at, list);
        output.active = active
            .and_then(|id| output.workspaces.iter().position(|w| w.id == id))
            .unwrap_or(0);
    }

    /// The windows on all workspaces that were on the output at `index`
    /// when it went (by its identity, else its key, as [`Model::comes_back`])
    /// go back to its shown workspace, with the free geometry they had
    /// there. One that had focus gives it up: focus stays on the output
    /// the person is on. After the output's workspaces are in order
    /// (`normalize_all`), so it shows one.
    fn bring_sticky_home(&mut self, index: usize) {
        let output = &self.outputs[index];
        let is = self.identities.get(&output.id);
        let home: Vec<WindowId> = self
            .sticky_home
            .iter()
            .filter(|(_, h)| match (&h.identity, is) {
                (Some(was), Some(is)) => was == is,
                _ => h.key == output.key,
            })
            .map(|(w, _)| *w)
            .collect();
        let Some(to) = output.active_workspace().map(|w| w.id) else {
            return;
        };
        let area = output.area;
        let mut moved = false;
        for id in home {
            let Some(h) = self.sticky_home.remove(&id) else {
                continue;
            };
            let Some(from) = self.windows.get(&id).filter(|w| w.sticky).map(|w| w.workspace) else {
                continue;
            };
            if from == to {
                continue;
            }
            if self.grab.as_ref().is_some_and(|g| g.window == id) {
                self.cancel_grab();
            }
            if let Some(ws) = self.workspace_mut(from) {
                ws.forget(id);
                ws.layout.remove(id);
            }
            if let Some(ws) = self.workspace_mut(to) {
                ws.windows.push(id);
            }
            self.saved_free.remove(&id);
            if let Some(window) = self.windows.get_mut(&id) {
                window.workspace = to;
                if let Some((free, _)) = h.free {
                    window.free = Some(free);
                }
            }
            if let Some((_, was)) = h.free {
                self.carry_free(&[id], was, area);
            }
            if self.focus == Some(id) {
                self.focus = None;
            }
            moved = true;
        }
        if moved {
            self.normalize_all();
        }
    }

    fn set_output_identity(&mut self, id: OutputId, identity: Option<String>) {
        let old = match identity {
            Some(identity) => self.identities.insert(id, identity),
            None => self.identities.remove(&id),
        };
        if old.as_ref() == self.identities.get(&id) {
            return;
        }
        let Some(index) = self.outputs.iter().position(|o| o.id == id) else {
            return;
        };
        self.reclaim(index);
        self.normalize_all();
        self.bring_sticky_home(index);
        if self.focus.is_none_or(|f| !self.is_visible(f)) {
            self.focus_workspace_of_output(self.focused_output);
        }
    }

    /// Whether a workspace that left an output goes to the output at
    /// `index`: the same monitor (by identity, on any connector), or, where
    /// either identity is not known, the same key (connector name).
    fn comes_back(&self, ws: &Workspace, index: usize) -> bool {
        let output = &self.outputs[index];
        let Some(origin) = &ws.origin else {
            return false;
        };
        match (&ws.origin_identity, self.identities.get(&output.id)) {
            (Some(was), Some(is)) => was == is,
            _ => origin == &output.key,
        }
    }

    fn rekey_output(&mut self, id: OutputId, key: String) {
        let Some(index) = self.outputs.iter().position(|o| o.id == id) else {
            return;
        };
        if self.outputs[index].key == key {
            return;
        }
        self.outputs[index].key = key;
        self.reclaim(index);
        self.place_fresh_named();
        self.ensure_named();
        self.normalize_all();
        self.bring_sticky_home(index);
        if self.focus.is_none_or(|f| !self.is_visible(f)) {
            self.focus_workspace_of_output(self.focused_output);
        }
    }

    fn remove_output(&mut self, id: OutputId) {
        let Some(index) = self.outputs.iter().position(|o| o.id == id) else {
            return;
        };
        if let Some(grab) = &self.grab
            && self
                .windows
                .get(&grab.window)
                .and_then(|w| self.output_of(w.workspace))
                .map(|o| o.id)
                == Some(id)
        {
            self.cancel_grab();
        }
        let output = self.outputs.remove(index);
        let identity = self.identities.remove(&id);
        // Windows on all workspaces go with the others, and back to this
        // output when it comes back (the last output they were on, if they
        // came from another one that went before).
        for ws in &output.workspaces {
            for w in &ws.windows {
                // Not one that places itself: it goes where it asks (`placed`).
                if let Some(window) = self.windows.get(w).filter(|x| x.sticky && x.info.placed.is_none()) {
                    let free = window.free.map(|f| (f, output.area));
                    let home = StickyHome {
                        key: output.key.clone(),
                        identity: identity.clone(),
                        free,
                    };
                    self.sticky_home.insert(*w, home);
                }
            }
        }
        let moved: Vec<Workspace> = output
            .workspaces
            .into_iter()
            .filter(|w| !w.is_disposable())
            .map(|mut w| {
                if w.origin.is_none() {
                    w.origin = Some(output.key.clone());
                    w.origin_identity = identity.clone();
                    // Remembered as they were on their own output.
                    for id in &w.windows {
                        if let Some(free) = self.windows.get(id).and_then(|win| win.free) {
                            self.saved_free.insert(*id, (free, output.area));
                        }
                    }
                }
                w
            })
            .collect();
        // The same monitor (or, without identities, connector) is there
        // already: limen told its return before its removal, in one
        // update. Its own workspaces go home to it.
        let replugged = self
            .outputs
            .iter()
            .position(|o| match (&identity, self.identities.get(&o.id)) {
                (Some(was), Some(is)) => was == is,
                _ => o.key == output.key,
            });
        let (home, moved): (Vec<Workspace>, Vec<Workspace>) = match replugged {
            Some(_) => moved
                .into_iter()
                .partition(|w| w.origin.as_deref() == Some(output.key.as_str()) && w.origin_identity == identity),
            None => (Vec::new(), moved),
        };
        if let Some(r) = replugged
            && !home.is_empty()
        {
            self.homeless.extend(home.into_iter().map(|mut w| {
                w.free_area = Some(output.area);
                w
            }));
            self.reclaim(r);
        }

        let target = self
            .focused_output
            .filter(|&f| f != id)
            .and_then(|f| self.outputs.iter().position(|o| o.id == f))
            .or_else(|| {
                self.primary
                    .filter(|&p| p != id)
                    .and_then(|p| self.outputs.iter().position(|o| o.id == p))
            })
            .or_else(|| (!self.outputs.is_empty()).then_some(0));
        match target {
            Some(t) => {
                let to = self.outputs[t].area;
                for ws in &moved {
                    self.carry_free(&ws.windows.clone(), output.area, to);
                }
                self.outputs[t].adopt(moved);
            }
            None => self.homeless.extend(moved.into_iter().map(|mut w| {
                w.free_area = Some(output.area);
                w
            })),
        }
        if self.focused_output == Some(id) {
            self.focused_output = replugged.or(target).map(|t| self.outputs[t].id);
        }
        self.normalize_all();
        if let Some(r) = replugged {
            self.bring_sticky_home(r);
        }
        if self.focus.is_none_or(|f| !self.is_visible(f)) {
            self.focus = None;
            self.focus_workspace_of_output(self.focused_output);
        }
        // The sticky windows that came along go to the shown workspace now,
        // not with the next targets: until then they are on workspaces
        // that are not shown, which an output coming in the same update
        // (the same connector again) takes back, and they would go along,
        // a focused one to an output that is not the focused one (I-F2),
        // where two updates leave them here.
        self.settle_sticky();
    }

    /// Moves the free geometry of windows from one usable area to another:
    /// the same offset from the area's corner, then kept inside it.
    fn carry_free(&mut self, windows: &[WindowId], from: IRect, to: IRect) {
        if from == to {
            return;
        }
        for id in windows {
            if let Some(free) = self.windows.get_mut(id).and_then(|w| w.free.as_mut()) {
                *free = free.translated(to.x - from.x, to.y - from.y).clamped_into(to);
            }
        }
    }

    // Windows ----------------------------------------------------------------

    /// A window committed `size`. `answered`: a late answer to a proposal
    /// replaced since (`crate::settle`), what the window draws for the
    /// moment and nothing it chose. Nor is a size the window commits after
    /// it has had [`crate::settle::LIMIT`] proposals since the last
    /// external change: past that metator draws what the window commits
    /// and proposes nothing new, so no client keeps it proposing.
    fn window_resized(&mut self, id: WindowId, size: Size, answered: bool) {
        // One that places itself keeps its place at any size (`placed`).
        if let Some(window) = self.windows.get_mut(&id)
            && window.info.placed.is_some()
        {
            window.size = Some(size);
            window.chosen = Some(size);
            return;
        }
        let free = self.windows.get(&id).is_some_and(|w| self.uses_free(w));
        let area = self.windows.get(&id).and_then(|w| self.area_of(w.workspace));
        let resizing = self.grab.as_ref().is_some_and(|g| g.window == id && g.is_resize());
        let follow = !answered && self.settling(id) < crate::settle::LIMIT;
        let restored = follow && self.restored_unsized.remove(&id);
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        window.size = Some(size);
        if follow {
            window.chosen = Some(size);
        }
        // A size of nothing (0 × 0, 1 × 1: some clients commit one while
        // they start) is what the window draws, not a size to take: a free
        // window keeps its free size in that dimension, and one still to be
        // centred waits for a real size.
        let tiny = |v: i32| v <= window::TINY;
        if !follow {
            // Drawn where it is, at the size it drew; its free geometry
            // stays what it was proposed.
        } else if restored && !window.centre_on_commit {
            // The size a restarted metator learns with a window it takes
            // over: its free geometry is the one its tag kept.
        } else if window.centre_on_commit {
            if tiny(size.w) || tiny(size.h) {
                return;
            }
            window.centre_on_commit = false;
            let size = window.growth.follow(id, size, area);
            self.centre(id, size);
        } else if free
            && !window.maximized
            && !window.fullscreen
            && let Some(rect) = &mut window.free
        {
            // Free windows take the size they chose, at most their output's
            // usable area (`Growth`); tiled ones keep their slot. A drag
            // asks for its own sizes.
            let size = if resizing {
                size
            } else {
                window.growth.follow(id, size, area)
            };
            if !tiny(size.w) {
                rect.w = size.w;
            }
            if !tiny(size.h) {
                rect.h = size.h;
            }
        }
        if let Some(grab) = &mut self.grab
            && grab.window == id
        {
            grab.mark_dirty();
        }
    }

    /// How many proposals (a new size or new states) a window got since
    /// the last external change: an output, the layout, the user, a
    /// window's request, the settings, a script; not the windows' own
    /// commits. At most [`crate::settle::LIMIT`] (found in a soak run: a slowly
    /// painting window and metator chased two sizes for minutes). The
    /// shell's socket shows it (`windows[].settling`).
    pub fn settling(&self, id: WindowId) -> u32 {
        self.settle.get(&id).map_or(0, |s| s.count)
    }

    /// Counts each window's new proposals in this update's targets.
    fn count_proposals(&mut self, targets: &Targets) {
        let external = std::mem::take(&mut self.external);
        self.settle.retain(|id, _| targets.windows.contains_key(id));
        for (id, t) in &targets.windows {
            let proposed = t
                .rect
                .map(|r| (r.size(), [t.tiled, t.maximized, t.fullscreen, t.resizing]));
            let s = self.settle.entry(*id).or_default();
            if external {
                s.count = 0;
            }
            if proposed.is_some() && s.proposed != proposed && !external {
                s.count += 1;
            }
            if proposed.is_some() {
                s.proposed = proposed;
            }
        }
    }

    /// Centres a window of `size` over its parent (or its usable area) and
    /// keeps it inside the usable area.
    fn centre(&mut self, id: WindowId, size: Size) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        let Some(area) = self.area_of(window.workspace) else {
            // No output to centre on yet: it takes its size, and is centred
            // once it is somewhere.
            if let Some(window) = self.windows.get_mut(&id) {
                window.centre_on_commit = true;
                if let Some(free) = &mut window.free {
                    free.w = size.w;
                    free.h = size.h;
                }
            }
            return;
        };
        let over = window
            .info
            .parent
            .filter(|&p| self.windows.get(&p).is_some_and(|pw| pw.workspace == window.workspace))
            .and_then(|p| self.drawn_rect(p))
            .unwrap_or(area);
        // Kept inside the area as far as it fits, at the size it chose (as
        // every later commit of a free window sets it).
        let at = over.centred(size).clamped_into(area);
        if let Some(window) = self.windows.get_mut(&id) {
            window.free = Some(IRect::new(at.x, at.y, size.w, size.h));
        }
    }

    fn remove_window(&mut self, id: WindowId) {
        self.kept_from_focus.remove(&id);
        self.restored_tiles.remove(&id);
        self.restored_seen.remove(&id);
        self.restored_full.remove(&id);
        self.restored_unsized.remove(&id);
        if self.grab.as_ref().is_some_and(|g| g.window == id) {
            // The node is gone with the window: only the operation ends.
            let grab = self.grab.take().expect("checked");
            self.effects.push(Effect::EndPointerOp(grab.seat));
        }
        self.remember_window(id);
        self.scratchpad.retain(|&w| w != id);
        let Some(window) = self.windows.remove(&id) else {
            return;
        };
        self.stack.retain(|&w| w != id);
        self.saved_free.remove(&id);
        self.sticky_home.remove(&id);
        for other in self.windows.values_mut() {
            if other.info.parent == Some(id) {
                other.info.parent = None;
            }
        }
        let mode = self.mode;
        let mut next_focus = None;
        let mut last_focused = None;
        if let Some(ws) = self.workspace_mut(window.workspace) {
            ws.forget(id);
            ws.layout.remove(id);
            next_focus = ws.layout.active();
            last_focused = ws.last_focused();
        }
        if self.focus == Some(id) {
            self.focus = None;
            // The window that had focus before it on this workspace takes
            // it back. Without one: in tiling mode a closed tiled window
            // hands focus to its neighbour in the layout; otherwise the top
            // free window on the workspace takes it.
            let top_free = self.stack.iter().rev().copied().find(|w| {
                let other = &self.windows[w];
                other.workspace == window.workspace && !other.minimized && (!mode.tiled() || other.floating)
            });
            let fallback = if mode.tiled() && !window.floating {
                next_focus.or(top_free)
            } else {
                top_free.or(next_focus)
            };
            if let Some(next) = last_focused.or(fallback) {
                self.set_focus(next);
            }
        }
        self.normalize_all();
    }

    fn workspace_for_new_window(&mut self) -> WorkspaceId {
        let output = self.focused_output_index();
        match output {
            Some(o) => {
                let output = &self.outputs[o];
                output.workspaces[output.active].id
            }
            None => {
                if self.homeless.is_empty() {
                    let ws = self.new_workspace();
                    self.homeless.push(ws);
                }
                self.homeless[0].id
            }
        }
    }

    fn request(&mut self, id: WindowId, request: Request) {
        // A window that places itself asks for nothing (`placed`).
        if !self.windows.contains_key(&id) || self.is_placed(id) {
            return;
        }
        match request {
            Request::Move { seat } => self.start_grab(seat, id, PointerAction::Move, None),
            Request::Resize { seat, edges } => self.start_grab(seat, id, PointerAction::Resize, Some(edges)),
            Request::Maximize => self.set_maximized(id, true),
            Request::Unmaximize => self.set_maximized(id, false),
            Request::Fullscreen { output } => {
                if let Some(output) = output {
                    self.move_window_to_output_id(id, output);
                }
                self.set_fullscreen(id, true);
            }
            Request::ExitFullscreen => self.set_fullscreen(id, false),
            Request::Minimize => self.minimize(id),
        }
    }

    fn set_maximized(&mut self, id: WindowId, on: bool) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if window.maximized == on {
            return;
        }
        let fullscreen = window.fullscreen;
        self.windows.get_mut(&id).expect("checked").maximized = on;
        self.full_width(id, !on || fullscreen, on || fullscreen);
    }

    /// A tiled window's column takes the whole width of the strip while the
    /// window is maximized or fullscreen (`was` before, `now` after): the
    /// strip goes back to where it was before when it is neither again. A
    /// window that stops being either while it is free (floating, or sent
    /// to the scratchpad) gives nothing back, and nothing is kept for it.
    fn full_width(&mut self, id: WindowId, was: bool, now: bool) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if was == now {
            return;
        }
        let (ws_id, tiled) = (window.workspace, !self.uses_free(window));
        if let Some(ws) = self.workspace_mut(ws_id) {
            if now && tiled {
                ws.scroll_before_max.insert(id, workspace::ScrollBack::new(ws.scroll));
            } else if !now
                && let Some(back) = ws.scroll_before_max.remove(&id)
                && tiled
            {
                ws.scroll = back.before;
            }
        }
    }

    fn set_fullscreen(&mut self, id: WindowId, on: bool) {
        if self.grab.as_ref().is_some_and(|g| g.window == id) {
            self.cancel_grab();
        }
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let (was, maximized) = (window.fullscreen, window.maximized);
        window.fullscreen = on;
        self.full_width(id, was || maximized, on || maximized);
        if on && self.is_visible(id) {
            self.set_focus(id);
        }
    }

    fn activation(&mut self, id: WindowId) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if self.focus == Some(id) || window.info.placed.is_some() {
            return;
        }
        let on_focused_output = self.output_of(window.workspace).map(|o| o.id) == self.focused_output;
        let focus = match self.focus_policy.on_activation {
            Activation::Focus => true,
            Activation::Smart => self.is_visible(id) && on_focused_output,
            Activation::Urgent => false,
        };
        if !focus {
            self.windows.get_mut(&id).expect("checked").urgent = true;
            return;
        }
        // Shown wherever it is, back from being minimized too.
        self.bring(id);
    }

    fn pointer_moved(&mut self, at: PointF) {
        self.pointer = Some(at);
        if !self.focus_policy.follows_mouse || self.grab.is_some() {
            return;
        }
        let Some(id) = self.window_at(at) else {
            return;
        };
        if self.focus == Some(id) {
            return;
        }
        // Only windows wholly on their output: focusing a window the strip
        // shows in part would scroll it under the pointer.
        let window = &self.windows[&id];
        let whole = self
            .output_of(window.workspace)
            .zip(self.shown_rect(id))
            .is_some_and(|(o, r)| o.geometry.contains_rect(r));
        if whole {
            self.focus_window(id, false);
        }
    }

    // Commands ---------------------------------------------------------------

    fn command(&mut self, command: Command) {
        match command {
            Command::CloseWindow => {
                if let Some(focus) = self.focus {
                    self.effects.push(Effect::Close(focus));
                }
            }
            Command::CloseWindowId(id) => {
                if self.windows.contains_key(&id) {
                    self.effects.push(Effect::Close(id));
                }
            }
            Command::Focus(direction) => self.focus_direction(direction),
            Command::MoveColumn(side) => self.layout_message(Message::MoveColumn(side)),
            Command::Layout(message) => self.layout_message(message),
            Command::ToggleMode => self.set_mode(self.mode.next()),
            Command::SetMode(mode) => self.set_mode(mode),
            Command::ToggleFloating => self.toggle_floating(),
            Command::SwitchWorkspace(direction) => self.switch_workspace(direction),
            Command::MoveWindowToWorkspace(direction) => self.move_window_to_workspace(direction),
            Command::FocusOutput(side) => self.focus_output(side),
            Command::MoveWindowToOutput(side) => self.move_window_to_output(side),
            // Fixed workspaces are numbered across the outputs: N is
            // shown where it lives, whichever output is named.
            // Back and forth: the shown workspace's own number goes back
            // to the one before.
            Command::FocusWorkspace(n) if self.focus_policy.back_and_forth && self.shows_workspace(n) => {
                self.command(Command::FocusWorkspacePrevious)
            }
            Command::FocusWorkspace(n) | Command::FocusWorkspaceOn { workspace: n, .. } if self.fixed > 0 => {
                self.focus_workspace_fixed(n)
            }
            Command::FocusWorkspace(n) => self.focus_workspace_numbered(n),
            // A place named on an output (a pager, the overview, a
            // workspace by its name) is what is at that place now; only
            // the binding's N keeps what it showed.
            Command::FocusWorkspaceOn { output, workspace } => {
                if self.focus_output_id(output) {
                    self.focus_workspace(workspace);
                }
            }
            Command::FocusWorkspaceId(ws) => self.focus_workspace_id(ws),
            Command::MoveWorkspaceIdToOutput(ws, output) => self.move_workspace_id_to_output(ws, output),
            Command::MoveWindowToWorkspaceId {
                window,
                workspace,
                follow,
            } => self.move_window_to_workspace_id(window, workspace, follow),
            Command::SetMaximizedId(id, on) => {
                if self
                    .windows
                    .get(&id)
                    .is_some_and(|w| w.maximized != on && w.info.placed.is_none())
                {
                    self.set_maximized(id, on);
                }
            }
            Command::SetFullscreenId(id, on) => {
                if self
                    .windows
                    .get(&id)
                    .is_some_and(|w| w.fullscreen != on && w.info.placed.is_none())
                {
                    self.set_fullscreen(id, on);
                }
            }
            Command::FocusOutputId(output) => {
                self.focus_output_id(output);
            }
            Command::ToggleMaximize => {
                if let Some(focus) = self.focus {
                    let on = !self.windows[&focus].maximized;
                    self.set_maximized(focus, on);
                }
            }
            Command::ToggleFullscreen => {
                if let Some(focus) = self.focus {
                    let on = !self.windows[&focus].fullscreen;
                    self.set_fullscreen(focus, on);
                }
            }
            Command::FocusWindow(id) => self.bring(id),
            Command::ScrollStrip(delta) => self.flick_strip(delta, delta),
            Command::FlickStrip { moved, projected } => self.flick_strip(moved, projected),
            Command::FocusColumnEnd(_)
            | Command::FocusColumn(_)
            | Command::FocusWrap(_)
            | Command::FocusOrOutput(_)
            | Command::FocusOrWorkspace(_)
            | Command::FocusEither(..)
            | Command::FocusRound(_)
            | Command::FocusColumnEdge(_)
            | Command::FocusFloating
            | Command::FocusTiling
            | Command::SwitchFocusFloatingTiling
            | Command::FocusWindowPrevious
            | Command::SetFloating(_)
            | Command::MoveWindowOrToWorkspace(_)
            | Command::MoveColumnOrToOutput(_)
            | Command::FocusOutputTo(_)
            | Command::MoveWindowToOutputTo(_)
            | Command::MoveColumnToOutputTo(_)
            | Command::MoveWorkspaceToOutputTo(_)
            | Command::MoveWindowToOutputId(_)
            | Command::MoveColumnToOutputId(_)
            | Command::MoveWorkspaceToOutputId(_)
            | Command::MoveWorkspace(_)
            | Command::MoveWorkspaceToIndex(_)
            | Command::MoveToWorkspace { .. }
            | Command::ResizeWindowHeight(_) => self.strip_command(command),
            Command::SetLayout(kind) => self.set_layout(kind),
            Command::Snap(direction) => self.snap_focused(direction),
            Command::MoveWorkspaceToOutput(side) => self.move_workspace_to_output(side),
            Command::MoveToScratchpad => self.move_to_scratchpad(),
            Command::ToggleScratchpad => self.toggle_scratchpad(),
            Command::FocusWorkspacePrevious => {
                let Some(o) = self.focused_output_index() else {
                    return;
                };
                let Some(to) = self.outputs[o]
                    .previous
                    .and_then(|p| self.outputs[o].workspaces.iter().position(|w| w.id == p))
                else {
                    return;
                };
                self.focus_workspace(to + 1);
            }
            Command::MoveWindowTo { window, workspace } => {
                let Some(Place::Output(o, from)) = self.windows.get(&window).and_then(|w| self.locate(w.workspace))
                else {
                    return;
                };
                let Some(to) = self.outputs[o].workspaces.get(workspace).map(|w| w.id) else {
                    return;
                };
                if workspace == from {
                    return;
                }
                if self.grab.as_ref().is_some_and(|g| g.window == window) {
                    self.cancel_grab();
                }
                let refocus = self.focus == Some(window);
                self.move_window(window, to, None, false);
                if refocus {
                    // It left: what had focus before it there takes it.
                    self.focus = None;
                    self.focus_workspace_of_output(self.focused_output);
                }
            }
            Command::OverviewDrop {
                window,
                output,
                workspace,
                at,
            } => self.drop_window(window, output, workspace, at),
            Command::OverviewDropNew { window, output, before } => self.drop_window_new(window, output, before),
            Command::ToggleOnTop => self.toggle_on_top(),
            Command::ToggleSticky => self.toggle_sticky(),
            Command::MoveColumnToWorkspace(direction) => {
                let Some(focus) = self.focus else {
                    return;
                };
                let Some(Place::Output(o, from)) = self.windows.get(&focus).and_then(|w| self.locate(w.workspace))
                else {
                    return;
                };
                let to = match direction {
                    Vertical::Up if from > 0 => from - 1,
                    Vertical::Down if from + 1 < self.outputs[o].workspaces.len() => from + 1,
                    _ => return,
                };
                let to_id = self.outputs[o].workspaces[to].id;
                if self.move_column(focus, to_id) {
                    // Show it there; the old workspace goes if now empty.
                    if let Some(Place::Output(o, w)) = self.locate(to_id) {
                        self.outputs[o].active = w;
                    }
                    self.normalize_all();
                    self.set_focus(focus);
                }
            }
            Command::MoveColumnToOutput(side) => {
                let Some(focus) = self.focus else {
                    return;
                };
                let Some(from) = self.output_of(self.windows[&focus].workspace).map(|o| o.id) else {
                    return;
                };
                if let Some(to) = self.output_beside(from, side) {
                    self.move_column_to_output_id(focus, to);
                }
            }
            Command::CycleLayout(forward) => {
                if self.mode != Mode::Tiling {
                    return;
                }
                let Some(ws) = self.command_workspace().and_then(|id| self.workspace(id)) else {
                    return;
                };
                let cycle = &self.cycle();
                let now = cycle.iter().position(|k| k.name() == ws.layout.name());
                let n = cycle.len();
                let next = match (now, forward) {
                    (Some(i), true) => cycle[(i + 1) % n],
                    (Some(i), false) => cycle[(i + n - 1) % n],
                    (None, true) => cycle[0],
                    (None, false) => cycle[n - 1],
                };
                self.set_layout(next);
            }
        }
    }

    /// Moves the column (layout group) of a tiled window to another
    /// workspace, next to that workspace's active column, keeping its order
    /// and whether it is tabbed. A floating window (or one in stacking
    /// mode) goes alone. Returns whether anything moved.
    fn move_column(&mut self, id: WindowId, to: WorkspaceId) -> bool {
        let Some(from) = self.windows.get(&id).map(|w| w.workspace) else {
            return false;
        };
        if from == to {
            return false;
        }
        if self.grab.is_some() {
            self.cancel_grab();
        }
        let tiled = self.mode.tiled() && !self.windows[&id].floating;
        let Some(source) = self.workspace(from) else {
            return false;
        };
        let group = if tiled { source.layout.group(id) } else { vec![id] };
        let tabbed = tiled && source.layout.tabs(id).is_some();
        if !tiled {
            self.move_window(id, to, None, true);
            return true;
        }
        let (from_area, to_area) = (self.area_of(from), self.area_of(to));
        for (i, &w) in group.iter().enumerate() {
            self.saved_free.remove(&w);
            if let Some(ws) = self.workspace_mut(from) {
                ws.forget(w);
                ws.layout.remove(w);
            }
            let Some(ws) = self.workspace_mut(to) else {
                return false;
            };
            ws.windows.push(w);
            // The first opens a column, the others join it below.
            ws.layout.insert(w);
            if i > 0 {
                ws.layout.message(Message::ConsumeIntoColumn(Horizontal::Left));
            }
            if let Some(window) = self.windows.get_mut(&w) {
                window.workspace = to;
            }
            if let (Some(a), Some(b)) = (from_area, to_area) {
                self.carry_free(&[w], a, b);
            }
        }
        if let Some(ws) = self.workspace_mut(to) {
            if tabbed {
                ws.layout.message(Message::ToggleTabbed);
            }
            ws.layout.set_active(id);
        }
        true
    }

    /// Moves a window's column to the shown workspace of an output; focus
    /// follows. Returns whether anything moved.
    fn move_column_to_output_id(&mut self, id: WindowId, to: OutputId) -> bool {
        let Some(o) = self.outputs.iter().position(|x| x.id == to) else {
            return false;
        };
        let to_id = self.outputs[o].workspaces[self.outputs[o].active].id;
        if self.move_column(id, to_id) {
            self.normalize_all();
            self.set_focus(id);
            return true;
        }
        false
    }

    /// The windows a tiled window is shown among as tabs (a tabbed column),
    /// if it is.
    pub fn tabs(&self, id: WindowId) -> Option<layout::Tabs> {
        let window = self.windows.get(&id)?;
        if self.uses_free(window) {
            return None;
        }
        self.workspace(window.workspace)?.layout.tabs(id)
    }

    /// The workspaces named in the settings; the ones not made yet are made
    /// on their output (or the first one) when it is there.
    /// Workspaces that were named and are not any more (a settings change)
    /// are ordinary ones again, and go when they are empty.
    pub fn set_named_workspaces(&mut self, named: Vec<NamedWorkspace>) {
        self.external = true;
        self.named = named;
        let keep: Vec<String> = self.named.iter().map(|n| n.name.clone()).collect();
        for ws in self.workspaces_mut() {
            if ws.name.as_ref().is_some_and(|n| !keep.contains(n)) {
                ws.name = None;
            }
        }
        self.ensure_named();
        self.normalize_all();
    }

    /// Makes the named workspaces that do not exist yet, at the top of
    /// their output in the order they are named: first those whose output
    /// the settings name, then those without one, each on the first output
    /// that has no named workspace yet (in the order the outputs came),
    /// else on the first output ([`Model::output_for_named`]).
    fn ensure_named(&mut self) {
        // Fixed workspaces take the names in order (`fix_workspaces`).
        if self.fixed > 0 {
            return;
        }
        let order = (0..self.named.len())
            .filter(|&i| self.named[i].output.is_some())
            .chain((0..self.named.len()).filter(|&i| self.named[i].output.is_none()));
        for i in order.collect::<Vec<_>>() {
            let entry = self.named[i].clone();
            let exists = self
                .outputs
                .iter()
                .flat_map(|o| o.workspaces.iter())
                .chain(self.homeless.iter())
                .any(|w| w.name.as_deref() == Some(entry.name.as_str()));
            if exists {
                continue;
            }
            let o = match &entry.output {
                Some(key) => self.outputs.iter().position(|o| &o.key == key),
                None => self.output_for_named(None),
            };
            let Some(o) = o else {
                continue;
            };
            let mut ws = self.new_workspace();
            ws.name = Some(entry.name.clone());
            if let Some(kind) = entry.layout.filter(|k| k.is_tiling()) {
                if self.arrangement == Mode::Tiling {
                    ws.layout = layout::make(kind, &self.params);
                } else {
                    ws.stash.push((layout::make(kind, &self.params), 0.0));
                }
            }
            if entry.output.is_none() {
                self.named_fresh.insert(ws.id);
            }
            self.insert_named(o, i, ws);
        }
    }

    /// Where a named workspace without an output of its own goes: the
    /// first output that has no named workspace yet (`but` aside), else
    /// the first output.
    fn output_for_named(&self, but: Option<WorkspaceId>) -> Option<usize> {
        self.outputs
            .iter()
            .position(|o| !o.workspaces.iter().any(|w| w.name.is_some() && Some(w.id) != but))
            .or((!self.outputs.is_empty()).then_some(0))
    }

    /// Puts the named workspace `ws` (settings entry `i`) on the output at
    /// `o`, after the named ones that come before it; what the output
    /// shows stays shown (an output that shows nothing yet shows it).
    fn insert_named(&mut self, o: usize, i: usize, ws: Workspace) {
        let earlier: Vec<&str> = self.named[..i].iter().map(|n| n.name.as_str()).collect();
        let output = &mut self.outputs[o];
        let at = output
            .workspaces
            .iter()
            .take_while(|w| w.name.as_deref().is_some_and(|n| earlier.contains(&n)))
            .count();
        let shown = output.workspaces.get(output.active).map(|w| w.id);
        output.workspaces.insert(at, ws);
        output.active = shown
            .and_then(|id| output.workspaces.iter().position(|w| w.id == id))
            .unwrap_or(0);
    }

    /// Outputs announced together (in one update, as limen announces them
    /// when metator starts) count together: a named workspace without an
    /// output of its own that was made since the last targets and is still
    /// empty goes where it would be made now that another output came.
    fn place_fresh_named(&mut self) {
        if self.fixed > 0 {
            return;
        }
        for i in 0..self.named.len() {
            if self.named[i].output.is_some() {
                continue;
            }
            let name = self.named[i].name.clone();
            let Some((o, w)) = self.outputs.iter().enumerate().find_map(|(o, x)| {
                x.workspaces
                    .iter()
                    .position(|ws| ws.name.as_deref() == Some(name.as_str()))
                    .map(|w| (o, w))
            }) else {
                continue;
            };
            let ws = &self.outputs[o].workspaces[w];
            if !self.named_fresh.contains(&ws.id) || !ws.windows.is_empty() {
                continue;
            }
            let Some(to) = self.output_for_named(Some(ws.id)).filter(|&to| to != o) else {
                continue;
            };
            let output = &mut self.outputs[o];
            let shown = output.workspaces.get(output.active).map(|x| x.id);
            let ws = output.workspaces.remove(w);
            output.active = shown
                .and_then(|s| output.workspaces.iter().position(|x| x.id == s))
                .unwrap_or_else(|| w.min(output.workspaces.len().saturating_sub(1)));
            if output.previous == Some(ws.id) {
                output.previous = None;
            }
            self.insert_named(to, i, ws);
        }
    }

    /// The workspace named `name` on an output other than `o` (or without
    /// one) that nothing was brought back to yet: empty, or holding only
    /// `id` (a window lands on the shown workspace as it opens, before it
    /// is put back). As a restarted metator starts, the settings make it
    /// where they say (`ensure_named`), which need not be where the
    /// previous one had it.
    fn named_elsewhere(&self, name: &str, o: usize, id: WindowId) -> Option<WorkspaceId> {
        self.outputs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != o)
            .flat_map(|(_, x)| x.workspaces.iter())
            .chain(self.homeless.iter())
            .find(|w| w.name.as_deref() == Some(name))
            .filter(|w| w.windows.iter().all(|&x| x == id))
            .filter(|w| !self.restored.values().any(|r| *r == w.id))
            .map(|w| w.id)
    }

    /// Takes a workspace out of its output (or the homeless ones), the
    /// output keeping what it shows; the window it may hold goes along.
    fn detach_workspace(&mut self, id: WorkspaceId) -> Option<Workspace> {
        let ws = match self.locate(id)? {
            Place::Output(o, w) => {
                let output = &mut self.outputs[o];
                let shown = output.workspaces.get(output.active).map(|x| x.id);
                let ws = output.workspaces.remove(w);
                output.active = shown
                    .and_then(|s| output.workspaces.iter().position(|x| x.id == s))
                    .unwrap_or_else(|| w.min(output.workspaces.len().saturating_sub(1)));
                if output.previous == Some(id) {
                    output.previous = None;
                }
                ws
            }
            Place::Homeless(h) => self.homeless.remove(h),
        };
        self.normalize_all();
        Some(ws)
    }

    /// A named workspace: its output and index (from 0).
    pub fn named_workspace(&self, name: &str) -> Option<(OutputId, usize)> {
        self.outputs.iter().find_map(|o| {
            o.workspaces
                .iter()
                .position(|w| w.name.as_deref() == Some(name))
                .map(|i| (o.id, i))
        })
    }

    /// The output with this key (its connector name).
    pub fn output_by_key(&self, key: &str) -> Option<OutputId> {
        self.outputs.iter().find(|o| o.key == key).map(|o| o.id)
    }

    /// Moves the focused output's shown workspace (not the empty one at the
    /// end) to the output beside, before its empty workspace, and shows it
    /// there; free geometry comes along.
    fn move_workspace_to_output(&mut self, side: Horizontal) {
        let Some(o) = self.focused_output_index() else {
            return;
        };
        let Some(to_id) = self.output_beside(self.outputs[o].id, side) else {
            return;
        };
        self.move_workspace_to_output_id(to_id);
    }

    /// Moves the focused output's shown workspace (not the empty one at the
    /// end) to another output, as [`Model::move_workspace_to_output`].
    fn move_workspace_to_output_id(&mut self, to_id: OutputId) {
        let Some(o) = self.focused_output_index() else {
            return;
        };
        if self.outputs[o].id == to_id {
            return;
        }
        let Some(to) = self.outputs.iter().position(|x| x.id == to_id) else {
            return;
        };
        let a = self.outputs[o].active;
        if self.outputs[o].workspaces.get(a).is_none_or(|w| w.is_disposable()) {
            return;
        }
        self.cancel_grab();
        let from_area = self.outputs[o].area;
        let ws = self.outputs[o].workspaces.remove(a);
        let output = &mut self.outputs[o];
        output.active = a.min(output.workspaces.len().saturating_sub(1));
        let to_area = self.outputs[to].area;
        let windows = ws.windows.clone();
        let id = ws.id;
        self.carry_free(&windows, from_area, to_area);
        self.outputs[to].adopt(vec![ws]);
        let target = &mut self.outputs[to];
        target.active = target.workspaces.iter().position(|w| w.id == id).unwrap_or(0);
        self.focused_output = Some(to_id);
        self.normalize_all();
        let keep = self.focus.filter(|f| windows.contains(f));
        match keep {
            Some(f) => self.set_focus(f),
            None => self.focus_workspace_of_output(Some(to_id)),
        }
    }

    /// Notes which workspace each output shows, for back and forth.
    fn note_shown(&mut self) {
        for output in &mut self.outputs {
            let now = output.workspaces.get(output.active).map(|w| w.id);
            // `focus-workspace N` counts as it does now once another
            // workspace was shown.
            if output.numbered.as_ref().is_some_and(|kept| Some(kept.workspace) != now) {
                output.numbered = None;
            }
            if now != output.last_shown {
                if output.last_shown.is_some() {
                    output.previous = output.last_shown;
                }
                output.last_shown = now;
            }
        }
    }

    /// The workspace a command without a window acts on: the focused
    /// window's, else the shown one of the focused output.
    fn command_workspace(&self) -> Option<WorkspaceId> {
        self.focus
            .and_then(|f| self.windows.get(&f))
            .map(|w| w.workspace)
            .or_else(|| {
                let o = &self.outputs[self.focused_output_index()?];
                o.workspaces.get(o.active).map(|w| w.id)
            })
    }

    /// Gives a workspace another layout: its tiled windows go over in their
    /// order, the active one stays active, the view starts again.
    fn set_layout(&mut self, kind: Kind) {
        let Some(ws_id) = self.command_workspace() else {
            return;
        };
        self.set_layout_of(ws_id, kind);
    }

    /// `set-layout` on a workspace: a tiling layout becomes its tiling
    /// layout, and tiling mode comes on if it is not; scrolling columns
    /// switch to scrolling mode (the name an older script or binding uses
    /// for it).
    pub(crate) fn set_layout_of(&mut self, ws_id: WorkspaceId, kind: Kind) {
        if !kind.is_tiling() {
            self.set_mode(Mode::Scrolling);
            return;
        }
        self.set_tiling(ws_id, kind);
        self.set_mode(Mode::Tiling);
    }

    /// The layout the workspace had before under that name comes back with
    /// what it kept (columns, widths, tabs), brought up to date with the
    /// windows; the one it leaves is kept for later in the same way.
    pub(crate) fn set_workspace_layout(&mut self, ws_id: WorkspaceId, kind: Kind) {
        let params = self.params;
        let Some(ws) = self.workspace_mut(ws_id) else {
            return;
        };
        if ws.layout.name() == kind.name() {
            return;
        }
        let (next, scroll) = match ws.stash.iter().position(|(l, _)| l.name() == kind.name()) {
            Some(i) => {
                let (mut kept, scroll) = ws.stash.remove(i);
                kept.set_params(&params);
                layout::reconcile(kept.as_mut(), &ws.layout.windows(), ws.layout.active());
                (kept, scroll)
            }
            None => (layout::convert(ws.layout.as_ref(), kind, &params), 0.0),
        };
        let old = std::mem::replace(&mut ws.layout, next);
        let old_scroll = std::mem::replace(&mut ws.scroll, scroll);
        // One per name: an older one of the same name (left there when the
        // default layout changed) is not the one to come back to.
        ws.stash.retain(|(l, _)| l.name() != old.name());
        ws.stash.push((old, old_scroll));
        // What it kept for maximized windows was the old layout's view.
        ws.scroll_before_max.clear();
        ws.hidden.clear();
        ws.raised.clear();
    }

    /// Minimizes a window: it is hidden and leaves the tiled layout (its
    /// workspace keeps it); focus goes back as when it closes.
    fn minimize(&mut self, id: WindowId) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if window.minimized {
            return;
        }
        let (ws_id, floating) = (window.workspace, window.floating);
        if self.grab.as_ref().is_some_and(|g| g.window == id) {
            self.cancel_grab();
        }
        self.windows.get_mut(&id).expect("checked").minimized = true;
        let mut last_focused = None;
        let mut next = None;
        if let Some(ws) = self.workspace_mut(ws_id) {
            ws.history.retain(|&w| w != id);
            if ws.focus == Some(id) {
                ws.focus = None;
            }
            if !floating {
                ws.layout.remove(id);
            }
            last_focused = ws.last_focused();
            next = ws.layout.active();
        }
        if self.focus == Some(id) {
            self.focus = None;
            let top = self.stack.iter().rev().copied().find(|w| {
                let other = &self.windows[w];
                other.workspace == ws_id && !other.minimized && *w != id
            });
            if let Some(next) = last_focused.or(next).or(top) {
                self.set_focus(next);
            }
        }
    }

    /// Focuses a window wherever it is on its output: brings it back if it
    /// is minimized and shows its workspace.
    fn bring(&mut self, id: WindowId) {
        let Some(window) = self.windows.get(&id).filter(|w| w.info.placed.is_none()) else {
            return;
        };
        let ws_id = window.workspace;
        let mut was_active = None;
        if window.minimized {
            let floating = window.floating;
            self.windows.get_mut(&id).expect("checked").minimized = false;
            if !floating && let Some(ws) = self.workspace_mut(ws_id) {
                was_active = ws.layout.active();
                ws.layout.insert(id);
            }
        }
        if let Some(Place::Output(o, w)) = self.locate(ws_id)
            && self.outputs[o].active != w
        {
            self.outputs[o].active = w;
            self.focused_output = Some(self.outputs[o].id);
            self.normalize_all();
        }
        if self.is_visible(id) {
            // A fullscreen window that would hide it leaves fullscreen.
            self.choose(id);
        } else if let Some(active) = was_active
            && let Some(ws) = self.workspace_mut(ws_id)
        {
            // Not focused (no output shows it): the view stays with the
            // window it followed.
            ws.layout.set_active(active);
        }
    }

    /// A window the user chooses ([`Model::choose`]: a key, the switcher,
    /// the overview, the dock's `focus-window ID`, activation, a swipe) is
    /// never left behind a fullscreen window of its output. A
    /// fullscreen window covers its output only while its workspace's
    /// focus is on it ([`Model::fullscreen_on`]), so focus going elsewhere
    /// uncovers the output by itself: a tiled one stays fullscreen in its
    /// column or tile (niri's fullscreen column). Two leave fullscreen
    /// instead: a free one (stacking mode, floating), which has no tile to
    /// stand in and would cover the window asked for, and a column of the
    /// strip for another window of that column. Not a window it is a
    /// dialog of (that one comes up with its parent). Focus that moves by
    /// itself (a new window, a closed one, a workspace shown again, a
    /// restart) leaves fullscreen windows as they are: one its workspace's
    /// focus left is shown in its own place.
    fn reveal(&mut self, id: WindowId) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if !self.is_visible(id) {
            return;
        }
        let ws = window.workspace;
        let Some(output) = self.output_of(ws).map(|o| o.id) else {
            return;
        };
        let column = match self.workspace(ws) {
            Some(w) if !self.uses_free(window) && w.layout.name() == Kind::Columns.name() => w.layout.group(id),
            _ => Vec::new(),
        };
        let over: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(other, w)| {
                **other != id
                    && w.fullscreen
                    // Shown, or on all workspaces (carried to the shown one
                    // when the targets are made: `carry_sticky`).
                    && (self.is_visible(**other) || w.sticky && !w.minimized && !w.scratch)
                    && self.output_of(w.workspace).map(|o| o.id) == Some(output)
                    && !self.descends_from(Some(id), **other)
                    && (self.uses_free(w) || w.workspace == ws && column.contains(other))
            })
            .map(|(other, _)| *other)
            .collect();
        for other in over {
            self.set_fullscreen(other, false);
        }
    }

    /// The window a workspace's focus is on: the focused window when it is
    /// there, else the one it remembers as focused, else the one that had
    /// focus there last, else its layout's active one.
    fn workspace_focus(&self, ws: &Workspace) -> Option<WindowId> {
        self.focus
            .filter(|f| ws.windows.contains(f))
            .or_else(|| ws.focus.filter(|w| ws.windows.contains(w)))
            .or_else(|| ws.last_focused())
            .or_else(|| ws.layout.active())
    }

    /// Whether a fullscreen window takes its whole output when its
    /// workspace is shown: while its workspace's focus is on it or on one
    /// of its dialogs. Otherwise it is shown in its own place, still
    /// fullscreen (told so, and proposed the whole output) but cut to that
    /// place, as niri shows a fullscreen column the view has left: a tiled
    /// one at its slot (in scrolling columns its column is the strip's
    /// whole width, so it scrolls away and back as a column), a free one
    /// at its free geometry; the bar is not hidden for it and it is
    /// stacked as the others.
    pub fn fullscreen_on(&self, window: &Window) -> bool {
        window.fullscreen
            && self
                .workspace(window.workspace)
                .and_then(|ws| self.workspace_focus(ws))
                .is_some_and(|f| self.descends_from(Some(f), window.id))
    }

    /// Whether a window covers its output now: fullscreen there
    /// ([`Model::fullscreen_on`]) and shown. Such a window is above every
    /// other window of its output but its dialogs, and the bar is hidden.
    pub fn covers_output(&self, id: WindowId) -> bool {
        self.windows
            .get(&id)
            .is_some_and(|w| self.fullscreen_on(w) && self.is_visible(id))
    }

    fn layout_message(&mut self, message: Message) {
        let Some(focus) = self.focus else {
            return;
        };
        let window = &self.windows[&focus];
        if !self.mode.tiled() || window.floating {
            return;
        }
        let ws = window.workspace;
        if let Some(ws) = self.workspace_mut(ws) {
            ws.layout.set_active(focus);
            ws.layout.message(message);
        }
    }

    fn focus_direction(&mut self, direction: Direction) {
        if let Some(next) = self.neighbour_of_focus(direction) {
            self.choose(next);
        }
    }

    /// The window `focus_direction` would focus, if any.
    fn neighbour_of_focus(&self, direction: Direction) -> Option<WindowId> {
        let focus = self.focus?;
        let window = &self.windows[&focus];
        let ws = self.workspace(window.workspace)?;
        if self.mode.tiled() && !window.floating {
            ws.layout.neighbour(focus, direction)
        } else {
            let rect_of = |w: &Window| if self.uses_free(w) { w.free } else { w.slot };
            let from = rect_of(window)?;
            focus::nearest_in_direction(
                from,
                direction,
                ws.windows
                    .iter()
                    .filter(|&&w| w != focus && !self.windows[&w].minimized)
                    .filter_map(|w| Some((*w, rect_of(&self.windows[w])?))),
            )
        }
    }

    /// Switches to another mode. Scrolling and tiling differ in the
    /// workspaces' layouts: every workspace switches to scrolling columns,
    /// or back to its tiling layout, as `set-layout` switches one (what the
    /// layout it leaves knew, columns, their widths and tabs, a ratio, is
    /// kept for coming back: `Workspace::stash`). Stacking keeps the layouts
    /// of the mode it came from, so going back gives every window its slot.
    /// Order and focus stay.
    pub(crate) fn set_mode(&mut self, mode: Mode) {
        let arrangement = if mode.tiled() { mode } else { self.arrangement };
        if mode == self.mode && arrangement == self.arrangement {
            return;
        }
        self.cancel_grab();
        // Slots must be current before windows leave them.
        self.arrange();
        let was = self.mode;
        self.mode = mode;
        self.arrange_as(arrangement);
        if was.tiled() != mode.tiled() {
            let places: Vec<(Vec<WindowId>, Option<IRect>)> = self
                .outputs
                .iter()
                .flat_map(|o| o.workspaces.iter().map(move |w| (ordered(w), Some(o.area))))
                .chain(self.homeless.iter().map(|w| (ordered(w), None)))
                .collect();
            for (order, area) in places {
                match (mode.tiled(), area) {
                    (false, Some(area)) => transition::to_stacking(&mut self.windows, &order, area),
                    (false, None) => {}
                    (true, _) => transition::to_tiling(&mut self.windows, &order),
                }
            }
        }
        if mode == Mode::Stacking
            && let Some(focus) = self.focus
        {
            self.raise(focus);
        }
    }

    /// The layouts every workspace has follow `arrangement` (scrolling or
    /// tiling): scrolling columns, or each workspace's tiling layout.
    fn arrange_as(&mut self, arrangement: Mode) {
        debug_assert!(arrangement.tiled());
        self.arrangement = arrangement;
        self.conform_layouts();
    }

    /// Gives every workspace whose layout is not the arrangement's the
    /// arrangement's (a mode switch, a restart that found a layout of the
    /// other mode).
    pub(super) fn conform_layouts(&mut self) {
        let ids: Vec<WorkspaceId> = self.workspaces_mut().map(|w| w.id).collect();
        for id in ids {
            let Some(ws) = self.workspace(id) else {
                continue;
            };
            let kind = self.layout_for(ws);
            if ws.layout.name() != kind.name() {
                self.set_workspace_layout(id, kind);
            }
        }
    }

    /// The layout a workspace has in the arrangement now: scrolling
    /// columns, or its tiling layout.
    fn layout_for(&self, ws: &Workspace) -> Kind {
        match self.arrangement {
            Mode::Scrolling | Mode::Stacking => Kind::Columns,
            Mode::Tiling => self.tiling_of(ws),
        }
    }

    /// A workspace's tiling layout: the one it has in tiling mode, or the
    /// one it had last (the newest tiling layout it keeps,
    /// `Workspace::stash`), or the default tiling layout.
    pub fn tiling_of(&self, ws: &Workspace) -> Kind {
        std::iter::once(ws.layout.name())
            .chain(ws.stash.iter().rev().map(|(l, _)| l.name()))
            .map(Kind::script)
            .find(|k| k.is_tiling())
            .unwrap_or(self.default_layout)
    }

    /// Makes `kind` a workspace's tiling layout: its layout now in tiling
    /// mode, else the one tiling mode gives it (kept, empty, among its
    /// earlier layouts, and brought up to date with its windows then).
    fn set_tiling(&mut self, ws_id: WorkspaceId, kind: Kind) {
        if !kind.is_tiling() {
            return;
        }
        if self.arrangement == Mode::Tiling {
            self.set_workspace_layout(ws_id, kind);
            return;
        }
        let params = self.params;
        if let Some(ws) = self.workspace_mut(ws_id)
            && ws.layout.name() != kind.name()
        {
            let kept = ws.stash.iter().position(|(l, _)| l.name() == kind.name());
            let entry = match kept {
                Some(i) => ws.stash.remove(i),
                None => (layout::make(kind, &params), 0.0),
            };
            ws.stash.push(entry);
        }
    }

    fn toggle_floating(&mut self) {
        let Some(focus) = self.focus else {
            return;
        };
        if self.grab.as_ref().is_some_and(|g| g.window == focus) {
            self.cancel_grab();
        }
        self.arrange();
        let ws_id = self.windows[&focus].workspace;
        let area = self.area_of(ws_id);
        let occupied = self.free_origins(ws_id, focus);
        let window = self.windows.get_mut(&focus).expect("focused window exists");
        window.floating = !window.floating;
        let floating = window.floating;
        if !floating {
            // Tiled: on its workspace only, never snapped, not in the
            // scratchpad.
            window.sticky = false;
            window.snapped = None;
            window.scratch = false;
            self.scratchpad.retain(|&w| w != focus);
        }
        if floating {
            if window.free.is_none()
                && let Some(area) = area
            {
                let shown = window.slot.map(|slot| shown_in_slot(slot, window.size));
                let free = transition::free_from_slot(shown, area, &occupied);
                window.free = Some(transition::within_hints(window, free, area));
            }
            window.slot = None;
        }
        let ws = self.workspace_mut(ws_id).expect("window's workspace exists");
        if floating {
            ws.layout.remove(focus);
        } else {
            ws.layout.insert(focus);
        }
        self.set_focus(focus);
    }

    fn switch_workspace(&mut self, direction: Vertical) {
        let Some(o) = self.focused_output_index() else {
            return;
        };
        let output = &mut self.outputs[o];
        let to = match direction {
            Vertical::Up if output.active > 0 => output.active - 1,
            Vertical::Down if output.active + 1 < output.workspaces.len() => output.active + 1,
            _ => return,
        };
        output.active = to;
        self.normalize_all();
        self.focus = None;
        self.focus_workspace_of_output(self.focused_output);
    }

    /// `focus-workspace N`: workspace N of the focused output, numbered as
    /// the workspaces are now; but N again while the workspace it showed is
    /// still shown changes nothing, also when an empty workspace before it
    /// went with that press (the one shown before, left empty) and N now
    /// names the next one: the same binding twice lands where it landed
    /// once. Only while the places are the ones that press left: after they
    /// moved for another reason, N is the workspace at that place now.
    /// A place named on an output (`Command::FocusWorkspaceOn`) is not
    /// held to this: it is the workspace at that place now.
    fn focus_workspace_numbered(&mut self, n: usize) {
        let Some(o) = self.focused_output_index() else {
            return;
        };
        let output = &self.outputs[o];
        let shown = output.active_workspace().map(|w| w.id);
        if output.numbered.as_ref().is_some_and(|kept| {
            kept.n == n
                && Some(kept.workspace) == shown
                && output.workspaces.iter().map(|w| w.id).eq(kept.places.iter().copied())
        }) {
            return;
        }
        self.focus_workspace(n);
        // The sticky windows come along now, not at the next update: the
        // workspace one of them leaves empty goes, and the places noted
        // below are those that remain (else the same binding again counted
        // without it and landed on the next one).
        self.settle_sticky();
        let output = &mut self.outputs[o];
        output.numbered = output.active_workspace().map(|w| workspace::Numbered {
            n,
            workspace: w.id,
            places: output.workspaces.iter().map(|w| w.id).collect(),
        });
    }

    /// Whether workspace `n` (from 1, as focus-workspace counts them) is the
    /// one the focused output shows.
    fn shows_workspace(&self, n: usize) -> bool {
        let Some(o) = self.focused_output_index() else {
            return false;
        };
        let output = &self.outputs[o];
        if self.fixed > 0 {
            return self
                .workspace_numbered(n)
                .is_some_and(|ws| output.active_workspace().is_some_and(|w| w.id == ws));
        }
        // As focus_workspace counts them: past the last, the last (the
        // empty one at the end, a "show the desktop").
        !output.workspaces.is_empty() && n.max(1).min(output.workspaces.len()) - 1 == output.active
    }

    fn focus_workspace(&mut self, n: usize) {
        let Some(o) = self.focused_output_index() else {
            return;
        };
        let output = &mut self.outputs[o];
        let to = n.max(1).min(output.workspaces.len()) - 1;
        if to == output.active {
            return;
        }
        output.active = to;
        self.normalize_all();
        self.focus = None;
        self.focus_workspace_of_output(self.focused_output);
    }

    fn move_window_to_workspace(&mut self, direction: Vertical) {
        let Some(focus) = self.focus else {
            return;
        };
        let from_id = self.windows[&focus].workspace;
        let Some(Place::Output(o, from)) = self.locate(from_id) else {
            return;
        };
        if self.grab.as_ref().is_some_and(|g| g.window == focus) {
            self.cancel_grab();
        }
        let output = &mut self.outputs[o];
        let to = match direction {
            Vertical::Up if from > 0 => from - 1,
            Vertical::Down if from + 1 < output.workspaces.len() => from + 1,
            _ => return,
        };
        let to_id = output.workspaces[to].id;

        let source = &mut output.workspaces[from];
        source.forget(focus);
        // Floating windows are not in the tiled layout and stay out of it.
        let tiled = source.layout.remove(focus);
        let target = &mut output.workspaces[to];
        target.windows.push(focus);
        if tiled {
            target.layout.insert(focus);
        }
        self.windows.get_mut(&focus).expect("focused window exists").workspace = to_id;
        self.saved_free.remove(&focus);

        // Show the new workspace; the old one goes away if it is now empty.
        output.active = to;
        self.normalize_all();
        self.set_focus(focus);
    }

    /// The nearest output whose left edge lies left or right of the given
    /// output's.
    fn output_beside(&self, of: OutputId, side: Horizontal) -> Option<OutputId> {
        let x = self.outputs.iter().find(|o| o.id == of)?.area.x;
        let next = match side {
            Horizontal::Left => self
                .outputs
                .iter()
                .filter(|o| o.area.x < x)
                .max_by_key(|o| (o.area.x, std::cmp::Reverse(o.id))),
            Horizontal::Right => self
                .outputs
                .iter()
                .filter(|o| o.area.x > x)
                .min_by_key(|o| (o.area.x, o.id)),
        };
        next.map(|o| o.id)
    }

    fn focus_output(&mut self, side: Horizontal) {
        let Some(next) = self.focused_output.and_then(|f| self.output_beside(f, side)) else {
            return;
        };
        self.focused_output = Some(next);
        self.focus_workspace_of_output(Some(next));
    }

    /// Focuses an output; false if there is no such output.
    fn focus_output_id(&mut self, id: OutputId) -> bool {
        if !self.outputs.iter().any(|o| o.id == id) {
            return false;
        }
        if self.focused_output != Some(id) {
            self.focused_output = Some(id);
            self.focus_workspace_of_output(Some(id));
        }
        true
    }

    fn move_window_to_output(&mut self, side: Horizontal) {
        let Some(focus) = self.focus else {
            return;
        };
        let Some(from) = self.output_of(self.windows[&focus].workspace).map(|o| o.id) else {
            return;
        };
        let Some(to) = self.output_beside(from, side) else {
            return;
        };
        self.move_window_to_output_id(focus, to);
        self.set_focus(focus);
    }

    /// Moves a window to the shown workspace of an output, carrying its free
    /// geometry along.
    fn move_window_to_output_id(&mut self, id: WindowId, to: OutputId) {
        let Some(o) = self.outputs.iter().position(|o| o.id == to) else {
            return;
        };
        let to_ws = self.outputs[o].workspaces[self.outputs[o].active].id;
        if self.windows.get(&id).is_some_and(|w| w.workspace == to_ws) {
            return;
        }
        if self.grab.as_ref().is_some_and(|g| g.window == id) {
            self.cancel_grab();
        }
        self.move_window(id, to_ws, None, true);
    }

    /// Moves a window to another workspace (at a drop position, for a tiled
    /// one). With `carry`, its free geometry moves along by the offset
    /// between the two usable areas.
    fn move_window(&mut self, id: WindowId, to: WorkspaceId, at: Option<Insertion>, carry: bool) {
        let Some(from) = self.windows.get(&id).map(|w| w.workspace) else {
            return;
        };
        let (from_area, to_area) = (self.area_of(from), self.area_of(to));
        // Saved for its old workspace's return, which it no longer takes part in.
        self.saved_free.remove(&id);
        self.sticky_home.remove(&id);
        let mut tiled = false;
        if let Some(ws) = self.workspace_mut(from) {
            ws.forget(id);
            tiled = ws.layout.remove(id);
        }
        let Some(ws) = self.workspace_mut(to) else {
            return;
        };
        ws.windows.push(id);
        if tiled {
            match at {
                Some(at) => ws.layout.insert_at(id, at),
                None => ws.layout.insert(id),
            }
        }
        self.windows.get_mut(&id).expect("window exists").workspace = to;
        if carry && let (Some(a), Some(b)) = (from_area, to_area) {
            self.carry_free(&[id], a, b);
        }
        self.normalize_all();
    }

    /// Puts a window back where the previous window manager had it: the
    /// workspace with the index it had on its output, made again in the
    /// order of those indices (an index whose windows are all gone leaves
    /// no gap); the shown one is the one a shown window was on. Minimized
    /// again if it was. A window that comes without a place but was hidden
    /// is minimized, so it stays off the shown workspace and the switcher
    /// and the overview bring it back.
    fn restore(
        &mut self,
        id: WindowId,
        place: Option<(String, usize)>,
        name: Option<&str>,
        shown: bool,
        minimized: bool,
        saved: Option<&Saved>,
    ) {
        if !self.windows.contains_key(&id) {
            return;
        }
        self.restoring = true;
        // Whether its workspace was the shown one (`shows`) or was not
        // (`hides`): a newer tag says; the node's visibility only guesses
        // it (a window monocle hides, or a minimized one, is not shown on
        // the shown workspace), and says nothing for a minimized window.
        let (shows, hides) = match saved {
            Some(s) => (s.active, !s.active),
            None => (shown && !minimized, !shown && !minimized),
        };
        let placed = place.is_some();
        if let (Some((key, _)), Some(at)) = (&place, saved.and_then(|s| s.shown_empty)) {
            self.restored_show.entry(key.clone()).or_insert(at);
        }
        // Fixed workspaces: its workspace by number, on the output the tag
        // names (moved there if it lives elsewhere now).
        let number = saved
            .and_then(|s| s.number)
            .filter(|k| self.fixed > 0 && *k <= self.fixed);
        if let (Some(k), Some((key, _))) = (number, &place)
            && let Some(o) = self.outputs.iter().position(|o| &o.key == key)
        {
            self.restore_numbered(id, o, k, shows);
        } else if let Some((key, index)) = place
            && let Some(o) = self.outputs.iter().position(|o| o.key == key)
        {
            let to = match self.restored.get(&(key.clone(), index)).copied() {
                Some(ws) if self.locate(ws).is_some() => ws,
                _ => {
                    let output = &self.outputs[o];
                    let active = output.workspaces[output.active].id;
                    let taken = |id: WorkspaceId| self.restored.iter().any(|(k, w)| *w == id && k.0 == key);
                    // Fixed workspaces: a tag without a number (or with one
                    // past the count) was on an unnumbered workspace (an
                    // output's stand-in, or one whose number a lower count
                    // took), and is put on one again. Not on a numbered one
                    // this metator dealt its output as it came, nor on a
                    // named one (names are on numbered ones): a later tag
                    // with that number would carry the workspace, and the
                    // window with it, to the output it names.
                    let fixed = self.fixed > 0;
                    let active_numbered = fixed && output.workspaces[output.active].number().is_some();
                    // A named workspace is the one of that name, wherever
                    // the settings put it now.
                    let named = name.filter(|_| !fixed).and_then(|n| {
                        output
                            .workspaces
                            .iter()
                            .find(|w| w.name.as_deref() == Some(n) && !taken(w.id))
                            .map(|w| w.id)
                    });
                    let active_named = output.workspaces[output.active].name.is_some();
                    // One the settings made on another output as this
                    // metator started (theirs, or the first), while the
                    // previous one had it here: it comes here with its
                    // windows, as it was (a restart moves no workspace).
                    let elsewhere = if named.is_none() && !fixed {
                        name.and_then(|n| self.named_elsewhere(n, o, id))
                    } else {
                        None
                    };
                    let ws = if let Some(named) = named {
                        named
                    } else if elsewhere.is_none() && shows && !taken(active) && !active_named && !active_numbered {
                        active
                    } else {
                        // Before the first workspace made again for a
                        // greater index, else before the shown one while
                        // nothing is known of it (it is empty, and the
                        // windows shown there come later), else before the
                        // empty one at the end.
                        let made = match elsewhere {
                            Some(ws) => self.detach_workspace(ws).unwrap_or_else(|| self.new_workspace()),
                            None => self.new_workspace(),
                        };
                        let ws = made.id;
                        let restored = &self.restored;
                        let output = &mut self.outputs[o];
                        let last = output.workspaces.len().saturating_sub(1);
                        let shown = &output.workspaces[output.active];
                        let unknown = (shown.is_empty() || shown.windows == [id])
                            && shown.name.is_none()
                            && !restored.values().any(|r| *r == shown.id);
                        let at = output.workspaces[..last]
                            .iter()
                            .position(|w| restored.iter().any(|((k, i), r)| *r == w.id && *k == key && *i > index))
                            .unwrap_or(if unknown { output.active } else { last });
                        let active_id = output.workspaces[output.active].id;
                        output.workspaces.insert(at, made);
                        output.active = output.workspaces.iter().position(|w| w.id == active_id).unwrap_or(0);
                        ws
                    };
                    // The settings name it but made it nowhere (they put it
                    // on an output that is not there): it keeps its name
                    // where the previous metator had it.
                    let unmade = name.filter(|n| {
                        self.named.iter().any(|e| e.name == *n)
                            && !self
                                .outputs
                                .iter()
                                .flat_map(|x| x.workspaces.iter())
                                .chain(self.homeless.iter())
                                .any(|w| w.name.as_deref() == Some(n))
                    });
                    if let Some(n) = unmade
                        && let Some(w) = self.workspace_mut(ws)
                        && w.name.is_none()
                    {
                        w.name = Some(n.to_owned());
                        self.normalize_all();
                    }
                    self.restored.insert((key.clone(), index), ws);
                    ws
                }
            };
            // A shown window's workspace is the shown one, also when a
            // hidden window (minimized, or behind it in its layout) came
            // first and made it again.
            if shows
                && let Some(Place::Output(o, w)) = self.locate(to)
                && self.outputs[o].active != w
                && self.outputs[o]
                    .active_workspace()
                    .is_some_and(|a| !self.restored_shown.contains(&a.id))
            {
                self.outputs[o].active = w;
                self.normalize_all();
            }
            // A window that was not shown (and not minimized, which hides it
            // anywhere) was not on the shown workspace: a fresh output that
            // shows the one it belongs to (a named one, first) shows the
            // empty one at the end until a shown window says which.
            if shows {
                self.restored_shown.insert(to);
            }
            if hides
                && !self.restored_shown.contains(&to)
                && let Some(Place::Output(o, w)) = self.locate(to)
                && self.outputs[o].active == w
            {
                self.outputs[o].active = self.outputs[o].workspaces.len() - 1;
            }
            self.order_restored(o, &key);
            if self.windows[&id].workspace != to {
                self.move_window(id, to, None, false);
                // It joined the layout as its active window; the focused
                // one stays that (the view follows it).
                if let Some(f) = self
                    .focus
                    .filter(|f| self.windows.get(f).is_some_and(|w| w.workspace == to))
                    && let Some(ws) = self.workspace_mut(to)
                {
                    ws.layout.set_active(f);
                }
            }
        }
        // Hidden with a place: its workspace was not shown. Hidden without
        // one: nothing says where it belongs.
        if minimized || (!placed && !shown) {
            self.minimize(id);
        }
        if let Some(saved) = saved
            && placed
        {
            self.apply_saved(id, saved);
        }
        // Windows took focus as they opened on the shown workspace, which
        // may not be shown now: what is shown has it (until limen says
        // which window had it, `focused_window`).
        if self.focus.is_none_or(|f| !self.is_visible(f)) {
            self.focus = None;
            // Its focus history stays what the tags gave back, as below: a
            // window never focused there (kept from focus by a rule) is
            // not made the one its focus is on, which would make a
            // fullscreen one cover its output (I-R3).
            let shown = self
                .focused_output
                .and_then(|o| self.outputs.iter().find(|x| x.id == o))
                .and_then(|o| o.active_workspace())
                .filter(|ws| ws.windows.iter().any(|w| self.restored_full.contains(w)))
                .map(|ws| (ws.id, ws.history.clone(), ws.focus));
            self.focus_workspace_of_output(self.focused_output);
            if let Some((ws_id, history, focus)) = shown
                && let Some(ws) = self.workspace_mut(ws_id)
            {
                ws.history = history;
                ws.focus = focus;
            }
        } else if self.focus == Some(id) {
            // Shown, maybe on another output: that one is focused. Its
            // workspace's focus history stays the one the tags gave back
            // (`settle_restored`): this focus only says what is shown
            // until limen says which window had it, and the history says
            // which window the workspace's focus is on (a fullscreen
            // column covers its output only when that is it).
            let ws_id = self.windows[&id].workspace;
            let kept = saved
                .and(self.workspace(ws_id))
                .map(|ws| (ws.history.clone(), ws.focus));
            self.set_focus(id);
            if let Some((history, focus)) = kept
                && let Some(ws) = self.workspace_mut(ws_id)
            {
                ws.history = history;
                ws.focus = focus;
            }
        }
        if saved.is_some() {
            self.settle_active(id);
        }
    }

    /// Keeps the workspaces made again on an output in the order of the
    /// indices they had there, whichever window came first (the shown
    /// workspace is taken as it is, wherever it lies).
    fn order_restored(&mut self, o: usize, key: &str) {
        let restored = &self.restored;
        let index = |id: WorkspaceId| {
            restored
                .iter()
                .find(|((k, _), w)| k == key && **w == id)
                .map(|((_, i), _)| *i)
        };
        let output = &mut self.outputs[o];
        let active = output.workspaces.get(output.active).map(|w| w.id);
        let all = std::mem::take(&mut output.workspaces);
        let places: Vec<Option<usize>> = all.iter().map(|w| index(w.id)).collect();
        let (mut made, mut others): (Vec<Workspace>, Vec<Workspace>) =
            all.into_iter().partition(|w| index(w.id).is_some());
        made.sort_by_key(|w| index(w.id));
        let (mut made, mut others) = (made.drain(..), others.drain(..));
        output.workspaces = places
            .iter()
            .filter_map(|p| if p.is_some() { made.next() } else { others.next() })
            .collect();
        output.active = active
            .and_then(|id| output.workspaces.iter().position(|w| w.id == id))
            .unwrap_or(0);
    }

    // Helpers ----------------------------------------------------------------

    /// The modal dialog open for a window (the newest, on the same
    /// workspace, not minimized), if any. A window on every workspace of
    /// its output is on the shown one, a dialog of that kind on the
    /// window's (both are carried there with the next targets,
    /// [`Model::carry_sticky`]): what a command decides between its input
    /// and those targets is what holds after them. A window on all
    /// workspaces whose modal dialog is not (it stayed on the workspace it
    /// opened on) is focused itself where the dialog is not shown (I-F7).
    pub fn modal_dialog(&self, id: WindowId) -> Option<WindowId> {
        let window = self.windows.get(&id)?;
        let ws = match self.output_of(window.workspace) {
            Some(o) if window.sticky => o.active_workspace().map_or(window.workspace, |w| w.id),
            _ => window.workspace,
        };
        let output = self.output_of(ws).map(|o| o.id);
        let here = |d: &Window| {
            d.workspace == ws || (d.sticky && output.is_some() && self.output_of(d.workspace).map(|o| o.id) == output)
        };
        self.stack.iter().rev().copied().find(|w| {
            *w != id
                && self
                    .windows
                    .get(w)
                    .is_some_and(|d| d.info.modal && d.info.parent == Some(id) && here(d) && !d.minimized)
        })
    }

    fn set_focus(&mut self, id: WindowId) {
        self.focus_window(id, true);
    }

    /// Focuses a window the user chose (a key, the switcher, the overview,
    /// the dock, activation, a swipe): one that would hide it leaves
    /// fullscreen first (`reveal`). A click or the pointer can only reach
    /// a window that is seen.
    pub(super) fn choose(&mut self, id: WindowId) {
        self.reveal(id);
        self.set_focus(id);
    }

    /// Focuses a window; `raise` lifts a free one to the top (focus follows
    /// mouse does not).
    fn focus_window(&mut self, id: WindowId, raise: bool) {
        // A window with a modal dialog open hands focus to the dialog; the
        // window comes up with it.
        if let Some(dialog) = self.modal_dialog(id) {
            if raise && (!self.mode.tiled() || self.windows.get(&id).is_some_and(|w| w.floating)) {
                self.raise(id);
            }
            return self.focus_window(dialog, raise);
        }
        self.focus_exactly(id, raise);
    }

    /// Focuses this window, whatever dialog it has open.
    fn focus_exactly(&mut self, id: WindowId, raise: bool) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        // A window that places itself never takes focus (`placed`).
        if window.info.placed.is_some() {
            return;
        }
        window.urgent = false;
        // Focused again while it is the last one focused: no change of
        // order.
        if window.focused_at == 0 || window.focused_at != self.focus_count {
            self.focus_count += 1;
            window.focused_at = self.focus_count;
        }
        let (ws_id, floating) = (window.workspace, window.floating);
        self.focus = Some(id);
        self.kept_from_focus.remove(&id);
        if let Some(Place::Output(o, _)) = self.locate(ws_id) {
            self.focused_output = Some(self.outputs[o].id);
        }
        if let Some(ws) = self.workspace_mut(ws_id) {
            ws.focused(id);
            if !floating {
                ws.layout.set_active(id);
            }
        }
        if raise && (!self.mode.tiled() || floating) {
            self.raise(id);
        }
    }

    /// Focuses what the shown workspace of an output remembers, or clears
    /// focus if it has nothing.
    fn focus_workspace_of_output(&mut self, output: Option<OutputId>) {
        let Some(output) = output.and_then(|id| self.outputs.iter().find(|o| o.id == id)) else {
            return;
        };
        let Some(ws) = output.active_workspace() else {
            return;
        };
        let choice = ws
            .focus
            .filter(|w| ws.windows.contains(w))
            .or_else(|| ws.last_focused())
            .or_else(|| ws.layout.active())
            .or_else(|| {
                self.stack
                    .iter()
                    .rev()
                    .copied()
                    .find(|w| ws.windows.contains(w) && !self.windows[w].minimized && !self.is_placed(*w))
            });
        self.focus = None;
        if let Some(choice) = choice {
            self.set_focus(choice);
        }
    }

    /// The window that should have focus and has not (found in a soak run):
    /// nothing has focus while the focused output's shown workspace shows
    /// a window that can take it (not minimized, not hidden by its layout,
    /// not one a rule kept from taking focus when it opened). The one to
    /// focus is what that workspace remembers, as when it is shown again.
    /// `None` when all is well. Invariant I-F5; the connection checks it
    /// after every update and repairs it ([`Model::repair_focus`]).
    pub fn focus_lost(&self) -> Option<WindowId> {
        if self.focus.is_some() {
            return None;
        }
        let output = self
            .focused_output
            .and_then(|id| self.outputs.iter().find(|o| o.id == id))?;
        let ws = output.active_workspace()?;
        let can = |w: &WindowId| self.is_shown(*w) && !self.kept_from_focus.contains(w);
        let remembered = ws
            .focus
            .filter(|w| ws.windows.contains(w))
            .or_else(|| ws.last_focused())
            .or_else(|| ws.layout.active())
            .filter(can);
        let top = || {
            self.stack
                .iter()
                .rev()
                .copied()
                .find(|w| ws.windows.contains(w) && can(w))
        };
        remembered.or_else(top)
    }

    /// Focuses the window [`Model::focus_lost`] names, if any; returns it.
    pub fn repair_focus(&mut self) -> Option<WindowId> {
        let id = self.focus_lost()?;
        self.focus_window(id, false);
        Some(id)
    }

    fn raise(&mut self, id: WindowId) {
        if let Some(i) = self.stack.iter().position(|&w| w == id) {
            self.stack.remove(i);
            self.stack.push(id);
        }
    }

    fn uses_free(&self, window: &Window) -> bool {
        !self.mode.tiled() || window.floating
    }

    fn is_visible(&self, id: WindowId) -> bool {
        let Some(window) = self.windows.get(&id) else {
            return false;
        };
        if window.minimized {
            return false;
        }
        matches!(self.locate(window.workspace), Some(Place::Output(o, w)) if self.outputs[o].active == w)
    }

    /// Whether a window is on all workspaces of an output and not
    /// minimized: on its output's shown workspace, or carried there with the
    /// next targets ([`Model::carry_sticky`]).
    fn is_carried(&self, id: WindowId) -> bool {
        self.windows
            .get(&id)
            .is_some_and(|w| w.sticky && !w.minimized && matches!(self.locate(w.workspace), Some(Place::Output(..))))
    }

    /// The focused output's strip of columns as a swipe moves it: `None`
    /// outside scrolling mode and without tiled windows.
    pub fn strip_view(&self) -> Option<StripView> {
        let o = self.focused_output_index()?;
        let output = &self.outputs[o];
        let ws = output.workspaces.get(output.active)?;
        if self.mode != Mode::Scrolling || ws.layout.name() != Kind::Columns.name() {
            return None;
        }
        let (min, max) = ws.layout.scroll_range(output.area.to_rect())?;
        (min.is_finite() && max.is_finite() && ws.scroll.is_finite()).then_some(StripView {
            workspace: ws.id,
            scroll: ws.scroll,
            min,
            max: max.max(min),
            width: f64::from(output.area.w),
        })
    }

    fn focused_output_index(&self) -> Option<usize> {
        self.focused_output
            .and_then(|f| self.outputs.iter().position(|o| o.id == f))
            .or_else(|| (!self.outputs.is_empty()).then_some(0))
    }

    fn area_of(&self, ws: WorkspaceId) -> Option<IRect> {
        match self.locate(ws)? {
            Place::Output(o, _) => Some(self.outputs[o].area),
            Place::Homeless(_) => None,
        }
    }

    /// The output under a point, or else the nearest one.
    fn output_at(&self, at: PointF) -> Option<usize> {
        if let Some(o) = self.outputs.iter().position(|o| o.geometry.contains(at)) {
            return Some(o);
        }
        let distance = |r: IRect| {
            let dx = (f64::from(r.x) - at.x).max(at.x - f64::from(r.right())).max(0.0);
            let dy = (f64::from(r.y) - at.y).max(at.y - f64::from(r.bottom())).max(0.0);
            dx * dx + dy * dy
        };
        (0..self.outputs.len()).min_by(|&a, &b| {
            distance(self.outputs[a].geometry)
                .partial_cmp(&distance(self.outputs[b].geometry))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    }

    /// Top-left corners of the free windows on a workspace, except one.
    fn free_origins(&self, ws: WorkspaceId, except: WindowId) -> Vec<Point> {
        self.workspace(ws)
            .map(|ws| {
                ws.windows
                    .iter()
                    .filter(|&&w| w != except)
                    .filter_map(|w| {
                        let window = &self.windows[w];
                        self.uses_free(window).then_some(window.free?.origin())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Runs every layout and stores the slots.
    fn arrange(&mut self) {
        // What a layout may want to know first (scripted layouts).
        let (focus, scripts) = (self.focus, self.scripts.as_ref());
        let (windows, rules) = (&self.windows, &self.rules);
        let facts = |id: WindowId| {
            windows.get(&id).map(|w| layout::WindowFacts {
                identifier: w.info.identifier.clone(),
                app_id: w.info.app_id.clone(),
                title: w.info.title.clone(),
                min: w.info.hints().0,
                max: w.info.hints().1,
                fixed: w.info.fixed_size().is_some(),
                focused: focus == Some(id),
                urgent: w.urgent,
                secret: crate::rules::is_secret(rules, &w.info),
            })
        };
        let env = layout::Env { facts: &facts, scripts };
        for ws in self.outputs.iter_mut().flat_map(|o| o.workspaces.iter_mut()) {
            ws.layout.prepare(&env);
        }

        let windows = &mut self.windows;
        let gap = self.params.gap;
        for output in &mut self.outputs {
            let area = output.area.to_rect();
            // Tiles go on the output's grid of whole physical pixels.
            let grid = crate::grid::PixelGrid::new(output.geometry.origin(), output.scale);
            let usable = output.area;
            // Size hints as they count on this output (I-G9).
            let within = Some(output.area);
            for ws in &mut output.workspaces {
                // A fullscreen window's column takes the strip's whole
                // width too: the view rests on it alone, and the next column
                // is a screen away (niri's fullscreen column).
                let columns = ws.layout.name() == Kind::Columns.name();
                let maximized: Vec<WindowId> = ws
                    .windows
                    .iter()
                    .copied()
                    .filter(|w| windows.get(w).is_some_and(|w| w.maximized || columns && w.fullscreen))
                    .collect();
                ws.layout.set_maximized(&maximized);
                {
                    let windows = &*windows;
                    ws.layout.set_limits(&|id| {
                        windows.get(&id).map_or(layout::Limits::NONE, |w| {
                            let (min, max) = w.info.hints_within(within);
                            layout::Limits::from_hints(min, max)
                        })
                    });
                }
                let arrangement = ws.layout.arrange(area, ws.scroll);
                ws.scroll = arrangement.scroll;
                // A full-width column gives the strip back only while the
                // strip is where it put it (`ScrollBack::at`).
                let at = arrangement.scroll;
                ws.scroll_before_max.retain(|_, back| *back.at.get_or_insert(at) == at);
                ws.hidden = arrangement.hidden;
                ws.raised = arrangement.raised;
                // A maximized or fullscreen column's neighbours touch it.
                let strip_whole = columns && arrangement.tiles.iter().any(|t| maximized.contains(&t.window));
                // Each axis goes on the grid for every tile or for none.
                let fits = |axis: fn(&crate::geom::Rect) -> f64, min: fn(Size) -> i32| {
                    arrangement.tiles.iter().all(|t| {
                        let hint = windows.get(&t.window).map_or(0, |w| min(w.info.hints_within(within).0));
                        grid.fits(axis(&t.rect), hint)
                    })
                };
                let axes = (fits(|r| r.w, |s| s.w), fits(|r| r.h, |s| s.h));
                for tile in arrangement.tiles {
                    if let Some(window) = windows.get_mut(&tile.window) {
                        let (min, _) = window.info.hints_within(within);
                        // A maximized window fills the area exactly, as
                        // limen gives it (its edges may be off the grid);
                        // in scrolling columns its neighbours touch it, so
                        // the whole strip is rounded as before then.
                        let grid = if maximized.contains(&tile.window) || strip_whole {
                            crate::grid::PixelGrid::WHOLE
                        } else {
                            grid
                        };
                        window.slot = Some(at_least_a_pixel(keep_minimum(tile.rect, min, grid, gap, usable, axes)));
                    }
                }
            }
        }
    }

    /// The scroll a strip gives back is kept only for windows that are
    /// still maximized or fullscreen: one that stopped being so some other
    /// way than `set_maximized` or `set_fullscreen` (grabbed, snapped, sent
    /// to the scratchpad) gives nothing back later.
    fn forget_scrolls_before_max(&mut self) {
        let windows = &self.windows;
        for ws in self
            .outputs
            .iter_mut()
            .flat_map(|o| o.workspaces.iter_mut())
            .chain(self.homeless.iter_mut())
        {
            ws.scroll_before_max
                .retain(|w, _| windows.get(w).is_some_and(|w| w.maximized || w.fullscreen));
        }
    }

    /// Gives a cascade place to free windows that have none yet (new windows
    /// in stacking mode, windows of workspaces that just found an output).
    fn place_free_windows(&mut self) {
        let mode = self.mode;
        for output in &self.outputs {
            for ws in &output.workspaces {
                let mut occupied: Vec<Point> = ws
                    .windows
                    .iter()
                    .filter_map(|w| self.windows[w].free.map(|r| r.origin()))
                    .collect();
                for id in &ws.windows {
                    let window = self.windows.get_mut(id).expect("workspace window exists");
                    if (!mode.tiled() || window.floating) && window.free.is_none() {
                        // The size the window chose, if it has committed one;
                        // a column-sized window would leave no room to
                        // cascade.
                        let size = window.size.unwrap_or_else(|| {
                            window
                                .info
                                .clamp_within(place::fallback_size(output.area), Some(output.area))
                        });
                        let free = place::cascade(output.area, size, &occupied);
                        occupied.push(free.origin());
                        window.free = Some(free);
                    }
                }
            }
        }
    }

    fn new_workspace(&mut self) -> Workspace {
        let id = WorkspaceId(self.next_workspace);
        self.next_workspace += 1;
        Workspace::new(id, layout::make(self.new_layout(), &self.params))
    }

    /// The layout a new workspace gets: scrolling columns, or the default
    /// tiling layout.
    fn new_layout(&self) -> Kind {
        match self.arrangement {
            Mode::Tiling => self.default_layout,
            _ => Kind::Columns,
        }
    }

    fn normalize_all(&mut self) {
        if self.fixed > 0 {
            for output in &mut self.outputs {
                output.normalize_fixed();
            }
            self.fix_workspaces();
            return;
        }
        let mut next = self.next_workspace;
        let params = self.params;
        let kind = self.new_layout();
        for output in &mut self.outputs {
            output.normalize(|| {
                let id = WorkspaceId(next);
                next += 1;
                Workspace::new(id, layout::make(kind, &params))
            });
        }
        self.next_workspace = next;
    }

    fn locate(&self, id: WorkspaceId) -> Option<Place> {
        for (o, output) in self.outputs.iter().enumerate() {
            if let Some(w) = output.workspaces.iter().position(|w| w.id == id) {
                return Some(Place::Output(o, w));
            }
        }
        self.homeless.iter().position(|w| w.id == id).map(Place::Homeless)
    }

    fn workspace_mut(&mut self, id: WorkspaceId) -> Option<&mut Workspace> {
        match self.locate(id)? {
            Place::Output(o, w) => Some(&mut self.outputs[o].workspaces[w]),
            Place::Homeless(h) => Some(&mut self.homeless[h]),
        }
    }

    fn workspaces_mut(&mut self) -> impl Iterator<Item = &mut Workspace> {
        self.outputs
            .iter_mut()
            .flat_map(|o| o.workspaces.iter_mut())
            .chain(self.homeless.iter_mut())
    }
}

/// A workspace's windows in the order a mode switch considers them: the
/// tiled layout's order, then the others.
fn ordered(ws: &Workspace) -> Vec<WindowId> {
    let mut order = ws.layout.windows();
    let rest: Vec<WindowId> = ws.windows.iter().filter(|w| !order.contains(w)).copied().collect();
    order.extend(rest);
    order
}

/// A target of some size (I-G9): a window proposed 0 in a dimension is told
/// to choose its own size there, which is right only for a floating window
/// that has not committed its first size yet (it is centred once it has).
/// Anything else of no size (a free geometry of no size whose window was
/// tiled meanwhile, an output of no size, a slot collapsed on a tiny
/// output) takes the size the window committed there, else the size a new
/// free window gets, and at least a pixel.
///
/// "Not committed yet" is what the window's tag says too (`Saved::centre`):
/// a window still to be centred that has committed a real size (one it
/// committed while there was no output to centre it on, `Model::centre`)
/// is sized as a restarted metator sizes it, which learns it as not to be
/// centred.
fn sized(rect: IRect, window: &Window, area: Option<IRect>) -> IRect {
    let committed_real = window.size.is_some_and(|s| s.w > window::TINY && s.h > window::TINY);
    let unchosen = window.centre_on_commit && !committed_real;
    if (rect.w >= 1 && rect.h >= 1) || (unchosen && rect.w == 0 && rect.h == 0) {
        return rect;
    }
    let fallback = area.map(place::fallback_size).unwrap_or_default();
    let committed = window.chosen.unwrap_or_default();
    let pick = |now: i32, committed: i32, fallback: i32| {
        if now >= 1 {
            now
        } else if committed > window::TINY {
            committed
        } else {
            fallback.max(1)
        }
    };
    IRect::new(
        rect.x,
        rect.y,
        pick(rect.w, committed.w, fallback.w),
        pick(rect.h, committed.h, fallback.h),
    )
}

/// A tile on its output's grid of whole physical pixels (edge by edge, so
/// neighbours lie the same snapped gap apart, `crate::grid`; at integer
/// scales simply rounded), but never below a minimum it reached unsnapped:
/// on an axis that is not on the grid for its layout (`axes`, see
/// `PixelGrid::fits`: a tile near its window's minimum, a tile of a few
/// steps) it is rounded as at an integer scale; and a tile of exactly a
/// window's minimum width at a position halfway between two pixels (a
/// column scrolled off to the left) would lose a pixel to the rounding.
fn keep_minimum(
    tile: crate::geom::Rect,
    min: Size,
    grid: crate::grid::PixelGrid,
    gap: f64,
    area: IRect,
    axes: (bool, bool),
) -> IRect {
    let mut r = grid.snap_tile(tile, gap, area);
    let rounded = tile.round();
    if !axes.0 {
        (r.x, r.w) = (rounded.x, rounded.w);
    }
    if !axes.1 {
        (r.y, r.h) = (rounded.y, rounded.h);
    }
    if min.w > 0 && r.w < min.w && tile.w >= f64::from(min.w) - 1e-6 {
        r.w = min.w;
    }
    if min.h > 0 && r.h < min.h && tile.h >= f64::from(min.h) - 1e-6 {
        r.h = min.h;
    }
    r
}

/// A slot of at least a pixel each way: a layout on an output too small for
/// its windows and gaps (twelve windows in a spiral on 320 × 200) collapses
/// tiles to nothing, and a window proposed 0 there would be told to choose
/// its own size, which is not tiling it.
fn at_least_a_pixel(r: IRect) -> IRect {
    IRect::new(r.x, r.y, r.w.max(1), r.h.max(1))
}

/// What a tiled window shows of its slot: its own size (where smaller),
/// centred as [`centred_in_slot`] puts it. Where a window leaving the tiled
/// layout stays, so it does not jump to its slot's corner.
pub fn shown_in_slot(slot: IRect, size: Option<Size>) -> IRect {
    let at = centred_in_slot(slot, size);
    match size {
        Some(size) if size.w > 0 && size.h > 0 => IRect::new(at.x, at.y, size.w.min(slot.w), size.h.min(slot.h)),
        _ => at,
    }
}

/// The size a tiled window is proposed: its slot's, but never more than its
/// maximum size (as metator takes hints, on its output: I-G9). A slot larger
/// than that (a list layout's cell, a column a wider window holds open, a
/// window alone in a tall column) keeps the window in its middle rather
/// than letterboxing a box the window cannot fill. A slot smaller than the
/// window's minimum is proposed as it is: the window keeps its minimum and
/// is clipped (I-G2); nothing more is asked, nothing is fed back.
pub fn tiled_size(slot: IRect, window: &Window, area: Option<IRect>) -> Size {
    let (_, max) = window.info.hints_within(area);
    let cap = |v: i32, max: i32| if max > 0 { v.min(max) } else { v };
    Size::new(cap(slot.w, max.w), cap(slot.h, max.h))
}

/// Where a tiled window goes in its slot: a window that keeps a smaller
/// size than the slot's (a dialog that ignores the size it is proposed, a
/// terminal that rounds to its cells) is centred in it, in each dimension
/// where it is smaller; otherwise it is at the slot's corner. The slot's
/// size stays what the window is proposed.
pub fn centred_in_slot(slot: IRect, size: Option<Size>) -> IRect {
    let Some(size) = size else {
        return slot;
    };
    let mut at = slot;
    if size.w > 0 && size.w < slot.w {
        at.x += (slot.w - size.w) / 2;
    }
    if size.h > 0 && size.h < slot.h {
        at.y += (slot.h - size.h) / 2;
    }
    at
}
