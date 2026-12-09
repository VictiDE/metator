//! Switching workspace, drawn as one transition (`[motion] workspace` of
//! limen.toml).
//!
//! When the shown workspace of an output changes, the windows of the one
//! that goes and of the one that comes move together:
//!
//! - **slide**: the outgoing workspace moves out by the distance `D` and
//!   the incoming one comes in from `D` on the other side, vertically, in
//!   the direction of the switch (an output's workspaces are a list from
//!   top to bottom: the next one is below). Both move with the same spring
//!   from rest, so the gap between them stays exactly `D` all the way: one
//!   sheet.
//! - **fade**: the outgoing workspace's windows fade out while the incoming
//!   one's fade in, with the same spring.
//! - **none**: at once (also with reduced motion and with motion off).
//!
//! metator moves each workspace's groups (`limen_node_v1` groups: its strip
//! of columns and its free windows) or its windows' opacity, and limen
//! animates; nothing is drawn by metator. This module is the plan, with no
//! I/O: it keeps, for each workspace in motion, the value its spring has
//! (a [`Track`], evaluated in closed form as limen does, so its value is
//! known at any moment without stepping it), says what to send, and when
//! the last one settles ([`Switches::due`]). The outgoing workspace's
//! windows stay shown until its track settles; then they are hidden and
//! its value goes back to rest while nobody sees it.
//!
//! A second switch during the first retargets what is moving from where it
//! is, with its velocity: a workspace on its way out that is switched back
//! to comes back from where it is; one on its way in that is left goes out
//! from where it is. Only a workspace that was at rest is put at its start
//! (`D` away, or transparent) before it moves.
//!
//! Each output is on its own: a switch on one leaves the others as they
//! are.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crate::model::{OutputId, WindowId, WorkspaceId};
use crate::motion::Spring;

/// How a switch of workspace is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Slide,
    Fade,
    None,
}

impl From<victi_config::WorkspaceMotion> for Kind {
    fn from(m: victi_config::WorkspaceMotion) -> Kind {
        match m {
            victi_config::WorkspaceMotion::Slide => Kind::Slide,
            victi_config::WorkspaceMotion::Fade => Kind::Fade,
            victi_config::WorkspaceMotion::None => Kind::None,
            // limen's to draw when it has an effect for it
            // (`crate::effect_hooks`), else a slide.
            victi_config::WorkspaceMotion::Look => Kind::Slide,
        }
    }
}

/// The transition and its spring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub kind: Kind,
    pub spring: Spring,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            kind: Kind::Slide,
            spring: crate::motion::WINDOW,
        }
    }
}

impl Params {
    /// From limen.toml's `[motion]` and victi.toml's appearance: the kind
    /// (none with motion off or reduced motion) and `[motion]`'s spring,
    /// which a look sets (`[style.motion]`).
    pub fn from_config(motion: &victi_config::MotionConfig, appearance: &victi_config::Appearance) -> Params {
        Params {
            kind: motion.workspace.resolve(motion, appearance).into(),
            spring: Spring {
                stiffness: motion.spring_stiffness,
                damping_ratio: motion.damping_ratio,
            },
        }
    }
}

