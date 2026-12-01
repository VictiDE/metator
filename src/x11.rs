//! X11 windows that place themselves, as X tells it.
//!
//! X11 programs reach limen through xwayland-satellite, which shows X
//! windows as xdg toplevels and popups. An override-redirect window (a menu,
//! a tooltip, some toasts) becomes an `xdg_popup` of the X window under the
//! pointer or with focus, placed from where the satellite put that window
//! in X; with no such window, and for every managed window (Steam's
//! notification toasts are managed windows titled
//! `notificationtoasts_N_desktop`), it becomes a toplevel. A toplevel has
//! no position in xdg-shell, and the satellite (0.8.3) passes none: where
//! the X window asked to be is lost, the satellite moves it in X to its
//! output's top-left corner at every configure, and refuses the moves a
//! managed window asks for once it is mapped. limen sees an ordinary
//! window, and metator tiled it (or cascaded it, centred it as a dialog),
//! framed it, focused it, listed it in the dock and the switcher, and
//! placed it anew whenever it changed size.
//!
//! So metator reads X itself, as a second X client on the session's
//! display (`DISPLAY`, which the session launcher gives every part once
//! limen announced it). It connects the first time a window of the
//! satellite opens (earlier would make the satellite start Xwayland for
//! nothing), in a thread of its own (an X request never holds up an
//! update), and watches the root window's children (`SubstructureNotify`;
//! the satellite keeps `SubstructureRedirect`, so the requests the
//! satellite refuses are not seen, only what happens):
//!
//! - **Where it asked.** For a managed window, where it was when it was
//!   mapped (moves while it is unmapped are the program's own, which the
//!   satellite grants; once it is mapped every move is the satellite's).
//!   An override-redirect window moves itself, and is followed, except to
//!   an output's top-left corner: that is where the satellite puts every
//!   toplevel. X's root window starts at the top-left corner of the outputs'
//!   bounding box (the satellite gives Xwayland the outputs' logical
//!   positions less that corner), so a global position is the X one plus
//!   that corner.
//! - **Which windows place themselves**: override-redirect ones, the types
//!   `_NET_WM_WINDOW_TYPE_NOTIFICATION`, `TOOLTIP`, `MENU`, `POPUP_MENU`,
//!   `DROPDOWN_MENU`, `DND` and `COMBO`, and Steam's toasts (app id
//!   `steam`, title `notificationtoasts_N_desktop`, whatever their type).
//!   Such a window is [`WindowInfo::placed`]: `model::placed` says what
//!   metator does with it.
//! - **Which X window a Wayland window is**: a window whose client is the
//!   satellite (its pid's program) is matched once, when it opens (waiting
//!   up to [`MATCH_WAIT`] for X to say it), by its app id (the X class) and
//!   title among the mapped X windows not matched yet, the most recently
//!   mapped first (one of its size first, if it committed one). A window
//!   not matched then is tried again at every update.
//!
//! Without `DISPLAY`, or when the connection fails, Steam's toasts are
//! still known by their app id and title: they go to the bottom-right
//! corner of the focused output's usable area. Positions are taken one to
//! one: with outputs of a scale other than 1 the satellite's X pixels may
//! not be logical pixels (not handled).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{self, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, MapState};
use x11rb::rust_connection::RustConnection;

use crate::geom::{IRect, Point, Size};
use crate::inbox::{Inbound, InboxSender};
use crate::model::WindowId;
use crate::model::window::{Placed, WindowInfo};

/// How long a window of the satellite waits, when it opens, for X to say
/// which window it is.
pub const MATCH_WAIT: Duration = Duration::from_millis(300);
/// How long the first window waits for the connection to be made and the
/// windows there to be read.
const START_WAIT: Duration = Duration::from_secs(1);
/// After a failed connection, how long before the next try.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// The window types that place themselves.
const PLACED_TYPES: [&str; 7] = [
    "_NET_WM_WINDOW_TYPE_NOTIFICATION",
    "_NET_WM_WINDOW_TYPE_TOOLTIP",
    "_NET_WM_WINDOW_TYPE_MENU",
    "_NET_WM_WINDOW_TYPE_POPUP_MENU",
    "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
    "_NET_WM_WINDOW_TYPE_DND",
    "_NET_WM_WINDOW_TYPE_COMBO",
];

