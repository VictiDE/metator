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

use std::collections::HashMap;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::PathBuf;
use std::time::Duration;

use pleamar::embed::{self, Event, Events, Host, Instance, InstanceId, Options, Scene, Sheet};
use wayland_client::Connection;

use super::stage::{BeforeCommit, Committed, Kind, Mods, Pointer, SceneId, Stage, StageEvent, Ticket, Value, View};

struct Running {
    instance: Instance,
    sheets: Vec<Sheet>,
}

/// scaena on metator's connection.
pub struct ScaenaStage {
    host: Host,
    events: Events,
    root: PathBuf,
    scenes: HashMap<Kind, Scene>,
    running: HashMap<SceneId, Running>,
    by_instance: HashMap<InstanceId, SceneId>,
    next: u64,
    /// Kinds whose next instance is broken on purpose (`METATOR_TEST_BREAK`).
    to_break: Vec<Kind>,
}

/// `METATOR_TEST_BREAK=overview,frame,...`: for tests of `chrome/revive.rs`
/// only. The first instance of each kind named is broken right after it
/// starts: it is asked for a size no card draws (40000 × 1), its render
/// fails as it would by itself (scaena reports `Event::Failed`), and
/// metator has to start that part again. Each kind is broken once. Only
/// for what draws through a swapchain: a scene that paints into dmabufs of
/// its own (a frame on a GPU limen imports from) would hand limen a buffer
/// it cannot import, a protocol error that ends the connection.
pub const TEST_BREAK_VAR: &str = "METATOR_TEST_BREAK";

fn kinds_to_break() -> Vec<Kind> {
    let Ok(list) = std::env::var(TEST_BREAK_VAR) else {
        return Vec::new();
    };
    let all = [Kind::Frame, Kind::Menu, Kind::Switcher, Kind::Overview, Kind::Hint];
    let kinds: Vec<Kind> = list
        .split(',')
        .filter_map(|n| all.iter().copied().find(|k| k.name() == n.trim()))
        .collect();
    if !kinds.is_empty() {
        tracing::warn!("{TEST_BREAK_VAR}: the first scene of each of {list} is broken on purpose");
    }
    kinds
}

impl ScaenaStage {
    /// scaena's side of the connection; the scenes are read from `root`
    /// (victi-shell) when first needed.
    pub fn new(conn: &Connection, root: PathBuf) -> Result<ScaenaStage, String> {
        let host = Host::new(conn).map_err(|e| format!("scaena: {e}"))?;
        let events = Events::new().map_err(|e| format!("scaena: {e}"))?;
        tracing::info!(
            "scaena: glass from limen {}, fractional scales {}",
            host.draws_glass(),
            host.fractional_scales()
        );
        Ok(ScaenaStage {
            host,
            events,
            root,
            scenes: HashMap::new(),
            running: HashMap::new(),
            by_instance: HashMap::new(),
            next: 0,
            to_break: kinds_to_break(),
        })
    }

    fn scene(&mut self, kind: Kind) -> Result<Scene, String> {
        if let Some(scene) = self.scenes.get(&kind) {
            return Ok(scene.clone());
        }
        let path = self.root.join(kind.path());
        let t0 = std::time::Instant::now();
        let scene = Scene::load(&path, Options::default()).map_err(|e| format!("{}: {e}", path.display()))?;
        tracing::info!("scaena: read {} in {} ms", path.display(), t0.elapsed().as_millis());
        self.scenes.insert(kind, scene.clone());
        Ok(scene)
    }
}

fn apply<'a>(mut change: embed::Change<'a>, values: &[Value]) -> embed::Change<'a> {
    for v in values {
        change = match v {
            Value::Fact(n, x) => change.fact(n, x),
            Value::Text(n, t) => change.text(n, t),
        };
    }
    change
}

struct ScaenaTicket(embed::Commit);

fn committed(r: Result<embed::Committed, embed::CommitError>) -> Committed {
    match r {
        Ok(embed::Committed::Presented) => Committed::Synced,
        Ok(embed::Committed::Unchanged) => Committed::Unchanged,
        Err(embed::CommitError::TimedOut) => Committed::TimedOut,
        Err(embed::CommitError::Late) => Committed::Late,
        Err(_) => Committed::Dropped,
    }
}

