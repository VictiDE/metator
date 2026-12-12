//! The first real session's sequence, under the real limen with the real
//! scenes: a bar with an exclusive zone, windows opening and closing, the
//! switcher, the overview and the window menu, a terminal running a busy
//! program. A second connection to limen's debug socket samples
//! `wm.in_update` the whole time: no update may stay open longer than
//! metator's own budget (2 s; limen ends the window manager at 10 s).
//!
//! `E2E_STALL_ROUNDS` (default 2) repeats the sequence; `E2E_STALL_FOOT`
//! names a terminal (foot) to run a busy program in, as the session did
//! (`btop` there; a shell printing as fast as it can here, which needs no
//! UTF-8 locale).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::frames::{KEY_ESC, KEY_LEFTALT, KEY_TAB, setup, shells, title};
use super::{BTN_RIGHT, DEBUG_SOCKET, Session, Setup, window};

/// The longest an update may stay open (metator's watchdog budget).
const LONGEST: Duration = Duration::from_secs(2);

/// Samples `wm.in_update` until stopped: the longest stretch seen open.
pub(super) struct Sampler {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<(Duration, usize)>>,
}

impl Sampler {
    pub(super) fn start(s: &Session) -> Sampler {
        let stream = UnixStream::connect(s.runtime.join(DEBUG_SOCKET)).expect("a second debug connection");
        stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut writer = stream;
                let (mut longest, mut samples) = (Duration::ZERO, 0);
                let mut open_since: Option<Instant> = None;
                while !stop.load(Ordering::Relaxed) {
                    if writeln!(writer, "state").is_err() {
                        break;
                    }
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || line.is_empty() {
                        break;
                    }
                    let now = Instant::now();
                    samples += 1;
                    let state: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                    if state["wm"]["in_update"] == true {
                        let since = *open_since.get_or_insert(now);
                        longest = longest.max(now - since);
                    } else {
                        open_since = None;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                (longest, samples)
            })
        };
        Sampler {
            stop,
            thread: Some(thread),
        }
    }

    pub(super) fn finish(mut self) -> (Duration, usize) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap()
    }
}

