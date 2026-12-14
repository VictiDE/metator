//! Random input sequences over the whole model alphabet.
//!
//! A sequence is a list of [`Step`]s. Steps name windows and outputs by
//! small indices (the n-th live window, output slot k), not by ids: the
//! harness resolves them against the state it has reached, so a shrunk
//! sequence (steps taken out) still means something.

use metator::geom::{PointF, Size};
use metator::layout::{Centre, Direction, Horizontal, Kind, LayoutParams, Message, Orientation, Presets};
use metator::model::{
    Activation, Command, FocusPolicy, Mode, NamedWorkspace, OutputId, OutputSide, PointerAction, Vertical, WindowId,
    WorkspaceId,
};
use metator::rules::{Pattern, Position, Rule};
use metator::stack::interact::Edges;
use metator::stack::snap::{SnapSettings, Zone};
use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;

/// How many output slots the generator plays with.
pub const SLOTS: usize = 3;
/// Connector names and monitor identities the outputs take.
pub const KEYS: [&str; 4] = ["DP-1", "HDMI-A-1", "DP-2", "eDP-1"];
pub const IDENTITIES: [&str; 3] = ["Dell U2720Q 1A2B", "LG 27GL 9X8Y", "BOE 0x0bca 0"];
pub const APPS: [&str; 4] = ["foot", "firefox", "org.gnome.Calculator", "zenity"];
pub const TITLES: [&str; 3] = ["Terminal", "Preferences", "Mozilla Firefox"];

/// A point on an output slot, as fractions of its geometry (the harness
/// falls back to the first output present).
#[derive(Debug, Clone, Copy)]
pub struct At {
    pub slot: usize,
    pub fx: f64,
    pub fy: f64,
}

#[derive(Debug, Clone)]
pub struct OpenSpec {
    /// A dialog of the n-th live window.
    pub parent: Option<usize>,
    pub modal: bool,
    pub app: Option<usize>,
    pub title: Option<usize>,
    pub min: Size,
    pub max: Size,
    /// The size it commits at once, if it does.
    pub commit: Option<Size>,
    /// Opened without anything known about it (`WindowAdded`).
    pub bare: bool,
}

#[derive(Debug, Clone)]
pub enum InfoSpec {
    Title(Option<usize>),
    Hints(Size, Size),
    /// The parent changes (to the n-th live window, maybe a loop).
    Parent(Option<usize>),
    Modal(bool),
}

#[derive(Debug, Clone, Copy)]
pub enum Req {
    Move(u64),
    Resize(u64, u32),
    Maximize,
    Unmaximize,
    Fullscreen(Option<usize>),
    ExitFullscreen,
    Minimize,
}

#[derive(Debug, Clone, Copy)]
pub enum Ptr {
    Move(At),
    Binding(u64, PointerAction),
    BindingReleased(u64),
    OpStarted(u64, At),
    /// The pointer goes to this point: the motion is measured from where
    /// the grab started.
    OpMotion(u64, At),
    OpReleased(u64, f64),
    DirectStarted(usize, f64, f64),
    FrameGrab(usize, u64, Option<u32>),
}

/// How a whole drag ends.
#[derive(Debug, Clone, Copy)]
pub enum DragEnd {
    Release,
    /// The binding's button comes up (an operation that saw no release).
    BindingUp,
    /// Something ends the grab early.
    Cancel(Cancel),
    /// The drag is left running.
    Open,
}

#[derive(Debug, Clone, Copy)]
pub enum Cancel {
    Mode,
    Floating,
    Fullscreen,
    Minimize,
    Close,
    OutputGone,
    Workspace,
}

#[derive(Debug, Clone)]
pub struct DragSpec {
    pub window: usize,
    pub action: PointerAction,
    /// Where on the window it is grabbed (fractions of its rectangle).
    pub grab: (f64, f64),
    /// Through the window's own request instead of a binding.
    pub request: bool,
    pub path: Vec<At>,
    pub end: DragEnd,
}

/// An output's geometry as limen gives it: a mode in pixels, a scale and a
/// transform make its logical size (`limen::output::logical_size_of`: the
/// mode divided by the scale, rounded, turned by the transform), which is
/// all the model sees; the scale and the transform matter to the clients
/// (`Scaled`) and to the pixel checks.
#[derive(Debug, Clone, Copy)]
pub struct GeomSpec {
    pub x: i32,
    pub y: i32,
    /// The logical size.
    pub w: i32,
    pub h: i32,
    /// A bar's exclusive zone at the top (positive) or the bottom.
    pub bar: i32,
    /// The mode in pixels (before the transform).
    pub mode: (i32, i32),
    pub scale: f64,
    /// `wl_output.transform`: 0 normal, 1 90°, 2 180°, 3 270°, 4..7 the
    /// same flipped.
    pub transform: u8,
    /// Placed at the right edge of this slot's output, when it is there
    /// (limen places outputs without a position side by side).
    pub beside: Option<usize>,
}

impl GeomSpec {
    /// A logical geometry at scale 1.
    pub fn plain(x: i32, y: i32, w: i32, h: i32, bar: i32) -> GeomSpec {
        GeomSpec {
            x,
            y,
            w,
            h,
            bar,
            mode: (w, h),
            scale: 1.0,
            transform: 0,
            beside: None,
        }
    }

    /// A mode at a scale and transform, at `(x, y)`.
    pub fn moded(x: i32, y: i32, mode: (i32, i32), scale: f64, transform: u8, bar: i32) -> GeomSpec {
        let (w, h) = logical_size(mode, scale, transform);
        GeomSpec {
            x,
            y,
            w,
            h,
            bar,
            mode,
            scale,
            transform,
            beside: None,
        }
    }

    /// The same mode at another scale or transform (the origin stays).
    pub fn rescaled(self, scale: f64, transform: u8) -> GeomSpec {
        GeomSpec {
            beside: None,
            ..GeomSpec::moded(self.x, self.y, self.mode, scale, transform, self.bar)
        }
    }
}

