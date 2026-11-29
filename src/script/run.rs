//! The scripts' part of an update, on the model alone (the connection's
//! side is `glue.rs`): what scripts ask for applied, hooks run for what
//! changed, timers run. Actions the model cannot run itself (starting a
//! program, the switcher, the overview) come back for the connection.
//!
//! Hooks run in rounds: the events of the update's inputs, then the events
//! the hooks' own commands caused, at most [`ROUNDS`] times, so hooks that
//! keep answering each other cannot hold an update.

use serde_json::Value;

use crate::bindings::actions::{self, Dispatch, WmAction};
use crate::model::{Command, Input, Model};

use super::events::{self, Digest};
use super::{Call, Order, Scripts, snapshot};

/// How many rounds of hooks one update runs at most.
pub const ROUNDS: usize = 4;
/// How deep actions may run actions (a script action that runs another).
const DEPTH: usize = 4;

/// Applies what a script asked for; returns what only the connection runs.
pub fn apply(model: &mut Model, scripts: &Scripts, orders: Vec<Order>) -> Vec<WmAction> {
    let mut outside = Vec::new();
    apply_at(model, scripts, orders, 0, &mut outside);
    outside
}

fn apply_at(model: &mut Model, scripts: &Scripts, orders: Vec<Order>, depth: usize, outside: &mut Vec<WmAction>) {
    for order in orders {
        match order {
            Order::Model(command) => model.script_command(command),
            Order::Action(action) => action_at(model, scripts, action, depth, outside),
        }
    }
}

fn action_at(model: &mut Model, scripts: &Scripts, action: WmAction, depth: usize, outside: &mut Vec<WmAction>) {
    match actions::dispatch(&action) {
        Dispatch::Model(command) => model.apply(Input::Command(command)),
        Dispatch::Named(name) => {
            if let Some((output, i)) = model.named_workspace(&name) {
                model.apply(Input::Command(Command::FocusWorkspaceOn {
                    output,
                    workspace: i + 1,
                }));
            }
        }
        Dispatch::Script(call) => {
            if depth >= DEPTH {
                tracing::warn!("scripts: {call:?} not run: actions nested {DEPTH} deep");
                return;
            }
            match scripts.run_call(&call, &snapshot::of(model)) {
                Ok(orders) => apply_at(model, scripts, orders, depth + 1, outside),
                Err(e) => tracing::info!("scripts: {e}"),
            }
        }
        Dispatch::Spawn(_) | Dispatch::Chrome(_) => outside.push(action),
    }
}

/// A script's action or binding, pressed or asked for.
pub fn call(model: &mut Model, scripts: &Scripts, call: &Call) -> Result<Vec<WmAction>, String> {
    let orders = scripts.run_call(call, &snapshot::of(model))?;
    Ok(apply(model, scripts, orders))
}

/// The hooks for what changed since `before`, in rounds.
pub fn hooks(model: &mut Model, scripts: &Scripts, before: &Digest) -> Vec<WmAction> {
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
pub fn timers(model: &mut Model, scripts: &Scripts, now: std::time::Instant) -> Vec<WmAction> {
    let orders = scripts.run_due(now, &snapshot::of(model));
    apply(model, scripts, orders)
}

/// An `eval` with the model as it is: its value and what it asked for.
pub fn eval(model: &mut Model, scripts: &Scripts, code: &str) -> Result<(Value, Vec<WmAction>), String> {
    let (value, orders) = scripts.eval(code, &snapshot::of(model))?;
    Ok((value, apply(model, scripts, orders)))
}
