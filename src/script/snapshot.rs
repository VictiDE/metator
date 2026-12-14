//! The model as scripts read it: plain data, built when a script is called
//! and handed over read-only (`metator.state()`, the hooks' events). Window
//! and workspace ids are the model's numbers, which scripts give back to
//! address commands; `identifier` is limen's name the shell's socket uses.

use serde_json::{Value, json};

use crate::geom::IRect;
use crate::model::{Model, WindowId, WindowInfo};

fn rect(r: IRect) -> Value {
    json!({ "x": r.x, "y": r.y, "w": r.w, "h": r.h })
}

/// What a new window says about itself, for rule matchers (before it has
/// a place). `secret`: what the window rules say of it
/// (`crate::rules::is_secret`).
pub fn info(id: WindowId, info: &WindowInfo, secret: bool) -> Value {
    json!({
        "id": id.0,
        "identifier": info.identifier,
        "app_id": info.app_id,
        "title": info.title,
        "secret": secret,
        "parent": info.parent.map(|p| p.0),
        "modal": info.modal,
        "min": { "w": info.min_size.w, "h": info.min_size.h },
        "max": { "w": info.max_size.w, "h": info.max_size.h },
        "fixed": info.fixed_size().is_some(),
        "pid": info.pid,
    })
}

/// What a plugin's script is told instead of `value` (the model, an
/// event, a layout's windows, a rule's window): every window marked
/// `secret` keeps its id, its program and its place, but its `title` (and
/// an event's `old` title) is empty, as the shell tells a plugin
/// (victi-shell's `asks::title_told`). The person's own scripts are told
/// the titles as they are.
pub fn without_secret_titles(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map.get("secret") == Some(&Value::Bool(true)) {
                for key in ["title", "old"] {
                    if let Some(v) = map.get_mut(key)
                        && !v.is_null()
                    {
                        *v = Value::String(String::new());
                    }
                }
            }
            map.values_mut().for_each(without_secret_titles);
        }
        Value::Array(items) => items.iter_mut().for_each(without_secret_titles),
        _ => {}
    }
}

/// One window as scripts see it; `Null` if there is no such window.
pub fn window(model: &Model, id: WindowId) -> Value {
    let Some(w) = model.window(id) else {
        return Value::Null;
    };
    let output = model.output_of(w.workspace);
    let index = output.and_then(|o| o.workspaces.iter().position(|ws| ws.id == w.workspace));
    let free = !model.mode().tiled() || w.floating;
    let mut v = info(id, &w.info, crate::rules::is_secret(model.rules(), &w.info));
    let map = v.as_object_mut().expect("an object");
    let extra = json!({
        "output": output.map(|o| o.key.clone()),
        "workspace": index.map(|i| i + 1),
        "workspace_id": w.workspace.0,
        "focused": model.focus() == Some(id),
        "visible": model.is_shown(id),
        "tiled": !free && !w.fullscreen,
        "floating": w.floating,
        "maximized": w.maximized,
        "fullscreen": w.fullscreen,
        "minimized": w.minimized,
        "urgent": w.urgent,
        "always_on_top": w.on_top,
        "all_workspaces": w.sticky,
        "scratchpad": w.scratch,
        "rect": model.drawn_rect(id).map(rect),
        "free": w.free.map(rect),
    });
    if let Value::Object(extra) = extra {
        map.extend(extra);
    }
    v
}

/// Everything: the mode, the focus, the outputs with their workspaces,
/// every window, the layouts there are.
pub fn of(model: &Model) -> Value {
    let mut windows = Vec::new();
    let mut outputs = Vec::new();
    for output in model.outputs() {
        let mut workspaces = Vec::new();
        for (i, ws) in output.workspaces.iter().enumerate() {
            let mut ids = ws.layout().windows();
            ids.extend(
                ws.windows
                    .iter()
                    .filter(|w| !ids.contains(w))
                    .copied()
                    .collect::<Vec<_>>(),
            );
            workspaces.push(json!({
                "id": ws.id.0,
                "index": i + 1,
                "name": ws.name,
                "output": output.key,
                "shown": i == output.active,
                "layout": ws.layout().name(),
                "windows": ids.iter().map(|w| w.0).collect::<Vec<_>>(),
                "focused": model.focus().is_some_and(|f| ws.windows.contains(&f)),
            }));
            windows.extend(ids.iter().map(|&id| window(model, id)));
        }
        outputs.push(json!({
            "id": output.id.0,
            "name": output.key,
            "area": rect(output.area),
            "geometry": rect(output.geometry),
            "focused": model.focused_output() == Some(output.id),
            "workspace": output.active + 1,
            "workspaces": workspaces,
        }));
    }
    for ws in model.homeless() {
        windows.extend(ws.windows.iter().map(|&id| window(model, id)));
    }
    json!({
        "mode": model.mode().name(),
        "focus": model.focus().map(|f| f.0),
        "outputs": outputs,
        "windows": windows,
        "layouts": model.layout_names(),
    })
}
