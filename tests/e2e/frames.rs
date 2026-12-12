//! Frames, the window menu, the switcher and the overview, drawn by scaena
//! inside metator, under the real headless limen. Pictures go to the test's
//! output folder (`target/tmp/e2e/frames/`).
//!
//! Positions are worked out with metator's own frame geometry
//! (`metator::chrome::geometry`), so the test points where the frame scene
//! draws a button only if the scene and metator agree.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use metator::chrome::geometry::{self, Button, ButtonLayout, Look, Metrics};
use metator::geom::Size;
use serde_json::Value;

use super::{BTN_LEFT, BTN_RIGHT, Binaries, KEY_LEFTMETA, Session, Setup, binaries, content, rect, window};

pub(super) const KEY_LEFTALT: u32 = 56;
pub(super) const KEY_TAB: u32 = 15;
pub(super) const KEY_ESC: u32 = 1;

fn scenes() -> Result<PathBuf, String> {
    match std::env::var_os("VICTI_SCENES").map(PathBuf::from) {
        Some(dir) if dir.join("wm/frame/frame.scn").is_file() => Ok(dir),
        Some(dir) => Err(format!("VICTI_SCENES={} has no wm/frame/frame.scn", dir.display())),
        None => Err("VICTI_SCENES is not set".into()),
    }
}

pub(super) fn setup() -> Option<(Binaries, PathBuf)> {
    match binaries().and_then(|b| Ok((b, scenes()?))) {
        Ok(found) => Some(found),
        Err(why) => {
            crate::skip::skipped(format_args!("skipping the frames' end-to-end test: {why}"));
            None
        }
    }
}

/// Every window's decoration, and how much larger than the content it is.
pub(super) fn frame_of(state: &Value, app_id: &str) -> Option<([i64; 2], [i64; 2])> {
    let w = window(state, app_id)?;
    let d = w["decorations"].as_array()?.first()?;
    let c = [w["content"][0].as_i64()?, w["content"][1].as_i64()?];
    let size = [d["size"][0].as_i64()?, d["size"][1].as_i64()?];
    let offset = [d["offset"][0].as_i64()?, d["offset"][1].as_i64()?];
    Some((offset, [size[0] - c[0], size[1] - c[1]]))
}

/// The frame a look gives: (offset, extra size), from metator's geometry.
pub(super) fn expected(look: Look) -> ([i64; 2], [i64; 2]) {
    let m = Metrics::default();
    let p = geometry::placement(look, &m, Size::new(100, 100));
    (
        [p.offset.x.into(), p.offset.y.into()],
        [i64::from(p.size.w) - 100, i64::from(p.size.h) - 100],
    )
}

/// The centre of a title bar button on screen.
fn button(state: &Value, app_id: &str, which: Button) -> (f64, f64) {
    let [x, y, w, h] = rect(state, app_id);
    let (cx, cy) = geometry::button_centre(
        Look::Full,
        &Metrics::default(),
        &ButtonLayout::default(),
        Size::new(w as i32, h as i32),
        which,
    )
    .expect("a titled frame has the button");
    (x as f64 + cx, y as f64 + cy)
}

/// A point of the title bar, away from the buttons.
pub(super) fn title(state: &Value, app_id: &str) -> (f64, f64) {
    let [x, y, w, _] = rect(state, app_id);
    let m = Metrics::default();
    (x as f64 + w as f64 / 3.0, y as f64 - f64::from(m.title) / 2.0)
}

pub(super) fn focused(state: &Value, app_id: &str) -> bool {
    window(state, app_id).is_some_and(|w| w["focused"] == true)
}

pub(super) fn shells(state: &Value) -> usize {
    state["shells"].as_array().map_or(0, Vec::len)
}

/// How many shell surfaces the overview of every workspace has open: a
/// backdrop and an overlay on each of `outputs` outputs and a tile for each
/// of their `workspaces` workspaces in all (one empty at the end of each).
pub(super) fn zoom_shells(outputs: usize, workspaces: usize) -> usize {
    2 * outputs + workspaces
}

/// The size of the window menu, a popup of a window's frame, if one is
/// shown.
pub(super) fn menu_popup(state: &Value, app_id: &str) -> Option<[i64; 2]> {
    let w = window(state, app_id)?;
    let p = w["decorations"].as_array()?.first()?["popups"].as_array()?.first()?;
    let size = [p["size"][0].as_i64()?, p["size"][1].as_i64()?];
    (size[0] > 0 && size[1] > 0).then_some(size)
}

