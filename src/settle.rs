//! Which of metator's proposals a size a window commits answers (found
//! in a soak run).
//!
//! `limen_window_v1.dimensions` carries the committed size only, not the
//! configure it answers. A free window takes the size it commits as its
//! own choice and is proposed it again; a client that paints more slowly
//! than metator proposes answers proposal *N* after *N + 1* went out, and
//! following that late answer as a choice proposes *N* again, then *N + 1*
//! again when its answer comes: two sizes in turn, for as long as nothing
//! else changes (minutes of configures in the second soak).
//!
//! metator knows what it proposed and when. [`Proposals`] keeps the sizes
//! the connection proposed to one window that are still to be answered, in
//! content coordinates as they went out, and tells a committed size apart:
//!
//! - one of them: the answer to it ([`Answer::Newest`] when it was the last
//!   one outstanding, else [`Answer::Stale`]: a late answer to a proposal
//!   since replaced, what the window draws for the moment, not its choice,
//!   never proposed back);
//! - none of them while two or more are outstanding: the late answer,
//!   rounded or clamped (a terminal's cells, limits of its own), to the
//!   oldest of them ([`Answer::Stale`] too);
//! - none of them otherwise: the window's own choice, or its rounding of
//!   the only proposal outstanding ([`Answer::Own`]), taken as before.
//!
//! A client answers configures in order (xdg-shell acks them in order and
//! an ack covers every earlier one), so an answer to proposal *k* means
//! none up to *k* will be answered any more: they are dropped. A size
//! proposed twice (there and back) is answered first as the older one. A
//! proposal of the size the window has is answered without a `dimensions`
//! (unless the window moves away before it gets there), so such a one
//! (*silent*) is never taken for the proposal an unmatched commit answers,
//! and every proposal expires ([`EXPIRY`]) rather than wait for an answer
//! that never comes.
//!
//! Inside the current protocol this is a judgement, and can be wrong for
//! some clients: a commit that matches no proposal while several are
//! outstanding may be the window's rounding of the newest one, after it
//! skipped the others (clients ack only the last of a batch), or a size it
//! chose itself meanwhile. metator then leaves its record at the newest
//! proposal and the window at the size it drew; nothing is fed back, so
//! nothing loops. A serial in `dimensions` echoing the configure it answers
//! would make it exact (`docs/architecture.md`, "Settling").
//!
//! The model adds the hard bound ([`LIMIT`]): after the last external
//! change it sends one window at most that many new proposals, whatever
//! the client commits (`Model::settling`).

use std::collections::VecDeque;
use std::time::Duration;

use crate::geom::Size;

/// How many proposals are kept per window.
pub const HISTORY: usize = 8;

/// How long a proposal waits for its answer. A client that answers later
/// than this has its answer taken as its own choice (and proposed back
/// once, within [`LIMIT`]).
pub const EXPIRY: Duration = Duration::from_secs(5);

/// The most configures metator sends one window after the last external
/// change (an output, the layout, the user, the window's requests): sizes
/// it commits beyond that are drawn, not followed.
pub const LIMIT: u32 = 3;

/// What a committed size is, as far as metator can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The newest proposal: the window took it.
    Newest,
    /// A late answer to a proposal since replaced: what the window draws
    /// for the moment, not its choice.
    Stale,
    /// The window's own choice (or its answer, rounded or clamped, to the
    /// only proposal outstanding).
    Own,
}

/// The proposals of one window that are still to be answered.
#[derive(Debug, Clone, Default)]
pub struct Proposals {
    /// Oldest first.
    sent: VecDeque<Sent>,
    /// The last commit and what it was taken for: the same commit stated
    /// again (the connection tells the model a window's size again once
    /// its frame's insets are known) is the same answer. limen reports a
    /// size only when it changes, so a real commit is never the last one.
    last: Option<(Size, Answer)>,
}

#[derive(Debug, Clone, Copy)]
struct Sent {
    size: Size,
    at: Duration,
    /// The window had this size when it was proposed: answered without a
    /// `dimensions` unless the window moves away first. It is never taken
    /// for the proposal a commit that matches nothing answers.
    silent: bool,
}

impl Proposals {
    /// A size was proposed at `now` (any clock, the same for
    /// [`Proposals::committed`]) to a window that has committed `current`.
    pub fn proposed(&mut self, size: Size, current: Option<Size>, now: Duration) {
        self.sent.push_back(Sent {
            size,
            at: now,
            silent: current == Some(size),
        });
        while self.sent.len() > HISTORY {
            self.sent.pop_front();
        }
    }