/// Steam's notification toasts: app id `steam`, title
/// `notificationtoasts_N_desktop`.
pub fn steam_toast(app_id: Option<&str>, title: Option<&str>) -> bool {
    let Some(rest) = title.and_then(|t| t.strip_prefix("notificationtoasts_")) else {
        return false;
    };
    let Some(digits) = rest.strip_suffix("_desktop") else {
        return false;
    };
    app_id == Some("steam") && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// One top-level X window, as the thread last saw it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct XWindow {
    /// The class of `WM_CLASS` (the satellite's app id).
    pub class: Option<String>,
    /// `_NET_WM_NAME` and `WM_NAME` (the satellite takes the first it has).
    pub titles: Vec<String>,
    pub override_redirect: bool,
    /// Of a type that places itself ([`PLACED_TYPES`]).
    pub typed: bool,
    /// Where it asked to be, in X's root coordinates.
    pub at: (i32, i32),
    pub size: (i32, i32),
    pub mapped: bool,
    /// Its properties were read since it was last mapped.
    pub known: bool,
    /// When it was last mapped, in order.
    pub map_seq: u64,
}

impl XWindow {
    /// Whether it places itself.
    pub fn places_itself(&self) -> bool {
        self.override_redirect || self.typed || self.titles.iter().any(|t| steam_toast(self.class.as_deref(), Some(t)))
    }
}

#[derive(Debug, Default)]
struct Table {
    windows: HashMap<u32, XWindow>,
    /// The windows there were read once.
    scanned: bool,
    /// The connection ended (or never was).
    gone: bool,
    /// Counts changes.
    serial: u64,
    maps: u64,
    /// The outputs' top-left corners in X's root coordinates, where the
    /// satellite puts toplevels (the main thread keeps them current).
    corners: Vec<(i32, i32)>,
}

#[derive(Debug, Default)]
struct Shared {
    table: Mutex<Table>,
    changed: Condvar,
    /// A wake-up for the main loop is on its way.
    woken: AtomicBool,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The main loop's side: which windows are the satellite's, which X window
/// each is, and where those that place themselves asked to be.
pub struct X11 {
    display: Option<String>,
    sender: Option<InboxSender>,
    shared: Option<Arc<Shared>>,
    started: Option<Instant>,
    /// Wayland window → X window.
    claims: BTreeMap<WindowId, u32>,
    /// The last answer for each matched window (kept while its X window
    /// goes away before the Wayland one does).
    last: BTreeMap<WindowId, Option<Placed>>,
    /// Whether a pid is the satellite's.
    satellite: BTreeMap<u32, bool>,
    /// X's root origin in global coordinates.
    origin: Point,
}

impl X11 {
    /// `display` is the X display (`DISPLAY`); the sender wakes the main
    /// loop when X changed.
    pub fn new(display: Option<String>, sender: Option<InboxSender>) -> X11 {
        X11 {
            display: display.filter(|d| !d.is_empty()),
            sender,
            shared: None,
            started: None,
            claims: BTreeMap::new(),
            last: BTreeMap::new(),
            satellite: BTreeMap::new(),
            origin: Point::default(),
        }
    }

    /// The outputs' global geometries: where X's root starts, and where
    /// the satellite puts toplevels in X.
    pub fn set_outputs(&mut self, outputs: impl Iterator<Item = IRect>) {
        let outputs: Vec<IRect> = outputs.collect();
        let origin = Point::new(
            outputs.iter().map(|o| o.x).min().unwrap_or(0),
            outputs.iter().map(|o| o.y).min().unwrap_or(0),
        );
        self.origin = origin;
        if let Some(shared) = &self.shared {
            let corners: Vec<(i32, i32)> = outputs.iter().map(|o| (o.x - origin.x, o.y - origin.y)).collect();
            let mut table = shared.lock();
            if table.corners != corners {
                table.corners = corners;
            }
        }
    }

