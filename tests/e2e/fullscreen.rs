//! A fullscreen window and the ways to another one, under the real limen
//! (a user's report on 0.2.3: "from a fullscreen window it is
//! impossible to switch to another one; in scrolling the same"). Three
//! columns under a bar, the middle one fullscreen: focus-right shows and
//! focuses the neighbour with the bar back, and focus-left makes the
//! fullscreen window cover the output again; Alt+Tab to another window
//! shows that window over it; a three-finger swipe scrolls past it and
//! back; a restart keeps it as it was. Checked by limen's own state (rects,
//! the stacking order, the keyboard's focus, the bar hidden or not) and by
//! the pixels of a screenshot.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::frames::{KEY_LEFTALT, KEY_TAB, focused, setup, shells, shells_shown};
use super::{Session, Setup, bar_hidden, binaries, rect, window};

const RED: [u8; 3] = [0xd0, 0x30, 0x30];
const BLUE: [u8; 3] = [0x30, 0x50, 0xd0];
const GREEN: [u8; 3] = [0x30, 0xb0, 0x50];
const SCREEN: [i64; 4] = [0, 0, 1280, 720];
/// Under a 32 pixel bar.
const USABLE: [i64; 4] = [0, 32, 1280, 688];

fn hex(c: [u8; 3]) -> String {
    format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn stack(state: &Value, app_id: &str) -> i64 {
    window(state, app_id).and_then(|w| w["stack"].as_i64()).unwrap_or(-1)
}

fn inside(r: [i64; 4], area: [i64; 4]) -> bool {
    r[0] >= area[0] && r[1] >= area[1] && r[0] + r[2] <= area[0] + area[2] && r[1] + r[3] <= area[1] + area[3]
}

/// The window covers the output: whole, on top, focused, the bar hidden.
fn covers(state: &Value, app_id: &str, others: &[&str]) -> bool {
    rect(state, app_id) == SCREEN
        && focused(state, app_id)
        && bar_hidden(state)
        && others.iter().all(|o| stack(state, app_id) > stack(state, o))
}

/// The window is focused and on the screen under the bar, the bar shown.
/// (That nothing covers it is what the screen shows: `shown_at_centre`.
/// The fullscreen column beside it may be above it in limen's order,
/// after a restart: it is cut to its own column, which `rect` does not
/// say.)
fn seen(state: &Value, app_id: &str) -> bool {
    focused(state, app_id)
        && window(state, app_id).is_some_and(|w| w["visible"] == true)
        && inside(rect(state, app_id), USABLE)
        && !bar_hidden(state)
}

/// The RGB pixel at a point of a screenshot.
fn pixel(path: &Path, at: (i64, i64)) -> [u8; 3] {
    let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().expect("a PNG");
    let mut buf = vec![0; reader.output_buffer_size().expect("a size")];
    let info = reader.next_frame(&mut buf).expect("a picture");
    let channels = info.color_type.samples();
    let i = (at.1 as usize * info.width as usize + at.0 as usize) * channels;
    [buf[i], buf[i + 1], buf[i + 2]]
}

/// What the screen shows at the middle of a window's rectangle.
fn shown_at_centre(s: &mut Session, name: &str, of: [i64; 4]) -> [u8; 3] {
    s.settle();
    std::thread::sleep(Duration::from_millis(500));
    s.settle();
    let path = s.out.join(format!("{name}.png"));
    s.debug(&format!("screenshot {}", path.display()));
    pixel(&path, (of[0] + of[2] / 2, of[1] + of[3] / 2))
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 8)
}

/// A bar, three columns (a, b, c), b fullscreen and focused.
fn fullscreen_middle(s: &mut Session) {
    s.stub(
        "bar",
        &[
            "--layer",
            "bar=202020",
            "--layer-anchor",
            "top,left,right",
            "--layer-size",
            "0x32",
            "--layer-exclusive",
            "32",
        ],
    );
    s.wait_for("the bar", |st| st["output"]["usable_area"][1] == 32);
    s.open_window("a", &hex(RED));
    s.open_window("b", &hex(BLUE));
    s.open_window("c", &hex(GREEN));
    let mut ipc = s.ipc();
    ipc.request("action focus-left");
    s.wait_for("b focused", |st| focused(st, "b"));
    ipc.request("action toggle-fullscreen");
    s.wait_for("b over the output", |st| covers(st, "b", &["a", "c"]));
}