/// limen's logical size of a mode (`limen::output::logical_size_of`).
pub fn logical_size(mode: (i32, i32), scale: f64, transform: u8) -> (i32, i32) {
    let w = (f64::from(mode.0) / scale).round() as i32;
    let h = (f64::from(mode.1) / scale).round() as i32;
    if transform % 2 == 1 { (h, w) } else { (w, h) }
}

/// The scales limen offers (`limen.toml` `[[output]] scale`), the
/// fractional ones included: limen keeps them multiples of 1/120 (4/3 is
/// 160/120, 1.1 is 132/120, a grid of 10 logical pixels).
pub const SCALES: [f64; 7] = [1.0, 1.1, 1.25, 4.0 / 3.0, 1.5, 1.75, 2.0];

/// A scale as limen says it to the window manager: in 120ths.
pub fn scale120(scale: f64) -> u32 {
    (scale * 120.0).round() as u32
}

#[derive(Debug, Clone, Copy)]
pub enum Out {
    Add {
        slot: usize,
        geom: GeomSpec,
        key: usize,
        identity: Option<usize>,
    },
    Remove(usize),
    /// Unplugged and plugged in again before the next update: limen tells
    /// the new output before the old one's removal, in one update.
    Replug(usize),
    Resize(usize, GeomSpec),
    Bar(usize, i32),
    Rekey(usize, usize),
    Identity(usize, Option<usize>),
    /// The same mode at another scale and transform (`wlr-randr --scale`,
    /// a rotated tablet): the logical size changes, the origin stays.
    Rescale(usize, f64, u8),
    /// Another mode at the same scale and transform.
    Remode(usize, (i32, i32)),
    /// The primary output is this one (or none is).
    Primary(Option<usize>),
}

/// How a client answers a proposed size on an output of a fractional or
/// mixed scale (what the soak runs found was all there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scaled {
    /// Draws `floor(w × scale)` pixels and says `floor(pixels / scale)`
    /// logical: a pixel less than proposed, unless the size lands on the
    /// pixel grid.
    Floor,
    /// The same rounding up: a pixel more.
    Ceil,
    /// An X11 window through xwayland-satellite on outputs of mixed scales:
    /// satellite gives X clients the smallest scale, and the window comes
    /// back larger by its output's scale over that (found in a soak run).
    X11,
}

impl Scaled {
    /// What it commits when proposed `p` on an output at `scale`, the
    /// smallest scale of all outputs being `least`.
    pub fn answer(self, p: Size, scale: f64, least: f64) -> Size {
        let one = |v: i32| -> i32 {
            let v = f64::from(v);
            match self {
                Scaled::Floor => ((v * scale).floor() / scale).floor() as i32,
                Scaled::Ceil => ((v * scale).ceil() / scale).ceil() as i32,
                Scaled::X11 => (v * scale / least).round().min(f64::from(i32::MAX / 4)) as i32,
            }
        };
        Size::new(one(p.w), one(p.h))
    }
}

/// A touchpad swipe's events as limen sends them to metator's gesture
/// bindings (`limen_gesture_binding_v1`), each on its own, so they fall
/// between any other steps.
#[derive(Debug, Clone, Copy)]
pub enum Swipe {
    /// Three fingers (the strip, workspaces) or four (the overview).
    Begin(u32),
    /// The fingers' total motion since the begin.
    Update(f64, f64),
    End {
        cancelled: bool,
        vx: f64,
        vy: f64,
    },
}

/// How a whole gesture ends.
#[derive(Debug, Clone, Copy)]
pub enum SwipeEnd {
    Release(f64, f64),
    Cancel,
    /// It never ends (the fingers are still down when the sequence ends,
    /// or another gesture begins over it).
    Never,
}

/// A whole gesture: a begin, the fingers' path (an update after each),
/// the end.
#[derive(Debug, Clone)]
pub struct GestureSpec {
    pub fingers: u32,
    pub path: Vec<(f64, f64)>,
    pub end: SwipeEnd,
}

#[derive(Debug, Clone, Copy)]
pub enum Att {
    Activation,
    Urgent(bool),
    Bell,
}

#[derive(Debug, Clone)]
pub enum Cfg {
    Params(LayoutParams),
    Rules(Vec<Rule>),
    Focus(FocusPolicy),
    Layouts(Kind, Vec<Kind>),
    Snap(SnapSettings),
    Named(Vec<NamedWorkspace>),
    Remember(bool),
    /// `[fixed_workspaces] count` (0: dynamic).
    Fixed(usize),
}

#[derive(Debug, Clone)]
pub enum Step {
    Open(OpenSpec),
    Close(usize),
    Commit(usize, Size),
    Info(usize, InfoSpec),
    Click(usize),
    Request(usize, Req),
    /// Window and output ids in a command are indices (the n-th live
    /// window, output slot n), resolved by the harness.
    Command(Command),
    Pointer(Ptr),
    Drag(DragSpec),
    Output(Out),
    Attention(usize, Att),
    Config(Cfg),
    /// metator starts again and learns what limen tells it.
    Restart,
    /// The n-th live window's client answers what it was proposed last the
    /// way clients do on its output's scale.
    Answer(usize, Scaled),
    /// One event of a touchpad gesture.
    Swipe(Swipe),
    /// A whole gesture.
    Gesture(GestureSpec),
}

pub fn direction() -> impl Strategy<Value = Direction> {
    prop_oneof![
        Just(Direction::Left),
        Just(Direction::Right),
        Just(Direction::Up),
        Just(Direction::Down)
    ]
}

pub fn horizontal() -> impl Strategy<Value = Horizontal> {
    prop_oneof![Just(Horizontal::Left), Just(Horizontal::Right)]
}