/// Advances a spring whose displacement from its target is `x` and whose
/// velocity is `v` by `dt` seconds: limen's closed form
/// (`limen/src/motion/spring.rs`), so metator knows where limen has it.
pub fn step(spring: Spring, x: f64, v: f64, dt: f64) -> (f64, f64) {
    if dt <= 0.0 {
        return (x, v);
    }
    let omega = spring.stiffness.sqrt();
    let zeta = spring.damping_ratio;
    if (zeta - 1.0).abs() < 1e-9 {
        let b = v + omega * x;
        let e = (-omega * dt).exp();
        ((x + b * dt) * e, (v - omega * b * dt) * e)
    } else if zeta < 1.0 {
        let omega_d = omega * (1.0 - zeta * zeta).sqrt();
        let a = zeta * omega;
        let b = (v + a * x) / omega_d;
        let e = (-a * dt).exp();
        let (sin, cos) = (omega_d * dt).sin_cos();
        (
            e * (x * cos + b * sin),
            e * ((b * omega_d - a * x) * cos - (x * omega_d + a * b) * sin),
        )
    } else {
        let root = (zeta * zeta - 1.0).sqrt();
        let r1 = -omega * (zeta - root);
        let r2 = -omega * (zeta + root);
        let c2 = (v - r1 * x) / (r2 - r1);
        let c1 = x - c2;
        let (e1, e2) = ((r1 * dt).exp(), (r2 * dt).exp());
        (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
    }
}

/// When a track counts as arrived: as limen's tolerances for pixels and
/// for factors (`motion::target::Tolerance`), so the plan settles when
/// limen's motion does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerance {
    pub value: f64,
    pub velocity: f64,
}

pub const PIXELS: Tolerance = Tolerance {
    value: 0.05,
    velocity: 1.0,
};
pub const FACTOR: Tolerance = Tolerance {
    value: 1e-4,
    velocity: 1e-3,
};

/// When a workspace on its way out counts as gone: within a pixel of out
/// of sight (it is put back at rest, hidden, then), a little before limen's
/// motion ends, so that the window manager's update that hides it comes
/// while limen still moves and not after the screen has come to rest.
pub const PIXELS_GONE: Tolerance = Tolerance {
    value: 1.0,
    velocity: 40.0,
};
pub const FACTOR_GONE: Tolerance = Tolerance {
    value: 2e-3,
    velocity: 0.05,
};

/// The longest a track runs: limen ends a motion on its target after 10 s.
const MAX_MOTION: Duration = Duration::from_secs(10);

/// One value moving to its target with a spring, from `since`, where it
/// was `x0` from the target with velocity `v0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Track {
    pub target: f64,
    x0: f64,
    v0: f64,
    since: Duration,
    spring: Spring,
    pub tolerance: Tolerance,
    /// When it arrives ([`Track::arrives`]), worked out when it changes.
    arrival: Duration,
}

impl Track {
    /// At rest at `value`.
    pub fn at_rest(value: f64, now: Duration, spring: Spring, tolerance: Tolerance) -> Track {
        Track {
            target: value,
            x0: 0.0,
            v0: 0.0,
            since: now,
            spring,
            tolerance,
            arrival: now,
        }
    }

    /// The value and the velocity at `now`.
    pub fn state(&self, now: Duration) -> (f64, f64) {
        let dt = now.saturating_sub(self.since).as_secs_f64();
        if self.x0 == 0.0 && self.v0 == 0.0 {
            return (self.target, 0.0);
        }
        let (x, v) = step(self.spring, self.x0, self.v0, dt);
        (self.target + x, v)
    }

    pub fn value(&self, now: Duration) -> f64 {
        self.state(now).0
    }

    /// A new target: the value and the velocity carry on (limen's rule for
    /// a target that changes mid-way), with `spring` from now on.
    pub fn retarget(&mut self, target: f64, now: Duration, spring: Spring) {
        let (value, velocity) = self.state(now);
        self.target = target;
        self.x0 = value - target;
        self.v0 = velocity;
        self.since = now;
        self.spring = spring;
        self.arrival = self.arrival_from_start();
    }

    /// Put at `value` at once, at rest there (limen: a moment of direct
    /// mode, or an instant motion), still going to its target.
    pub fn jump(&mut self, value: f64, now: Duration) {
        self.x0 = value - self.target;
        self.v0 = 0.0;
        self.since = now;
        self.arrival = self.arrival_from_start();
    }

    /// When it arrives: within the tolerance of its target, value and
    /// velocity. Looked for in steps of 4 ms (a frame at 240 Hz), at most
    /// `MAX_MOTION` on.
    pub fn arrives(&self) -> Duration {
        self.arrival
    }

