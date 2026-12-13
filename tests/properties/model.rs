//! The model under random input sequences: the invariants after every
//! update, and metamorphic checks (round trips, involutions, locality,
//! idempotence) from random states.

use std::collections::{BTreeMap, BTreeSet};

use metator::geom::IRect;
use metator::layout::{Direction, Kind};
use metator::model::{Command, Input, Mode, Model, OutputId, Targets, WindowId};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::arb::{self, Cfg, DragEnd, Out, Step};
use super::config;
use super::harness::{Config, World};
use super::invariants::{check, is_visible};

/// Runs a sequence, checking every invariant after every step. Returns the
/// world it reached, or what went wrong and where.
pub fn run(mode: Mode, steps: &[Step]) -> Result<World, String> {
    let mut world = World::new(Config {
        mode,
        ..Config::default()
    });
    for (i, step) in steps.iter().enumerate() {
        play(&mut world, step).map_err(|e| format!("step {i}: {step:?}\n{e}"))?;
    }
    Ok(world)
}

/// One step and the checks after it.
pub fn play(world: &mut World, step: &Step) -> Result<(), String> {
    let before = placement(world);
    let free_before = free_places(&world.model);
    let view_before = matches!(step, Step::Restart).then(|| {
        let targets = world.model.targets();
        view(&world.model, &targets, &world.config)
    });
    let note = world.step(step);
    let targets = world.targets();
    let mut errors = std::mem::take(&mut world.violations);
    errors.extend(check(&world.model, &targets, &world.config));
    // I-D1: an update without new input says nothing new.
    let again = world.model.targets();
    // An output of a pixel or two: the strip's view may flip between two
    // offsets with nothing on it to see (docs/invariants.md).
    let tiny = world.model.outputs().iter().any(|o| o.area.w < 16 || o.area.h < 16);
    if again != targets && !tiny {
        errors.push(format!(
            "I-D1: a second update without input changed the targets:\n{targets:?}\n{again:?}"
        ));
    }
    let effects = world.model.take_effects();
    if !effects.is_empty() {
        errors.push(format!("I-D1: a second update without input has effects {effects:?}"));
    }
    if note.restarted {
        let mut after = placement(world);
        // Named workspaces are where they were, wherever the settings make
        // them (their places are in the windows' tags and the state file).
        // Focusing a window with a modal dialog open focuses the dialog
        // (and its own, down the chain).
        if let Some(f) = before.focus {
            let mut at = f;
            for _ in 0..world.live.len() {
                match world.model.modal_dialog(at) {
                    Some(d) => at = d,
                    None => break,
                }
            }
            if after.focus == Some(at) {
                after.focus = before.focus;
            }
        }
        // No rule applies again to a window a restarted metator takes over
        // (a rule on all workspaces once gathered them on the shown one).
        if after != before {
            errors.push(format!(
                "I-R1: a restart changed where windows are:\nbefore {before:?}\nafter  {after:?}"
            ));
        }
        // I-R3: and it is invisible: every window where it was, as it was.
        if let Some(view_before) = view_before {
            let mut view_after = view(&world.model, &targets, &world.config);
            // limen's focused window with a modal dialog open (kept from
            // focus by a rule) focuses the dialog, as above.
            if view_after.focus != view_before.focus && after.focus == before.focus {
                view_after.focus = view_before.focus;
            }
            if let Some(diff) = view_before.differs(&view_after) {
                errors.push(format!("I-R3: a restart changed the layout: {diff}"));
            }
        }
    }
    if note.outputs_changed {
        reachable(world, &free_before, &mut errors);
    }
    for window in world.model.windows() {
        if let Some(free) = window.free {
            let seen = world.seen_free.entry(window.id).or_default();
            if seen.len() < 256 {
                seen.insert(free);
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

/// A workspace as a restart compares it: its name and its windows.
type NamedSet = (Option<String>, BTreeSet<WindowId>);

/// Every window's target rectangle, shown, tiled; and the focus.
pub type Shown = (BTreeMap<WindowId, (Option<IRect>, bool, bool)>, Option<WindowId>);

/// Where windows are, as far as a restarted metator can know it: per
/// output, the windows of each non-empty workspace in order; minimized and
/// shown windows; focus.
#[derive(Debug, PartialEq)]
pub struct Placement {
    outputs: BTreeMap<String, Vec<NamedSet>>,
    minimized: BTreeSet<WindowId>,
    shown: BTreeSet<WindowId>,
    focus: Option<WindowId>,
}

pub fn placement(world: &World) -> Placement {
    let model = &world.model;
    Placement {
        outputs: model
            .outputs()
            .iter()
            .map(|o| {
                (
                    o.key.clone(),
                    o.workspaces
                        .iter()
                        .filter(|w| !w.is_empty())
                        .map(|w| (w.name.clone(), w.windows.iter().copied().collect()))
                        .collect(),
                )
            })
            .collect(),
        minimized: model.windows().filter(|w| w.minimized).map(|w| w.id).collect(),
        shown: model
            .windows()
            .map(|w| w.id)
            .filter(|&w| is_visible(model, w))
            .collect(),
        focus: model.focus(),
    }
}

/// What a restart must leave as it was: the mode; per output the shown
/// workspace's windows and each workspace's layout; every window's target
/// (where, shown, tiled, maximized, fullscreen), floating and minimized;
/// the focus. And what the state file keeps (`model::resume`): the focused
/// output, each workspace's earlier layouts, the workspace each output
/// showed before, the layout of a workspace without windows and where an
/// empty shown one is.
#[derive(Debug)]
pub struct View {
    /// The workspaces as they are, for the message.
    detail: String,
    mode: Mode,
    outputs: BTreeMap<String, OutputView>,
    windows: BTreeMap<WindowId, WindowView>,
    focus: Option<WindowId>,
    focused_output: Option<String>,
    kept: BTreeMap<String, Kept>,
}

/// An earlier layout of a workspace as switching back to it finds it: its
/// name, its own numbers, its scroll, its live windows by column (the
/// column's width, each window's height share, tabs).
type StashView = (&'static str, Option<String>, i64, Vec<StashColumn>);

/// A column of an earlier layout: its own width, tabbed, its windows with
/// their height shares (in thousandths).
type StashColumn = (Option<i64>, bool, Vec<(WindowId, i64)>);

/// What one output keeps through the state file.
#[derive(Debug, PartialEq)]
struct Kept {
    /// Each workspace with windows: its earlier layouts.
    stashes: Vec<(BTreeSet<WindowId>, Vec<StashView>)>,
    /// The workspace shown before, by its windows (or empty).
    previous: Option<BTreeSet<WindowId>>,
    /// Workspaces without windows that keep their own layout (named, or
    /// the shown one): the layout and its numbers.
    empty: Vec<(Option<String>, &'static str, Option<String>)>,
    /// Where an empty shown workspace is, without named workspaces (whose
    /// places the settings decide).
    shown_at: Option<usize>,
}

/// An output's shown windows, and each workspace's windows and layout.
/// (Its shown workspace's windows and name, every workspace's windows and
/// layout.)
type OutputView = (
    (BTreeSet<WindowId>, Option<String>),
    Vec<(BTreeSet<WindowId>, &'static str)>,
);

type WindowView = (Option<IRect>, bool, bool, bool, bool, bool, bool);

impl View {
    /// What differs, if anything.
    fn differs(&self, after: &View) -> Option<String> {
        let mut diff = Vec::new();
        if self.mode != after.mode {
            diff.push(format!("mode {:?} -> {:?}", self.mode, after.mode));
        }
        if self.focused_output != after.focused_output {
            diff.push(format!(
                "focused output {:?} -> {:?}",
                self.focused_output, after.focused_output
            ));
        }
        if self.kept != after.kept {
            diff.push(format!("kept {:?} -> {:?}", self.kept, after.kept));
        }
        if self.outputs != after.outputs {
            diff.push(format!("outputs {:?} -> {:?}", self.outputs, after.outputs));
        }
        for (id, w) in &self.windows {
            let a = after.windows.get(id);
            // A minimized window's slot is the one it had: it comes back
            // next to the active window, wherever that is then.
            let same = |a: &WindowView| {
                let mut a = *a;
                let mut b = *w;
                if b.6 {
                    a.0 = None;
                    b.0 = None;
                }
                a == b
            };
            if !a.is_some_and(same) {
                diff.push(format!(
                    "window {} (rect, visible, tiled, maximized, fullscreen, floating, minimized) {w:?} -> {a:?}",
                    id.0
                ));
            }
        }
        if self.focus != after.focus {
            diff.push(format!("focus {:?} -> {:?}", self.focus, after.focus));
        }
        if !diff.is_empty() {
            diff.push(format!("before: {}\nafter: {}", self.detail, after.detail));
        }
        (!diff.is_empty()).then(|| diff.join("\n"))
    }
}

pub fn view(model: &Model, targets: &Targets, config: &Config) -> View {
    let live = |w: &WindowId| model.window(*w).is_some();
    let kept = model
        .outputs()
        .iter()
        .map(|o| {
            let stashes = o
                .workspaces
                .iter()
                .filter(|w| !w.is_empty())
                .map(|w| {
                    let stash = w
                        .stashed()
                        .map(|(l, scroll)| {
                            let mut columns: Vec<StashColumn> = Vec::new();
                            let mut last = None;
                            // The windows switching back finds: the
                            // workspace's tiled ones (`layout::reconcile`).
                            let here = |id: &WindowId| w.layout().contains(*id);
                            for id in l.windows().into_iter().filter(live).filter(here) {
                                let Some(p) = l.placed(id) else { continue };
                                // Live windows only, and their columns as
                                // groups (a closed window's column is gone).
                                if last != Some(p.column) {
                                    columns.push((p.width.map(|x| (x * 1000.0).round() as i64), p.tabbed, Vec::new()));
                                    last = Some(p.column);
                                }
                                columns
                                    .last_mut()
                                    .expect("pushed")
                                    .2
                                    .push((id, (p.weight * 1000.0).round() as i64));
                            }
                            (l.name(), l.shape(), scroll.round() as i64, columns)
                        })
                        .collect();
                    (w.windows.iter().copied().collect(), stash)
                })
                .collect();
            let previous = o
                .previous
                .and_then(|p| o.workspaces.iter().find(|w| w.id == p))
                .filter(|w| !w.is_empty() || w.name.is_some())
                .map(|w| w.windows.iter().copied().collect());
            let empty = o
                .workspaces
                .iter()
                .enumerate()
                // The shown unnamed one only without named workspaces
                // (which the settings place).
                .filter(|(i, w)| w.is_empty() && (w.name.is_some() || (*i == o.active && config.named.is_empty())))
                .map(|(_, w)| (w.name.clone(), w.layout().name(), w.layout().shape()))
                // In any order: the settings order named workspaces.
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let shown_at = o
                .active_workspace()
                .filter(|w| w.is_disposable() && config.named.is_empty())
                .map(|_| o.active);
            (
                o.key.clone(),
                Kept {
                    stashes,
                    previous,
                    empty,
                    shown_at,
                },
            )
        })
        .collect();
    // The state file names windows by the compositor's identifier: one the
    // model never learnt (a window opened before anything was known of it,
    // which limen never does) is not found again, nor its workspace.
    let named = model.windows().all(|w| w.info.identifier.is_some());
    let kept = if named { kept } else { BTreeMap::new() };
    View {
        focused_output: model
            .focused_output()
            .and_then(|f| model.outputs().iter().find(|o| o.id == f))
            .map(|o| o.key.clone()),
        kept,
        detail: format!(
            "{:?}",
            model
                .outputs()
                .iter()
                .map(|o| (
                    o.active,
                    o.workspaces.iter().map(|w| (w.scroll, w.layout())).collect::<Vec<_>>()
                ))
                .collect::<Vec<_>>()
        ),
        mode: model.mode(),
        outputs: model
            .outputs()
            .iter()
            .map(|o| {
                let shown = o
                    .active_workspace()
                    .map(|w| (w.windows.iter().copied().collect(), w.name.clone()))
                    .unwrap_or_default();
                let layouts = o
                    .workspaces
                    .iter()
                    .filter(|w| !w.is_empty())
                    .map(|w| (w.windows.iter().copied().collect(), w.layout().name()))
                    .collect();
                (o.key.clone(), (shown, layouts))
            })
            .collect(),
        windows: model
            .windows()
            .map(|w| {
                let t = targets.windows.get(&w.id);
                (
                    w.id,
                    (
                        t.and_then(|t| t.rect),
                        t.is_some_and(|t| t.visible),
                        t.is_some_and(|t| t.tiled),
                        t.is_some_and(|t| t.maximized),
                        t.is_some_and(|t| t.fullscreen),
                        w.floating,
                        w.minimized,
                    ),
                )
            })
            .collect(),
        focus: model.focus(),
    }
}

type FreePlaces = BTreeMap<WindowId, (Option<OutputId>, Option<IRect>, Option<IRect>)>;

/// Each window's output, that output's usable area, and its free geometry.
fn free_places(model: &Model) -> FreePlaces {
    model
        .windows()
        .map(|w| {
            let output = model.output_of(w.workspace);
            (w.id, (output.map(|o| o.id), output.map(|o| o.area), w.free))
        })
        .collect()
}

/// I-O3: after an output change, the free windows that changed output, or
/// whose output's usable area changed, lie on it.
fn reachable(world: &World, before: &FreePlaces, errors: &mut Vec<String>) {
    let model = &world.model;
    for window in model.windows() {
        let Some(output) = model.output_of(window.workspace) else {
            continue;
        };
        let area = output.area;
        let Some(&(o, a, was)) = before.get(&window.id) else {
            continue;
        };
        let moved = o != Some(output.id) || a != Some(area);
        // (Outputs of a few pixels: everything is clamped to nothing.)
        if !moved || area.w < 64 || area.h < 64 || window.fullscreen || window.maximized {
            continue;
        }
        // A free geometry of no size yet is a place to centre on later.
        let Some(free) = window.free.filter(|f| f.w > 0 && f.h > 0) else {
            continue;
        };
        // Wholly on it if it was wholly on the old one, partly if it was
        // partly (a window may keep a size that does not fit, the user may
        // leave one hanging off the edge); one that was off its area, or
        // came from an output of no size, is not asked for.
        let Some((was, a)) = was.zip(a).filter(|(_, a)| a.w >= 64 && a.h >= 64) else {
            continue;
        };
        // A geometry it had before, given back (an output that returns).
        if world.seen_free.get(&window.id).is_some_and(|s| s.contains(&free)) && was != free {
            continue;
        }
        // Reachable: still partly on it if it was partly on the old one.
        let partly = a.intersects(was);
        let uses_free = model.mode() == Mode::Stacking || window.floating;
        if partly && !area.intersects(free) {
            errors.push(format!(
                "I-O3: {:?} ({}) at {free:?} after an output change, its output's area is {area:?}",
                window.id,
                if uses_free { "free" } else { "kept for stacking" }
            ));
        }
    }
}

/// I-F7: every window can be reached. From where a sequence left things:
/// on the focused output's strip of columns, focus-left from the first
/// column, then up and down each column and right to the next, reaches
/// every tiled window of the shown workspace; and `focus-window` (the
/// switcher, the overview, the dock) reaches every window that is not
/// minimized, on any workspace of any output. Each step keeps every
/// invariant (I-F6 among them: the window reached is seen).
pub fn reach_every_window(world: &mut World) -> Result<(), String> {
    if world.model.outputs().is_empty() {
        return Ok(());
    }
    let step = |world: &mut World, command: Command| -> Result<Option<WindowId>, String> {
        play(world, &Step::Command(command)).map_err(|e| format!("I-F7 by {command:?}: {e}"))?;
        Ok(world.model.focus())
    };
    // By keys, on a strip with nothing that takes focus elsewhere.
    let strip = world.model.focused_output().and_then(|f| {
        let o = world.model.outputs().iter().find(|o| o.id == f)?;
        let ws = o.active_workspace()?;
        let modal = ws.windows.iter().any(|w| world.model.modal_dialog(*w).is_some());
        (world.model.mode() == Mode::Scrolling && ws.layout().name() == "columns" && !modal && !world.config.quiet)
            .then(|| (ws.id, ws.layout().windows()))
    });
    if let Some((ws, tiled)) = strip
        && !tiled.is_empty()
    {
        let mut seen = BTreeSet::new();
        seen.extend(step(world, Command::FocusColumnEnd(false))?);
        for _ in 0..=tiled.len() {
            for _ in 0..=tiled.len() {
                let before = world.model.focus();
                if step(world, Command::Focus(Direction::Up))? == before {
                    break;
                }
            }
            seen.extend(world.model.focus());
            for _ in 0..=tiled.len() {
                let before = world.model.focus();
                let now = step(world, Command::Focus(Direction::Down))?;
                seen.extend(now);
                if now == before {
                    break;
                }
            }
            let before = world.model.focus();
            let now = step(world, Command::Focus(Direction::Right))?;
            seen.extend(now);
            if now == before {
                break;
            }
        }
        let still: Vec<WindowId> = world
            .model
            .workspace(ws)
            .map(|w| w.layout().windows())
            .unwrap_or_default();
        let missed: Vec<&WindowId> = still.iter().filter(|w| !seen.contains(w)).collect();
        if !missed.is_empty() {
            return Err(format!("I-F7: focus keys never reached {missed:?} of {still:?}"));
        }
    }
    // By name: every window on an output but one that places itself, which
    // never takes focus (`model::placed`); the minimized ones last, which
    // `focus-window` brings back (the dock, the scratchpad's windows,
    // stacking mode's minimized windows).
    let mut all: Vec<(bool, WindowId)> = world
        .model
        .windows()
        .filter(|w| w.info.placed.is_none() && world.model.output_of(w.workspace).is_some())
        .map(|w| (w.minimized, w.id))
        .collect();
    all.sort();
    for (minimized, id) in all {
        if world.model.window(id).is_none_or(|w| w.minimized != minimized) {
            continue;
        }
        // An id, not an index: past the harness's resolving.
        world.apply(Input::Command(Command::FocusWindow(id)));
        let targets = world.targets();
        let mut errors = check(&world.model, &targets, &world.config);
        let focus = world.model.focus();
        let reached = focus.is_some_and(|f| super::invariants::descends(&world.model, f, id));
        if !reached && !world.config.quiet {
            errors.push(format!(
                "I-F7: focus-window {id:?}{} focused {focus:?}",
                if minimized { " (minimized)" } else { "" }
            ));
        }
        if world.model.window(id).is_some_and(|w| w.minimized) {
            errors.push(format!("I-F7: focus-window {id:?} left it minimized"));
        }
        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(config(1536))]

    /// I-*: every invariant holds after every update of any sequence, and
    /// every window can be reached from where it ends (I-F7).
    #[test]
    fn every_invariant_holds_after_every_update(
        mode in mode(),
        steps in arb::steps(60),
    ) {
        let mut world = run(mode, &steps).map_err(TestCaseError::fail)?;
        reach_every_window(&mut world).map_err(TestCaseError::fail)?;
    }

    /// I-F6 and I-F7 where they were broken (a user's report: from a
    /// fullscreen window no other could be reached): fullscreen toggles
    /// and requests among focus by keys and by name, swipes, gestures,
    /// windows opening and closing, workspaces, outputs and restarts.
    #[test]
    fn fullscreen_never_hides_the_way_to_another_window(
        mode in prop_oneof![3 => Just(Mode::Scrolling), 1 => Just(Mode::Tiling), 1 => Just(Mode::Stacking)],
        steps in arb::fullscreen_steps(60),
    ) {
        let mut world = run(mode, &steps).map_err(TestCaseError::fail)?;
        reach_every_window(&mut world).map_err(TestCaseError::fail)?;
    }
}

proptest! {
    #![proptest_config(config(1536))]

    /// I-G9 and the rest on outputs too small for their windows: twelve
    /// windows on 320 × 200 and less, with size hints that say nothing,
    /// contradict each other or exceed the output, and sizes of nothing:
    /// never a window tiled into (or proposed) a rectangle of no size,
    /// every other invariant as anywhere.
    #[test]
    fn crowded_small_outputs_with_extreme_hints(
        mode in mode(),
        steps in arb::crowded(30),
    ) {
        run(mode, &steps).map_err(TestCaseError::fail)?;
    }
}

/// What every window looks like on screen: target rectangle, shown, and
/// the focus.
pub fn arrangement(targets: &Targets) -> Shown {
    (
        targets
            .windows
            .iter()
            .map(|(id, t)| (*id, (t.rect, t.visible, t.tiled)))
            .collect(),
        targets.focus,
    )
}

/// A prefix that ends in a settled state: no grab running.
fn settled(mode: Mode, steps: &[Step]) -> Result<Option<World>, TestCaseError> {
    let mut world = run(mode, steps).map_err(TestCaseError::fail)?;
    if world.model.grab().is_some() {
        return Ok(None);
    }
    world.targets();
    world.violations.clear();
    Ok(Some(world))
}

fn command(world: &mut World, command: Command) -> Result<Targets, TestCaseError> {
    play(world, &Step::Command(command)).map_err(TestCaseError::fail)?;
    Ok(world.targets())
}

/// The mode a sequence starts in: any of the three.
fn mode() -> impl Strategy<Value = Mode> {
    arb::mode()
}

/// Each workspace's layout, by workspace.
fn layouts(world: &World) -> BTreeMap<metator::model::WorkspaceId, &'static str> {
    world
        .model
        .outputs()
        .iter()
        .flat_map(|o| o.workspaces.iter())
        .chain(world.model.homeless())
        .map(|w| (w.id, w.layout().name()))
        .collect()
}

proptest! {
    #![proptest_config(config(1024))]

    /// I-M1: a switch from any mode to another and back (scrolling →
    /// stacking → scrolling, tiling → scrolling → tiling, ...) gives every
    /// window back its place, and every workspace its layout: tiling →
    /// scrolling → tiling finds each workspace's tiling layout again.
    #[test]
    fn a_mode_switch_and_back_restores_the_arrangement(
        mode in mode(),
        steps in arb::steps(40),
        to in mode(),
    ) {
        let Some(mut world) = settled(mode, &steps)? else { return Ok(()) };
        let start = world.model.mode();
        if start == to {
            return Ok(());
        }
        let before = arrangement(&world.targets());
        let layouts_before = layouts(&world);
        command(&mut world, Command::SetMode(to))?;
        prop_assert_eq!(world.model.mode(), to);
        let after = arrangement(&command(&mut world, Command::SetMode(start))?);
        prop_assert_eq!(before, after, "{:?} → {:?} → {:?}", start, to, start);
        // Stacking keeps the layouts of the mode it came from: the
        // layouts are those of the start but when the switch went through
        // the other tiled mode on its way back to stacking.
        if start.tiled() || !to.tiled() {
            prop_assert_eq!(layouts_before, layouts(&world));
        }
    }

    /// The modes go round: scrolling, tiling, stacking, scrolling. Three
    /// presses of toggle-mode are the arrangement of none.
    #[test]
    fn three_mode_toggles_come_back(mode in mode(), steps in arb::steps(30)) {
        let Some(mut world) = settled(mode, &steps)? else { return Ok(()) };
        let start = world.model.mode();
        let before = arrangement(&world.targets());
        let layouts_before = layouts(&world);
        command(&mut world, Command::ToggleMode)?;
        prop_assert_eq!(world.model.mode(), start.next());
        command(&mut world, Command::ToggleMode)?;
        prop_assert_eq!(world.model.mode(), start.next().next());
        let after = arrangement(&command(&mut world, Command::ToggleMode)?);
        prop_assert_eq!(world.model.mode(), start);
        prop_assert_eq!(before, after);
        // Stacking keeps the layouts of the mode before it, which was
        // tiling on the way round.
        if start.tiled() {
            prop_assert_eq!(layouts_before, layouts(&world));
        }
    }

    /// The cycle keys never leave the mode they are pressed in: outside
    /// tiling mode they change nothing; in tiling mode they change the
    /// layout of the command workspace only, and never to scrolling
    /// columns.
    #[test]
    fn the_layout_cycle_stays_in_its_mode(
        mode in mode(),
        steps in arb::steps(40),
        forward in any::<bool>(),
    ) {
        let Some(mut world) = settled(mode, &steps)? else { return Ok(()) };
        let start = world.model.mode();
        let before = arrangement(&world.targets());
        let layouts_before = layouts(&world);
        let after = arrangement(&command(&mut world, Command::CycleLayout(forward))?);
        prop_assert_eq!(world.model.mode(), start);
        if start != Mode::Tiling {
            prop_assert_eq!(before, after);
            prop_assert_eq!(layouts_before, layouts(&world));
        } else {
            let now = layouts(&world);
            prop_assert!(now.values().all(|l| *l != "columns"), "{:?}", now);
            let changed = now.iter().filter(|(id, l)| layouts_before.get(id) != Some(l)).count();
            prop_assert!(changed <= 1, "{:?} -> {:?}", layouts_before, now);
        }
    }

    /// I-M2: maximize, fullscreen, keyboard snapping and minimizing are
    /// undone by doing them again (or the opposite arrow, or bringing the
    /// window back).
    #[test]
    fn toggles_are_involutions(
        mode in mode(),
        steps in arb::steps(40),
        which in 0..4usize,
        arrow in arb::direction(),
    ) {
        let Some(mut world) = settled(mode, &steps)? else { return Ok(()) };
        let Some(focus) = world.model.focus() else { return Ok(()) };
        if world.model.outputs().is_empty() || world.model.modal_dialog(focus).is_some() {
            // Focus is on a window no output shows; nothing brings it back.
            // Or it has a modal dialog (kept from focus by a rule), which
            // takes focus the moment the window is focused again.
            return Ok(());
        }
        let window = world.model.window(focus).expect("focused").clone();
        let free = world.model.mode() == Mode::Stacking || window.floating;
        let before = arrangement(&world.targets());
        let after = match which {
            0 => {
                command(&mut world, Command::ToggleMaximize)?;
                command(&mut world, Command::ToggleMaximize)?
            }
            1 => {
                command(&mut world, Command::ToggleFullscreen)?;
                command(&mut world, Command::ToggleFullscreen)?
            }
            2 => {
                // From a window that is not snapped or maximized, an arrow
                // and the opposite one come back.
                // (One partly off its area is put back inside.)
                let area = world.model.output_of(window.workspace).map(|o| o.area);
                if !free
                    || window.snapped.is_some()
                    || window.maximized
                    || window.fullscreen
                    || window.free.zip(area).is_none_or(|(f, a)| !a.contains_rect(f))
                {
                    return Ok(());
                }
                let back = match arrow {
                    Direction::Left => Direction::Right,
                    Direction::Right => Direction::Left,
                    Direction::Up => Direction::Down,
                    Direction::Down => return Ok(()),
                };
                command(&mut world, Command::Snap(arrow))?;
                command(&mut world, Command::Snap(back))?
            }
            _ => {
                // A tiled window brought back opens next to the active one,
                // not where it was (decided to stay so, docs/invariants.md):
                // only free windows come back exactly.
                if !free {
                    return Ok(());
                }
                let index = index_of(&world, focus);
                play(&mut world, &Step::Request(index, arb::Req::Minimize))
                    .map_err(TestCaseError::fail)?;
                // An id, not an index: past the harness's resolving.
                world.apply(Input::Command(Command::FocusWindow(focus)));
                // Meanwhile focus went back through the history, which may
                // show another tiled window than before: only the window
                // itself is compared.
                let after = world.targets();
                let (mut b, f) = before;
                b.retain(|w, _| *w == focus);
                let (mut a, g) = arrangement(&after);
                a.retain(|w, _| *w == focus);
                prop_assert_eq!((b, f), (a, g));
                return Ok(());
            }
        };
        prop_assert_eq!(before, arrangement(&after), "toggle {} on {:?}", which, focus);
    }

    /// I-M3: a workspace switched to another layout and back is arranged
    /// as before, for the layouts that keep nothing but the order (grid,
    /// monocle). The others: below.
    #[test]
    fn a_layout_switch_and_back_restores_layouts_without_state(
        mode in mode(),
        steps in arb::steps(40),
        to in arb::kind(),
    ) {
        layout_round_trip(mode, &steps, to, &[Kind::Grid, Kind::Monocle])?;
    }

    /// I-M4: a move that is ended early (here: fullscreen on and off)
    /// leaves the window where it was before the drag.
    #[test]
    fn a_cancelled_move_restores_the_window(
        mode in mode(),
        steps in arb::steps(40),
        mut drag in arb::drag(),
    ) {
        let Some(mut world) = settled(mode, &steps)? else { return Ok(()) };
        let Some(id) = world.window(drag.window) else { return Ok(()) };
        play(&mut world, &Step::Click(drag.window)).map_err(TestCaseError::fail)?;
        if world.model.focus() != Some(id) {
            return Ok(());
        }
        let window = world.model.window(id).expect("live").clone();
        if window.fullscreen {
            // A fullscreen window is not grabbed. A maximized or snapped
            // one is: it comes out of its state only once dragged, and a
            // cancelled drag gives the state back.
            return Ok(());
        }
        let before = arrangement(&world.targets());
        drag.action = metator::model::PointerAction::Move;
        drag.request = false;
        drag.end = DragEnd::Open;
        play(&mut world, &Step::Drag(drag.clone())).map_err(TestCaseError::fail)?;
        if world.model.grab().is_none_or(|g| g.window != id) {
            // Another window was on top there.
            return Ok(());
        }
        command(&mut world, Command::ToggleFullscreen)?;
        let after = arrangement(&command(&mut world, Command::ToggleFullscreen)?);
        prop_assert_eq!(before, after);
    }

    /// I-O2: an output that goes and comes back (same connector and
    /// monitor, also within one update, or the same monitor on another
    /// connector) gets its
    /// workspaces back in order, with the free geometry its windows had; a
    /// different monitor on its connector does not.
    #[test]
    fn workspaces_come_back_with_their_output(
        mode in mode(),
        steps in arb::steps(40),
        slot in 0..arb::SLOTS,
        how in 0..3usize,
        other_key in 0..arb::KEYS.len(),
        coalesced in any::<bool>(),
    ) {
        let Some(mut world) = settled(mode, &steps)? else { return Ok(()) };
        let Some(s) = world.slots[slot].clone() else { return Ok(()) };
        let output = world.model.outputs().iter().find(|o| o.id == s.id).expect("present");
        // Its own workspaces (not those that came from another output); a
        // workspace of windows on all workspaces only is not one (they go
        // to the shown workspace wherever they are), but they come back to
        // the output too, with their free geometry.
        let sticky = |w: &WindowId| world.model.window(*w).is_some_and(|w| w.sticky);
        let sticky_here: BTreeMap<WindowId, Option<IRect>> = output
            .workspaces
            .iter()
            .flat_map(|w| w.windows.iter())
            .filter(|w| sticky(w))
            .map(|&w| (w, world.model.window(w).expect("live").free))
            .collect();
        let gone: Vec<_> = output
            .workspaces
            .iter()
            .filter(|w| !w.is_disposable() && w.origin.is_none())
            .filter(|w| w.name.is_some() || !w.windows.iter().all(sticky))
            .map(|w| w.id)
            .collect();
        let free: BTreeMap<WindowId, Option<IRect>> = output
            .workspaces
            .iter()
            .filter(|w| w.origin.is_none())
            .flat_map(|w| w.windows.iter())
            .filter(|w| !sticky(w))
            .map(|&w| (w, world.model.window(w).expect("live").free))
            .collect();
        let key = arb::KEYS.iter().position(|k| *k == s.key).expect("known key");
        let identity = s.identity.as_ref().map(|i| arb::IDENTITIES.iter().position(|x| x == i).expect("known"));
        // Another connector: the monitor must be known, and no other
        // output may be there already.
        let (key, identity, back) = match how {
            0 => (key, identity, true),
            1 if identity.is_some() && world.slots.iter().flatten().all(|o| o.key != arb::KEYS[other_key]) => {
                (other_key, identity, true)
            }
            // With no other output, the workspaces have nowhere else to go.
            2 if identity.is_some() && world.model.outputs().len() > 1 => {
                (key, identity.map(|i| (i + 1) % arb::IDENTITIES.len()), false)
            }
            _ => return Ok(()),
        };
        // No other output may be that monitor.
        if world.slots.iter().flatten().any(|o| o.id != s.id && o.identity.is_some() && o.identity.as_ref().map(|i| arb::IDENTITIES.iter().position(|x| x == i)) == Some(identity)) {
            return Ok(());
        }
        if coalesced && back && key == arb::KEYS.iter().position(|k| *k == s.key).expect("known key") {
            play(&mut world, &Step::Output(Out::Replug(slot))).map_err(TestCaseError::fail)?;
        } else {
            play(&mut world, &Step::Output(Out::Remove(slot))).map_err(TestCaseError::fail)?;
            let geom = s.spec();
            play(&mut world, &Step::Output(Out::Add { slot, geom, key, identity })).map_err(TestCaseError::fail)?;
        }
        let id = world.slots[slot].as_ref().expect("added").id;
        let output = world.model.outputs().iter().find(|o| o.id == id).expect("present");
        let now: Vec<_> = output.workspaces.iter().filter(|w| !w.is_disposable()).map(|w| w.id).collect();
        if back {
            // Named workspaces of other outputs do not move; compare the
            // ones that left.
            prop_assert_eq!(&now.iter().filter(|w| gone.contains(w)).copied().collect::<Vec<_>>(), &gone);
            for (w, free) in &free {
                prop_assert_eq!(world.model.window(*w).expect("live").free, *free, "{:?}", w);
            }
            // (Another output on the same connector whose monitor is not
            // known is taken for this one as it goes, as for workspaces.)
            let twin = world.slots.iter().flatten().any(|o| o.id != id && o.key == s.key);
            for (w, free) in sticky_here.iter().filter(|_| !twin) {
                let window = world.model.window(*w).expect("live");
                prop_assert_eq!(world.model.output_of(window.workspace).map(|o| o.id), Some(id), "{:?} on all workspaces is home", w);
                prop_assert_eq!(window.free, *free, "{:?}", w);
            }
        } else {
            // With fixed workspaces, an output that appears takes the
            // lowest-numbered empty workspace that no output shows, wherever
            // it lives (`model::fixed`): one that was this output's is no
            // exception (found at 4096 cases, 2026-12-03).
            let free_numbered = |w: &metator::model::WorkspaceId| {
                world.model.workspace(*w).is_some_and(|w| w.number().is_some() && w.windows.is_empty())
            };
            prop_assert!(
                now.iter().all(|w| !gone.contains(w) || free_numbered(w)),
                "{:?} came back to another monitor",
                now
            );
        }
    }

    /// I-D2: inputs that state a fact (a size, an area, a setting, a
    /// layout) do nothing more when they come twice.
    #[test]
    fn stating_the_same_fact_twice_is_stating_it_once(
        mode in mode(),
        steps in arb::steps(40),
        fact in fact(),
    ) {
        let Some(mut once) = settled(mode, &steps)? else { return Ok(()) };
        let Some(mut twice) = settled(mode, &steps)? else { return Ok(()) };
        // With `[focus] workspace_back_and_forth` the shown workspace's own
        // key goes back to the one before: a toggle, not a fact.
        if once.model.focus_policy().back_and_forth
            && matches!(fact, Step::Command(Command::FocusWorkspace(_)))
        {
            return Ok(());
        }
        play(&mut once, &fact).map_err(TestCaseError::fail)?;
        play(&mut twice, &fact).map_err(TestCaseError::fail)?;
        play(&mut twice, &fact).map_err(TestCaseError::fail)?;
        prop_assert_eq!(arrangement(&once.targets()), arrangement(&twice.targets()));
    }

    /// I-L3: what is done on the focused output leaves the windows of the
    /// other outputs where they are.
    #[test]
    fn the_focused_output_keeps_to_itself(
        mode in mode(),
        steps in arb::steps(40),
        local in proptest::collection::vec(local_step(), 1..12),
    ) {
        let Some(mut world) = settled(mode, &steps)? else { return Ok(()) };
        if world.model.outputs().len() < 2 {
            return Ok(());
        }
        world.configure(Cfg::Rules(Vec::new()));
        let others = |world: &mut World| -> BTreeMap<WindowId, (Option<IRect>, bool)> {
            let focused = world.model.focused_output();
            let targets = world.model.windows().filter_map(|w| {
                let o = world.model.output_of(w.workspace)?.id;
                (Some(o) != focused).then_some(w.id)
            }).collect::<BTreeSet<_>>();
            let t = world.model.targets();
            t.windows.iter().filter(|(id, _)| targets.contains(id)).map(|(id, t)| (*id, (t.rect, t.visible))).collect()
        };
        let focused = world.model.focused_output();
        let before = others(&mut world);
        for step in &local {
            // A layout that switches the mode switches it for every
            // output: only a tiling layout in tiling mode is the focused
            // output's alone.
            if let Step::Command(Command::SetLayout(kind)) = step
                && (world.model.mode() != Mode::Tiling || !kind.is_tiling())
            {
                continue;
            }
            // Closing only windows of the focused output.
            if let Step::Close(i) = step {
                let Some(id) = world.window(*i) else { continue };
                let o = world.model.window(id).and_then(|w| world.model.output_of(w.workspace)).map(|o| o.id);
                if o != focused {
                    continue;
                }
            }
            play(&mut world, step).map_err(TestCaseError::fail)?;
            if world.model.focused_output() != focused {
                return Ok(());
            }
        }
        let after: BTreeMap<_, _> = others(&mut world).into_iter().filter(|(id, _)| before.contains_key(id)).collect();
        prop_assert_eq!(before, after);
    }
}

proptest! {
    #![proptest_config(config(1024))]

    /// I-M3 for every layout: each workspace keeps its earlier layouts
    /// with what only they know (columns and their widths, tabs, a ratio).
    #[test]
    fn a_layout_switch_and_back_restores_every_layout(
        mode in mode(),
        steps in arb::steps(40),
        to in arb::kind(),
    ) {
        layout_round_trip(mode, &steps, to, &Kind::ALL)?;
    }
}

/// Switches the command workspace from its layout (one of `from`) to `to`
/// and back, and compares.
fn layout_round_trip(mode: Mode, steps: &[Step], to: Kind, from: &[Kind]) -> Result<(), TestCaseError> {
    let Some(mut world) = settled(mode, steps)? else {
        return Ok(());
    };
    let Some(was) = layout_of_command_workspace(&world).filter(|k| from.contains(k)) else {
        return Ok(());
    };
    if was == to {
        return Ok(());
    }
    let start = world.model.mode();
    let before = arrangement(&world.targets());
    command(&mut world, Command::SetLayout(to))?;
    let mut after = arrangement(&command(&mut world, Command::SetLayout(was))?);
    if start == Mode::Stacking {
        // set-layout switched to the mode of its layout: back to stacking.
        after = arrangement(&command(&mut world, Command::SetMode(Mode::Stacking))?);
    }
    prop_assert_eq!(before, after, "{:?} → {:?} → {:?}", was, to, was);
    Ok(())
}

fn index_of(world: &World, id: WindowId) -> usize {
    world.live.iter().position(|&w| w == id).expect("live")
}

fn layout_of_command_workspace(world: &World) -> Option<Kind> {
    let model = &world.model;
    let ws = match model.focus() {
        Some(f) => model.workspace(model.window(f)?.workspace)?,
        None => {
            let f = model.focused_output();
            model.outputs().iter().find(|o| Some(o.id) == f)?.active_workspace()?
        }
    };
    Kind::from_name(ws.layout().name())
}

/// Inputs that state a fact.
fn fact() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0..16usize, arb::commit_size()).prop_map(|(i, s)| Step::Commit(i, s)),
        (0..arb::SLOTS, arb::geom()).prop_map(|(s, g)| Step::Output(Out::Resize(s, g))),
        (0..arb::SLOTS, -48..48i32).prop_map(|(s, b)| Step::Output(Out::Bar(s, b))),
        (0..arb::SLOTS, 0..arb::KEYS.len()).prop_map(|(s, k)| Step::Output(Out::Rekey(s, k))),
        arb::params().prop_map(|p| Step::Config(Cfg::Params(p))),
        proptest::collection::vec(arb::rule(), 0..3).prop_map(|r| Step::Config(Cfg::Rules(r))),
        arb::kind().prop_map(|k| Step::Command(Command::SetLayout(k))),
        (0..16usize).prop_map(Step::Click),
        (0..16usize).prop_map(|i| Step::Command(Command::FocusWindow(WindowId(i as u64)))),
        (0..16usize).prop_map(|i| Step::Request(i, arb::Req::Maximize)),
        (0..16usize).prop_map(|i| Step::Request(i, arb::Req::Minimize)),
        (0..16usize).prop_map(|i| Step::Request(i, arb::Req::Fullscreen(None))),
        // The same binding twice lands where it landed once.
        (1..6usize).prop_map(|n| Step::Command(Command::FocusWorkspace(n))),
    ]
}

/// Steps that act on the focused output only.
fn local_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        2 => Just(Step::Open(arb::OpenSpec {
            parent: None,
            modal: false,
            app: None,
            title: None,
            min: Default::default(),
            max: Default::default(),
            commit: None,
            bare: false,
        })),
        1 => (0..16usize).prop_map(Step::Close),
        2 => arb::direction().prop_map(|d| Step::Command(Command::Focus(d))),
        1 => arb::horizontal().prop_map(|h| Step::Command(Command::MoveColumn(h))),
        1 => Just(Step::Command(Command::ToggleFloating)),
        1 => Just(Step::Command(Command::ToggleMaximize)),
        1 => Just(Step::Command(Command::ToggleFullscreen)),
        2 => arb::message()
            .prop_map(|m| Step::Command(Command::Layout(m))),
        1 => arb::kind().prop_map(|k| Step::Command(Command::SetLayout(k))),
        1 => arb::direction().prop_map(|d| Step::Command(Command::Snap(d))),
        1 => Just(Step::Command(Command::ToggleOnTop)),
    ]
}

/// I-N2: no output, one output of nothing, 500 windows: nothing breaks.
#[test]
fn extremes_hold() {
    // Every layout tiled (set-layout switches to its mode), and stacking
    // once (its windows are free).
    let runs = Kind::ALL
        .iter()
        .map(|&k| (Mode::Scrolling, k))
        .chain([(Mode::Stacking, Kind::Columns)]);
    for (mode, kind) in runs {
        let mut world = World::new(Config {
            mode,
            ..Config::default()
        });
        // Windows before any output.
        for _ in 0..3 {
            play(&mut world, &Step::Open(plain())).expect("no output");
        }
        play(
            &mut world,
            &Step::Output(Out::Add {
                slot: 0,
                geom: arb::GeomSpec::plain(0, 0, 0, 0, 0),
                key: 0,
                identity: None,
            }),
        )
        .expect("an output of nothing");
        play(&mut world, &Step::Command(Command::SetLayout(kind))).expect("layout");
        // Checked once they are all there (each check is quadratic).
        for _ in 0..500 {
            world.step(&Step::Open(plain()));
        }
        for step in [
            Step::Output(Out::Resize(0, arb::GeomSpec::plain(0, 0, 1920, 1080, 32))),
            Step::Command(Command::ToggleMode),
            Step::Command(Command::Layout(metator::layout::Message::ToggleTabbed)),
            Step::Command(Command::ToggleMode),
            Step::Output(Out::Remove(0)),
        ] {
            play(&mut world, &step).unwrap_or_else(|e| panic!("{kind:?} {mode:?}: {e}"));
        }
        for _ in 0..500 {
            world.step(&Step::Close(0));
        }
        play(&mut world, &Step::Command(Command::FocusWorkspace(1))).expect("closed");
        assert_eq!(world.model.windows().count(), 3);
    }
}

/// Found by `every_invariant_holds_after_every_update` (2026-12-10, a seed
/// of its own): three fixed workspaces set after windows opened, the first
/// monitor unplugged and another plugged in in its place (asked for the
/// second's connector name, given the next free one), which found no
/// numbered workspace free and showed an unnumbered stand-in; a window sent
/// to it, and a restart put that window back among the second monitor's
/// workspaces, the focus left with it on an output that was not the
/// focused one (I-R1, I-R3, I-F2; docs/invariants.md, "A window on an
/// unnumbered workspace").
#[test]
fn a_window_moved_to_a_monitor_plugged_in_again_stays_there_after_a_restart() {
    use arb::GeomSpec;
    use metator::layout::Horizontal;
    use metator::model::Vertical;
    let geom = |x, w, h, mode, scale, beside| GeomSpec {
        x,
        y: 0,
        w,
        h,
        bar: 0,
        mode,
        scale,
        transform: 0,
        beside,
    };
    let steps = [
        Step::Output(Out::Add {
            slot: 0,
            geom: geom(0, 640, 480, (640, 480), 1.0, None),
            key: 0,
            identity: Some(0),
        }),
        Step::Output(Out::Add {
            slot: 1,
            geom: geom(0, 291, 182, (320, 200), 1.1, Some(0)),
            key: 1,
            identity: Some(1),
        }),
        Step::Open(plain()),
        Step::Command(Command::SwitchWorkspace(Vertical::Down)),
        Step::Open(plain()),
        Step::Open(plain()),
        Step::Config(Cfg::Fixed(3)),
        Step::Output(Out::Add {
            slot: 0,
            geom: geom(-1920, 320, 200, (320, 200), 1.0, None),
            key: 1,
            identity: None,
        }),
        Step::Open(plain()),
        Step::Command(Command::MoveWindowToOutput(Horizontal::Left)),
        Step::Restart,
    ];
    if let Err(e) = run(Mode::Scrolling, &steps) {
        panic!("{e}");
    }
}

/// The least of the above: two fixed workspaces, both taken (one has a
/// window, the other is shown) when a second monitor comes, which shows an
/// unnumbered stand-in; a window moved to it. A restart deals the first
/// monitor both numbered workspaces and the second one workspace 2, which
/// shows it; the window's tag has no number and said shown, so it went on
/// workspace 2, and the state file then took workspace 2 back to the first
/// monitor (it showed it, empty), the window with it.
#[test]
fn a_window_on_a_stand_in_workspace_stays_there_after_a_restart() {
    use arb::GeomSpec;
    use metator::layout::Horizontal;
    let geom = |beside| GeomSpec {
        x: 0,
        y: 0,
        w: 640,
        h: 480,
        bar: 0,
        mode: (640, 480),
        scale: 1.0,
        transform: 0,
        beside,
    };
    let steps = [
        Step::Config(Cfg::Fixed(2)),
        Step::Output(Out::Add {
            slot: 0,
            geom: geom(None),
            key: 0,
            identity: None,
        }),
        Step::Open(plain()),
        Step::Command(Command::FocusWorkspace(2)),
        Step::Output(Out::Add {
            slot: 1,
            geom: geom(Some(0)),
            key: 1,
            identity: None,
        }),
        Step::Open(plain()),
        Step::Command(Command::MoveWindowToOutput(Horizontal::Right)),
        Step::Restart,
    ];
    if let Err(e) = run(Mode::Scrolling, &steps) {
        panic!("{e}");
    }
}

fn plain() -> arb::OpenSpec {
    arb::OpenSpec {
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

/// Each output's shown workspace (its index) and every window's workspace
/// (output key, index), and the focus: what a restart must keep exactly,
/// numbers included.
type Numbered = (
    BTreeMap<String, usize>,
    BTreeMap<WindowId, (String, usize)>,
    Option<WindowId>,
);

fn numbered(model: &Model) -> Numbered {
    let mut shown = BTreeMap::new();
    let mut windows = BTreeMap::new();
    for o in model.outputs() {
        shown.insert(o.key.clone(), o.active);
        for (i, ws) in o.workspaces.iter().enumerate() {
            for w in &ws.windows {
                windows.insert(*w, (o.key.clone(), i));
            }
        }
    }
    (shown, windows, model.focus())
}

proptest! {
    #![proptest_config(config(3072))]

    /// I-R3 with a shown empty workspace at every position (found in a
    /// soak run): windows on workspaces 1 to n of an output (and one on a second
    /// output), workspace k shown and emptied (its windows closed, the
    /// one a restart cannot learn from any window), then a restart with
    /// the state file as it is, with an older one (written before the
    /// workspace was emptied: a metator killed within the file's moment)
    /// or with none: the same workspace is shown, every window keeps its
    /// workspace's number, the focus and every target are the same.
    #[test]
    fn a_restart_shows_an_empty_workspace_where_it_was(
        mode in mode(),
        counts in prop::collection::vec(1..3usize, 1..5),
        shown in 0..6usize,
        file in 0..3u8,
        second in any::<bool>(),
        focus_second in any::<bool>(),
    ) {
        use super::harness::Kept;
        let mut world = World::new(Config { mode, ..Config::default() });
        let mut steps = vec![Step::Output(Out::Add {
            slot: 0,
            geom: arb::GeomSpec::plain(0, 0, 1280, 720, 30),
            key: 0,
            identity: Some(0),
        })];
        if second {
            steps.push(Step::Output(Out::Add {
                slot: 1,
                geom: arb::GeomSpec::plain(1280, 0, 1024, 768, 0),
                key: 1,
                identity: Some(1),
            }));
            steps.push(Step::Command(Command::FocusOutputId(OutputId(1))));
            steps.push(Step::Open(plain()));
            steps.push(Step::Command(Command::FocusOutputId(OutputId(0))));
        }
        for (i, n) in counts.iter().enumerate() {
            steps.push(Step::Command(Command::FocusWorkspace(i + 1)));
            for _ in 0..*n {
                steps.push(Step::Open(plain()));
            }
        }
        let shown = shown.min(counts.len());
        steps.push(Step::Command(Command::FocusWorkspace(shown + 1)));
        for step in &steps {
            play(&mut world, step).map_err(TestCaseError::fail)?;
        }
        let old = world.model.resume_state();
        // Its windows go: shown and empty.
        let gone: Vec<WindowId> = {
            let o = &world.model.outputs()[0];
            o.workspaces[o.active].windows.clone()
        };
        for id in gone {
            world.apply(Input::WindowClosed { id });
            world.targets();
        }
        if second && focus_second {
            play(&mut world, &Step::Command(Command::FocusOutputId(OutputId(1)))).map_err(TestCaseError::fail)?;
        }
        let targets = world.targets();
        let before = numbered(&world.model);
        let arranged = arrangement(&targets);
        prop_assert!(world.model.outputs()[0].active_workspace().is_some_and(|w| w.is_empty()));
        world.restart_with(match file {
            0 => Kept::Fresh,
            1 => Kept::Old(old),
            _ => Kept::Nothing,
        });
        let targets = world.targets();
        let errors = check(&world.model, &targets, &world.config);
        prop_assert!(errors.is_empty(), "{}", errors.join("\n"));
        let mut after = numbered(&world.model);
        let mut arranged_after = arrangement(&targets);
        // Without a file, where nothing had focus is lost (the focused
        // output is the file's to say: docs/invariants.md).
        if file == 2 && before.2.is_none() {
            after.2 = None;
            arranged_after.1 = None;
        }
        prop_assert_eq!(&before, &after, "shown workspaces, windows' workspaces, focus");
        prop_assert_eq!(arranged, arranged_after);
    }
}

/// What is not on the pixel grid of its output's scale: a shown tiled
/// window's slot whose edges, from the output's origin, are not whole
/// pixels (at 1.25 a logical edge is one only every 4 logical pixels).
fn off_the_pixel_grid(world: &World, targets: &Targets) -> Vec<String> {
    let mut out = Vec::new();
    for slot in world.slots.iter().flatten() {
        let Some(output) = world.model.outputs().iter().find(|o| o.id == slot.id) else {
            continue;
        };
        let whole = |v: i32| {
            let p = f64::from(v) * slot.scale;
            (p - p.round()).abs() < 1e-6
        };
        for (id, t) in &targets.windows {
            let Some(r) = t.rect.filter(|_| t.tiled && t.visible) else {
                continue;
            };
            if world
                .model
                .window(*id)
                .and_then(|w| world.model.output_of(w.workspace))
                .map(|o| o.id)
                != Some(output.id)
            {
                continue;
            }
            let (x, y) = (r.x - output.geometry.x, r.y - output.geometry.y);
            if !(whole(x) && whole(y) && whole(r.w) && whole(r.h)) {
                out.push(format!("{id:?} at {r:?} on {} at scale {}", slot.key, slot.scale));
            }
        }
    }
    out
}

proptest! {
    #![proptest_config(config(48))]

    /// Pending (docs/invariants.md, "What is not asserted"): tiles on the
    /// pixel grid of their output's scale. The model does not know the
    /// scale (limen sends it, `mirror::output`, but no input carries it),
    /// so at 1.25, 1.5 and 1.75 tile edges fall between pixels. Run with
    /// `--ignored` to see where.
    #[test]
    #[ignore = "pending: the model does not know output scales"]
    fn pending_tiles_on_the_pixel_grid(mode in mode(), steps in arb::steps(40)) {
        let mut world = World::new(Config { mode, ..Config::default() });
        for step in &steps {
            world.step(step);
            let targets = world.targets();
            let off = off_the_pixel_grid(&world, &targets);
            prop_assert!(off.is_empty(), "after {:?}: {}", step, off.join("\n"));
        }
    }
}

proptest! {
    #![proptest_config(config(48))]

    /// Pending (docs/invariants.md, "What is not asserted"): I-G8 and
    /// I-G11 after every update. The cases left are listed there.
    #[test]
    #[ignore = "pending: free windows asked more than their area or outside their hints in corner cases"]
    fn pending_free_windows_are_asked_within_reason(mode in mode(), steps in arb::steps(60)) {
        let mut world = World::new(Config { mode, ..Config::default() });
        for step in &steps {
            world.step(step);
            let targets = world.targets();
            let mut out = Vec::new();
            super::invariants::proposals(&world.model, &targets, &world.config, &mut out);
            prop_assert!(out.is_empty(), "after {:?}: {}", step, out.join("\n"));
        }
    }
}

/// Found by the properties: two outputs, a rule that sends every window to
/// workspace 2, two windows, fixed workspaces turned on, a restart. The
/// restart must put each window back on its numbered workspace, on the
/// output its tag names.
#[test]
fn fixed_workspaces_come_back_where_they_were_after_a_restart() {
    use super::arb::{GeomSpec, OpenSpec};
    use metator::geom::Size;
    let geom = |w, h, mode, scale, beside| GeomSpec {
        x: 0,
        y: 0,
        w,
        h,
        bar: 0,
        mode,
        scale,
        transform: 0,
        beside,
    };
    let open = Step::Open(OpenSpec {
        parent: None,
        modal: false,
        app: None,
        title: None,
        min: Size::new(0, 0),
        max: Size::new(0, 0),
        commit: None,
        bare: false,
    });
    let rule = metator::rules::Rule {
        app_id: Some(metator::rules::Pattern::parse("*").unwrap()),
        workspace: Some(2),
        ..Default::default()
    };
    let steps = [
        Step::Output(Out::Add {
            slot: 0,
            geom: geom(640, 480, (640, 480), 1.0, None),
            key: 0,
            identity: Some(0),
        }),
        Step::Output(Out::Add {
            slot: 1,
            geom: geom(291, 182, (320, 200), 1.1, Some(0)),
            key: 1,
            identity: Some(1),
        }),
        Step::Config(Cfg::Rules(vec![rule])),
        open.clone(),
        open,
        Step::Config(Cfg::Fixed(3)),
        Step::Restart,
    ];
    let mut world = World::new(Config::default());
    for (i, step) in steps.iter().enumerate() {
        if let Err(e) = play(&mut world, step) {
            panic!("step {i}: {step:?}: {e}");
        }
    }
}

proptest! {
    #![proptest_config(config(1024))]

    /// I-O1: a window dropped in the overview, onto any workspace at any
    /// point or between any two, leaves every output showing the workspace
    /// it showed and every other window on its workspace (windows on all
    /// workspaces and dialogs aside: the targets carry them); dropped
    /// between two with dynamic workspaces, it is on a workspace that was
    /// not there before (or, on an output that is not there, where it was). Every invariant holds after it (`play`).
    #[test]
    fn an_overview_drop_moves_only_the_window_dropped(
        mode in mode(),
        steps in arb::steps(40),
        window in 0..8usize,
        slot in 0..3usize,
        workspace in 0..6usize,
        x in -100.0..2100.0f64,
        y in -100.0..1300.0f64,
        between in any::<bool>(),
    ) {
        let Some(mut world) = settled(mode, &steps)? else { return Ok(()) };
        let Some(id) = world.window(window) else { return Ok(()) };
        let shown = |model: &Model| -> BTreeMap<OutputId, metator::model::WorkspaceId> {
            model.outputs().iter().filter_map(|o| Some((o.id, o.workspaces.get(o.active)?.id))).collect()
        };
        let placed = |model: &Model| -> BTreeMap<WindowId, metator::model::WorkspaceId> {
            model.windows().filter(|w| w.id != id && !w.sticky && w.info.parent.is_none()).map(|w| (w.id, w.workspace)).collect()
        };
        let all_workspaces = |model: &Model| -> BTreeSet<metator::model::WorkspaceId> {
            model.outputs().iter().flat_map(|o| o.workspaces.iter()).chain(model.homeless()).map(|w| w.id).collect()
        };
        let shown_before = shown(&world.model);
        let placed_before = placed(&world.model);
        let workspaces_before = all_workspaces(&world.model);
        let fixed = world.model.fixed_workspaces();
        let movable = world.model.window(id).is_some_and(|w| !w.minimized && w.info.placed.is_none());
        let was_on = world.model.window(id).map(|w| w.workspace);
        let drop = if between {
            Command::OverviewDropNew { window: WindowId(window as u64), output: OutputId(slot as u64), before: workspace }
        } else {
            Command::OverviewDrop {
                window: WindowId(window as u64),
                output: OutputId(slot as u64),
                workspace,
                at: metator::geom::PointF::new(x, y),
            }
        };
        play(&mut world, &Step::Command(drop)).map_err(TestCaseError::fail)?;
        world.targets();
        prop_assert_eq!(&shown_before, &shown(&world.model), "what each output shows");
        prop_assert_eq!(&placed_before, &placed(&world.model), "where the other windows are");
        // (Dropped on an output that is not there, it stays where it was.)
        if between && !fixed && movable {
            let now = world.model.window(id).map(|w| w.workspace);
            if let Some(now) = now.filter(|now| Some(*now) != was_on) {
                prop_assert!(!workspaces_before.contains(&now), "on a new workspace, not {:?}", now);
            }
        }
    }
}