pub fn vertical() -> impl Strategy<Value = Vertical> {
    prop_oneof![Just(Vertical::Up), Just(Vertical::Down)]
}

/// Any built-in layout: `set-layout` with a tiling one switches to tiling
/// mode, with scrolling columns to scrolling mode.
pub fn kind() -> impl Strategy<Value = Kind> {
    prop::sample::select(Kind::ALL.to_vec())
}

/// Any of the three modes.
pub fn mode() -> impl Strategy<Value = Mode> {
    prop::sample::select(Mode::ALL.to_vec())
}

pub fn zone() -> impl Strategy<Value = Zone> {
    prop::sample::select(vec![
        Zone::Left,
        Zone::Right,
        Zone::TopLeft,
        Zone::TopRight,
        Zone::BottomLeft,
        Zone::BottomRight,
        Zone::Maximize,
    ])
}

fn fraction() -> impl Strategy<Value = f64> {
    prop_oneof![
        3 => 0.0..=1.0f64,
        1 => Just(0.0),
        1 => Just(1.0),
        1 => Just(0.999),
    ]
}

pub fn at() -> impl Strategy<Value = At> {
    (0..SLOTS, fraction(), fraction()).prop_map(|(slot, fx, fy)| At { slot, fx, fy })
}

pub fn message() -> impl Strategy<Value = Message> {
    prop_oneof![
        horizontal().prop_map(Message::MoveColumn),
        horizontal().prop_map(Message::ConsumeIntoColumn),
        Just(Message::ExpelFromColumn),
        prop_oneof![Just(0.1), Just(-0.1), -1.5..1.5f64].prop_map(Message::ResizeColumn),
        prop_oneof![0.0..1.5f64, Just(0.1), Just(1.0)].prop_map(Message::SetColumnWidth),
        (-0.5..1.5f64).prop_map(Message::SetWindowHeight),
        direction().prop_map(Message::Swap),
        prop_oneof![Just(1), Just(-1), -70..70i32].prop_map(Message::MasterCount),
        Just(Message::Rotate),
        any::<bool>().prop_map(Message::CyclePresetWidth),
        any::<bool>().prop_map(Message::CyclePresetHeight),
        Just(Message::ToggleTabbed),
        Just(Message::CentreColumn),
        prop_oneof![Just(0), Just(usize::MAX), 0..8usize].prop_map(Message::MoveColumnTo),
        horizontal().prop_map(Message::ConsumeOrExpel),
        Just(Message::CentreVisible),
        Just(Message::ExpandColumn),
        Just(Message::ResetWindowHeight),
    ]
}

fn output_side() -> impl Strategy<Value = OutputSide> {
    prop_oneof![
        Just(OutputSide::Left),
        Just(OutputSide::Right),
        Just(OutputSide::Up),
        Just(OutputSide::Down),
        Just(OutputSide::Next),
        Just(OutputSide::Previous),
    ]
}

/// The strip's, the outputs' and the floating windows' commands (niri's
/// verbs), and a swipe across the strip that ends with a speed.
pub fn strip_command() -> impl Strategy<Value = Command> {
    prop_oneof![
        any::<bool>().prop_map(Command::FocusColumnEnd),
        (0..6usize).prop_map(Command::FocusColumn),
        horizontal().prop_map(Command::FocusWrap),
        direction().prop_map(Command::FocusOrOutput),
        vertical().prop_map(Command::FocusOrWorkspace),
        (direction(), direction()).prop_map(|(a, b)| Command::FocusEither(a, b)),
        vertical().prop_map(Command::FocusRound),
        any::<bool>().prop_map(Command::FocusColumnEdge),
        Just(Command::FocusFloating),
        Just(Command::FocusTiling),
        Just(Command::SwitchFocusFloatingTiling),
        Just(Command::FocusWindowPrevious),
        any::<bool>().prop_map(Command::SetFloating),
        vertical().prop_map(Command::MoveWindowOrToWorkspace),
        horizontal().prop_map(Command::MoveColumnOrToOutput),
        output_side().prop_map(Command::FocusOutputTo),
        output_side().prop_map(Command::MoveWindowToOutputTo),
        output_side().prop_map(Command::MoveColumnToOutputTo),
        output_side().prop_map(Command::MoveWorkspaceToOutputTo),
        (0..SLOTS).prop_map(|o| Command::MoveWindowToOutputId(OutputId(o as u64))),
        (0..SLOTS).prop_map(|o| Command::MoveColumnToOutputId(OutputId(o as u64))),
        (0..SLOTS).prop_map(|o| Command::MoveWorkspaceToOutputId(OutputId(o as u64))),
        vertical().prop_map(Command::MoveWorkspace),
        (0..6usize).prop_map(Command::MoveWorkspaceToIndex),
        (option::of(0..SLOTS), 0..6usize, any::<bool>()).prop_map(|(o, workspace, column)| {
            Command::MoveToWorkspace {
                output: o.map(|o| OutputId(o as u64)),
                workspace,
                column,
            }
        }),
        (-1.5..1.5f64).prop_map(Command::ResizeWindowHeight),
        (-3000.0..3000.0f64, -6000.0..6000.0f64)
            .prop_map(|(moved, projected)| Command::FlickStrip { moved, projected }),
    ]
}

