//! I-D3: after the last external change, metator sends a window a bounded
//! number of proposals, whatever its client commits (found in a soak run: a
//! slowly painting window and metator chased two sizes for minutes).
//!
//! Fake clients answer what the targets propose the way real ones do and
//! worse: late (configures pile up and are answered steps later), only the
//! last of a batch (xdg clients ack the newest configure they have), out of
//! order, rounded to a cell grid (terminals), clamped to size hints of
//! their own, ignoring proposals, and resizing themselves. Each commit
//! carries the serial of the proposal it answers, as limen reports it in
//! `dimensions` since the sixth revision (0 for a size of its own), and
//! an answer with the size the client already had is reported too; the
//! commits go through `settle::Proposals` as the connection's do (a late
//! answer to a replaced proposal becomes `Input::WindowAnswered`), between
//! random steps of the whole alphabet (`arb::step`, without restarts), and
//! on fractional and mixed scales (`arb::Scaled`).

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use metator::geom::Size;
use metator::model::{Input, Mode, Targets, WindowId};
use metator::settle::{self, Answer, Proposals};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::arb::{self, Step};
use super::config;
use super::harness::{Config, World};
use super::invariants::check;
use super::model::play;

/// How a fake client turns a proposed size into the size it commits.
#[derive(Debug, Clone, Copy)]
pub enum Shape {
    /// Takes it.
    Exact,
    /// Rounds down to whole cells (at least one), as a terminal does.
    Cells(i32, i32),
    /// Clamps it to limits it does not tell (or tells late).
    Limits(Size, Size),
    /// Whole cells within limits (the least number of cells that reaches
    /// the minimum).
    CellsWithin(i32, i32, Size, Size),
    /// Rounded to cells, then clamped to limits: a second answer to its
    /// own size may differ from the first (not idempotent).
    CellsThenLimits(i32, i32, Size, Size),
    /// Keeps the size it has, whatever it is told.
    Stubborn,
}

impl Shape {
    fn answer(self, proposed: Size, current: Size) -> Size {
        let pick = |p: i32, c: i32| if p > 0 { p } else { c };
        let p = Size::new(pick(proposed.w, current.w), pick(proposed.h, current.h));
        let cells = |v: i32, cell: i32| (v / cell).max(1) * cell;
        let clamp = |v: i32, lo: i32, hi: i32| if hi >= lo { v.clamp(lo, hi) } else { v.max(lo) };
        match self {
            Shape::Exact => p,
            Shape::Cells(cw, ch) => Size::new(cells(p.w, cw), cells(p.h, ch)),
            Shape::Limits(min, max) => Size::new(clamp(p.w, min.w, max.w), clamp(p.h, min.h, max.h)),
            Shape::CellsWithin(cw, ch, min, max) => {
                let up = |v: i32, cell: i32| (v + cell - 1) / cell * cell;
                let within = |v: i32, cell: i32, lo: i32, hi: i32| cells(clamp(v, lo, hi), cell).max(up(lo, cell));
                Size::new(within(p.w, cw, min.w, max.w), within(p.h, ch, min.h, max.h))
            }
            Shape::CellsThenLimits(cw, ch, min, max) => {
                Size::new(clamp(cells(p.w, cw), min.w, max.w), clamp(cells(p.h, ch), min.h, max.h))
            }
            Shape::Stubborn => current,
        }
    }
}

fn shape() -> impl Strategy<Value = Shape> {
    let limits = (100..900i32, 80..700i32, 300..2400i32, 200..1600i32)
        .prop_map(|(a, b, c, d)| (Size::new(a, b), Size::new(c, d)));
    prop_oneof![
        3 => Just(Shape::Exact),
        2 => (5..24i32, 9..40i32).prop_map(|(w, h)| Shape::Cells(w, h)),
        2 => limits.clone().prop_map(|(min, max)| Shape::Limits(min, max)),
        1 => ((5..24i32, 9..40i32), limits.clone()).prop_map(|((w, h), (min, max))| Shape::CellsWithin(w, h, min, max)),
        1 => ((5..24i32, 9..40i32), limits).prop_map(|((w, h), (min, max))| Shape::CellsThenLimits(w, h, min, max)),
        1 => Just(Shape::Stubborn),
    ]
}