    /// The main loop was woken for X: the next wake-up may be sent.
    pub fn woken(&self) {
        if let Some(shared) = &self.shared {
            shared.woken.store(false, Ordering::SeqCst);
        }
    }

    /// A window closed.
    pub fn forget(&mut self, id: WindowId) {
        self.claims.remove(&id);
        self.last.remove(&id);
    }

    /// Whether a window places itself, and where it asked to be. `wait`:
    /// it just opened, and may wait for X ([`MATCH_WAIT`]).
    pub fn placed(&mut self, id: WindowId, info: &WindowInfo, committed: Option<Size>, wait: bool) -> Option<Placed> {
        let steam = steam_toast(info.app_id.as_deref(), info.title.as_deref()).then_some(Placed::default());
        if !info.pid.is_some_and(|pid| self.is_satellite(pid)) {
            return steam;
        }
        if let Some(last) = self.last.get(&id).copied()
            && !self.claims.contains_key(&id)
        {
            return last.or(steam);
        }
        let Some(shared) = self.connected(wait) else {
            return steam;
        };
        let deadline = Instant::now() + if wait { MATCH_WAIT } else { Duration::ZERO };
        let claimed: BTreeSet<u32> = self.claims.values().copied().collect();
        let mut table = shared.lock();
        let xid = match self.claims.get(&id) {
            Some(&xid) => Some(xid),
            None => loop {
                if let Some(xid) = find(&table, &claimed, info, committed) {
                    self.claims.insert(id, xid);
                    tracing::debug!("window {}: X window {xid:#x}", id.0);
                    break Some(xid);
                }
                let now = Instant::now();
                if table.gone || now >= deadline {
                    break None;
                }
                table = shared
                    .changed
                    .wait_timeout(table, deadline - now)
                    .unwrap_or_else(|p| p.into_inner())
                    .0;
            },
        };
        let Some(xid) = xid else {
            return steam;
        };
        let answer = match table.windows.get(&xid) {
            Some(x) => x.places_itself().then(|| Placed {
                at: Some(Point::new(x.at.0 + self.origin.x, x.at.1 + self.origin.y)),
                size: Some(Size::new(x.size.0, x.size.1)),
            }),
            // Gone from X: what it was.
            None => self.last.get(&id).copied().flatten(),
        };
        drop(table);
        if self.last.get(&id) != Some(&answer) {
            tracing::debug!("window {}: places itself: {answer:?}", id.0);
        }
        self.last.insert(id, answer);
        answer.or(steam)
    }

    /// Whether `pid` is xwayland-satellite (its program's name).
    fn is_satellite(&mut self, pid: u32) -> bool {
        *self.satellite.entry(pid).or_insert_with(|| {
            std::fs::read_to_string(format!("/proc/{pid}/comm"))
                .is_ok_and(|comm| comm.trim_end().starts_with("xwayland-sat"))
        })
    }

