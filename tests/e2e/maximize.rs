//! A maximized window under a bar, with frames: what a user's first
//! session showed wrong ("after a double click on the title I can no longer
//! move the window: the title went up behind the top bar"). A maximized
//! window fills exactly its output's usable area (never under the bar)
//! and keeps its title bar there, so the mouse always has a way out: a
//! double click restores the window where it was, a drag on the title takes
//! it out of the maximized state under the pointer. Only fullscreen covers
//! the bar.

use metator::chrome::geometry::{Insets, Look, Metrics};
use metator::geom::IRect;
use serde_json::Value;

use super::frames::{expected, frame_of, setup, title};
use super::{BTN_LEFT, KEY_LEFTMETA, Session, Setup, bar_hidden, rect, window};

const KEY_M: u32 = 50;
const BAR: i64 = 40;
/// The usable area of limen's 1280 × 720 headless output under the bar.
const AREA: [i64; 4] = [0, BAR, 1280, 720 - BAR];

/// The content of a window whose frame (`look`) fills `outer`.
fn content_in(look: Look, outer: [i64; 4]) -> [i64; 4] {
    let r = Insets::of(look, &Metrics::default()).inner_rect(IRect::new(
        outer[0] as i32,
        outer[1] as i32,
        outer[2] as i32,
        outer[3] as i32,
    ));
    [r.x, r.y, r.w, r.h].map(i64::from)
}

fn start(name: &str, config: &str) -> Option<Session> {
    let (bin, scenes) = setup()?;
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
            "bar=00ff00",
            "--layer-anchor",
            "top,left,right",
            "--layer-size",
            "0x40",
            "--layer-exclusive",
            "40",
        ],
    );
    Some(s)
}

/// Two clicks in quick succession (no waiting between them: under load a
/// settle between the clicks could outlast the scene's double click).
pub(super) fn double_click(s: &mut Session, at: (f64, f64)) {
    s.debug(&format!("pointer {} {}", at.0, at.1));
    s.settle();
    for _ in 0..2 {
        s.debug(&format!("button {BTN_LEFT} press"));
        s.debug(&format!("button {BTN_LEFT} release"));
    }
}

/// The window's frame has its title bar (drawn round its present size).
fn titled(st: &Value, app: &str) -> bool {
    frame_of(st, app) == Some(expected(Look::Full))
}

/// The title bar is wholly on screen below the bar: its top edge is the
/// usable area's.
fn title_below_bar(st: &Value, app: &str) -> bool {
    let [_, y, _, _] = rect(st, app);
    let top = y - i64::from(Metrics::default().title);
    top >= BAR && frame_of(st, app) == Some(expected(Look::Full))
}

