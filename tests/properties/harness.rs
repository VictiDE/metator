//! Runs generated steps on a model the way the connection would feed it,
//! and keeps what a fresh metator would learn from limen (outputs, windows,
//! the configuration) for a restart.

use std::collections::BTreeMap;

use metator::geom::{IRect, PointF, Size};
use metator::layout::{Kind, LayoutParams};
use metator::model::{
    Command, Effect, FocusPolicy, Input, Mode, Model, NamedWorkspace, OutputId, PointerAction, Request, SeatId,
    Targets, WindowId, WindowInfo,
};
use metator::rules::Rule;
use metator::stack::snap::SnapSettings;
use metator::wire::{read_tag, write_tag};

use metator::bindings::gesture::{Gesture, Outcome, SWIPE_FINGERS};

use super::arb::{
    self, APPS, At, Att, Cancel, Cfg, DragEnd, DragSpec, GeomSpec, IDENTITIES, InfoSpec, KEYS, Out, Ptr, Req, Scaled,
    Step, Swipe, SwipeEnd, TITLES,
};
use super::invariants::Protocol;

/// What one output slot is now.
#[derive(Debug, Clone)]
pub struct Slot {
    pub id: OutputId,
    pub key: String,
    pub identity: Option<String>,
    /// The logical geometry: the mode at the scale, turned.
    pub geometry: IRect,
    pub bar: i32,
    /// The mode in pixels (before the transform), the scale, the transform.
    pub mode: (i32, i32),
    pub scale: f64,
    pub transform: u8,
}

impl Slot {
    pub fn area(&self) -> IRect {
        usable(self.geometry, self.bar)
    }

    /// Its geometry as a spec (to plug it in again).
    pub fn spec(&self) -> GeomSpec {
        GeomSpec {
            x: self.geometry.x,
            y: self.geometry.y,
            w: self.geometry.w,
            h: self.geometry.h,
            bar: self.bar,
            mode: self.mode,
            scale: self.scale,
            transform: self.transform,
            beside: None,
        }
    }

    fn set(&mut self, geom: GeomSpec) {
        self.geometry = IRect::new(geom.x, geom.y, geom.w, geom.h);
        self.bar = geom.bar;
        self.mode = geom.mode;
        self.scale = geom.scale;
        self.transform = geom.transform;
    }
}

/// The usable area of a geometry with a bar at the top (positive) or the
/// bottom (negative).
pub fn usable(geometry: IRect, bar: i32) -> IRect {
    let bar_h = bar.unsigned_abs().min(geometry.h.max(0) as u32) as i32;
    if bar >= 0 {
        IRect::new(geometry.x, geometry.y + bar_h, geometry.w, geometry.h - bar_h)
    } else {
        IRect::new(geometry.x, geometry.y, geometry.w, geometry.h - bar_h)
    }
}

/// The configuration as the last reload gave it.
#[derive(Debug, Clone)]
pub struct Config {
    pub mode: Mode,
    pub params: LayoutParams,
    pub rules: Vec<Rule>,
    pub focus: FocusPolicy,
    pub layouts: (Kind, Vec<Kind>),
    pub snap: SnapSettings,
    pub named: Vec<NamedWorkspace>,
    pub remember: bool,
    /// `[fixed_workspaces] count` (0: dynamic workspaces).
    pub fixed: usize,
    /// Dialogs that became modal after they opened (not configuration,
    /// but what the checks need to know: their parent may keep focus).
    pub late_modal: std::collections::BTreeSet<WindowId>,
    /// A rule kept (or keeps) windows from taking focus when they open.
    pub quiet: bool,
    /// The last step moved the pointer during a grab.
    pub moved: bool,
    /// Windows the pointer moved or resized: their free geometry is what
    /// the user made it, also larger than their output (I-G8, I-G11).
    pub handled: std::collections::BTreeSet<WindowId>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: Mode::Scrolling,
            params: LayoutParams::default(),
            rules: Vec::new(),
            focus: FocusPolicy::default(),
            layouts: (Kind::Columns, Kind::ALL.to_vec()),
            snap: SnapSettings::default(),
            named: Vec::new(),
            remember: true,
            fixed: 0,
            late_modal: Default::default(),
            quiet: false,
            moved: false,
            handled: Default::default(),
        }
    }
}

impl Config {
    /// A model as metator starts it with this configuration.
    pub fn model(&self) -> Model {
        let mut model = Model::new(self.mode, self.params);
        model.apply(Input::Rules(self.rules.clone()));
        model.apply(Input::Focus(self.focus));
        model.set_layouts(self.layouts.0, &self.layouts.1);
        model.set_snap(self.snap);
        model.set_named_workspaces(self.named.clone());
        model.set_remember(self.remember);
        model.set_fixed(self.fixed);
        model
    }
}

