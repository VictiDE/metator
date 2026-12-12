//! What the complete session showed wrong when it first ran with real
//! programs, under the real limen with the real scenes: a new window shown
//! for a moment without its frame, a scene whose render failed never coming
//! back, the bar above the overview.

use std::io::BufReader;
use std::path::Path;

use metator::chrome::geometry::Look;
use serde_json::Value;

use super::frames::{expected, frame_of, setup, shells, shells_shown, zoom_shells};
use super::{Session, Setup, window};

const BACKGROUND: [u8; 3] = [0x20, 0x30, 0x40];
const WINDOW: [u8; 3] = [0xc8, 0x40, 0x40];

/// An RGB picture.
struct Picture {
    w: usize,
    h: usize,
    rgb: Vec<[u8; 3]>,
}

impl Picture {
    fn read(path: &Path) -> Picture {
        let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut decoder = png::Decoder::new(BufReader::new(file));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().expect("a PNG");
        let mut buf = vec![0; reader.output_buffer_size().expect("a size")];
        let info = reader.next_frame(&mut buf).expect("a picture");
        let channels = info.color_type.samples();
        let rgb = buf[..info.buffer_size()]
            .chunks(channels)
            .map(|p| [p[0], p[1], p[2]])
            .collect();
        Picture {
            w: info.width as usize,
            h: info.height as usize,
            rgb,
        }
    }

    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        self.rgb[y * self.w + x]
    }

    /// The box of the pixels of exactly this colour.
    fn bounds_of(&self, colour: [u8; 3]) -> Option<(usize, usize, usize, usize)> {
        let mut b: Option<(usize, usize, usize, usize)> = None;
        for y in 0..self.h {
            for x in 0..self.w {
                if self.at(x, y) == colour {
                    b = Some(match b {
                        None => (x, y, x, y),
                        Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                    });
                }
            }
        }
        b
    }
}

/// Every frame limen drew while a window opened: none shows the window
/// without its frame (the frame's border just outside the window's left,
/// right and bottom edges, which on a bare background would be that
/// background).
#[test]
fn a_new_window_never_shows_without_its_frame() {
    no_window_shows_without_its_frame("first-frame", &[]);
}

/// I-T4 on a loaded machine, made certain: every update that waits for
/// frames is 400 ms late after its wait (`METATOR_TEST_SLOW_UPDATE_MS`, past
/// the 300 ms limen gave an update to answer for a new window's first
/// buffer) and every frame takes 350 ms to paint
/// (`METATOR_TEST_SLOW_RENDER_MS`, past the frame wait). Before the fix every
/// new window was shown bare: its node was shown in the update it opened in,
/// before it had a picture, so limen showed its first buffer when the hold
/// ran out, before the update that drew its frame had finished.
#[test]
fn a_new_window_never_shows_without_its_frame_on_a_loaded_machine() {
    no_window_shows_without_its_frame(
        "first-frame-loaded",
        &[
            ("METATOR_TEST_SLOW_UPDATE_MS", "400"),
            ("METATOR_TEST_SLOW_RENDER_MS", "350"),
        ],
    );
}

fn no_window_shows_without_its_frame(name: &'static str, env: &'static [(&'static str, &'static str)]) {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            outputs: None,
            name,
            limen_args: &[],
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env,
        },
    );
    s.stub(
        "bg",
        &[
            "--layer",
            "bg=203040",
            "--layer-layer",
            "background",
            "--layer-anchor",
            "top,left,right,bottom",
        ],
    );
    s.settle();
    let border = expected(Look::Border);
    let mut checked = 0;
    let mut apart = Vec::new();
    for (round, app) in ["a", "b", "c"].iter().enumerate() {
        s.debug("record-frames");
        s.stub(app, &["--window", &format!("{app}=c84040")]);
        let id = app.to_string();
        s.wait_for(&format!("{app} framed"), |st| {
            frame_of(st, &id) == Some(border) && window(st, &id).is_some_and(|w| w["visible"] == true)
        });
        let dir = s.out.join(format!("frames-{round}"));
        let reply = s.debug(&format!("recorded-frames {}", dir.display()));
        for f in reply["frames"].as_array().unwrap() {
            let path = Path::new(f["path"].as_str().unwrap());
            let p = Picture::read(path);
            // The window just opened is the only one of its colour on
            // screen once the others are closed (below).
            let Some((x0, y0, x1, y1)) = p.bounds_of(WINDOW) else {
                continue;
            };
            checked += 1;
            let mid = (y0 + y1) / 2;
            let around = [
                (x0.checked_sub(1), Some(mid)),
                (Some(x1 + 1).filter(|x| *x < p.w), Some(mid)),
                (Some((x0 + x1) / 2), Some(y1 + 1).filter(|y| *y < p.h)),
            ];
            for (x, y) in around {
                if let (Some(x), Some(y)) = (x, y)
                    && p.at(x, y) == BACKGROUND
                {
                    apart.push(format!(
                        "{} (window {x0},{y0}..{x1},{y1}: bare at {x},{y})",
                        path.display()
                    ));
                    break;
                }
            }
        }
        s.close_stub(app);
    }
    eprintln!(
        "{checked} recorded frames showed a new window; {} without its frame",
        apart.len()
    );
    assert!(checked > 0, "no recorded frame showed the windows");
    assert!(apart.is_empty(), "a window showed without its frame: {apart:#?}");
}