/// The views (live thumbnails) shown, by window id.
pub(super) fn views_shown(state: &Value) -> usize {
    state["views"]
        .as_array()
        .map_or(0, |v| v.iter().filter(|v| v["visible"] == true).count())
}

/// One of metator's shell surfaces has the keyboard (the overview's overlay
/// takes it only once its first picture is on screen: keys before that go
/// to the focused window).
pub(super) fn shell_focused(state: &Value) -> bool {
    state["shells"]
        .as_array()
        .is_some_and(|s| s.iter().any(|s| s["focused"] == true))
}

/// Every shell surface has a frame on screen.
pub(super) fn shells_shown(state: &Value) -> bool {
    state["shells"]
        .as_array()
        .is_some_and(|s| s.iter().all(|s| s["visible"] == true))
}

impl Session {
    /// How many frames metator has logged as not redrawn in their update.
    pub(super) fn late_frames(&self) -> usize {
        let log = std::fs::read_to_string(self.out.join("metator.log")).unwrap_or_default();
        log.lines()
            .filter(|l| l.contains("frame of window") && (l.contains("TimedOut") || l.contains("Late")))
            .count()
    }

    pub(super) fn picture(&mut self, name: &str) {
        self.settle();
        // limen settles before a scene's own fade has ended.
        std::thread::sleep(Duration::from_millis(400));
        self.settle();
        let path = self.out.join(format!("{name}.png"));
        self.debug(&format!("screenshot {}", path.display()));
        eprintln!("picture: {}", path.display());
    }

    pub(super) fn click(&mut self, at: (f64, f64), button: u32) {
        self.debug(&format!("pointer {} {}", at.0, at.1));
        self.settle();
        self.debug(&format!("button {button} press"));
        self.debug(&format!("button {button} release"));
    }

    pub(super) fn key(&mut self, code: u32, press: bool) {
        self.debug(&format!("key {code} {}", if press { "press" } else { "release" }));
    }

    /// Drags with a button from one point to another in steps, the way a
    /// hand does (each step a few pixels).
    pub(super) fn drag(&mut self, button: u32, from: (f64, f64), to: (f64, f64), steps: u32) {
        self.debug(&format!("pointer {} {}", from.0, from.1));
        self.settle();
        self.debug(&format!("button {button} press"));
        self.settle();
        for i in 1..=steps {
            let t = f64::from(i) / f64::from(steps);
            let p = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            self.debug(&format!("pointer {} {}", p.0, p.1));
            self.settle();
        }
        // A hand rests a moment before it lets go.
        std::thread::sleep(Duration::from_millis(100));
        self.settle();
        self.debug(&format!("button {button} release"));
        self.settle();
    }
}