#[test]
fn a_maximized_free_window_keeps_its_title_bar_below_the_bar() {
    let Some(mut s) = start("maximize-free", "mode = \"stacking\"\n") else {
        return;
    };
    s.open_window("a", "c84040");
    let full = Some(expected(Look::Full));
    let st = s.wait_for("a titled", |st| frame_of(st, "a") == full);
    let before = rect(&st, "a");
    let maximized = content_in(Look::Full, AREA);

    // A double click on the title: the usable area, the title bar on it.
    double_click(&mut s, title(&st, "a"));
    let st = s.wait_for("a maximized", |st| {
        window(st, "a").is_some_and(|w| w["moving"] == false)
            && rect(st, "a") != before
            && (rect(st, "a") != maximized || titled(st, "a"))
    });
    eprintln!(
        "maximized: content {:?}, frame {:?}",
        rect(&st, "a"),
        frame_of(&st, "a")
    );
    assert_eq!(rect(&st, "a"), maximized, "the usable area with the title bar on it");
    assert!(title_below_bar(&st, "a"), "the title bar under the bar: {st}");
    assert!(!bar_hidden(&st), "a maximized window does not hide the bar");
    s.picture("maximized-free");

    // Again: exactly where it was.
    double_click(&mut s, title(&st, "a"));
    let st = s.wait_for("a restored", |st| rect(st, "a") == before && titled(st, "a"));
    assert!(title_below_bar(&st, "a"));

    // Super+M maximizes too; a drag on the title takes the window out of
    // it, with its own size, under the pointer.
    s.key(KEY_LEFTMETA, true);
    s.key(KEY_M, true);
    s.key(KEY_M, false);
    s.key(KEY_LEFTMETA, false);
    let st = s.wait_for("a maximized by Super+M", |st| {
        rect(st, "a") == maximized && titled(st, "a")
    });
    let from = title(&st, "a");
    let to = (from.0 + 30.0, from.1 + 200.0);
    s.drag(BTN_LEFT, from, to, 12);
    let st = s.wait_for("a out of the maximized state", |st| rect(st, "a")[2..] == before[2..]);
    let [x, y, w, _] = rect(&st, "a");
    let title_y = y - i64::from(Metrics::default().title);
    assert!(
        (x as f64) <= to.0 && to.0 <= (x + w) as f64 && (title_y as f64) <= to.1 && to.1 <= y as f64,
        "the title is under the pointer at {to:?}: {:?}",
        rect(&st, "a")
    );

    // Dragged to the top edge: maximized, below the bar.
    let from = title(&st, "a");
    s.drag(BTN_LEFT, from, (640.0, 1.0), 12);
    let st = s.wait_for("a snapped to the top", |st| {
        rect(st, "a") == maximized && titled(st, "a")
    });
    assert!(title_below_bar(&st, "a"));

    // Fullscreen alone covers the bar.
    let mut ipc = s.ipc();
    ipc.request("action toggle-fullscreen");
    // (On software Vulkan the frame's redraw may come an update later.)
    let st = s.wait_for("a fullscreen", |st| {
        rect(st, "a") == [0, 0, 1280, 720] && frame_of(st, "a").map(|f| f.1) == Some([0, 0])
    });
    assert!(bar_hidden(&st));
    assert_eq!(
        frame_of(&st, "a").map(|f| f.1),
        Some([0, 0]),
        "no frame when fullscreen"
    );
    ipc.request("action toggle-fullscreen");
    let st = s.wait_for("a maximized again", |st| rect(st, "a") == maximized && titled(st, "a"));
    assert!(!bar_hidden(&st) && title_below_bar(&st, "a"));

    // The bar goes (the shell restarts it): the usable area is the whole
    // output, and the maximized window fills it; back, it makes room again.
    s.close_stub("bar");
    s.wait_for("a over the whole output", |st| {
        rect(st, "a") == content_in(Look::Full, [0, 0, 1280, 720])
    });
    s.stub(
        "bar",
        &[
            "--layer",
            "bar=00ff00",
            "--layer-anchor",
            "top,left,right",
            "--layer-size",
            "0x40",
            "--layer-exclusive",
            "40",
        ],
    );
    let st = s.wait_for("a under the bar again", |st| {
        rect(st, "a") == maximized && titled(st, "a")
    });
    assert!(title_below_bar(&st, "a"));
}

#[test]
fn a_maximized_tiled_window_with_titles_keeps_its_title_bar() {
    let Some(mut s) = start("maximize-tiled", "[frames]\ntiled = \"title\"\n") else {
        return;
    };
    s.open_window("a", "c84040");
    s.open_window("b", "4060c8");
    let full = Some(expected(Look::Full));
    let st = s.wait_for("titled tiles", |st| {
        frame_of(st, "a") == full && frame_of(st, "b") == full && window(st, "b").unwrap()["focused"] == true
    });
    let before = rect(&st, "b");
    // In tiling mode a maximized window's column takes the usable area's
    // whole width (inside the outer gaps), above the others.
    double_click(&mut s, title(&st, "b"));
    let st = s.wait_for("b maximized", |st| {
        rect(st, "b")[2] > before[2] && window(st, "b").is_some_and(|w| w["moving"] == false) && titled(st, "b")
    });
    let [x, y, w, h] = rect(&st, "b");
    assert!(title_below_bar(&st, "b"), "{st}");
    assert!(
        x >= 0 && x + w <= 1280 && y + h <= 720,
        "inside the output: {:?}",
        [x, y, w, h]
    );
    double_click(&mut s, title(&st, "b"));
    s.wait_for("b back in its column", |st| rect(st, "b") == before && titled(st, "b"));
}
