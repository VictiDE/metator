//! [`Stage`] with scaena embedded as a library (`pleamar::embed`, scaena's
//! `victi/library.md`): one `Host` on metator's connection, one `Events`
//! queue whose file descriptor the main loop polls, each scene file
//! compiled once and started as one instance per frame, menu, switcher,
//! overview and drop hint.
//!
//! The rules library.md sets and how metator keeps them: scaena reads its own
//! queue on a thread of its own; metator never sets double-buffered state on
//! a surface scaena draws on; it waits for a commit (`Commit::wait`) only
//! inside an update (`update_start` is dispatched after calloop-style
//! `prepare_read` / `read` released the read guard), never while holding a
//! prepared read; sheets are dropped before their surfaces are destroyed.
//!
//! **Nothing here waits on a scene's threads on metator's own thread.**
//! Starting an instance (`Scene::start`, the first one makes the graphics
//! instance) and attaching it to its surfaces (`Instance::attach`: a Vulkan
//! surface, the first one asks the driver which cards there are) take from
//! a few to several hundred milliseconds, more under load; detaching a sheet
//! waits up to 2 s for the render to let go of it, and dropping an instance
//! joins its render thread with no bound at all. All of that runs on threads
//! of its own (`metator-scene`, one per start or stop): [`ScaenaStage::start`]
//! returns at once, and what is asked of a scene that has not started yet
//! (values, input, a new size) waits in its slot and is handed over, in
//! order, as soon as it has. A redraw asked for before then is a ticket
//! that waits for the scene for the time the update gives it, and is taken
//! back (drawn later, out of step) if the scene is not there by then.
//! [`ScaenaStage::stop`] hands the scene to a thread that detaches and drops
//! it, then runs what the caller gave it (destroying the `wl_surface`s).
//!
//! **A surface goes only once its scene has let go of it.** `detach` returns
//! `false` when the render had not let go of the surface in 2 s (seconds
//! behind under load, or stuck in the driver); dropping the instance then
//! waits 5 s at most and leaves a render that has not stopped to finish by
//! itself. Such a surface is destroyed when scaena says the render has let
//! go of it (`Event::Detached`, heard in [`ScaenaStage::drain`]), not when
//! the thread is done. Before, it was destroyed at once: a render that took
//! the surface late painted it afterwards, set the viewport of a surface
//! that was gone, and limen ended metator's connection for it
//! (`wp_viewport.no_surface`, "the wl_surface was destroyed": a soak run, a
//! burst of 50 mode toggles under load). Any protocol error on this
//! connection ends the window manager.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use pleamar::embed::{self, Event, Events, Host, Instance, InstanceId, Options, Scene, Sheet, SheetId};
use wayland_client::Connection;
use wayland_client::globals::GlobalList;

use super::stage::{
    BeforeCommit, Committed, Kind, Pointer, Role, SceneId, Stage, StageEvent, Ticket, Typed, Value, View,
};

struct Running {
    instance: Instance,
    sheets: Vec<Sheet>,
}

/// Something asked of a scene before it had started, handed over once it
/// has.
enum Op {
    Set(Vec<Value>),
    Resize {
        sheet: usize,
        size: (u32, u32),
        scale: f64,
        values: Vec<Value>,
        before_commit: Option<BeforeCommit>,
        ticket: Arc<Pending>,
    },
    Pointer(usize, Pointer),
    /// A key made before the scene could take it from its sheet
    /// (`Sheet::key_event`): handed over as it was made.
    Key {
        name: String,
        text: Option<String>,
        mods: embed::Mods,
        code: u32,
        pressed: bool,
    },
    Focus(usize, bool),
    Emit(String, Option<f32>),
    Expose(String, Role),
    Name(String),
    Position(Option<(i32, i32)>),
    /// metator's own focus in the scene, for AT-SPI.
    A11yFocus(Option<String>),
}

/// One scene: running, or still starting with what waits for it.
#[derive(Default)]
struct Slot {
    running: Option<Running>,
    queued: Vec<Op>,
    /// Keys pressed through the queue ([`Op::Key`]): their releases go the
    /// same way (the sheet only lets go of the keys it was given).
    keys_queued: Vec<u32>,
}

