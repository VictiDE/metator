//! A window brought back from maximized, fullscreen or a snap zone gets the
//! geometry it had before, whatever its client commits while the proposals
//! cross: the size of the state it leaves, answering that state's proposal
//! late (its serial, after the restore went out), and then the size it is
//! brought back to. In stacking mode, with a frame of metator's and with
//! one of its own; and a maximized column of a tiled strip.
//!
//! scaena's own-frame window under limen came back at the maximized size in
//! two runs of five (scaena's `tests/window_limen.rs`): its commit of the
//! maximized size carried the restore's serial. scaena acked each configure
//! the moment it came and committed the frame it was still painting, at the
//! old size, after the ack; acked, that size is the window's own choice for
//! its free size, and metator follows it, as the protocol has it
//! (`a_commit_that_acks_the_restore_is_the_windows_choice`). scaena now acks a
//! configure with its first frame painted at the configured size.

use limen_protocols::window_management::server::limen_window_v1::DecorationHint;
use victi_config::MetatorConfig;

use super::*;

const KEY_LEFT: u32 = 0xff51;
const KEY_RIGHT: u32 = 0xff53;
const ALT: u32 = 8;

fn config(mode: victi_config::Mode) -> MetatorConfig {
    MetatorConfig {
        mode,
        ..MetatorConfig::default()
    }
}

fn proposals(log: &[Req], name: &str) -> Vec<(i32, i32)> {
    log.iter()
        .filter_map(|r| match r {
            Req::Propose(n, w, h) if n == name => Some((*w, *h)),
            _ => None,
        })
        .collect()
}

/// What the window is taken into and brought back from.
#[derive(Debug, Clone, Copy)]
enum State {
    Maximized,
    Fullscreen,
    /// Snapped to the left half by the keyboard, back by the opposite arrow.
    Snapped,
}

impl State {
    fn enter(self, h: &mut Harness) {
        match self {
            State::Maximized => h.window("w1").maximize_requested(),
            State::Fullscreen => h.window("w1").fullscreen_requested(None),
            State::Snapped => h.press(KEY_LEFT, SUPER | ALT),
        }
    }

    fn leave(self, h: &mut Harness) {
        match self {
            State::Maximized => h.window("w1").unmaximize_requested(),
            State::Fullscreen => h.window("w1").exit_fullscreen_requested(),
            State::Snapped => h.press(KEY_RIGHT, SUPER | ALT),
        }
    }
}

/// How the client answers the state's proposal.
#[derive(Debug, Clone, Copy)]
enum Answer {
    /// At once, with the size proposed.
    AtOnce,
    /// Only after the restore went out: the state's size with the state's
    /// serial (a late answer), then the size it is brought back to.
    Late,
}

/// Stacking mode, a window of 800 × 600 (centred at 560, 260), into a state
/// and back: proposed its size and place again, and nothing else after,
/// whatever came late.
#[test]
fn a_free_window_brought_back_gets_its_geometry_whatever_comes_late() {
    for state in [State::Maximized, State::Fullscreen, State::Snapped] {
        for answer in [Answer::AtOnce, Answer::Late] {
            for own_frame in [false, true] {
                let case = format!("{state:?}, answered {answer:?}, own frame {own_frame}");
                let mut h = Harness::new();
                h.connect(config(victi_config::Mode::Stacking), None);
                desktop(&mut h);
                h.add_window("w1");
                if own_frame {
                    h.window("w1").decoration_hint(DecorationHint::PrefersClient);
                }
                h.resize("w1", 800, 600);
                h.update();
                h.update();
                assert_eq!(position(&h.fake.log, "w1"), Some((560, 260)), "{case}");
                state.enter(&mut h);
                let log = h.update();
                let in_state = *proposals(&log, "w1")
                    .last()
                    .unwrap_or_else(|| panic!("{case}: {log:#?}"));
                if let Answer::AtOnce = answer {
                    h.resize_as("w1", in_state.0, in_state.1, Ack::Newest);
                    let log = h.update();
                    assert!(proposals(&log, "w1").is_empty(), "{case}: {log:#?}");
                }
                state.leave(&mut h);
                let log = h.update();
                assert_eq!(proposals(&log, "w1"), [(800, 600)], "{case}: {log:#?}");
                assert_eq!(position(&log, "w1"), Some((560, 260)), "{case}: {log:#?}");
                if let Answer::Late = answer {
                    h.resize_as("w1", in_state.0, in_state.1, Ack::Oldest);
                    let log = h.update();
                    assert!(proposals(&log, "w1").is_empty(), "{case}: the late answer: {log:#?}");
                    assert_eq!(position(&log, "w1"), None, "{case}: {log:#?}");
                }
                h.resize_as("w1", 800, 600, Ack::Newest);
                let log = h.update();
                assert!(proposals(&log, "w1").is_empty(), "{case}: {log:#?}");
                assert_eq!(position(&log, "w1"), None, "{case}: {log:#?}");
                // Into the state and back once more: the same geometry, so
                // nothing late was taken for the window's free size.
                state.enter(&mut h);
                h.update();
                state.leave(&mut h);
                let log = h.update();
                assert_eq!(proposals(&log, "w1"), [(800, 600)], "{case}: again: {log:#?}");
                assert_eq!(position(&log, "w1"), Some((560, 260)), "{case}: again: {log:#?}");
                assert_eq!(h.finish(), Exit::Finished);
            }
        }
    }
}