/// A command with indices for window and output ids.
pub fn command() -> impl Strategy<Value = Command> {
    let index = 0..16usize;
    prop_oneof![
        1 => Just(Command::CloseWindow),
        6 => direction().prop_map(Command::Focus),
        3 => horizontal().prop_map(Command::MoveColumn),
        3 => Just(Command::ToggleMode),
        2 => mode().prop_map(Command::SetMode),
        3 => Just(Command::ToggleFloating),
        2 => vertical().prop_map(Command::SwitchWorkspace),
        2 => vertical().prop_map(Command::MoveWindowToWorkspace),
        2 => horizontal().prop_map(Command::FocusOutput),
        2 => horizontal().prop_map(Command::MoveWindowToOutput),
        2 => (0..7usize).prop_map(Command::FocusWorkspace),
        1 => (0..SLOTS, 0..6usize).prop_map(|(o, workspace)| Command::FocusWorkspaceOn {
            output: OutputId(o as u64),
            workspace,
        }),
        1 => (0..SLOTS).prop_map(|o| Command::FocusOutputId(OutputId(o as u64))),
        3 => Just(Command::ToggleMaximize),
        3 => Just(Command::ToggleFullscreen),
        2 => index.clone().prop_map(|i| Command::FocusWindow(WindowId(i as u64))),
        1 => index.clone().prop_map(|i| Command::CloseWindowId(WindowId(i as u64))),
        6 => message().prop_map(Command::Layout),
        2 => kind().prop_map(Command::SetLayout),
        2 => any::<bool>().prop_map(Command::CycleLayout),
        3 => direction().prop_map(Command::Snap),
        1 => horizontal().prop_map(Command::MoveWorkspaceToOutput),
        1 => Just(Command::FocusWorkspacePrevious),
        1 => (index.clone(), 0..5usize).prop_map(|(i, workspace)| Command::MoveWindowTo {
            window: WindowId(i as u64),
            workspace,
        }),
        2 => Just(Command::MoveToScratchpad),
        2 => Just(Command::ToggleScratchpad),
        2 => Just(Command::ToggleOnTop),
        2 => Just(Command::ToggleSticky),
        1 => vertical().prop_map(Command::MoveColumnToWorkspace),
        1 => horizontal().prop_map(Command::MoveColumnToOutput),
        2 => (-3000.0..3000.0f64).prop_map(Command::ScrollStrip),
        6 => strip_command(),
        // By id: a bar's activate and assign, the socket's move of a
        // window by id, a taskbar's maximize and fullscreen (indices the
        // harness resolves).
        1 => (0..12u64).prop_map(|i| Command::FocusWorkspaceId(WorkspaceId(i))),
        1 => (0..12u64, 0..SLOTS).prop_map(|(i, o)| Command::MoveWorkspaceIdToOutput(WorkspaceId(i), OutputId(o as u64))),
        2 => (index.clone(), 0..12u64, any::<bool>()).prop_map(|(i, ws, follow)| Command::MoveWindowToWorkspaceId {
            window: WindowId(i as u64),
            workspace: WorkspaceId(ws),
            follow,
        }),
        1 => (index.clone(), any::<bool>()).prop_map(|(i, on)| Command::SetMaximizedId(WindowId(i as u64), on)),
        1 => (index.clone(), any::<bool>()).prop_map(|(i, on)| Command::SetFullscreenId(WindowId(i as u64), on)),
        // The overview's drops: onto a workspace (its own too) at a point
        // of it, and between two (a new workspace); indices the harness
        // resolves.
        2 => (index.clone(), 0..SLOTS, 0..5usize, -200.0..2200.0f64, -200.0..1400.0f64).prop_map(
            |(i, o, workspace, x, y)| Command::OverviewDrop {
                window: WindowId(i as u64),
                output: OutputId(o as u64),
                workspace,
                at: PointF::new(x, y),
            }
        ),
        1 => (index, 0..SLOTS, 0..6usize).prop_map(|(i, o, before)| Command::OverviewDropNew {
            window: WindowId(i as u64),
            output: OutputId(o as u64),
            before,
        }),
    ]
}

fn hint_size() -> impl Strategy<Value = (Size, Size)> {
    prop_oneof![
        4 => Just((Size::default(), Size::default())),
        // A minimum only.
        1 => (100..900i32, 100..700i32).prop_map(|(w, h)| (Size::new(w, h), Size::default())),
        // A maximum only.
        1 => (100..900i32, 100..700i32).prop_map(|(w, h)| (Size::default(), Size::new(w, h))),
        // Both.
        1 => (100..600i32, 100..500i32, 0..400i32, 0..400i32)
            .prop_map(|(w, h, dw, dh)| (Size::new(w, h), Size::new(w + dw, h + dh))),
        // Fixed: it cannot be resized.
        1 => (50..900i32, 50..700i32).prop_map(|(w, h)| (Size::new(w, h), Size::new(w, h))),
        // What no window should say, and some do: hints of nothing (0 or 1,
        // while starting), a maximum below the minimum, more than any
        // output.
        1 => extreme_hints(),
    ]
}

/// Size hints that contradict each other, say nothing or exceed any output.
pub fn extreme_hints() -> impl Strategy<Value = (Size, Size)> {
    let extreme = || prop::sample::select(vec![0, 1, 2, 50, 400, 3000, 100_000, i32::MAX / 4]);
    (extreme(), extreme(), extreme(), extreme()).prop_map(|(a, b, c, d)| (Size::new(a, b), Size::new(c, d)))
}

pub fn commit_size() -> impl Strategy<Value = Size> {
    prop_oneof![
        3 => (100..2000i32, 80..1400i32).prop_map(|(w, h)| Size::new(w, h)),
        1 => Just(Size::new(322, 226)),
        1 => Just(Size::new(0, 0)),
        1 => (1..40i32, 1..40i32).prop_map(|(w, h)| Size::new(w, h)),
        1 => (3000..9000i32, 2000..6000i32).prop_map(|(w, h)| Size::new(w, h)),
        1 => prop::sample::select(vec![Size::new(1, 1), Size::new(0, 1), Size::new(1, 0), Size::new(800, 1)]),
    ]
}

fn open() -> impl Strategy<Value = OpenSpec> {
    (
        prop_oneof![5 => Just(None), 1 => (0..16usize).prop_map(Some)],
        any::<bool>(),
        option::of(0..APPS.len()),
        option::of(0..TITLES.len()),
        hint_size(),
        option::weighted(0.6, commit_size()),
        prop::bool::weighted(0.1),
    )
        .prop_map(|(parent, modal, app, title, (min, max), commit, bare)| OpenSpec {
            parent,
            modal,
            app,
            title,
            min,
            max,
            commit,
            bare,
        })
}