/// What the main thread and the scenes' threads share.
#[derive(Default)]
struct Shared {
    slots: HashMap<SceneId, Slot>,
    by_instance: HashMap<InstanceId, SceneId>,
    /// Scenes that could not start, said at the next `drain`.
    failed: Vec<(SceneId, String)>,
    /// Scenes stopped while they started: what to do once their thread has
    /// let go of the surfaces (the closure `Stage::stop` was given).
    stopped_starting: HashMap<SceneId, Box<dyn FnOnce() + Send>>,
    /// Scenes let go of whose render still held some of their surfaces:
    /// the sheets it still holds, and what to run once it has let go of
    /// every one (`Event::Detached`).
    awaiting: Vec<(Vec<SheetId>, Then)>,
    /// `Event::Detached` heard before its scene's thread was done (the
    /// render let go just after the detach gave up): the last few.
    detached: Vec<SheetId>,
}

/// What `Stage::stop` was given to run once the scene let go of its surfaces.
type Then = Box<dyn FnOnce() + Send>;

/// How many early `Event::Detached` are kept for the threads still letting go.
const DETACHED_KEPT: usize = 256;

/// scaena on metator's connection.
pub struct ScaenaStage {
    host: Arc<Host>,
    events: Arc<Events>,
    /// Where the scenes are read from: the installed root, or a copy in
    /// the applied look's style ([`super::look`]).
    roots: super::look::Roots,
    scenes: HashMap<Kind, Scene>,
    shared: Arc<Mutex<Shared>>,
    /// Written by a scene's thread when a start failed: the main loop polls
    /// the other end ([`Stage::wake_fd`]).
    wake: (UnixStream, Arc<UnixStream>),
    next: u64,
    /// Kinds whose next instance is broken on purpose (`METATOR_TEST_BREAK`).
    to_break: Vec<Kind>,
    /// Kinds whose next instance hangs on purpose (`KIND:hang`), and the
    /// scenes that do.
    to_hang: Vec<Kind>,
    hanging: Vec<SceneId>,
}

/// `METATOR_TEST_BREAK=overview,frame,switcher:hang,...`: for tests only.
///
/// - `KIND`: the first instance of that kind is broken right after it
///   starts: it is asked for a size no card draws (40000 × 1), its render
///   fails as it would by itself (scaena reports `Event::Failed`), and
///   metator has to start that part again (`chrome/revive.rs`). Only for
///   what draws through a swapchain: a scene that paints into dmabufs of
///   its own (a frame on a GPU limen imports from) would hand limen a
///   buffer it cannot import, a protocol error that ends the connection.
/// - `KIND:hang`: the first instance of that kind hangs as a render that
///   does not answer would: starting it, and later stopping it, each take
///   [`HANG`] (30 s, three times limen's limit for an update).
///
/// Each kind is broken once.
pub const TEST_BREAK_VAR: &str = "METATOR_TEST_BREAK";

/// How long a scene broken with `KIND:hang` takes to start and to stop.
pub const HANG: Duration = Duration::from_secs(30);

/// What `METATOR_TEST_BREAK` asks: kinds to break, kinds to hang.
fn kinds_to_break() -> (Vec<Kind>, Vec<Kind>) {
    let Ok(list) = std::env::var(TEST_BREAK_VAR) else {
        return (Vec::new(), Vec::new());
    };
    let all = [
        Kind::Frame,
        Kind::Menu,
        Kind::Switcher,
        Kind::Overview,
        Kind::Zoom,
        Kind::Hint,
        Kind::Keymode,
    ];
    let (mut broken, mut hung) = (Vec::new(), Vec::new());
    for item in list.split(',') {
        let (name, hang) = match item.trim().split_once(':') {
            Some((name, "hang")) => (name, true),
            _ => (item.trim(), false),
        };
        if let Some(kind) = all.iter().copied().find(|k| k.name() == name) {
            if hang { hung.push(kind) } else { broken.push(kind) }
        }
    }
    if !broken.is_empty() || !hung.is_empty() {
        tracing::warn!("{TEST_BREAK_VAR}: the first scene of each of {list} is broken on purpose");
    }
    (broken, hung)
}

/// How many malloc arenas metator keeps ([`bound_malloc`]), as `scaena host` does.
const ARENAS: i32 = 2;