/// What a step did that the checks need to know.
#[derive(Debug, Default, Clone)]
pub struct Note {
    /// An output appeared, went, changed or was renamed.
    pub outputs_changed: bool,
    /// The step was a restart; the check compares with the old model.
    pub restarted: bool,
}

/// The model and what is around it.
pub struct World {
    pub model: Model,
    pub config: Config,
    pub slots: [Option<Slot>; arb::SLOTS],
    next_output: u64,
    next_window: u64,
    /// Live windows in the order they opened.
    pub live: Vec<WindowId>,
    pub info: BTreeMap<WindowId, WindowInfo>,
    pub sizes: BTreeMap<WindowId, Size>,
    /// Effects taken since the last check, with the inputs that caused them.
    pub effects: Vec<Effect>,
    /// Inputs applied so far, for messages.
    pub log: Vec<String>,
    pub restarts: usize,
    /// The effects of every update so far, checked as they come.
    pub protocol: Protocol,
    /// What the protocol check found.
    pub violations: Vec<String>,
    /// Every free geometry each window had after a step: what an output
    /// that comes back may give back exactly.
    pub seen_free: BTreeMap<WindowId, std::collections::BTreeSet<IRect>>,
    /// Windows closed in an earlier update, and in this one.
    closed_earlier: std::collections::BTreeSet<WindowId>,
    closed_now: Vec<WindowId>,
    /// External changes given to the model so far: every input but what
    /// windows commit and say about themselves (new size hints aside), and
    /// every setting (`Model::settling` counts proposals since the last
    /// one).
    pub external: usize,
    /// Every update's targets are kept here while `record` is on (the
    /// clients of `settle.rs` get each update's proposals).
    pub record: bool,
    pub recorded: Vec<Targets>,
    /// The primary output, as limen says.
    pub primary: Option<OutputId>,
    /// The touchpad gesture under way and whether the overview is open, as
    /// the connection keeps them (`Wm::gesture_event`, wire.rs).
    pub gesture: Option<Gesture>,
    pub overview: bool,
}

impl World {
    pub fn new(config: Config) -> World {
        World {
            model: config.model(),
            config,
            slots: Default::default(),
            next_output: 1,
            next_window: 1,
            live: Vec::new(),
            info: BTreeMap::new(),
            sizes: BTreeMap::new(),
            effects: Vec::new(),
            log: Vec::new(),
            restarts: 0,
            protocol: Protocol::default(),
            violations: Vec::new(),
            seen_free: BTreeMap::new(),
            closed_earlier: Default::default(),
            closed_now: Vec::new(),
            external: 0,
            record: false,
            recorded: Vec::new(),
            primary: None,
            gesture: None,
            overview: false,
        }
    }

    pub fn apply(&mut self, input: Input) {
        self.log.push(format!("{input:?}"));
        if !matches!(
            input,
            Input::WindowResized { .. }
                | Input::WindowAnswered { .. }
                | Input::WindowInfo { .. }
                | Input::Urgent { .. }
                | Input::Bell { .. }
        ) {
            self.external += 1;
        }
        // New size hints are a window's request (I-G13).
        if let Input::WindowInfo { id, info } = &input
            && self.model.window(*id).is_some_and(|w| w.info.hints() != info.hints())
        {
            self.external += 1;
        }
        if let Input::WindowClosed { id } = input {
            if self.live.contains(&id) {
                self.closed_now.push(id);
            }
            self.live.retain(|&w| w != id);
            self.info.remove(&id);
            self.sizes.remove(&id);
            for info in self.info.values_mut() {
                if info.parent == Some(id) {
                    info.parent = None;
                }
            }
        }
        if let Input::PointerOpMotion { seat, .. } = input
            && let Some(grab) = self.model.grab().filter(|g| g.seat == seat)
        {
            self.config.moved = true;
            self.config.handled.insert(grab.window);
        }
        self.model.apply(input);
        self.effects.extend(self.model.take_effects());
    }

    pub fn window(&self, index: usize) -> Option<WindowId> {
        (!self.live.is_empty()).then(|| self.live[index % self.live.len()])
    }

    fn slot_id(&self, slot: usize) -> OutputId {
        self.slots[slot % arb::SLOTS].as_ref().map_or(OutputId(999), |s| s.id)
    }

    /// A point on an output (the slot's, else the first present).
    pub fn point(&self, at: At) -> Option<PointF> {
        let slot = self.slots[at.slot % arb::SLOTS]
            .as_ref()
            .or_else(|| self.slots.iter().flatten().next())?;
        let g = slot.geometry;
        let x = f64::from(g.x) + at.fx * f64::from((g.w - 1).max(0));
        let y = f64::from(g.y) + at.fy * f64::from((g.h - 1).max(0));
        Some(PointF::new(x.floor(), y.floor()))
    }

