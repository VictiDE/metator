//! Touchpad gestures (`limen_gesture_binding_v1`): fixed bindings, made on
//! every seat like the pointer bindings, without modifiers.
//!
//! - **Three fingers across**: the focused output's strip of scrolling
//!   columns follows the fingers (its group in direct mode), freely between
//!   the offsets it may rest at and held back past them by a rubber band
//!   (`layout::view::rubber_band`). On release it comes to rest on a snap
//!   point, a column's edge or centre, the one nearest to where the
//!   fingers' speed would carry it (a third of a second of it, decelerating
//!   as niri's and GNOME's swipes do), and the furthest column it then
//!   shows whole in the swipe's direction takes focus
//!   ([`Command::FlickStrip`], `layout::view`); the group's spring takes it
//!   there from the fingers' speed. In the other layouts and in stacking
//!   mode a swipe long or quick enough focuses the window on that side.
//! - **Three fingers up or down**: the workspace below or above (as the
//!   content follows the fingers: up shows the one below).
//! - **Four fingers up**: the overview opens; **down**: it closes. The
//!   overview follows the fingers one to one as they go (`chrome::zoom`)
//!   and settles with its spring when they lift. `[overview]
//!   gesture_fingers` makes it three fingers (the workspaces' swipe up and
//!   down is then the overview's) or none.
//!
//! A swipe's axis is decided once the fingers moved [`LOCK`] pixels; it
//! keeps it to the end. A cancelled gesture (a finger more or less) does
//! nothing, and a strip it moved springs back (and an overview it moved
//! goes back to where it was).

use std::collections::{HashMap, HashSet};

use limen_protocols::window_management::client::limen_gesture_binding_v1::{self, LimenGestureBindingV1};
use limen_protocols::window_management::client::limen_seat_v1::{GestureKind, LimenSeatV1, Modifiers};
use wayland_client::backend::ObjectId;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

use crate::conn::{Pending, Wm};
use crate::layout::Horizontal;
use crate::layout::view::{projected, rubber_band, rubber_band_slope};
use crate::mirror::SeatId;
use crate::model::{StripView, Vertical, WorkspaceId};

/// The fingers of the swipe that scrolls the strip and switches workspaces.
pub const SWIPE_FINGERS: u32 = 3;
/// The fingers of the swipe that opens and closes the overview, unless
/// `[overview] gesture_fingers` says otherwise.
pub const OVERVIEW_FINGERS: u32 = 4;
/// Logical pixels the fingers move before the swipe's axis is decided.
pub const LOCK: f64 = 16.0;
/// A swipe at least this long (logical pixels) switches workspace, focus or
/// the overview...
pub const STEP: f64 = 80.0;
/// ... and so does a shorter one released at least this fast (logical
/// pixels per second).
pub const FLICK: f64 = 600.0;
/// How far past the offsets it may rest at the strip follows the fingers at
/// most, as a part of the view's width (the rubber band's limit).
pub const OVERSHOOT: f64 = 0.1;

/// Which way a swipe goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Across,
    Down,
}

/// A gesture as metator receives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GestureEvent {
    Begin {
        fingers: u32,
    },
    /// Total motion since the begin.
    Update {
        dx: f64,
        dy: f64,
    },
    End {
        cancelled: bool,
        vx: f64,
        vy: f64,
    },
}

/// What a gesture does when it ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    Nothing,
    /// The strip was let go of `moved` pixels from where it was (positive:
    /// right), and its speed would carry it `projected` pixels.
    Scroll {
        moved: f64,
        projected: f64,
    },
    Focus(Horizontal),
    Workspace(Vertical),
    /// Open (true) or close the overview.
    Overview(bool),
}

impl Gesture {
    /// Whether this is the overview's swipe (with `overview` fingers):
    /// once it goes up or down, the overview follows it.
    pub fn is_overview(&self, overview: Option<u32>) -> bool {
        overview == Some(self.fingers) && self.axis == Some(Axis::Down)
    }
}

/// One gesture from its begin to its end.
#[derive(Debug, Clone, PartialEq)]
pub struct Gesture {
    pub fingers: u32,
    pub axis: Option<Axis>,
    pub dx: f64,
    pub dy: f64,
    /// The strip it moves, as it was at the begin; `None` where there is
    /// none (another layout, stacking mode, the overview open).
    pub strip: Option<StripView>,
}