/// metator ends and starts again, after its state file was written (a
/// moment after the last change, `resume_file::DEBOUNCE`).
fn restart(s: &mut Session) {
    s.settle();
    std::thread::sleep(Duration::from_millis(600));
    s.stop_metator(libc::SIGTERM);
    s.spawn_metator();
}

fn fullscreen_in_state(ipc: &mut super::Ipc, id: &str) -> bool {
    let state = ipc.request("state");
    state["state"]["windows"]
        .as_array()
        .and_then(|ws| ws.iter().find(|w| w["app_id"] == id))
        .is_some_and(|w| w["fullscreen"] == true)
}

#[test]
fn fullscreen_then_focus_right_shows_the_neighbour_and_back_is_fullscreen() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "fullscreen-keys",
            limen_args: &[],
            outputs: None,
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    fullscreen_middle(&mut s);
    let mut ipc = s.ipc();
    let blue = shown_at_centre(&mut s, "fullscreen", SCREEN);
    assert!(near(blue, BLUE), "b fills the screen: {blue:?}");

    // focus-right: c is shown and focused, the bar back; b stays
    // fullscreen in its column.
    ipc.request("action focus-right");
    let st = s.wait_for("c seen", |st| seen(st, "c"));
    assert!(fullscreen_in_state(&mut ipc, "b"), "b stays fullscreen");
    let green = shown_at_centre(&mut s, "focus-right", rect(&st, "c"));
    assert!(near(green, GREEN), "c is what the screen shows: {green:?}");

    // focus-left: b covers the output again.
    ipc.request("action focus-left");
    s.wait_for("b over the output again", |st| covers(st, "b", &["a", "c"]));
    let blue = shown_at_centre(&mut s, "back", SCREEN);
    assert!(near(blue, BLUE), "{blue:?}");

    // A restart keeps it so (I-R3), and keeps c shown when focus is there.
    drop(ipc);
    restart(&mut s);
    s.wait_for("b over the output after a restart", |st| covers(st, "b", &["a", "c"]));
    let blue = shown_at_centre(&mut s, "restarted", SCREEN);
    assert!(near(blue, BLUE), "{blue:?}");
    let mut ipc = s.ipc();
    ipc.request("action focus-right");
    let st = s.wait_for("c seen", |st| seen(st, "c"));
    let green = shown_at_centre(&mut s, "restarted-right", rect(&st, "c"));
    assert!(near(green, GREEN), "{green:?}");
    drop(ipc);
    restart(&mut s);
    let st = s.wait_for("c seen after a restart", |st| seen(st, "c"));
    let green = shown_at_centre(&mut s, "restarted-again", rect(&st, "c"));
    assert!(near(green, GREEN), "{green:?}");
    let mut ipc = s.ipc();
    assert!(fullscreen_in_state(&mut ipc, "b"), "b still fullscreen");
    ipc.request("action focus-left");
    s.wait_for("b over the output", |st| covers(st, "b", &["a", "c"]));
    let blue = shown_at_centre(&mut s, "back-again", SCREEN);
    assert!(near(blue, BLUE), "{blue:?}");
}

#[test]
fn fullscreen_then_alt_tab_shows_the_window_picked() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "fullscreen-switcher",
            limen_args: &[],
            outputs: None,
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    fullscreen_middle(&mut s);
    // Alt+Tab: the switcher over the fullscreen window, the window before
    // b (c, focused last before it) picked when Alt comes up.
    s.key(KEY_LEFTALT, true);
    s.key(KEY_TAB, true);
    s.key(KEY_TAB, false);
    s.wait_for("the switcher", |st| shells(st) == 1 && shells_shown(st));
    s.key(KEY_LEFTALT, false);
    let st = s.wait_for("c picked and seen", |st| shells(st) == 0 && seen(st, "c"));
    let mut ipc = s.ipc();
    assert!(fullscreen_in_state(&mut ipc, "b"), "b stays fullscreen in its column");
    let green = shown_at_centre(&mut s, "picked", rect(&st, "c"));
    assert!(near(green, GREEN), "{green:?}");
    // Alt+Tab back to b: over the output again.
    s.key(KEY_LEFTALT, true);
    s.key(KEY_TAB, true);
    s.key(KEY_TAB, false);
    s.wait_for("the switcher", |st| shells(st) == 1 && shells_shown(st));
    s.key(KEY_LEFTALT, false);
    s.wait_for("b over the output", |st| {
        shells(st) == 0 && covers(st, "b", &["a", "c"])
    });
}

