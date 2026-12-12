//! What metator asks of the compositor for its frames, menu, switcher and
//! overview, against the fake compositor, with a stage that draws nothing:
//! it commits the surface itself where scaena would present a frame.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use limen_protocols::window_management::server::limen_window_v1::DecorationHint;
use metator::chrome::stage::{
    BeforeCommit, Committed, Kind, Pointer, SceneId, Stage, StageEvent, Ticket, Typed, Value, View,
};
use victi_config::MetatorConfig;
use wayland_client::Proxy;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_server::protocol::wl_compositor::WlCompositor;
use wayland_server::protocol::wl_seat::WlSeat;

use limen_protocols::window_management::server::limen_layer_v1::Layer;

use super::fake::{Fake, Req};
use super::{Harness, count, desktop, index, s};

/// What the stage was asked, for the test to read.
#[derive(Default)]
pub struct StageLog {
    /// Each scene started: kind, id, surface (protocol id).
    pub started: Vec<(Kind, SceneId, u32)>,
    pub stopped: Vec<SceneId>,
    /// Each redraw at a new size: scene, size.
    pub resized: Vec<(SceneId, (u32, u32))>,
    /// Whether each of them was in step (with a closure to run before its
    /// commit) or catching up.
    pub in_step: Vec<bool>,
    pub values: Vec<(SceneId, Value)>,
    /// Events metator fired in a scene.
    pub emitted: Vec<(SceneId, String)>,
    /// Buttons metator handed a scene: scene, button, pressed.
    pub buttons: Vec<(SceneId, u32, bool)>,
    /// Each look's style the scenes were drawn in from then on (its
    /// tokens; `None`: the installed scenes).
    pub restyled: Vec<Option<String>>,
}

/// A redraw that missed its update: scene, surface, size.
type LateRedraw = (SceneId, WlSurface, (u32, u32));

#[derive(Clone, Default)]
pub struct Shared {
    pub log: Arc<Mutex<StageLog>>,
    events: Arc<Mutex<Vec<(SceneId, StageEvent)>>>,
    waker: Arc<Mutex<Option<UnixStream>>>,
    /// Redraws at a new size are late: not committed until [`Shared::finish_late`].
    late: Arc<Mutex<bool>>,
    /// The late redraws; how many times they were finished.
    pending: Arc<Mutex<Vec<LateRedraw>>>,
    finished: Arc<Mutex<u64>>,
    /// The size of each scene's last committed picture.
    presented: Arc<Mutex<HashMap<SceneId, (u32, u32)>>>,
    /// Scenes started from now on never present a picture (a scene that
    /// cannot configure its surface).
    blank: Arc<Mutex<bool>>,
    /// Stops are deferred, as scaena's are (a scene lets go of its surfaces
    /// on a thread of its own, later): what `stop` was asked to do then,
    /// done when the test says ([`Shared::let_go`]).
    defer_stops: Arc<Mutex<bool>>,
    deferred: Arc<Mutex<Vec<StopThen>>>,
    /// Redraws in step paint this long, one at a time ([`Shared::make_slow`]).
    slow: Arc<Mutex<Option<Duration>>>,
    renderer: Arc<Mutex<()>>,
    renders: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    /// The size and scale each scene was last asked to draw at, in the
    /// slow mode.
    asked: Arc<Mutex<HashMap<SceneId, Asked>>>,
    /// The stage reads metator's connection on a thread of its own, as
    /// scaena's reader of the connection does (set before connecting).
    pub reads: Arc<std::sync::atomic::AtomicBool>,
    /// The frame scene's sizes in the look's style ([`Stage::let_value`]).
    lets: Arc<Mutex<HashMap<String, f64>>>,
}

/// A size and a scale (in thousandths) a scene was asked to draw at.
type Asked = ((u32, u32), u64);

type StopThen = Box<dyn FnOnce() + Send>;

impl Shared {
    /// A scene asks for something, as scaena's events would.
    pub fn send(&self, scene: SceneId, event: StageEvent) {
        self.events.lock().unwrap().push((scene, event));
        if let Some(w) = self.waker.lock().unwrap().as_mut() {
            let _ = w.write_all(&[1]);
        }
    }

    pub fn scene_on(&self, surface: u32) -> SceneId {
        let log = self.log.lock().unwrap();
        log.started
            .iter()
            .find(|(_, _, s)| *s == surface)
            .map(|(_, id, _)| *id)
            .expect("a scene on that surface")
    }

    pub fn kinds(&self) -> Vec<Kind> {
        self.log.lock().unwrap().started.iter().map(|(k, _, _)| *k).collect()
    }

    /// From now on a scene stopped lets go of its surfaces only when
    /// [`Shared::let_go`] says.
    pub fn defer_stops(&self) {
        *self.defer_stops.lock().unwrap() = true;
    }

    /// The scenes stopped so far and still holding their surfaces.
    pub fn holding(&self) -> usize {
        self.deferred.lock().unwrap().len()
    }

    /// The oldest `n` scenes stopped let go of their surfaces (what metator
    /// asked to be done then is done, from this thread, as from scaena's),
    /// and the main loop is woken to send it.
    pub fn let_go(&self, n: usize) {
        let now: Vec<StopThen> = {
            let mut d = self.deferred.lock().unwrap();
            let n = n.min(d.len());
            d.drain(..n).collect()
        };
        for then in now {
            then();
        }
        if let Some(w) = self.waker.lock().unwrap().as_mut() {
            let _ = w.write_all(&[1]);
        }
    }

    /// The scene last started on this surface (protocol ids are reused).
    pub fn last_scene_on(&self, surface: u32) -> Option<SceneId> {
        let log = self.log.lock().unwrap();
        log.started
            .iter()
            .rev()
            .find(|(_, _, s)| *s == surface)
            .map(|(_, id, _)| *id)
    }

    /// Scenes started from now on draw nothing.
    pub fn make_blank(&self) {
        *self.blank.lock().unwrap() = true;
    }

    /// From now on redraws at a new size miss their update.
    pub fn make_late(&self) {
        *self.late.lock().unwrap() = true;
    }

    /// From now on a redraw in step is painted as scaena paints it on a
    /// software renderer under load: its scene's render takes it at once,
    /// but the frames are finished one after another, `paint` each (the
    /// card, here the CPU, is shared); then the closure metator gave it
    /// runs and the surface is committed. Its ticket is scaena's: one the
    /// render has taken is waited for until it is committed, 2 s at most
    /// (the late commit, `Commit::wait`). A redraw at the size already
    /// asked is done at once (nothing to commit).
    pub fn make_slow(&self, paint: Duration) {
        *self.slow.lock().unwrap() = Some(paint);
    }

    /// Every slow redraw has been painted and committed.
    pub fn finish_slow(&self) {
        *self.slow.lock().unwrap() = None;
        let renders = std::mem::take(&mut *self.renders.lock().unwrap());
        for r in renders {
            r.join().unwrap();
        }
    }

    /// The size of a scene's last committed picture (1 × 1: its first, before
    /// it was drawn at a real size).
    pub fn presented(&self, scene: SceneId) -> Option<(u32, u32)> {
        self.presented.lock().unwrap().get(&scene).copied()
    }

    /// The late redraws are drawn now: committed, said to metator.
    pub fn finish_late(&self) {
        *self.late.lock().unwrap() = false;
        let pending = std::mem::take(&mut *self.pending.lock().unwrap());
        for (scene, surface, size) in pending {
            surface.commit();
            self.presented.lock().unwrap().insert(scene, size);
            self.send(scene, StageEvent::Committed);
        }
        *self.finished.lock().unwrap() += 1;
    }
}

struct TestStage {
    shared: Shared,
    surfaces: HashMap<SceneId, Vec<WlSurface>>,
    wake: UnixStream,
    next: u64,
    /// The look's style the scenes are in (its tokens).
    style: Option<String>,
}

/// A redraw that missed its update: done once the test says so.
struct LateTicket {
    shared: Shared,
    at: u64,
}

impl Ticket for LateTicket {
    fn wait(&mut self, _: Duration) -> Committed {
        Committed::TimedOut
    }

    fn poll(&mut self) -> Option<Committed> {
        (*self.shared.finished.lock().unwrap() > self.at).then_some(Committed::Synced)
    }
}