impl Gesture {
    pub fn new(fingers: u32, strip: Option<StripView>) -> Gesture {
        Gesture {
            fingers,
            axis: None,
            dx: 0.0,
            dy: 0.0,
            strip: strip.filter(|_| fingers == SWIPE_FINGERS),
        }
    }

    /// The fingers' total motion; decides the axis once it is long enough.
    pub fn moved(&mut self, dx: f64, dy: f64) {
        if !(dx.is_finite() && dy.is_finite()) {
            return;
        }
        self.dx = dx;
        self.dy = dy;
        if self.axis.is_none() && dx.hypot(dy) >= LOCK {
            self.axis = Some(if dx.abs() >= dy.abs() { Axis::Across } else { Axis::Down });
        }
    }

    /// The strip this gesture moves now, and the scroll offset it shows it
    /// at: the fingers' motion, held back past the offsets it may rest at.
    pub fn strip_scroll(&self) -> Option<(WorkspaceId, f64)> {
        let strip = self.strip?;
        if self.axis != Some(Axis::Across) {
            return None;
        }
        let s = rubber_band(strip.scroll - self.dx, strip.min, strip.max, strip.width * OVERSHOOT);
        Some((strip.workspace, s))
    }

    /// The speed the strip moves at for fingers moving at `vx`: slower past
    /// its ends, where the rubber band holds it.
    pub fn strip_speed(&self, vx: f64) -> f64 {
        let Some(strip) = self.strip else {
            return vx;
        };
        let vx = if vx.is_finite() { vx } else { 0.0 };
        vx * rubber_band_slope(strip.scroll - self.dx, strip.min, strip.max, strip.width * OVERSHOOT)
    }

    /// What it does as it ends with the release speed `vx`, `vy`.
    pub fn ended(&self, cancelled: bool, vx: f64, vy: f64) -> Outcome {
        if cancelled {
            return Outcome::Nothing;
        }
        let (vx, vy) = (
            if vx.is_finite() { vx } else { 0.0 },
            if vy.is_finite() { vy } else { 0.0 },
        );
        let far = |d: f64, v: f64| d.abs() >= STEP || (v.abs() >= FLICK && d.signum() == v.signum() && d != 0.0);
        match (self.fingers, self.axis) {
            (SWIPE_FINGERS, Some(Axis::Across)) => {
                if let Some((_, at)) = self.strip_scroll() {
                    // Where the fingers left it, and where its speed would
                    // carry it from there.
                    let strip = self.strip.expect("a strip scrolls");
                    let moved = strip.scroll - at;
                    Outcome::Scroll {
                        moved,
                        projected: projected(moved, self.strip_speed(vx)),
                    }
                } else if far(self.dx, vx) {
                    // The content follows the fingers: moving them right
                    // brings the window on the left.
                    Outcome::Focus(if self.dx > 0.0 {
                        Horizontal::Left
                    } else {
                        Horizontal::Right
                    })
                } else {
                    Outcome::Nothing
                }
            }
            (SWIPE_FINGERS, Some(Axis::Down)) if far(self.dy, vy) => {
                Outcome::Workspace(if self.dy < 0.0 { Vertical::Down } else { Vertical::Up })
            }
            (OVERVIEW_FINGERS, Some(Axis::Down)) if far(self.dy, vy) => Outcome::Overview(self.dy < 0.0),
            _ => Outcome::Nothing,
        }
    }
}

struct Registered {
    proxy: LimenGestureBindingV1,
    fingers: u32,
    seat: SeatId,
}

/// The gesture bindings registered with the compositor, and the gesture
/// under way.
#[derive(Default)]
pub struct Gestures {
    registered: HashMap<ObjectId, Registered>,
    seats: HashSet<SeatId>,
    /// The fingers of the overview's swipe (`[overview] gesture_fingers`);
    /// `None`: no swipe opens it.
    overview: Option<u32>,
    /// Whether [`Gestures::overview`] was set (the default before).
    overview_set: bool,
    /// The overview's progress when its swipe began (0 closed, 1 open).
    pub overview_from: Option<f64>,
    /// The gesture under way, from its begin to its end.
    pub active: Option<Gesture>,
    /// The strip a gesture holds in direct mode, and where it was last put.
    pub held: Option<(WorkspaceId, f64)>,
    /// A strip let go of at the end of a gesture, with the release speed:
    /// `end_direct` goes with the update's targets.
    pub released: Option<(WorkspaceId, f64)>,
}

