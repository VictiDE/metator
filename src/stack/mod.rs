//! Free (stacking) windows.
//!
//! `place` decides where a free window appears; `interact` computes moves
//! and resizes with the pointer (the model runs them). Snapping is not
//! built yet.

pub mod interact;
pub mod place;
