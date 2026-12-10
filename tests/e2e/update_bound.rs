//! How long metator keeps an update open, under the real limen with the real
//! scenes, on a slow renderer (found in a soak run: limen ended metator for an update
//! not finished in 10 s, right after a burst of 50 windows and a theme
//! change, on lavapipe at a load of 15 to 27).
//!
//! Each test reads how long metator's updates took from metator's own
//! watchdog (`watchdog: the update took N ms` for any above a quarter of its
//! 2 s budget, `has been running` once one passes it) and samples limen's
//! `wm.in_update` besides (which cannot tell two updates in a row from one
//! long one, so it is reported, not judged).
//!
//! `E2E_SLOW_WINDOWS` (default 16) says how many windows the slow-renderer
//! test opens; the soak's burst had 50.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::frames::{KEY_LEFTALT, KEY_TAB, expected, frame_of, setup};
use super::stall::Sampler;
use super::{BTN_LEFT, KEY_LEFTMETA, Session, Setup, rect, window};
use metator::chrome::geometry::Look;

const KEY_SPACE: u32 = 57;

/// The longest any update may take under a slow renderer: limen's limit is
/// 10 s; metator's budget, which its watchdog holds it to, is 2 s.
const BOUND: Duration = Duration::from_secs(2);

/// What metator's watchdog said: the longest update it reported (none
/// reported: under 500 ms) and every line saying one ran past its budget.
fn watchdog(out: &Path, log: &str) -> (Option<u64>, Vec<String>) {
    let text = std::fs::read_to_string(out.join(log)).unwrap_or_default();
    let mut longest = None;
    let mut stuck = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.split("watchdog: the update took ").nth(1)
            && let Some(ms) = rest.split(' ').next().and_then(|n| n.parse::<u64>().ok())
        {
            longest = longest.max(Some(ms));
        }
        if line.contains("watchdog: the update has been running") {
            stuck.push(line.chars().take(300).collect());
        }
    }
    (longest, stuck)
}

/// The window manager's live objects in limen (its debug state's `clients`).
fn wm_objects(state: &Value) -> u64 {
    state["clients"]
        .as_array()
        .and_then(|c| c.iter().find(|c| c["role"] == "wm"))
        .and_then(|c| c["objects"].as_u64())
        .unwrap_or(0)
}

/// A process's threads and open descriptors.
fn threads_and_fds(pid: u32) -> (usize, usize) {
    let count = |what: &str| {
        std::fs::read_dir(format!("/proc/{pid}/{what}"))
            .map(|d| d.count())
            .unwrap_or(0)
    };
    (count("task"), count("fd"))
}

fn count_in(out: &Path, log: &str, text: &str) -> usize {
    std::fs::read_to_string(out.join(log))
        .unwrap_or_default()
        .matches(text)
        .count()
}

fn victi_toml(font: &str, size: f64, accent: &str) -> String {
    format!(
        "version = 1\n[appearance]\nscheme = \"dark\"\naccent = \"{accent}\"\nfont = \"{font}\"\nfont_size = {size:.1}\n"
    )
}

impl Session {
    fn limen_ended_metator(&self) -> bool {
        std::fs::read_to_string(self.out.join("limen.log"))
            .unwrap_or_default()
            .contains("did not finish an update in time")
    }

    fn metator_alive(&mut self) -> bool {
        self.metator
            .as_mut()
            .is_some_and(|m| m.try_wait().ok().flatten().is_none())
    }

    fn write_theme(&self, text: &str) {
        std::fs::write(self.runtime.join("config/victi.toml"), text).unwrap();
    }

