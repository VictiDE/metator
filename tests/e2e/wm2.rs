//! The second round of window management under the real headless limen,
//! with the real scenes (`VICTI_SCENES`; for the tabbed column and the
//! overview's filter, a copy with the scenes this repository proposes in
//! `scenes-proposed/` laid over victi-shell's): every layout with 1, 3 and
//! 6 windows, dragging in a list layout, and what came after. Pictures go
//! to the test's output folder (`target/tmp/e2e/<test>/`).

use serde_json::Value;

use super::frames::setup;
use super::{BTN_LEFT, Session, Setup, rect, window};

const COLOURS: [(&str, &str); 6] = [
    ("a", "c84040"),
    ("b", "4060c8"),
    ("c", "40a060"),
    ("d", "c89a30"),
    ("e", "8a50c0"),
    ("f", "30a0b0"),
];

fn visible(state: &Value, app_id: &str) -> bool {
    window(state, app_id).is_some_and(|w| w["visible"] == true)
}

fn overlap(a: [i64; 4], b: [i64; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

/// Runs an action from the shell's socket and waits until metator's state
/// says `done`, then until limen has settled.
pub(super) fn act(s: &mut Session, ipc: &mut super::Ipc, action: &str, done: impl Fn(&Value) -> bool) -> Value {
    ipc.request(&format!("action {action}"));
    let deadline = std::time::Instant::now() + super::TIMEOUT;
    loop {
        let state = ipc.request("state")["state"].clone();
        if done(&state) {
            s.settle();
            return state;
        }
        if std::time::Instant::now() > deadline {
            s.fail(&format!("{action}: metator's state never got there: {state}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn set_layout(s: &mut Session, ipc: &mut super::Ipc, layout: &str) {
    act(s, ipc, &format!("set-layout {layout}"), |st| st["layout"] == layout);
}

fn background(s: &mut Session) {
    s.stub(
        "bg",
        &[
            "--layer",
            "bg=203040",
            "--pattern",
            "showcase",
            "--layer-layer",
            "background",
            "--layer-anchor",
            "top,left,right,bottom",
        ],
    );
}

#[test]
fn every_layout_with_one_three_and_six_windows() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "layouts",
            outputs: None,
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    background(&mut s);
    let mut ipc = s.ipc();
    let mut open = 0;
    for n in [1, 3, 6] {
        while open < n {
            let (id, colour) = COLOURS[open];
            // New windows open in columns; the layout is set again below.
            set_layout(&mut s, &mut ipc, "columns");
            s.open_window(id, colour);
            open += 1;
        }
        let ids: Vec<&str> = COLOURS[..n].iter().map(|(id, _)| *id).collect();
        for layout in ["columns", "master-stack", "monocle", "grid", "spiral", "dwindle"] {
            set_layout(&mut s, &mut ipc, layout);
            let shown = |st: &Value| ids.iter().filter(|id| visible(st, id)).count();
            let want = if layout == "monocle" { 1 } else { n };
            let st = s.wait_for(&format!("{layout} with {n}"), |st| shown(st) == want);
            // Every shown window on the screen, none over another (the
            // columns of six go past the screen's edge).
            let rects: Vec<[i64; 4]> = ids
                .iter()
                .filter(|id| visible(&st, id))
                .map(|id| rect(&st, id))
                .collect();
            for (i, a) in rects.iter().enumerate() {
                if layout != "columns" {
                    assert!(
                        a[0] >= 0 && a[1] >= 0 && a[0] + a[2] <= 1280 && a[1] + a[3] <= 720,
                        "{layout} with {n}: {a:?} off the screen"
                    );
                }
                for b in &rects[i + 1..] {
                    assert!(!overlap(*a, *b), "{layout} with {n}: {a:?} over {b:?}");
                }
            }
            if layout == "monocle" {
                assert!(visible(&st, ids[n - 1]), "the focused window is the one shown");
            }
            s.picture(&format!("layout-{layout}-{n}"));
        }
    }

    // Dragging in a grid: the first window (top left) dropped on the last
    // cell (bottom right) takes it.
    set_layout(&mut s, &mut ipc, "grid");
    let st = s.wait_for("the grid", |st| visible(st, "a") && visible(st, "f"));
    let [ax, ay, aw, ah] = rect(&st, "a");
    let [fx, fy, fw, fh] = rect(&st, "f");
    let from = ((ax + aw / 2) as f64, (ay + ah / 2) as f64);
    let to = ((fx + fw / 2) as f64, (fy + fh / 2) as f64);
    s.key(super::KEY_LEFTMETA, true);
    s.drag(BTN_LEFT, from, to, 12);
    s.key(super::KEY_LEFTMETA, false);
    let st = s.wait_for("a in f's cell", |st| rect(st, "a")[..2] == [fx, fy]);
    assert_eq!(rect(&st, "b")[..2], [ax, ay], "b moved up to the first cell");
    s.picture("layout-grid-dragged");
}

/// Whether the scenes have what `scenes-proposed/` adds (the frame's tabs).
fn proposed(scenes: &std::path::Path) -> bool {
    std::fs::read_to_string(scenes.join("wm/frame/frame.scn")).is_ok_and(|s| s.contains("frame.tabs"))
}

#[test]
fn a_tabbed_column_under_limen() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "tabbed",
            outputs: None,
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    background(&mut s);
    for (id, colour) in &COLOURS[..3] {
        s.open_window(id, colour);
    }
    let mut ipc = s.ipc();
    // c joins b's column; the column becomes tabbed: b is hidden, c has a
    // title bar.
    act(&mut s, &mut ipc, "consume-into-column-left", |st| {
        st["outputs"][0]["workspaces"][0]["layout_state"]["count"] == 2
    });
    act(&mut s, &mut ipc, "toggle-tabbed-column", |st| {
        st["outputs"][0]["workspaces"][0]["layout_state"]["tabbed"] == true
    });
    let full = super::frames::expected(metator::chrome::geometry::Look::Full);
    let st = s.wait_for("c tabbed", |st| {
        !visible(st, "b") && visible(st, "c") && super::frames::frame_of(st, "c") == Some(full)
    });
    let [bx, by, bw, bh] = rect(&st, "c");
    assert!(bh > 600 && bw > 600, "the whole column: {:?}", rect(&st, "c"));
    s.picture("tabbed-column");

    // With the proposed frame scene the tabs are buttons: a press on the
    // first shows b.
    if proposed(&scenes) {
        let at = (bx as f64 + bw as f64 * 0.3, by as f64 - 16.0);
        s.click(at, BTN_LEFT);
        let st = s.wait_for("b shown", |st| visible(st, "b") && !visible(st, "c"));
        assert!(super::frames::focused(&st, "b"));
        assert_eq!(rect(&st, "b"), [bx, by, bw, bh]);
        s.picture("tabbed-column-first");
    } else {
        eprintln!("the scenes have no tabs (not the proposed frame scene): the click is not tried");
    }
    // Focus moves between the tabs with up and down as well.
    act(&mut s, &mut ipc, "focus-down", |st| st["focus"]["app_id"] == "c");
    s.wait_for("c shown again", |st| visible(st, "c") && !visible(st, "b"));
}