    /// An update: the targets, and the effects of the update checked.
    pub fn targets(&mut self) -> Targets {
        let targets = self.model.targets();
        self.effects.extend(self.model.take_effects());
        let effects = std::mem::take(&mut self.effects);
        self.protocol
            .update(&effects, &self.model, &self.closed_earlier, &mut self.violations);
        self.closed_earlier.extend(self.closed_now.drain(..));
        if self.record {
            self.recorded.push(targets.clone());
        }
        targets
    }

    /// Runs one step.
    pub fn step(&mut self, step: &Step) -> Note {
        let mut note = Note::default();
        self.config.moved = false;
        match step {
            Step::Open(spec) => {
                let id = WindowId(self.next_window);
                self.next_window += 1;
                let parent = spec.parent.and_then(|p| self.window(p));
                let info = WindowInfo {
                    identifier: Some(format!("w{}", id.0)),
                    app_id: spec.app.map(|a| APPS[a].to_owned()),
                    title: spec.title.map(|t| TITLES[t].to_owned()),
                    parent,
                    modal: spec.modal && parent.is_some(),
                    min_size: spec.min,
                    max_size: spec.max,
                    pid: None,
                    launched_on: None,
                    placed: None,
                };
                self.live.push(id);
                if spec.bare {
                    self.info.insert(id, WindowInfo::default());
                    self.apply(Input::WindowAdded { id });
                } else {
                    self.info.insert(id, info.clone());
                    self.apply(Input::WindowOpened { id, info });
                }
                if let Some(size) = spec.commit {
                    self.sizes.insert(id, size);
                    self.apply(Input::WindowResized { id, size });
                }
            }
            Step::Close(i) => {
                if let Some(id) = self.window(*i) {
                    self.apply(Input::WindowClosed { id });
                }
            }
            Step::Commit(i, size) => {
                if let Some(id) = self.window(*i) {
                    self.sizes.insert(id, *size);
                    self.apply(Input::WindowResized { id, size: *size });
                }
            }
            Step::Info(i, spec) => {
                let Some(id) = self.window(*i) else {
                    return note;
                };
                let mut info = self.info[&id].clone();
                match spec {
                    InfoSpec::Title(t) => info.title = t.map(|t| TITLES[t].to_owned()),
                    InfoSpec::Hints(min, max) => {
                        info.min_size = *min;
                        info.max_size = *max;
                    }
                    InfoSpec::Parent(p) => {
                        info.parent = p.and_then(|p| self.window(p)).filter(|&p| p != id);
                        if info.modal {
                            self.config.late_modal.insert(id);
                        }
                    }
                    InfoSpec::Modal(m) => {
                        if *m && !info.modal {
                            self.config.late_modal.insert(id);
                        }
                        info.modal = *m;
                    }
                }
                self.info.insert(id, info.clone());
                self.apply(Input::WindowInfo { id, info });
            }
            Step::Click(i) => {
                if let Some(id) = self.window(*i) {
                    self.apply(Input::WindowClicked { id });
                }
            }
            Step::Request(i, req) => {
                if let Some(id) = self.window(*i) {
                    let request = match *req {
                        Req::Move(seat) => Request::Move { seat: SeatId(seat) },
                        Req::Resize(seat, bits) => Request::Resize {
                            seat: SeatId(seat),
                            edges: arb::edges(bits),
                        },
                        Req::Maximize => Request::Maximize,
                        Req::Unmaximize => Request::Unmaximize,
                        Req::Fullscreen(o) => Request::Fullscreen {
                            output: o.map(|o| self.slot_id(o)),
                        },
                        Req::ExitFullscreen => Request::ExitFullscreen,
                        Req::Minimize => Request::Minimize,
                    };
                    self.apply(Input::Request { id, request });
                }
            }
            Step::Command(command) => {
                if let Some(command) = self.resolve(*command) {
                    self.apply(Input::Command(command));
                }
            }
            Step::Pointer(ptr) => self.pointer(*ptr),
            Step::Drag(spec) => note = self.drag(spec),
            Step::Output(out) => {
                note.outputs_changed = true;
                self.output(*out);
            }
            Step::Attention(i, att) => {
                if let Some(id) = self.window(*i) {
                    self.apply(match att {
                        Att::Activation => Input::Activation { id },
                        Att::Urgent(urgent) => Input::Urgent { id, urgent: *urgent },
                        Att::Bell => Input::Bell { id },
                    });
                }
            }
            Step::Config(cfg) => self.configure(cfg.clone()),
            Step::Restart => {
                if self.slots.iter().any(Option::is_some) && self.model.grab().is_none() {
                    self.restart();
                    note.restarted = true;
                }
            }
            Step::Answer(i, how) => {
                if let Some(id) = self.window(*i) {
                    self.answer(id, *how);
                }
            }
            Step::Swipe(swipe) => self.swipe(*swipe),
            Step::Gesture(spec) => {
                self.swipe(Swipe::Begin(spec.fingers));
                self.targets();
                for &(dx, dy) in &spec.path {
                    self.swipe(Swipe::Update(dx, dy));
                    // An update between motions.
                    self.targets();
                }
                match spec.end {
                    SwipeEnd::Release(vx, vy) => self.swipe(Swipe::End {
                        cancelled: false,
                        vx,
                        vy,
                    }),
                    SwipeEnd::Cancel => self.swipe(Swipe::End {
                        cancelled: true,
                        vx: 0.0,
                        vy: 0.0,
                    }),
                    SwipeEnd::Never => {}
                }
            }
        }
        note
    }

