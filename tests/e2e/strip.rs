//! A workspace's strip of columns stays on its output (a user's first
//! session: "scrolling is not really infinite like in niri — my windows go
//! onto the second monitor"). Two outputs side by side, enough columns on
//! the left one to overflow it, scrolled both ways: no pixel of a window or
//! its frame ever appears on the right output, at rest (screenshots) or
//! while the strip moves (every frame limen draws there, `record-frames`),
//! and the windows on the left output are still drawn.

use std::path::Path;
use std::time::Duration;

use super::frames::setup;
use super::{Session, Setup, window};

/// HEADLESS-1 at 0,0 (1280 × 720), HEADLESS-2 right of it (1024 × 600: its
/// recorded frames are told apart by their size).
const OUTPUTS: &str = "1280x720,1024x600";
const RIGHT: (u32, u32) = (1024, 600);
const WINDOW: [u8; 3] = [0xc8, 0x40, 0x40];

/// The RGB pixels of a PNG and its size.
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

/// Whether a picture of the right output shows nothing but its background:
/// every pixel the same (no window, no frame, no border).
fn bare(path: &Path) -> Result<(), String> {
    let (w, _, px) = read(path);
    let first = px[0];
    match px.iter().position(|p| *p != first) {
        None => Ok(()),
        Some(i) => Err(format!(
            "{}: {:?} at {},{} (background {first:?})",
            path.display(),
            px[i],
            i as u32 % w,
            i as u32 / w
        )),
    }
}

fn has_window(path: &Path) -> bool {
    read(path).2.contains(&WINDOW)
}

#[test]
fn a_strip_scrolled_past_its_output_is_drawn_on_no_other() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "strip",
            limen_args: &[],
            outputs: Some(OUTPUTS),
            config: "",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    // Five columns on the left output (focus starts there): the strip
    // reaches far past its right edge.
    for i in 0..5 {
        s.open_window(&format!("c{i}"), "c84040");
    }
    let mut ipc = s.ipc();
    let shot = |s: &mut Session, name: &str| -> (std::path::PathBuf, std::path::PathBuf) {
        s.settle();
        // Past the strip's own motion and the update that cuts it at rest.
        std::thread::sleep(Duration::from_millis(700));
        s.settle();
        let right = s.out.join(format!("{name}-right.png"));
        let left = s.out.join(format!("{name}-left.png"));
        s.debug(&format!("screenshot {} HEADLESS-2", right.display()));
        s.debug(&format!("screenshot {} HEADLESS-1", left.display()));
        (left, right)
    };
    let mut problems = Vec::new();
    let (left, right) = shot(&mut s, "opened");
    if let Err(e) = bare(&right) {
        problems.push(format!("at rest after opening: {e}"));
    }
    assert!(has_window(&left), "the left output shows its windows");

    // Scroll to the first column and back to the last, one column at a
    // time, recording every frame limen draws meanwhile.
    let mut right_frames = 0;
    for (action, n) in [("focus-left", 4), ("focus-right", 4)] {
        s.debug("record-frames");
        for _ in 0..n {
            ipc.request(&format!("action {action}"));
            s.settle();
        }
        let dir = s.out.join(format!("frames-{action}"));
        let reply = s.debug(&format!("recorded-frames {}", dir.display()));
        for f in reply["frames"].as_array().unwrap() {
            let path = Path::new(f["path"].as_str().unwrap());
            let (w, h, _) = read(path);
            if (w, h) != RIGHT {
                continue;
            }
            right_frames += 1;
            if let Err(e) = bare(path) {
                problems.push(format!("while scrolling ({action}): {e}"));
            }
        }
        let (left, right) = shot(&mut s, action);
        if let Err(e) = bare(&right) {
            problems.push(format!("at rest after {action}: {e}"));
        }
        assert!(has_window(&left), "the left output shows its windows after {action}");
    }
    eprintln!("{right_frames} frames of the right output recorded while the strip scrolled");
    let st = s.settle();
    assert!(window(&st, "c4").is_some());
    assert!(
        problems.is_empty(),
        "the left output's strip was drawn on the right one:\n{}",
        problems.join("\n")
    );
}
