//! The three modes under limen: Super+Space goes scrolling, tiling,
//! stacking and scrolling again; the layout keys act in tiling mode only;
//! each workspace's tiling layout comes back after scrolling; an older
//! `metator.toml` (tiling with scrolling columns) starts in scrolling.

use serde_json::Value;

use super::*;

const KEY_SPACE: u32 = 57;
const KEY_LEFTSHIFT: u32 = 42;

fn chord(s: &mut Session, shift: bool) {
    s.key(KEY_LEFTMETA, true);
    if shift {
        s.key(KEY_LEFTSHIFT, true);
    }
    s.key(KEY_SPACE, true);
    s.key(KEY_SPACE, false);
    if shift {
        s.key(KEY_LEFTSHIFT, false);
    }
    s.key(KEY_LEFTMETA, false);
}

/// metator's state (the debug socket's is limen's).
fn metator(s: &mut Session) -> Value {
    s.ipc().request("state")["state"].clone()
}

/// Waits until metator says this mode and layout; its state then.
fn want(s: &mut Session, mode: &str, layout: &str) -> Value {
    let until = std::time::Instant::now() + TIMEOUT;
    loop {
        s.settle();
        let st = metator(s);
        if mode_and_layout(&st) == (mode.to_owned(), layout.to_owned()) {
            return st;
        }
        assert!(
            std::time::Instant::now() < until,
            "not {mode} with {layout}: {:?}",
            mode_and_layout(&st)
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn mode_and_layout(state: &Value) -> (String, String) {
    (
        state["mode"].as_str().unwrap_or("").to_owned(),
        state["layout"].as_str().unwrap_or("").to_owned(),
    )
}

#[test]
fn super_space_goes_round_three_modes_and_the_layout_keys_stay_in_tiling() {
    let Ok(bin) = binaries() else {
        crate::skip::skipped(format_args!("skipping: no limen or stub-client"));
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "modes3",
            // As 0.2.4's defaults say it: tiling with scrolling columns.
            config: "mode = \"tiling\"\n[layout]\ndefault = \"columns\"\ncycle = [\"columns\", \"master-stack\", \"monocle\"]\n",
            scenes: None,
            files: &[],
            env: &[],
            outputs: None,
            limen_args: &[],
        },
    );
    s.open_window("a", "c84040");
    s.open_window("b", "4060c8");
    s.settle();
    let st = metator(&mut s);
    assert_eq!(mode_and_layout(&st), ("scrolling".into(), "columns".into()), "{st}");
    // The cycle key in scrolling mode: nothing.
    chord(&mut s, true);
    s.settle();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let st = metator(&mut s);
    assert_eq!(mode_and_layout(&st), ("scrolling".into(), "columns".into()), "{st}");

    chord(&mut s, false);
    let st = want(&mut s, "tiling", "master-stack");
    assert!(
        st["windows"].as_array().unwrap().iter().all(|w| w["tiled"] == true),
        "{st}"
    );
    // The cycle in tiling mode: the file's, without columns.
    chord(&mut s, true);
    want(&mut s, "tiling", "monocle");
    chord(&mut s, true);
    want(&mut s, "tiling", "master-stack");
    chord(&mut s, true);
    want(&mut s, "tiling", "monocle");
    chord(&mut s, false);
    let st = want(&mut s, "stacking", "monocle");
    assert!(
        st["windows"].as_array().unwrap().iter().all(|w| w["tiled"] == false),
        "{st}"
    );
    chord(&mut s, false);
    want(&mut s, "scrolling", "columns");
    // Tiling again: the workspace's monocle.
    s.ipc().request("action set-mode tiling");
    want(&mut s, "tiling", "monocle");
    // set-layout columns is scrolling mode.
    s.ipc().request("action set-layout columns");
    want(&mut s, "scrolling", "columns");
}
