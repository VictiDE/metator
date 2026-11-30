//! A cap on how often one window's new size hints lay its column out
//! again.
//!
//! New size hints are an external change for settling (`docs/architecture.md`,
//! "Settling"): a window whose minimum grows after it maps gets its column at
//! once. A client that answers every size it is given with new hints (a
//! minimum one pixel past the width proposed, say) would then reset the
//! settling count with each answer and be laid out again for ever. So the
//! connection takes at most [`MAX`] hint changes of one window within
//! [`WINDOW`]; past that the window's hints are held where the model last
//! took them (its column keeps its size), said once in the log, until the
//! user does something (a binding, a pointer binding, a gesture, an action
//! of the socket) or the window has changed nothing for [`QUIET`]; then its
//! newest hints are taken.
//!
//! Pure bookkeeping on a clock the caller gives (`Wire::now`), so it is
//! tested without one.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use crate::geom::Size;
use crate::model::WindowId;

/// The most hint changes of one window taken within [`WINDOW`].
pub const MAX: usize = 8;
/// The span [`MAX`] counts over.
pub const WINDOW: Duration = Duration::from_secs(1);
/// How long a held window must change nothing for its hints to be taken
/// again.
pub const QUIET: Duration = Duration::from_secs(1);

/// Hints as the model compares them (`WindowInfo::hints`): minimum and
/// maximum.
pub type Hints = (Size, Size);

#[derive(Debug, Default)]
struct Pace {
    /// When the changes taken within the last [`WINDOW`] came.
    taken: VecDeque<Duration>,
    /// The newest hints the window said.
    seen: Option<Hints>,
    /// When they changed last.
    last: Duration,
    /// Held since then: its hints are not taken.
    held: bool,
    /// Said in the log already.
    logged: bool,
}

/// Every window's pace of hint changes.
#[derive(Debug, Default)]
pub struct HintPace {
    windows: BTreeMap<WindowId, Pace>,
}

impl HintPace {
    /// The window says these hints at `now` (the model took `fed` last):
    /// whether the model may take them now. Hints the window said already
    /// are no new change.
    pub fn offer(&mut self, id: WindowId, hints: Hints, fed: Hints, now: Duration) -> bool {
        let pace = self.windows.entry(id).or_default();
        if pace.seen == Some(hints) || pace.seen.is_none() && hints == fed {
            pace.seen = Some(hints);
            return !pace.held || hints == fed;
        }
        pace.seen = Some(hints);
        pace.last = now;
        if pace.held {
            return false;
        }
        while pace.taken.front().is_some_and(|&t| now.saturating_sub(t) >= WINDOW) {
            pace.taken.pop_front();
        }
        if pace.taken.len() >= MAX {
            pace.held = true;
            if !pace.logged {
                pace.logged = true;
                tracing::info!(
                    "window {id:?} changes its size hints with every size it is given ({MAX} times within {WINDOW:?}): \
                     its column is held until the user does something or it is quiet for {QUIET:?}"
                );
            }
            return false;
        }
        pace.taken.push_back(now);
        true
    }

    /// Whether the window's hints are held now.
    pub fn held(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|p| p.held)
    }

    /// The user did something: every hold ends.
    pub fn user_action(&mut self) {
        for pace in self.windows.values_mut() {
            if pace.held {
                pace.held = false;
                pace.taken.clear();
            }
        }
    }

    /// Ends the holds of windows quiet for [`QUIET`] at `now`; whether any
    /// ended.
    pub fn quiet(&mut self, now: Duration) -> bool {
        let mut any = false;
        for pace in self.windows.values_mut() {
            if pace.held && now.saturating_sub(pace.last) >= QUIET {
                pace.held = false;
                pace.taken.clear();
                any = true;
            }
        }
        any
    }

    /// When the first hold ends by quiet, if any is held.
    pub fn due(&self) -> Option<Duration> {
        self.windows.values().filter(|p| p.held).map(|p| p.last + QUIET).min()
    }

    /// The window is gone.
    pub fn forget(&mut self, id: WindowId) {
        self.windows.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hints(w: i32) -> Hints {
        (Size::new(w, 0), Size::default())
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn eight_changes_a_second_are_taken_and_the_ninth_holds_the_window() {
        let mut p = HintPace::default();
        let id = WindowId(1);
        let mut fed = hints(0);
        for i in 0..MAX as i32 {
            assert!(p.offer(id, hints(100 + i), fed, ms(10 * i as u64)), "{i}");
            fed = hints(100 + i);
        }
        assert!(!p.offer(id, hints(200), fed, ms(90)));
        assert!(p.held(id));
        // The same hints again are no change, and stay held.
        assert!(!p.offer(id, hints(200), fed, ms(500)));
        assert_eq!(p.due(), Some(ms(90) + QUIET));
        // Quiet for a second: taken again.
        assert!(!p.quiet(ms(1000)));
        assert!(p.quiet(ms(1090)));
        assert!(p.offer(id, hints(200), fed, ms(1100)));
        assert!(!p.held(id));
    }

    #[test]
    fn changes_spread_over_time_are_all_taken() {
        let mut p = HintPace::default();
        let id = WindowId(1);
        let mut fed = hints(0);
        for i in 0..40 {
            assert!(p.offer(id, hints(100 + i), fed, ms(200 * i as u64)), "{i}");
            fed = hints(100 + i);
        }
    }

    #[test]
    fn a_user_action_ends_the_hold_and_a_new_change_restarts_the_count() {
        let mut p = HintPace::default();
        let id = WindowId(1);
        let mut fed = hints(0);
        for i in 0..=MAX as i32 {
            p.offer(id, hints(100 + i), fed, ms(i as u64));
            if !p.held(id) {
                fed = hints(100 + i);
            }
        }
        assert!(p.held(id));
        // A change while held moves the quiet's start.
        assert!(!p.offer(id, hints(300), fed, ms(600)));
        assert_eq!(p.due(), Some(ms(600) + QUIET));
        p.user_action();
        assert!(p.offer(id, hints(300), fed, ms(610)));
        assert_eq!(p.due(), None);
        // Other windows are not held by this one.
        assert!(p.offer(WindowId(2), hints(5), hints(0), ms(611)));
        p.forget(id);
        assert!(!p.held(id));
    }
}