    /// Watches `secs` seconds without asking for a settled scene (a slow
    /// renderer may keep limen from settling): fails as soon as metator is
    /// gone.
    fn watch(&mut self, secs: u64) {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            let st = self.debug("state");
            if st["wm"]["bound"] != true || !self.metator_alive() {
                self.fail("limen let metator go");
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// A soak walk's steps replayed: a few framed windows in
/// stacking mode, 50 more opened at once and closed, while every scene's
/// first frame is 6.5 s late (`PLEAMAR_SLOW_FIRST_SHEET`, as on lavapipe at
/// the walk's load: "first frame 6503 ms ... 7135 ms after starting");
/// victi.toml rewritten with another accent, font and size; a window's
/// frame corner dragged. metator keeps its connection and no update runs
/// past its budget. Stopping the burst's scenes before their render took
/// their surfaces is what makes `embed · the render did not let go`
/// happen: the threads, descriptors and compositor objects metator has once
/// those renders are done are counted against those before the burst.
#[test]
fn a_burst_of_late_first_frames_and_a_theme_change_keeps_metator() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "u1-replay",
            config: "mode = \"stacking\"\n",
            scenes: Some(&scenes),
            files: &[("victi.toml", &victi_toml("Inter", 11.0, "#5b8def"))],
            env: &[("PLEAMAR_SLOW_FIRST_SHEET", "6500")],
            outputs: None,
            limen_args: &[],
        },
    );
    let full = expected(Look::Full);
    let own = ["a", "b", "c", "d"];
    for (i, app) in own.iter().enumerate() {
        s.stub(
            app,
            &[
                "--window",
                &format!("{app}={}", ["c84040", "4060c8", "40c860", "c8c840"][i]),
            ],
        );
    }
    s.wait_for("the windows framed", |st| {
        own.iter().all(|w| frame_of(st, w) == Some(full))
    });
    let pid = s.metator.as_ref().unwrap().id();
    // Every scene's thread done with: the counts to come back to.
    std::thread::sleep(Duration::from_secs(10));
    let before = threads_and_fds(pid);
    let objects_before = wm_objects(&s.settle());
    let sampler = Sampler::start(&s);

    // The burst: 50 windows at once, then all closed.
    let burst: Vec<String> = (0..50).map(|i| format!("burst{i}")).collect();
    for app in &burst {
        s.stub(app, &["--window", &format!("{app}=808080")]);
    }
    let names = burst.clone();
    s.wait_for("the burst mapped", move |st| {
        names.iter().all(|w| window(st, w).is_some())
    });
    for (_, child) in s.stubs.iter_mut().filter(|(n, _)| n.starts_with("burst")) {
        let _ = child.kill();
        let _ = child.wait();
    }
    s.stubs.retain(|(n, _)| !n.starts_with("burst"));
    let names = burst.clone();
    s.wait_for("the burst gone", move |st| {
        names.iter().all(|w| window(st, w).is_none())
    });

    // The theme, then a frame's corner dragged, at once.
    s.write_theme(&victi_toml("Noto Sans", 8.0, "#681de8"));
    std::thread::sleep(Duration::from_millis(1500));
    let st = s.debug("state");
    let [x, y, w, h] = rect(&st, "a");
    let corner = ((x + w + 3) as f64, (y + h + 3) as f64);
    s.drag(BTN_LEFT, corner, (corner.0 + 4.0, corner.1 + 173.0), 12);
    s.watch(20);
    let (longest_open, samples) = sampler.finish();