#[test]
fn fullscreen_then_a_swipe_scrolls_past_it_and_back() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!("skipping: {why}"));
            return;
        }
    };
    let mut s = Session::start(&bin, "fullscreen-swipe");
    fullscreen_middle(&mut s);
    // Three fingers to the left, flicked: on to c.
    s.debug("gesture swipe begin 3");
    for _ in 0..10 {
        s.debug("gesture swipe update -60 0");
    }
    s.debug("gesture swipe end");
    let st = s.wait_for("c seen", |st| seen(st, "c"));
    let mut ipc = s.ipc();
    assert!(fullscreen_in_state(&mut ipc, "b"));
    let green = shown_at_centre(&mut s, "swiped", rect(&st, "c"));
    assert!(near(green, GREEN), "{green:?}");
    // And back to the right by about the half of b out of view, let go at
    // rest (no speed: the nearest rest, b whole): b over the output again.
    s.debug("gesture swipe begin 3");
    for _ in 0..8 {
        s.debug("gesture swipe update 80 0");
    }
    std::thread::sleep(Duration::from_millis(300));
    s.debug("gesture swipe end");
    s.wait_for("b over the output", |st| covers(st, "b", &["a", "c"]));
    let blue = shown_at_centre(&mut s, "swiped-back", SCREEN);
    assert!(near(blue, BLUE), "{blue:?}");
}

/// The soak's finding (`victi-soak loop fullscreen 60 --seed 967`): a free
/// window (floating in tiling mode, any window in stacking mode) made
/// fullscreen, then a new window opens and takes focus. The new window is
/// what the screen shows at its middle (before, the fullscreen window was
/// stacked over it), the bar is back, and the fullscreen window still is.
#[test]
fn a_new_window_over_a_free_fullscreen_window_is_seen() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    for (name, config, floating) in [
        ("fullscreen-floating-new", "", true),
        ("fullscreen-stacking-new", "mode = \"stacking\"\n", false),
    ] {
        let mut s = Session::start_with(
            &bin,
            Setup {
                name,
                limen_args: &[],
                outputs: None,
                config,
                scenes: Some(&scenes),
                files: &[],
                env: &[],
            },
        );
        s.stub(
            "bar",
            &[
                "--layer",
                "bar=202020",
                "--layer-anchor",
                "top,left,right",
                "--layer-size",
                "0x32",
                "--layer-exclusive",
                "32",
            ],
        );
        s.wait_for("the bar", |st| st["output"]["usable_area"][1] == 32);
        s.open_window("a", &hex(RED));
        s.open_window("b", &hex(BLUE));
        let mut ipc = s.ipc();
        if floating {
            ipc.request("action toggle-floating");
            s.settle();
        }
        ipc.request("action toggle-fullscreen");
        s.wait_for("b over the output", |st| covers(st, "b", &["a"]));
        s.open_window("c", &hex(GREEN));
        let st = s.wait_for("c focused, the bar back", |st| {
            focused(st, "c") && window(st, "c").is_some_and(|w| w["visible"] == true) && !bar_hidden(st)
        });
        assert!(fullscreen_in_state(&mut ipc, "b"), "{name}: b still fullscreen");
        assert!(stack(&st, "c") > stack(&st, "b"), "{name}: c above b");
        let green = shown_at_centre(&mut s, "new", rect(&st, "c"));
        assert!(
            near(green, GREEN),
            "{name}: the new window is what the screen shows: {green:?}"
        );
        // Back to b: it covers the output again.
        let state = ipc.request("state");
        let id = state["state"]["windows"]
            .as_array()
            .and_then(|ws| ws.iter().find(|w| w["app_id"] == "b"))
            .and_then(|w| w["id"].as_str())
            .expect("b's id")
            .to_owned();
        ipc.request(&format!("action focus-window {id}"));
        s.wait_for("b over the output again", |st| covers(st, "b", &["a", "c"]));
    }
}
