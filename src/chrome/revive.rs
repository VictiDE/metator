//! Starting a scene again after it stopped by itself.
//!
//! An embedded scene instance can die: its render thread panicked (scaena
//! reports `Event::Failed`; a `Surface::configure` that failed under load
//! on software Vulkan did this), and it draws nothing more. metator then
//! starts that part again (a window's frame, the overview's backdrop or
//! overlay, the switcher, the window menu, the drop hint): at once the
//! first time, and after a growing pause when it keeps failing (a scene
//! that fails as soon as it starts must not spin), but never gives up.
//! A part that ran quietly for a while starts from the first pause again.
//! Plain data and times: no Wayland here.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// The pause before the second start in a row.
pub const FIRST_PAUSE: Duration = Duration::from_millis(250);
/// The longest pause between two starts.
pub const LONGEST_PAUSE: Duration = Duration::from_secs(5);
/// How long a part must run without failing for its count to start over.
pub const QUIET: Duration = Duration::from_secs(30);

/// How long to wait before starting a part again after its `failures`-th
/// failure in a row: none after the first, then 250 ms, doubling, at most
/// 5 s.
pub fn pause(failures: u32) -> Duration {
    match failures {
        0 | 1 => Duration::ZERO,
        n => FIRST_PAUSE.saturating_mul(1u32 << (n - 2).min(16)).min(LONGEST_PAUSE),
    }
}

#[derive(Debug, Clone, Copy)]
struct Record {
    failures: u32,
    last: Instant,
    not_before: Instant,
}

/// The failures of each part, by a key of the caller's.
#[derive(Debug, Clone)]
pub struct Revival<K: Ord> {
    parts: BTreeMap<K, Record>,
}

impl<K: Ord> Default for Revival<K> {
    fn default() -> Self {
        Revival { parts: BTreeMap::new() }
    }
}

impl<K: Ord + Copy> Revival<K> {
    /// A part's scene stopped at `now`: when it may be started again.
    pub fn failed(&mut self, part: K, now: Instant) -> Instant {
        let r = self.parts.entry(part).or_insert(Record {
            failures: 0,
            last: now,
            not_before: now,
        });
        if now.saturating_duration_since(r.last) > QUIET {
            r.failures = 0;
        }
        r.failures += 1;
        r.last = now;
        r.not_before = now + pause(r.failures);
        r.not_before
    }

    /// Whether the part may be started now.
    pub fn ready(&self, part: K, now: Instant) -> bool {
        self.parts.get(&part).is_none_or(|r| now >= r.not_before)
    }

    /// How many times in a row it failed.
    pub fn failures(&self, part: K) -> u32 {
        self.parts.get(&part).map_or(0, |r| r.failures)
    }

    /// The part is gone for good (its window closed).
    pub fn forget(&mut self, part: K) {
        self.parts.remove(&part);
    }

    /// The next time a part becomes ready, if one is waiting.
    pub fn next_due(&self, now: Instant) -> Option<Instant> {
        self.parts.values().map(|r| r.not_before).filter(|t| *t > now).min()
    }
}
