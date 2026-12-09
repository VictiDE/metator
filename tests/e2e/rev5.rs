//! Revision 5 under limen: the seat's lock keys and switches reach the
//! shell's socket (`keyboard.caps_lock`, `switches`), from a key typed and
//! from limen's test hooks for a lid and tablet mode.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Ipc, Session, binaries};

const KEY_CAPSLOCK: u32 = 58;

fn until(ipc: &mut Ipc, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let state = ipc.request("state");
        if ok(&state["state"]) {
            return state;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {state}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn lock_keys_and_switches_reach_the_shell() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!(
                "skipping the end-to-end test of keyboard locks and switches: {why}"
            ));
            return;
        }
    };
    let mut s = Session::start(&bin, "rev5");
    s.open_window("t1", "4060c8");
    let mut ipc = s.ipc();
    until(&mut ipc, "the keyboard's layouts", |st| st["keyboard"].is_object());
    let st = until(&mut ipc, "caps lock off", |st| st["keyboard"]["caps_lock"] == false);
    // No lid and no tablet mode on a headless seat.
    assert_eq!(st["state"]["switches"]["lid"], Value::Null, "{st}");

    s.debug(&format!("key {KEY_CAPSLOCK} press"));
    s.debug(&format!("key {KEY_CAPSLOCK} release"));
    until(&mut ipc, "caps lock on", |st| st["keyboard"]["caps_lock"] == true);
    s.debug(&format!("key {KEY_CAPSLOCK} press"));
    s.debug(&format!("key {KEY_CAPSLOCK} release"));
    until(&mut ipc, "caps lock off again", |st| {
        st["keyboard"]["caps_lock"] == false
    });

    s.debug("switch lid closed");
    until(&mut ipc, "the lid closed", |st| st["switches"]["lid"] == true);
    s.debug("switch tablet-mode on");
    until(&mut ipc, "tablet mode", |st| st["switches"]["tablet_mode"] == true);
    s.debug("switch lid open");
    until(&mut ipc, "the lid open", |st| st["switches"]["lid"] == false);
}