    /// The thread's table, starting the thread if it is not running (and
    /// waiting for its first reading if `wait`).
    fn connected(&mut self, wait: bool) -> Option<Arc<Shared>> {
        let display = self.display.clone()?;
        let running = self.shared.as_ref().is_some_and(|s| !s.lock().gone);
        if !running {
            if self.started.is_some_and(|t| t.elapsed() < RETRY_AFTER) {
                return None;
            }
            let shared = Arc::new(Shared::default());
            self.shared = Some(shared.clone());
            self.started = Some(Instant::now());
            self.claims.clear();
            let sender = self.sender.as_ref().and_then(InboxSender::try_clone);
            let thread = shared.clone();
            let spawned = std::thread::Builder::new()
                .name("x11".into())
                .spawn(move || watch(&display, &thread, sender.as_ref()));
            if let Err(e) = spawned {
                tracing::warn!("x11: no thread to watch X: {e}");
                shared.lock().gone = true;
                return None;
            }
        }
        let shared = self.shared.clone()?;
        if wait {
            let deadline = Instant::now() + START_WAIT;
            let mut table = shared.lock();
            while !table.scanned && !table.gone {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                table = shared
                    .changed
                    .wait_timeout(table, deadline - now)
                    .unwrap_or_else(|p| p.into_inner())
                    .0;
            }
        }
        Some(shared)
    }
}

/// The X window a Wayland window of the satellite is: mapped, not matched
/// yet, of its class and title; of its size first, then the most recently
/// mapped.
fn find(table: &Table, claimed: &BTreeSet<u32>, info: &WindowInfo, committed: Option<Size>) -> Option<u32> {
    table
        .windows
        .iter()
        .filter(|(xid, x)| x.mapped && x.known && !claimed.contains(xid))
        .filter(|(_, x)| x.class.is_none() || x.class == info.app_id)
        .filter(|(_, x)| match &info.title {
            Some(title) => x.titles.iter().any(|t| t == title),
            None => x.titles.is_empty(),
        })
        .max_by_key(|(_, x)| {
            let sized = committed.is_some_and(|c| (c.w, c.h) == x.size);
            (sized, x.map_seq)
        })
        .map(|(xid, _)| *xid)
}

/// The thread: connects, reads the windows there, follows them until the
/// connection ends.
fn watch(dpy: &str, shared: &Shared, sender: Option<&InboxSender>) {
    match watch_inner(dpy, shared, sender) {
        Ok(()) => tracing::info!("x11: the connection to {dpy} ended"),
        Err(e) => tracing::warn!("x11: watching {dpy}: {e}"),
    }
    let mut table = shared.lock();
    table.gone = true;
    table.serial += 1;
    drop(table);
    shared.changed.notify_all();
    wake(shared, sender);
}

fn wake(shared: &Shared, sender: Option<&InboxSender>) {
    if let Some(sender) = sender
        && !shared.woken.swap(true, Ordering::SeqCst)
    {
        sender.send(Inbound::X11);
    }
}

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The atoms the thread reads.
struct Atoms {
    net_wm_name: u32,
    window_type: u32,
    placed_types: Vec<u32>,
}

fn watch_inner(dpy: &str, shared: &Shared, sender: Option<&InboxSender>) -> Result<(), Error> {
    let (conn, screen) = x11rb::connect(Some(dpy))?;
    let root = conn.setup().roots[screen].root;
    tracing::info!("x11: watching the windows of {dpy}");
    conn.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
    )?
    .check()?;
    let intern = |name: &str| -> Result<u32, Error> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
    let atoms = Atoms {
        net_wm_name: intern("_NET_WM_NAME")?,
        window_type: intern("_NET_WM_WINDOW_TYPE")?,
        placed_types: PLACED_TYPES.iter().map(|t| intern(t)).collect::<Result<_, _>>()?,
    };

    // What is there already.
    let children = conn.query_tree(root)?.reply()?.children;
    let mut found = Vec::new();
    for child in children {
        let (Ok(attrs), Ok(geometry)) = (
            conn.get_window_attributes(child)?.reply(),
            conn.get_geometry(child)?.reply(),
        ) else {
            continue;
        };
        listen(&conn, child)?;
        let mut x = XWindow {
            override_redirect: attrs.override_redirect,
            at: (geometry.x.into(), geometry.y.into()),
            size: (geometry.width.into(), geometry.height.into()),
            ..XWindow::default()
        };
        if attrs.map_state == MapState::VIEWABLE {
            read_properties(&conn, &atoms, child, &mut x)?;
            x.mapped = true;
        }
        found.push((child, x));
    }
    {
        let mut table = shared.lock();
        for (child, mut x) in found {
            if x.mapped {
                table.maps += 1;
                x.map_seq = table.maps;
            }
            table.windows.insert(child, x);
        }
        table.scanned = true;
        table.serial += 1;
    }
    shared.changed.notify_all();
    wake(shared, sender);

