//! X11 windows that place themselves (notifications, toasts, override-redirect
//! windows), through the real xwayland-satellite, on two outputs side by
//! side: what Steam's notification toasts do. A small X client (x11rb)
//! maps toasts at the bottom-right corner of each output, resizes and moves
//! them, stacks a second one above the first and unmaps them; limen's
//! debug state says where they are shown, metator's socket what it lists.
//!
//! Needs `xwayland-satellite` and `Xwayland` on `PATH` besides limen and the
//! stub client; without them the test says so and passes. Xwayland runs
//! without glamor (`XWAYLAND_NO_GLAMOR`), so no GPU is touched.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::Value;
use x11rb::connection::Connection;
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, PropMode, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::{CONFIG, Session, Setup, binaries};

/// HEADLESS-1 at 0,0 and HEADLESS-2 at 1920,0, both 1920 × 1080 at scale 1:
/// the reference layout's two monitors.
const TWO: &str = "1920x1080,1920x1080";
const W: u16 = 350;
const H: u16 = 90;
/// A toast's place on an output whose top-left corner is at `x0`: 16 pixels
/// from its right and bottom edges.
fn corner(x0: i16) -> (i16, i16) {
    (x0 + 1920 - W as i16 - 16, 1080 - H as i16 - 16)
}

fn on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

/// What kind of X window a test window is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// Managed, `_NET_WM_WINDOW_TYPE_NOTIFICATION`, no decorations (Motif),
    /// not in the task bar, its position given (`USPosition`).
    Notification,
    /// Override-redirect, nothing else said.
    OverrideRedirect,
    /// An ordinary managed window.
    Normal,
    /// What Steam's toasts are as far as known: managed, class `steam`,
    /// title `notificationtoasts_N_desktop`, no decorations, not in the
    /// task bar, no window type.
    Steam,
}

struct X {
    conn: RustConnection,
    root: u32,
}

impl X {
    fn connect(display: &str) -> X {
        let (conn, screen) = x11rb::connect(Some(display)).unwrap_or_else(|e| panic!("connecting to X {display}: {e}"));
        let root = conn.setup().roots[screen].root;
        X { conn, root }
    }

    fn atom(&self, name: &str) -> u32 {
        self.conn
            .intern_atom(false, name.as_bytes())
            .unwrap()
            .reply()
            .unwrap()
            .atom
    }

    fn create(&self, kind: Kind, title: &str, (x, y): (i16, i16), (w, h): (u16, u16)) -> u32 {
        let c = &self.conn;
        let id = c.generate_id().unwrap();
        let mut aux = CreateWindowAux::new().background_pixel(0x00e0_7020);
        if kind == Kind::OverrideRedirect {
            aux = aux.override_redirect(1);
        }
        c.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            id,
            self.root,
            x,
            y,
            w,
            h,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &aux,
        )
        .unwrap()
        .check()
        .unwrap();
        let utf8 = self.atom("UTF8_STRING");
        c.change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            title.as_bytes(),
        )
        .unwrap();
        c.change_property8(PropMode::REPLACE, id, self.atom("_NET_WM_NAME"), utf8, title.as_bytes())
            .unwrap();
        c.change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            if kind == Kind::Steam {
                b"steam\0steam\0".as_slice()
            } else {
                b"x11pop\0x11pop\0".as_slice()
            },
        )
        .unwrap();
        let window_type = self.atom("_NET_WM_WINDOW_TYPE");
        match kind {
            Kind::Notification | Kind::Steam => {
                if kind == Kind::Notification {
                    let notification = self.atom("_NET_WM_WINDOW_TYPE_NOTIFICATION");
                    c.change_property32(PropMode::REPLACE, id, window_type, AtomEnum::ATOM, &[notification])
                        .unwrap();
                }
                // flags = decorations, decorations = none
                let motif = self.atom("_MOTIF_WM_HINTS");
                c.change_property32(PropMode::REPLACE, id, motif, motif, &[2, 0, 0, 0, 0])
                    .unwrap();
                let state = [
                    self.atom("_NET_WM_STATE_SKIP_TASKBAR"),
                    self.atom("_NET_WM_STATE_SKIP_PAGER"),
                ];
                c.change_property32(
                    PropMode::REPLACE,
                    id,
                    self.atom("_NET_WM_STATE"),
                    AtomEnum::ATOM,
                    &state,
                )
                .unwrap();
            }
            Kind::Normal => {
                let normal = self.atom("_NET_WM_WINDOW_TYPE_NORMAL");
                c.change_property32(PropMode::REPLACE, id, window_type, AtomEnum::ATOM, &[normal])
                    .unwrap();
            }
            Kind::OverrideRedirect => {}
        }
        if kind != Kind::OverrideRedirect {
            let mut hints = WmSizeHints::new();
            hints.position = Some((WmSizeHintsSpecification::UserSpecified, x.into(), y.into()));
            hints.size = Some((WmSizeHintsSpecification::UserSpecified, w.into(), h.into()));
            hints.set_normal_hints(c, id).unwrap();
        }
        c.flush().unwrap();
        id
    }

    fn map(&self, id: u32) {
        self.conn.map_window(id).unwrap();
        self.conn.flush().unwrap();
    }

    fn unmap(&self, id: u32) {
        self.conn.unmap_window(id).unwrap();
        self.conn.flush().unwrap();
    }

    fn configure(&self, id: u32, at: Option<(i16, i16)>, size: Option<(u16, u16)>) {
        let mut aux = ConfigureWindowAux::new();
        if let Some((x, y)) = at {
            aux = aux.x(i32::from(x)).y(i32::from(y));
        }
        if let Some((w, h)) = size {
            aux = aux.width(u32::from(w)).height(u32::from(h));
        }
        self.conn.configure_window(id, &aux).unwrap();
        self.conn.flush().unwrap();
    }
}