    /// The scale of a window's output and the smallest scale of all
    /// outputs.
    pub fn scales_of(&self, id: WindowId) -> (f64, f64) {
        let output = self
            .model
            .window(id)
            .and_then(|w| self.model.output_of(w.workspace))
            .map(|o| o.id);
        let slots = || self.slots.iter().flatten();
        let scale = slots().find(|s| Some(s.id) == output).map_or(1.0, |s| s.scale);
        let least = slots().map(|s| s.scale).fold(f64::INFINITY, f64::min);
        (scale, if least.is_finite() { least } else { 1.0 })
    }

    /// A window's client answers its last proposal the way `how` does on
    /// its output's scale.
    fn answer(&mut self, id: WindowId, how: Scaled) {
        let targets = self.targets();
        let Some(proposed) = targets.windows.get(&id).and_then(|t| t.rect).map(|r| r.size()) else {
            return;
        };
        let current = self.sizes.get(&id).copied().unwrap_or_default();
        let pick = |p: i32, c: i32| if p > 0 { p } else { c };
        let proposed = Size::new(pick(proposed.w, current.w), pick(proposed.h, current.h));
        if proposed.w <= 0 || proposed.h <= 0 {
            return;
        }
        let (scale, least) = self.scales_of(id);
        let size = how.answer(proposed, scale, least);
        if size != current {
            self.sizes.insert(id, size);
            self.apply(Input::WindowResized { id, size });
        }
    }

    /// A gesture's event as the connection takes it (`Wm::gesture_event`
    /// in wire.rs, which needs a connection: what it does is repeated here
    /// with the same pieces, `bindings::gesture::Gesture` and
    /// `Model::strip_view`; tests/compositor runs the real one).
    pub fn swipe(&mut self, swipe: Swipe) {
        self.log.push(format!("{swipe:?}"));
        match swipe {
            Swipe::Begin(fingers) => {
                // The overview lays the windows out itself: no strip moves.
                let strip = if self.overview { None } else { self.model.strip_view() };
                self.gesture = Some(Gesture::new(fingers, strip));
            }
            Swipe::Update(dx, dy) => {
                if let Some(g) = &mut self.gesture {
                    g.moved(dx, dy);
                }
            }
            Swipe::End { cancelled, vx, vy } => {
                let Some(g) = self.gesture.take() else {
                    return;
                };
                let outcome = g.ended(cancelled, vx, vy);
                if g.fingers == SWIPE_FINGERS && self.overview {
                    return;
                }
                let command = match outcome {
                    Outcome::Nothing => None,
                    Outcome::Scroll { moved, projected } => (self.model.strip_view().map(|v| v.workspace)
                        == g.strip.map(|s| s.workspace))
                    .then_some(Command::FlickStrip { moved, projected }),
                    Outcome::Focus(side) => Some(Command::Focus(side.direction())),
                    Outcome::Workspace(side) => Some(Command::SwitchWorkspace(side)),
                    Outcome::Overview(open) => {
                        self.overview = open;
                        None
                    }
                };
                if let Some(command) = command {
                    self.apply(Input::Command(command));
                }
            }
        }
    }