/// The first frame's scene and the overview's first surface (its backdrop) are broken on
/// purpose (`METATOR_TEST_BREAK`, their render fails as it did under load
/// on software Vulkan): both are started again, the frame drawn, the
/// backdrop shown. On the GPU only the backdrop is broken: a frame paints
/// into dmabufs of its own there, and the impossible size would reach limen
/// as a buffer it cannot import (a protocol error that ends metator's
/// connection) instead of failing in the render.
#[test]
fn a_scene_whose_render_fails_is_started_again() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            outputs: None,
            name: "revive",
            limen_args: &[],
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env: &[(
                "METATOR_TEST_BREAK",
                if super::gpu_hardware() { "zoom" } else { "frame,zoom" },
            )],
        },
    );
    s.open_window("a", "c84040");
    let border = expected(Look::Border);
    s.wait_for("a framed again", |st| frame_of(st, "a") == Some(border));
    s.ipc().request("action toggle-overview");
    // Its backdrop, a tile for each of the two workspaces, its overlay.
    let st = s.wait_for("the overview, backdrop, tiles and overlay", |st| {
        shells(st) == zoom_shells(1, 2) && shells_shown(st)
    });
    s.picture("revived-overview");
    let log = std::fs::read_to_string(s.out.join("metator.log")).unwrap();
    // (The error goes on over several lines.)
    let stopped = log.lines().filter(|l| l.contains("chrome: the scene of the")).count();
    let frame_broke = log
        .lines()
        .any(|l| l.contains("chrome: the scene of the frame of window"));
    assert!(
        frame_broke || super::gpu_hardware(),
        "the frame broke on lavapipe:\n{log}"
    );
    assert!(
        stopped > usize::from(frame_broke),
        "each break was started again: {stopped}\n{log}"
    );
    assert!(log.contains("chrome: the scene of the overview on output"), "{log}");
    assert_eq!(st["shells"].as_array().map(Vec::len), Some(zoom_shells(1, 2)));
}

fn hidden(st: &Value, namespace: &str) -> bool {
    st["layers"]
        .as_array()
        .and_then(|l| l.iter().find(|l| l["namespace"] == namespace))
        .unwrap_or_else(|| panic!("no layer {namespace}"))["hidden"]
        == true
}

/// The overview keeps the bar (the top layer) and notifications (the
/// overlay layer) above it, at their size: only the workspaces zoom out.
#[test]
fn the_overview_keeps_the_bar_and_the_notifications() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            outputs: None,
            name: "overview-layers",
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
            "bar=00ff00",
            "--layer-anchor",
            "top,left,right",
            "--layer-size",
            "0x32",
            "--layer-exclusive",
            "32",
            "--layer",
            "notes=ffaa00",
            "--layer-layer",
            "overlay",
            "--layer-anchor",
            "top,right",
            "--layer-size",
            "300x80",
        ],
    );
    s.open_window("a", "c84040");
    let layer = |st: &Value, namespace: &str| {
        st["layers"]
            .as_array()
            .and_then(|l| l.iter().find(|l| l["namespace"] == namespace))
            .map(|l| l["rect"].clone())
    };
    let before = s.settle();
    let mut ipc = s.ipc();
    ipc.request("action toggle-overview");
    let st = s.wait_for("the overview", |st| shells(st) == zoom_shells(1, 2) && shells_shown(st));
    assert!(!hidden(&st, "bar"), "the bar stays above the overview");
    assert!(!hidden(&st, "notes"), "notifications stay above it");
    assert_eq!(layer(&st, "bar"), layer(&before, "bar"), "the bar keeps its size");
    s.picture("overview-layers");
    ipc.request("action toggle-overview");
    let st = s.wait_for("the overview gone", |st| shells(st) == 0);
    assert!(!hidden(&st, "bar"), "the bar is there after it");
}