#[test]
fn no_update_stays_open_through_a_real_sessions_sequence() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let rounds: usize = std::env::var("E2E_STALL_ROUNDS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(2);
    let mut s = Session::start_with(
        &bin,
        Setup {
            outputs: None,
            name: "stall",
            limen_args: &[],
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    s.stub(
        "bar",
        &[
            "--layer",
            "bar=203040",
            "--layer-anchor",
            "top,left,right",
            "--layer-size",
            "0x40",
            "--layer-exclusive",
            "40",
        ],
    );
    let sampler = Sampler::start(&s);
    let started = Instant::now();
    for round in 0..rounds {
        // Several windows open one after the other, as from the launcher.
        let apps: Vec<String> = (0..4).map(|i| format!("w{round}x{i}")).collect();
        for app in &apps {
            s.stub(app, &["--window", &format!("{app}=c84040")]);
        }
        // (Columns scrolled off the output are not drawn: mapped is enough.)
        for app in &apps {
            let id = app.clone();
            s.wait_for(&format!("{app} mapped"), move |st| window(st, &id).is_some());
        }
        // A terminal with a busy program.
        if let Ok(foot) = std::env::var("E2E_STALL_FOOT") {
            s.spawn_client(
                &format!("foot{round}"),
                &foot,
                &["-a", &format!("foot{round}"), "sh", "-c", "while :; do date; done"],
            );
            let id = format!("foot{round}");
            s.wait_for("the terminal shown", move |st| window(st, &id).is_some());
        }
        // The switcher, there and back.
        s.key(KEY_LEFTALT, true);
        s.key(KEY_TAB, true);
        s.key(KEY_TAB, false);
        s.wait_for("the switcher", |st| shells(st) >= 1);
        s.key(KEY_LEFTALT, false);
        s.wait_for("the switcher gone", |st| shells(st) == 0);
        // The overview, there and back.
        s.ipc().request("action toggle-overview");
        s.wait_for("the overview", |st| shells(st) >= super::frames::zoom_shells(1, 2));
        s.ipc().request("action toggle-overview");
        s.wait_for("the overview gone", |st| shells(st) == 0);
        // The window menu on the focused window's title, then Escape.
        let st = s.settle();
        if let Some(app) = apps
            .iter()
            .rev()
            .find(|a| window(&st, a).is_some_and(|w| w["focused"] == true))
        {
            let at = title(&st, app);
            s.click(at, BTN_RIGHT);
            s.settle();
            s.key(KEY_ESC, true);
            s.key(KEY_ESC, false);
        }
        // Half of them close.
        for app in apps.iter().step_by(2) {
            s.close_stub(app);
        }
    }
    let (longest, samples) = sampler.finish();
    let alive = s
        .metator
        .as_mut()
        .is_some_and(|m| m.try_wait().ok().flatten().is_none());
    let limen_log = std::fs::read_to_string(s.out.join("limen.log")).unwrap_or_default();
    eprintln!(
        "{rounds} rounds in {:.1} s: {samples} samples, the longest update open {} ms",
        started.elapsed().as_secs_f64(),
        longest.as_millis()
    );
    assert!(
        !limen_log.contains("did not finish an update in time"),
        "limen ended metator for an update not finished in time"
    );
    assert!(alive, "metator is gone");
    assert!(
        longest < LONGEST,
        "an update stayed open {} ms (at most {} ms)",
        longest.as_millis(),
        LONGEST.as_millis()
    );
}

/// A scene whose render does not answer (`METATOR_TEST_BREAK=KIND:hang`:
/// starting the overview's first surface and the first switcher each take 30 s)
/// holds no update open: the overview and the switcher open and close, and
/// a new window is shown with its frame while both still hang. Decided by
/// events, not by how fast a loaded machine is: the window must be framed
/// before metator logs that either hang ended (framing it takes updates
/// that finish, so none of them waited on a hung scene); no update was open
/// past metator's watchdog budget (2 s), as metator's own watchdog measured
/// each update (a sampler polling limen's `wm.in_update` could not tell two
/// updates in a row from one long one); and limen kept metator.
#[test]
fn a_scene_that_hangs_holds_no_update_open() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            outputs: None,
            name: "hang",
            limen_args: &[],
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env: &[("METATOR_TEST_BREAK", "zoom:hang,switcher:hang")],
        },
    );
    let out = s.out.clone();
    let logged = move |text: &str| {
        std::fs::read_to_string(out.join("metator.log"))
            .unwrap_or_default()
            .contains(text)
    };
    s.open_window("a", "c84040");
    let mut ipc = s.ipc();
    ipc.request("action toggle-overview");
    s.wait_for("the overview's scene to hang", |st| {
        shells(st) >= super::frames::zoom_shells(1, 2) && logged("this zoom scene hangs as it starts")
    });
    ipc.request("action toggle-overview");
    s.wait_for("the overview gone", |st| shells(st) == 0);
    s.key(KEY_LEFTALT, true);
    s.key(KEY_TAB, true);
    s.key(KEY_TAB, false);
    s.wait_for("the switcher's scene to hang", |st| {
        shells(st) == 1 && logged("this switcher scene hangs as it starts")
    });
    s.key(KEY_LEFTALT, false);
    s.wait_for("the switcher gone", |st| shells(st) == 0);
    s.open_window("b", "4060c8");
    let border = super::frames::expected(metator::chrome::geometry::Look::Border);
    s.wait_for("b framed", |st| super::frames::frame_of(st, "b") == Some(border));
    assert!(
        !logged("scene stopped hanging"),
        "b was framed only after a hung scene came back: the hang held it up"
    );
    let limen_log = std::fs::read_to_string(s.out.join("limen.log")).unwrap_or_default();
    assert!(
        !limen_log.contains("did not finish an update in time"),
        "limen ended metator for an update not finished in time"
    );
    assert!(
        s.metator
            .as_mut()
            .is_some_and(|m| m.try_wait().ok().flatten().is_none()),
        "metator is gone"
    );
    let metator_log = std::fs::read_to_string(s.out.join("metator.log")).unwrap_or_default();
    let stuck: Vec<&str> = metator_log
        .lines()
        .filter(|l| l.contains("watchdog: the update has been running"))
        .collect();
    assert!(stuck.is_empty(), "an update stayed open past 2 s: {stuck:?}");
}
