//! Every short interaction, without randomness: each command of the
//! model's command set (one or two representative arguments each) and a
//! few events (a window opening, one closing, a whole three-finger swipe, a
//! restart) in every ordered triple, from a handful of start states (empty,
//! one window, a few tiled, floating over tiled, a fullscreen window, a
//! fullscreen column between two others, a fullscreen floating window,
//! stacking mode, a tabbed column, two outputs of different scales), with
//! every invariant checked after each of the three steps (`model::play`).
//!
//! Random sampling can miss a short sequence; this cannot. The full run
//! (every triple from every start state, 25 million sequences) takes
//! about two and a half minutes optimized on four threads, so `cargo test`
//! runs every pair from every start state, and an optimized build (`cargo
//! test --release`) every triple from three of them too;
//! `METATOR_EXHAUSTIVE=1` runs it all and prints the count and the time.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use metator::geom::PointF;
use metator::layout::{Direction, Horizontal, Kind, Message};
use metator::model::{Command, Mode, OutputId, OutputSide, Vertical, WindowId, WorkspaceId};

use super::arb::{GeomSpec, GestureSpec, OpenSpec, Out, Req, Step, SwipeEnd};
use super::harness::{Config, World};
use super::model::play;

/// Fails to compile when a command is added without a place here: every
/// command has its representatives in [`commands`].
fn covered(command: &Command) {
    match command {
        Command::CloseWindow
        | Command::Focus(_)
        | Command::MoveColumn(_)
        | Command::ToggleMode
        | Command::SetMode(_)
        | Command::ToggleFloating
        | Command::SwitchWorkspace(_)
        | Command::MoveWindowToWorkspace(_)
        | Command::FocusOutput(_)
        | Command::MoveWindowToOutput(_)
        | Command::FocusWorkspace(_)
        | Command::FocusWorkspaceOn { .. }
        | Command::FocusOutputId(_)
        | Command::ToggleMaximize
        | Command::ToggleFullscreen
        | Command::FocusWindow(_)
        | Command::Layout(_)
        | Command::SetLayout(_)
        | Command::CycleLayout(_)
        | Command::Snap(_)
        | Command::MoveWorkspaceToOutput(_)
        | Command::FocusWorkspacePrevious
        | Command::MoveWindowTo { .. }
        | Command::MoveToScratchpad
        | Command::ToggleScratchpad
        | Command::ToggleOnTop
        | Command::ToggleSticky
        | Command::MoveColumnToWorkspace(_)
        | Command::MoveColumnToOutput(_)
        | Command::ScrollStrip(_)
        | Command::CloseWindowId(_)
        | Command::FlickStrip { .. }
        | Command::FocusColumnEnd(_)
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
        | Command::ResizeWindowHeight(_)
        | Command::FocusWorkspaceId(_)
        | Command::MoveWorkspaceIdToOutput(..)
        | Command::MoveWindowToWorkspaceId { .. }
        | Command::SetMaximizedId(..)
        | Command::SetFullscreenId(..)
        | Command::OverviewDrop { .. }
        | Command::OverviewDropNew { .. } => {}
    }
}

/// The same for layout messages.
fn covered_message(message: &Message) {
    match message {
        Message::MoveColumn(_)
        | Message::ConsumeIntoColumn(_)
        | Message::ExpelFromColumn
        | Message::ResizeColumn(_)
        | Message::SetColumnWidth(_)
        | Message::SetWindowHeight(_)
        | Message::Swap(_)
        | Message::MasterCount(_)
        | Message::Rotate
        | Message::CyclePresetWidth(_)
        | Message::CyclePresetHeight(_)
        | Message::ToggleTabbed
        | Message::CentreColumn
        | Message::MoveColumnTo(_)
        | Message::ConsumeOrExpel(_)
        | Message::CentreVisible
        | Message::ExpandColumn
        | Message::ResetWindowHeight => {}
    }
}

const DIRECTIONS: [Direction; 4] = [Direction::Left, Direction::Right, Direction::Up, Direction::Down];
const SIDES: [Horizontal; 2] = [Horizontal::Left, Horizontal::Right];
const UPDOWN: [Vertical; 2] = [Vertical::Up, Vertical::Down];