/// A fake client and the connection's record of what it was proposed.
#[derive(Debug)]
struct Client {
    shape: Shape,
    /// What it committed last.
    size: Size,
    /// Configures it has and has not answered yet, oldest first: the
    /// proposal's serial and size.
    queue: VecDeque<(u32, Size)>,
    /// The serial limen last reported with a commit of it.
    reported: u32,
    /// The size the connection proposed last (it sends only changes).
    sent: Option<Size>,
    /// The connection's side (`crate::settle`).
    proposals: Proposals,
    /// Since the last external change it misbehaved (out of order, a size
    /// of its own), or what it was told before it misbehaved was still in
    /// flight: only the bound holds.
    unruly: bool,
    /// It misbehaved, and has not answered everything since.
    taint: bool,
}

/// What a client does in one step.
#[derive(Debug, Clone, Copy)]
pub enum Act {
    /// Answers its oldest configure.
    Oldest,
    /// Answers the newest, skipping the others (an ack covers them).
    Newest,
    /// Answers one of them out of order (n-th from the front) and drops it.
    OutOfOrder(usize),
    /// Commits a size of its own choice.
    Own(Size),
    /// Answers its oldest configure the way clients do on its output's
    /// scale (`arb::Scaled`: a pixel less or more, an X11 window larger by
    /// its scale over the smallest).
    Scaled(arb::Scaled),
}

#[derive(Debug, Clone)]
pub enum Move {
    /// Anything of the model's alphabet (a restart aside).
    Step(Step),
    /// A client (the n-th live window's) does something.
    Client(usize, Act),
    /// Time passes (milliseconds).
    Wait(u64),
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        6 => Just(Act::Oldest),
        3 => Just(Act::Newest),
        1 => (0..4usize).prop_map(Act::OutOfOrder),
        1 => arb::commit_size().prop_map(Act::Own),
    ]
}

fn moves(max: usize) -> impl Strategy<Value = Vec<Move>> {
    let one = prop_oneof![
        4 => arb::step()
            .prop_filter("no restarts", |s| !matches!(s, Step::Restart))
            .prop_map(|s| match s {
                // A size of its own goes through the client, and so does
                // an answer on a scale.
                Step::Commit(i, size) => Move::Client(i, Act::Own(size)),
                Step::Answer(i, how) => Move::Client(i, Act::Scaled(how)),
                s => Move::Step(s),
            }),
        6 => (0..16usize, act()).prop_map(|(i, a)| Move::Client(i, a)),
        1 => prop_oneof![Just(16u64), Just(300), Just(6000)].prop_map(Move::Wait),
    ];
    (arb::steps(2), vec(one, 1..max)).prop_map(|(first, rest)| first.into_iter().map(Move::Step).chain(rest).collect())
}

/// A proposal: a size and the states (tiled, maximized, fullscreen,
/// resizing).
type Proposal = (Size, [bool; 4]);

struct Run {
    world: World,
    clients: BTreeMap<WindowId, Client>,
    shapes: Vec<Shape>,
    now: Duration,
    /// The connection's last `propose_size` serial.
    serial: u32,
    /// External changes the model had at the last update.
    external: usize,
    /// Each window's last proposal (size and states) and how many it got
    /// since the last external change, counted here as `Model::settling`
    /// should.
    proposed: BTreeMap<WindowId, (Option<Proposal>, u32)>,
    /// What happened, for the message of a failure.
    trace: Option<Vec<String>>,
}

impl Run {
    fn new(mode: Mode, shapes: Vec<Shape>) -> Run {
        Run {
            world: World::new(Config {
                mode,
                ..Config::default()
            }),
            clients: BTreeMap::new(),
            shapes,
            now: Duration::ZERO,
            serial: 0,
            external: 0,
            proposed: BTreeMap::new(),
            trace: None,
        }
    }

