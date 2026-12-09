//! Restarts and settling under limen: a shown empty workspace keeps its
//! place across a metator killed at once (found in a soak run), and a slowly
//! painting window resized past its output's width settles.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::*;

const STACKING: &str = "mode = \"stacking\"\n";

/// Each window's workspace number (from 1) and the shown workspace's, as
/// metator's socket says them.
fn numbers(state: &Value) -> (Vec<(String, i64)>, i64) {
    let mut windows: Vec<(String, i64)> = state["windows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            (
                w["app_id"].as_str().unwrap().to_owned(),
                w["workspace"].as_i64().unwrap(),
            )
        })
        .collect();
    windows.sort();
    let shown = state["outputs"][0]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["active"] == true)
        .map_or(0, |w| w["index"].as_i64().unwrap());
    (windows, shown)
}

/// Windows on workspaces 1, 2 and 4, workspace 3 shown and emptied
/// (its only window closed), metator killed at once and its state file
/// gone (a metator killed within the file's moment leaves the one before):
/// the restarted metator shows workspace 3, empty, and the windows of
/// workspace 4 are still on workspace 4.
#[test]
fn a_restart_keeps_a_shown_empty_workspace_where_it_was() {
    let Ok(bin) = binaries() else {
        crate::skip::skipped(format_args!("skipping: no limen or stub-client"));
        return;
    };
    let mut s = Session::start(&bin, "restart-empty");
    let mut ipc = s.ipc();
    for (n, app) in ["a", "b", "c", "d"].iter().enumerate() {
        ipc.request(&format!("action focus-workspace {}", n + 1));
        s.settle();
        s.open_window(app, "4080c0");
    }
    ipc.request("action focus-workspace 3");
    s.settle();
    s.close_stub("c");
    let before = numbers(&ipc.request("state")["state"]);
    assert_eq!(
        before,
        (vec![("a".into(), 1), ("b".into(), 2), ("d".into(), 4)], 3),
        "set up"
    );
    drop(ipc);
    s.stop_metator(libc::SIGKILL);
    let _ = std::fs::remove_file(s.runtime.join(format!("metator-{SOCKET}.state")));
    s.spawn_metator();
    s.settle();
    let state = s.ipc().request("state")["state"].clone();
    assert_eq!(numbers(&state), before, "{state}");
    assert_eq!(state["focus"], Value::Null, "{state}");
}

/// The mode is what it was when metator went, however
/// soon after the change. With windows, their tags carry it (the state
/// file removed here: tags alone); without any, the state file does, now
/// written at once on a change of mode (it waited a moment,
/// `resume_file::DEBOUNCE`, and a metator killed meanwhile left the old
/// mode). In the soak the restarted metator came back "tiling" after 50
/// toggles from stacking: the toggles not yet handled when limen ended it
/// went with its connection, so an odd number of them had taken effect.
#[test]
fn a_restart_keeps_the_mode_however_soon_after_it_changed() {
    let Ok(bin) = binaries() else {
        crate::skip::skipped(format_args!("skipping: no limen or stub-client"));
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "restart-mode",
            config: STACKING,
            scenes: None,
            files: &[],
            env: &[],
            outputs: None,
            limen_args: &[],
        },
    );
    let state_file = s.runtime.join(format!("metator-{SOCKET}.state"));
    let mode = |s: &mut Session| s.ipc().request("state")["state"]["mode"].clone();
    // The socket's action is taken in the next update: until the model has
    // it, then killed at once.
    let toggled_to = |s: &mut Session, want: &str| {
        s.ipc().request(&format!("action set-mode {want}"));
        let until = Instant::now() + Duration::from_secs(10);
        while mode(s) != want {
            assert!(Instant::now() < until, "the mode did not become {want}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // What the restarted metator has once its first update took back the
    // windows and the state file (it may answer the socket before).
    let comes_back = |s: &mut Session, want: &str| {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let now = mode(s);
            if now == want {
                return;
            }
            assert!(
                Instant::now() < until,
                "the restarted metator's mode is {now}, not {want}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // No window: only the state file can keep it, each of the modes.
    for want in ["scrolling", "tiling"] {
        toggled_to(&mut s, want);
        s.stop_metator(libc::SIGKILL);
        s.spawn_metator();
        comes_back(&mut s, want);
    }
    // Windows: their tags keep it, the state file gone.
    s.open_window("a", "4080c0");
    s.open_window("b", "c08040");
    let windows = |s: &mut Session| {
        s.ipc().request("state")["state"]["windows"]
            .as_array()
            .map_or(0, Vec::len)
    };
    for want in ["stacking", "tiling", "scrolling", "stacking"] {
        // The windows are back (their tags read) before the next toggle.
        let until = Instant::now() + Duration::from_secs(20);
        while windows(&mut s) < 2 {
            assert!(Instant::now() < until, "the windows did not come back");
            std::thread::sleep(Duration::from_millis(50));
        }
        s.settle();
        toggled_to(&mut s, want);
        s.stop_metator(libc::SIGKILL);
        let _ = std::fs::remove_file(&state_file);
        s.spawn_metator();
        comes_back(&mut s, want);
    }
}

/// A window whose client paints slowly (the showcase pattern, computed
/// pixel by pixel) made wider than its output by a Super + right drag, and
/// a little shorter, in stacking mode: limen settles, and metator sends it
/// no proposal of its own accord afterwards. Before, a late answer to one
/// of the drag's sizes was proposed back, then the next, for minutes. This
/// checks the outcome; it does not reproduce the race reliably (it passed
/// without the fix here; `victi-soak loop resize-wide` does, on the GPU
/// with several outputs, and `tests/properties/settle.rs` does always).
#[test]
fn a_slowly_painting_window_settles_after_a_resize_past_its_output() {
    let Ok(bin) = binaries() else {
        crate::skip::skipped(format_args!("skipping: no limen or stub-client"));
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "settle-wide",
            config: STACKING,
            scenes: None,
            files: &[],
            env: &[],
            outputs: None,
            limen_args: &[],
        },
    );
    s.stub("slow", &["--window", "slow=ff8000", "--pattern", "showcase"]);
    let st = s.wait_for("slow to be shown", |st| {
        window(st, "slow").is_some_and(|w| w["visible"] == true)
    });
    let [x, y, w, h] = rect(&st, "slow");
    let from = ((x + w * 3 / 4) as f64, (y + h * 3 / 4) as f64);
    for (dx, dy) in [(1280 - w + 100, -60), (-200, 40), (1280 - w + 160, -100)] {
        let to = (from.0 + dx as f64, from.1 + dy as f64);
        let start = Instant::now();
        s.super_drag(BTN_RIGHT, from, to);
        let st = s.wait_for("limen to settle after the resize", |st| st["motion"]["moving"] != true);
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "settled only after {:?}: {}",
            start.elapsed(),
            st["motion"]
        );
        // Nothing more comes: what metator proposed of its own accord since
        // the drag stays within the bound and does not grow.
        let mut ipc = s.ipc();
        let first = ipc.request("state")["state"]["settling"].clone();
        std::thread::sleep(Duration::from_millis(1500));
        let later = ipc.request("state")["state"]["settling"].clone();
        assert_eq!(first, later, "proposals went on while nothing changed");
        let limit = later["limit"].as_i64().unwrap();
        for (_, n) in later["windows"].as_object().unwrap() {
            assert!(n.as_i64().unwrap() <= limit, "{later}");
        }
        let st = s.settle();
        assert!(st["motion"]["moving"] != true, "{}", st["motion"]);
    }
}