fn messages() -> Vec<Message> {
    let mut all = Vec::new();
    for side in SIDES {
        all.push(Message::MoveColumn(side));
        all.push(Message::ConsumeIntoColumn(side));
        all.push(Message::CyclePresetWidth(side == Horizontal::Right));
        all.push(Message::CyclePresetHeight(side == Horizontal::Right));
    }
    all.extend([
        Message::ExpelFromColumn,
        Message::ResizeColumn(0.1),
        Message::ResizeColumn(-0.1),
        Message::SetColumnWidth(0.5),
        Message::SetWindowHeight(0.7),
        Message::MasterCount(1),
        Message::MasterCount(-1),
        Message::Rotate,
        Message::ToggleTabbed,
        Message::CentreColumn,
        Message::MoveColumnTo(0),
        Message::MoveColumnTo(usize::MAX),
        Message::ConsumeOrExpel(Horizontal::Left),
        Message::ConsumeOrExpel(Horizontal::Right),
        Message::CentreVisible,
        Message::ExpandColumn,
        Message::ResetWindowHeight,
    ]);
    all.extend(DIRECTIONS.map(Message::Swap));
    all.iter().for_each(covered_message);
    all
}

/// Every command with representative arguments (window and output ids are
/// indices the harness resolves: the first live window, output slot 1).
pub fn commands() -> Vec<Command> {
    let mut all = vec![
        Command::CloseWindow,
        Command::ToggleMode,
        Command::ToggleFloating,
        Command::FocusWorkspace(0),
        Command::FocusWorkspace(2),
        Command::FocusWorkspaceOn {
            output: OutputId(1),
            workspace: 0,
        },
        Command::FocusOutputId(OutputId(1)),
        Command::ToggleMaximize,
        Command::ToggleFullscreen,
        Command::FocusWindow(WindowId(0)),
        Command::FocusWorkspacePrevious,
        Command::MoveWindowTo {
            window: WindowId(0),
            workspace: 1,
        },
        Command::MoveToScratchpad,
        Command::ToggleScratchpad,
        Command::ToggleOnTop,
        Command::ToggleSticky,
        Command::ScrollStrip(-400.0),
        Command::ScrollStrip(400.0),
        Command::CycleLayout(true),
        Command::CycleLayout(false),
        Command::CloseWindowId(WindowId(1)),
        // The strip's actions (niri's verbs).
        Command::FlickStrip {
            moved: 300.0,
            projected: 330.0,
        },
        Command::FlickStrip {
            moved: -400.0,
            projected: -2400.0,
        },
        Command::FocusColumnEnd(false),
        Command::FocusColumnEnd(true),
        Command::FocusColumn(2),
        Command::FocusEither(Direction::Down, Direction::Left),
        Command::FocusColumnEdge(false),
        Command::FocusColumnEdge(true),
        Command::FocusFloating,
        Command::FocusTiling,
        Command::SwitchFocusFloatingTiling,
        Command::FocusWindowPrevious,
        Command::SetFloating(true),
        Command::SetFloating(false),
        Command::MoveWindowToOutputId(OutputId(1)),
        Command::MoveColumnToOutputId(OutputId(1)),
        Command::MoveWorkspaceToOutputId(OutputId(1)),
        Command::MoveWorkspaceToIndex(1),
        Command::MoveToWorkspace {
            output: None,
            workspace: 2,
            column: false,
        },
        Command::MoveToWorkspace {
            output: Some(OutputId(1)),
            workspace: 1,
            column: true,
        },
        Command::ResizeWindowHeight(0.1),
        Command::ResizeWindowHeight(-0.1),
        // By id (indices the harness resolves): a bar's, the socket's, a
        // taskbar's.
        Command::FocusWorkspaceId(WorkspaceId(1)),
        Command::MoveWorkspaceIdToOutput(WorkspaceId(0), OutputId(1)),
        Command::MoveWindowToWorkspaceId {
            window: WindowId(0),
            workspace: WorkspaceId(1),
            follow: false,
        },
        Command::MoveWindowToWorkspaceId {
            window: WindowId(1),
            workspace: WorkspaceId(0),
            follow: true,
        },
        Command::SetMaximizedId(WindowId(0), true),
        Command::SetFullscreenId(WindowId(1), true),
        Command::OverviewDrop {
            window: WindowId(0),
            output: OutputId(0),
            workspace: 1,
            at: PointF::new(300.0, 200.0),
        },
        Command::OverviewDrop {
            window: WindowId(1),
            output: OutputId(0),
            workspace: 0,
            at: PointF::new(20.0, 300.0),
        },
        Command::OverviewDropNew {
            window: WindowId(0),
            output: OutputId(0),
            before: 0,
        },
    ];
    for side in [OutputSide::Up, OutputSide::Down, OutputSide::Next, OutputSide::Previous] {
        all.push(Command::FocusOutputTo(side));
        all.push(Command::MoveWindowToOutputTo(side));
        all.push(Command::MoveColumnToOutputTo(side));
        all.push(Command::MoveWorkspaceToOutputTo(side));
    }
    for d in DIRECTIONS {
        all.push(Command::FocusOrOutput(d));
    }
    for d in DIRECTIONS {
        all.push(Command::Focus(d));
        all.push(Command::Snap(d));
    }
    for side in SIDES {
        all.push(Command::MoveColumn(side));
        all.push(Command::FocusOutput(side));
        all.push(Command::MoveWindowToOutput(side));
        all.push(Command::MoveWorkspaceToOutput(side));
        all.push(Command::MoveColumnToOutput(side));
    }
    for side in SIDES {
        all.push(Command::FocusWrap(side));
        all.push(Command::MoveColumnOrToOutput(side));
    }
    for v in UPDOWN {
        all.push(Command::FocusOrWorkspace(v));
        all.push(Command::FocusRound(v));
        all.push(Command::MoveWindowOrToWorkspace(v));
        all.push(Command::MoveWorkspace(v));
        all.push(Command::SwitchWorkspace(v));
        all.push(Command::MoveWindowToWorkspace(v));
        all.push(Command::MoveColumnToWorkspace(v));
    }
    all.extend(Kind::ALL.map(Command::SetLayout));
    all.extend(Mode::ALL.map(Command::SetMode));
    all.extend(messages().into_iter().map(Command::Layout));
    all.iter().for_each(covered);
    all
}