    /// A command with its indices made ids.
    pub fn resolve(&self, command: Command) -> Option<Command> {
        Some(match command {
            Command::FocusWindow(WindowId(i)) => Command::FocusWindow(self.window(i as usize)?),
            // Only the overview sends it, for a window of the focused
            // output's shown workspace.
            Command::MoveWindowTo {
                window: WindowId(i),
                workspace,
            } => {
                let output = self
                    .model
                    .focused_output()
                    .and_then(|f| self.model.outputs().iter().find(|o| o.id == f))
                    .or(self.model.outputs().first())?;
                let shown = &output.active_workspace()?.windows;
                if shown.is_empty() {
                    return None;
                }
                Command::MoveWindowTo {
                    window: shown[i as usize % shown.len()],
                    workspace,
                }
            }
            Command::FocusWorkspaceOn {
                output: OutputId(o),
                workspace,
            } => Command::FocusWorkspaceOn {
                output: self.slot_id(o as usize),
                workspace,
            },
            Command::FocusOutputId(OutputId(o)) => Command::FocusOutputId(self.slot_id(o as usize)),
            // The dock's close by id.
            Command::CloseWindowId(WindowId(i)) => Command::CloseWindowId(self.window(i as usize)?),
            // The strip's actions by output (the socket's names, resolved).
            Command::MoveWindowToOutputId(OutputId(o)) => Command::MoveWindowToOutputId(self.slot_id(o as usize)),
            Command::MoveColumnToOutputId(OutputId(o)) => Command::MoveColumnToOutputId(self.slot_id(o as usize)),
            Command::MoveWorkspaceToOutputId(OutputId(o)) => Command::MoveWorkspaceToOutputId(self.slot_id(o as usize)),
            Command::MoveToWorkspace {
                output,
                workspace,
                column,
            } => Command::MoveToWorkspace {
                output: output.map(|OutputId(o)| self.slot_id(o as usize)),
                workspace,
                column,
            },
            // By id: the n-th workspace of all (outputs in order, then
            // those without one), wherever it is.
            Command::FocusWorkspaceId(ws) => Command::FocusWorkspaceId(self.workspace(ws)?),
            Command::MoveWorkspaceIdToOutput(ws, OutputId(o)) => {
                Command::MoveWorkspaceIdToOutput(self.workspace(ws)?, self.slot_id(o as usize))
            }
            Command::MoveWindowToWorkspaceId {
                window: WindowId(i),
                workspace,
                follow,
            } => Command::MoveWindowToWorkspaceId {
                window: self.window(i as usize)?,
                workspace: self.workspace(workspace)?,
                follow,
            },
            Command::SetMaximizedId(WindowId(i), on) => Command::SetMaximizedId(self.window(i as usize)?, on),
            Command::SetFullscreenId(WindowId(i), on) => Command::SetFullscreenId(self.window(i as usize)?, on),
            Command::OverviewDrop {
                window: WindowId(i),
                output: OutputId(o),
                workspace,
                at,
            } => Command::OverviewDrop {
                window: self.window(i as usize)?,
                output: self.slot_id(o as usize),
                workspace,
                at,
            },
            Command::OverviewDropNew {
                window: WindowId(i),
                output: OutputId(o),
                before,
            } => Command::OverviewDropNew {
                window: self.window(i as usize)?,
                output: self.slot_id(o as usize),
                before,
            },
            other => other,
        })
    }

    /// The workspace an index names: the n-th of all of them.
    fn workspace(&self, ws: metator::model::WorkspaceId) -> Option<metator::model::WorkspaceId> {
        let all: Vec<metator::model::WorkspaceId> = self
            .model
            .outputs()
            .iter()
            .flat_map(|o| o.workspaces.iter())
            .chain(self.model.homeless().iter())
            .map(|w| w.id)
            .collect();
        (!all.is_empty()).then(|| all[ws.0 as usize % all.len()])
    }

    fn pointer(&mut self, ptr: Ptr) {
        match ptr {
            Ptr::Move(at) => {
                if let Some(at) = self.point(at) {
                    self.apply(Input::PointerMoved { seat: SeatId(1), at });
                }
            }
            Ptr::Binding(seat, action) => self.apply(Input::PointerBinding {
                seat: SeatId(seat),
                action,
            }),
            Ptr::BindingReleased(seat) => self.apply(Input::PointerBindingReleased { seat: SeatId(seat) }),
            Ptr::OpStarted(seat, at) => {
                if let Some(at) = self.point(at) {
                    self.apply(Input::PointerOpStarted { seat: SeatId(seat), at });
                }
            }
            Ptr::OpMotion(seat, at) => {
                if let Some(to) = self.point(at) {
                    let from = self
                        .model
                        .grab()
                        .filter(|g| g.seat == SeatId(seat))
                        .map_or(PointF::default(), |g| g.pointer);
                    self.apply(Input::PointerOpMotion {
                        seat: SeatId(seat),
                        delta: PointF::new(to.x - from.x, to.y - from.y),
                    });
                }
            }
            Ptr::OpReleased(seat, v) => self.apply(Input::PointerOpReleased {
                seat: SeatId(seat),
                velocity: PointF::new(v, -v / 2.0),
            }),
            Ptr::DirectStarted(i, x, y) => {
                if let Some(id) = self.window(i) {
                    self.apply(Input::DirectStarted {
                        id,
                        at: PointF::new(x, y),
                    });
                }
            }
            Ptr::FrameGrab(i, seat, edges) => {
                if let Some(id) = self.window(i)
                    && let Some(rect) = self.model.shown_rect(id)
                {
                    let from = PointF::new(f64::from(rect.x) + 10.0, f64::from(rect.y) + 5.0);
                    self.apply(Input::FrameGrab {
                        id,
                        seat: SeatId(seat),
                        from,
                        edges: edges.map(arb::edges),
                    });
                }
            }
        }
    }

