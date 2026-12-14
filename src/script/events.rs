//! What the hooks hear: the difference between the model before and after
//! (part of) an update, as named events with read-only payloads.
//!
//! A [`Digest`] is taken before the update's inputs are applied; after them
//! [`between`] says what changed, in a fixed order: outputs added, windows
//! opened, titles changed, windows that became urgent, focus, the shown
//! workspaces, windows closed, outputs removed. Within a kind, by id. So
//! the same inputs give the same events in the same order.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::model::{Model, OutputId, WindowId, WorkspaceId};

use super::snapshot;

/// Every event a hook may listen to.
pub const NAMES: &[&str] = &[
    "window-opened",
    "window-closed",
    "focus-changed",
    "workspace-changed",
    "output-added",
    "output-removed",
    "title-changed",
    "urgent",
    "switch",
];

#[derive(Debug, Clone, PartialEq)]
struct WindowDigest {
    app_id: Option<String>,
    title: Option<String>,
    identifier: Option<String>,
    urgent: bool,
    /// What the window rules said of it then (`crate::rules::is_secret`):
    /// a plugin's script is told no title it had while secret.
    secret: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct OutputDigest {
    key: String,
    shown: Option<(WorkspaceId, usize, Option<String>)>,
}

/// What the events are worked out from.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Digest {
    windows: BTreeMap<WindowId, WindowDigest>,
    focus: Option<WindowId>,
    outputs: BTreeMap<OutputId, OutputDigest>,
    /// How many switch changes the model had seen.
    switches: u64,
}

/// The model's digest now.
pub fn digest(model: &Model) -> Digest {
    Digest {
        windows: model
            .windows()
            .map(|w| {
                (
                    w.id,
                    WindowDigest {
                        app_id: w.info.app_id.clone(),
                        title: w.info.title.clone(),
                        identifier: w.info.identifier.clone(),
                        urgent: w.urgent,
                        secret: crate::rules::is_secret(model.rules(), &w.info),
                    },
                )
            })
            .collect(),
        focus: model.focus(),
        switches: model.switch_count(),
        outputs: model
            .outputs()
            .iter()
            .map(|o| {
                (
                    o.id,
                    OutputDigest {
                        key: o.key.clone(),
                        shown: o.active_workspace().map(|w| (w.id, o.active + 1, w.name.clone())),
                    },
                )
            })
            .collect(),
    }
}

fn output_json(id: OutputId, o: &OutputDigest) -> Value {
    json!({ "id": id.0, "name": o.key })
}

/// What happened between two digests, as (event, payload).
pub fn between(before: &Digest, after: &Digest, model: &Model) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    for (id, o) in &after.outputs {
        if !before.outputs.contains_key(id) {
            out.push(("output-added", json!({ "output": output_json(*id, o) })));
        }
    }
    for id in after.windows.keys() {
        if !before.windows.contains_key(id) {
            out.push(("window-opened", json!({ "window": snapshot::window(model, *id) })));
        }
    }
    for (id, now) in &after.windows {
        if let Some(was) = before.windows.get(id)
            && was.title != now.title
        {
            // `secret`: the old title or the new one was a secret window's
            // (a private window's title says so only once it is one).
            out.push((
                "title-changed",
                json!({ "window": snapshot::window(model, *id), "old": was.title, "secret": was.secret || now.secret }),
            ));
        }
    }
    for (id, now) in &after.windows {
        if now.urgent && before.windows.get(id).is_none_or(|w| !w.urgent) {
            out.push(("urgent", json!({ "window": snapshot::window(model, *id) })));
        }
    }
    if before.focus != after.focus {
        out.push((
            "focus-changed",
            json!({
                "window": after.focus.map_or(Value::Null, |f| snapshot::window(model, f)),
                "previous": before.focus.map(|f| f.0),
            }),
        ));
    }
    for (id, o) in &after.outputs {
        let was = before.outputs.get(id).and_then(|b| b.shown.as_ref());
        if let Some((ws, index, name)) = &o.shown
            && was.is_none_or(|(w, ..)| w != ws)
        {
            out.push((
                "workspace-changed",
                json!({
                    "output": output_json(*id, o),
                    "workspace": { "id": ws.0, "index": index, "name": name },
                    "previous": was.map(|(w, ..)| w.0),
                }),
            ));
        }
    }
    for (id, w) in &before.windows {
        if !after.windows.contains_key(id) {
            out.push((
                "window-closed",
                json!({ "window": { "id": id.0, "app_id": w.app_id, "title": w.title, "identifier": w.identifier, "secret": w.secret } }),
            ));
        }
    }
    for (id, o) in &before.outputs {
        if !after.outputs.contains_key(id) {
            out.push(("output-removed", json!({ "output": output_json(*id, o) })));
        }
    }
    // Every change of a switch, in order, none merged.
    if after.switches > before.switches {
        for (kind, on) in model.switch_changes_since(before.switches) {
            out.push(("switch", json!({ "kind": kind.name(), "on": on })));
        }
    }
    out
}