    fn note(&mut self, line: impl FnOnce() -> String) {
        if let Some(trace) = &mut self.trace {
            trace.push(line());
        }
    }

    /// An update was made with `targets`: count, check, and send what
    /// changed to the clients.
    fn after_update(&mut self, targets: &Targets) -> Result<(), String> {
        let external = self.world.external != self.external;
        self.external = self.world.external;
        // New windows get a client; closed ones lose theirs.
        let live = self.world.live.clone();
        self.clients.retain(|id, _| live.contains(id));
        self.proposed.retain(|id, _| live.contains(id));
        for (n, id) in live.iter().enumerate() {
            if !self.clients.contains_key(id) {
                let size = self.world.sizes.get(id).copied().unwrap_or_default();
                let shape = self.shapes[n % self.shapes.len()];
                // A first size its shape would not give (the alphabet's) is
                // one of its own.
                let own = size != Size::default() && shape.answer(size, size) != size;
                self.clients.insert(
                    *id,
                    Client {
                        shape,
                        size,
                        queue: VecDeque::new(),
                        reported: 0,
                        sent: None,
                        proposals: Proposals::default(),
                        unruly: own,
                        taint: own,
                    },
                );
            }
        }
        let mut errors = Vec::new();
        for (id, t) in &targets.windows {
            let proposal = t
                .rect
                .map(|r| (r.size(), [t.tiled, t.maximized, t.fullscreen, t.resizing]));
            let (last, count) = self.proposed.entry(*id).or_insert((None, 0));
            if external {
                *count = 0;
            }
            if proposal.is_some() && *last != proposal && !external {
                *count += 1;
            }
            if proposal.is_some() {
                *last = proposal;
            }
            let count = *count;
            let model = self.world.model.settling(*id);
            if model != count {
                errors.push(format!(
                    "I-D3: window {} got {count} proposals since the last external change, the model says {model}",
                    id.0
                ));
            }
            if count > settle::LIMIT {
                errors.push(format!(
                    "I-D3: window {} got {count} proposals since the last external change (at most {})",
                    id.0,
                    settle::LIMIT
                ));
            }
            let Some(client) = self.clients.get_mut(id) else {
                continue;
            };
            if external {
                client.unruly = client.taint;
            }
            // A client that answers every proposal in order with exactly
            // the size proposed (a soak run's slow stubs) is proposed
            // nothing after an external change but, once, a size it took
            // cut to its usable area (a drag may propose more): no late
            // answer is fed back, and the serials say which proposal a
            // commit answers however many are in flight. One that rounds or
            // clamps has its answer followed, and may answer that again
            // otherwise (its cells of a size cut to the usable area): the
            // bound above holds for it.
            if !client.unruly && matches!(client.shape, Shape::Exact) && count > 1 {
                errors.push(format!(
                    "I-D3: window {} (answering in order, {:?}) got {count} proposals since the last external change",
                    id.0, client.shape
                ));
            }
        }
        self.send(targets);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }

    /// The proposals of an update reach the clients (the connection sends
    /// only changes).
    fn send(&mut self, targets: &Targets) {
        for (id, t) in &targets.windows {
            let Some(client) = self.clients.get_mut(id) else {
                continue;
            };
            if let Some(rect) = t.rect
                && client.sent != Some(rect.size())
            {
                client.sent = Some(rect.size());
                self.serial += 1;
                client.proposals.proposed(self.serial);
                client.queue.push_back((self.serial, rect.size()));
                if let Some(trace) = &mut self.trace {
                    trace.push(format!(
                        "  propose {} {}x{} (settling {})",
                        id.0,
                        rect.w,
                        rect.h,
                        self.world.model.settling(*id)
                    ));
                }
            }
        }
    }