fn info() -> impl Strategy<Value = InfoSpec> {
    prop_oneof![
        option::of(0..TITLES.len()).prop_map(InfoSpec::Title),
        hint_size().prop_map(|(min, max)| InfoSpec::Hints(min, max)),
        option::of(0..16usize).prop_map(InfoSpec::Parent),
        any::<bool>().prop_map(InfoSpec::Modal),
    ]
}

fn seat() -> impl Strategy<Value = u64> {
    prop_oneof![9 => Just(1u64), 1 => Just(2u64)]
}

fn edges_bits() -> impl Strategy<Value = u32> {
    prop::sample::select(vec![1u32, 2, 4, 8, 5, 9, 6, 10, 15, 0])
}

fn request() -> impl Strategy<Value = Req> {
    prop_oneof![
        seat().prop_map(Req::Move),
        (seat(), edges_bits()).prop_map(|(s, e)| Req::Resize(s, e)),
        Just(Req::Maximize),
        Just(Req::Unmaximize),
        option::of(0..SLOTS).prop_map(Req::Fullscreen),
        Just(Req::ExitFullscreen),
        Just(Req::Minimize),
    ]
}

fn action() -> impl Strategy<Value = PointerAction> {
    prop_oneof![Just(PointerAction::Move), Just(PointerAction::Resize)]
}

fn pointer() -> impl Strategy<Value = Ptr> {
    prop_oneof![
        3 => at().prop_map(Ptr::Move),
        2 => (seat(), action()).prop_map(|(s, a)| Ptr::Binding(s, a)),
        1 => seat().prop_map(Ptr::BindingReleased),
        1 => (seat(), at()).prop_map(|(s, a)| Ptr::OpStarted(s, a)),
        3 => (seat(), at()).prop_map(|(s, a)| Ptr::OpMotion(s, a)),
        1 => (seat(), -3000.0..3000.0f64).prop_map(|(s, v)| Ptr::OpReleased(s, v)),
        1 => (0..16usize, -100.0..3000.0f64, -100.0..2000.0f64).prop_map(|(w, x, y)| Ptr::DirectStarted(w, x, y)),
        1 => (0..16usize, seat(), option::of(edges_bits())).prop_map(|(w, s, e)| Ptr::FrameGrab(w, s, e)),
    ]
}

fn cancel() -> impl Strategy<Value = Cancel> {
    prop_oneof![
        Just(Cancel::Mode),
        Just(Cancel::Floating),
        Just(Cancel::Fullscreen),
        Just(Cancel::Minimize),
        Just(Cancel::Close),
        Just(Cancel::OutputGone),
        Just(Cancel::Workspace),
    ]
}

pub fn drag() -> impl Strategy<Value = DragSpec> {
    (
        0..16usize,
        action(),
        (0.02..0.98f64, 0.02..0.98f64),
        prop::bool::weighted(0.25),
        vec(at(), 0..5),
        prop_oneof![
            5 => Just(DragEnd::Release),
            1 => Just(DragEnd::BindingUp),
            2 => cancel().prop_map(DragEnd::Cancel),
            1 => Just(DragEnd::Open),
        ],
    )
        .prop_map(|(window, action, grab, request, path, end)| DragSpec {
            window,
            action,
            grab,
            request,
            path,
            end,
        })
}

fn length() -> impl Strategy<Value = i32> {
    prop_oneof![
        1 => Just(0),
        1 => Just(1),
        1 => 2..64i32,
        8 => 640..=3840i32,
        1 => Just(7680),
        1 => Just(16384),
    ]
}

fn bar() -> impl Strategy<Value = i32> {
    prop_oneof![3 => Just(0), 2 => 1..48i32, 1 => -48..-1i32]
}

/// Origins: on the pixel grid of every scale, and off it (1229 is the
/// right edge of 1536 pixels at 1.25: 1228.8 rounded).
fn origin() -> impl Strategy<Value = (i32, i32)> {
    (
        prop::sample::select(vec![0, 1920, 2560, 3840, -1920, 7000, 1229, 1097, -1229, 2195]),
        prop::sample::select(vec![0, 0, 200, -1080, 309, -617]),
    )
}

/// Modes in pixels, from a tiny panel to 8K, portrait ones and odd ones.
pub fn pixel_mode() -> impl Strategy<Value = (i32, i32)> {
    prop::sample::select(vec![
        (320, 200),
        (640, 480),
        (1024, 768),
        (1280, 720),
        (1366, 768),
        (1600, 900),
        (1920, 1080),
        (1920, 1200),
        (2560, 1440),
        (2880, 1800),
        (3840, 2160),
        (7680, 4320),
        (1080, 1920),
        (1023, 767),
    ])
}

pub fn scale() -> impl Strategy<Value = f64> {
    prop_oneof![2 => Just(1.0), 3 => prop::sample::select(SCALES.to_vec())]
}

pub fn transform() -> impl Strategy<Value = u8> {
    prop_oneof![4 => Just(0u8), 1 => 0..8u8]
}

pub fn geom() -> impl Strategy<Value = GeomSpec> {
    prop_oneof![
        // A logical size as it is, from nothing to more than any monitor.
        1 => (origin(), length(), length(), bar())
            .prop_map(|((x, y), w, h, bar)| GeomSpec::plain(x, y, w, h, bar)),
        // A monitor: a mode at a scale, maybe turned, maybe beside another.
        2 => (origin(), pixel_mode(), scale(), transform(), bar(), option::weighted(0.3, 0..SLOTS)).prop_map(
            |((x, y), mode, scale, transform, bar, beside)| GeomSpec {
                beside,
                ..GeomSpec::moded(x, y, mode, scale, transform, bar)
            }
        ),
    ]
}

