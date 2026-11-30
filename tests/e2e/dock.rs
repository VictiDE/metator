//! What the shell's dock asks of metator, under the real headless limen
//! with victi-shell's `wm/` scenes: the overview of one program's windows
//! from every workspace (`action overview --app ID`), picked with the
//! pointer, left with Escape, narrowed by typing; and what the socket says
//! of the overlays meanwhile. Pictures go to `target/tmp/e2e/dock-*`.

use serde_json::Value;

use super::frames::{KEY_ESC, setup, shell_focused, shells, shells_shown};
use super::{BTN_LEFT, Session, Setup};

const KEY_S: u32 = 31;
const KEY_X: u32 = 45;
const KEY_BACKSPACE: u32 = 14;

/// A window in limen's state by its identifier (metator's `windows[].id`).
fn by_id<'a>(state: &'a Value, id: &str) -> Option<&'a Value> {
    state["windows"].as_array()?.iter().find(|w| w["identifier"] == id)
}

fn shown(state: &Value, id: &str) -> bool {
    by_id(state, id).is_some_and(|w| w["visible"] == true)
}

fn focused(state: &Value, id: &str) -> bool {
    by_id(state, id).is_some_and(|w| w["focused"] == true)
}

/// Drawn smaller than it is: on the overview's grid.
fn scaled(state: &Value, id: &str) -> bool {
    by_id(state, id).is_some_and(|w| w["rect"][2].as_f64().unwrap_or(0.0) < w["content"][0].as_f64().unwrap_or(0.0))
}

fn tap(s: &mut Session, code: u32) {
    s.key(code, true);
    s.key(code, false);
    s.settle();
}

/// metator's own state (its socket's `state`).
fn wm_state(s: &Session) -> Value {
    s.ipc().request("state")["state"].clone()
}

/// The identifiers of the windows of an app id, in metator's order
/// (workspace by workspace).
fn ids_of(state: &Value, app_id: &str) -> Vec<String> {
    state["windows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["app_id"] == app_id)
        .map(|w| w["id"].as_str().unwrap().to_owned())
        .collect()
}

fn shown_workspace(state: &Value) -> u64 {
    state["outputs"][0]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["active"] == true)
        .unwrap()["index"]
        .as_u64()
        .unwrap()
}

#[test]
fn the_overview_of_one_program_from_every_workspace() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            env: &[],
            name: "dock-overview",
            limen_args: &[],
            outputs: None,
            config: "",
            scenes: Some(&scenes),
            files: &[],
        },
    );
    let mut ipc = s.ipc();
    // ed's first window and b on workspace 1, ed's second on workspace 2.
    s.open_window("ed", "c84040");
    s.open_window("b", "4060c8");
    ipc.request("action focus-workspace 2");
    s.wait_for("workspace 2", |st| {
        super::window(st, "b").is_some_and(|w| w["visible"] == false)
    });
    s.stub("ed-2", &["--window", "ed=40c860"]);
    s.wait_for("ed's second window", |st| {
        st["windows"]
            .as_array()
            .is_some_and(|w| w.iter().filter(|w| w["app_id"] == "ed" && w["visible"] == true).count() == 1)
            && st["windows"].as_array().is_some_and(|w| w.len() == 3)
    });
    ipc.request("action focus-workspace 1");
    let wm = wm_state(&s);
    let ed = ids_of(&wm, "ed");
    let b = ids_of(&wm, "b").remove(0);
    assert_eq!(ed.len(), 2, "{wm}");
    s.wait_for("b focused on workspace 1", |st| {
        focused(st, &b) && shown(st, &ed[0]) && !shown(st, &ed[1])
    });

    // The dock's "Show all windows" for ed.
    let reply = ipc.request("action overview --app ed --name Editor");
    assert_eq!(reply["overview"], "open", "{reply}");
    assert_eq!(reply["windows"], 2);
    s.wait_for("the overview of ed", |st| {
        shells(st) == 2
            && shells_shown(st)
            && shell_focused(st)
            && scaled(st, &ed[0])
            && scaled(st, &ed[1])
            && shown(st, &ed[1])
            && !shown(st, &b)
    });
    s.picture("overview-of-ed");
    let wm = wm_state(&s);
    assert_eq!(wm["overlays"]["overview"]["open"], true, "{}", wm["overlays"]);
    assert_eq!(wm["overlays"]["overview"]["apps"], serde_json::json!(["ed"]));
    assert_eq!(wm["overlays"]["overview"]["name"], "Editor");
    assert_eq!(shown_workspace(&wm), 1, "opening it switches nothing");

    // Typing narrows within ed's windows: "s" is in every title (stub ...),
    // b stays out; "sx" in none; Backspace brings them back.
    tap(&mut s, KEY_S);
    s.wait_for("still ed's two", |st| {
        shown(st, &ed[0]) && shown(st, &ed[1]) && !shown(st, &b)
    });
    tap(&mut s, KEY_X);
    s.wait_for("none", |st| !shown(st, &ed[0]) && !shown(st, &ed[1]) && !shown(st, &b));
    tap(&mut s, KEY_BACKSPACE);
    s.wait_for("ed's two again", |st| shown(st, &ed[0]) && shown(st, &ed[1]));

    // Escape twice (the typed "s", then the overview): as it was.
    tap(&mut s, KEY_ESC);
    tap(&mut s, KEY_ESC);
    s.wait_for("the overview left", |st| {
        shells(st) == 0 && focused(st, &b) && shown(st, &ed[0]) && !shown(st, &ed[1]) && !scaled(st, &ed[0])
    });
    let wm = wm_state(&s);
    assert_eq!(wm["overlays"]["overview"]["open"], false);
    assert_eq!(shown_workspace(&wm), 1);

    // Again, and a click on the window from workspace 2: it is shown there,
    // focused.
    ipc.request("action overview --app ed");
    let st = s.wait_for("the overview of ed again", |st| {
        shells(st) == 2 && shells_shown(st) && scaled(st, &ed[1]) && shown(st, &ed[1])
    });
    let r = &by_id(&st, &ed[1]).unwrap()["rect"];
    let at = (
        r[0].as_f64().unwrap() + r[2].as_f64().unwrap() / 2.0,
        r[1].as_f64().unwrap() + r[3].as_f64().unwrap() / 2.0,
    );
    s.click(at, BTN_LEFT);
    s.wait_for("ed's second window picked", |st| {
        shells(st) == 0 && focused(st, &ed[1]) && shown(st, &ed[1]) && !shown(st, &b)
    });
    assert_eq!(shown_workspace(&wm_state(&s)), 2);

    // A program with no window: nothing, said in the reply.
    let reply = ipc.request("action overview --app no.such.App");
    assert_eq!(reply["overview"], "none", "{reply}");
    assert_eq!(reply["windows"], 0);
    let st = s.settle();
    assert_eq!(shells(&st), 0);
    // One window: focused where it is, no overview.
    let reply = ipc.request("action overview --app b");
    assert_eq!(reply["overview"], "focused", "{reply}");
    assert_eq!(reply["window"], b.as_str());
    s.wait_for("b focused", |st| shells(st) == 0 && focused(st, &b));
    assert_eq!(shown_workspace(&wm_state(&s)), 1);
}