fn plain() -> OpenSpec {
    OpenSpec {
        parent: None,
        modal: false,
        app: None,
        title: None,
        min: Default::default(),
        max: Default::default(),
        commit: None,
        bare: false,
    }
}

/// The alphabet: every command, and the events that change what the
/// commands act on.
pub fn alphabet() -> Vec<Step> {
    let mut all: Vec<Step> = commands().into_iter().map(Step::Command).collect();
    all.push(Step::Open(plain()));
    all.push(Step::Close(0));
    all.push(Step::Gesture(GestureSpec {
        fingers: 3,
        path: vec![(-120.0, 4.0), (-500.0, 9.0)],
        end: SwipeEnd::Release(-900.0, 0.0),
    }));
    all.push(Step::Restart);
    all
}

fn output(slot: usize, geom: GeomSpec) -> Step {
    Step::Output(Out::Add {
        slot,
        geom,
        key: slot,
        identity: Some(slot),
    })
}

/// The start states, as the steps that make them.
pub fn starts() -> Vec<(&'static str, Mode, Vec<Step>)> {
    let screen = || output(0, GeomSpec::moded(0, 0, (1920, 1080), 1.25, 0, 30));
    let open = |n: usize| (0..n).map(|_| Step::Open(plain())).collect::<Vec<_>>();
    let with = |mut a: Vec<Step>, b: Vec<Step>| {
        a.extend(b);
        a
    };
    vec![
        ("empty", Mode::Scrolling, vec![screen()]),
        ("one window", Mode::Scrolling, with(vec![screen()], open(1))),
        ("three tiled", Mode::Scrolling, with(vec![screen()], open(3))),
        (
            "floating over tiled",
            Mode::Scrolling,
            with(
                with(vec![screen()], open(3)),
                vec![Step::Command(Command::ToggleFloating)],
            ),
        ),
        (
            "fullscreen",
            Mode::Scrolling,
            with(
                with(vec![screen()], open(2)),
                vec![Step::Request(1, Req::Fullscreen(None))],
            ),
        ),
        (
            "fullscreen column",
            Mode::Scrolling,
            with(
                with(vec![screen()], open(3)),
                vec![Step::Request(1, Req::Fullscreen(None))],
            ),
        ),
        (
            "fullscreen floating",
            Mode::Scrolling,
            with(
                with(vec![screen()], open(3)),
                vec![
                    Step::Command(Command::ToggleFloating),
                    Step::Command(Command::ToggleFullscreen),
                ],
            ),
        ),
        ("stacking", Mode::Stacking, with(vec![screen()], open(3))),
        ("tiling", Mode::Tiling, with(vec![screen()], open(3))),
        (
            "tabbed column",
            Mode::Scrolling,
            with(
                with(vec![screen()], open(3)),
                vec![
                    Step::Command(Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left))),
                    Step::Command(Command::Layout(Message::ToggleTabbed)),
                ],
            ),
        ),
        (
            "two outputs",
            Mode::Scrolling,
            with(
                vec![
                    screen(),
                    output(
                        1,
                        GeomSpec {
                            beside: Some(0),
                            ..GeomSpec::moded(0, 0, (2560, 1440), 2.0, 0, 0)
                        },
                    ),
                ],
                with(
                    open(2),
                    with(vec![Step::Command(Command::FocusOutput(Horizontal::Right))], open(1)),
                ),
            ),
        ),
    ]
}