#[test]
fn frames_under_limen() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let theme = std::env::var("E2E_THEME").unwrap_or_default().replace("\\n", "\n");
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "frames",
            limen_args: &[],
            outputs: None,
            config: "",
            scenes: Some(&scenes),
            files: &[("victi.toml", &theme)],
            env: &[],
        },
    );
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
    s.open_window("a", "c84040");
    s.open_window("b", "4060c8");

    // Tiled: a thin border round each window, part of its slot: the two
    // windows and their borders fill the columns as the windows did alone.
    let border = expected(Look::Border);
    let st = s.wait_for("tiled frames", |st| {
        frame_of(st, "a") == Some(border) && frame_of(st, "b") == Some(border)
    });
    assert!(focused(&st, "b") && !focused(&st, "a"));
    assert_eq!(
        rect(&st, "a"),
        [10, 10, 624, 700],
        "columns of 636 less the borders: {st}"
    );
    s.picture("tiled");

    // Stacking: a title bar with the buttons; the frame is part of the box
    // the window had, so the content shrinks by the title bar.
    let full = expected(Look::Full);
    let mut ipc = s.ipc();
    ipc.request("action set-mode stacking");
    let st = s.wait_for("titled frames", |st| {
        frame_of(st, "a") == Some(full) && frame_of(st, "b") == Some(full) && content(st, "b")[1] == 670
    });
    assert_eq!(rect(&st, "b")[..2], [646, 40]);
    s.picture("stacking");

    // A resize with Super + right drag: every state limen reports has the
    // frame at its window's size, while both change.
    let [x, y, w, h] = rect(&st, "b");
    let from = ((x + w - 30) as f64, (y + h - 30) as f64);
    s.key(KEY_LEFTMETA, true);
    s.debug(&format!("pointer {} {}", from.0, from.1));
    s.settle();
    s.debug(&format!("button {BTN_RIGHT} press"));
    s.settle();
    let late_before = s.late_frames();
    let mut states = 0;
    let mut apart = Vec::new();
    let mut sizes = std::collections::BTreeSet::new();
    let started = Instant::now();
    for i in 1..=24 {
        let p = (from.0 - f64::from(i) * 9.0, from.1 - f64::from(i) * 7.0);
        s.debug(&format!("pointer {} {}", p.0, p.1));
        let until = Instant::now() + Duration::from_millis(120);
        while Instant::now() < until {
            let st = s.debug("state");
            states += 1;
            let Some((_, extra)) = frame_of(&st, "b") else {
                panic!("b lost its frame: {st}");
            };
            sizes.insert(content(&st, "b"));
            if extra != full.1 {
                let b = window(&st, "b").unwrap();
                apart.push(format!(
                    "content {} frame {}",
                    b["content"], b["decorations"][0]["size"]
                ));
            }
        }
    }
    s.debug(&format!("button {BTN_RIGHT} release"));
    s.key(KEY_LEFTMETA, false);
    // A frame that missed its update catches up at the next one.
    s.wait_for("the frame at the window's size", |st| {
        frame_of(st, "b").unwrap().1 == full.1
    });
    let st = s.settle();
    let late = s.late_frames() - late_before;
    eprintln!(
        "resize: {states} states in {} ms, {} window sizes, {} states with frame and window apart, {late} frames late",
        started.elapsed().as_millis(),
        sizes.len(),
        apart.len(),
    );
    // A frame can only be out of step if it missed its update (metator logs
    // it): limen shows a window's held buffer after 300 ms anyway. On
    // software rendering under this load that happens; on a GPU it must not.
    assert!(
        apart.is_empty() || late > 0,
        "frame and window apart with no late frame: {apart:?}"
    );
    assert!(sizes.len() >= 5, "the window was resized: {sizes:?}");
    let resized = rect(&st, "b");

    // A drag on the title bar moves the window exactly as far as the pointer.
    let t = title(&st, "b");
    s.drag(BTN_LEFT, t, (t.0 - 120.0, t.1 + 50.0), 12);
    let st = s.settle();
    assert_eq!(
        rect(&st, "b"),
        [resized[0] - 120, resized[1] + 50, resized[2], resized[3]]
    );

    // The frame's left edge has the resize cursor (cursor shapes on the
    // window manager's socket); the title bar the arrow.
    let [x, y, w, h] = rect(&st, "b");
    let edge = ((x - 4) as f64, (y + h / 2) as f64);
    s.debug(&format!("pointer {} {}", edge.0, edge.1));
    let cursor = s.wait_for("the resize cursor", |st| {
        st["cursor"].as_str().is_some_and(|c| c.contains("resize"))
    });
    eprintln!("cursor on the left edge: {}", cursor["cursor"]);
    // A drag on the frame's left edge resizes from there.
    s.drag(BTN_LEFT, edge, (edge.0 - 40.0, edge.1), 8);
    let st = s.settle();
    let after = rect(&st, "b");
    assert_eq!((after[0], after[2]), (x - 40, w + 40), "{st}");
    assert_eq!(after[1], y);

    // Double click on the title bar: maximized (with its title bar: the
    // way out again), then back.
    let t = title(&st, "b");
    // As one double click (no settle between the clicks: see maximize.rs).
    super::maximize::double_click(&mut s, t);
    let st = s.wait_for("b maximized", |st| {
        rect(st, "b") == [2, 32, 1276, 686] && frame_of(st, "b") == Some(full)
    });
    assert_eq!(frame_of(&st, "b"), Some(full), "a maximized window keeps its title bar");
    ipc.request("action toggle-maximize");
    s.wait_for("b restored", |st| rect(st, "b") == after);

    // A right click on the title bar opens the window menu, a popup of the
    // frame with a grab: it has the keyboard (Escape closes it), and a
    // click anywhere else dismisses it.
    let st = s.settle();
    s.click(title(&st, "b"), BTN_RIGHT);
    let st = s.wait_for("the window menu", |st| menu_popup(st, "b").is_some());
    assert_eq!(shells(&st), 0, "the menu is a popup, not a shell surface");
    s.picture("menu");
    s.key(KEY_ESC, true);
    s.key(KEY_ESC, false);
    s.wait_for("the menu to close", |st| {
        menu_popup(st, "b").is_none() && focused(st, "b")
    });
    let st = s.settle();
    s.click(title(&st, "b"), BTN_RIGHT);
    let st = s.wait_for("the window menu again", |st| menu_popup(st, "b").is_some());
    // The desktop (the background layer), away from both windows and
    // their frames.
    let clear = |p: &(f64, f64)| {
        ["a", "b"].iter().all(|w| {
            let [x, y, w, h] = rect(&st, w);
            let m = 60.0;
            p.0 < x as f64 - m || p.0 > (x + w) as f64 + m || p.1 < y as f64 - m || p.1 > (y + h) as f64 + m
        })
    };
    let desktop = [
        (1270.0, 710.0),
        (1270.0, 10.0),
        (10.0, 710.0),
        (640.0, 712.0),
        (10.0, 10.0),
    ]
    .into_iter()
    .find(clear)
    .expect("some of the desktop is bare");
    s.click(desktop, BTN_LEFT);
    s.wait_for("the menu dismissed", |st| {
        menu_popup(st, "b").is_none() && focused(st, "b")
    });

    // Alt+Tab: the switcher lists the windows, releasing Alt focuses a.
    s.key(KEY_LEFTALT, true);
    s.key(KEY_TAB, true);
    s.key(KEY_TAB, false);
    // Each row with a live thumbnail of its window.
    s.wait_for("the switcher", |st| {
        shells(st) == 1 && shells_shown(st) && views_shown(st) == 2
    });
    s.picture("switcher");
    s.key(KEY_LEFTALT, false);
    s.wait_for("a focused by the switcher", |st| shells(st) == 0 && focused(st, "a"));

    // The overview: every workspace zoomed out (a and b on the first, an
    // empty one after it), each window at half its size where the layout
    // has it, about the output's middle; a click on one leaves, focusing it.
    ipc.request("action toggle-overview");
    let before = (rect(&st, "a"), rect(&st, "b"));
    let half = |r: [i64; 4]| {
        [
            (1280.0 / 4.0 + r[0] as f64 / 2.0).round() as i64,
            (720.0 / 4.0 + r[1] as f64 / 2.0).round() as i64,
            r[2] / 2,
            r[3] / 2,
        ]
    };
    let near = |a: [i64; 4], b: [i64; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 2);
    let st = s.wait_for("the overview", |st| {
        shells(st) == zoom_shells(1, 2)
            && shells_shown(st)
            && near(rect(st, "a"), half(before.0))
            && near(rect(st, "b"), half(before.1))
    });
    assert!(rect(&st, "a")[2] < content(&st, "a")[0]);
    s.picture("overview");
    let [x, y, w, h] = rect(&st, "b");
    s.click(((x + w / 2) as f64, (y + h / 2) as f64), BTN_LEFT);
    let st = s.wait_for("b picked", |st| shells(st) == 0 && focused(st, "b"));
    assert_eq!(rect(&st, "b"), after, "back where it was, at full scale");

    // Super+Tab and Escape at once, before the overview's overlay can hold
    // the keyboard: the overview leaves (found in a soak run, where the Escape
    // reached the focused window and the overview stayed open).
    s.key(KEY_LEFTMETA, true);
    s.key(KEY_TAB, true);
    s.key(KEY_TAB, false);
    s.key(KEY_LEFTMETA, false);
    s.key(KEY_ESC, true);
    s.key(KEY_ESC, false);
    // It did open (metator says when it closes) and is closed for good.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let open = ipc.request("state")["state"]["overlays"]["overview"]["open"] == true;
        if !open {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the overview still open 5 s after an Escape right after Super+Tab"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(
        ipc.request("state")["state"]["overlays"]["overview"]["open"],
        false,
        "the overview opened again"
    );
    s.wait_for("the overview's surfaces gone, b where it was", |st| {
        shells(st) == 0 && rect(st, "b") == after
    });

    // The close button closes the window.
    let close = button(&st, "a", Button::Close);
    s.click(close, BTN_LEFT);
    s.wait_for("a closed", |st| window(st, "a").is_none());
    s.picture("closed");
}