/// A slow redraw, as far as its ticket goes: committed yet.
#[derive(Clone, Default)]
struct SlowTicket(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl SlowTicket {
    fn wait_committed(&self, timeout: Duration) -> bool {
        let (committed, changed) = &*self.0;
        let st = committed.lock().unwrap();
        let (st, _) = changed.wait_timeout_while(st, timeout, |c| !*c).unwrap();
        *st
    }
}

impl Ticket for SlowTicket {
    /// Taken by its render at once: waited for until it is committed, past
    /// `timeout` too, 2 s at most (scaena's late path).
    fn wait(&mut self, timeout: Duration) -> Committed {
        if self.wait_committed(timeout) || self.wait_committed(Duration::from_secs(2)) {
            Committed::Synced
        } else {
            Committed::Late
        }
    }

    fn poll(&mut self) -> Option<Committed> {
        (*self.0.0.lock().unwrap()).then_some(Committed::Synced)
    }
}

struct Done;

impl Ticket for Done {
    fn wait(&mut self, _: Duration) -> Committed {
        Committed::Synced
    }

    fn poll(&mut self) -> Option<Committed> {
        Some(Committed::Synced)
    }
}

impl Stage for TestStage {
    fn start(&mut self, kind: Kind, views: Vec<View>, values: &[Value]) -> Result<SceneId, String> {
        self.next += 1;
        let id = SceneId(self.next);
        let surface = views.first().map_or(0, |v| v.surface.id().protocol_id());
        let mut log = self.shared.log.lock().unwrap();
        log.started.push((kind, id, surface));
        log.values.extend(values.iter().map(|v| (id, v.clone())));
        // scaena attaches a buffer from its first frame on.
        if !*self.shared.blank.lock().unwrap() {
            for v in &views {
                v.surface.commit();
            }
            if let Some(v) = views.first() {
                self.shared.presented.lock().unwrap().insert(id, v.size);
            }
        }
        self.surfaces.insert(id, views.into_iter().map(|v| v.surface).collect());
        Ok(id)
    }

    fn set(&mut self, id: SceneId, values: &[Value]) {
        self.shared
            .log
            .lock()
            .unwrap()
            .values
            .extend(values.iter().map(|v| (id, v.clone())));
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
        self.set(id, values);
        {
            let mut log = self.shared.log.lock().unwrap();
            log.resized.push((id, size));
            log.in_step.push(before_commit.is_some());
        }
        let slow = *self.shared.slow.lock().unwrap();
        if let Some(paint) = slow {
            let asked = (size, (scale * 1000.0).round() as u64);
            let again = self.shared.asked.lock().unwrap().insert(id, asked) == Some(asked);
            if again {
                return Box::new(Done);
            }
            let surface = self.surfaces.get(&id).and_then(|s| s.get(sheet)).cloned();
            if before_commit.is_some()
                && let Some(surface) = surface
            {
                let before_commit = before_commit.expect("checked");
                let ticket = SlowTicket::default();
                let (shared, theirs) = (self.shared.clone(), ticket.clone());
                // Every render takes its redraw at once and paints it;
                // the card (the CPU, on lavapipe) finishes them one after
                // another.
                let render = std::thread::spawn(move || {
                    let _one_at_a_time = shared.renderer.lock().unwrap();
                    // (Finished at once when the test says the renderer is
                    // slow no more.)
                    let painting = std::time::Instant::now();
                    while painting.elapsed() < paint && shared.slow.lock().unwrap().is_some() {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    before_commit();
                    surface.commit();
                    shared.presented.lock().unwrap().insert(id, size);
                    *theirs.0.0.lock().unwrap() = true;
                    theirs.0.1.notify_all();
                    shared.send(id, StageEvent::Committed);
                });
                self.shared.renders.lock().unwrap().push(render);
                return Box::new(ticket);
            }
        }
        if *self.shared.late.lock().unwrap() {
            if let Some(surface) = self.surfaces.get(&id).and_then(|s| s.get(sheet)) {
                self.shared.pending.lock().unwrap().push((id, surface.clone(), size));
            }
            let at = *self.shared.finished.lock().unwrap();
            return Box::new(LateTicket {
                shared: self.shared.clone(),
                at,
            });
        }
        if let Some(f) = before_commit {
            f();
        }
        if let Some(surface) = self.surfaces.get(&id).and_then(|s| s.get(sheet)) {
            surface.commit();
        }
        self.shared.presented.lock().unwrap().insert(id, size);
        Box::new(Done)
    }

    fn pointer(&mut self, id: SceneId, _: usize, event: Pointer) {
        if let Pointer::Button(button, pressed) = event {
            self.shared.log.lock().unwrap().buttons.push((id, button, pressed));
        }
    }
    fn key(&mut self, _: Option<(SceneId, usize)>, _: u32, _: bool) -> Typed {
        Typed::default()
    }
    fn keyboard_focus(&mut self, _: SceneId, _: usize, _: bool) {}
    fn emit(&mut self, id: SceneId, event: &str, _: Option<f32>) {
        self.shared.log.lock().unwrap().emitted.push((id, event.to_owned()));
    }

    fn stop(&mut self, id: SceneId, then: Box<dyn FnOnce() + Send>) {
        self.surfaces.remove(&id);
        self.shared.log.lock().unwrap().stopped.push(id);
        if *self.shared.defer_stops.lock().unwrap() {
            self.shared.deferred.lock().unwrap().push(then);
        } else {
            then();
        }
    }

    fn presented(&self, id: SceneId, _: usize) -> Option<(u32, u32)> {
        self.shared.presented.lock().unwrap().get(&id).copied()
    }

    fn drain(&mut self) -> Vec<(SceneId, StageEvent)> {
        let mut sink = [0u8; 64];
        while matches!(self.wake.read(&mut sink), Ok(n) if n > 0) {}
        std::mem::take(&mut *self.shared.events.lock().unwrap())
    }

    fn fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.wake.as_fd())
    }

    /// The test's scenes have everything: the newest facts are sent.
    fn declares(&mut self, _: Kind, _: &str) -> bool {
        true
    }

    fn let_value(&mut self, _: Kind, name: &str) -> Option<f64> {
        self.shared.lets.lock().unwrap().get(name).copied()
    }

    /// As the frame scene does: its lets from the look's frame tokens.
    fn restyle(&mut self, style: Option<&metator::chrome::look::Style>) -> bool {
        let print = style.map(|s| format!("{:?}", s.tokens));
        if print == self.style {
            return false;
        }
        let mut lets = self.shared.lets.lock().unwrap();
        lets.clear();
        for (token, name) in [
            ("frame_radius_top", "frame_radius"),
            ("frame_radius_bottom", "frame_radius_lower"),
            ("frame_title_height", "frame_title_bar"),
        ] {
            if let Some(v) = style.and_then(|s| s.tokens.get(token)).and_then(|v| v.as_integer()) {
                lets.insert(name.to_owned(), v as f64);
            }
        }
        self.style = print.clone();
        self.shared.log.lock().unwrap().restyled.push(print);
        true
    }
}

impl Harness {
    /// metator with a compositor global and the test stage, on the usual
    /// desktop (one output, one seat).
    pub(crate) fn with_stage() -> (Harness, Shared) {
        Harness::with_stage_and(|_| {})
    }

    /// Like [`Harness::with_stage`], with more options set by `setup`.
    fn with_stage_and(setup: impl FnOnce(&mut metator::Options) + Send + 'static) -> (Harness, Shared) {
        let (mut h, shared) = Harness::with_stage_bare(setup);
        desktop(&mut h);
        (h, shared)
    }

    /// [`Harness::with_stage`] with a `wl_seat` that has a keyboard: the
    /// keyboard enters and leaves metator's surfaces when the test says.
    pub(crate) fn with_stage_keyboard() -> (Harness, Shared) {
        let mut h = Harness::new();
        h.handle.create_global::<Fake, WlCompositor, ()>(6, ());
        h.handle.create_global::<Fake, WlSeat, ()>(7, ());
        h.globals += 2;
        let shared = Shared::default();
        h.connect_stage(shared.clone(), |_| {});
        desktop(&mut h);
        h.pump_until("metator to get a keyboard", |f| !f.keyboards.is_empty());
        (h, shared)
    }

    /// metator with the test stage, before any output or seat.
    fn with_stage_bare(setup: impl FnOnce(&mut metator::Options) + Send + 'static) -> (Harness, Shared) {
        let mut h = Harness::new();
        h.handle.create_global::<Fake, WlCompositor, ()>(6, ());
        h.globals += 1;
        let shared = Shared::default();
        h.connect_stage(shared.clone(), setup);
        (h, shared)
    }

    /// Connects metator with the test stage sharing `shared`.
    pub(crate) fn connect_stage(&mut self, shared: Shared, setup: impl FnOnce(&mut metator::Options) + Send + 'static) {
        let stage_shared = shared;
        self.connect_with(MetatorConfig::default(), None, move |options| {
            setup(options);
            options.chrome.stage = Some(Box::new(move |conn, _| {
                if stage_shared.reads.load(std::sync::atomic::Ordering::SeqCst) {
                    read_on_a_thread(conn.clone());
                }
                let (wake, waker) = UnixStream::pair().map_err(|e| e.to_string())?;
                wake.set_nonblocking(true).map_err(|e| e.to_string())?;
                *stage_shared.waker.lock().unwrap() = Some(waker);
                Ok(Box::new(TestStage {
                    shared: stage_shared,
                    surfaces: HashMap::new(),
                    wake,
                    next: 0,
                    style: None,
                }) as Box<dyn Stage>)
            }));
        });
    }

    /// Lets metator read what the stage sent and ask for an update.
    pub(crate) fn settle_stage(&mut self) {
        let dirty = self.fake.dirty_requests;
        self.pump_until("metator to ask for an update", |f| f.dirty_requests > dirty);
    }
}

/// Reads the connection for every queue, as scaena's reader does: prepares
/// a read, waits for the connection, reads; until it closes.
fn read_on_a_thread(conn: wayland_client::Connection) {
    std::thread::spawn(move || {
        loop {
            let Some(guard) = conn.prepare_read() else {
                continue;
            };
            let mut fds = [rustix::event::PollFd::from_borrowed_fd(
                guard.connection_fd(),
                rustix::event::PollFlags::IN,
            )];
            if rustix::event::poll(&mut fds, None).is_err() {
                continue;
            }
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => return,
            }
        }
    });
}

fn decoration_surface(log: &[Req], name: &str) -> u32 {
    log.iter()
        .find_map(|r| match r {
            Req::Decoration(w, surface) if w == name => Some(*surface),
            _ => None,
        })
        .expect("a decoration")
}

fn propose(log: &[Req], name: &str) -> Option<(i32, i32)> {
    log.iter().rev().find_map(|r| match r {
        Req::Propose(w, x, y) if w == name => Some((*x, *y)),
        _ => None,
    })
}