    /// A whole drag, as limen reports it: the pointer over the window, the
    /// press, the operation's start, direct mode, motions, the end.
    pub fn drag(&mut self, spec: &DragSpec) -> Note {
        let mut note = Note::default();
        let Some(id) = self.window(spec.window) else {
            return note;
        };
        // Where it is drawn now.
        self.targets();
        // On the part of it that is drawn and on its output: the pointer
        // never leaves the outputs.
        let Some(rect) = self.model.drawn_rect(id) else {
            return note;
        };
        let Some(output) = self.model.window(id).and_then(|w| self.model.output_of(w.workspace)) else {
            return note;
        };
        let g = output.geometry;
        let (x0, y0) = (rect.x.max(g.x), rect.y.max(g.y));
        let (x1, y1) = (rect.right().min(g.right()), rect.bottom().min(g.bottom()));
        if x1 <= x0 || y1 <= y0 {
            return note;
        }
        let press = PointF::new(
            (f64::from(x0) + spec.grab.0 * f64::from(x1 - x0)).floor(),
            (f64::from(y0) + spec.grab.1 * f64::from(y1 - y0)).floor(),
        );
        let seat = SeatId(1);
        self.apply(Input::PointerMoved { seat, at: press });
        if spec.request {
            let request = match spec.action {
                PointerAction::Move => Request::Move { seat },
                PointerAction::Resize => Request::Resize {
                    seat,
                    edges: metator::stack::interact::Edges::BOTTOM_RIGHT,
                },
            };
            self.apply(Input::Request { id, request });
        } else {
            self.apply(Input::PointerBinding {
                seat,
                action: spec.action,
            });
        }
        let Some(grab) = self.model.grab().filter(|g| g.seat == seat).cloned() else {
            return note;
        };
        self.apply(Input::PointerOpStarted { seat, at: press });
        // limen says where the node is when direct mode begins.
        if self.effects.contains(&Effect::BeginDirect(grab.window)) {
            let at = PointF::new(grab.start.x.into(), grab.start.y.into());
            self.apply(Input::DirectStarted { id: grab.window, at });
        }
        for at in &spec.path {
            if let Some(to) = self.point(*at) {
                self.apply(Input::PointerOpMotion {
                    seat,
                    delta: PointF::new(to.x - press.x, to.y - press.y),
                });
            }
            // An update between motions.
            self.targets();
        }
        match spec.end {
            DragEnd::Release => self.apply(Input::PointerOpReleased {
                seat,
                velocity: PointF::new(400.0, 0.0),
            }),
            DragEnd::BindingUp => self.apply(Input::PointerBindingReleased { seat }),
            DragEnd::Open => {}
            DragEnd::Cancel(cancel) => {
                match cancel {
                    Cancel::Mode => self.apply(Input::Command(Command::ToggleMode)),
                    Cancel::Floating => self.apply(Input::Command(Command::ToggleFloating)),
                    Cancel::Fullscreen => self.apply(Input::Command(Command::ToggleFullscreen)),
                    Cancel::Minimize => self.apply(Input::Request {
                        id: grab.window,
                        request: Request::Minimize,
                    }),
                    Cancel::Close => self.apply(Input::WindowClosed { id: grab.window }),
                    Cancel::OutputGone => {
                        let output = self
                            .model
                            .window(grab.window)
                            .and_then(|w| self.model.output_of(w.workspace))
                            .map(|o| o.id);
                        if let Some(slot) = self.slots.iter().position(|s| s.as_ref().map(|s| s.id) == output) {
                            note.outputs_changed = true;
                            self.output(Out::Remove(slot));
                        }
                    }
                    Cancel::Workspace => self.apply(Input::Command(Command::MoveWindowToWorkspace(
                        metator::model::Vertical::Down,
                    ))),
                }
                // limen ends the operation when asked; a release may
                // still come after.
                self.apply(Input::PointerOpReleased {
                    seat,
                    velocity: PointF::default(),
                });
            }
        }
        note
    }