fn output() -> impl Strategy<Value = Out> {
    prop_oneof![
        4 => (0..SLOTS, geom(), 0..KEYS.len(), option::of(0..IDENTITIES.len())).prop_map(|(slot, geom, key, identity)| {
            Out::Add {
                slot,
                geom,
                key,
                identity,
            }
        }),
        3 => (0..SLOTS).prop_map(Out::Remove),
        2 => (0..SLOTS).prop_map(Out::Replug),
        2 => (0..SLOTS, geom()).prop_map(|(s, g)| Out::Resize(s, g)),
        2 => (0..SLOTS, -48..48i32).prop_map(|(s, b)| Out::Bar(s, b)),
        1 => (0..SLOTS, 0..KEYS.len()).prop_map(|(s, k)| Out::Rekey(s, k)),
        1 => (0..SLOTS, option::of(0..IDENTITIES.len())).prop_map(|(s, i)| Out::Identity(s, i)),
        2 => (0..SLOTS, scale(), transform()).prop_map(|(s, k, t)| Out::Rescale(s, k, t)),
        1 => (0..SLOTS, pixel_mode()).prop_map(|(s, m)| Out::Remode(s, m)),
        1 => option::weighted(0.8, 0..SLOTS).prop_map(Out::Primary),
    ]
}

fn scaled() -> impl Strategy<Value = Scaled> {
    prop_oneof![Just(Scaled::Floor), Just(Scaled::Ceil), Just(Scaled::X11)]
}

/// Fingers' motion: short (no axis yet), long, huge, either way.
fn motion() -> impl Strategy<Value = f64> {
    prop_oneof![
        2 => -20.0..20.0f64,
        3 => -600.0..600.0f64,
        1 => prop::sample::select(vec![-30000.0, 30000.0, 80.0, -80.0, 16.0]),
    ]
}

fn velocity() -> impl Strategy<Value = f64> {
    prop_oneof![
        2 => Just(0.0),
        3 => -3000.0..3000.0f64,
        1 => prop::sample::select(vec![-1e6, 1e6, f64::NAN, f64::INFINITY]),
    ]
}

fn fingers() -> impl Strategy<Value = u32> {
    prop_oneof![6 => Just(3u32), 3 => Just(4u32)]
}

pub fn swipe() -> impl Strategy<Value = Swipe> {
    prop_oneof![
        2 => fingers().prop_map(Swipe::Begin),
        3 => (motion(), motion()).prop_map(|(dx, dy)| Swipe::Update(dx, dy)),
        2 => (prop::bool::weighted(0.2), velocity(), velocity())
            .prop_map(|(cancelled, vx, vy)| Swipe::End { cancelled, vx, vy }),
    ]
}

pub fn gesture() -> impl Strategy<Value = GestureSpec> {
    (
        fingers(),
        prop_oneof![
            // Mostly along one axis, as fingers go.
            2 => vec(motion(), 1..5).prop_map(|v| v.into_iter().map(|d| (d, d / 8.0)).collect::<Vec<_>>()),
            2 => vec(motion(), 1..5).prop_map(|v| v.into_iter().map(|d| (d / 8.0, d)).collect::<Vec<_>>()),
            1 => vec((motion(), motion()), 0..5),
        ],
        prop_oneof![
            5 => (velocity(), velocity()).prop_map(|(vx, vy)| SwipeEnd::Release(vx, vy)),
            1 => Just(SwipeEnd::Cancel),
            1 => Just(SwipeEnd::Never),
        ],
    )
        .prop_map(|(fingers, path, end)| GestureSpec { fingers, path, end })
}

fn attention() -> impl Strategy<Value = Att> {
    prop_oneof![
        Just(Att::Activation),
        any::<bool>().prop_map(Att::Urgent),
        Just(Att::Bell)
    ]
}

/// Valid layout parameters, as victi-config and the seam allow them.
pub fn params() -> impl Strategy<Value = LayoutParams> {
    (
        (0.1..=1.0f64, 0.0..=32.0f64, 0.0..=32.0f64),
        (
            prop_oneof![Just(Centre::Never), Just(Centre::Always), Just(Centre::OnOverflow)],
            any::<bool>(),
        ),
        vec(0.1..=1.0f64, 0..5),
        (0.1..=0.9f64, 0..4usize),
        prop_oneof![
            Just(Orientation::Left),
            Just(Orientation::Top),
            Just(Orientation::Right),
            Just(Orientation::Bottom)
        ],
        0.1..=0.9f64,
    )
        .prop_map(
            |(
                (default_width, gap, outer_gap),
                (centre, centre_single),
                presets,
                (master_ratio, masters),
                orientation,
                split_ratio,
            )| {
                LayoutParams {
                    default_width,
                    gap: gap.round(),
                    outer_gap: outer_gap.round(),
                    centre,
                    centre_single,
                    presets: Presets::new(&presets),
                    height_presets: Presets::new(&presets),
                    master_ratio,
                    masters,
                    orientation,
                    split_ratio,
                }
            },
        )
}

fn pattern() -> impl Strategy<Value = Pattern> {
    prop::sample::select(vec![
        "*",
        "foot",
        "firefox",
        "org.gnome.*",
        "/^z/",
        "*o*",
        "Preferences",
        "/Fire/",
    ])
    .prop_map(|s| Pattern::parse(s).expect("valid pattern"))
}