/// The boundary scaena crossed: a client that acks the restore's configure
/// and commits the maximized size answers the restore with that size, its
/// own choice for a free window (xdg-shell lets an unmaximized window take
/// any size). metator follows it where the window is.
#[test]
fn a_commit_that_acks_the_restore_is_the_windows_choice() {
    let mut h = Harness::new();
    h.connect(config(victi_config::Mode::Stacking), None);
    desktop(&mut h);
    h.add_window("w1");
    h.window("w1").decoration_hint(DecorationHint::PrefersClient);
    h.resize("w1", 800, 600);
    h.update();
    h.update();
    h.window("w1").maximize_requested();
    h.update();
    h.resize("w1", 1920, 1040);
    h.update();
    h.window("w1").unmaximize_requested();
    let log = h.update();
    assert_eq!(proposals(&log, "w1"), [(800, 600)], "{log:#?}");
    h.resize_as("w1", 1920, 1040, Ack::Newest);
    let log = h.update();
    assert_eq!(proposals(&log, "w1"), [(1920, 1040)], "followed: {log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

/// Scrolling columns and tiling: a maximized tiled window brought back gets
/// its slot again, and its late answer to the maximized proposal changes
/// nothing (a tile decides its size; nothing is fed back).
#[test]
fn a_maximized_tile_brought_back_gets_its_slot_whatever_comes_late() {
    for mode in [victi_config::Mode::Scrolling, victi_config::Mode::Tiling] {
        let mut h = Harness::new();
        h.connect(config(mode), None);
        desktop(&mut h);
        for name in ["w1", "w2"] {
            h.add_window(name);
            h.update();
        }
        let slot = *proposals(&h.fake.log, "w1").last().expect("w1 proposed");
        let place = position(&h.fake.log, "w1").expect("w1 placed");
        h.resize("w1", slot.0, slot.1);
        h.update();
        h.window("w1").maximize_requested();
        let log = h.update();
        let max = *proposals(&log, "w1")
            .last()
            .unwrap_or_else(|| panic!("{mode:?}: {log:#?}"));
        assert_ne!(max, slot, "{mode:?}");
        h.window("w1").unmaximize_requested();
        let log = h.update();
        assert_eq!(proposals(&log, "w1"), [slot], "{mode:?}: {log:#?}");
        h.resize_as("w1", max.0, max.1, Ack::Oldest);
        let log = h.update();
        assert!(proposals(&log, "w1").is_empty(), "{mode:?}: the late answer: {log:#?}");
        h.resize_as("w1", slot.0, slot.1, Ack::Newest);
        let log = h.update();
        assert!(proposals(&log, "w1").is_empty(), "{mode:?}: {log:#?}");
        // Where it was: the strip came back to its scroll before the maximize.
        h.window("w1").maximize_requested();
        h.update();
        h.window("w1").unmaximize_requested();
        let log = h.update();
        assert_eq!(proposals(&log, "w1"), [slot], "{mode:?}: again: {log:#?}");
        assert_eq!(position(&h.fake.log, "w1"), Some(place), "{mode:?}");
        assert_eq!(h.finish(), Exit::Finished);
    }
}