    loop {
        let event = conn.wait_for_event()?;
        let changed = handle(&conn, &atoms, root, shared, event)?;
        if changed {
            shared.lock().serial += 1;
            shared.changed.notify_all();
            wake(shared, sender);
        }
    }
}

/// Property changes of a top-level window reach the thread.
fn listen(conn: &RustConnection, window: u32) -> Result<(), Error> {
    conn.change_window_attributes(
        window,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )?;
    Ok(())
}

/// One event; whether something the main loop cares for changed.
fn handle(conn: &RustConnection, atoms: &Atoms, root: u32, shared: &Shared, event: Event) -> Result<bool, Error> {
    Ok(match event {
        Event::CreateNotify(e) if e.parent == root => {
            listen(conn, e.window)?;
            shared.lock().windows.insert(
                e.window,
                XWindow {
                    override_redirect: e.override_redirect,
                    at: (e.x.into(), e.y.into()),
                    size: (e.width.into(), e.height.into()),
                    ..XWindow::default()
                },
            );
            false
        }
        Event::ConfigureNotify(e) if e.event == root => {
            let mut table = shared.lock();
            let corner = table.corners.contains(&(e.x.into(), e.y.into()));
            let Some(x) = table.windows.get_mut(&e.window) else {
                return Ok(false);
            };
            let before = x.clone();
            x.override_redirect = e.override_redirect;
            x.size = (e.width.into(), e.height.into());
            // Unmapped, its own moves; mapped, an override-redirect window's
            // own moves but to an output's corner, where the satellite puts
            // its toplevels.
            if !x.mapped || x.override_redirect && !corner {
                x.at = (e.x.into(), e.y.into());
            }
            *x != before && x.mapped
        }
        Event::MapNotify(e) if e.event == root => {
            let known = shared.lock().windows.get(&e.window).cloned();
            let mut x = match known {
                Some(x) => x,
                None => {
                    // Made before the thread listened.
                    listen(conn, e.window)?;
                    let Ok(geometry) = conn.get_geometry(e.window)?.reply() else {
                        return Ok(false);
                    };
                    XWindow {
                        at: (geometry.x.into(), geometry.y.into()),
                        size: (geometry.width.into(), geometry.height.into()),
                        ..XWindow::default()
                    }
                }
            };
            x.override_redirect = e.override_redirect;
            if read_properties(conn, atoms, e.window, &mut x).is_err() {
                return Ok(false);
            }
            x.mapped = true;
            let mut table = shared.lock();
            table.maps += 1;
            x.map_seq = table.maps;
            table.windows.insert(e.window, x);
            true
        }
        Event::UnmapNotify(e) if e.event == root => {
            if let Some(x) = shared.lock().windows.get_mut(&e.window) {
                x.mapped = false;
                x.known = false;
            }
            true
        }
        Event::DestroyNotify(e) if e.event == root => shared.lock().windows.remove(&e.window).is_some(),
        Event::ReparentNotify(e) if e.event == root && e.parent != root => {
            shared.lock().windows.remove(&e.window).is_some()
        }
        Event::PropertyNotify(e) => {
            let relevant = [
                u32::from(xproto::AtomEnum::WM_NAME),
                u32::from(xproto::AtomEnum::WM_CLASS),
                atoms.net_wm_name,
                atoms.window_type,
            ];
            if !relevant.contains(&e.atom) {
                return Ok(false);
            }
            let Some(mut x) = shared.lock().windows.get(&e.window).filter(|x| x.mapped).cloned() else {
                return Ok(false);
            };
            if read_properties(conn, atoms, e.window, &mut x).is_err() {
                return Ok(false);
            }
            let mut table = shared.lock();
            match table.windows.get_mut(&e.window) {
                Some(old) if old.mapped && *old != x => {
                    *old = x;
                    true
                }
                _ => false,
            }
        }
        _ => false,
    })
}

