//! Free (stacking) windows.
//!
//! `place` decides where a free window appears; `interact` computes moves
//! and resizes with the pointer, `snap` snapping to an output's edges and
//! magnetic edges (the model runs them).

pub mod interact;
pub mod place;
pub mod snap;