/// limen's window with this title.
fn by_title<'a>(state: &'a Value, title: &str) -> Option<&'a Value> {
    state["windows"].as_array()?.iter().find(|w| w["title"] == title)
}

fn rect_of(w: &Value) -> [i64; 4] {
    [0, 1, 2, 3].map(|i| w["rect"][i].as_f64().unwrap_or(f64::NAN).round() as i64)
}

/// Every popup limen shows for a window, in global coordinates.
fn popups(state: &Value) -> Vec<[i64; 4]> {
    let mut all = Vec::new();
    for w in state["windows"].as_array().into_iter().flatten() {
        let r = rect_of(w);
        for p in w["popups"].as_array().into_iter().flatten() {
            all.push([
                r[0] + p["at"][0].as_i64().unwrap_or(0),
                r[1] + p["at"][1].as_i64().unwrap_or(0),
                p["size"][0].as_i64().unwrap_or(0),
                p["size"][1].as_i64().unwrap_or(0),
            ]);
        }
    }
    all
}

/// What metator lists for a title (its socket's `windows`).
fn listed(s: &Session, title: &str) -> bool {
    let state = s.ipc().request("state")["state"].clone();
    state["windows"]
        .as_array()
        .is_some_and(|ws| ws.iter().any(|w| w["title"] == title))
}