/// Reads a window's class, titles and type.
fn read_properties(conn: &RustConnection, atoms: &Atoms, window: u32, x: &mut XWindow) -> Result<(), Error> {
    let any = u32::from(xproto::AtomEnum::ANY);
    let get = |property: u32| conn.get_property(false, window, property, any, 0, 1024);
    let class = get(xproto::AtomEnum::WM_CLASS.into())?;
    let net_name = get(atoms.net_wm_name)?;
    let name = get(xproto::AtomEnum::WM_NAME.into())?;
    let types = get(atoms.window_type)?;
    let class = class.reply()?;
    let net_name = net_name.reply()?;
    let name = name.reply()?;
    let types = types.reply()?;
    // "instance\0class\0"
    x.class = class
        .value
        .split(|&b| b == 0)
        .nth(1)
        .filter(|c| !c.is_empty())
        .map(|c| String::from_utf8_lossy(c).into_owned());
    x.titles = [net_name.value, name.value]
        .into_iter()
        .filter(|v| !v.is_empty())
        .map(|v| String::from_utf8_lossy(&v).into_owned())
        .collect();
    x.typed = types
        .value32()
        .is_some_and(|mut t| t.any(|a| atoms.placed_types.contains(&a)));
    x.known = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_toasts_by_app_id_and_title() {
        assert!(steam_toast(Some("steam"), Some("notificationtoasts_12_desktop")));
        assert!(!steam_toast(Some("steam"), Some("notificationtoasts__desktop")));
        assert!(!steam_toast(Some("steam"), Some("notificationtoasts_1a_desktop")));
        assert!(!steam_toast(Some("steam"), Some("Steam")));
        assert!(!steam_toast(Some("other"), Some("notificationtoasts_3_desktop")));
        assert!(!steam_toast(None, Some("notificationtoasts_3_desktop")));
    }

    fn x(class: &str, title: &str, size: (i32, i32), map_seq: u64) -> XWindow {
        XWindow {
            class: Some(class.into()),
            titles: vec![title.into()],
            size,
            mapped: true,
            known: true,
            map_seq,
            ..XWindow::default()
        }
    }

    #[test]
    fn matched_by_class_title_size_then_the_newest() {
        let mut table = Table::default();
        table.windows.insert(1, x("steam", "toast", (350, 90), 1));
        table.windows.insert(2, x("steam", "toast", (350, 90), 2));
        table.windows.insert(3, x("steam", "toast", (350, 120), 3));
        table.windows.insert(4, x("steam", "Steam", (800, 600), 4));
        let info = WindowInfo {
            app_id: Some("steam".into()),
            title: Some("toast".into()),
            ..WindowInfo::default()
        };
        let none = BTreeSet::new();
        assert_eq!(find(&table, &none, &info, None), Some(3));
        assert_eq!(find(&table, &none, &info, Some(Size::new(350, 90))), Some(2));
        assert_eq!(
            find(&table, &BTreeSet::from([2]), &info, Some(Size::new(350, 90))),
            Some(1)
        );
        let other = WindowInfo {
            app_id: Some("foot".into()),
            ..info.clone()
        };
        assert_eq!(find(&table, &none, &other, None), None);
    }

    #[test]
    fn what_places_itself() {
        let mut w = x("x11pop", "main", (800, 600), 1);
        assert!(!w.places_itself());
        w.override_redirect = true;
        assert!(w.places_itself());
        let mut w = x("x11pop", "toast", (350, 90), 1);
        w.typed = true;
        assert!(w.places_itself());
        assert!(x("steam", "notificationtoasts_7_desktop", (350, 90), 1).places_itself());
    }
}
