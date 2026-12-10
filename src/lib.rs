//! metator, the VictiDE window manager.
//!
//! A Wayland client of `limen` that binds `limen_window_management_v1` and
//! decides where windows go; limen moves them there.
//!
//! - [`model`], [`layout`], [`stack`] and [`transition`] are plain data and
//!   functions without Wayland types: the policy, testable on its own.
//! - [`mirror`] keeps what the compositor reports; [`conn`] runs the update
//!   sequence on any `wayland_client::Connection` and turns the model's
//!   targets into requests.
//! - [`bindings`] maps key bindings from `metator.toml` to actions.
//! - [`chrome`] draws window frames, the window menu, the drop hint, the
//!   switcher and the overview with scaena scenes on metator's surfaces.
//! - [`script`] runs the user's Luau scripts: layouts, rules, hooks, key
//!   bindings and actions, sandboxed.
//! - [`x11`] reads X (as a second X client) for the X11 windows that place
//!   themselves: notifications, menus, Steam's toasts.
//!
//! The binary (`src/main.rs`) only parses arguments, starts logging and the
//! configuration watcher, and calls [`conn::run`].

pub mod bindings;
pub mod chrome;
pub mod clients;
pub mod config;
pub mod conn;
pub mod corners;
pub mod effect_hooks;
pub mod effects;
pub mod effects_wire;
pub mod geom;
pub mod grid;
pub mod hint_pace;
pub mod inbox;
pub mod ipc;
pub mod launch;
pub mod layout;
pub mod mirror;
pub mod model;
pub mod motion;
pub mod policy;
pub mod remaps;
pub mod resume_file;
pub mod rules;
pub mod script;
pub mod settle;
// The same file in every VictiDE part: never reformatted here (see its head).
#[rustfmt::skip]
pub mod sockpath;
pub mod stack;
pub mod stacks;
pub mod state_file;
pub mod state_out;
pub mod switch_motion;
pub mod transition;
pub mod watchdog;
pub mod wire;
pub mod x11;

pub use conn::{Error, Exit, Options, run};
