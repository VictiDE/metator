//! The second round of window management under the real headless limen,
//! with the real scenes (`VICTI_SCENES`, a victi-shell checkout): every
//! layout with 1, 3 and 6 windows, dragging in a list layout, and what came
//! after. Pictures go to the test's output folder (`target/tmp/e2e/<test>/`).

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
            limen_args: &[],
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

    // The shell's view of every window is where limen draws it: the
    // content inside the frame, the box with it.
    let state = ipc.request("state")["state"].clone();
    for w in state["windows"].as_array().unwrap() {
        let id = w["app_id"].as_str().unwrap();
        let content: Vec<i64> = w["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap())
            .collect();
        assert_eq!(content, rect(&st, id), "{id}: {w}");
        assert_eq!(w["visible"], true);
        let outer: Vec<i64> = w["rect"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap())
            .collect();
        assert!(outer[2] > content[2], "the frame is part of the box");
    }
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
            limen_args: &[],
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

    // The tabs are buttons: a press on the first shows b.
    let at = (bx as f64 + bw as f64 * 0.3, by as f64 - 16.0);
    s.click(at, BTN_LEFT);
    let st = s.wait_for("b shown", |st| visible(st, "b") && !visible(st, "c"));
    assert!(super::frames::focused(&st, "b"));
    assert_eq!(rect(&st, "b"), [bx, by, bw, bh]);
    s.picture("tabbed-column-first");
    // Focus moves between the tabs with up and down as well.
    act(&mut s, &mut ipc, "focus-down", |st| st["focus"]["app_id"] == "c");
    s.wait_for("c shown again", |st| visible(st, "c") && !visible(st, "b"));
}

#[test]
fn snapping_under_limen() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "snapping",
            limen_args: &[],
            outputs: None,
            config: "mode = \"stacking\"\n",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    background(&mut s);
    s.open_window("a", "c84040");
    s.open_window("b", "4060c8");
    let st = s.settle();
    let [x, y, w, _] = rect(&st, "b");
    // Hold b by its title bar and drag it against the left edge: the
    // drop hint shows the left half while the pointer is there.
    let from = (x as f64 + w as f64 / 3.0, y as f64 - 16.0);
    s.debug(&format!("pointer {} {}", from.0, from.1));
    s.settle();
    s.debug(&format!("button {BTN_LEFT} press"));
    s.settle();
    for i in 1..=10 {
        let t = f64::from(i) / 10.0;
        s.debug(&format!(
            "pointer {} {}",
            from.0 + (1.0 - from.0) * t,
            from.1 + (360.0 - from.1) * t
        ));
        s.settle();
    }
    s.wait_for("the hint", |st| super::frames::shells(st) >= 1);
    s.picture("snap-preview-left");
    s.debug(&format!("button {BTN_LEFT} release"));
    // The frame is part of the half: the content is the half less it.
    let content = |outer: [i64; 4]| {
        use metator::chrome::geometry::{Insets, Look, Metrics};
        let i = Insets::of(Look::Full, &Metrics::default());
        let (l, t, r, b) = (
            i64::from(i.left),
            i64::from(i.top),
            i64::from(i.right),
            i64::from(i.bottom),
        );
        [outer[0] + l, outer[1] + t, outer[2] - l - r, outer[3] - t - b]
    };
    s.wait_for("b on the left half", |st| rect(st, "b") == content([0, 0, 640, 720]));
    s.picture("snapped-left");

    // Super+Alt+Up: the top left quarter.
    let mut ipc = s.ipc();
    act(&mut s, &mut ipc, "snap-up", |_| true);
    s.wait_for("b in the top left quarter", |st| {
        rect(st, "b") == content([0, 0, 640, 360])
    });
    s.picture("snapped-top-left");
    // And back to where it was.
    act(&mut s, &mut ipc, "snap-right", |_| true);
    s.wait_for("b back", |st| rect(st, "b")[2] == w);

    // The top edge: maximized, previewed as the whole usable area.
    let st = s.settle();
    let [x, y, w, _] = rect(&st, "b");
    let from = (x as f64 + w as f64 / 3.0, y as f64 - 16.0);
    s.debug(&format!("pointer {} {}", from.0, from.1));
    s.settle();
    s.debug(&format!("button {BTN_LEFT} press"));
    s.settle();
    for i in 1..=10 {
        let t = f64::from(i) / 10.0;
        s.debug(&format!(
            "pointer {} {}",
            from.0 + (640.0 - from.0) * t,
            from.1 + (1.0 - from.1) * t
        ));
        s.settle();
    }
    s.wait_for("the hint", |st| super::frames::shells(st) >= 1);
    s.picture("snap-preview-maximize");
    s.debug(&format!("button {BTN_LEFT} release"));
    // Maximized, with its title bar (the way out again).
    s.wait_for("b maximized", |st| rect(st, "b") == content([0, 0, 1280, 720]));

    // a kept on top: above b although b has focus.
    act(&mut s, &mut ipc, "toggle-maximize", |_| true);
    act(&mut s, &mut ipc, "focus-left", |st| st["focus"]["app_id"] == "a");
    act(&mut s, &mut ipc, "toggle-always-on-top", |_| true);
    act(&mut s, &mut ipc, "focus-right", |st| st["focus"]["app_id"] == "b");
    let st = s.settle();
    let stack = |id: &str| window(&st, id).unwrap()["stack"].as_i64().unwrap();
    assert!(stack("a") > stack("b"), "a is drawn above b: {st}");
    s.picture("on-top");
}