/// One valid rule (victi-config's ranges).
pub fn rule() -> impl Strategy<Value = Rule> {
    (
        (option::of(pattern()), option::of(pattern())),
        (
            option::of(any::<bool>()),
            option::of((50..2500i32, 50..1500i32).prop_map(|(w, h)| Size::new(w, h))),
            option::of(prop_oneof![
                Just(Position::Centre),
                (-200..3000i32, -200..2000i32).prop_map(|(x, y)| Position::At(metator::geom::Point::new(x, y))),
                (0..4usize, 0..300i32, 0..300i32).prop_map(|(c, x, y)| {
                    let corner = [
                        victi_config::Corner::TopLeft,
                        victi_config::Corner::TopRight,
                        victi_config::Corner::BottomLeft,
                        victi_config::Corner::BottomRight,
                    ][c];
                    Position::From(corner, metator::geom::Point::new(x, y))
                })
            ]),
            option::of(1..6usize),
            option::of(prop::sample::select(KEYS.to_vec()).prop_map(String::from)),
        ),
        (
            option::of(0.1..=1.0f64),
            option::of(prop::bool::weighted(0.2)),
            option::of(prop::bool::weighted(0.2)),
            option::of(prop::bool::weighted(0.7)),
            option::of(0.0..=1.0f64),
        ),
        (
            option::of(kind()),
            option::of(any::<bool>()),
            option::of(prop::bool::weighted(0.2)),
            option::of(zone()),
        ),
    )
        .prop_map(
            |(
                (app_id, title),
                (floating, size, position, workspace, output),
                (column_width, fullscreen, maximized, focus, opacity),
                (layout, always_on_top, all_workspaces, snap),
            )| {
                // victi-config requires a matcher.
                let app_id = app_id.or_else(|| title.is_none().then(|| Pattern::parse("*").expect("valid")));
                Rule {
                    app_id,
                    title,
                    floating,
                    size,
                    position,
                    workspace,
                    output,
                    column_width,
                    fullscreen,
                    maximized,
                    focus,
                    opacity,
                    layout,
                    always_on_top,
                    all_workspaces,
                    snap,
                    secret: None,
                    from_look: false,
                    effects: Default::default(),
                }
            },
        )
}

fn named() -> impl Strategy<Value = Vec<NamedWorkspace>> {
    vec(
        (
            prop::sample::select(vec!["web", "mail", "code", "Web"]),
            option::of(prop::sample::select(KEYS.to_vec())),
            option::of(kind()),
        ),
        0..3,
    )
    .prop_map(|list| {
        let mut out: Vec<NamedWorkspace> = Vec::new();
        for (name, output, layout) in list {
            if out.iter().all(|n| n.name != name) {
                out.push(NamedWorkspace {
                    name: name.into(),
                    output: output.map(String::from),
                    layout,
                });
            }
        }
        out
    })
}

pub fn config() -> impl Strategy<Value = Cfg> {
    prop_oneof![
        3 => params().prop_map(Cfg::Params),
        3 => vec(rule(), 0..4).prop_map(Cfg::Rules),
        1 => (any::<bool>(), prop_oneof![Just(Activation::Focus), Just(Activation::Smart), Just(Activation::Urgent)], any::<bool>(), any::<bool>())
            .prop_map(|(follows_mouse, on_activation, back_and_forth, warp_pointer)| Cfg::Focus(FocusPolicy { follows_mouse, on_activation, back_and_forth, warp_pointer })),
        1 => (kind(), vec(kind(), 0..4)).prop_map(|(d, c)| Cfg::Layouts(d, c)),
        1 => (any::<bool>(), 0.0..20.0f64, 0.05..0.5f64, 0..30i32)
            .prop_map(|(enabled, edge, corner, magnet)| Cfg::Snap(SnapSettings { enabled, edge, corner, magnet })),
        1 => named().prop_map(Cfg::Named),
        1 => any::<bool>().prop_map(Cfg::Remember),
        1 => prop_oneof![Just(0usize), Just(3), Just(10)].prop_map(Cfg::Fixed),
    ]
}

pub fn step() -> impl Strategy<Value = Step> {
    let index = 0..16usize;
    prop_oneof![
        12 => open().prop_map(Step::Open),
        5 => index.clone().prop_map(Step::Close),
        4 => (index.clone(), commit_size()).prop_map(|(i, s)| Step::Commit(i, s)),
        2 => (index.clone(), info()).prop_map(|(i, s)| Step::Info(i, s)),
        3 => index.clone().prop_map(Step::Click),
        4 => (index.clone(), request()).prop_map(|(i, r)| Step::Request(i, r)),
        30 => command().prop_map(Step::Command),
        5 => pointer().prop_map(Step::Pointer),
        6 => drag().prop_map(Step::Drag),
        6 => output().prop_map(Step::Output),
        2 => (index.clone(), attention()).prop_map(|(i, a)| Step::Attention(i, a)),
        3 => config().prop_map(Step::Config),
        1 => Just(Step::Restart),
        2 => (index, scaled()).prop_map(|(i, s)| Step::Answer(i, s)),
        3 => swipe().prop_map(Step::Swipe),
        2 => gesture().prop_map(Step::Gesture),
    ]
}