    fn arrival_from_start(&self) -> Duration {
        let arrived = |x: f64, v: f64| x.abs() < self.tolerance.value && v.abs() < self.tolerance.velocity;
        if arrived(self.x0, self.v0) {
            return self.since;
        }
        const STEP: f64 = 0.004;
        let (mut x, mut v) = (self.x0, self.v0);
        let mut t = 0.0;
        while t < MAX_MOTION.as_secs_f64() {
            (x, v) = step(self.spring, x, v, STEP);
            t += STEP;
            if arrived(x, v) {
                break;
            }
        }
        self.since + Duration::from_secs_f64(t.min(MAX_MOTION.as_secs_f64()))
    }
}

/// What an output shows, as an update sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub output: OutputId,
    /// Its workspaces, top to bottom.
    pub workspaces: Vec<WorkspaceId>,
    pub active: WorkspaceId,
    /// How far a workspace slides to be out of sight (the output's height,
    /// more for windows that reach past its edges).
    pub distance: f64,
    /// No transition on this output now (the overview lays its windows out
    /// itself): a switch is a cut.
    pub quiet: bool,
}

/// A transition that began in this update.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Start {
    pub output: OutputId,
    pub from: WorkspaceId,
    pub to: WorkspaceId,
    pub kind: Kind,
    /// +1: the incoming workspace is below the outgoing one (it comes up
    /// from below); -1: above.
    pub direction: f64,
}

/// A workspace in motion.
#[derive(Debug, Clone, PartialEq)]
struct Moving {
    kind: Kind,
    output: OutputId,
    track: Track,
    /// On its way out: its windows are shown only while it moves.
    leaving: bool,
    /// Its windows shown when it began to leave: shown until it arrives.
    held: BTreeSet<WindowId>,
}

/// What one output was last seen showing.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    workspaces: Vec<WorkspaceId>,
    active: WorkspaceId,
}

/// The transitions of all outputs.
#[derive(Debug, Default)]
pub struct Switches {
    outputs: BTreeMap<OutputId, Shown>,
    moving: BTreeMap<WorkspaceId, Moving>,
    /// Values to put a workspace at, at once, in this update: a slide's
    /// offset (logical pixels) or a fade's opacity. Taken by the
    /// connection ([`Switches::take_jumps`]).
    jumps: Vec<(WorkspaceId, Kind, f64)>,
    /// Workspaces that arrived out of sight in this update: back to rest
    /// (offset 0, opacity 1) at once, their windows hidden.
    arrived: Vec<(WorkspaceId, Kind)>,
    /// Transitions started, all time (tests, the debug state).
    pub started: u64,
}

