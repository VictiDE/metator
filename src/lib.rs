//! metator, the VictiDE window manager.
//!
//! A Wayland client of `limen` that binds `limen_window_management_v1` and
//! decides where windows go; limen moves them there.
//!
//! - [`model`], [`layout`], [`stack`] and [`transition`] are plain data and
//!   functions without Wayland types: the policy, testable on its own.
//!
//! The Wayland side (the connection, the mirror, bindings) follows.

pub mod config;
pub mod geom;
pub mod layout;
pub mod model;
pub mod motion;
pub mod stack;
pub mod transition;