/// Fullscreen windows among every way to another window (a user's
/// report: "from a fullscreen window I cannot get to another one"):
/// fullscreen toggled and asked for (on an output too) between focus by
/// keys and by name, clicks, activation, swipes and whole gestures, the
/// strip's actions, workspaces, windows and dialogs opening and closing,
/// floating, the mode, layouts, outputs and restarts.
pub fn fullscreen_step() -> impl Strategy<Value = Step> {
    let index = 0..8usize;
    let fullscreen = prop_oneof![
        Just(Req::Fullscreen(None)),
        (0..SLOTS).prop_map(|s| Req::Fullscreen(Some(s))),
        Just(Req::ExitFullscreen),
        Just(Req::Minimize),
    ];
    prop_oneof![
        8 => open().prop_map(Step::Open),
        3 => index.clone().prop_map(Step::Close),
        8 => Just(Step::Command(Command::ToggleFullscreen)),
        4 => (index.clone(), fullscreen).prop_map(|(i, r)| Step::Request(i, r)),
        8 => direction().prop_map(|d| Step::Command(Command::Focus(d))),
        5 => strip_command().prop_map(Step::Command),
        4 => index.clone().prop_map(|i| Step::Command(Command::FocusWindow(WindowId(i as u64)))),
        2 => index.clone().prop_map(Step::Click),
        2 => (index.clone(), attention()).prop_map(|(i, a)| Step::Attention(i, a)),
        3 => swipe().prop_map(Step::Swipe),
        3 => gesture().prop_map(Step::Gesture),
        2 => vertical().prop_map(|v| Step::Command(Command::SwitchWorkspace(v))),
        2 => horizontal().prop_map(|h| Step::Command(Command::FocusOutput(h))),
        2 => horizontal().prop_map(|h| Step::Command(Command::MoveColumn(h))),
        2 => Just(Step::Command(Command::ToggleFloating)),
        1 => Just(Step::Command(Command::ToggleMode)),
        1 => mode().prop_map(|m| Step::Command(Command::SetMode(m))),
        1 => kind().prop_map(|k| Step::Command(Command::SetLayout(k))),
        3 => command().prop_map(Step::Command),
        2 => pointer().prop_map(Step::Pointer),
        2 => output().prop_map(Step::Output),
        1 => config().prop_map(Step::Config),
        2 => Just(Step::Restart),
    ]
}

/// A sequence of [`fullscreen_step`]s from one output or two side by side.
pub fn fullscreen_steps(max: usize) -> impl Strategy<Value = Vec<Step>> {
    with_outputs(vec(fullscreen_step(), 1..max))
}

/// A sequence that starts with an output (most real sessions do), often
/// two side by side at different scales.
pub fn steps(max: usize) -> impl Strategy<Value = Vec<Step>> {
    with_outputs(vec(step(), 1..max))
}

/// The steps after an output (most real sessions start with one), often
/// two side by side at different scales.
fn with_outputs(rest: impl Strategy<Value = Vec<Step>>) -> impl Strategy<Value = Vec<Step>> {
    (
        geom(),
        option::weighted(0.3, (pixel_mode(), scale(), transform())),
        rest,
    )
        .prop_map(|(g, second, mut rest)| {
            let g = if g.w < 640 || g.h < 480 {
                GeomSpec::plain(g.x, g.y, g.w.max(640), g.h.max(480), g.bar)
            } else {
                GeomSpec { beside: None, ..g }
            };
            let mut first = vec![Step::Output(Out::Add {
                slot: 0,
                geom: g,
                key: 0,
                identity: Some(0),
            })];
            if let Some((mode, scale, transform)) = second {
                // Mixed scales side by side (where a soak run's windows grew without end).
                let scale = if scale == g.scale {
                    SCALES[(SCALES.iter().position(|s| *s == scale).unwrap_or(0) + 1) % SCALES.len()]
                } else {
                    scale
                };
                first.push(Step::Output(Out::Add {
                    slot: 1,
                    geom: GeomSpec {
                        beside: Some(0),
                        ..GeomSpec::moded(0, 0, mode, scale, transform, 0)
                    },
                    key: 1,
                    identity: Some(1),
                }));
            }
            first.append(&mut rest);
            first
        })
}

/// A small output (320 × 200 down to a few pixels) crowded with twelve
/// windows whose size hints say nothing, contradict each other or exceed
/// the output, which commit sizes of nothing or of more than the output,
/// then anything: layouts, gaps, hints changing, drags, mode switches.
pub fn crowded(max: usize) -> impl Strategy<Value = Vec<Step>> {
    let small = prop::sample::select(vec![(320, 200), (200, 320), (160, 100), (64, 48), (33, 17), (2, 2)]);
    let window = (
        extreme_hints(),
        option::weighted(0.7, commit_size()),
        option::of(0..APPS.len()),
        prop::bool::weighted(0.1),
    )
        .prop_map(|((min, max), commit, app, parent)| {
            Step::Open(OpenSpec {
                parent: parent.then_some(0),
                modal: false,
                app,
                title: None,
                min,
                max,
                commit,
                bare: false,
            })
        });
    let later = prop_oneof![
        4 => kind().prop_map(|k| Step::Command(Command::SetLayout(k))),
        3 => params().prop_map(|p| Step::Config(Cfg::Params(p))),
        3 => (0..12usize, extreme_hints()).prop_map(|(i, (min, max))| Step::Info(i, InfoSpec::Hints(min, max))),
        3 => (0..12usize, commit_size()).prop_map(|(i, s)| Step::Commit(i, s)),
        2 => Just(Step::Command(Command::ToggleMode)),
        1 => mode().prop_map(|m| Step::Command(Command::SetMode(m))),
        2 => Just(Step::Command(Command::ToggleFloating)),
        2 => drag().prop_map(Step::Drag),
        2 => message().prop_map(|m| Step::Command(Command::Layout(m))),
        2 => direction().prop_map(|d| Step::Command(Command::Focus(d))),
        1 => direction().prop_map(|d| Step::Command(Command::Snap(d))),
        1 => Just(Step::Command(Command::ToggleMaximize)),
        1 => (0..SLOTS, small.clone()).prop_map(|(slot, (w, h))| {
            Step::Output(Out::Resize(slot, GeomSpec::plain(0, 0, w, h, 0)))
        }),
        1 => Just(Step::Restart),
    ];
    (small, -8..24i32, vec(window, 12..=12), vec(later, 0..max)).prop_map(|((w, h), bar, windows, rest)| {
        let mut steps = vec![Step::Output(Out::Add {
            slot: 0,
            geom: GeomSpec::plain(0, 0, w, h, bar),
            key: 0,
            identity: Some(0),
        })];
        steps.extend(windows);
        steps.extend(rest);
        steps
    })
}

/// Edges from protocol bits (`limen_window_v1.edges`).
pub fn edges(bits: u32) -> Edges {
    Edges::from_bits(bits)
}