impl Switches {
    /// One update's look at the outputs: begins a transition on each one
    /// whose shown workspace changed, retargets those under way, and ends
    /// those that arrived by `now`. Returns the transitions begun.
    pub fn observe(&mut self, now: Duration, seen: &[Seen], params: Params) -> Vec<Start> {
        self.settle(now);
        let mut starts = Vec::new();
        // Every workspace known before this update, and now.
        let known: BTreeSet<WorkspaceId> = self
            .outputs
            .values()
            .flat_map(|o| o.workspaces.iter().copied())
            .collect();
        let alive: BTreeSet<WorkspaceId> = seen.iter().flat_map(|s| s.workspaces.iter().copied()).collect();
        // Outputs that went: what moved there stops (their workspaces are
        // elsewhere now, or gone).
        let gone: Vec<OutputId> = self
            .outputs
            .keys()
            .copied()
            .filter(|o| !seen.iter().any(|s| s.output == *o))
            .collect();
        for o in gone {
            self.outputs.remove(&o);
            self.cut_output(o);
        }
        for s in seen {
            let Some(was) = self.outputs.insert(
                s.output,
                Shown {
                    workspaces: s.workspaces.clone(),
                    active: s.active,
                },
            ) else {
                continue;
            };
            // A workspace that moved to another output stops here.
            let strays: Vec<WorkspaceId> = self
                .moving
                .iter()
                .filter(|(ws, m)| m.output == s.output && !s.workspaces.contains(ws))
                .map(|(ws, _)| *ws)
                .collect();
            for ws in strays {
                self.cut(ws);
            }
            if s.quiet {
                // The overview lays this output's windows out: nothing of
                // a transition under it.
                self.cut_output(s.output);
                continue;
            }
            if was.active == s.active {
                continue;
            }
            let (from, to) = (was.active, s.active);
            // Only between two workspaces of this output: one that came from
            // another output, or left for one, is shown or hidden at once.
            // (One removed as it was left counts as this output's; one made
            // now too.)
            let from_here = s.workspaces.contains(&from) || !alive.contains(&from);
            let to_here = was.workspaces.contains(&to) || !known.contains(&to);
            let kind = params.kind;
            if kind == Kind::None || !from_here || !to_here {
                self.cut_output(s.output);
                continue;
            }
            // Of another kind under way: those end first.
            let other_kind: Vec<WorkspaceId> = self
                .moving
                .iter()
                .filter(|(_, m)| m.output == s.output && m.kind != kind)
                .map(|(ws, _)| *ws)
                .collect();
            for ws in other_kind {
                self.cut(ws);
            }
            let index = |list: &[WorkspaceId], ws: WorkspaceId| list.iter().position(|w| *w == ws);
            // Down the list (or to a workspace made at its end): the new one
            // comes from below.
            let direction = match (index(&was.workspaces, from), index(&was.workspaces, to)) {
                (Some(a), Some(b)) if b < a => -1.0,
                (Some(_), Some(_)) => 1.0,
                (_, None) => 1.0,
                (None, Some(b)) => match index(&s.workspaces, to) {
                    Some(now_b) if now_b < b => -1.0,
                    _ => 1.0,
                },
            };
            let d = s.distance.max(1.0);
            let (rest, out_value, in_start, tolerance, gone) = match kind {
                Kind::Slide => (0.0, -direction * d, direction * d, PIXELS, PIXELS_GONE),
                _ => (1.0, 0.0, 0.0, FACTOR, FACTOR_GONE),
            };
            let spring = params.spring;
            // The one that goes: from where it is.
            let leaving = self.moving.entry(from).or_insert_with(|| Moving {
                kind,
                output: s.output,
                track: Track::at_rest(rest, now, spring, tolerance),
                leaving: true,
                held: BTreeSet::new(),
            });
            leaving.leaving = true;
            leaving.track.tolerance = gone;
            leaving.track.retarget(out_value, now, spring);
            // The one that comes: from where it is if it is under way, else
            // from its start.
            match self.moving.get_mut(&to) {
                Some(m) => {
                    m.leaving = false;
                    m.held.clear();
                    m.track.tolerance = tolerance;
                    m.track.retarget(rest, now, spring);
                }
                None => {
                    let mut track = Track::at_rest(rest, now, spring, tolerance);
                    track.jump(in_start, now);
                    self.jumps.push((to, kind, in_start));
                    self.moving.insert(
                        to,
                        Moving {
                            kind,
                            output: s.output,
                            track,
                            leaving: false,
                            held: BTreeSet::new(),
                        },
                    );
                }
            }
            self.started += 1;
            starts.push(Start {
                output: s.output,
                from,
                to,
                kind,
                direction,
            });
        }
        // Workspaces that no longer exist.
        self.moving.retain(|ws, _| alive.contains(ws));
        starts
    }

    /// Keeps `windows` (the outgoing workspace's, shown when it began to
    /// leave) shown until it arrives.
    pub fn hold(&mut self, ws: WorkspaceId, windows: impl IntoIterator<Item = WindowId>) {
        if let Some(m) = self.moving.get_mut(&ws).filter(|m| m.leaving) {
            m.held.extend(windows);
        }
    }

    /// Whether `window` of `ws` is kept shown (its workspace on its way
    /// out).
    pub fn held(&self, ws: WorkspaceId, window: WindowId) -> bool {
        self.moving
            .get(&ws)
            .is_some_and(|m| m.leaving && m.held.contains(&window))
    }

