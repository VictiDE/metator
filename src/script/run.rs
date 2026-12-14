//! The scripts' part of an update, on the model alone (the connection's
//! side is `glue.rs`): what scripts ask for applied, hooks run for what
//! changed, timers run. Actions the model cannot run itself (starting a
//! program, the switcher, the overview) come back for the connection.
//!
//! Hooks run in rounds: the events of the update's inputs, then the events
//! the hooks' own commands caused, at most [`ROUNDS`] times, so hooks that
//! keep answering each other cannot hold an update.

use serde_json::Value;
use victi_config::Action;

use crate::bindings::Bound;
use crate::bindings::actions::{self, Dispatch};
use crate::layout::Kind;
use crate::model::{Command, Input, Model};

use super::events::{self, Digest};
use super::{Call, Order, Scripts, snapshot};

/// How many rounds of hooks one update runs at most.
pub const ROUNDS: usize = 4;
/// How deep actions may run actions (a script action that runs another).
const DEPTH: usize = 4;

/// What only the connection runs: an action (a program to start, the
/// switcher, the overview), or a program a plugin starts.
#[derive(Debug, Clone, PartialEq)]
pub enum Outside {
    Action(Action),
    /// Started as the plugin's (`bindings::actions::spawn_for_plugin`).
    PluginSpawn {
        plugin: String,
        command: Vec<String>,
    },
}

/// Applies what a script asked for; returns what only the connection runs.
pub fn apply(model: &mut Model, scripts: &Scripts, orders: Vec<Order>) -> Vec<Outside> {
    let mut outside = Vec::new();
    apply_at(model, scripts, orders, 0, &mut outside);
    outside
}

fn apply_at(model: &mut Model, scripts: &Scripts, orders: Vec<Order>, depth: usize, outside: &mut Vec<Outside>) {
    for order in orders {
        match order {
            Order::Model(command) => model.script_command(command),
            Order::PluginSpawn { plugin, command } => outside.push(Outside::PluginSpawn { plugin, command }),
            Order::Run(Bound::Action(action)) => action_at(model, action, outside),
            Order::Run(Bound::Script(call)) => {
                if let Err(e) = call_at(model, scripts, &call, depth, outside) {
                    tracing::info!("scripts: {e}");
                }
            }
            // A script cannot press a plugin's shortcut.
            Order::Run(Bound::Plugin { .. }) => {}
            Order::Plugin(inner) => {
                let window = match &*inner {
                    Order::Model(command) => command.window(),
                    _ => None,
                };
                match model.plugin_order_refused(window) {
                    Some(why) => tracing::info!("scripts: a plugin's order is not applied: {why}"),
                    None => apply_at(model, scripts, vec![*inner], depth, outside),
                }
            }
        }
    }
}

fn action_at(model: &mut Model, action: Action, outside: &mut Vec<Outside>) {
    match actions::dispatch(&action) {
        Dispatch::Model(command) => model.apply(Input::Command(command)),
        Dispatch::Named(named) => {
            if let Some(command) = actions::resolve(model, &named) {
                model.apply(Input::Command(command));
            }
        }
        Dispatch::Spawn(_) | Dispatch::Chrome(_) | Dispatch::KeyboardLayout(_) | Dispatch::ShortcutsInhibitor => {
            outside.push(Outside::Action(action))
        }
    }
}

fn call_at(
    model: &mut Model,
    scripts: &Scripts,
    call: &Call,
    depth: usize,
    outside: &mut Vec<Outside>,
) -> Result<(), String> {
    if let Call::SetLayout { name } = call {
        let kind = Kind::from_name(name).ok_or_else(|| format!("unknown layout \"{name}\""))?;
        model.apply(Input::Command(Command::SetLayout(kind)));
        return Ok(());
    }
    if depth >= DEPTH {
        return Err(format!("{call:?} not run: actions nested {DEPTH} deep"));
    }
    let orders = scripts.run_call(call, &snapshot::of(model))?;
    apply_at(model, scripts, orders, depth + 1, outside);
    Ok(())
}

/// A script's action or binding, pressed or asked for, or `set-layout` of a
/// scripted layout.
pub fn call(model: &mut Model, scripts: &Scripts, call: &Call) -> Result<Vec<Outside>, String> {
    let mut outside = Vec::new();
    call_at(model, scripts, call, 0, &mut outside)?;
    Ok(outside)
}

/// The hooks for what changed since `before`, in rounds.
pub fn hooks(model: &mut Model, scripts: &Scripts, before: &Digest) -> Vec<Outside> {
    let mut outside = Vec::new();
    let mut before = before.clone();
    for round in 0..ROUNDS {
        let after = events::digest(model);
        let events = events::between(&before, &after, model);
        if events.is_empty() {
            return outside;
        }
        let snap: Value = snapshot::of(model);
        let orders = scripts.fire(&events, &snap);
        before = after;
        if orders.is_empty() {
            return outside;
        }
        apply_at(model, scripts, orders, 0, &mut outside);
        if round + 1 == ROUNDS {
            tracing::warn!("scripts: hooks still changing things after {ROUNDS} rounds; the rest waits");
        }
    }
    outside
}

/// The timers due at `now`.
pub fn timers(model: &mut Model, scripts: &Scripts, now: std::time::Instant) -> Vec<Outside> {
    let orders = scripts.run_due(now, &snapshot::of(model));
    apply(model, scripts, orders)
}

/// An `eval` with the model as it is: its value and what it asked for.
pub fn eval(model: &mut Model, scripts: &Scripts, code: &str) -> Result<(Value, Vec<Outside>), String> {
    let (value, orders) = scripts.eval(code, &snapshot::of(model))?;
    Ok((value, apply(model, scripts, orders)))
}
