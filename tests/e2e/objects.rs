//! What metator keeps in the compositor, under the real limen with the real
//! scenes, counted by limen itself (its debug state's `clients`: every
//! client's live objects, in all and the ten interfaces with the most).
//!
//! - One `wl_registry` on metator's connection: the scenes' runtime binds
//!   its globals through metator's own registry (`Host::with_globals`)
//!   instead of making a second one, which limen would keep for as long as
//!   the connection lives (the protocol cannot destroy a registry).
//! - Nothing grows with use: no more objects after 200 frames opened and
//!   closed, or after 50 rounds of the switcher, the overview and the
//!   window menu, than after the first few.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::frames::{KEY_ESC, KEY_LEFTALT, KEY_TAB, frame_of, menu_popup, setup, shells, title};
use super::{BTN_RIGHT, Session, Setup, window};

/// metator's entry in limen's `clients`.
fn wm_entry(state: &Value) -> Value {
    state["clients"]
        .as_array()
        .and_then(|c| c.iter().find(|c| c["role"] == "wm"))
        .cloned()
        .unwrap_or_else(|| panic!("no window manager among the clients: {}", state["clients"]))
}

/// The objects in all and by interface (the ten with the most).
fn counts(entry: &Value) -> (u64, Vec<(String, u64)>) {
    let total = entry["objects"].as_u64().unwrap_or(0);
    let interfaces = entry["interfaces"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|i| (i[0].as_str().unwrap_or("").to_owned(), i[1].as_u64().unwrap_or(0)))
                .collect()
        })
        .unwrap_or_default();
    (total, interfaces)
}

/// How many `wl_registry` objects there are at most: the count when the
/// interface is among the ten listed, else no more than the tenth's (the
/// list is sorted by count, most first).
fn registries_at_most(entry: &Value) -> u64 {
    let (_, interfaces) = counts(entry);
    match interfaces.iter().find(|(n, _)| n == "wl_registry") {
        Some((_, n)) => *n,
        None if interfaces.len() < 10 => 0,
        None => interfaces.last().map_or(0, |(_, n)| *n),
    }
}

impl Session {
    /// metator's connection has one registry. limen lists the ten
    /// interfaces with the most objects: when `wl_registry` is not among
    /// them it has no more than the tenth, which says it exactly when the
    /// tenth has one (metator always has its own registry). So this is
    /// asked where few interfaces have more than one object: with no
    /// window.
    fn one_registry(&mut self, when: &str) {
        let entry = wm_entry(&self.settle());
        let (_, interfaces) = counts(&entry);
        let listed = interfaces.iter().any(|(n, _)| n == "wl_registry");
        let at_most = registries_at_most(&entry);
        if at_most != 1 || (!listed && interfaces.len() == 10 && interfaces[9].1 != 1) {
            self.fail(&format!(
                "{when}: metator's connection has {at_most} registries at most, or it cannot be told: {entry}"
            ));
        }
    }

    /// No more than one registry while windows are open: listed with more
    /// than one it would be among the ten (a registry a surface, as a
    /// graphics driver's swapchain makes them, would be).
    fn no_registry_more(&mut self, when: &str) {
        let entry = wm_entry(&self.settle());
        let (_, interfaces) = counts(&entry);
        if interfaces.iter().any(|(n, c)| n == "wl_registry" && *c != 1) {
            self.fail(&format!("{when}: more than one registry: {entry}"));
        }
    }

    /// Waits until metator has no more objects than `expected` again
    /// (scenes let go of their surfaces on their own threads, a little
    /// after they stop, so a count taken in passing may hold one that is
    /// going): what they are then.
    fn objects_back_to(&mut self, expected: u64) -> (u64, Vec<(String, u64)>) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let now = counts(&wm_entry(&self.settle()));
            if now.0 <= expected || Instant::now() > deadline {
                return now;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn start(name: &'static str) -> Option<Session> {
    let (bin, scenes) = setup()?;
    Some(Session::start_with(
        &bin,
        Setup {
            name,
            limen_args: &[],
            outputs: None,
            // Free windows: frames with title bars, for the menu.
            config: "[[rules]]\napp_id = \"*\"\nfloating = true\nsize = [320, 200]\n",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    ))
}

#[test]
fn frames_opened_and_closed_leave_nothing_behind() {
    let Some(mut s) = start("objects-frames") else {
        return;
    };
    s.one_registry("at start");
    // Four windows at a time, opened and closed: 200 frames in all. The
    // first rounds make what is made once (the first frame's buffers and
    // their pool, the graphics driver's objects).
    let round = |s: &mut Session, r: usize| {
        let apps: Vec<String> = (0..4).map(|i| format!("f{r}x{i}")).collect();
        for app in &apps {
            s.stub(app, &["--window", &format!("{app}=c84040")]);
        }
        for app in &apps {
            let id = app.clone();
            s.wait_for(&format!("{app} framed"), move |st| {
                window(st, &id).is_some_and(|w| w["visible"] == true) && frame_of(st, &id).is_some()
            });
        }
        if r == 0 {
            s.no_registry_more("with four frames");
        }
        for app in &apps {
            s.close_stub(app);
        }
    };
    for r in 0..3 {
        round(&mut s, r);
    }
    let (baseline, by_interface) = counts(&wm_entry(&s.settle()));
    eprintln!("after 12 frames: {baseline} objects, {by_interface:?}");
    for r in 3..50 {
        round(&mut s, r);
    }
    let (after, now) = s.objects_back_to(baseline);
    eprintln!("after 200 frames: {after} objects, {now:?}");
    if after > baseline {
        s.fail(&format!(
            "200 frames opened and closed left {after} objects (were {baseline}): {now:?}, were {by_interface:?}"
        ));
    }
    s.one_registry("after 200 frames");
}

#[test]
fn the_switcher_the_overview_and_the_menu_leave_nothing_behind() {
    let Some(mut s) = start("objects-shells") else {
        return;
    };
    s.one_registry("at start");
    s.open_window("a", "c84040");
    s.open_window("b", "4060c8");
    s.wait_for("the frames", |st| {
        frame_of(st, "a").is_some() && frame_of(st, "b").is_some()
    });
    let cycle = |s: &mut Session| {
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
        let app = ["a", "b"]
            .into_iter()
            .find(|a| window(&st, a).is_some_and(|w| w["focused"] == true))
            .expect("a focused window");
        s.click(title(&st, app), BTN_RIGHT);
        s.wait_for("the menu", move |st| menu_popup(st, app).is_some());
        s.key(KEY_ESC, true);
        s.key(KEY_ESC, false);
        s.wait_for("the menu closed", move |st| menu_popup(st, app).is_none());
    };
    for _ in 0..2 {
        cycle(&mut s);
    }
    let (baseline, by_interface) = counts(&wm_entry(&s.settle()));
    eprintln!("after 2 rounds: {baseline} objects, {by_interface:?}");
    for _ in 2..50 {
        cycle(&mut s);
    }
    let (after, now) = s.objects_back_to(baseline);
    eprintln!("after 50 rounds: {after} objects, {now:?}");
    if after > baseline {
        s.fail(&format!(
            "50 rounds of the switcher, the overview and the menu left {after} objects (were {baseline}): \
             {now:?}, were {by_interface:?}"
        ));
    }
    s.no_registry_more("after 50 rounds");
    s.close_stub("a");
    s.close_stub("b");
    s.one_registry("after 50 rounds, the windows closed");
}