#[test]
fn a_frame_follows_its_window() {
    // The same window without frames, for its slot.
    let mut plain = Harness::new();
    plain.connect(MetatorConfig::default(), None);
    desktop(&mut plain);
    plain.add_window("w1");
    let bare = plain.update();
    let slot = super::position(&bare, "w1").unwrap();
    let slot_size = propose(&bare, "w1").unwrap();

    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1");
    let log = h.update();
    // Server-side decorations, a decoration below the window, a scene on it.
    assert!(log.contains(&Req::DecorationMode(s("w1"), 1)), "{log:?}");
    let surface = decoration_surface(&log, "w1");
    assert!(index(&log, &Req::GetNode(s("w1"))) < index(&log, &Req::Decoration(s("w1"), surface)));
    assert_eq!(stage.kinds(), [Kind::Frame]);
    // Tiled: a 2 px border is part of the slot; the client gets the rest.
    assert_eq!(super::position(&log, "w1"), Some((slot.0 + 2, slot.1 + 2)));
    assert_eq!(propose(&log, "w1"), Some((slot_size.0 - 4, slot_size.1 - 4)));
    assert!(
        !log.iter().any(|r| matches!(r, Req::SyncNextCommit(_))),
        "nothing to draw round yet"
    );

    // The window commits that size: the frame is drawn round it in this
    // update, committed after sync_next_commit and before update_finish.
    let (w, h_) = (slot_size.0 - 4, slot_size.1 - 4);
    h.resize("w1", w, h_);
    let log = h.update();
    assert!(
        log.contains(&Req::DecorationOffset(s("w1"), -10, -10)),
        "reach 8 + border 2: {log:?}"
    );
    let sync = index(&log, &Req::SyncNextCommit(s("w1")));
    let commit = index(&log, &Req::SurfaceCommit(surface));
    assert!(sync < commit && commit < index(&log, &Req::UpdateFinish));
    assert!(
        log.contains(&Req::Clip(s("w1"), w, h_, [10.0; 4])),
        "rounded like the frame: {log:?}"
    );
    let scene = stage.scene_on(surface);
    assert_eq!(
        stage.log.lock().unwrap().resized.last(),
        Some(&(scene, ((w + 20) as u32, (h_ + 20) as u32)))
    );
    // Its model size is the outer one: nothing moves.
    assert_eq!(propose(&log, "w1"), None);

    // A new title: drawn, no new size, no sync.
    h.window("w1").title(Some("other".into()));
    let log = h.update();
    assert!(!log.contains(&Req::SyncNextCommit(s("w1"))));
    assert!(
        stage
            .log
            .lock()
            .unwrap()
            .values
            .contains(&(scene, Value::text("frame.title", "other"))),
        "the title reached the scene"
    );

    // Closed: the scene stops, the decoration and its surface go.
    h.close("w1");
    let log = h.update();
    assert!(log.contains(&Req::DecorationDestroyed(s("w1"))));
    assert!(index(&log, &Req::DecorationDestroyed(s("w1"))) < index(&log, &Req::SurfaceDestroyed(surface)));
    assert_eq!(stage.log.lock().unwrap().stopped, [scene]);
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn windows_that_draw_their_own_get_no_frame_but_the_tiled_border() {
    let (mut h, stage) = Harness::with_stage();
    h.update(); // bindings
    let w = h.add_window("w1");
    w.decoration_hint(DecorationHint::OnlyClient);
    let log = h.update();
    // They keep their own decorations: never told to drop them.
    assert!(!log.iter().any(|r| matches!(r, Req::DecorationMode(..))), "{log:?}");
    // Tiled, the 2 px border goes round them all the same, as the focus
    // ring every tiled window has.
    let surface = decoration_surface(&log, "w1");
    assert_eq!(stage.kinds(), [Kind::Frame]);
    h.resize("w1", 944, 1020);
    let log = h.update();
    assert!(log.contains(&Req::DecorationOffset(s("w1"), -10, -10)), "{log:?}");
    let scene = stage.scene_on(surface);
    assert!(
        stage
            .log
            .lock()
            .unwrap()
            .values
            .contains(&(scene, Value::fact("frame.look", "border")))
    );

    // Free (stacking, Super+Space twice through tiling): their own title
    // bar, nothing of metator's.
    h.press(super::KEY_SPACE, super::SUPER);
    let mut log = h.update();
    h.press(super::KEY_SPACE, super::SUPER);
    log.extend(h.update());
    assert!(log.contains(&Req::DecorationDestroyed(s("w1"))), "{log:?}");
    assert!(!log.iter().any(|r| matches!(r, Req::DecorationMode(..))));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn a_stacked_window_gets_a_title_bar_and_keeps_it_maximized() {
    let (mut h, stage) = Harness::with_stage();
    h.update(); // bindings
    h.press(super::KEY_SPACE, super::SUPER); // toggle-mode: tiling
    h.update();
    h.press(super::KEY_SPACE, super::SUPER); // and stacking
    h.update();
    h.add_window("w1");
    let log = h.update();
    let surface = decoration_surface(&log, "w1");
    h.resize("w1", 400, 300);
    let log = h.update();
    assert!(log.contains(&Req::DecorationOffset(s("w1"), -10, -40)), "{log:?}");
    assert!(log.contains(&Req::Clip(s("w1"), 400, 300, [0.0, 0.0, 10.0, 10.0])));
    let scene = stage.scene_on(surface);

    // The frame asks: maximize. The window is maximized and keeps its
    // title bar (the way out again), with square corners.
    stage.send(scene, StageEvent::Maximize);
    h.settle_stage();
    let log = h.update();
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::States(w, bits) if w == "w1" && bits & 1 != 0)),
        "{log:?}"
    );
    assert!(
        !log.iter()
            .any(|r| matches!(r, Req::DecorationOffset(w, 0, 0) if w == "w1")),
        "the frame stays: {log:?}"
    );
    h.resize("w1", 1276, 686);
    let log = h.update();
    assert!(
        log.contains(&Req::SyncNextCommit(s("w1"))),
        "redrawn round the new size, in step: {log:?}"
    );
    assert!(
        log.contains(&Req::Clip(s("w1"), 1276, 686, [0.0; 4])),
        "square corners when maximized: {log:?}"
    );

    // The frame asks: close.
    stage.send(scene, StageEvent::Close);
    h.settle_stage();
    let log = h.update();
    assert!(log.contains(&Req::Close(s("w1"))));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn minimize_hides_until_the_switcher_brings_it_back() {
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1").dimensions(400, 300, 0);
    h.add_window("w2").dimensions(300, 300, 0);
    let log = h.update();
    let surface = decoration_surface(&log, "w2");
    let scene = stage.scene_on(surface);
    stage.send(scene, StageEvent::Minimize);
    h.settle_stage();
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("w2"))));
    assert!(log.contains(&Req::Focus(s("w1"))), "focus goes back");

    // Alt+Tab: the switcher, a shell surface with the keyboard.
    h.press(0xff09, 8);
    let log = h.update();
    let shell = log
        .iter()
        .find_map(|r| match r {
            Req::ShellSurface(n, _) => Some(*n),
            _ => None,
        })
        .expect("a shell surface");
    assert!(log.contains(&Req::FocusShell(shell)));
    // Each row has a live thumbnail of its window (a view, also of the
    // minimized one), on the card.
    for name in ["w1", "w2"] {
        assert!(log.contains(&Req::View(s(name))), "{name} has no thumbnail: {log:#?}");
        assert!(
            log.iter()
                .any(|r| matches!(r, Req::Position(n, ..) if *n == format!("view {name}"))),
            "{log:#?}"
        );
    }
    assert_eq!(stage.kinds().last(), Some(&Kind::Switcher));
    let log = stage.log.lock().unwrap();
    assert!(
        log.values
            .iter()
            .any(|(_, v)| *v == Value::fact("sw.1.minimized", true)),
        "w2 listed as minimized"
    );
}

