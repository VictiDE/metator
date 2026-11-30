//! The switcher and the overview's overlay are surfaces that hold the
//! keyboard while they are open: the switcher sees its modifiers released
//! there, both take Escape, the overview takes what is typed. One that does
//! not hold it cannot be closed from the keyboard, and one that has not
//! drawn is open where nobody sees it; neither may stay open (soak runs found
//! an overview with surfaces of 0 × 0 that took the keyboard, and a
//! switcher left on screen without the keyboard after Alt was released).
//!
//! [`KeyHold`] says, for one such surface, what to do at each update:
//!
//! 1. Until its first picture is on screen it does not get the keyboard
//!    (the focused window keeps it). If it has not drawn within
//!    [`KeyHold::FIRST_FRAME`] of being made, it closes.
//! 2. Once it has drawn, it gets the keyboard (`focus_shell_surface`).
//! 3. If the keyboard has not entered it within [`KeyHold::ENTER`] of that,
//!    it closes (where metator has a keyboard to see it with at all).
//! 4. Once it has the keyboard it stays until it closes; losing the
//!    keyboard closes it (the caller sees `wl_keyboard.leave`).
//!
//! Closing never waits for a key release: a switcher whose modifiers were
//! let go before it had the keyboard reads them from the modifiers the
//! keyboard's `enter` comes with.

use std::time::{Duration, Instant};

/// What to do with the surface now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing yet: look again at this time (or when something happens).
    Wait(Instant),
    /// Give it the keyboard now.
    Focus,
    /// It holds the keyboard, or has been given it and it is on its way.
    Keep,
    /// Close it: it has not drawn, or the keyboard did not come.
    Close(Why),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    NotDrawn,
    NoKeyboard,
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::NotDrawn => write!(
                f,
                "it has not drawn within {} ms of being made",
                KeyHold::FIRST_FRAME.as_millis()
            ),
            Why::NoKeyboard => write!(
                f,
                "the keyboard did not come to it within {} ms",
                KeyHold::ENTER.as_millis()
            ),
        }
    }
}

/// One surface's way to the keyboard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyHold {
    made: Option<Instant>,
    focus_sent: Option<Instant>,
    entered: bool,
}

impl KeyHold {
    /// How long a surface may take to draw its first picture.
    pub const FIRST_FRAME: Duration = Duration::from_secs(3);
    /// How long the keyboard may take to come once it was given.
    pub const ENTER: Duration = Duration::from_secs(1);

    /// Its surface was made now.
    pub fn made(&mut self, now: Instant) {
        *self = KeyHold {
            made: Some(now),
            ..KeyHold::default()
        };
    }

    /// Its surface went.
    pub fn reset(&mut self) {
        *self = KeyHold::default();
    }

    /// The keyboard entered it (`wl_keyboard.enter`).
    pub fn entered(&mut self) {
        self.entered = true;
    }

    /// Whether it is made and the keyboard has not entered it yet: keys
    /// typed now go elsewhere.
    pub fn waits_for_keys(&self) -> bool {
        self.made.is_some() && !self.entered
    }

    /// Whether it was given the keyboard.
    pub fn focus_sent(&self) -> bool {
        self.focus_sent.is_some()
    }

    /// What to do at `now`: `drawn` whether its first picture (of a size)
    /// is on screen, `keyboard` whether metator has a keyboard that would
    /// see it enter.
    pub fn check(&mut self, now: Instant, drawn: bool, keyboard: bool) -> Verdict {
        let Some(made) = self.made else {
            return Verdict::Keep;
        };
        let Some(sent) = self.focus_sent else {
            if drawn {
                self.focus_sent = Some(now);
                return Verdict::Focus;
            }
            let due = made + KeyHold::FIRST_FRAME;
            return if now >= due {
                Verdict::Close(Why::NotDrawn)
            } else {
                Verdict::Wait(due)
            };
        };
        if self.entered || !keyboard {
            return Verdict::Keep;
        }
        let due = sent + KeyHold::ENTER;
        if now >= due {
            Verdict::Close(Why::NoKeyboard)
        } else {
            Verdict::Wait(due)
        }
    }
}