    pub fn output(&mut self, out: Out) {
        match out {
            Out::Add {
                slot,
                geom,
                key,
                identity,
            } => {
                if self.slots[slot].is_some() {
                    self.output(Out::Remove(slot));
                }
                let id = OutputId(self.next_output);
                self.next_output += 1;
                let geom = self.placed(slot, geom);
                let s = Slot {
                    id,
                    key: self.free_key(key, slot),
                    identity: identity.map(|i| IDENTITIES[i].to_owned()),
                    geometry: geometry(geom),
                    bar: geom.bar,
                    mode: geom.mode,
                    scale: geom.scale,
                    transform: geom.transform,
                };
                // As the connection does: the identity before the output,
                // then its geometry.
                self.apply(Input::OutputIdentity {
                    id,
                    identity: s.identity.clone(),
                });
                self.apply(Input::OutputAdded {
                    id,
                    key: s.key.clone(),
                    area: s.area(),
                });
                self.apply(Input::OutputGeometry { id, rect: s.geometry });
                self.apply(Input::OutputScale {
                    id,
                    scale: arb::scale120(s.scale),
                });
                self.slots[slot] = Some(s);
            }
            Out::Remove(slot) => {
                if let Some(s) = self.slots[slot].take() {
                    if self.primary == Some(s.id) {
                        self.primary = None;
                    }
                    self.apply(Input::OutputRemoved { id: s.id });
                }
            }
            Out::Replug(slot) => {
                let Some(old) = self.slots[slot].clone() else {
                    return;
                };
                let id = OutputId(self.next_output);
                self.next_output += 1;
                self.apply(Input::OutputIdentity {
                    id,
                    identity: old.identity.clone(),
                });
                self.apply(Input::OutputAdded {
                    id,
                    key: old.key.clone(),
                    area: old.area(),
                });
                // limen keeps the primary flag with the connector.
                if self.primary == Some(old.id) {
                    self.primary = Some(id);
                    self.apply(Input::OutputPrimary { id, primary: true });
                }
                self.apply(Input::OutputGeometry { id, rect: old.geometry });
                self.apply(Input::OutputScale {
                    id,
                    scale: arb::scale120(old.scale),
                });
                self.apply(Input::OutputRemoved { id: old.id });
                self.slots[slot] = Some(Slot { id, ..old });
            }
            Out::Resize(slot, geom) => {
                let geom = self.placed(slot, geom);
                self.reshape(slot, geom);
            }
            Out::Rescale(slot, scale, transform) => {
                let Some(s) = self.slots[slot].as_ref() else {
                    return;
                };
                let geom = s.spec().rescaled(scale, transform);
                self.reshape(slot, geom);
            }
            Out::Remode(slot, mode) => {
                let Some(s) = self.slots[slot].as_ref() else {
                    return;
                };
                let spec = s.spec();
                let geom = GeomSpec::moded(spec.x, spec.y, mode, spec.scale, spec.transform, spec.bar);
                self.reshape(slot, geom);
            }
            Out::Primary(slot) => {
                let new = slot.and_then(|s| self.slots[s].as_ref()).map(|s| s.id);
                if new == self.primary {
                    return;
                }
                if let Some(old) = self.primary.take() {
                    self.apply(Input::OutputPrimary {
                        id: old,
                        primary: false,
                    });
                }
                if let Some(id) = new {
                    self.primary = Some(id);
                    self.apply(Input::OutputPrimary { id, primary: true });
                }
            }
            Out::Bar(slot, bar) => {
                let Some(s) = self.slots[slot].as_mut() else {
                    return;
                };
                s.bar = bar;
                let (id, area) = (s.id, s.area());
                self.apply(Input::OutputChanged { id, area });
            }
            Out::Rekey(slot, key) => {
                let key = self.free_key(key, slot);
                let Some(s) = self.slots[slot].as_mut() else {
                    return;
                };
                s.key = key;
                let (id, key) = (s.id, s.key.clone());
                self.apply(Input::OutputKey { id, key });
            }
            Out::Identity(slot, identity) => {
                let Some(s) = self.slots[slot].as_mut() else {
                    return;
                };
                s.identity = identity.map(|i| IDENTITIES[i].to_owned());
                let (id, identity) = (s.id, s.identity.clone());
                self.apply(Input::OutputIdentity { id, identity });
            }
        }
    }

    /// A geometry placed beside another output, when it says so and that
    /// one is there.
    fn placed(&self, slot: usize, geom: GeomSpec) -> GeomSpec {
        let other = geom.beside.map(|b| b % arb::SLOTS).filter(|&b| b != slot);
        match other.and_then(|b| self.slots[b].as_ref()) {
            Some(other) => GeomSpec {
                x: other.geometry.right(),
                y: other.geometry.y,
                beside: None,
                ..geom
            },
            None => GeomSpec { beside: None, ..geom },
        }
    }

    /// An output takes another geometry: limen sends it, then the usable
    /// area.
    fn reshape(&mut self, slot: usize, geom: GeomSpec) {
        let Some(s) = self.slots[slot].as_mut() else {
            return;
        };
        s.set(geom);
        let (id, rect, area, scale) = (s.id, s.geometry, s.area(), arb::scale120(s.scale));
        self.apply(Input::OutputGeometry { id, rect });
        self.apply(Input::OutputScale { id, scale });
        self.apply(Input::OutputChanged { id, area });
    }

    /// A connector name no other output has (two outputs are never on one
    /// connector): the one asked for, else the next free one.
    fn free_key(&self, key: usize, slot: usize) -> String {
        let taken = |k: &str| {
            self.slots
                .iter()
                .enumerate()
                .any(|(i, s)| i != slot && s.as_ref().is_some_and(|s| s.key == k))
        };
        (0..KEYS.len())
            .map(|i| KEYS[(key + i) % KEYS.len()])
            .find(|k| !taken(k))
            .expect("more names than outputs")
            .to_owned()
    }

