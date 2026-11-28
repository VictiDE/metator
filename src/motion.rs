//! How nodes move to their targets: the one place for motion parameters.
//!
//! limen animates; metator only says with which spring. Every window node
//! gets [`WINDOW`] for position and size when its node is created, and keeps
//! it: later target changes (new layout, mode switch, workspace scroll) then
//! all move the same way, and a target that changes mid-way carries the
//! velocity on.

/// A damped spring of unit mass, as `limen_node_v1.set_motion_spring` takes
/// it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    /// In 1/s². The natural angular frequency is its square root.
    pub stiffness: f64,
    /// 1 is critical damping: the fastest settle without overshoot.
    pub damping_ratio: f64,
}

/// Position and size of windows: critically damped, stiffness 800 (natural
/// frequency about 28 rad/s). It covers 95 % of the way in about 170 ms and
/// never overshoots, which reads as quick but not abrupt.
pub const WINDOW: Spring = Spring {
    stiffness: 800.0,
    damping_ratio: 1.0,
};