    /// A client commits `size`, answering the proposal of `serial` (0: a
    /// size of its own): through the connection's record to the model, as
    /// an answer or a choice. Nothing if it is the size it has and answers
    /// no newer proposal than limen last reported (limen reports a new
    /// size, and an answer to a newer proposal with the same size).
    fn commit(&mut self, id: WindowId, size: Size, serial: u32) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        if size == client.size && (serial == 0 || serial <= client.reported) {
            return;
        }
        client.size = size;
        if serial != 0 {
            client.reported = serial;
        }
        let answer = client.proposals.committed(size, serial);
        self.note(|| format!("  commit {} {}x{} #{serial}: {answer:?}", id.0, size.w, size.h));
        self.world.sizes.insert(id, size);
        self.world.apply(match answer {
            Answer::Stale => Input::WindowAnswered { id, size },
            _ => Input::WindowResized { id, size },
        });
    }

    fn client(&mut self, index: usize, act: Act) -> Option<()> {
        let id = self.world.window(index)?;
        let scales = self.world.scales_of(id);
        let client = self.clients.get_mut(&id)?;
        let (shape, current) = (client.shape, client.size);
        let (size, serial) = match act {
            Act::Oldest => {
                let (serial, p) = client.queue.pop_front()?;
                (shape.answer(p, current), serial)
            }
            Act::Newest => {
                let (serial, p) = client.queue.pop_back()?;
                client.queue.clear();
                (shape.answer(p, current), serial)
            }
            Act::OutOfOrder(n) => {
                if client.queue.len() < 2 {
                    return None;
                }
                let (serial, p) = client.queue.remove(1 + n % (client.queue.len() - 1))?;
                client.unruly = true;
                client.taint = true;
                (shape.answer(p, current), serial)
            }
            Act::Own(size) => {
                client.unruly = true;
                client.taint = true;
                (size, 0)
            }
            Act::Scaled(how) => {
                let (serial, p) = client.queue.pop_front()?;
                // Not the size proposed: only the bound holds for it.
                client.unruly = true;
                client.taint = true;
                let (scale, least) = scales;
                (how.answer(shape.answer(p, current), scale, least), serial)
            }
        };
        if client.queue.is_empty() && !matches!(act, Act::Own(_) | Act::Scaled(_)) {
            // Everything it was told is answered: nothing of before is in
            // flight any more.
            client.taint = false;
        }
        self.commit(id, size, serial);
        Some(())
    }

    /// One move and the update after it.
    fn play(&mut self, m: &Move) -> Result<(), String> {
        self.note(|| format!("{m:?}"));
        match m {
            Move::Step(step) => {
                self.world.record = true;
                let played = play(&mut self.world, step);
                self.world.record = false;
                let updates = std::mem::take(&mut self.world.recorded);
                played?;
                // The updates within the step (a drag's) send their
                // proposals; the last one is checked.
                if let Some((last, within)) = updates.split_last() {
                    for targets in within {
                        self.send(targets);
                    }
                    self.after_update(last)?;
                }
                Ok(())
            }
            Move::Client(i, act) => {
                if self.client(*i, *act).is_none() {
                    return Ok(());
                }
                let targets = self.world.targets();
                let mut errors = std::mem::take(&mut self.world.violations);
                errors.extend(check(&self.world.model, &targets, &self.world.config));
                if !errors.is_empty() {
                    return Err(errors.join("\n"));
                }
                self.after_update(&targets)
            }
            Move::Wait(ms) => {
                self.now += Duration::from_millis(*ms);
                Ok(())
            }
        }
    }

    /// No external change any more: every client answers everything it
    /// was told, in order, until nothing is outstanding. It must end.
    fn drain(&mut self) -> Result<(), String> {
        for round in 0.. {
            if round > 64 {
                return Err("I-D3: the clients and metator did not settle after 64 rounds".into());
            }
            let ids: Vec<WindowId> = self
                .clients
                .iter()
                .filter(|(_, c)| !c.queue.is_empty())
                .map(|(id, _)| *id)
                .collect();
            if ids.is_empty() {
                return Ok(());
            }
            for id in ids {
                let Some(index) = self.world.live.iter().position(|w| *w == id) else {
                    continue;
                };
                self.now += Duration::from_millis(16);
                self.play(&Move::Client(index, Act::Oldest))?;
            }
        }
        unreachable!()
    }
}

