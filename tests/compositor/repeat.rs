//! Held bindings repeat (`bindings` module docs): a binding with `repeat`
//! runs again at the keyboard's repeat delay and rate while its key is held,
//! each run applied in an update metator asks for, and stops on the release,
//! on another binding's press, when the bindings are made again, at the
//! lock (unless the binding works there), and when keys stop repeating; not
//! when the focus changes. A binding without `repeat` runs once.

use super::*;

const VOLUME_UP: u32 = 0x1008_ff13;
const KEY_RIGHT: u32 = 0xff53;
const SPAWN_VOLUME_UP: [&str; 5] = ["victi-shell", "msg", "osd", "volume", "up"];

impl Harness {
    /// The binding's key goes down (and stays down).
    fn hold(&mut self, keysym: u32, modifiers: u32) {
        self.between_updates();
        let binding = self
            .fake
            .binding(keysym, modifiers)
            .unwrap_or_else(|| panic!("no enabled binding for {keysym:#x} + {modifiers}"));
        binding.resource.pressed();
    }

    /// The binding's key comes up.
    fn let_go(&mut self, keysym: u32, modifiers: u32) {
        self.between_updates();
        let binding = self
            .fake
            .binding(keysym, modifiers)
            .unwrap_or_else(|| panic!("no enabled binding for {keysym:#x} + {modifiers}"));
        binding.resource.released();
    }

    /// Waits for metator to ask for an update, then runs it.
    fn next_run(&mut self) -> Vec<Req> {
        let dirty = self.fake.dirty_requests;
        self.pump_until("metator to ask for an update", |f| f.dirty_requests > dirty);
        self.update()
    }

    /// Pumps for `time`, then runs an update whether or not one was asked
    /// for: what metator queued meanwhile is applied in it.
    fn quiet_for(&mut self, time: Duration) -> Vec<Req> {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.pump();
            thread::sleep(Duration::from_millis(2));
        }
        self.update()
    }

    fn volume_ups(&self) -> usize {
        self.spawned
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.as_slice() == SPAWN_VOLUME_UP)
            .count()
    }

    /// Keys repeat 50 times a second after 60 ms, as the compositor says.
    fn fast_repeat(&mut self) {
        for keyboard in &self.fake.keyboards {
            keyboard.repeat_info(50, 60);
        }
        self.pump();
    }
}

/// metator with a keyboard (its repeat comes from `wl_keyboard.repeat_info`)
/// and one window, after the first update.
fn session() -> Harness {
    let (mut h, _shared) = Harness::with_stage_keyboard();
    h.fast_repeat();
    h.add_window("w1");
    h.update();
    h
}