/// How long after an instance is dropped malloc's free pages are given back:
/// its threads have let go of what they held by then.
const TRIM_AFTER: Duration = Duration::from_secs(2);

/// glibc's malloc kept to [`ARENAS`] arenas, blocks of 1 MiB or more mapped
/// on their own and the top of a heap given back past 2 MiB, unless the
/// environment says otherwise (`MALLOC_ARENA_MAX`, `MALLOC_MMAP_THRESHOLD_`,
/// `MALLOC_TRIM_THRESHOLD_`, `GLIBC_TUNABLES`). First thing in `main`,
/// before any thread starts.
///
/// Each frame, menu, switcher and overview is an instance with a render and
/// a logic thread of its own, started with its window and dropped with it.
/// glibc gives a thread that allocates an arena of its own while there are
/// fewer than eight per core, and what a thread frees stays in its arena: over
/// windows opened and closed for hours, what each frame freed stayed spread
/// over dozens of arenas (scaena's `victi/memory.md`, "A host that starts
/// and stops scenes", "Embedders").
pub fn bound_malloc() {
    embed::bound_malloc(ARENAS);
}

/// When the last instance dropped was, while a trim is armed ([`trim_soon`]).
static TRIM: Mutex<Option<Instant>> = Mutex::new(None);

/// An instance was dropped: malloc's free pages are given back
/// [`TRIM_AFTER`] later, on a thread that lives only until then. Drops that
/// come faster do not put it off: one every [`TRIM_AFTER`] at most, and one
/// after the last. Nothing runs while nothing is dropped.
fn trim_soon() {
    let now = Instant::now();
    let mut last = TRIM.lock().unwrap_or_else(|p| p.into_inner());
    let armed = last.replace(now).is_some();
    drop(last);
    if armed {
        return;
    }
    let trim = move || {
        let mut from = now;
        loop {
            std::thread::sleep((from + TRIM_AFTER).saturating_duration_since(Instant::now()));
            embed::trim_memory();
            let mut last = TRIM.lock().unwrap_or_else(|p| p.into_inner());
            match *last {
                // Dropped since: once more, after the last.
                Some(l) if l > from => from = l,
                _ => {
                    *last = None;
                    return;
                }
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("metator-trim".into()).spawn(trim) {
        tracing::debug!("scaena: no thread to give memory back ({e})");
        *TRIM.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

/// Says a call into scaena that took long (on a scene's own thread: what
/// metator's thread no longer waits for).
fn slow(since: Instant, kind: &str, what: &str) {
    let took = since.elapsed();
    if took >= Duration::from_millis(100) {
        tracing::debug!("scaena: {what} of a {kind} scene took {} ms", took.as_millis());
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        tracing::error!("scaena: no thread for a scene ({e})");
    }
}

impl ScaenaStage {
    /// scaena's side of the connection, bound through metator's own registry
    /// (`globals`); the scenes are read from `root` (victi-shell) when first
    /// needed.
    pub fn new(conn: &Connection, globals: &GlobalList, root: PathBuf) -> Result<ScaenaStage, String> {
        let host = Host::with_globals(conn, globals).map_err(|e| format!("scaena: {e}"))?;
        let events = Events::new().map_err(|e| format!("scaena: {e}"))?;
        let (to_break, to_hang) = kinds_to_break();
        let (wake, waker) = UnixStream::pair().map_err(|e| format!("scaena: {e}"))?;
        wake.set_nonblocking(true).map_err(|e| format!("scaena: {e}"))?;
        waker.set_nonblocking(true).map_err(|e| format!("scaena: {e}"))?;
        tracing::info!(
            "scaena: glass from limen {}, fractional scales {}",
            host.draws_glass(),
            host.fractional_scales()
        );
        Ok(ScaenaStage {
            host: Arc::new(host),
            events: Arc::new(events),
            roots: super::look::Roots::new(root),
            scenes: HashMap::new(),
            shared: Arc::default(),
            wake: (wake, Arc::new(waker)),
            next: 0,
            to_break,
            to_hang,
            hanging: Vec::new(),
        })
    }

    fn scene(&mut self, kind: Kind) -> Result<Scene, String> {
        if let Some(scene) = self.scenes.get(&kind) {
            return Ok(scene.clone());
        }
        let path = self.roots.root().join(kind.path());
        let t0 = Instant::now();
        let scene = Scene::load(&path, Options::default()).map_err(|e| format!("{}: {e}", path.display()))?;
        tracing::info!("scaena: read {} in {} ms", path.display(), t0.elapsed().as_millis());
        self.scenes.insert(kind, scene.clone());
        Ok(scene)
    }

    /// Runs `op` on the scene if it runs, else keeps it for when it does.
    fn send(&mut self, id: SceneId, op: Op) {
        let mut shared = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        let Some(slot) = shared.slots.get_mut(&id) else {
            return;
        };
        match &slot.running {
            Some(r) if slot.queued.is_empty() => apply(r, op),
            _ => slot.queued.push(op),
        }
    }
}

fn values<'a>(mut change: embed::Change<'a>, values: &[Value]) -> embed::Change<'a> {
    for v in values {
        change = match v {
            Value::Fact(n, x) => change.fact(n, x),
            Value::Text(n, t) => change.text(n, t),
        };
    }
    change
}

/// Hands one thing over to a running scene: nothing here waits.
fn apply(r: &Running, op: Op) {
    match op {
        Op::Set(v) => {
            if !v.is_empty() {
                let _ = values(r.instance.change(), &v).send();
            }
        }
        Op::Resize {
            sheet,
            size,
            scale,
            values: v,
            before_commit,
            ticket,
        } => {
            let Some(s) = r.sheets.get(sheet) else {
                ticket.give(None);
                return;
            };
            // Decided with the ticket held: either the update still waits
            // and the closure goes with the commit, or it gave up and the
            // redraw goes without it (a `sync_next_commit` after its update
            // would wait for a commit in the next one).
            let mut state = ticket.state.lock().unwrap_or_else(|p| p.into_inner());
            let mut change = values(r.instance.change(), &v).size(s, (size.0.max(1), size.1.max(1)), scale as f32);
            if !state.gave_up
                && let Some(f) = before_commit
            {
                change = change.before_commit(f);
            }
            state.commit = Some(change.send());
            drop(state);
            ticket.ready.notify_all();
        }
        Op::Pointer(sheet, event) => {
            let Some(s) = r.sheets.get(sheet) else {
                return;
            };
            match event {
                Pointer::Enter(x, y) => r.instance.pointer_enter(s, x, y),
                Pointer::Motion(x, y) => r.instance.pointer_motion(s, x, y),
                Pointer::Leave => r.instance.pointer_leave(s),
                Pointer::Button(code, pressed) => r.instance.button(s, code, pressed),
                Pointer::Wheel(n) => r.instance.wheel(s, n),
            }
        }
        Op::Key {
            name,
            text,
            mods,
            code,
            pressed,
        } => r.instance.key(&name, text.as_deref(), mods, code, pressed),
        Op::Focus(sheet, focused) => {
            if let Some(s) = r.sheets.get(sheet) {
                r.instance.keyboard_focus(s, focused);
            }
        }
        Op::Emit(event, value) => r.instance.emit(&event, value),
        Op::Expose(name, role) => r.instance.expose(embed::Accessible {
            name,
            role: match role {
                Role::Window => embed::AccessibleRole::Window,
                Role::Dialog => embed::AccessibleRole::Dialog,
            },
            // Many frames cost nothing while no assistive technology
            // listens (library.md, "Assistive technologies").
            lazy: true,
            secret: Vec::new(),
        }),
        Op::Name(name) => r.instance.set_accessible_name(&name),
        Op::Position(at) => r.instance.set_screen_position(at),
        Op::A11yFocus(zone) => r.instance.set_focus(zone.as_deref()),
    }
}

/// Lets go of a scene, on the calling thread: its sheets (each returns once
/// the render let go of its surface, 2 s at most), then the instance (its
/// render thread joined, 5 s at most). The sheets whose surface the render
/// still held: they may be destroyed only once `Event::Detached` says it let
/// go ([`then_when_let_go`]).
fn let_go(r: Running, kind: &str) -> Vec<SheetId> {
    let t0 = Instant::now();
    let mut held = Vec::new();
    for sheet in r.sheets {
        let id = sheet.id();
        if !r.instance.detach(sheet) {
            held.push(id);
        }
    }
    slow(t0, kind, "detaching");
    let t0 = Instant::now();
    drop(r.instance);
    slow(t0, kind, "stopping");
    trim_soon();
    held
}

/// Runs `then` (which destroys the surfaces) now if the render let go of
/// every surface, else once scaena says it has (`Event::Detached`, in
/// [`ScaenaStage::drain`]). Whether it ran now.
fn then_when_let_go(
    shared: &Mutex<Shared>,
    mut held: Vec<SheetId>,
    then: Box<dyn FnOnce() + Send>,
    kind: &str,
) -> bool {
    if !held.is_empty() {
        let mut s = shared.lock().unwrap_or_else(|p| p.into_inner());
        held.retain(|id| match s.detached.iter().position(|d| d == id) {
            Some(i) => {
                s.detached.remove(i);
                false
            }
            None => true,
        });
        if !held.is_empty() {
            let scene = if kind.is_empty() {
                "a".to_owned()
            } else {
                format!("a {kind}")
            };
            tracing::warn!(
                "scaena: the render of {scene} scene had not let go of {} of its surfaces: they go once it has",
                held.len()
            );
            s.awaiting.push((held, then));
            return false;
        }
    }
    then();
    true
}

/// A redraw: scaena's commit once the scene has it.
#[derive(Default)]
struct Pending {
    state: Mutex<PendingState>,
    ready: Condvar,
}

#[derive(Default)]
struct PendingState {
    commit: Option<embed::Commit>,
    /// The scene had no sheet for it, or stopped first.
    gone: bool,
    /// The update stopped waiting before the scene had it.
    gave_up: bool,
}

impl Pending {
    fn give(&self, commit: Option<embed::Commit>) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match commit {
            Some(c) => state.commit = Some(c),
            None => state.gone = true,
        }
        drop(state);
        self.ready.notify_all();
    }
}

fn committed(r: Result<embed::Committed, embed::CommitError>) -> Committed {
    match r {
        Ok(embed::Committed::Presented) => Committed::Synced,
        Ok(embed::Committed::Unchanged) => Committed::Unchanged,
        Err(embed::CommitError::TimedOut) => Committed::TimedOut,
        Err(embed::CommitError::Late) => Committed::Late,
        Err(_) => Committed::Dropped,
    }
}

struct ScaenaTicket(Arc<Pending>);

impl Ticket for ScaenaTicket {
    fn wait(&mut self, timeout: Duration) -> Committed {
        let until = Instant::now() + timeout;
        let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if state.gone {
                return Committed::Dropped;
            }
            if state.commit.is_some() {
                break;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // The scene has not started yet: the redraw goes later,
                // without the closure.
                state.gave_up = true;
                return Committed::TimedOut;
            }
            state = self
                .0
                .ready
                .wait_timeout(state, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        let commit = state.commit.as_ref().expect("checked");
        committed(commit.wait(until.saturating_duration_since(Instant::now())))
    }

    fn poll(&mut self) -> Option<Committed> {
        let state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.gone {
            return Some(Committed::Dropped);
        }
        state.commit.as_ref()?.poll().map(committed)
    }
}

impl Stage for ScaenaStage {
    fn start(&mut self, kind: Kind, views: Vec<View>, values: &[Value]) -> Result<SceneId, String> {
        let scene = self.scene(kind)?;
        self.next += 1;
        let id = SceneId(self.next);
        let hang = self
            .to_hang
            .iter()
            .position(|k| *k == kind)
            .map(|i| self.to_hang.remove(i));
        if hang.is_some() {
            self.hanging.push(id);
        }
        let to_break = self
            .to_break
            .iter()
            .position(|k| *k == kind)
            .map(|i| self.to_break.remove(i));
        self.shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .slots
            .insert(id, Slot::default());
        let (shared, host, events, waker) = (
            self.shared.clone(),
            self.host.clone(),
            self.events.clone(),
            self.wake.1.clone(),
        );
        let values = values.to_vec();
        spawn("metator-scene", move || {
            if hang.is_some() {
                tracing::warn!("{TEST_BREAK_VAR}: this {} scene hangs as it starts", kind.name());
                std::thread::sleep(HANG);
                tracing::warn!("{TEST_BREAK_VAR}: this {} scene stopped hanging", kind.name());
            }
            let t0 = Instant::now();
            let started = start_now(&scene, &events, &host, views, &values);
            slow(t0, kind.name(), "starting");
            let mut s = shared.lock().unwrap_or_else(|p| p.into_inner());
            let r = match started {
                Ok(r) => r,
                Err((e, held)) if !held.is_empty() => {
                    // Its render still holds a surface it was attached to:
                    // the failure is said (and the surfaces may go, in
                    // `scene_lost` or by a stop meanwhile) once it has let
                    // go of them. The slot stays until then, still starting.
                    drop(s);
                    let (later, wake) = (shared.clone(), waker.clone());
                    let said = Box::new(move || {
                        let mut s = later.lock().unwrap_or_else(|p| p.into_inner());
                        let then = s.stopped_starting.remove(&id);
                        if then.is_none() && s.slots.remove(&id).is_some() {
                            s.failed.push((id, e));
                        }
                        drop(s);
                        if let Some(then) = then {
                            then();
                        }
                        let _ = (&*wake).write(&[1]);
                    });
                    then_when_let_go(&shared, held, said, kind.name());
                    return;
                }
                Err((e, _)) => {
                    if s.slots.remove(&id).is_some() {
                        s.failed.push((id, e));
                    } else if let Some(then) = s.stopped_starting.remove(&id) {
                        // Stopped while it started: the surfaces may go now.
                        drop(s);
                        then();
                    }
                    let _ = (&*waker).write(&[1]);
                    return;
                }
            };
            if to_break.is_some()
                && let Some(sheet) = r.sheets.first()
            {
                tracing::warn!("{TEST_BREAK_VAR}: breaking this {} scene", kind.name());
                let _ = r.instance.change().size(sheet, (40000, 1), 1.0).send();
            }
            let Some(slot) = s.slots.get_mut(&id) else {
                // Stopped while it started: let go of it now, then of its
                // surfaces.
                let then = s.stopped_starting.remove(&id);
                drop(s);
                let held = let_go(r, kind.name());
                if let Some(then) = then
                    && then_when_let_go(&shared, held, then, kind.name())
                {
                    let _ = (&*waker).write(&[1]);
                }
                return;
            };
            for op in std::mem::take(&mut slot.queued) {
                apply(&r, op);
            }
            let instance = r.instance.id();
            slot.running = Some(r);
            s.by_instance.insert(instance, id);
        });
        Ok(id)
    }

    fn set(&mut self, id: SceneId, values: &[Value]) {
        if !values.is_empty() {
            self.send(id, Op::Set(values.to_vec()));
        }
    }

    fn resize(
        &mut self,
        id: SceneId,
        sheet: usize,
        size: (u32, u32),
        scale: f64,
        values: &[Value],
        before_commit: Option<BeforeCommit>,
    ) -> Box<dyn Ticket> {
        let ticket = Arc::new(Pending::default());
        let known = self
            .shared
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .slots
            .contains_key(&id);
        if !known {
            ticket.give(None);
        } else {
            self.send(
                id,
                Op::Resize {
                    sheet,
                    size,
                    scale,
                    values: values.to_vec(),
                    before_commit,
                    ticket: ticket.clone(),
                },
            );
        }
        Box::new(ScaenaTicket(ticket))
    }

    fn pointer(&mut self, id: SceneId, sheet: usize, event: Pointer) {
        self.send(id, Op::Pointer(sheet, event));
    }

    fn keymap(&mut self, fd: OwnedFd, size: u32) {
        if let Err(e) = self.host.keymap(fd, size) {
            tracing::warn!("chrome: {e}; no text from keys");
        }
    }

    fn modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        self.host.modifiers(depressed, latched, locked, group);
    }

    fn repeat_info(&mut self, rate: i32, delay: i32) {
        self.host.repeat_info(rate, delay);
    }

    fn keyboard_left(&mut self) {
        self.host.keyboard_left();
    }

    /// scaena makes the key with the host's keymap (`Host::keys`): through
    /// the sheet with the keyboard (`Sheet::key_event`, which gives it to
    /// the scene), or, for a scene still starting, here, handed over in turn
    /// with what waits for it. Each key is made once: composing has state.
    fn key(&mut self, to: Option<(SceneId, usize)>, code: u32, pressed: bool) -> Typed {
        let state = if pressed {
            embed::KeyState::Pressed
        } else {
            embed::KeyState::Released
        };
        let typed = |t: Option<embed::Typed>| {
            t.map(|t| Typed {
                text: t.text,
                composing: t.composing,
                keysym: t.keysym,
                base: t.base,
            })
            .unwrap_or_default()
        };
        let mut shared = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        let Some(slot) = to.and_then(|(id, _)| shared.slots.get_mut(&id)) else {
            drop(shared);
            return typed(self.host.keys().translate(code, state));
        };
        let sheet = to.map_or(0, |(_, sheet)| sheet);
        let pressed_queued = slot.keys_queued.contains(&code);
        if let Some(r) = &slot.running
            && slot.queued.is_empty()
            && (pressed || !pressed_queued)
            && let Some(s) = r.sheets.get(sheet)
        {
            if pressed {
                slot.keys_queued.retain(|c| *c != code);
            }
            return typed(s.key_event(code, state));
        }
        let made = self.host.keys().translate(code, state);
        if let Some(t) = &made {
            if pressed {
                slot.keys_queued.push(code);
            } else {
                slot.keys_queued.retain(|c| *c != code);
            }
            let op = Op::Key {
                name: t.name.clone(),
                text: t.text.clone(),
                mods: t.mods,
                code,
                pressed,
            };
            match &slot.running {
                Some(r) if slot.queued.is_empty() => apply(r, op),
                _ => slot.queued.push(op),
            }
        }
        typed(made)
    }

    fn expose(&mut self, id: SceneId, name: &str, role: Role) {
        self.send(id, Op::Expose(name.to_owned(), role));
    }

    fn set_accessible_name(&mut self, id: SceneId, name: &str) {
        self.send(id, Op::Name(name.to_owned()));
    }

    fn set_screen_position(&mut self, id: SceneId, at: Option<(i32, i32)>) {
        self.send(id, Op::Position(at));
    }

    fn keyboard_focus(&mut self, id: SceneId, sheet: usize, focused: bool) {
        self.send(id, Op::Focus(sheet, focused));
    }

    fn set_focus(&mut self, id: SceneId, zone: Option<&str>) {
        self.send(id, Op::A11yFocus(zone.map(str::to_owned)));
    }

    fn emit(&mut self, id: SceneId, event: &str, value: Option<f32>) {
        self.send(id, Op::Emit(event.to_owned(), value));
    }

    fn stop(&mut self, id: SceneId, then: Box<dyn FnOnce() + Send>) {
        let mut s = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        let Some(mut slot) = s.slots.remove(&id) else {
            // Never started, or its start failed: nothing holds the surfaces.
            drop(s);
            then();
            return;
        };
        for op in slot.queued.drain(..) {
            if let Op::Resize { ticket, .. } = op {
                ticket.give(None);
            }
        }
        let Some(r) = slot.running.take() else {
            // Still starting: its thread is attaching to the surfaces (or
            // is about to), so they must not go yet. It lets go of the scene
            // once it has started and then runs `then`; kept under the lock
            // that thread takes when it is done, so it finds it.
            s.stopped_starting.insert(id, then);
            return;
        };
        s.by_instance.remove(&r.instance.id());
        drop(s);
        let hang = self.hanging.contains(&id);
        let waker = self.wake.1.clone();
        let shared = self.shared.clone();
        spawn("metator-scene", move || {
            if hang {
                tracing::warn!("{TEST_BREAK_VAR}: this scene hangs as it stops");
                std::thread::sleep(HANG);
            }
            let held = let_go(r, "");
            // What `then` asked of the connection is sent when the main loop
            // flushes: wake it. (Run later from `drain`, on the main loop.)
            if then_when_let_go(&shared, held, then, "") {
                let _ = (&*waker).write(&[1]);
            }
        })
    }

    fn presented(&self, id: SceneId, sheet: usize) -> Option<(u32, u32)> {
        let s = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        s.slots
            .get(&id)?
            .running
            .as_ref()?
            .sheets
            .get(sheet)?
            .presented()
            .map(|(logical, _)| logical)
    }

    fn drain(&mut self) -> Vec<(SceneId, StageEvent)> {
        let mut sink = [0u8; 64];
        while matches!((&self.wake.0).read(&mut sink), Ok(n) if n > 0) {}
        let mut s = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        let mut out: Vec<(SceneId, StageEvent)> = std::mem::take(&mut s.failed)
            .into_iter()
            .map(|(id, e)| (id, StageEvent::Lost(e)))
            .collect();
        let mut let_go_of: Vec<Box<dyn FnOnce() + Send>> = Vec::new();
        for (from, event) in self.events.drain() {
            // A render that had not let go of a sheet's surface has: the
            // surfaces of its scene go once it has let go of all of them.
            if let Event::Detached { sheet } = event {
                let mut found = false;
                for (held, _) in s.awaiting.iter_mut() {
                    if let Some(i) = held.iter().position(|h| *h == sheet) {
                        held.remove(i);
                        found = true;
                    }
                }
                if found {
                    let (done, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut s.awaiting)
                        .into_iter()
                        .partition(|(h, _)| h.is_empty());
                    s.awaiting = waiting;
                    let_go_of.extend(done.into_iter().map(|(_, then)| then));
                } else {
                    s.detached.push(sheet);
                    let n = s.detached.len();
                    if n > DETACHED_KEPT {
                        s.detached.drain(..n - DETACHED_KEPT);
                    }
                }
                continue;
            }
            let Some(&id) = s.by_instance.get(&from) else {
                continue;
            };
            let e = match event {
                Event::Close { .. } => StageEvent::Close,
                Event::Maximize { .. } => StageEvent::Maximize,
                Event::Minimize { .. } => StageEvent::Minimize,
                Event::Fullscreen { .. } => StageEvent::Fullscreen,
                Event::Move { .. } => StageEvent::Move,
                Event::Resize { edges, .. } => StageEvent::Resize(edges),
                Event::Menu { .. } => StageEvent::Menu,
                Event::Emitted { name, value, .. } => StageEvent::Emitted(name, value),
                Event::Cursor { cursor, .. } => StageEvent::Cursor(cursor.name(), cursor.shape()),
                Event::ConnectionLost { error } | Event::Failed { error } => StageEvent::Lost(error),
                Event::Committed { .. } => StageEvent::Committed,
                _ => continue,
            };
            out.push((id, e));
        }
        drop(s);
        if !let_go_of.is_empty() {
            tracing::debug!(
                "scaena: {} scenes' renders let go late: their surfaces go now",
                let_go_of.len()
            );
        }
        for then in let_go_of {
            then();
        }
        out
    }

    fn fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.events.as_fd())
    }

    fn wake_fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.wake.0.as_fd())
    }

    fn let_value(&mut self, kind: Kind, name: &str) -> Option<f64> {
        match self.scene(kind) {
            Ok(scene) => scene.let_value(name).map(f64::from),
            Err(e) => {
                tracing::debug!("scaena: {e}");
                None
            }
        }
    }

    fn declares(&mut self, kind: Kind, name: &str) -> bool {
        self.scene(kind).is_ok_and(|scene| scene.declares(name))
    }

    fn restyle(&mut self, style: Option<&super::look::Style>) -> bool {
        let changed = self.roots.set(style);
        if changed {
            // Read again when next started: the instances running keep what
            // they read.
            self.scenes.clear();
        }
        changed
    }
}

/// Starts an instance and attaches it to its surfaces, on a scene's thread.
/// Failing, what was attached is let go of: the sheets its render still
/// held come with the error ([`let_go`]).
fn start_now(
    scene: &Scene,
    events: &Events,
    host: &Host,
    views: Vec<View>,
    values: &[Value],
) -> Result<Running, (String, Vec<SheetId>)> {
    let instance = scene.start(events).map_err(|e| (e.to_string(), Vec::new()))?;
    // Every value before the first frame: one change, no size.
    if !values.is_empty() {
        let _ = self::values(instance.change(), values).send();
    }
    let mut sheets = Vec::new();
    for v in views {
        let view = embed::View {
            size: (v.size.0.max(1), v.size.1.max(1)),
            scale: v.scale as f32,
            surface: v.index,
            ..embed::View::default()
        };
        match instance.attach(host, &v.surface, view) {
            Ok(sheet) => sheets.push(sheet),
            Err(e) => {
                let held = let_go(Running { instance, sheets }, "");
                return Err((e.to_string(), held));
            }
        }
    }
    Ok(Running { instance, sheets })
}