/// A wrapper that starts the satellite without glamor and with its debug
/// log (in limen's log).
fn satellite_wrapper(dir: &Path, satellite: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("x11pop-satellite.sh");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nexport XWAYLAND_NO_GLAMOR=1 RUST_LOG=xwayland_satellite=debug\nexec {} \"$@\"\n",
            satellite.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Records what was seen and what was wrong, and fails with all of it at
/// the end (so one run shows the whole picture).
#[derive(Default)]
struct Report {
    seen: String,
    wrong: Vec<String>,
}

impl Report {
    fn note(&mut self, line: String) {
        eprintln!("x11pop: {line}");
        let _ = writeln!(self.seen, "{line}");
    }

    fn check(&mut self, ok: bool, what: String) {
        if !ok {
            self.note(format!("WRONG: {what}"));
            self.wrong.push(what);
        }
    }
}

/// Waits until limen shows the window titled `title` and the scene settled.
fn shown(s: &mut Session, title: &str) -> Value {
    let t = title.to_owned();
    s.wait_for(&format!("{title} to be shown"), move |st| {
        by_title(st, &t).is_some_and(|w| w["visible"] == true && w["content"][0].as_i64().unwrap_or(0) > 1)
    })
}

/// Waits until limen shows a popup of this size somewhere.
fn popup_shown(s: &mut Session, size: (u16, u16)) -> Value {
    s.wait_for("a popup to be shown", move |st| {
        popups(st)
            .iter()
            .any(|p| p[2] == i64::from(size.0) && p[3] == i64::from(size.1))
    })
}

/// Lets a few updates pass (the X client's requests reach limen through
/// Xwayland and the satellite).
fn pause(s: &mut Session) -> Value {
    std::thread::sleep(std::time::Duration::from_millis(400));
    s.settle()
}

/// The checks one shown toast must pass: exactly where it asked, its own
/// size, no frame, no focus, not listed by metator.
fn check_toast(r: &mut Report, s: &Session, state: &Value, title: &str, at: (i16, i16), size: (u16, u16), focus: &str) {
    let Some(w) = by_title(state, title) else {
        r.check(false, format!("{title}: limen shows no such window"));
        return;
    };
    let rect = rect_of(w);
    r.note(format!(
        "{title}: asked {at:?} {size:?}, limen shows {rect:?}, decorations {}, focused {}, listed by metator {}",
        w["decorations"].as_array().map_or(0, Vec::len),
        w["focused"],
        listed(s, title)
    ));
    r.check(
        rect == [i64::from(at.0), i64::from(at.1), i64::from(size.0), i64::from(size.1)],
        format!("{title}: shown at {rect:?}, asked {at:?} {size:?}"),
    );
    r.check(
        w["decorations"].as_array().is_none_or(Vec::is_empty),
        format!("{title}: has a frame"),
    );
    r.check(w["focused"] != true, format!("{title}: took focus"));
    let anchor_focused = state["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|w| w["app_id"] == focus && w["focused"] == true);
    r.check(anchor_focused, format!("{title}: {focus} lost focus"));
    r.check(
        !listed(s, title),
        format!("{title}: listed by metator (dock, bar, switcher)"),
    );
}

#[test]
fn x11_toasts_stay_where_they_ask() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!("skipping the X11 toasts' test: {why}"));
            return;
        }
    };
    let (Some(satellite), Some(_)) = (on_path("xwayland-satellite"), on_path("Xwayland")) else {
        crate::skip::skipped(format_args!(
            "skipping the X11 toasts' test: xwayland-satellite or Xwayland is not on PATH"
        ));
        return;
    };
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).to_path_buf();
    std::fs::create_dir_all(&tmp).unwrap();
    let wrapper = satellite_wrapper(&tmp, &satellite);
    let wrapper = wrapper.to_str().unwrap().to_owned();
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "x11pop",
            config: CONFIG,
            scenes: None,
            files: &[],
            env: &[],
            outputs: Some(TWO),
            limen_args: &["--xwayland", "--xwayland-command", &wrapper],
        },
    );
    let state = s.wait_for("limen's X display", |st| st["xwayland"]["display"].is_string());
    let display = state["xwayland"]["display"].as_str().unwrap().to_owned();
    // As the session launcher starts it: with limen's X display.
    s.env.push(("DISPLAY".into(), display.clone()));
    s.stop_metator(libc::SIGTERM);
    s.spawn_metator();

    // A Wayland window that has focus and must keep it.
    s.open_window("anchor", "#3060c0");
    let x = X::connect(&display);
    let mut r = Report::default();

    // A managed notification toast at the bottom-right of each output.
    let at1 = corner(0);
    let t1 = x.create(Kind::Notification, "toast-1", at1, (W, H));
    x.map(t1);
    shown(&mut s, "toast-1");
    let st = pause(&mut s);
    check_toast(&mut r, &s, &st, "toast-1", at1, (W, H), "anchor");

    // It grows (as Steam's toasts do while they stack): it stays put, kept
    // on its output.
    x.configure(t1, None, Some((W, 120)));
    let st = pause(&mut s);
    let grown_at = (at1.0, 1080 - 120);
    check_toast(
        &mut r,
        &s,
        &st,
        "toast-1",
        (at1.0, at1.1.min(grown_at.1)),
        (W, 120),
        "anchor",
    );
    // Back to its size.
    x.configure(t1, None, Some((W, H)));
    let st = pause(&mut s);
    check_toast(&mut r, &s, &st, "toast-1", at1, (W, H), "anchor");

    // A second one above it.
    let at2 = (at1.0, at1.1 - H as i16 - 10);
    let t2 = x.create(Kind::Notification, "toast-2", at2, (W, H));
    x.map(t2);
    shown(&mut s, "toast-2");
    let st = pause(&mut s);
    check_toast(&mut r, &s, &st, "toast-2", at2, (W, H), "anchor");
    check_toast(&mut r, &s, &st, "toast-1", at1, (W, H), "anchor");

    x.unmap(t1);
    x.unmap(t2);
    s.wait_for("the toasts to go", |st| {
        by_title(st, "toast-1").is_none() && by_title(st, "toast-2").is_none()
    });

    // The same on the second output (x from 1920), mapped again.
    let at3 = corner(1920);
    let t3 = x.create(Kind::Notification, "toast-3", at3, (W, H));
    x.map(t3);
    shown(&mut s, "toast-3");
    let st = pause(&mut s);
    check_toast(&mut r, &s, &st, "toast-3", at3, (W, H), "anchor");
    x.unmap(t3);
    s.wait_for("toast-3 to go", |st| by_title(st, "toast-3").is_none());
    // Mapped again where it was.
    x.map(t3);
    shown(&mut s, "toast-3");
    let st = pause(&mut s);
    check_toast(&mut r, &s, &st, "toast-3", at3, (W, H), "anchor");
    x.unmap(t3);
    s.wait_for("toast-3 to go", |st| by_title(st, "toast-3").is_none());

    // Steam's toast as far as known (no window type): by its class and
    // title.
    let at6 = corner(1920);
    let t6 = x.create(Kind::Steam, "notificationtoasts_5_desktop", at6, (W, H));
    x.map(t6);
    shown(&mut s, "notificationtoasts_5_desktop");
    let st = pause(&mut s);
    check_toast(&mut r, &s, &st, "notificationtoasts_5_desktop", at6, (W, H), "anchor");
    x.unmap(t6);
    s.wait_for("Steam's toast to go", |st| {
        by_title(st, "notificationtoasts_5_desktop").is_none()
    });

    // An override-redirect toast, with no X window to be the popup of: the
    // satellite makes it a toplevel. It moves itself (override-redirect
    // windows configure themselves): it is followed.
    let at4 = corner(1920);
    let t4 = x.create(Kind::OverrideRedirect, "toast-or", at4, (W, H));
    x.map(t4);
    shown(&mut s, "toast-or");
    let st = pause(&mut s);
    check_toast(&mut r, &s, &st, "toast-or", at4, (W, H), "anchor");
    let moved = (at4.0 - 100, at4.1 - 200);
    x.configure(t4, Some(moved), None);
    let st = pause(&mut s);
    check_toast(&mut r, &s, &st, "toast-or", moved, (W, H), "anchor");
    x.unmap(t4);
    s.wait_for("toast-or to go", |st| by_title(st, "toast-or").is_none());

    // With an ordinary X window open (Steam's own), an override-redirect
    // window becomes an xdg_popup of it, placed from where the satellite
    // put that window in X (its output's corner), not where it is shown.
    let main = x.create(Kind::Normal, "main", (200, 150), (800, 600));
    x.map(main);
    let st = shown(&mut s, "main");
    let main_rect = by_title(&st, "main").map(rect_of);
    r.note(format!("main: limen shows it at {main_rect:?}"));
    // A menu of it (override-redirect, inside its X rectangle): placed from
    // where the window is shown, as before.
    let menu = x.create(Kind::OverrideRedirect, "menu", (100, 100), (200, 150));
    x.map(menu);
    popup_shown(&mut s, (200, 150));
    let st = pause(&mut s);
    let pops = popups(&st);
    r.note(format!("menu: asked (100, 100) in X, limen shows popups {pops:?}"));
    if let Some(m) = main_rect {
        r.check(
            pops.iter().any(|p| p[2] == 200 && p[0] == m[0] + 100),
            format!("menu: popups at {pops:?}, not 100 right of its window at {m:?}"),
        );
    }
    x.unmap(menu);
    s.wait_for("the menu to go", |st| !popups(st).iter().any(|p| p[2] == 200));
    let at5 = corner(0);
    let t5 = x.create(Kind::OverrideRedirect, "toast-pop", at5, (W, H));
    x.map(t5);
    popup_shown(&mut s, (W, H));
    let st = pause(&mut s);
    let pops = popups(&st);
    r.note(format!("toast-pop: asked {at5:?}, limen shows popups {pops:?}"));
    let asked = [i64::from(at5.0), i64::from(at5.1), i64::from(W), i64::from(H)];
    r.check(
        pops.contains(&asked),
        format!("toast-pop: popups at {pops:?}, asked {asked:?}"),
    );
    // It moves itself (the satellite repositions the popup): followed, also
    // onto the other output.
    let moved = (corner(1920).0, at5.1 - 300);
    x.configure(t5, Some(moved), None);
    let st = pause(&mut s);
    let pops = popups(&st);
    let asked = [i64::from(moved.0), i64::from(moved.1), i64::from(W), i64::from(H)];
    r.note(format!("toast-pop: moved to {moved:?}, limen shows popups {pops:?}"));
    r.check(
        pops.contains(&asked),
        format!("toast-pop: popups at {pops:?} after its move, asked {asked:?}"),
    );
    x.unmap(t5);
    x.unmap(main);

    // limen stopped as the session does (SIGTERM): it takes its X display's
    // lock file and sockets in /tmp with it, which the SIGKILL of the
    // session's end would leave behind.
    drop(x);
    // SAFETY: kill(2) on a child of this process, which it has not reaped.
    unsafe { libc::kill(s.limen.id() as i32, libc::SIGTERM) };
    let _ = s.limen.wait();

    eprintln!("x11pop: seen:\n{}", r.seen);
    assert!(
        r.wrong.is_empty(),
        "X11 toasts not where they asked:\n{}",
        r.wrong.join("\n")
    );
}
