//! Tiled windows sized by their size hints against the real limen, with
//! the stub client's `--min-size`, `--max-size` and `--min-size-after`
//! (a stub draws the configured size within its own hints, as a toolkit
//! does): a window wider than its column at its minimum is no longer cut,
//! one with a maximum is proposed it rather than letterboxed in a larger
//! tile, a minimum that grows after the window maps widens its column, and
//! with frames the hints are for the content. Everything settles.
//!
//! limen's headless output is 1280 × 720 without a bar: the layout inside
//! the gaps (8) tiles 1272 × 712 from (4, 4), columns of 636, a tile is its
//! cell less 4 each side (628 × 704 at y 8).

use serde_json::Value;

use super::frames::setup;
use super::{CONFIG, Session, Setup, binaries, window};

fn proposed(st: &Value, app: &str) -> Option<[i64; 2]> {
    let p = window(st, app)?["proposed"].as_array()?;
    Some([p[0].as_i64()?, p[1].as_i64()?])
}

fn content(st: &Value, app: &str) -> Option<[i64; 2]> {
    let c = window(st, app)?["content"].as_array()?;
    Some([c[0].as_i64()?, c[1].as_i64()?])
}

/// The width limen draws the window at (its clip included).
fn drawn_w(st: &Value, app: &str) -> i64 {
    window(st, app).unwrap()["rect"][2].as_f64().unwrap().round() as i64
}

/// Waits for a window to have been proposed `size` and to have drawn it.
fn sized(s: &mut Session, app: &str, size: [i64; 2]) -> Value {
    let id = app.to_owned();
    s.wait_for(&format!("{app} at {size:?}"), move |st| {
        proposed(st, &id) == Some(size) && content(st, &id) == Some(size)
    })
}

/// No window of metator's is still being chased (`settling` below the
/// bound, nothing outstanding in limen once settled).
fn settled(s: &Session) {
    let mut ipc = s.ipc();
    let state = &ipc.request("state")["state"];
    let limit = state["settling"]["limit"].as_u64().unwrap();
    for (id, n) in state["settling"]["windows"].as_object().unwrap() {
        assert!(n.as_u64().unwrap() <= limit, "window {id}: {n} proposals");
    }
}

#[test]
fn tiled_windows_are_sized_within_their_hints() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!("skipping the end-to-end sizing test: {why}"));
            return;
        }
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "sizing",
            limen_args: &[],
            outputs: None,
            config: CONFIG,
            scenes: None,
            files: &[],
            env: &[],
        },
    );
    s.open_window("a", "ff0000");
    let st = sized(&mut s, "a", [628, 704]);
    assert_eq!(drawn_w(&st, "a"), 628);

    // At least 900 wide: its column is 908, the window drawn whole.
    s.stub("wide", &["--window", "wide=0000ff", "--min-size", "900x200"]);
    let st = sized(&mut s, "wide", [900, 704]);
    assert_eq!(drawn_w(&st, "wide"), 900, "not clipped: {st}");
    assert_eq!(proposed(&st, "a"), Some([628, 704]), "the other column keeps its size");

    // At most 500 × 400: proposed exactly that, not the column's 704.
    s.stub("small", &["--window", "small=00ff00", "--max-size", "500x400"]);
    let st = sized(&mut s, "small", [500, 400]);
    assert_eq!(drawn_w(&st, "small"), 500);

    // A minimum that grows a second after the window maps (an application
    // that learns what it shows): its column widens to it, at once.
    s.stub("grows", &["--window", "grows=ffff00", "--min-size-after", "1,1100x0"]);
    sized(&mut s, "grows", [628, 704]);
    let st = sized(&mut s, "grows", [1100, 704]);
    assert_eq!(drawn_w(&st, "grows"), 1100, "{st}");
    s.settle();
    settled(&s);
}

#[test]
fn a_framed_windows_hints_are_for_its_content() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "sizing-frames",
            limen_args: &[],
            outputs: None,
            config: CONFIG,
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    // Tiled with the 2 px border: the content is the tile less 4.
    s.stub("wide", &["--window", "wide=0000ff", "--min-size", "900x200"]);
    let st = sized(&mut s, "wide", [900, 700]);
    assert_eq!(drawn_w(&st, "wide"), 900, "{st}");
    s.stub("small", &["--window", "small=00ff00", "--max-size", "500x400"]);
    sized(&mut s, "small", [500, 400]);
    s.settle();
    settled(&s);
}