#[test]
fn a_held_volume_key_repeats_until_it_is_released() {
    let mut h = session();
    h.hold(VOLUME_UP, 0);
    h.update();
    assert_eq!(h.volume_ups(), 1, "the press runs it once");
    // The repeats: each asks for an update and is applied in it.
    for n in 2..=4 {
        h.next_run();
        assert_eq!(h.volume_ups(), n);
    }
    h.let_go(VOLUME_UP, 0);
    h.quiet_for(Duration::from_millis(200));
    h.quiet_for(Duration::from_millis(50));
    assert_eq!(h.volume_ups(), 4, "nothing runs after the release");
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn the_first_repeat_waits_for_the_delay() {
    let (mut h, _shared) = Harness::with_stage_keyboard();
    for keyboard in &h.fake.keyboards {
        keyboard.repeat_info(50, 400);
    }
    h.pump();
    h.update();
    h.hold(VOLUME_UP, 0);
    let pressed = Instant::now();
    h.update();
    h.next_run();
    assert!(
        pressed.elapsed() >= Duration::from_millis(380),
        "repeated after {:?}",
        pressed.elapsed()
    );
    assert_eq!(h.volume_ups(), 2);
    h.let_go(VOLUME_UP, 0);
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn a_binding_without_repeat_runs_once_however_long_it_is_held() {
    let mut h = session();
    h.hold(KEY_RETURN, SUPER);
    h.update();
    h.quiet_for(Duration::from_millis(250));
    assert_eq!(*h.spawned.lock().unwrap(), [vec![s("victi-shell"), s("terminal")]]);
    h.let_go(KEY_RETURN, SUPER);
    assert_eq!(h.finish(), Exit::Finished);
}

/// A slow window manager (or a compositor that holds updates) gets one run
/// per update, never a burst of the runs it missed.
#[test]
fn runs_missed_during_a_long_wait_are_not_made_up() {
    let mut h = session();
    h.hold(VOLUME_UP, 0);
    h.update();
    h.quiet_for(Duration::from_millis(500));
    assert_eq!(
        h.volume_ups(),
        2,
        "one run waited for the update, the others were not queued"
    );
    h.next_run();
    assert_eq!(h.volume_ups(), 3);
    h.let_go(VOLUME_UP, 0);
    assert_eq!(h.finish(), Exit::Finished);
}

/// Super+Right moves the focus along while held, and the release, sent
/// while another window has the focus, stops it.
#[test]
fn focus_moves_while_held_and_stops_at_the_release() {
    let (mut h, _shared) = Harness::with_stage_keyboard();
    h.fast_repeat();
    for name in ["w1", "w2", "w3", "w4"] {
        h.add_window(name);
    }
    h.update();
    // The newest window has the focus; go to the first one.
    for _ in 0..3 {
        h.press(0xff51, SUPER);
        h.update();
    }
    h.hold(KEY_RIGHT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w2"))), "{log:?}");
    let log = h.next_run();
    assert!(log.contains(&Req::Focus(s("w3"))), "{log:?}");
    h.let_go(KEY_RIGHT, SUPER);
    let log = h.quiet_for(Duration::from_millis(200));
    assert!(!log.iter().any(|r| matches!(r, Req::Focus(_))), "{log:?}");
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn another_binding_pressed_takes_the_repeat_over() {
    let mut h = session();
    h.hold(VOLUME_UP, 0);
    h.update();
    h.next_run();
    assert_eq!(h.volume_ups(), 2);
    // Super+Return while the volume key is held: the volume stops.
    h.hold(KEY_RETURN, SUPER);
    h.update();
    h.quiet_for(Duration::from_millis(200));
    assert_eq!(h.volume_ups(), 2);
    // The volume key's late release changes nothing.
    h.let_go(VOLUME_UP, 0);
    h.let_go(KEY_RETURN, SUPER);
    h.quiet_for(Duration::from_millis(50));
    assert_eq!(h.volume_ups(), 2);
    assert_eq!(h.spawned.lock().unwrap().len(), 3);
    assert_eq!(h.finish(), Exit::Finished);
}

/// A new configuration destroys the bindings: limen sends no release for a
/// binding that is gone, so the repeat must stop by itself.
#[test]
fn the_repeat_stops_when_the_bindings_are_made_again() {
    // No keyboard here: limen.toml's default repeat, 600 ms and 25 a second.
    let (tx, rx) = mpsc::channel();
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), Some(rx));
    desktop(&mut h);
    h.update();
    h.hold(VOLUME_UP, 0);
    h.update();
    h.next_run();
    let mut config = MetatorConfig::default();
    config.bindings.retain(|b| b.chord.key != "Q");
    tx.send(ConfigEvent::Updated(config)).unwrap();
    h.next_run();
    let runs = h.volume_ups();
    h.quiet_for(Duration::from_millis(200));
    h.quiet_for(Duration::from_millis(50));
    assert_eq!(h.volume_ups(), runs, "the old binding repeated after it was destroyed");
    assert_eq!(h.finish(), Exit::Finished);
}

/// metator with four windows, the focus on the first: Super+Right has
/// somewhere to go three times.
fn four_columns() -> Harness {
    let (mut h, _shared) = Harness::with_stage_keyboard();
    h.fast_repeat();
    for name in ["w1", "w2", "w3", "w4"] {
        h.add_window(name);
    }
    h.update();
    for _ in 0..3 {
        h.press(0xff51, SUPER);
        h.update();
    }
    h
}

fn focus_requests(log: &[Req]) -> Vec<&Req> {
    log.iter().filter(|r| matches!(r, Req::Focus(_))).collect()
}

/// The lock stops the repeat of a binding that does not work at the lock
/// screen; after the unlock it does not come back.
#[test]
fn the_repeat_stops_at_the_lock() {
    let mut h = four_columns();
    h.hold(KEY_RIGHT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w2"))), "{log:?}");
    let log = h.next_run();
    assert!(log.contains(&Req::Focus(s("w3"))), "{log:?}");
    h.manager().session_locked();
    let log = h.quiet_for(Duration::from_millis(200));
    assert!(focus_requests(&log).is_empty(), "moved behind the lock: {log:?}");
    h.manager().session_unlocked();
    let log = h.quiet_for(Duration::from_millis(100));
    assert!(focus_requests(&log).is_empty(), "moved after the unlock: {log:?}");
    h.let_go(KEY_RIGHT, SUPER);
    assert_eq!(h.finish(), Exit::Finished);
}

/// Found in a soak run: a repeat's run queued for the next update when limen
/// locks the session (`session_locked` comes in that update's events) is
/// not applied behind the lock.
#[test]
fn a_repeat_queued_when_the_lock_comes_is_not_applied() {
    let mut h = four_columns();
    h.hold(KEY_RIGHT, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Focus(s("w2"))), "{log:?}");
    // The first repeat is queued: metator asks for the update to apply it.
    let dirty = h.fake.dirty_requests;
    h.pump_until("a repeat to be queued", |f| f.dirty_requests > dirty);
    h.manager().session_locked();
    let log = h.update();
    assert!(focus_requests(&log).is_empty(), "the queued run was applied: {log:?}");
    let log = h.quiet_for(Duration::from_millis(200));
    assert!(focus_requests(&log).is_empty(), "{log:?}");
    h.manager().session_unlocked();
    h.let_go(KEY_RIGHT, SUPER);
    assert_eq!(h.finish(), Exit::Finished);
}

/// A binding that works at the lock screen (the volume keys) goes on
/// repeating through the lock: limen keeps its key the binding's and sends
/// its release, which stops it there.
#[test]
fn a_binding_that_works_locked_repeats_through_the_lock_until_released() {
    let mut h = session();
    h.hold(VOLUME_UP, 0);
    h.update();
    h.next_run();
    assert_eq!(h.volume_ups(), 2);
    h.manager().session_locked();
    h.next_run();
    h.next_run();
    assert_eq!(h.volume_ups(), 4, "it repeats while locked");
    h.let_go(VOLUME_UP, 0);
    h.quiet_for(Duration::from_millis(200));
    h.quiet_for(Duration::from_millis(50));
    assert_eq!(h.volume_ups(), 4, "nothing runs after the release");
    h.manager().session_unlocked();
    assert_eq!(h.finish(), Exit::Finished);
}

/// A focus change by other means (the socket, the pointer, a new window)
/// does not stop a repeat: a held key goes on from the new focus, as in
/// niri; only the release, another binding, the bindings going, the lock
/// and a rate of 0 stop it.
#[test]
fn a_focus_change_by_other_means_does_not_stop_the_repeat() {
    let mut h = session();
    h.hold(VOLUME_UP, 0);
    h.update();
    h.add_window("w2");
    h.update();
    let runs = h.volume_ups();
    h.next_run();
    assert_eq!(h.volume_ups(), runs + 1);
    h.let_go(VOLUME_UP, 0);
    assert_eq!(h.finish(), Exit::Finished);
}

/// A press while locked runs nothing unless the binding may work at the
/// lock screen (limen sends none today; metator checks anyway).
#[test]
fn a_press_while_locked_runs_only_what_may_work_there() {
    let mut h = session();
    h.manager().session_locked();
    h.hold(KEY_RETURN, SUPER);
    h.let_go(KEY_RETURN, SUPER);
    h.hold(VOLUME_UP, 0);
    h.let_go(VOLUME_UP, 0);
    h.update();
    h.quiet_for(Duration::from_millis(100));
    assert_eq!(
        *h.spawned.lock().unwrap(),
        [SPAWN_VOLUME_UP.map(str::to_owned).to_vec()],
        "only the volume key, which works at the lock screen"
    );
    h.manager().session_unlocked();
    h.press(KEY_RETURN, SUPER);
    h.update();
    assert_eq!(h.spawned.lock().unwrap().len(), 2);
    assert_eq!(h.finish(), Exit::Finished);
}

/// A rate of 0 says keys do not repeat: neither do bindings.
#[test]
fn no_repeat_when_keys_do_not_repeat() {
    let mut h = session();
    for keyboard in &h.fake.keyboards {
        keyboard.repeat_info(0, 60);
    }
    h.pump();
    h.hold(VOLUME_UP, 0);
    h.update();
    h.quiet_for(Duration::from_millis(200));
    assert_eq!(h.volume_ups(), 1);
    h.let_go(VOLUME_UP, 0);
    assert_eq!(h.finish(), Exit::Finished);
}
