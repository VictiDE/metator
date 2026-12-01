//! Which of metator's proposals a size a window commits answers (found
//! in a soak run).
//!
//! A free window takes the size it commits as its own choice and is
//! proposed it again; a client that paints more slowly than metator
//! proposes answers proposal *N* after *N + 1* went out, and following that
//! late answer as a choice proposes *N* again, then *N + 1* again when its
//! answer comes: two sizes in turn, for as long as nothing else changes
//! (minutes of configures in a soak run).
//!
//! Since the sixth revision of `limen_window_management_v1` the protocol
//! says which proposal a size answers: every `propose_size` carries a
//! serial of metator's (a counter of the connection's, never 0), and
//! `dimensions` the serial of the newest proposal whose configure the
//! window acknowledged before it committed that size, 0 for a size of its
//! own. [`Proposals`] keeps the newest serial sent to one window and tells
//! a committed size apart exactly:
//!
//! - the newest proposal's serial: the window's answer to it, perhaps
//!   rounded or clamped (a terminal's cells, a minimum it does not tell),
//!   followed ([`Answer::Newest`]);
//! - 0: a size of the window's own, followed ([`Answer::Own`]);
//! - any other serial: a late answer to a proposal replaced since, what the
//!   window draws for the moment, not its choice, never proposed back
//!   ([`Answer::Stale`]).
//!
//! limen also reports a commit that answers a newer proposal with the size
//! the window already had (a size it could not take), so a proposal the
//! window refuses is answered too and metator's record follows what the
//! window draws. Nothing is kept per proposal, and nothing expires.
//!
//! The model adds the hard bound ([`LIMIT`]) as a guard: after the last
//! external change it sends one window at most that many new proposals,
//! whatever the client commits (`Model::settling`).

use crate::geom::Size;

/// The most configures metator sends one window after the last external
/// change (an output, the layout, the user, the window's requests): sizes
/// it commits beyond that are drawn, not followed.
pub const LIMIT: u32 = 3;

/// What a committed size is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The answer to the newest proposal (perhaps rounded or clamped): the
    /// window took it.
    Newest,
    /// A late answer to a proposal since replaced: what the window draws
    /// for the moment, not its choice.
    Stale,
    /// A size of the window's own (serial 0).
    Own,
}

impl Answer {
    /// Whether the model follows the size (as the window's size), rather
    /// than only drawing it.
    pub fn followed(self) -> bool {
        self != Answer::Stale
    }
}

/// The serials of the proposals to one window, as far as telling its
/// commits apart needs them.
#[derive(Debug, Clone, Copy, Default)]
pub struct Proposals {
    /// The serial of the newest proposal sent, 0 before the first.
    newest: u32,
    /// The last commit and what it was taken for: the same size stated
    /// again (the connection tells the model a window's size again once
    /// its frame's insets are known) is the same answer.
    last: Option<(Size, Answer)>,
}

impl Proposals {
    /// A size was proposed with `serial` (not 0).
    pub fn proposed(&mut self, serial: u32) {
        debug_assert!(serial != 0, "0 means no proposal in dimensions");
        self.newest = serial;
    }

    /// The window committed `size`, answering the proposal of `serial`
    /// (`dimensions`' serial, 0 for a size of its own): what it is.
    pub fn committed(&mut self, size: Size, serial: u32) -> Answer {
        let answer = if serial == 0 {
            Answer::Own
        } else if serial == self.newest {
            Answer::Newest
        } else {
            Answer::Stale
        };
        self.last = Some((size, answer));
        answer
    }

    /// The size the window has stated again (no new commit): taken as its
    /// last commit was, or as its own if it is another size.
    pub fn restated(&self, size: Size) -> Answer {
        match self.last {
            Some((last, answer)) if last == size => answer,
            _ => Answer::Own,
        }
    }

    /// The serial of the newest proposal sent, 0 before the first.
    pub fn newest(&self) -> u32 {
        self.newest
    }
}

/// Serials for `propose_size`: growing from 1, never 0 (0 in `dimensions`
/// means no proposal), skipping 0 when they wrap.
#[derive(Debug, Clone, Copy, Default)]
pub struct Serials(u32);

impl Serials {
    /// The next serial.
    pub fn next_serial(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(1);
        if self.0 == 0 {
            self.0 = 1;
        }
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(w: i32, h: i32) -> Size {
        Size::new(w, h)
    }

    #[test]
    fn a_late_answer_to_a_replaced_proposal_is_stale() {
        let mut p = Proposals::default();
        p.proposed(1);
        p.proposed(2);
        assert_eq!(p.committed(s(508, 488), 1), Answer::Stale);
        assert_eq!(p.committed(s(508, 518), 2), Answer::Newest);
    }

    /// The documented ambiguity (architecture.md, "Settling"): 500 then 800
    /// proposed, 790 committed. On sizes alone both readings were possible;
    /// the serial says which.
    #[test]
    fn the_same_commit_is_told_apart_by_its_serial() {
        let mut p = Proposals::default();
        p.proposed(1); // 500
        p.proposed(2); // 800
        // A client rounding to cells of 10 that skipped the first.
        assert_eq!(p.committed(s(790, 400), 2), Answer::Newest);
        let mut p = Proposals::default();
        p.proposed(1);
        p.proposed(2);
        // A client with a minimum of 790 that answers the first.
        assert_eq!(p.committed(s(790, 400), 1), Answer::Stale);
        // It answers the second with the size it has: limen reports it.
        assert_eq!(p.committed(s(790, 400), 2), Answer::Newest);
    }

    #[test]
    fn a_size_of_its_own_and_a_restatement() {
        let mut p = Proposals::default();
        assert_eq!(p.committed(s(640, 480), 0), Answer::Own);
        p.proposed(7);
        assert_eq!(p.committed(s(600, 400), 3), Answer::Stale);
        assert_eq!(p.restated(s(600, 400)), Answer::Stale);
        assert_eq!(p.restated(s(601, 400)), Answer::Own);
        assert_eq!(p.newest(), 7);
    }

    #[test]
    fn serials_are_never_0() {
        let mut serials = Serials(u32::MAX - 1);
        assert_eq!(serials.next_serial(), u32::MAX);
        assert_eq!(serials.next_serial(), 1);
        assert_eq!(Serials::default().next_serial(), 1);
    }
}