impl Ticket for ScaenaTicket {
    fn wait(&mut self, timeout: Duration) -> Committed {
        committed(self.0.wait(timeout))
    }

    fn poll(&mut self) -> Option<Committed> {
        self.0.poll().map(committed)
    }
}

struct Nothing;

impl Ticket for Nothing {
    fn wait(&mut self, _: Duration) -> Committed {
        Committed::Dropped
    }

    fn poll(&mut self) -> Option<Committed> {
        Some(Committed::Dropped)
    }
}

impl Stage for ScaenaStage {
    fn start(&mut self, kind: Kind, views: Vec<View>, values: &[Value]) -> Result<SceneId, String> {
        let scene = self.scene(kind)?;
        let instance = scene.start(&self.events).map_err(|e| e.to_string())?;
        // Every value before the first frame: one change, no size.
        if !values.is_empty() {
            let _ = apply(instance.change(), values).send();
        }
        let mut sheets = Vec::new();
        for v in views {
            let view = embed::View {
                size: (v.size.0.max(1), v.size.1.max(1)),
                scale: v.scale as f32,
                surface: v.index,
                ..embed::View::default()
            };
            sheets.push(
                instance
                    .attach(&self.host, &v.surface, view)
                    .map_err(|e| e.to_string())?,
            );
        }
        if let Some(i) = self.to_break.iter().position(|k| *k == kind)
            && let Some(sheet) = sheets.first()
        {
            self.to_break.remove(i);
            tracing::warn!("{TEST_BREAK_VAR}: breaking this {} scene", kind.name());
            let _ = instance.change().size(sheet, (40000, 1), 1.0).send();
        }
        self.next += 1;
        let id = SceneId(self.next);
        self.by_instance.insert(instance.id(), id);
        self.running.insert(id, Running { instance, sheets });
        Ok(id)
    }

    fn set(&mut self, id: SceneId, values: &[Value]) {
        if let Some(r) = self.running.get(&id)
            && !values.is_empty()
        {
            let _ = apply(r.instance.change(), values).send();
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
        let Some(r) = self.running.get(&id) else {
            return Box::new(Nothing);
        };
        let Some(s) = r.sheets.get(sheet) else {
            return Box::new(Nothing);
        };
        let mut change = apply(r.instance.change(), values).size(s, (size.0.max(1), size.1.max(1)), scale as f32);
        if let Some(f) = before_commit {
            change = change.before_commit(f);
        }
        Box::new(ScaenaTicket(change.send()))
    }

    fn pointer(&mut self, id: SceneId, sheet: usize, event: Pointer) {
        let Some(r) = self.running.get(&id) else {
            return;
        };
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

    fn key(&mut self, id: SceneId, keysym: u32, mods: Mods, code: u32, pressed: bool) {
        if let Some(r) = self.running.get(&id) {
            let mods = embed::Mods {
                ctrl: mods.ctrl,
                alt: mods.alt,
                shift: mods.shift,
                logo: mods.logo,
            };
            r.instance.keysym(keysym, None, mods, code, pressed);
        }
    }

    fn keyboard_focus(&mut self, id: SceneId, sheet: usize, focused: bool) {
        if let Some(r) = self.running.get(&id)
            && let Some(s) = r.sheets.get(sheet)
        {
            r.instance.keyboard_focus(s, focused);
        }
    }

    fn emit(&mut self, id: SceneId, event: &str, value: Option<f32>) {
        if let Some(r) = self.running.get(&id) {
            r.instance.emit(event, value);
        }
    }

    fn stop(&mut self, id: SceneId) {
        if let Some(r) = self.running.remove(&id) {
            self.by_instance.remove(&r.instance.id());
            // The sheets first: each returns once the render has let go of
            // its surface.
            for sheet in r.sheets {
                r.instance.detach(sheet);
            }
            drop(r.instance);
        }
    }

    fn presented(&self, id: SceneId, sheet: usize) -> Option<(u32, u32)> {
        self.running
            .get(&id)
            .and_then(|r| r.sheets.get(sheet))
            .and_then(|s| s.presented())
            .map(|(logical, _)| logical)
    }

    fn drain(&mut self) -> Vec<(SceneId, StageEvent)> {
        let mut out = Vec::new();
        for (from, event) in self.events.drain() {
            let Some(&id) = self.by_instance.get(&from) else {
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
        out
    }

    fn fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.events.as_fd())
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
}