/// The overview of every workspace (1280 by 720 at half size: the shown
/// workspace's tile from y 180 to 540, the next one's from about 588): a
/// window dragged onto the next workspace goes there, one dragged into the
/// gap between two makes a new workspace there, a click on a window leaves
/// and focuses it.
#[test]
fn the_overview_drags_windows_between_workspaces() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "overview",
            limen_args: &[],
            outputs: None,
            // A named workspace: its tile's label shows the name.
            config: "[[workspaces]]\nname = \"web\"\n",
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
    let counts = |ipc: &mut super::Ipc| -> Vec<u64> {
        ipc.request("state")["state"]["outputs"][0]["workspaces"]
            .as_array()
            .map(|w| w.iter().map(|w| w["windows"].as_u64().unwrap_or(0)).collect())
            .unwrap_or_default()
    };
    let wait_counts = |ipc: &mut super::Ipc, want: &[u64]| {
        let deadline = std::time::Instant::now() + super::TIMEOUT;
        loop {
            let now = counts(ipc);
            if now == want {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "workspaces {now:?}, not {want:?}");
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    };
    ipc.request("action toggle-overview");
    let open = |st: &Value| super::frames::shells(st) == super::frames::zoom_shells(1, 2) && rect(st, "a")[2] < 600;
    let st = s.wait_for("the overview", open);
    let centre = |st: &Value, id: &str| {
        let [x, y, w, h] = rect(st, id);
        ((x + w / 2) as f64, (y + h / 2) as f64)
    };

    // a onto the next workspace (the empty one): it goes there, a new empty
    // one after it.
    drag(&mut s, centre(&st, "a"), (640.0, 660.0), 12);
    s.picture("overview-drag");
    s.debug(&format!("button {BTN_LEFT} release"));
    wait_counts(&mut ipc, &[2, 1, 0]);

    // b into the gap between the two: a new workspace there.
    let st = s.settle();
    drag(&mut s, centre(&st, "b"), (640.0, 563.0), 12);
    s.picture("overview-drop-between");
    s.debug(&format!("button {BTN_LEFT} release"));
    wait_counts(&mut ipc, &[1, 1, 1, 0]);
    let st = s.settle();
    assert_eq!(
        super::frames::shells(&st),
        super::frames::zoom_shells(1, 4),
        "still in the overview, a tile more"
    );

    // A click on c leaves and focuses it.
    let st = s.wait_for("c drawn", |st| visible(st, "c"));
    s.click(centre(&st, "c"), BTN_LEFT);
    s.wait_for("the overview left, c focused", |st| {
        super::frames::shells(st) == 0 && super::frames::focused(st, "c")
    });
}