    /// The window committed `size` at `now`: what it is.
    pub fn committed(&mut self, size: Size, now: Duration) -> Answer {
        if let Some((last, answer)) = self.last
            && last == size
        {
            return answer;
        }
        self.sent.retain(|s| now.saturating_sub(s.at) <= EXPIRY);
        let loud: Vec<usize> = (0..self.sent.len()).filter(|&i| !self.sent[i].silent).collect();
        let answer = match self.sent.iter().position(|s| s.size == size) {
            // In order: nothing up to it will be answered any more. The
            // oldest of a size proposed twice (there and back) is the one
            // answered first.
            Some(k) => {
                self.sent.drain(..=k);
                if self.sent.is_empty() {
                    Answer::Newest
                } else {
                    Answer::Stale
                }
            }
            // Rounded or clamped, the answer to the oldest of several.
            None if loud.len() >= 2 => {
                self.sent.drain(..=loud[0]);
                Answer::Stale
            }
            // Its own choice, or its answer to the only one outstanding.
            None => {
                if let Some(&k) = loud.first() {
                    self.sent.drain(..=k);
                }
                Answer::Own
            }
        };
        self.last = Some((size, answer));
        answer
    }

    /// The newest proposal still outstanding.
    pub fn newest(&self) -> Option<Size> {
        self.sent.back().map(|s| s.size)
    }

    /// How many proposals are still outstanding.
    pub fn outstanding(&self) -> usize {
        self.sent.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: Duration = Duration::ZERO;

    fn s(w: i32, h: i32) -> Size {
        Size::new(w, h)
    }

    #[test]
    fn a_late_answer_to_a_replaced_proposal_is_stale() {
        let mut p = Proposals::default();
        p.proposed(s(508, 488), Some(s(400, 300)), T0);
        p.proposed(s(508, 518), Some(s(400, 300)), T0);
        assert_eq!(p.committed(s(508, 488), T0), Answer::Stale);
        assert_eq!(p.committed(s(508, 518), T0), Answer::Newest);
        assert_eq!(p.outstanding(), 0);
    }

    #[test]
    fn a_rounded_answer_to_the_only_proposal_is_taken() {
        let mut p = Proposals::default();
        p.proposed(s(500, 400), Some(s(320, 240)), T0);
        assert_eq!(p.committed(s(496, 391), T0), Answer::Own);
        // Proposed back what it has: answered without a commit.
        p.proposed(s(496, 391), Some(s(496, 391)), T0);
        p.proposed(s(800, 600), Some(s(496, 391)), T0);
        assert_eq!(
            p.committed(s(792, 595), T0),
            Answer::Own,
            "the silent one is not waited for"
        );
    }

    #[test]
    fn rounded_answers_to_older_proposals_are_stale() {
        let mut p = Proposals::default();
        for w in [500, 520, 540] {
            p.proposed(s(w, 400), Some(s(320, 240)), T0);
        }
        assert_eq!(p.committed(s(496, 391), T0), Answer::Stale);
        assert_eq!(p.committed(s(512, 391), T0), Answer::Stale);
        assert_eq!(p.committed(s(536, 391), T0), Answer::Own);
    }

    #[test]
    fn there_and_back_is_answered_in_order() {
        let mut p = Proposals::default();
        p.proposed(s(800, 600), None, T0);
        p.proposed(s(1920, 1040), None, T0);
        p.proposed(s(800, 600), None, T0);
        assert_eq!(p.committed(s(800, 600), T0), Answer::Stale);
        assert_eq!(p.committed(s(1920, 1040), T0), Answer::Stale);
        assert_eq!(p.committed(s(800, 600), T0), Answer::Newest);
    }

    #[test]
    fn the_same_commit_again_is_the_same_answer_and_old_proposals_expire() {
        let mut p = Proposals::default();
        p.proposed(s(500, 400), None, T0);
        p.proposed(s(600, 400), None, T0);
        assert_eq!(p.committed(s(500, 400), T0), Answer::Stale);
        assert_eq!(p.committed(s(500, 400), T0), Answer::Stale);
        assert_eq!(p.outstanding(), 1);
        assert_eq!(p.committed(s(700, 500), T0 + EXPIRY * 2), Answer::Own);
        assert_eq!(p.newest(), None);
    }
}
