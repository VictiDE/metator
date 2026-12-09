//! Where a started program's windows open, against the fake compositor: on
//! the output its process says it was started from (`metator::launch`,
//! read from `/proc/PID/environ` with the pid the compositor says), in every
//! mode, whichever output has the focus when the window comes; and what
//! metator itself starts says the output that had the focus then.

use std::process::{Child, Command};
use std::time::SystemTime;

use victi_config::{MetatorConfig, Mode};

use super::*;

const KEY_RIGHT: u32 = 0xff53;
const KEY_LEFT: u32 = 0xff51;

/// A process that says it was started from `output` just now.
fn started_from(output: &str) -> Child {
    let mut command = Command::new("sleep");
    command.arg("60");
    for (k, v) in metator::launch::vars(output, SystemTime::now()) {
        command.env(k, v);
    }
    command.spawn().expect("cannot start sleep")
}

fn two_outputs(h: &mut Harness) {
    let (dp, _) = h.add_wl_output("DP-1");
    let (hdmi, _) = h.add_wl_output("HDMI-A-1");
    h.add_output(dp, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    h.add_output(hdmi, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    h.add_seat();
}

/// The window's place once it has a size: drawn where metator put it.
fn placed_x(h: &mut Harness, name: &str) -> i32 {
    h.resize(name, 640, 480);
    h.update();
    h.fake.drawn(name).unwrap_or_else(|| panic!("{name} is not drawn")).0
}

#[test]
fn a_window_opens_on_the_output_its_program_was_started_from_in_every_mode() {
    for mode in Mode::ALL {
        let mut h = Harness::new();
        h.connect(
            MetatorConfig {
                mode,
                ..MetatorConfig::default()
            },
            None,
        );
        two_outputs(&mut h);
        // The focus on DP-1, with a window there; HDMI-A-1 empty.
        h.add_window("w0");
        h.update();
        assert!(placed_x(&mut h, "w0") < 1920, "{mode:?}");

        // Started from HDMI-A-1: its window opens there, not on DP-1.
        let mut child = started_from("HDMI-A-1");
        let w1 = h.add_window("w1");
        w1.pid(child.id() as i32, 1000, 1000);
        h.update();
        assert!(placed_x(&mut h, "w1") >= 1920, "{mode:?}: w1 on HDMI-A-1");
        h.close("w1");
        h.update();

        // The focus back on DP-1, another window of the same process comes:
        // it still opens where the program was started.
        h.press(KEY_LEFT, SUPER | CTRL);
        h.update();
        let w2 = h.add_window("w2");
        w2.pid(child.id() as i32, 1000, 1000);
        h.update();
        assert!(placed_x(&mut h, "w2") >= 1920, "{mode:?}: w2 on HDMI-A-1");
        h.close("w2");
        h.update();
        let _ = child.kill();
        let _ = child.wait();

        // A window whose process says nothing: the focused output.
        h.press(KEY_LEFT, SUPER | CTRL);
        h.update();
        h.add_window("w3");
        h.update();
        assert!(placed_x(&mut h, "w3") < 1920, "{mode:?}: w3 on the focused DP-1");
        assert_eq!(h.finish(), Exit::Finished);
    }
}

#[test]
fn what_metator_starts_says_the_focused_output_it_was_started_from() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    two_outputs(&mut h);
    h.update();
    // Super+Return (the default terminal) with the focus on HDMI-A-1.
    h.press(KEY_RIGHT, SUPER | CTRL);
    h.update();
    h.press(KEY_RETURN, SUPER);
    h.update();
    let vars = h.spawned_vars.lock().unwrap().clone();
    assert_eq!(vars.len(), 1, "{vars:?}");
    let get = |k: &str| vars[0].iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert_eq!(get("VICTI_LAUNCH_OUTPUT").as_deref(), Some("HDMI-A-1"));
    let ms: u128 = get("VICTI_LAUNCH_TIME").unwrap().parse().unwrap();
    let now = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    assert!(now >= ms && now - ms < 10_000, "started {ms}, now {now}");
    // Read back as a process's environment, it names the output.
    let mut environ = Vec::new();
    for (k, v) in &vars[0] {
        environ.extend_from_slice(format!("{k}={v}\0").as_bytes());
    }
    assert_eq!(
        metator::launch::from_environ(&environ, SystemTime::now()).as_deref(),
        Some("HDMI-A-1")
    );
    assert_eq!(h.finish(), Exit::Finished);
}