/// A drag with the left button from one point to another, in `steps`.
fn drag(s: &mut Session, from: (f64, f64), to: (f64, f64), steps: u32) {
    s.debug(&format!("pointer {} {}", from.0, from.1));
    s.settle();
    s.debug(&format!("button {BTN_LEFT} press"));
    s.settle();
    for i in 1..=steps {
        let t = f64::from(i) / f64::from(steps);
        s.debug(&format!(
            "pointer {} {}",
            from.0 + (to.0 - from.0) * t,
            from.1 + (to.1 - from.1) * t
        ));
        s.settle();
    }
}

/// The tabs of a tabbed column, a zone's preview and the overview with a
/// workspace's name and the drop target, in the light scheme and in high
/// contrast: pictures to look at, and the tabs and the preview must be on
/// screen.
#[test]
fn the_wm_scenes_follow_the_appearance() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    for (name, victi) in [
        ("appearance-light", "[appearance]\nscheme = \"light\"\n"),
        ("appearance-high-contrast", "[appearance]\nhigh_contrast = true\n"),
        (
            "appearance-high-contrast-light",
            "[appearance]\nscheme = \"light\"\nhigh_contrast = true\n",
        ),
    ] {
        let mut s = Session::start_with(
            &bin,
            Setup {
                name,
                limen_args: &[],
                outputs: None,
                config: "[[workspaces]]\nname = \"web\"\n",
                scenes: Some(&scenes),
                files: &[("victi.toml", victi)],
                env: &[],
            },
        );
        background(&mut s);
        for (id, colour) in &COLOURS[..3] {
            s.open_window(id, colour);
        }
        let mut ipc = s.ipc();
        // A tabbed column.
        act(&mut s, &mut ipc, "consume-into-column-left", |st| {
            st["outputs"][0]["workspaces"][0]["layout_state"]["count"] == 2
        });
        act(&mut s, &mut ipc, "toggle-tabbed-column", |st| {
            st["outputs"][0]["workspaces"][0]["layout_state"]["tabbed"] == true
        });
        s.wait_for("c tabbed", |st| !visible(st, "b") && visible(st, "c"));
        s.picture("tabbed-column");

        // A free window dragged against the left edge: the zone's preview.
        act(&mut s, &mut ipc, "set-mode stacking", |st| st["mode"] == "stacking");
        let st = s.settle();
        let [x, y, w, _] = rect(&st, "c");
        drag(&mut s, (x as f64 + w as f64 / 3.0, y as f64 - 16.0), (1.0, 360.0), 10);
        s.wait_for("the hint", |st| super::frames::shells(st) >= 1);
        s.picture("snap-preview");
        s.debug(&format!("button {BTN_LEFT} release"));
        s.settle();

        // The overview: a window over the next workspace's tile (the drop
        // target lit), then dropped there.
        act(&mut s, &mut ipc, "toggle-overview", |_| true);
        let st = s.wait_for("the overview", |st| {
            super::frames::shells(st) == super::frames::zoom_shells(1, 2) && rect(st, "a")[2] < 600
        });
        s.picture("overview");
        let [x, y, w, h] = rect(&st, "a");
        drag(&mut s, ((x + w / 2) as f64, (y + h / 2) as f64), (640.0, 660.0), 12);
        s.picture("overview-drop");
        s.debug(&format!("button {BTN_LEFT} release"));
        s.wait_for("a on the next workspace", |st| {
            super::frames::shells(st) == super::frames::zoom_shells(1, 3)
        });
        s.picture("overview-dropped");
    }
}