    /// Ends the transitions whose tracks arrived by `now`.
    fn settle(&mut self, now: Duration) {
        let done: Vec<WorkspaceId> = self
            .moving
            .iter()
            .filter(|(_, m)| m.track.arrives() <= now)
            .map(|(ws, _)| *ws)
            .collect();
        for ws in done {
            if let Some(m) = self.moving.remove(&ws)
                && m.leaving
            {
                self.arrived.push((ws, m.kind));
            }
        }
    }

    /// Ends the transition of one workspace at once: the outgoing one is
    /// hidden and put back at rest, the incoming one put at rest.
    fn cut(&mut self, ws: WorkspaceId) {
        if let Some(m) = self.moving.remove(&ws) {
            let rest = if m.kind == Kind::Slide { 0.0 } else { 1.0 };
            if m.leaving {
                self.arrived.push((ws, m.kind));
            } else {
                self.jumps.push((ws, m.kind, rest));
            }
        }
    }

    fn cut_output(&mut self, output: OutputId) {
        let mine: Vec<WorkspaceId> = self
            .moving
            .iter()
            .filter(|(_, m)| m.output == output)
            .map(|(ws, _)| *ws)
            .collect();
        for ws in mine {
            self.cut(ws);
        }
    }

    /// Everything at rest at once (the session locked, motion turned off).
    pub fn cut_all(&mut self) {
        let all: Vec<WorkspaceId> = self.moving.keys().copied().collect();
        for ws in all {
            self.cut(ws);
        }
    }

    /// The jumps of this update: (workspace, kind, value).
    pub fn take_jumps(&mut self) -> Vec<(WorkspaceId, Kind, f64)> {
        std::mem::take(&mut self.jumps)
    }

    /// The workspaces that arrived out of sight since the last update:
    /// hidden, and put back at rest.
    pub fn take_arrived(&mut self) -> Vec<(WorkspaceId, Kind)> {
        std::mem::take(&mut self.arrived)
    }

    /// A workspace's slide: its target offset (0 at rest).
    pub fn slide_target(&self, ws: WorkspaceId) -> f64 {
        self.moving
            .get(&ws)
            .filter(|m| m.kind == Kind::Slide)
            .map_or(0.0, |m| m.track.target)
    }

    /// A workspace's slide offset at `now` (0 at rest).
    pub fn slide_now(&self, ws: WorkspaceId, now: Duration) -> f64 {
        self.moving
            .get(&ws)
            .filter(|m| m.kind == Kind::Slide)
            .map_or(0.0, |m| m.track.value(now))
    }

    /// A workspace's fade: its target opacity (1 at rest).
    pub fn fade_target(&self, ws: WorkspaceId) -> f64 {
        self.moving
            .get(&ws)
            .filter(|m| m.kind == Kind::Fade)
            .map_or(1.0, |m| m.track.target)
    }

    /// Whether a workspace is in motion (its groups are confined to the
    /// whole output meanwhile).
    pub fn is_moving(&self, ws: WorkspaceId) -> bool {
        self.moving.contains_key(&ws)
    }

    /// Whether anything is in motion.
    pub fn is_empty(&self) -> bool {
        self.moving.is_empty()
    }

    /// When the next track arrives: the update then ends it.
    pub fn due(&self) -> Option<Duration> {
        self.moving.values().map(|m| m.track.arrives()).min()
    }