/// Whether every shell surface lies in `area` (x, y, width, height).
fn shells_inside(state: &Value, area: [i64; 4]) -> bool {
    state["shells"].as_array().is_some_and(|shells| {
        shells.iter().all(|s| {
            let r: Vec<i64> = (0..4)
                .map(|i| s["rect"][i].as_f64().unwrap_or(-1.0).round() as i64)
                .collect();
            r[0] >= area[0] && r[1] >= area[1] && r[0] + r[2] <= area[0] + area[2] && r[1] + r[3] <= area[1] + area[3]
        })
    })
}

/// Two outputs (the second at scale 1.5): frames on both, and the switcher
/// and the overview on the focused output only.
#[test]
fn frames_switcher_and_overview_on_two_outputs() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            env: &[],
            name: "frames-outputs",
            limen_args: &[],
            outputs: Some("1280x720,1920x1080@1.5"),
            config: "",
            scenes: Some(&scenes),
            files: &[],
        },
    );
    const LEFT: [i64; 4] = [0, 0, 1280, 720];
    const RIGHT: [i64; 4] = [1280, 0, 1280, 720];
    let mut ipc = s.ipc();
    s.open_window("a", "c84040");
    ipc.request("action focus-output-right");
    s.wait_for("HEADLESS-2 focused", |_| true);
    std::thread::sleep(Duration::from_millis(200));
    s.open_window("b", "4060c8");
    s.open_window("c", "40c860");
    let border = expected(Look::Border);
    let st = s.wait_for("framed on both outputs", |st| {
        ["a", "b", "c"].iter().all(|w| frame_of(st, w) == Some(border))
    });
    let inside = |st: &Value, app: &str, area: [i64; 4]| {
        let [x, y, w, h] = rect(st, app);
        x >= area[0] && x + w <= area[0] + area[2] && y >= area[1] && y + h <= area[1] + area[3]
    };
    assert!(
        inside(&st, "a", LEFT) && inside(&st, "b", RIGHT) && inside(&st, "c", RIGHT),
        "{st}"
    );
    s.picture("frames");
    let layout = s.out.join("frames-layout.png");
    s.debug(&format!("screenshot-layout {} 1", layout.display()));
    let right = s.out.join("frames-HEADLESS-2.png");
    s.debug(&format!("screenshot {} HEADLESS-2", right.display()));

    // Alt+Tab on HEADLESS-2: its windows, on HEADLESS-2.
    s.key(KEY_LEFTALT, true);
    s.key(KEY_TAB, true);
    s.key(KEY_TAB, false);
    let st = s.wait_for("the switcher", |st| {
        shells(st) == 1 && shells_shown(st) && views_shown(st) == 2
    });
    assert!(
        shells_inside(&st, RIGHT),
        "the switcher is not on HEADLESS-2: {}",
        st["shells"]
    );
    s.debug(&format!(
        "screenshot {} HEADLESS-2",
        s.out.join("switcher-HEADLESS-2.png").display()
    ));
    s.key(KEY_LEFTALT, false);
    s.wait_for("the switcher gone", |st| shells(st) == 0);

    // The overview: each output's workspaces zoomed out on that output (two
    // each: one with windows, an empty one after it), every window on its
    // own output, at half its size.
    let before = rect(&st, "a");
    ipc.request("action toggle-overview");
    let st = s.wait_for("the overview", |st| {
        shells(st) == zoom_shells(2, 4) && shells_shown(st) && rect(st, "a")[2] <= before[2] / 2 + 1
    });
    let across = |r: &Value, area: [i64; 4]| {
        let (x, w) = (
            r[0].as_f64().unwrap_or(-1.0).round() as i64,
            r[2].as_f64().unwrap_or(0.0).round() as i64,
        );
        x >= area[0] && x + w <= area[0] + area[2]
    };
    assert!(
        st["shells"]
            .as_array()
            .is_some_and(|sh| sh.iter().all(|s| across(&s["rect"], LEFT) || across(&s["rect"], RIGHT))),
        "an overview surface across both outputs: {}",
        st["shells"]
    );
    assert!(inside(&st, "a", LEFT) && inside(&st, "b", RIGHT) && inside(&st, "c", RIGHT));
    s.debug(&format!(
        "screenshot {} HEADLESS-2",
        s.out.join("overview-HEADLESS-2.png").display()
    ));
    ipc.request("action toggle-overview");
    s.wait_for("the overview gone, a where it was", |st| {
        shells(st) == 0 && rect(st, "a") == before
    });
}
