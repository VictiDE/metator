//! What a code review found on the boundary between the
//! model and the wire, against the fake compositor; and the events of one
//! update arriving in any order a compositor may send them
//! (tests/properties has the model's side).

use victi_config::MetatorConfig;

use super::*;

const KEY_RIGHT: u32 = 0xff53;
const CTRL: u32 = 4;

/// faded and clipped); the new one resets them when it makes the node.
#[test]
fn a_restarted_metator_resets_what_the_previous_one_left_on_a_node() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    let window = h.add_window("w1");
    window.current_node(300, 200, 0, 0, 0.3, 0.5, 1);
    window.current_clip(0, 0, 100, 100, 4.0, 4.0, 4.0, 4.0);
    h.focused(Some("w1"));
    let log = h.update();
    assert!(log.contains(&Req::Scale(s("w1"), 1.0)), "{log:#?}");
    assert!(log.contains(&Req::Opacity(s("w1"), 1.0)), "{log:#?}");
    assert!(log.contains(&Req::Clip(s("w1"), 0, 0, [0.0; 4])), "{log:#?}");

    // A node that was left as metator wants it gets nothing.
    let window = h.add_window("w2");
    window.current_node(964, 48, 0, 0, 1.0, 1.0, 1);
    let log = h.update();
    assert!(
        !log.iter()
            .any(|r| matches!(r, Req::Scale(n, _) | Req::Opacity(n, _) | Req::Clip(n, ..) if n == "w2")),
        "{log:#?}"
    );
    assert_eq!(h.finish(), Exit::Finished);
}

/// `update_start`) keeps its windows.
#[test]
fn a_monitor_replugged_between_two_updates_keeps_its_windows() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    let (dp, _) = h.add_wl_output("DP-1");
    let (hdmi, hdmi_global) = h.add_wl_output("HDMI-A-1");
    h.add_output(dp, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    let right = h.add_output(hdmi, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    h.add_seat();
    h.update();
    h.press(KEY_RIGHT, SUPER | CTRL);
    h.update();
    h.add_window("w1");
    let log = h.update();
    assert_eq!(position(&log, "w1"), Some((1928, 8)));

    // Gone and back before the next update.
    right.removed();
    h.handle.disable_global::<Fake>(hdmi_global);
    let (hdmi, _) = h.add_wl_output("HDMI-A-1");
    h.add_output(hdmi, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    let log = h.update();
    assert!(!log.contains(&Req::Hide(s("w1"))), "{log:#?}");
    assert_eq!(position(&log, "w1"), None, "it stays where it is: {log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}
