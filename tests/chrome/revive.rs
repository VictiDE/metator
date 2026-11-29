use std::time::{Duration, Instant};

use metator::chrome::revive::{LONGEST_PAUSE, QUIET, Revival, pause};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn the_pause_grows_and_stops_growing() {
    assert_eq!(pause(1), Duration::ZERO, "the first failure: at once");
    assert_eq!(pause(2), ms(250));
    assert_eq!(pause(3), ms(500));
    assert_eq!(pause(4), ms(1000));
    assert_eq!(pause(6), ms(4000));
    assert_eq!(pause(7), LONGEST_PAUSE);
    assert_eq!(pause(1000), LONGEST_PAUSE, "never gives up, never waits longer");
}

#[test]
fn a_part_waits_its_pause_and_starts_over_after_a_quiet_while() {
    let t0 = Instant::now();
    let mut r: Revival<u8> = Revival::default();
    assert!(r.ready(1, t0), "nothing failed yet");
    assert_eq!(r.failed(1, t0), t0, "again at once");
    assert!(r.ready(1, t0));
    // It fails again right away: a pause.
    let t1 = t0 + ms(10);
    assert_eq!(r.failed(1, t1), t1 + ms(250));
    assert!(!r.ready(1, t1 + ms(100)));
    assert!(r.ready(1, t1 + ms(250)));
    assert_eq!(r.next_due(t1), Some(t1 + ms(250)));
    assert!(r.ready(2, t1), "other parts are not held up");
    // A long quiet run: the next failure counts as the first.
    let t2 = t1 + QUIET + ms(1);
    assert_eq!(r.failed(1, t2), t2);
    assert_eq!(r.failures(1), 1);
    r.forget(1);
    assert_eq!(r.failures(1), 0);
    assert_eq!(r.next_due(t2), None);
}