impl Gestures {
    /// Whether the bindings are on this seat.
    pub fn has_seat(&self, seat: SeatId) -> bool {
        self.seats.contains(&seat)
    }

    /// The fingers of the overview's swipe.
    pub fn overview_fingers(&self) -> Option<u32> {
        if self.overview_set {
            self.overview
        } else {
            Some(OVERVIEW_FINGERS)
        }
    }

    /// Sets the overview's fingers: the bindings are made again on every
    /// seat when they change (at the next update's `sync_more`).
    pub fn set_overview_fingers(&mut self, fingers: Option<u32>) {
        if self.overview_set && self.overview == fingers {
            return;
        }
        let changed = self.overview_fingers() != fingers;
        self.overview = fingers;
        self.overview_set = true;
        if changed {
            self.destroy_all();
        }
    }

    /// Creates and enables the bindings on a seat (update state).
    pub fn register_seat(&mut self, seat_id: SeatId, seat: &LimenSeatV1, qh: &QueueHandle<Wm>) {
        self.seats.insert(seat_id);
        let mut all = vec![SWIPE_FINGERS];
        if let Some(f) = self.overview_fingers().filter(|f| *f != SWIPE_FINGERS) {
            all.push(f);
        }
        for fingers in all {
            let proxy = seat.get_gesture_binding(GestureKind::Swipe, fingers, Modifiers::empty(), qh, ());
            proxy.enable();
            self.registered.insert(
                proxy.id(),
                Registered {
                    proxy,
                    fingers,
                    seat: seat_id,
                },
            );
        }
    }

    pub fn remove_seat(&mut self, seat: SeatId) {
        self.seats.remove(&seat);
        self.registered.retain(|_, r| {
            if r.seat == seat {
                r.proxy.destroy();
            }
            r.seat != seat
        });
    }

    pub fn destroy_all(&mut self) {
        for (_, r) in self.registered.drain() {
            r.proxy.destroy();
        }
        self.seats.clear();
    }
}

