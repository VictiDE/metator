//! Random input sequences over the whole model alphabet.
//!
//! A sequence is a list of [`Step`]s. Steps name windows and outputs by
//! small indices (the n-th live window, output slot k), not by ids: the
//! harness resolves them against the state it has reached, so a shrunk
//! sequence (steps taken out) still means something.

use metator::geom::Size;
use metator::layout::{Centre, Direction, Horizontal, Kind, LayoutParams, Message, Orientation, Presets};
use metator::model::{
    Activation, Command, FocusPolicy, NamedWorkspace, OutputId, OutputSide, PointerAction, Vertical, WindowId,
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

#[derive(Debug, Clone, Copy)]
pub struct GeomSpec {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// A bar's exclusive zone at the top (positive) or the bottom.
    pub bar: i32,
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

pub fn kind() -> impl Strategy<Value = Kind> {
    prop::sample::select(Kind::ALL.to_vec())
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

pub fn geom() -> impl Strategy<Value = GeomSpec> {
    (
        prop::sample::select(vec![0, 1920, 2560, 3840, -1920, 7000]),
        prop::sample::select(vec![0, 0, 200, -1080]),
        length(),
        length(),
        prop_oneof![3 => Just(0), 2 => 1..48i32, 1 => -48..-1i32],
    )
        .prop_map(|(x, y, w, h, bar)| GeomSpec { x, y, w, h, bar })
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
    ]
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
                (-200..3000i32, -200..2000i32).prop_map(|(x, y)| Position::At(metator::geom::Point::new(x, y)))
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
                }
            },
        )
}

fn named() -> impl Strategy<Value = Vec<NamedWorkspace>> {
    vec(
        (
            prop::sample::select(vec!["web", "mail", "code"]),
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
        1 => (any::<bool>(), prop_oneof![Just(Activation::Focus), Just(Activation::Smart), Just(Activation::Urgent)])
            .prop_map(|(follows_mouse, on_activation)| Cfg::Focus(FocusPolicy { follows_mouse, on_activation })),
        1 => (kind(), vec(kind(), 0..4)).prop_map(|(d, c)| Cfg::Layouts(d, c)),
        1 => (any::<bool>(), 0.0..20.0f64, 0.05..0.5f64, 0..30i32)
            .prop_map(|(enabled, edge, corner, magnet)| Cfg::Snap(SnapSettings { enabled, edge, corner, magnet })),
        1 => named().prop_map(Cfg::Named),
        1 => any::<bool>().prop_map(Cfg::Remember),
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
        2 => (index, attention()).prop_map(|(i, a)| Step::Attention(i, a)),
        3 => config().prop_map(Step::Config),
        1 => Just(Step::Restart),
    ]
}

/// A sequence that starts with an output (most real sessions do).
pub fn steps(max: usize) -> impl Strategy<Value = Vec<Step>> {
    (geom(), vec(step(), 1..max)).prop_map(|(g, mut rest)| {
        let g = GeomSpec {
            w: g.w.max(640),
            h: g.h.max(480),
            ..g
        };
        rest.insert(
            0,
            Step::Output(Out::Add {
                slot: 0,
                geom: g,
                key: 0,
                identity: Some(0),
            }),
        );
        rest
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
        2 => Just(Step::Command(Command::ToggleFloating)),
        2 => drag().prop_map(Step::Drag),
        2 => message().prop_map(|m| Step::Command(Command::Layout(m))),
        2 => direction().prop_map(|d| Step::Command(Command::Focus(d))),
        1 => direction().prop_map(|d| Step::Command(Command::Snap(d))),
        1 => Just(Step::Command(Command::ToggleMaximize)),
        1 => (0..SLOTS, small.clone()).prop_map(|(slot, (w, h))| {
            Step::Output(Out::Resize(slot, GeomSpec { x: 0, y: 0, w, h, bar: 0 }))
        }),
        1 => Just(Step::Restart),
    ];
    (small, -8..24i32, vec(window, 12..=12), vec(later, 0..max)).prop_map(|((w, h), bar, windows, rest)| {
        let mut steps = vec![Step::Output(Out::Add {
            slot: 0,
            geom: GeomSpec { x: 0, y: 0, w, h, bar },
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