fn run(mode: Mode, shapes: Vec<Shape>, moves: &[Move]) -> Result<(), String> {
    let attempt = |trace: bool| {
        let mut run = Run::new(mode, shapes.clone());
        if trace {
            run.trace = Some(Vec::new());
        }
        let mut result = Ok(());
        for (i, m) in moves.iter().enumerate() {
            if let Err(e) = run.play(m) {
                result = Err(format!("move {i}: {m:?}\n{e}"));
                break;
            }
        }
        if result.is_ok() {
            result = run.drain().map_err(|e| format!("draining:\n{e}"));
        }
        (result, run.trace.unwrap_or_default())
    };
    match attempt(false) {
        (Ok(()), _) => Ok(()),
        (Err(_), _) => {
            let (result, trace) = attempt(true);
            let tail = trace.len().saturating_sub(120);
            Err(format!(
                "{}\ntrace:\n{}",
                result.err().unwrap_or_default(),
                trace[tail..].join("\n")
            ))
        }
    }
}

proptest! {
    #![proptest_config(config(1536))]

    /// I-D3: whatever the clients commit, and however late, a window gets
    /// at most `settle::LIMIT` proposals after the last external change,
    /// clients that answer in order with the sizes proposed get at most
    /// one (a size cut to the usable area), and the
    /// shell's counter (`Model::settling`) says so; every other invariant
    /// holds meanwhile.
    #[test]
    fn proposals_settle_after_every_external_change(
        mode in prop_oneof![Just(Mode::Scrolling), Just(Mode::Stacking)],
        shapes in vec(shape(), 1..6),
        moves in moves(80),
    ) {
        run(mode, shapes, &moves).map_err(TestCaseError::fail)?;
    }
}

/// A soak run's episode, step by step: a free window whose client
/// paints more slowly than metator proposes. Two proposals are in flight
/// (a resize, then the size the drag ends at); the answer to the first
/// arrives after the second went out. Before, metator took it for the
/// window's choice and proposed it back, then the second, for minutes.
#[test]
fn a_late_answer_is_not_proposed_back() {
    use metator::geom::IRect;
    use metator::model::{Command, OutputId, Request};
    let mut run = Run::new(Mode::Stacking, vec![Shape::Exact]);
    let id = WindowId(1);
    let geometry = IRect::new(0, 0, 1280, 720);
    run.world.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "HEADLESS-1".into(),
        area: geometry,
    });
    run.world.apply(Input::OutputGeometry {
        id: OutputId(1),
        rect: geometry,
    });
    run.world.live.push(id);
    run.world.info.insert(id, Default::default());
    run.world.apply(Input::WindowOpened {
        id,
        info: Default::default(),
    });
    run.world.sizes.insert(id, Size::new(500, 400));
    run.world.apply(Input::WindowResized {
        id,
        size: Size::new(500, 400),
    });
    let targets = run.world.targets();
    run.after_update(&targets).unwrap();
    // Maximize, and back before the client answered.
    run.world.apply(Input::Request {
        id,
        request: Request::Maximize,
    });
    let targets = run.world.targets();
    run.after_update(&targets).unwrap();
    run.world.apply(Input::Command(Command::ToggleMaximize));
    let targets = run.world.targets();
    run.after_update(&targets).unwrap();
    let before = run.world.model.window(id).unwrap().free;
    // The answers, late, in order.
    for _ in 0..4 {
        run.client(0, Act::Oldest);
        let targets = run.world.targets();
        run.after_update(&targets).unwrap();
    }
    assert_eq!(run.world.model.window(id).unwrap().free, before);
    assert_eq!(run.world.model.settling(id), 0);
    assert!(run.clients[&id].queue.is_empty(), "{:?}", run.clients[&id]);
}