    pub fn configure(&mut self, cfg: Cfg) {
        self.log.push(format!("{cfg:?}"));
        self.external += 1;
        match cfg {
            Cfg::Params(p) => {
                self.config.params = p;
                self.apply(Input::Params(p));
            }
            Cfg::Rules(r) => {
                self.config.quiet |= r.iter().any(|r| r.focus == Some(false));
                self.config.rules = r.clone();
                self.apply(Input::Rules(r));
            }
            Cfg::Focus(f) => {
                self.config.focus = f;
                self.apply(Input::Focus(f));
            }
            Cfg::Layouts(d, c) => {
                self.model.set_layouts(d, &c);
                self.config.layouts = (d, c);
            }
            Cfg::Snap(s) => {
                self.model.set_snap(s);
                self.config.snap = s;
            }
            Cfg::Named(n) => {
                self.model.set_named_workspaces(n.clone());
                self.config.named = n;
            }
            Cfg::Remember(r) => {
                self.model.set_remember(r);
                self.config.remember = r;
            }
            Cfg::Fixed(n) => {
                self.model.set_fixed(n);
                self.config.fixed = n;
            }
        }
    }

    /// metator starts again: a new model with the configuration, the
    /// outputs, then every window in stacking order with the tag the old
    /// one kept with it, its size, whether its node was shown, and the
    /// focus as limen reports it.
    pub fn restart(&mut self) {
        self.restart_with(Kept::Fresh);
    }

    /// A restart with the state file as `kept` says: what the old metator
    /// kept a moment ago, an older one (written before its last changes:
    /// it is written a moment after a change, and a metator killed in that
    /// moment leaves the one before), or none.
    pub fn restart_with(&mut self, kept: Kept) {
        self.restarts += 1;
        let targets = self.targets();
        // The configuration as it is: the mode comes back from the tags.
        let config = self.config.clone();
        let mut model = config.model();
        // Outputs in the order the old model has them.
        for output in self.model.outputs() {
            let slot = self
                .slots
                .iter()
                .flatten()
                .find(|s| s.id == output.id)
                .expect("slot of output");
            model.apply(Input::OutputIdentity {
                id: slot.id,
                identity: slot.identity.clone(),
            });
            model.apply(Input::OutputAdded {
                id: slot.id,
                key: output.key.clone(),
                area: output.area,
            });
            if self.primary == Some(slot.id) {
                model.apply(Input::OutputPrimary {
                    id: slot.id,
                    primary: true,
                });
            }
            model.apply(Input::OutputGeometry {
                id: slot.id,
                rect: output.geometry,
            });
            model.apply(Input::OutputScale {
                id: slot.id,
                scale: output.scale,
            });
        }
        for &id in &targets.stack {
            // What the tag says, written and read as the connection does
            // (`wire::write_tag`, `wire::read_tag`).
            let tag = self
                .model
                .tag_of(id)
                .map(|t| read_tag(&write_tag(&t)).expect("a tag metator reads"));
            let info = self.info[&id].clone();
            // As the connection does: a window whose tag keeps its whole
            // state is taken over without the rules.
            if tag.as_ref().is_some_and(|t| t.saved.is_some()) {
                model.apply(Input::WindowAdopted { id, info });
            } else {
                model.apply(Input::WindowOpened { id, info });
            }
            let (place, name, minimized, saved) = match tag {
                Some(t) => (Some((t.output, t.index)), t.name, t.minimized, t.saved.map(Box::new)),
                None => (
                    None,
                    None,
                    self.model.window(id).expect("stacked window").minimized,
                    None,
                ),
            };
            model.apply(Input::Restore {
                id,
                place,
                name,
                shown: targets.windows[&id].visible,
                minimized,
                saved,
            });
            if let Some(&size) = self.sizes.get(&id) {
                model.apply(Input::WindowResized { id, size });
            }
        }
        if let Some(focus) = self.model.focus() {
            model.apply(Input::WindowClicked { id: focus });
        }
        // Then what the old one kept in the state file, written and read
        // as the file has it (JSON); none is read as the default.
        let kept = match kept {
            Kept::Fresh => self.model.resume_state(),
            Kept::Old(old) => old,
            Kept::Nothing => metator::model::Resume::default(),
        };
        let kept = serde_json::to_string(&kept).expect("the state as JSON");
        let kept: metator::model::Resume = serde_json::from_str(&kept).expect("the state read back");
        model.apply(Input::Resume(Box::new(kept)));
        // A new connection: no operation, no direct mode.
        model.take_effects();
        self.effects.clear();
        self.protocol.reset();
        self.closed_now.clear();
        self.log.push("restart".into());
        self.config = config;
        self.model = model;
        // A new connection: its own gesture bindings, the overview closed.
        self.gesture = None;
        self.overview = false;
    }
}

/// The state file a restarted metator finds.
#[derive(Debug, Clone)]
pub enum Kept {
    Fresh,
    Old(metator::model::Resume),
    Nothing,
}

pub fn geometry(geom: GeomSpec) -> IRect {
    IRect::new(geom.x, geom.y, geom.w, geom.h)
}
