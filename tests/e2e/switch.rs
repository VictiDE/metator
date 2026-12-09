//! Switching workspace, drawn: two outputs, a window on each of two
//! workspaces of the left one. Every frame limen draws while the shown
//! workspace changes is kept (`record-frames`): the outgoing and incoming
//! windows move as one sheet (some frames show both, neither of them
//! anywhere but on the left output), the right output does not change, and
//! once it has arrived limen draws nothing more (no frames at rest). With
//! `workspace = "none"` in limen.toml, no frame shows both.

use std::path::Path;
use std::time::{Duration, Instant};

use super::frames::setup;
use super::{Session, Setup, window};

const OUTPUTS: &str = "1280x720,1024x600";
const RIGHT: (u32, u32) = (1024, 600);
const UPPER: [u8; 3] = [0xc8, 0x40, 0x40];
const LOWER: [u8; 3] = [0x40, 0x40, 0xc8];

fn read(path: &Path) -> (u32, u32, Vec<[u8; 3]>) {
    let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().expect("a PNG");
    let mut buf = vec![0; reader.output_buffer_size().expect("a size")];
    let info = reader.next_frame(&mut buf).expect("a picture");
    let channels = info.color_type.samples();
    let rgb = buf[..info.buffer_size()]
        .chunks(channels)
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    (info.width, info.height, rgb)
}

/// Rows of the picture where `colour` is, top to bottom (first, last).
fn rows_of(width: u32, px: &[[u8; 3]], colour: [u8; 3]) -> Option<(u32, u32)> {
    let rows: Vec<u32> = px
        .iter()
        .enumerate()
        .filter(|(_, p)| **p == colour)
        .map(|(i, _)| i as u32 / width)
        .collect();
    Some((*rows.first()?, *rows.last()?))
}

/// Frames limen drew over `seconds`, from its state.
fn frames_over(s: &mut Session, seconds: f64) -> f64 {
    let before = s.debug("state")["frames"].as_f64().unwrap_or(0.0);
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs_f64(seconds));
    let after = s.debug("state")["frames"].as_f64().unwrap_or(0.0);
    (after - before) / started.elapsed().as_secs_f64()
}

struct Switched {
    /// Frames of the left output with both windows in them, and their
    /// rows (the upper window's last row, the lower window's first row:
    /// those are on screen while both are).
    both: Vec<(u32, u32)>,
    left_frames: usize,
    right_changed: usize,
    seconds: f64,
}

/// Opens UPPER on the first workspace and LOWER on the second, shows the
/// first again, then switches down while recording.
fn switch_down(s: &mut Session, label: &str) -> Switched {
    s.open_window("upper", "c84040");
    let mut ipc = s.ipc();
    let shown = |name: &'static str, visible: bool| {
        move |st: &serde_json::Value| window(st, name).map(|w| w["visible"] == true) == Some(visible)
    };
    ipc.request("action switch-workspace-down");
    s.wait_for("the empty workspace below", shown("upper", false));
    s.settle();
    s.open_window("lower", "4040c8");
    ipc.request("action switch-workspace-up");
    s.wait_for("back up", shown("upper", true));
    s.settle();
    // Past metator's own end of the motion.
    std::thread::sleep(Duration::from_millis(700));
    s.settle();
    let right_before = s.out.join(format!("{label}-right-before.png"));
    s.debug(&format!("screenshot {} HEADLESS-2", right_before.display()));
    let (_, _, right_px) = read(&right_before);

    s.debug("record-frames");
    let started = Instant::now();
    ipc.request("action switch-workspace-down");
    // Hidden once out of sight: the transition is over (a settle alone may
    // come before metator has even started it).
    s.wait_for("the switch down", shown("upper", false));
    s.settle();
    let seconds = started.elapsed().as_secs_f64();
    let dir = s.out.join(format!("{label}-frames"));
    let reply = s.debug(&format!("recorded-frames {}", dir.display()));
    let mut out = Switched {
        both: Vec::new(),
        left_frames: 0,
        right_changed: 0,
        seconds,
    };
    for f in reply["frames"].as_array().unwrap() {
        let path = Path::new(f["path"].as_str().unwrap());
        let (w, h, px) = read(path);
        if (w, h) == RIGHT {
            if px != right_px {
                out.right_changed += 1;
            }
            continue;
        }
        out.left_frames += 1;
        if let (Some(u), Some(l)) = (rows_of(w, &px, UPPER), rows_of(w, &px, LOWER)) {
            out.both.push((u.1, l.0));
        }
    }
    let st = s.settle();
    assert_eq!(window(&st, "lower").map(|w| w["visible"] == true), Some(true));
    out
}

#[test]
fn a_workspace_switch_slides_as_one_and_rests() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "switch-slide",
            limen_args: &[],
            outputs: Some(OUTPUTS),
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    let moved = switch_down(&mut s, "slide");
    eprintln!(
        "slide: {} frames of the left output in {:.2} s ({:.0}/s), {} with both workspaces",
        moved.left_frames,
        moved.seconds,
        moved.left_frames as f64 / moved.seconds,
        moved.both.len()
    );
    assert!(!moved.both.is_empty(), "no frame shows both workspaces on the way");
    // One sheet: the lower window's top is below the upper one's bottom by
    // the same distance in every frame.
    let gaps: Vec<i64> = moved.both.iter().map(|(u, l)| i64::from(*l) - i64::from(*u)).collect();
    assert!(
        gaps.iter().all(|g| (g - gaps[0]).abs() <= 2),
        "the workspaces did not move together: {gaps:?}"
    );
    assert_eq!(moved.right_changed, 0, "the right output changed");
    // At rest: nothing drawn.
    std::thread::sleep(Duration::from_millis(700));
    let rate = frames_over(&mut s, 2.0);
    eprintln!("slide: {rate:.2} frames/s at rest");
    assert!(rate < 0.6, "{rate} frames a second at rest");
    let st = s.settle();
    assert_eq!(window(&st, "upper").map(|w| w["visible"] == true), Some(false));
}

#[test]
fn with_no_transition_no_frame_shows_both_workspaces() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "switch-none",
            limen_args: &[],
            outputs: Some(OUTPUTS),
            config: "",
            scenes: Some(&scenes),
            files: &[("limen.toml", "version = 1\n[motion]\nworkspace = \"none\"\n")],
            env: &[],
        },
    );
    let moved = switch_down(&mut s, "none");
    assert!(moved.both.is_empty(), "frames with both: {:?}", moved.both);
}
