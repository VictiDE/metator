//! What revision 5 of the window-management protocol added on metator's
//! side: each key binding tells the compositor its switches
//! (`set_switches` from `allow_when_locked` and `allow_inhibiting`),
//! `toggle-keyboard-shortcuts-inhibit` asks for
//! `toggle_shortcuts_inhibitor`, and the seat's lock keys
//! (`keyboard_locks`) and switches (`switch_toggled`) reach the shell.

use limen_protocols::window_management::server::limen_seat_v1::{KeyboardLocks, SwitchKind, SwitchState};
use victi_config::MetatorConfig;

use super::features::{Ipc, socket_path};
use super::*;

const SHIFT: u32 = 1;
const KEY_L: u32 = 0x6c;
const KEY_ESCAPE: u32 = 0xff1b;
const KEY_LEFT: u32 = 0xff51;
const VOLUME_UP: u32 = 0x1008_ff13;
const WHEN_LOCKED: u32 = 1;
const NOT_INHIBITABLE: u32 = 2;

fn switches(h: &Harness, keysym: u32, modifiers: u32) -> u32 {
    h.fake
        .binding(keysym, modifiers)
        .unwrap_or_else(|| panic!("no enabled binding for {keysym:#x} + {modifiers}"))
        .switches
}

#[test]
fn every_binding_tells_the_compositor_its_switches() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    let log = h.update();
    // The lock and the way out of a window that takes every key work over
    // any window; the volume works at the lock screen; the rest neither.
    assert_eq!(switches(&h, KEY_L, SUPER), NOT_INHIBITABLE);
    assert_eq!(switches(&h, KEY_ESCAPE, SUPER | SHIFT), NOT_INHIBITABLE);
    assert_eq!(switches(&h, KEY_ESCAPE, SUPER), NOT_INHIBITABLE, "the session menu");
    assert_eq!(switches(&h, VOLUME_UP, 0), WHEN_LOCKED);
    assert_eq!(switches(&h, KEY_LEFT, SUPER), 0);
    // Only the bindings with a switch send one (none is the default).
    let sent = count(&log, |r| matches!(r, Req::Switches(..)));
    let with: usize = h
        .fake
        .bindings
        .iter()
        .filter(|b| !b.destroyed && b.switches != 0)
        .count();
    assert_eq!(sent, with, "{log:#?}");
    assert!(h.fake.violations.is_empty(), "{:?}", h.fake.violations);
}

#[test]
fn switches_written_in_the_file_reach_the_compositor() {
    let config = victi_config::load_str::<MetatorConfig>(
        std::path::Path::new("metator.toml"),
        "[[bindings]]\nchord = \"Super+F1\"\naction = \"spawn\"\ncommand = [\"true\"]\n\
         allow_when_locked = true\nallow_inhibiting = false\n\n\
         [[bindings]]\nchord = \"Super+F2\"\naction = \"focus-left\"\nallow_inhibiting = false\n",
    )
    .unwrap();
    let mut h = Harness::new();
    h.connect(config, None);
    desktop(&mut h);
    h.update();
    assert_eq!(switches(&h, 0xffbe, SUPER), WHEN_LOCKED | NOT_INHIBITABLE);
    assert_eq!(switches(&h, 0xffbf, SUPER), NOT_INHIBITABLE);
}

#[test]
fn the_toggle_asks_the_compositor_once_in_its_update() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    desktop(&mut h);
    h.add_window("w1");
    h.update();
    h.press(KEY_ESCAPE, SUPER | SHIFT);
    let log = h.update();
    assert_eq!(count(&log, |r| *r == Req::ToggleInhibitor), 1, "{log:#?}");
    // Applied after the update's focus (the compositor's to order).
    let log = h.update();
    assert_eq!(count(&log, |r| *r == Req::ToggleInhibitor), 0, "{log:#?}");
    assert!(h.fake.violations.is_empty(), "{:?}", h.fake.violations);
}

#[test]
fn the_shell_sees_the_lock_keys_and_the_switches() {
    let path = socket_path("rev5");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| o.ipc_socket = Some(socket));
    desktop(&mut h);
    let seat = h.seat();
    seat.keyboard_layouts(1);
    seat.keyboard_layout_name(0, "English (US)".into());
    seat.keyboard_layout(0);
    seat.keyboard_locks(KeyboardLocks::NumLock);
    h.update();
    let mut ipc = Ipc::connect(&path);
    let state = ipc.request("state");
    assert_eq!(state["state"]["keyboard"]["caps_lock"], false, "{state}");
    assert_eq!(state["state"]["keyboard"]["num_lock"], true, "{state}");
    // A desktop without a lid or tablet mode: nothing said, null.
    assert_eq!(
        state["state"]["switches"],
        serde_json::json!({"lid": null, "tablet_mode": null})
    );
    let mut events = Ipc::connect(&path);
    events.request("subscribe");
    events.read(); // the whole state

    // Caps Lock goes on: a `keyboard` event.
    h.seat()
        .keyboard_locks(KeyboardLocks::CapsLock | KeyboardLocks::NumLock);
    h.update();
    let event = events.read();
    assert_eq!(event["event"], "keyboard", "{event}");
    assert_eq!(event["keyboard"]["caps_lock"], true, "{event}");
    assert_eq!(event["keyboard"]["num_lock"], true, "{event}");

    // The lid closes: a `switches` event, and the state says it.
    h.seat().switch_toggled(SwitchKind::Lid, SwitchState::On);
    h.update();
    let event = events.read();
    assert_eq!(event["event"], "switches", "{event}");
    assert_eq!(event["switches"]["lid"], true, "{event}");
    assert_eq!(event["switches"]["tablet_mode"], serde_json::Value::Null);
    h.seat().switch_toggled(SwitchKind::Lid, SwitchState::Off);
    h.seat().switch_toggled(SwitchKind::TabletMode, SwitchState::On);
    h.update();
    let state = ipc.request("state");
    assert_eq!(
        state["state"]["switches"],
        serde_json::json!({"lid": false, "tablet_mode": true}),
        "{state}"
    );
    assert_eq!(h.finish(), Exit::Finished);
    let _ = std::fs::remove_file(&path);
}