impl Dispatch<LimenGestureBindingV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        proxy: &LimenGestureBindingV1,
        event: limen_gesture_binding_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(registered) = wm.wire.gestures.registered.get(&proxy.id()) else {
            return;
        };
        let event = match event {
            // What is under the pointer is not used: the focused output's
            // strip moves, as the keys move it.
            limen_gesture_binding_v1::Event::Begin { .. } => GestureEvent::Begin {
                fingers: registered.fingers,
            },
            limen_gesture_binding_v1::Event::Update { dx, dy, .. } => GestureEvent::Update { dx, dy },
            limen_gesture_binding_v1::Event::End {
                cancelled,
                velocity_x,
                velocity_y,
            } => GestureEvent::End {
                cancelled: cancelled != 0,
                vx: velocity_x,
                vy: velocity_y,
            },
            _ => return,
        };
        wm.pending.push(Pending::Gesture(event));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip() -> StripView {
        StripView {
            workspace: WorkspaceId(1),
            scroll: 100.0,
            min: -500.0,
            max: 900.0,
            width: 1000.0,
        }
    }

    #[test]
    fn the_axis_is_decided_once_and_kept() {
        let mut g = Gesture::new(3, Some(strip()));
        g.moved(5.0, 3.0);
        assert_eq!(g.axis, None);
        g.moved(20.0, 4.0);
        assert_eq!(g.axis, Some(Axis::Across));
        g.moved(0.0, 400.0);
        assert_eq!(g.axis, Some(Axis::Across), "kept to the end");
        let mut g = Gesture::new(3, Some(strip()));
        g.moved(-3.0, -30.0);
        assert_eq!(g.axis, Some(Axis::Down));
        assert_eq!(g.strip_scroll(), None, "a swipe up does not move the strip");
    }

    #[test]
    fn the_strip_follows_the_fingers_and_is_held_back_past_its_ends() {
        let mut g = Gesture::new(3, Some(strip()));
        g.moved(-200.0, 0.0);
        assert_eq!(
            g.strip_scroll(),
            Some((WorkspaceId(1), 300.0)),
            "fingers left: content left"
        );
        assert_eq!(g.strip_speed(-700.0), -700.0, "within its range at the fingers' speed");
        g.moved(700.0, 0.0);
        // 100 - 700 = -600: 100 past the start, held back by the band (a
        // limit of 100, a tenth of the view): 100 * (1 - 1 / 1.5).
        let (_, s) = g.strip_scroll().unwrap();
        assert!((s - (-500.0 - 100.0 / 3.0)).abs() < 1e-9, "{s}");
        assert!(g.strip_speed(1000.0) < 500.0, "slower past the end");
        g.moved(-900.0, 0.0);
        let (_, s) = g.strip_scroll().unwrap();
        assert!(s > 900.0 && s < 940.0, "{s}");
        // However far: never past the limit.
        g.moved(-90_000.0, 0.0);
        let (_, s) = g.strip_scroll().unwrap();
        assert!(s < 1000.0, "{s}");
        // Four fingers never move it.
        let mut g = Gesture::new(4, Some(strip()));
        g.moved(-200.0, 0.0);
        assert_eq!(g.strip_scroll(), None);
    }

    #[test]
    fn what_a_swipe_does_when_it_ends() {
        let ended = |fingers, strip: Option<StripView>, dx, dy, vx, vy| {
            let mut g = Gesture::new(fingers, strip);
            g.moved(dx, dy);
            g.ended(false, vx, vy)
        };
        assert_eq!(
            ended(3, Some(strip()), -200.0, 0.0, 0.0, 0.0),
            Outcome::Scroll {
                moved: -200.0,
                projected: -200.0
            }
        );
        assert_eq!(
            ended(3, Some(strip()), -200.0, 0.0, -1000.0, 0.0),
            Outcome::Scroll {
                moved: -200.0,
                projected: projected(-200.0, -1000.0)
            }
        );
        // Without a strip: the neighbour, when it is far or quick enough.
        assert_eq!(ended(3, None, 100.0, 0.0, 0.0, 0.0), Outcome::Focus(Horizontal::Left));
        assert_eq!(ended(3, None, -100.0, 0.0, 0.0, 0.0), Outcome::Focus(Horizontal::Right));
        assert_eq!(ended(3, None, -30.0, 0.0, -50.0, 0.0), Outcome::Nothing);
        assert_eq!(
            ended(3, None, -30.0, 0.0, -900.0, 0.0),
            Outcome::Focus(Horizontal::Right)
        );
        assert_eq!(ended(3, None, -30.0, 0.0, 900.0, 0.0), Outcome::Nothing, "flicked back");
        // Up and down: workspaces.
        assert_eq!(
            ended(3, Some(strip()), 0.0, -120.0, 0.0, 0.0),
            Outcome::Workspace(Vertical::Down)
        );
        assert_eq!(ended(3, None, 0.0, 120.0, 0.0, 0.0), Outcome::Workspace(Vertical::Up));
        assert_eq!(ended(3, None, 0.0, 40.0, 0.0, 0.0), Outcome::Nothing);
        // Four fingers: the overview.
        assert_eq!(ended(4, None, 0.0, -120.0, 0.0, 0.0), Outcome::Overview(true));
        assert_eq!(ended(4, None, 0.0, 120.0, 0.0, 0.0), Outcome::Overview(false));
        assert_eq!(ended(4, None, -120.0, 0.0, 0.0, 0.0), Outcome::Nothing);
        // Too short to have an axis: nothing.
        assert_eq!(ended(3, Some(strip()), 5.0, 5.0, 3000.0, 0.0), Outcome::Nothing);
    }

    #[test]
    fn a_cancelled_gesture_does_nothing() {
        let mut g = Gesture::new(3, Some(strip()));
        g.moved(-300.0, 0.0);
        assert_eq!(g.ended(true, 0.0, 0.0), Outcome::Nothing);
        let mut g = Gesture::new(4, None);
        g.moved(0.0, -300.0);
        assert_eq!(g.ended(true, 0.0, 0.0), Outcome::Nothing);
    }
}