/// Runs every sequence of `depth` steps of the alphabet from each start
/// state named in `which` (all if empty), on up to four threads. Returns
/// the number of sequences, or the failures.
fn enumerate(depth: u32, which: &[&str]) -> Result<usize, String> {
    let alphabet = alphabet();
    let n = alphabet.len();
    let starts: Vec<_> = starts()
        .into_iter()
        .filter(|(name, _, _)| which.is_empty() || which.contains(name))
        .collect();
    for (name, mode, steps) in &starts {
        let mut world = World::new(Config {
            mode: *mode,
            ..Config::default()
        });
        for step in steps {
            play(&mut world, step).map_err(|e| format!("start state {name}: {e}"))?;
        }
    }
    let total = starts.len() * n.pow(depth);
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::<String>::new());
    let enough = AtomicBool::new(false);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    if k >= total || enough.load(Ordering::Relaxed) {
                        break;
                    }
                    let (name, mode, start) = &starts[k / n.pow(depth)];
                    let mut world = World::new(Config {
                        mode: *mode,
                        ..Config::default()
                    });
                    for step in start {
                        world.step(step);
                        world.targets();
                    }
                    world.violations.clear();
                    let mut rest = k % n.pow(depth);
                    let mut seq = Vec::new();
                    for _ in 0..depth {
                        seq.push(&alphabet[rest % n]);
                        rest /= n;
                    }
                    for (i, step) in seq.iter().enumerate() {
                        if let Err(e) = play(&mut world, step) {
                            let mut failures = failures.lock().unwrap();
                            failures.push(format!("from {name}: {seq:?}, step {i}:\n{e}"));
                            // A few are enough to see what is wrong.
                            enough.store(failures.len() >= 8, Ordering::Relaxed);
                            break;
                        }
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    if failures.is_empty() {
        Ok(total)
    } else {
        Err(failures.join("\n\n"))
    }
}

/// Every pair from every start state; optimized, every triple from two of
/// them too; all of it with `METATOR_EXHAUSTIVE=1`.
#[test]
fn every_short_sequence_keeps_every_invariant() {
    let t = Instant::now();
    if std::env::var_os("METATOR_EXHAUSTIVE").is_some() {
        let count = enumerate(3, &[]).unwrap_or_else(|e| panic!("{e}"));
        eprintln!(
            "exhaustive: {count} sequences of three steps ({} steps, {} start states) in {:.1} s",
            alphabet().len(),
            starts().len(),
            t.elapsed().as_secs_f64()
        );
        return;
    }
    let pairs = enumerate(2, &[]).unwrap_or_else(|e| panic!("{e}"));
    // Unoptimized (plain `cargo test`) a sequence costs about fifteen times
    // as much: the triples only in an optimized build.
    let triples = if cfg!(debug_assertions) {
        0
    } else {
        enumerate(3, &["three tiled", "two outputs", "fullscreen column"]).unwrap_or_else(|e| panic!("{e}"))
    };
    eprintln!(
        "exhaustive: {pairs} pairs and {triples} triples in {:.1} s",
        t.elapsed().as_secs_f64()
    );
}