    /// The workspaces in motion, for the shell's state and the tests:
    /// (workspace, kind, leaving, value now, target).
    pub fn describe(&self, now: Duration) -> Vec<(WorkspaceId, Kind, bool, f64, f64)> {
        self.moving
            .iter()
            .map(|(ws, m)| (*ws, m.kind, m.leaving, m.track.value(now), m.track.target))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: WorkspaceId = WorkspaceId(1);
    const B: WorkspaceId = WorkspaceId(2);
    const C: WorkspaceId = WorkspaceId(3);
    const L: OutputId = OutputId(1);
    const R: OutputId = OutputId(2);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn seen(output: OutputId, workspaces: &[WorkspaceId], active: WorkspaceId) -> Seen {
        Seen {
            output,
            workspaces: workspaces.to_vec(),
            active,
            distance: 720.0,
            quiet: false,
        }
    }

    fn params(kind: Kind) -> Params {
        Params {
            kind,
            spring: crate::motion::WINDOW,
        }
    }

    /// Updates at each time something is due, as the main loop starts
    /// them, until nothing moves: the time of the last.
    fn run_out(s: &mut Switches, seen: &[Seen], params: Params) -> Duration {
        let mut last = Duration::ZERO;
        for _ in 0..4 {
            let Some(due) = s.due() else { return last };
            s.observe(due, seen, params);
            last = due;
        }
        panic!("still moving after four updates: {:?}", s.describe(last));
    }

    #[test]
    fn the_spring_lands_where_limen_has_it_however_the_time_is_cut() {
        let s = crate::motion::WINDOW;
        let (x1, v1) = step(s, -500.0, 0.0, 0.1);
        let (mut x, mut v) = (-500.0, 0.0);
        for _ in 0..10 {
            (x, v) = step(s, x, v, 0.01);
        }
        assert!((x - x1).abs() < 1e-6 && (v - v1).abs() < 1e-6);
        for zeta in [0.4, 1.0, 2.0] {
            let s = Spring {
                stiffness: 600.0,
                damping_ratio: zeta,
            };
            let mut t = Track::at_rest(0.0, ms(0), s, PIXELS);
            t.jump(300.0, ms(0));
            let at = t.arrives();
            let (x, v) = t.state(at);
            assert!(x.abs() < PIXELS.value && v.abs() < PIXELS.velocity, "ζ {zeta}: {x} {v}");
            assert!(at < ms(3000), "ζ {zeta}: {at:?}");
        }
    }

    #[test]
    fn a_switch_down_slides_the_old_workspace_up_and_the_new_one_in_from_below() {
        let mut s = Switches::default();
        assert!(s.observe(ms(0), &[seen(L, &[A, B], A)], params(Kind::Slide)).is_empty());
        let starts = s.observe(ms(10), &[seen(L, &[A, B], B)], params(Kind::Slide));
        assert_eq!(starts.len(), 1);
        assert_eq!((starts[0].from, starts[0].to, starts[0].direction), (A, B, 1.0));
        assert_eq!(s.take_jumps(), vec![(B, Kind::Slide, 720.0)]);
        assert_eq!(s.slide_target(A), -720.0);
        assert_eq!(s.slide_target(B), 0.0);
        // One sheet: the gap between them stays the distance.
        for t in [10, 40, 80, 150, 300] {
            let (a, b) = (s.slide_now(A, ms(t)), s.slide_now(B, ms(t)));
            assert!((b - a - 720.0).abs() < 1e-6, "at {t} ms: {a} {b}");
        }
        // Halfway at some point, then at rest.
        assert!(s.slide_now(B, ms(80)) < 400.0 && s.slide_now(B, ms(80)) > 10.0);
        let due = s.due().expect("something moves");
        assert!(due > ms(150) && due < ms(800), "{due:?}");
        // The one that leaves is gone first (out of sight within a pixel),
        // the one that comes rests a little later.
        s.observe(due, &[seen(L, &[A, B], B)], params(Kind::Slide));
        assert!(!s.is_moving(A) && s.is_moving(B));
        let end = run_out(&mut s, &[seen(L, &[A, B], B)], params(Kind::Slide));
        assert!(end < ms(1200), "{end:?}");
        assert!(s.is_empty());
        assert_eq!(s.due(), None, "nothing at rest");
        assert_eq!(s.take_arrived(), vec![(A, Kind::Slide)]);
        // Back up: the old one comes from above.
        let starts = s.observe(ms(2000), &[seen(L, &[A, B], A)], params(Kind::Slide));
        assert_eq!(starts[0].direction, -1.0);
        assert_eq!(s.take_jumps(), vec![(A, Kind::Slide, -720.0)]);
        assert_eq!(s.slide_target(B), 720.0);
    }

    #[test]
    fn a_second_switch_retargets_from_where_it_is_without_a_jump() {
        let mut s = Switches::default();
        s.observe(ms(0), &[seen(L, &[A, B, C], A)], params(Kind::Slide));
        s.observe(ms(0), &[seen(L, &[A, B, C], B)], params(Kind::Slide));
        s.take_jumps();
        s.hold(A, [WindowId(7)]);
        assert!(s.held(A, WindowId(7)));
        // Back to A mid-way: A turns round where it is, B goes back down.
        let (a, b) = (s.slide_now(A, ms(60)), s.slide_now(B, ms(60)));
        let starts = s.observe(ms(60), &[seen(L, &[A, B, C], A)], params(Kind::Slide));
        assert_eq!(starts.len(), 1);
        assert!(s.take_jumps().is_empty(), "nothing under way jumps");
        assert!((s.slide_now(A, ms(60)) - a).abs() < 1e-9);
        assert!((s.slide_now(B, ms(60)) - b).abs() < 1e-9);
        assert!(!s.held(A, WindowId(7)), "A is coming back: shown by the model");
        assert_eq!(s.slide_target(B), 720.0);
        // The value stays continuous across the retarget, frame by frame.
        let mut last = s.slide_now(A, ms(60));
        for t in (64..400).step_by(4) {
            let v = s.slide_now(A, ms(t));
            assert!((v - last).abs() < 60.0, "a jump at {t} ms: {last} → {v}");
            last = v;
        }
        // On to C while B is still going: B keeps going, C comes in.
        let starts = s.observe(ms(100), &[seen(L, &[A, B, C], C)], params(Kind::Slide));
        assert_eq!(starts[0].from, A);
        assert_eq!(s.take_jumps(), vec![(C, Kind::Slide, 720.0)]);
        assert_eq!(s.slide_target(A), -720.0);
        assert_eq!(s.slide_target(B), 720.0, "B goes on out where it went");
        let due = s.due().unwrap();
        s.observe(due + ms(1000), &[seen(L, &[A, B, C], C)], params(Kind::Slide));
        assert!(s.is_empty());
        let mut arrived = s.take_arrived();
        arrived.sort_by_key(|(ws, _)| *ws);
        assert_eq!(arrived, vec![(A, Kind::Slide), (B, Kind::Slide)]);
    }

    #[test]
    fn reduced_motion_or_none_switches_at_once() {
        let mut s = Switches::default();
        s.observe(ms(0), &[seen(L, &[A, B], A)], params(Kind::None));
        assert!(s.observe(ms(10), &[seen(L, &[A, B], B)], params(Kind::None)).is_empty());
        assert!(s.is_empty() && s.take_jumps().is_empty() && s.due().is_none());
        // Turned off mid-way: what moves is put at rest.
        s.observe(ms(20), &[seen(L, &[A, B], A)], params(Kind::Slide));
        assert_eq!(s.take_jumps(), vec![(A, Kind::Slide, -720.0)]);
        // Turned off as B is asked for again: both at rest at once (which
        // one is shown is then the model's alone).
        s.observe(ms(30), &[seen(L, &[A, B], B)], params(Kind::None));
        assert!(s.is_empty() && s.due().is_none());
        assert_eq!(
            s.take_jumps(),
            vec![(A, Kind::Slide, 0.0)],
            "the one that was coming: at rest"
        );
        assert_eq!(
            s.take_arrived(),
            vec![(B, Kind::Slide)],
            "the one that was going: at rest"
        );
    }

    #[test]
    fn only_the_output_that_switches_moves() {
        let mut s = Switches::default();
        let d = WorkspaceId(10);
        let e = WorkspaceId(11);
        s.observe(ms(0), &[seen(L, &[A, B], A), seen(R, &[d, e], d)], params(Kind::Slide));
        let starts = s.observe(ms(5), &[seen(L, &[A, B], B), seen(R, &[d, e], d)], params(Kind::Slide));
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].output, L);
        assert!(!s.is_moving(d) && !s.is_moving(e));
        // The other output switches meanwhile: its own transition, the first
        // one goes on.
        s.observe(ms(50), &[seen(L, &[A, B], B), seen(R, &[d, e], e)], params(Kind::Slide));
        assert!(s.is_moving(A) && s.is_moving(B) && s.is_moving(d) && s.is_moving(e));
        assert_eq!(s.slide_target(A), -720.0);
    }

    #[test]
    fn a_workspace_from_another_output_or_the_overview_is_a_cut() {
        let mut s = Switches::default();
        let d = WorkspaceId(10);
        s.observe(ms(0), &[seen(L, &[A, B], A), seen(R, &[d], d)], params(Kind::Slide));
        // A moved to the right output, which shows it: no transition there,
        // and on the left B comes at once (A is not this output's).
        let starts = s.observe(ms(5), &[seen(L, &[B], B), seen(R, &[d, A], A)], params(Kind::Slide));
        assert!(starts.is_empty(), "{starts:?}");
        let mut quiet = seen(L, &[B, C], C);
        quiet.quiet = true;
        assert!(
            s.observe(ms(10), &[quiet, seen(R, &[d, A], A)], params(Kind::Slide))
                .is_empty()
        );
    }

    #[test]
    fn a_workspace_made_at_the_end_comes_from_below_and_one_removed_goes() {
        let mut s = Switches::default();
        s.observe(ms(0), &[seen(L, &[A], A)], params(Kind::Slide));
        let starts = s.observe(ms(5), &[seen(L, &[A, B], B)], params(Kind::Slide));
        assert_eq!(starts[0].direction, 1.0);
        // A (empty) is removed as it is left: its track goes with it.
        s.observe(ms(10), &[seen(L, &[B], B)], params(Kind::Slide));
        assert!(!s.is_moving(A) && s.is_moving(B));
    }

    #[test]
    fn a_fade_goes_from_transparent_to_opaque_and_back() {
        let mut s = Switches::default();
        s.observe(ms(0), &[seen(L, &[A, B], A)], params(Kind::Fade));
        s.observe(ms(0), &[seen(L, &[A, B], B)], params(Kind::Fade));
        assert_eq!(s.take_jumps(), vec![(B, Kind::Fade, 0.0)]);
        assert_eq!(s.fade_target(A), 0.0);
        assert_eq!(s.fade_target(B), 1.0);
        assert_eq!(s.slide_target(A), 0.0, "a fade moves nothing");
        // A slide asked for while a fade runs ends the fade first.
        s.observe(ms(30), &[seen(L, &[A, B], A)], params(Kind::Slide));
        assert_eq!(s.fade_target(A), 1.0);
        run_out(&mut s, &[seen(L, &[A, B], A)], params(Kind::Slide));
        assert!(s.is_empty());
    }

    #[test]
    fn settled_means_no_more_wakes() {
        let mut s = Switches::default();
        s.observe(ms(0), &[seen(L, &[A, B], A)], params(Kind::Slide));
        s.observe(ms(0), &[seen(L, &[A, B], B)], params(Kind::Slide));
        let due = s.due().unwrap();
        // Before it: still moving, and the update then ends it.
        s.observe(due - ms(1), &[seen(L, &[A, B], B)], params(Kind::Slide));
        assert!(!s.is_empty() && s.due() == Some(due));
        let due = run_out(&mut s, &[seen(L, &[A, B], B)], params(Kind::Slide));
        assert!(s.is_empty());
        assert_eq!(s.due(), None);
        // Further updates change nothing.
        s.observe(due + ms(500), &[seen(L, &[A, B], B)], params(Kind::Slide));
        assert!(s.take_jumps().iter().all(|(ws, _, _)| *ws != A));
        assert!(s.is_empty());
    }
}