    // The renders of the burst's scenes let go of their surfaces in the
    // end: what metator holds goes back to what it held before.
    let until = Instant::now() + Duration::from_secs(60);
    let after = loop {
        let now = threads_and_fds(pid);
        if (now.0 <= before.0 + 2 && now.1 <= before.1 + 2) || Instant::now() > until {
            break now;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let objects_after = wm_objects(&s.settle());
    let let_go_late = count_in(&s.out, "metator.log", "did not let go of surface");
    let awaited = count_in(&s.out, "metator.log", "had not let go of");
    let (longest, stuck) = watchdog(&s.out, "metator.log");
    eprintln!(
        "replay: longest update metator reported {}, limen's in_update longest {} ms ({samples} samples); \
         `did not let go` {let_go_late} times, `had not let go` {awaited} times; \
         metator threads {} -> {}, descriptors {} -> {}; its objects in limen {objects_before} -> {objects_after}",
        longest.map_or("under 500 ms".into(), |ms| format!("{ms} ms")),
        longest_open.as_millis(),
        before.0,
        after.0,
        before.1,
        after.1,
    );
    assert!(
        !s.limen_ended_metator(),
        "limen ended metator for an update not finished in time"
    );
    assert!(s.metator_alive(), "metator is gone");
    assert_eq!(s.starts, 1, "metator was started again");
    assert!(stuck.is_empty(), "an update ran past metator's budget: {stuck:?}");
    assert!(
        after.0 <= before.0 + 2 && after.1 <= before.1 + 2,
        "metator kept threads or descriptors of the burst: threads {} -> {}, descriptors {} -> {}",
        before.0,
        after.0,
        before.1,
        after.1
    );
    assert!(
        objects_after <= objects_before + 4,
        "metator kept objects in limen: {objects_before} -> {objects_after}"
    );
}

/// The invariant: under a renderer slow enough that redrawing every frame
/// in one update takes many seconds (`METATOR_TEST_SLOW_RENDER_MS`: each
/// redraw in step paints 300 ms longer, one at a time in the process), no
/// update stays open past metator's budget (2 s) through a theme change that
/// resizes every frame, a rescale of the output and two mode changes. Before,
/// the theme change alone waited for the frames one after another (16
/// windows: about 5 s; 50: limen's 10 s).
#[test]
fn no_update_stays_open_long_under_a_slow_renderer() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let windows: usize = std::env::var("E2E_SLOW_WINDOWS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(16);
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "slow-renderer",
            config: "mode = \"stacking\"\n",
            scenes: Some(&scenes),
            files: &[("victi.toml", &victi_toml("Inter", 11.0, "#5b8def"))],
            env: &[("METATOR_TEST_SLOW_RENDER_MS", "300")],
            outputs: None,
            limen_args: &[],
        },
    );
    let names: Vec<String> = (0..windows).map(|i| format!("w{i}")).collect();
    for app in &names {
        s.stub(app, &["--window", &format!("{app}=4060c8")]);
    }
    let full = expected(Look::Full);
    let all = names.clone();
    s.wait_for("every window framed", move |st| {
        all.iter().all(|w| frame_of(st, w) == Some(full))
    });
    let sampler = Sampler::start(&s);
    let started = Instant::now();

    // A font size that makes the title bars taller: every frame is resized.
    s.write_theme(&victi_toml("Inter", 16.0, "#681de8"));
    let all = names.clone();
    s.wait_for("every frame restyled", move |st| {
        all.iter()
            .all(|w| frame_of(st, w).is_some_and(|(_, extra)| extra[1] > full.1[1]))
    });
    // The output rescaled: every frame drawn at the new scale.
    s.debug("output-set HEADLESS-1 1280x720@1.5");
    s.watch(4);
    s.settle();
    // Tiling and back.
    for _ in 0..2 {
        s.key(KEY_LEFTMETA, true);
        s.key(KEY_SPACE, true);
        s.key(KEY_SPACE, false);
        s.key(KEY_LEFTMETA, false);
        s.watch(4);
        s.settle();
    }
    // The switcher, there and back, while the frames may still be catching up.
    s.key(KEY_LEFTALT, true);
    s.key(KEY_TAB, true);
    s.key(KEY_TAB, false);
    s.key(KEY_LEFTALT, false);
    s.watch(2);
    let (longest_open, samples) = sampler.finish();
    let (longest, stuck) = watchdog(&s.out, "metator.log");
    eprintln!(
        "{windows} windows, slow renderer, {:.1} s: longest update metator reported {}; \
         limen's in_update longest {} ms ({samples} samples)",
        started.elapsed().as_secs_f64(),
        longest.map_or("under 500 ms".into(), |ms| format!("{ms} ms")),
        longest_open.as_millis()
    );
    assert!(
        !s.limen_ended_metator(),
        "limen ended metator for an update not finished in time"
    );
    assert!(s.metator_alive(), "metator is gone");
    assert!(stuck.is_empty(), "an update ran past metator's budget: {stuck:?}");
    assert!(
        longest.is_none_or(|ms| u128::from(ms) < BOUND.as_millis()),
        "an update took {longest:?} ms (at most {} ms)",
        BOUND.as_millis()
    );
}