/// The overview zooms every workspace out: a backdrop and a tile per
/// workspace below the windows, an overlay above them with the keyboard,
/// the windows themselves scaled (no picture of them taken, no new size
/// proposed). Leaving: the overlay goes at once, the windows go back to
/// scale 1 where they were, the rest goes once they are there.
#[test]
fn the_overview_zooms_the_workspaces_out_and_comes_back() {
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    h.resize("w1", 944, 1020);
    h.resize("w2", 944, 1020);
    let before = h.update();
    h.press(0xff09, 64); // Super+Tab
    let log = h.update();
    // The backdrop, the two workspaces' tiles (the windows' and the empty
    // one at the end), the overlay.
    let shells = overview_shells(&log);
    assert_eq!(shells.len(), 4, "{log:?}");
    for n in &shells[..3] {
        assert!(log.contains(&Req::PlaceBottom(format!("shell {n}"))), "{log:?}");
    }
    let overlay = shells[3];
    assert!(log.contains(&Req::PlaceTop(format!("shell {overlay}"))));
    assert!(log.contains(&Req::FocusShell(overlay)));
    for w in ["w1", "w2"] {
        assert!(log.contains(&Req::Scale(s(w), 0.5)), "{w} at half size: {log:?}");
    }
    assert_eq!(
        count(&log, |r| matches!(r, Req::Propose(..))),
        0,
        "the windows keep their size"
    );
    assert_eq!(stage.kinds().iter().filter(|k| **k == Kind::Zoom).count(), 4);
    assert_eq!(stage.kinds().iter().filter(|k| **k == Kind::Overview).count(), 0);

    // Super+Tab again: the overlay goes, the windows go back.
    h.press(0xff09, 64);
    let log = h.update();
    assert!(log.contains(&Req::Scale(s("w1"), 1.0)) && log.contains(&Req::Scale(s("w2"), 1.0)));
    assert!(log.contains(&Req::ShellDestroyed(overlay)), "{log:?}");
    for w in ["w1", "w2"] {
        let first = before.iter().find_map(|r| match r {
            Req::Position(n, x, y) if n == w => Some((*x, *y)),
            _ => None,
        });
        let back = log.iter().rev().find_map(|r| match r {
            Req::Position(n, x, y) if n == w => Some((*x, *y)),
            _ => None,
        });
        if let Some(first) = first {
            assert_eq!(back, Some(first), "{w} where it was: {log:?}");
        }
    }
    let log2 = h.update();
    assert!(log.contains(&Req::Focus(s("w2"))) || log2.contains(&Req::Focus(s("w2"))));
    // The backdrop and the tiles once the windows are back.
    wait_zoom_gone(&mut h, &shells[..3]);
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// Updates until every one of these shell surfaces went (the overview's
/// closing ends when its spring has settled: at most 3 s).
fn wait_zoom_gone(h: &mut Harness, shells: &[u32]) {
    for _ in 0..50 {
        if shells.iter().all(|n| h.fake.log.contains(&Req::ShellDestroyed(*n))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
        h.update();
    }
    panic!("the overview's surfaces {shells:?} did not go: {:?}", h.fake.log);
}

/// While the overview has the keyboard a window that opens takes the
/// model's focus but not the keyboard: the overview's filter
/// and Escape keep working. Once it closes, the focused window gets it.
#[test]
fn a_window_opening_under_the_overview_does_not_take_the_keyboard() {
    let (mut h, _) = Harness::with_stage();
    h.add_window("w1");
    h.update();
    h.resize("w1", 944, 1020);
    h.update();
    h.press(0xff09, 64); // Super+Tab
    let log = h.update();
    assert!(log.iter().any(|r| matches!(r, Req::FocusShell(_))), "{log:?}");
    h.add_window("w2");
    let log = h.update();
    assert!(
        !log.iter().any(|r| matches!(r, Req::Focus(_) | Req::ClearFocus)),
        "the keyboard stays with the overview: {log:?}"
    );
    h.resize("w2", 600, 600);
    let log = h.update();
    assert!(
        !log.iter().any(|r| matches!(r, Req::Focus(_) | Req::ClearFocus)),
        "{log:?}"
    );
    // Closed: the focused window gets the keyboard.
    h.press(0xff09, 64);
    let log = h.update();
    let log2 = h.update();
    assert!(
        log.iter().chain(&log2).any(|r| matches!(r, Req::Focus(_))),
        "{log:?} {log2:?}"
    );
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// Four fingers up open the overview, down close it; three fingers do
/// nothing while it is open (the strip is not shown as such there).
#[test]
fn four_fingers_open_and_close_the_overview() {
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1");
    h.add_window("w2");
    h.update();
    h.resize("w1", 944, 1020);
    h.resize("w2", 944, 1020);
    h.update();
    let overviews = |stage: &Shared| stage.kinds().iter().filter(|k| **k == Kind::Zoom).count();
    // Down while it is closed: nothing.
    h.swipe_begin(4);
    h.swipe_move(4, 0.0, 200.0);
    h.update();
    h.swipe_end(4, false, 0.0, 0.0);
    h.update();
    assert_eq!(overviews(&stage), 0);
    h.swipe_begin(4);
    h.swipe_move(4, 5.0, -150.0);
    h.update();
    h.swipe_end(4, false, 0.0, -800.0);
    // The release is read in this update; the overview opens in the next,
    // which metator asks for.
    let dirty = h.fake.dirty_requests;
    h.update();
    assert!(h.fake.dirty_requests > dirty);
    let log = h.update();
    assert_eq!(overviews(&stage), 4, "backdrop, two tiles and the overlay");
    assert!(
        h.fake
            .log
            .iter()
            .any(|r| matches!(r, Req::Scale(w, s) if w == "w1" && *s < 1.0)),
        "the windows are scaled down: {log:?}"
    );
    // Three fingers across while it is open: no strip moves, focus stays.
    h.swipe_begin(3);
    h.swipe_move(3, 400.0, 0.0);
    let log = h.update();
    assert!(
        !log.iter()
            .any(|r| matches!(r, Req::BeginDirect(g) if g.starts_with("group"))),
        "{log:?}"
    );
    h.swipe_end(3, false, 0.0, 0.0);
    let log = h.update();
    assert!(!log.iter().any(|r| matches!(r, Req::Focus(_))), "{log:?}");
    // Down half way: closed, the windows back at scale 1.
    let from = h.fake.log.len();
    h.swipe_begin(4);
    h.swipe_move(4, 0.0, 150.0);
    h.update();
    h.swipe_end(4, false, 0.0, 0.0);
    h.update();
    let log = h.update();
    assert!(h.fake.log[from..].contains(&Req::Scale(s("w1"), 1.0)), "{log:?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// A window that closes leaves the switcher in the update that says so,
/// not one later.
#[test]
fn a_closed_window_leaves_the_switcher_at_once() {
    let (mut h, stage) = Harness::with_stage();
    for w in ["w1", "w2", "w3"] {
        h.add_window(w);
    }
    h.update();
    for w in ["w1", "w2", "w3"] {
        h.resize(w, 600, 500);
    }
    h.update();
    h.press(0xff09, 8); // Alt+Tab
    h.update();
    assert_eq!(last_value(&stage, "sw.total"), Some(Value::fact("sw.total", 3)));
    h.close("w1");
    h.update();
    assert_eq!(last_value(&stage, "sw.total"), Some(Value::fact("sw.total", 2)));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// `[switcher] windows = "all"`: Alt+Tab lists the windows of every
/// workspace, the one focused last first; by default only the shown
/// workspace's.
#[test]
fn the_switcher_may_list_every_workspace_s_windows() {
    for (all, want) in [(false, vec!["w2 - foot"]), (true, vec!["w2 - foot", "w1 - foot"])] {
        let (mut h, stage) = Harness::with_stage_and(move |o| {
            if all {
                o.config.switcher.windows = victi_config::SwitcherWindows::All;
            }
        });
        h.add_window("w1");
        h.update();
        h.resize("w1", 600, 500);
        h.update();
        h.press(0x32, super::SUPER); // Super+2
        h.update();
        h.add_window("w2");
        h.update();
        h.resize("w2", 600, 500);
        h.update();
        h.press(0xff09, 8); // Alt+Tab
        h.update();
        assert_eq!(
            last_value(&stage, "sw.total"),
            Some(Value::fact("sw.total", want.len() as i64)),
            "all: {all}"
        );
        for (i, name) in want.into_iter().enumerate() {
            let key = format!("sw.{i}.title");
            assert_eq!(
                last_value(&stage, &key),
                Some(Value::text(key.clone(), name)),
                "all: {all}"
            );
        }
        assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    }
}

#[test]
fn with_reduced_motion_the_overview_cuts() {
    let (mut h, _) = Harness::with_stage_and(|o| o.chrome.appearance.reduced_motion = true);
    h.add_window("w1");
    h.update();
    h.resize("w1", 944, 1020);
    h.update();
    let instant = |log: &[Req]| {
        log.iter()
            .any(|r| matches!(r, Req::Other(o) if o.starts_with("node w1 SetMotionInstant") && o.contains("Scale")))
    };
    let spring_back = |log: &[Req]| {
        log.iter()
            .any(|r| matches!(r, Req::Spring(w, bits, _, _) if w == "w1" && bits & 4 != 0))
    };
    h.press(0xff09, 64);
    let log = h.update();
    assert!(instant(&log), "position and scale change at once: {log:?}");
    assert!(
        log.iter()
            .any(|r| matches!(r, Req::Scale(w, s) if w == "w1" && *s < 1.0))
    );
    // The next update gives the spring back.
    let log = h.update();
    assert!(spring_back(&log), "{log:?}");
    // Leaving cuts too.
    h.press(0xff09, 64);
    let log = h.update();
    assert!(instant(&log) && log.contains(&Req::Scale(s("w1"), 1.0)));
}

/// I-T4, after each update: a framed window's node is shown only while its
/// frame has a picture at a real size (not the 1 × 1 a frame starts with),
/// as limen would show them once the update finishes. A node shown before
/// (a new window's, from the update it opens in) leaves the window's first
/// buffer to limen's hold, which ends 300 ms into the update that reports it:
/// limen then showed the window bare until the update finished.
#[derive(Default)]
struct ShownWithFrame {
    /// Whether each window's node is shown (limen shows a node from the
    /// start), and its frame's decoration surface.
    visible: HashMap<String, bool>,
    surfaces: HashMap<String, u32>,
    /// The updates checked.
    updates: usize,
}

impl ShownWithFrame {
    fn update(&mut self, h: &mut Harness, stage: &Shared) -> Vec<Req> {
        let log = h.update();
        self.after(&log, stage);
        log
    }

    fn after(&mut self, log: &[Req], stage: &Shared) {
        self.updates += 1;
        for r in log {
            match r {
                Req::GetNode(w) => {
                    self.visible.entry(w.clone()).or_insert(true);
                }
                Req::Decoration(w, s) => {
                    self.surfaces.insert(w.clone(), *s);
                }
                Req::Show(w) => {
                    self.visible.insert(w.clone(), true);
                }
                Req::Hide(w) => {
                    self.visible.insert(w.clone(), false);
                }
                _ => {}
            }
        }
        for (w, visible) in &self.visible {
            if !visible {
                continue;
            }
            let picture = self
                .surfaces
                .get(w)
                .and_then(|s| stage.last_scene_on(*s))
                .and_then(|scene| stage.presented(scene));
            assert!(
                picture.is_some_and(|(pw, ph)| pw > 1 && ph > 1),
                "update {}: {w} is shown with its frame at {picture:?}: {log:?}",
                self.updates
            );
        }
    }

    fn shown(&self, w: &str) -> bool {
        self.visible.get(w).copied().unwrap_or(false)
    }
}

/// I-T4: a new window is never shown before its frame's first picture,
/// however late that is: kept hidden from the update it opens in, shown in
/// the update its frame's first picture at its size is committed in step
/// with, or in the first update after it was committed late. Frames in
/// time, frames that miss their update, and frames on a renderer slower
/// than the frame wait (given up, committed later).
#[test]
fn a_new_window_is_never_shown_before_its_frames_first_picture() {
    let (mut h, stage) = Harness::with_stage();
    let mut check = ShownWithFrame::default();
    h.update(); // bindings

    // In time: hidden until the update that commits its frame, shown in it.
    h.add_window("w1");
    let log = check.update(&mut h, &stage);
    assert!(
        log.contains(&Req::Hide(s("w1"))),
        "hidden while it has no picture: {log:?}"
    );
    h.resize("w1", 944, 1020);
    let log = check.update(&mut h, &stage);
    let show = index(&log, &Req::Show(s("w1")));
    assert!(index(&log, &Req::SyncNextCommit(s("w1"))) < index(&log, &Req::UpdateFinish));
    assert!(show < index(&log, &Req::UpdateFinish), "{log:?}");
    assert!(check.shown("w1"));

    // Missing its update: hidden until the frame has drawn.
    stage.make_late();
    h.add_window("w2");
    check.update(&mut h, &stage);
    h.resize("w2", 600, 500);
    check.update(&mut h, &stage);
    check.update(&mut h, &stage);
    assert!(!check.shown("w2"));
    stage.finish_late();
    h.settle_stage();
    check.update(&mut h, &stage);
    assert!(check.shown("w2"), "shown once its frame has drawn");

    // Met with a picture of its own, after the first update (limen gave it
    // its first configure itself, metator being late for it): new all the
    // same, not a window taken over.
    stage.make_late();
    h.add_window("w4").dimensions(500, 400, 0);
    check.update(&mut h, &stage);
    check.update(&mut h, &stage);
    assert!(!check.shown("w4"));
    stage.finish_late();
    h.settle_stage();
    check.update(&mut h, &stage);
    assert!(check.shown("w4"), "shown once its frame has drawn");

    // A renderer slower than the frame wait: given up in its update, shown
    // once it has committed.
    stage.make_slow(Duration::from_millis(600));
    h.add_window("w3");
    check.update(&mut h, &stage);
    h.resize("w3", 500, 400);
    let started = std::time::Instant::now();
    check.update(&mut h, &stage);
    assert!(
        started.elapsed() < Duration::from_millis(550),
        "the update did not wait for it"
    );
    assert!(!check.shown("w3"));
    while !check.shown("w3") {
        assert!(started.elapsed() < Duration::from_secs(5), "w3 never shown");
        std::thread::sleep(Duration::from_millis(20));
        h.pump();
        check.update(&mut h, &stage);
    }
    stage.finish_slow();
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// A window taken over from a metator before (it has a picture when this
/// one first meets it) is on screen already: it is not hidden for its new
/// frame.
#[test]
fn a_window_met_with_a_picture_is_not_hidden_for_its_frame() {
    let (mut h, _stage) = Harness::with_stage();
    h.add_window("w1").dimensions(400, 300, 0);
    let log = h.update();
    assert!(!log.contains(&Req::Hide(s("w1"))), "{log:?}");
}

/// A slow renderer (lavapipe under load): a redraw misses its update and
/// the next one catches up without waiting. While that catch-up is still
/// drawing, further sizes are drawn out of step too: one in step would
/// replace it and wait behind it, miss again, and so on for as long as the
/// window changes size, every other update waiting the whole frame wait.
/// Once the catch-up has drawn, redraws are in step again.
#[test]
fn a_frame_catching_up_keeps_out_of_step_until_it_has_drawn() {
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1");
    h.update();
    h.resize("w1", 944, 1020);
    h.update();
    let steps = |stage: &Shared| stage.log.lock().unwrap().in_step.clone();
    assert_eq!(steps(&stage).last(), Some(&true), "in time: in step");

    stage.make_late();
    h.resize("w1", 900, 1000);
    h.update();
    assert_eq!(steps(&stage).last(), Some(&true), "tried in step, missed");
    let before = steps(&stage).len();
    h.update();
    let now = steps(&stage);
    assert_eq!(now.len(), before + 1, "drawn again, catching up: {now:?}");
    assert_eq!(now.last(), Some(&false));
    // The window goes on changing size while the catch-up draws.
    for (i, w) in [880, 860, 840].into_iter().enumerate() {
        h.resize("w1", w, 1000 - 10 * i as i32);
        h.update();
        let now = steps(&stage);
        assert_eq!(now.last(), Some(&false), "size {w}: still catching up: {now:?}");
    }
    // It has drawn: back in step.
    stage.finish_late();
    h.update();
    h.resize("w1", 820, 960);
    h.update();
    assert_eq!(steps(&stage).last(), Some(&true));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn a_frame_whose_scene_stops_is_started_again() {
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1");
    let log = h.update();
    let first = decoration_surface(&log, "w1");
    h.resize("w1", 944, 1020);
    h.update();
    let scene = stage.scene_on(first);

    // Its render fails: a new frame in the next update, drawn in step; the
    // old decoration keeps its last picture until then and goes with it.
    stage.send(scene, StageEvent::Lost("render failed".into()));
    h.settle_stage();
    let log = h.update();
    assert!(stage.log.lock().unwrap().stopped.contains(&scene));
    let second = log
        .iter()
        .find_map(|r| match r {
            Req::Decoration(w, surface) if w == "w1" => Some(*surface),
            _ => None,
        })
        .expect("a new decoration");
    assert_ne!(second, first);
    // Its last commit, the one in step (its first came with its start).
    let commit = log.iter().rposition(|r| *r == Req::SurfaceCommit(second)).unwrap();
    assert!(index(&log, &Req::SyncNextCommit(s("w1"))) < commit);
    assert!(
        index(&log, &Req::SurfaceDestroyed(first)) > commit,
        "the old one went after: {log:?}"
    );
    assert_eq!(stage.kinds(), [Kind::Frame, Kind::Frame]);

    // It fails again at once: the next start waits a moment, then comes.
    let scene = stage.scene_on(second);
    stage.send(scene, StageEvent::Lost("render failed".into()));
    h.settle_stage();
    let log = h.update();
    assert!(
        !log.iter().any(|r| matches!(r, Req::Decoration(..))),
        "not at once: {log:?}"
    );
    h.settle_stage(); // the pause's wake-up
    let log = h.update();
    assert!(
        log.iter().any(|r| matches!(r, Req::Decoration(w, _) if w == "w1")),
        "{log:?}"
    );
    assert_eq!(stage.kinds().len(), 3);
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// The overview's shell surfaces as made: the backdrop, a tile per
/// workspace, the overlay.
fn overview_shells(log: &[Req]) -> Vec<u32> {
    log.iter()
        .filter_map(|r| match r {
            Req::ShellSurface(n, _) => Some(*n),
            _ => None,
        })
        .collect()
}

#[test]
fn the_overviews_backdrop_is_started_again() {
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1");
    h.update();
    h.resize("w1", 944, 1020);
    h.update();
    h.press(0xff09, 64); // Super+Tab
    let log = h.update();
    let shells = overview_shells(&log);
    assert_eq!(shells.len(), 4, "backdrop, two tiles, overlay: {log:?}");
    let backdrop = {
        let l = stage.log.lock().unwrap();
        l.started
            .iter()
            .filter(|(k, _, _)| *k == Kind::Zoom)
            .map(|(_, id, _)| *id)
            .next()
            .unwrap()
    };
    stage.send(backdrop, StageEvent::Lost("Surface::configure failed".into()));
    h.settle_stage();
    let log = h.update();
    let again = overview_shells(&log);
    assert_eq!(again.len(), 1, "only the backdrop is made again: {log:?}");
    assert!(
        h.fake.log.contains(&Req::ShellDestroyed(shells[0])),
        "the stopped one went"
    );
    // Below the windows, and below the tiles: placed at the bottom last.
    let bottom: Vec<&Req> = log.iter().filter(|r| matches!(r, Req::PlaceBottom(_))).collect();
    assert_eq!(
        bottom.last(),
        Some(&&Req::PlaceBottom(format!("shell {}", again[0]))),
        "{log:?}"
    );
    for n in &shells[1..] {
        assert!(!h.fake.log.contains(&Req::ShellDestroyed(*n)), "the others stay");
    }
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// The bar stays over the zoomed-out workspaces, usable; the notifications
/// too. Over a fullscreen window, which hides the bar, the overview shows
/// it (the window is a tile like the others), and leaving hides it again.
#[test]
fn the_overview_keeps_the_bar_and_the_notifications() {
    let (mut h, _) = Harness::with_stage_bare(|_| {});
    let output = h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_seat();
    h.add_layer("bar", &output, Layer::Top);
    h.add_layer("notifications", &output, Layer::Overlay);
    h.add_window("w1");
    h.update();
    h.resize("w1", 944, 1020);
    h.update();
    h.press(0xff09, 64); // Super+Tab
    let log = h.update();
    assert!(!log.contains(&Req::LayerHide(s("bar"))), "{log:?}");
    assert!(!log.contains(&Req::LayerHide(s("notifications"))));
    h.press(0xff09, 64);
    let log = h.update();
    assert!(!log.contains(&Req::LayerHide(s("bar"))), "{log:?}");

    // Over a fullscreen window: hidden, shown in the overview, hidden again.
    h.window("w1").fullscreen_requested(None);
    let log = h.update();
    assert!(log.contains(&Req::LayerHide(s("bar"))));
    h.press(0xff09, 64);
    let log = h.update();
    assert!(log.contains(&Req::LayerShow(s("bar"))), "{log:?}");
    h.press(0xff09, 64);
    let log = h.update();
    assert!(log.contains(&Req::LayerHide(s("bar"))), "hidden as it was: {log:?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn a_tiled_window_of_another_size_than_its_slot() {
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1");
    let log = h.update();
    let slot = super::position(&log, "w1").unwrap();
    let proposed = propose(&log, "w1").unwrap();
    // Smaller (a dialog that keeps its size): centred, the frame round it.
    h.resize("w1", 322, 226);
    let log = h.update();
    let at = (slot.0 + (proposed.0 - 322) / 2, slot.1 + (proposed.1 - 226) / 2);
    assert_eq!(super::position(&log, "w1"), Some(at), "{log:?}");
    let scene = stage.scene_on(decoration_surface(&h.fake.log, "w1"));
    assert_eq!(
        stage.log.lock().unwrap().resized.last(),
        Some(&(scene, (322 + 20, 226 + 20)))
    );
    assert_eq!(propose(&log, "w1"), None, "still proposed its slot");

    // Larger: at the slot's corner, clipped to it, the frame round what shows.
    h.resize("w1", proposed.0 + 200, proposed.1);
    let log = h.update();
    assert_eq!(super::position(&log, "w1"), Some(slot));
    assert!(
        log.contains(&Req::Clip(s("w1"), proposed.0, proposed.1, [10.0; 4])),
        "{log:?}"
    );
    assert_eq!(
        stage.log.lock().unwrap().resized.last(),
        Some(&(scene, ((proposed.0 + 20) as u32, (proposed.1 + 20) as u32)))
    );
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// The last value a scene got for a name.
fn last_value(stage: &Shared, name: &str) -> Option<Value> {
    stage
        .log
        .lock()
        .unwrap()
        .values
        .iter()
        .rev()
        .find(|(_, v)| v.name() == name)
        .map(|(_, v)| v.clone())
}

#[test]
fn the_switcher_shows_each_windows_icon() {
    use std::io::Write;
    use std::os::fd::AsFd;
    let (mut h, stage) = Harness::with_stage();
    // w1 gives pictures of its own (2 x 2 px, opaque red), w2 an icon name,
    // w3 nothing it could be known by: its letter.
    let w1 = h.add_window("w1");
    let path = std::env::temp_dir().join(format!("metator-icon-{}", std::process::id()));
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(&[0, 0, 0xff, 0xff].repeat(4)).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    w1.icon(None);
    w1.icon_image(file.as_fd(), 2, 1);
    // An icon it names is shown if it can be found (here a file, as
    // names are looked for in the icon themes of the machine).
    let named = std::env::temp_dir().join(format!("metator-named-{}.svg", std::process::id()));
    std::fs::write(&named, "<svg/>").unwrap();
    h.add_window("w2").icon(Some(named.display().to_string()));
    let w3 = h.add_window("w3");
    w3.app_id(Some("org.example.zzzunknown".into()));
    w3.icon(Some("org.example.zzzunknown".into()));
    h.update();
    for w in ["w1", "w2", "w3"] {
        h.resize(w, 600, 500);
    }
    h.update();
    h.press(0xff09, 8); // Alt+Tab
    h.update();
    let _ = std::fs::remove_file(&path);
    let row_of = |name: &str| {
        (0..3)
            .find(|i| last_value(&stage, &format!("sw.{i}.title")) == Some(Value::text(format!("sw.{i}.title"), name)))
    };
    let icon_of = |name: &str| match row_of(name).and_then(|i| last_value(&stage, &format!("sw.{i}.icon"))) {
        Some(Value::Text(_, t)) => t,
        other => panic!("{name}: {other:?}"),
    };
    assert_eq!(icon_of("w2 - foot"), named.display().to_string());
    assert_eq!(icon_of("w3 - foot"), "", "a name nothing has: the letter");
    let _ = std::fs::remove_file(&named);
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("no XDG_RUNTIME_DIR: the pictures of an icon are not written");
        return;
    }
    let picture = icon_of("w1 - foot");
    assert!(
        picture.starts_with('/') && picture.contains("metator-icons/w1.png?"),
        "{picture}"
    );
    let file = picture.split('?').next().unwrap().to_owned();
    assert_eq!(&std::fs::read(&file).unwrap()[1..4], b"PNG", "written as a PNG");
    let letters: Vec<Value> = (0..3)
        .filter_map(|i| last_value(&stage, &format!("sw.{i}.letter")))
        .collect();
    assert!(
        letters
            .iter()
            .any(|v| *v == Value::Text(v.name().to_owned(), "Z".into())),
        "{letters:?}"
    );
    // Closed: its picture's file goes.
    h.close("w1");
    h.update();
    assert!(!std::path::Path::new(&file).exists());
}

#[test]
fn a_bell_flashes_the_frame_and_asks_for_attention() {
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1");
    h.add_window("w2");
    let log = h.update();
    let surface = decoration_surface(&log, "w1");
    h.resize("w1", 600, 500);
    h.resize("w2", 600, 500);
    h.update();
    let scene = stage.scene_on(surface);
    // w1 rings while w2 has focus.
    h.between_updates();
    let w1 = h.window("w1");
    h.manager().bell(Some(&w1));
    let log = h.update();
    assert!(
        stage.log.lock().unwrap().emitted.contains(&(scene, "bell".into())),
        "the frame flashes"
    );
    assert!(
        stage
            .log
            .lock()
            .unwrap()
            .values
            .contains(&(scene, Value::fact("frame.urgent", true))),
        "and stays marked until it has focus: {log:?}"
    );
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn a_modal_dialog_takes_the_focus_its_parent_is_given() {
    let (mut h, _) = Harness::with_stage();
    h.add_window("w1");
    h.update();
    let d = h.add_window("d");
    let w1 = h.window("w1");
    d.parent(Some(&w1));
    d.modal(1);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("d"))), "{log:?}");
    // The parent clicked: the dialog keeps the focus.
    h.between_updates();
    h.seat().window_interaction(&w1);
    let log = h.update();
    assert!(!log.contains(&Req::Focus(s("w1"))), "{log:?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn a_tabbed_column_s_frame_names_its_tabs_and_a_click_on_one_shows_it() {
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1").dimensions(944, 1020, 0);
    h.add_window("w2").dimensions(944, 1020, 0);
    let log = h.update();
    let surface = decoration_surface(&log, "w2");
    let scene = stage.scene_on(surface);
    let tabs_of = |stage: &Shared| {
        let log = stage.log.lock().unwrap();
        let last = |name: &str| {
            log.values
                .iter()
                .rev()
                .find(|(id, v)| *id == scene && v.name() == name)
                .map(|(_, v)| v.clone())
        };
        (
            last("frame.tabs"),
            last("frame.tab_sel"),
            last("frame.tab.0"),
            last("frame.look"),
        )
    };
    assert_eq!(tabs_of(&stage).0, Some(Value::fact("frame.tabs", 0)));

    // Super+[ then Super+W: one tabbed column. w1 is hidden; w2's frame has
    // a title bar naming both, the window shrinks by it.
    h.press(super::KEY_BRACKETLEFT, super::SUPER);
    h.press(0x77, super::SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Hide(s("w1"))), "{log:?}");
    let (tabs, sel, first, look) = tabs_of(&stage);
    assert_eq!(tabs, Some(Value::fact("frame.tabs", 2)));
    assert_eq!(sel, Some(Value::fact("frame.tab_sel", 1)));
    assert_eq!(first, Some(Value::text("frame.tab.0", "w1 - foot")));
    assert_eq!(look, Some(Value::fact("frame.look", "full")));
    assert_eq!(propose(&log, "w2"), Some((944, 990)), "less the title bar: {log:?}");

    // A press on the first tab: w1 is shown and focused, w2 hidden.
    stage.send(scene, StageEvent::Emitted("wm_tab".into(), Some(0.0)));
    h.settle_stage();
    let log = h.update();
    assert!(
        log.contains(&Req::Show(s("w1"))) && log.contains(&Req::Hide(s("w2"))),
        "{log:?}"
    );
    assert!(log.contains(&Req::Focus(s("w1"))));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

#[test]
fn the_shell_sees_where_a_framed_window_and_its_content_are() {
    let path = super::features::socket_path("framed");
    let socket = path.clone();
    let (mut h, _stage) = Harness::with_stage_and(move |o| o.ipc_socket = Some(socket));
    h.add_window("w1");
    h.update();
    // It takes the size it is proposed: the slot less the border.
    h.resize("w1", 944, 1020);
    h.update();
    let mut ipc = super::features::Ipc::connect(&path);
    let state = ipc.request("state")["state"].clone();
    let w1 = &state["windows"][0];
    // The column's slot is the outer box; the 2 px border is the frame's.
    assert_eq!(w1["rect"], serde_json::json!([8, 48, 948, 1024]), "{w1}");
    assert_eq!(w1["content"], serde_json::json!([10, 50, 944, 1020]));
    assert_eq!(w1["visible"], true);
    assert_eq!(h.finish(), metator::Exit::Finished);
}

/// The shell surface of a switcher or overview's overlay made in `log`
/// (the last one): its number and its `wl_surface`.
fn last_shell(log: &[Req]) -> (u32, u32) {
    log.iter()
        .rev()
        .find_map(|r| match r {
            Req::ShellSurface(n, surface) => Some((*n, *surface)),
            _ => None,
        })
        .expect("a shell surface")
}

/// Waits past one of the switcher's or the overview's bounds and lets
/// metator ask for the update that looks again.
fn wait_past(h: &mut Harness, bound: Duration) {
    std::thread::sleep(bound + Duration::from_millis(100));
    h.settle_stage();
}

/// Found in a soak run: a switcher whose scene never draws is not given
/// the keyboard, and goes once it has had its time; the focused window
/// keeps the keyboard all along.
#[test]
fn a_switcher_that_does_not_draw_is_not_left_open() {
    use metator::chrome::hold::KeyHold;
    let (mut h, stage) = Harness::with_stage();
    for w in ["w1", "w2"] {
        h.add_window(w);
    }
    h.update();
    for w in ["w1", "w2"] {
        h.resize(w, 600, 500);
    }
    h.update();
    stage.make_blank();
    h.press(0xff09, 8); // Alt+Tab
    let log = h.update();
    let (shell, _) = last_shell(&log);
    assert!(!log.iter().any(|r| matches!(r, Req::FocusShell(_))), "{log:?}");
    wait_past(&mut h, KeyHold::FIRST_FRAME);
    let log = h.update();
    assert!(log.contains(&Req::ShellDestroyed(shell)), "{log:?}");
    assert!(!log.iter().any(|r| matches!(r, Req::FocusShell(_))), "{log:?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// An overview whose overlay never draws (a rotated fractional output
/// on lavapipe) does not take the keyboard and leaves after its bound: the
/// windows come back and its surfaces go.
#[test]
fn an_overview_that_does_not_draw_leaves() {
    use metator::chrome::hold::KeyHold;
    let (mut h, stage) = Harness::with_stage();
    h.add_window("w1");
    h.update();
    h.resize("w1", 944, 1020);
    h.update();
    stage.make_blank();
    h.press(0xff09, 64); // Super+Tab
    let log = h.update();
    let shells: Vec<u32> = log
        .iter()
        .filter_map(|r| match r {
            Req::ShellSurface(n, _) => Some(*n),
            _ => None,
        })
        .collect();
    assert_eq!(shells.len(), 4, "{log:?}");
    assert!(!log.iter().any(|r| matches!(r, Req::FocusShell(_))), "{log:?}");
    wait_past(&mut h, KeyHold::FIRST_FRAME);
    let log = h.update();
    let log2 = h.update();
    let both: Vec<Req> = log.into_iter().chain(log2).collect();
    assert!(both.contains(&Req::Scale(s("w1"), 1.0)), "{both:?}");
    assert!(
        h.fake.log.contains(&Req::ShellDestroyed(shells[3])),
        "the overlay went: {both:?}"
    );
    wait_zoom_gone(&mut h, &shells);
    assert!(!h.fake.log.iter().any(|r| matches!(r, Req::FocusShell(_))), "{both:?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// Found in a soak run: an Escape typed after the overview was asked for and
/// before its overlay held the keyboard (it had not drawn yet, so the
/// focused window kept the keyboard) reached the window and left the
/// overview open. metator's own Escape binding takes it while the overlay
/// waits for the keyboard, and lets it go again.
#[test]
fn an_escape_before_the_overview_holds_the_keyboard_closes_it() {
    const ESCAPE: u32 = 0xff1b;
    let (mut h, stage) = Harness::with_stage_keyboard();
    h.add_window("w1");
    h.update();
    h.resize("w1", 944, 1020);
    h.update();
    assert!(h.fake.binding(ESCAPE, 0).is_none(), "Escape is the windows' at first");
    // The overlay does not draw: it waits for the keyboard.
    stage.make_blank();
    h.press(0xff09, 64); // Super+Tab
    let log = h.update();
    let shells: Vec<u32> = log
        .iter()
        .filter_map(|r| match r {
            Req::ShellSurface(n, _) => Some(*n),
            _ => None,
        })
        .collect();
    assert_eq!(shells.len(), 4, "{log:?}");
    assert!(!log.iter().any(|r| matches!(r, Req::FocusShell(_))), "{log:?}");
    assert!(
        h.fake.binding(ESCAPE, 0).is_some(),
        "Escape is metator's while the overview waits for the keyboard"
    );
    h.press(ESCAPE, 0);
    let log = h.update();
    let log2 = h.update();
    let both: Vec<Req> = log.into_iter().chain(log2).collect();
    assert!(
        h.fake.log.contains(&Req::ShellDestroyed(shells[3])),
        "the overview left: {both:?}"
    );
    assert!(both.contains(&Req::Scale(s("w1"), 1.0)), "{both:?}");
    wait_zoom_gone(&mut h, &shells);
    assert!(h.fake.binding(ESCAPE, 0).is_none(), "Escape is the windows' again");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// A switcher given the keyboard that the keyboard never reaches closes
/// within its bound, and the focused window gets the keyboard back.
#[test]
fn a_switcher_without_the_keyboard_closes() {
    use metator::chrome::hold::KeyHold;
    let (mut h, _) = Harness::with_stage_keyboard();
    for w in ["w1", "w2"] {
        h.add_window(w);
    }
    h.update();
    for w in ["w1", "w2"] {
        h.resize(w, 600, 500);
    }
    h.update();
    h.press(0xff09, 8);
    let log = h.update();
    let (shell, _) = last_shell(&log);
    assert!(log.contains(&Req::FocusShell(shell)), "{log:?}");
    wait_past(&mut h, KeyHold::ENTER);
    let log = h.update();
    assert!(log.contains(&Req::ShellDestroyed(shell)), "{log:?}");
    let log2 = h.update();
    assert!(
        log.iter().chain(&log2).any(|r| matches!(r, Req::Focus(_))),
        "the window gets the keyboard back: {log:?} {log2:?}"
    );
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// Closing does not wait for the key release: Alt let go before the
/// switcher had the keyboard is read from the modifiers that come with
/// the keyboard's `enter`, and the switch happens.
#[test]
fn a_switcher_that_gets_the_keyboard_after_alt_was_let_go_switches() {
    let (mut h, _) = Harness::with_stage_keyboard();
    for w in ["w1", "w2"] {
        h.add_window(w);
    }
    h.update();
    for w in ["w1", "w2"] {
        h.resize(w, 600, 500);
    }
    h.update();
    h.press(0xff09, 8);
    let log = h.update();
    let (shell, surface) = last_shell(&log);
    assert!(log.contains(&Req::FocusShell(shell)), "{log:?}");
    // Alt is up already.
    h.fake.keyboard_enter(surface, 0);
    h.settle_stage();
    let log = h.update();
    assert!(log.contains(&Req::ShellDestroyed(shell)), "{log:?}");
    let log2 = h.update();
    assert!(
        log.iter().chain(&log2).any(|r| *r == Req::Focus(s("w1"))),
        "the window before the focused one: {log:?} {log2:?}"
    );
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// The switcher and the overview stay while they hold the keyboard, and
/// go when it leaves them; a leave of a surface that closed already does
/// not close the one open now.
#[test]
fn the_switcher_and_the_overview_go_when_the_keyboard_leaves_them() {
    use metator::chrome::hold::KeyHold;
    let (mut h, _) = Harness::with_stage_keyboard();
    for w in ["w1", "w2"] {
        h.add_window(w);
    }
    h.update();
    for w in ["w1", "w2"] {
        h.resize(w, 600, 500);
    }
    h.update();
    h.press(0xff09, 8);
    let log = h.update();
    let (shell, surface) = last_shell(&log);
    h.fake.keyboard_enter(surface, 8); // Alt still held
    std::thread::sleep(KeyHold::ENTER + Duration::from_millis(100));
    let log = h.update();
    assert!(
        !log.contains(&Req::ShellDestroyed(shell)),
        "it holds the keyboard: {log:?}"
    );
    h.fake.keyboard_leave(surface);
    h.settle_stage();
    let log = h.update();
    assert!(log.contains(&Req::ShellDestroyed(shell)), "{log:?}");

    // The overview: open, holding the keyboard, then it leaves.
    h.press(0xff09, 64);
    let log = h.update();
    let (overlay, over_surface) = last_shell(&log);
    assert!(log.contains(&Req::FocusShell(overlay)), "{log:?}");
    // The switcher's old surface's leave, late: nothing happens.
    h.fake.keyboard_leave(surface);
    h.fake.keyboard_enter(over_surface, 64);
    std::thread::sleep(KeyHold::ENTER + Duration::from_millis(100));
    let log = h.update();
    assert!(!log.contains(&Req::ShellDestroyed(overlay)), "{log:?}");
    h.fake.keyboard_leave(over_surface);
    h.settle_stage();
    let log = h.update();
    let log2 = h.update();
    assert!(h.fake.log.contains(&Req::ShellDestroyed(overlay)), "{log:?} {log2:?}");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// Found in a soak run: a switcher holding the keyboard whose scene stops
/// gives the keyboard back to the focused window at once. Before, metator
/// forgot it had given the keyboard away and counted the window's focus
/// as sent: limen's keyboard stayed on the surface that went until the
/// focus changed.
#[test]
fn a_switcher_whose_scene_stops_gives_the_keyboard_back() {
    let (mut h, stage) = Harness::with_stage_keyboard();
    for w in ["w1", "w2"] {
        h.add_window(w);
    }
    h.update();
    for w in ["w1", "w2"] {
        h.resize(w, 600, 500);
    }
    h.update();
    h.press(0xff09, 8);
    let log = h.update();
    let (shell, surface) = last_shell(&log);
    assert!(log.contains(&Req::FocusShell(shell)), "{log:?}");
    h.fake.keyboard_enter(surface, 8); // Alt still held
    h.settle_stage();
    h.update();
    let scene = stage.scene_on(surface);
    stage.send(scene, StageEvent::Lost("render failed".into()));
    h.settle_stage();
    let log = h.update();
    let log2 = h.update();
    assert!(
        log.iter().chain(&log2).any(|r| matches!(r, Req::Focus(_))),
        "the window gets the keyboard back: {log:?} {log2:?}"
    );
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// Every window commits the size it was last proposed, if it has not yet.
fn answer_proposals(h: &mut Harness, log: &[Req], names: &[String], sizes: &mut HashMap<String, (i32, i32)>) -> bool {
    let mut answered = false;
    for n in names {
        if let Some(size) = propose(log, n)
            && sizes.get(n) != Some(&size)
        {
            h.resize(n, size.0, size.1);
            sizes.insert(n.clone(), size);
            answered = true;
        }
    }
    answered
}

/// Runs updates until metator asks for none and no window has a new size to
/// commit; the longest any of them took.
fn updates_until_quiet(h: &mut Harness, names: &[String], sizes: &mut HashMap<String, (i32, i32)>) -> Duration {
    let mut longest = Duration::ZERO;
    for _ in 0..60 {
        let dirty = h.fake.dirty_requests;
        let started = std::time::Instant::now();
        let log = h.update();
        longest = longest.max(started.elapsed());
        let answered = answer_proposals(h, &log, names, sizes);
        // What the stage's threads sent meanwhile (a late frame's commit, a
        // wake-up for the next update).
        std::thread::sleep(Duration::from_millis(20));
        h.pump();
        if !answered && h.fake.dirty_requests == dirty {
            return longest;
        }
    }
    panic!("metator kept asking for updates");
}

/// Found in a soak run: limen ended metator for an update not finished in
/// 10 s after a theme change, on a renderer seconds behind. A theme that
/// makes every title bar taller redraws every frame at a new size; on a
/// renderer that finishes one frame at a time, 150 ms each, waiting for 50
/// frames one after another inside the update took 7.5 s. Now no update
/// waits longer than the frame wait (250 ms) and what is owed for it (the
/// commits of frames whose closure ran in time, waited for together); the
/// frames are restyled a few per update, and the ones still painting when
/// the update gives up commit later, out of step, with nothing owed (no
/// `sync_next_commit` without its commit: the fake ends the connection for
/// that). The same through a rescale of the output and a change of mode.
#[test]
fn no_update_waits_for_a_slow_renderer() {
    use victi_config::{Color, ConfigEvent, SharedConfig};
    const WINDOWS: usize = 50;
    const PAINT: Duration = Duration::from_millis(150);
    /// The frame wait and some room for a loaded machine.
    const LONGEST: Duration = Duration::from_millis(1500);
    let (themes, theme_events) = std::sync::mpsc::channel();
    let (mut h, stage) = Harness::with_stage_bare(move |o| o.chrome.appearance_events = Some(theme_events));
    let output = h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_seat();
    h.update(); // bindings
    h.press(super::KEY_SPACE, super::SUPER); // tiling
    h.update();
    h.press(super::KEY_SPACE, super::SUPER); // stacking: title bars, which follow the font size
    h.update();
    let names: Vec<String> = (0..WINDOWS).map(|i| format!("w{i}")).collect();
    for n in &names {
        h.add_window(n);
    }
    let mut sizes = HashMap::new();
    let log = h.update();
    for n in &names {
        h.resize(n, 400, 300);
        sizes.insert(n.clone(), (400, 300));
    }
    answer_proposals(&mut h, &log, &names, &mut sizes);
    updates_until_quiet(&mut h, &names, &mut sizes);
    let frames: Vec<SceneId> = {
        let log = stage.log.lock().unwrap();
        log.started
            .iter()
            .filter(|(k, _, _)| *k == Kind::Frame)
            .map(|(_, id, _)| *id)
            .collect()
    };
    assert_eq!(frames.len(), WINDOWS);

    stage.make_slow(PAINT);
    let mut theme = SharedConfig::default();
    theme.appearance.font_size = 16.0;
    theme.appearance.accent = Color::rgb(0x68, 0x1d, 0xe8);
    themes.send(ConfigEvent::Updated(theme)).unwrap();
    h.settle_stage();
    let values_before = stage.log.lock().unwrap().values.len();
    let started = std::time::Instant::now();
    let log = h.update();
    let first = started.elapsed();
    let restyled: std::collections::BTreeSet<SceneId> = stage.log.lock().unwrap().values[values_before..]
        .iter()
        .filter(|(_, v)| *v == Value::fact("font_size", "16"))
        .map(|(id, _)| *id)
        .collect();
    eprintln!("the theme's update took {} ms", first.as_millis());
    assert!(
        !restyled.is_empty() && restyled.len() <= 8,
        "a few frames restyled in the theme's update (`chrome::RESTYLES_PER_UPDATE`), not all: {}",
        restyled.len()
    );
    answer_proposals(&mut h, &log, &names, &mut sizes);
    let theme_longest = updates_until_quiet(&mut h, &names, &mut sizes).max(first);

    output.scale(180);
    let scale_longest = updates_until_quiet(&mut h, &names, &mut sizes);

    h.press(super::KEY_SPACE, super::SUPER); // scrolling
    let mode_longest = updates_until_quiet(&mut h, &names, &mut sizes);
    h.press(super::KEY_SPACE, super::SUPER); // tiling
    let tiling_longest = updates_until_quiet(&mut h, &names, &mut sizes);
    h.press(super::KEY_SPACE, super::SUPER); // stacking
    let back_longest = updates_until_quiet(&mut h, &names, &mut sizes);

    // Every redraw painted: the ones given up committed out of step, and
    // their frames catch up.
    stage.finish_slow();
    h.pump();
    updates_until_quiet(&mut h, &names, &mut sizes);
    eprintln!(
        "{WINDOWS} frames, {} ms a paint: longest update {} ms (theme), {} ms (scale), {} ms (scrolling), {} ms (tiling), {} ms (stacking)",
        PAINT.as_millis(),
        theme_longest.as_millis(),
        scale_longest.as_millis(),
        mode_longest.as_millis(),
        tiling_longest.as_millis(),
        back_longest.as_millis()
    );
    for (what, took) in [
        ("theme", theme_longest),
        ("scale", scale_longest),
        ("scrolling", mode_longest),
        ("tiling", tiling_longest),
        ("stacking", back_longest),
    ] {
        assert!(took < LONGEST, "an update after the {what} change took {took:?}");
    }
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
    // The theme reached every frame.
    let log = stage.log.lock().unwrap();
    for id in &frames {
        assert!(
            log.values.contains(&(*id, Value::fact("font_size", "16"))),
            "frame {id:?} never restyled"
        );
    }
}

/// Found in a soak run: another thread of metator's reads its connection
/// (scaena's reader) and puts `update_start` in the main queue while the main
/// loop has handled its queue and not yet prepared its own read (here a pause
/// there, as a thread preempted on a loaded machine has): the loop then
/// waited on the connection, where nothing more came (limen waits for the
/// update to finish), until limen ended metator 10 s later. Now the queue
/// rings the loop's bell: every update starts at once.
#[test]
fn an_update_start_another_thread_read_is_handled_at_once() {
    let mut h = Harness::new();
    h.handle.create_global::<Fake, WlCompositor, ()>(6, ());
    h.globals += 1;
    let shared = Shared::default();
    shared.reads.store(true, std::sync::atomic::Ordering::SeqCst);
    h.connect_stage(shared, |o| o.loop_pause = Some(Duration::from_millis(30)));
    desktop(&mut h);
    h.add_window("w1");
    for i in 0..20 {
        let started = std::time::Instant::now();
        h.update();
        let took = started.elapsed();
        assert!(took < Duration::from_secs(2), "update {i} took {took:?}");
        h.resize("w1", 400 + i, 300);
    }
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

fn last_clip(log: &[Req], name: &str) -> Option<[f64; 4]> {
    log.iter().rev().find_map(|r| match r {
        Req::Clip(w, _, _, radii) if w == name => Some(*radii),
        _ => None,
    })
}

/// A look's frame tokens reach the frames: drawn in its style from the
/// start, in another one as soon as victi.toml names another look (every
/// frame starts again on the scenes in the new style), and VictiDE's own
/// (no style) gives the frames they always had.
#[test]
fn the_frames_wear_the_look_s_style_and_change_with_it() {
    use victi_config::{ConfigEvent, SharedConfig};
    const SQUARE: &str = "org.example.square";
    fn square() -> metator::chrome::look::Style {
        let mut s = metator::chrome::look::Style::default();
        for (k, v) in [
            ("frame_radius_top", 4),
            ("frame_radius_bottom", 0),
            ("frame_title_height", 40),
        ] {
            s.tokens.insert(k.to_owned(), toml::Value::Integer(v));
        }
        s
    }
    let (themes, theme_events) = std::sync::mpsc::channel();
    let (mut h, stage) = Harness::with_stage_and(move |o| {
        o.chrome.appearance_events = Some(theme_events);
        o.chrome.look = SQUARE.to_owned();
        o.chrome.style_of = Some(Box::new(|id: &str| (id == SQUARE).then(square)));
    });
    assert_eq!(
        stage.log.lock().unwrap().restyled.len(),
        1,
        "in the look's style from the start"
    );
    h.update(); // bindings
    h.add_window("w1");
    let log = h.update();
    let surface = decoration_surface(&log, "w1");
    let first = stage.scene_on(surface);
    let (w, h_) = propose(&log, "w1").unwrap();
    h.resize("w1", w, h_);
    let log = h.update();
    // Tiled: the 2 px border, its corners 4 px at the top and square below,
    // the window's clip concentric.
    assert_eq!(last_clip(&log, "w1"), Some([2.0, 2.0, 0.0, 0.0]), "{log:?}");
    let values = |scene: SceneId| -> Vec<Value> {
        stage
            .log
            .lock()
            .unwrap()
            .values
            .iter()
            .filter(|(s, _)| *s == scene)
            .map(|(_, v)| v.clone())
            .collect()
    };
    let told = values(first);
    assert!(told.contains(&Value::fact("frame.radius", 4.0)), "{told:?}");
    assert!(told.contains(&Value::fact("frame.radius_b", 0.0)), "{told:?}");

    // victi.toml names VictiDE's look: no style, the scenes as installed.
    let mut shared = SharedConfig::default();
    shared.look.id = "victi".into();
    themes.send(ConfigEvent::Updated(shared.clone())).unwrap();
    h.settle_stage();
    let log = h.update();
    assert_eq!(stage.log.lock().unwrap().restyled.last(), Some(&None));
    assert!(
        stage.log.lock().unwrap().stopped.contains(&first),
        "the frame starts again"
    );
    let second = stage.scene_on(decoration_surface(&log, "w1"));
    assert_ne!(second, first);
    let (w, h_) = propose(&log, "w1").unwrap_or((w, h_));
    h.resize("w1", w, h_);
    // The clip in VictiDE's style: with the frame's new start, or once the
    // window has taken its new size.
    let log = [log, h.update()].concat();
    assert_eq!(last_clip(&log, "w1"), Some([10.0; 4]), "VictiDE's frames: {log:?}");
    let told = values(second);
    assert!(told.contains(&Value::fact("frame.radius", 12.0)), "{told:?}");
    assert!(told.contains(&Value::fact("frame.radius_b", 12.0)), "{told:?}");
    // The same look again: nothing starts again (nor asks for an update).
    themes.send(ConfigEvent::Updated(shared)).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    h.update();
    assert_eq!(stage.log.lock().unwrap().restyled.len(), 2);
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}
