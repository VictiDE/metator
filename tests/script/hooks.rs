//! Hooks, rules, actions, bindings and timers through the model: what the
//! scripts hear, what their commands do, which rules win, rounds that end,
//! the store kept across loads.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use metator::bindings::Bound;
use metator::geom::IRect;
use metator::layout::Kind;
use metator::model::{Command, Input, Model, WindowInfo};
use metator::rules::{Pattern, Rule};
use metator::script::events::digest;
use metator::script::{Call, Scripts, run};
use victi_config::{Action, LayoutKind};

use super::{model, scripts, settings, w};

fn open(model: &mut Model, n: u64, app_id: &str, title: &str) {
    model.apply(Input::WindowOpened {
        id: w(n),
        info: WindowInfo {
            identifier: Some(format!("w{n}")),
            app_id: Some(app_id.into()),
            title: Some(title.into()),
            ..Default::default()
        },
    });
}

/// Applies inputs as an update does, then the hooks.
fn update(model: &mut Model, scripts: &Scripts, inputs: impl FnOnce(&mut Model)) -> Vec<run::Outside> {
    let before = digest(model);
    inputs(model);
    run::hooks(model, scripts, &before)
}

fn store(scripts: &Scripts, script: &str) -> Value {
    scripts.store().0.get(script).cloned().unwrap_or(Value::Null)
}

fn workspace_of(model: &Model, n: u64) -> usize {
    let ws = model.window(w(n)).unwrap().workspace;
    model.outputs()[0].workspaces.iter().position(|x| x.id == ws).unwrap() + 1
}

const LOG: &str = r#"
metator.store.log = {}
local function note(ev)
    local what = ev.event
    if ev.window then what ..= " " .. tostring(ev.window.id) end
    if ev.old then what ..= " was " .. ev.old end
    if ev.workspace then what ..= " ws " .. ev.workspace.index end
    table.insert(metator.store.log, what)
end
for _, name in {"window-opened", "window-closed", "focus-changed", "workspace-changed",
                "output-added", "output-removed", "title-changed", "urgent"} do
    metator.on(name, note)
end
"#;

#[test]
fn hooks_hear_what_changed_in_a_fixed_order() {
    let s = scripts(&[("log", LOG)]);
    let mut m = model(&s);
    update(&mut m, &s, |m| {
        open(m, 1, "foot", "one");
        open(m, 2, "foot", "two");
    });
    assert_eq!(
        store(&s, "log")["log"],
        json!(["window-opened 1", "window-opened 2", "focus-changed 2"])
    );
    update(&mut m, &s, |m| {
        m.apply(Input::WindowInfo {
            id: w(1),
            info: WindowInfo {
                app_id: Some("foot".into()),
                title: Some("ONE".into()),
                ..Default::default()
            },
        });
        m.apply(Input::Urgent { id: w(1), urgent: true });
        m.apply(Input::Command(Command::FocusWorkspace(2)));
        m.apply(Input::WindowClosed { id: w(2) });
    });
    assert_eq!(
        store(&s, "log")["log"].as_array().unwrap()[3..],
        [
            json!("title-changed 1 was one"),
            json!("urgent 1"),
            json!("focus-changed"),
            json!("workspace-changed ws 2"),
            json!("window-closed 2"),
        ]
    );
}

#[test]
fn a_hook_moves_a_new_window_to_its_apps_workspace_without_following_it() {
    let s = scripts(&[(
        "place",
        r#"
local where = { mail = 3, chat = "talk" }
metator.on("window-opened", function(ev)
    local to = where[ev.window.app_id]
    if to then metator.move_to_workspace(ev.window, to) end
end)
"#,
    )]);
    let mut m = model(&s);
    m.set_named_workspaces(vec![metator::model::NamedWorkspace {
        name: "talk".into(),
        output: None,
        layout: None,
    }]);
    update(&mut m, &s, |m| open(m, 1, "foot", "term"));
    update(&mut m, &s, |m| open(m, 2, "mail", "inbox"));
    // "talk" is the first workspace; past the last means the empty one.
    assert_eq!(workspace_of(&m, 2), 3, "{:?}", m.outputs()[0].workspaces.len());
    assert_eq!(m.focus(), Some(w(1)), "focus stays where it was");
    update(&mut m, &s, |m| open(m, 3, "chat", "room"));
    assert_eq!(m.outputs()[0].workspaces[0].name.as_deref(), Some("talk"));
    assert_eq!(workspace_of(&m, 3), 1);
}

#[test]
fn hook_commands_address_windows_and_workspaces() {
    let s = scripts(&[(
        "cmds",
        r#"
metator.on("window-opened", function(ev)
    local id = ev.window.id
    if ev.window.app_id == "float" then
        metator.float(id)
        metator.set_size(id, 500, 400)
        metator.set_position(id, 100, 50)
    elseif ev.window.app_id == "big" then
        metator.maximize(id, true)
    elseif ev.window.app_id == "full" then
        metator.fullscreen(id)
    elseif ev.window.app_id == "gone" then
        metator.close(id)
    elseif ev.window.app_id == "hide" then
        metator.minimize(id)
    elseif ev.window.app_id == "deck" then
        metator.set_layout("monocle")
    end
end)
"#,
    )]);
    let mut m = model(&s);
    update(&mut m, &s, |m| open(m, 1, "float", "a"));
    let win = m.window(w(1)).unwrap();
    assert!(win.floating);
    assert_eq!(win.free, Some(IRect::new(100, 50, 500, 400)));
    update(&mut m, &s, |m| open(m, 2, "big", "b"));
    assert!(m.window(w(2)).unwrap().maximized);
    update(&mut m, &s, |m| open(m, 3, "full", "c"));
    assert!(m.window(w(3)).unwrap().fullscreen);
    update(&mut m, &s, |m| open(m, 4, "gone", "d"));
    assert!(m.take_effects().contains(&metator::model::Effect::Close(w(4))));
    update(&mut m, &s, |m| open(m, 5, "hide", "e"));
    assert!(m.window(w(5)).unwrap().minimized);
    update(&mut m, &s, |m| open(m, 6, "deck", "f"));
    assert_eq!(m.outputs()[0].workspaces[0].layout().name(), "monocle");
}

#[test]
fn script_rules_apply_after_the_configured_ones() {
    let s = scripts(&[(
        "rules",
        r#"
-- Auto-float by title.
metator.rule(function(win)
    return win.title ~= nil and metator.matches("/(?i)preferences|about/", win.title)
end, { floating = true })
-- Patterns, as [[rules]] has them.
metator.rule({ app_id = "org.gnome.*" }, { opacity = 0.9 })
-- A function that returns the properties itself.
metator.rule(function(win)
    if win.app_id == "player" then return { workspace = 2, focus = false } end
    return nil
end)
"#,
    )]);
    let mut m = model(&s);
    // The configuration says tile it; the script, which comes after, floats it.
    m.apply(Input::Rules(vec![Rule {
        title: Some(Pattern::parse("*Preferences*").unwrap()),
        floating: Some(false),
        opacity: Some(0.5),
        ..Rule::default()
    }]));
    open(&mut m, 1, "org.gnome.Calculator", "Calculator Preferences");
    let win = m.window(w(1)).unwrap();
    assert!(win.floating, "the script's rule wins where both say something");
    assert_eq!(win.opacity, 0.9);
    open(&mut m, 2, "foot", "About foot");
    assert!(m.window(w(2)).unwrap().floating);
    open(&mut m, 3, "foot", "shell");
    assert!(!m.window(w(3)).unwrap().floating);
    open(&mut m, 4, "player", "music");
    assert_eq!(workspace_of(&m, 4), 2);
    assert_eq!(m.focus(), Some(w(3)), "focus = false");
}

#[test]
fn a_rule_can_choose_a_scripted_layout() {
    let s = scripts(&[(
        "r",
        r#"
metator.layout("strip", function(ctx)
    local out = {}
    for i = 1, ctx.count do out[i] = ctx.area end
    return out
end)
metator.rule({ app_id = "gimp" }, { layout = "strip" })
"#,
    )]);
    let mut m = model(&s);
    // A tiling layout: shown in tiling mode.
    m.apply(metator::model::Input::Command(metator::model::Command::SetMode(
        metator::model::Mode::Tiling,
    )));
    open(&mut m, 1, "gimp", "image");
    assert_eq!(m.outputs()[0].workspaces[0].layout().name(), "strip");
    let _ = Kind::from_name("strip").expect("registered");
}

#[test]
fn actions_and_bindings_run_inside_the_update_and_only_spawn_goes_outside() {
    let s = scripts(&[(
        "keys",
        r#"
metator.action("everything-floats", function(how)
    for _, win in metator.windows() do metator.float(win, how ~= "tile") end
end)
metator.action("terminal", function() metator.spawn("foot", "-e", "top") end)
metator.bind("Super+G", function() metator.set_layout("grid") end)
metator.bind("Super+H", "set-layout", "monocle")
metator.bind("Super+J", function() metator.run("everything-floats") end)
"#,
    )]);
    let mut m = model(&s);
    open(&mut m, 1, "a", "a");
    open(&mut m, 2, "b", "b");
    let outside = run::call(
        &mut m,
        &s,
        &Call::Action {
            name: "everything-floats".into(),
            args: vec![],
        },
    )
    .unwrap();
    assert!(outside.is_empty());
    assert!(m.window(w(1)).unwrap().floating && m.window(w(2)).unwrap().floating);
    run::call(
        &mut m,
        &s,
        &Call::Action {
            name: "everything-floats".into(),
            args: vec!["tile".into()],
        },
    )
    .unwrap();
    assert!(!m.window(w(1)).unwrap().floating);

    let outside = run::call(
        &mut m,
        &s,
        &Call::Action {
            name: "terminal".into(),
            args: vec![],
        },
    )
    .unwrap();
    assert_eq!(
        outside,
        [run::Outside::Action(Action::Spawn {
            command: vec!["foot".into(), "-e".into(), "top".into()],
        })]
    );

    let bindings = s.bindings();
    let chord = |c: &str| {
        bindings
            .iter()
            .find(|(k, _)| k.to_string() == c)
            .map(|(_, a)| a.clone())
    };
    assert_eq!(
        chord("Super+H"),
        Some(Bound::Action(Action::SetLayout {
            layout: LayoutKind::Monocle
        })),
        "an action's name binds that action"
    );
    let Some(Bound::Script(call)) = chord("Super+G") else {
        panic!("{bindings:?}");
    };
    run::call(&mut m, &s, &call).unwrap();
    assert_eq!(m.outputs()[0].workspaces[0].layout().name(), "grid");
    // A binding that runs a script action.
    let Some(Bound::Script(call)) = chord("Super+J") else {
        panic!("{bindings:?}");
    };
    run::call(&mut m, &s, &call).unwrap();
    assert!(m.window(w(1)).unwrap().floating);
    // An action nobody defines.
    assert!(
        run::call(
            &mut m,
            &s,
            &Call::Action {
                name: "nope".into(),
                args: vec![]
            }
        )
        .is_err()
    );
    // Built-in names are not a script's to take.
    let taken = scripts(&[("x", "metator.action('toggle-mode', function() end)")]);
    assert!(taken.list()[0]["why"].as_str().unwrap().contains("built-in action"));
}

#[test]
fn timers_run_when_due() {
    let s = scripts(&[(
        "t",
        r#"
metator.store.ticks = 0
metator.after(1000, function() metator.store.once = true end)
local id
id = metator.every(500, function()
    metator.store.ticks += 1
    if metator.store.ticks == 3 then metator.cancel(id) end
end)
"#,
    )]);
    let mut m = model(&s);
    let start = Instant::now();
    // (The timers count from the load, a moment before `start`.)
    assert!(s.next_due().is_some_and(|d| d <= start + Duration::from_millis(500)));
    run::timers(&mut m, &s, start + Duration::from_millis(600));
    assert_eq!(store(&s, "t")["ticks"], 1);
    assert_eq!(store(&s, "t")["once"], Value::Null);
    run::timers(&mut m, &s, start + Duration::from_millis(1200));
    assert_eq!(store(&s, "t")["ticks"], 2);
    assert_eq!(store(&s, "t")["once"], true);
    for i in 0..5 {
        run::timers(&mut m, &s, start + Duration::from_millis(2000 + 600 * i));
    }
    assert_eq!(store(&s, "t")["ticks"], 3, "cancelled at 3");
    assert_eq!(s.next_due(), None);
}

#[test]
fn hooks_that_answer_each_other_stop_after_a_few_rounds() {
    let s = scripts(&[(
        "pingpong",
        r#"
metator.store.rounds = 0
metator.on("focus-changed", function(ev)
    metator.store.rounds += 1
    local other = if ev.window and ev.window.id == 1 then 2 else 1
    metator.focus(other)
end)
"#,
    )]);
    let mut m = model(&s);
    open(&mut m, 1, "a", "a");
    open(&mut m, 2, "b", "b");
    let t0 = Instant::now();
    update(&mut m, &s, |m| m.apply(Input::Command(Command::FocusWindow(w(1)))));
    assert!(t0.elapsed() < Duration::from_secs(5));
    assert_eq!(store(&s, "pingpong")["rounds"], run::ROUNDS as u64);
}

#[test]
fn the_store_is_kept_across_loads_and_runs() {
    let counter =
        "metator.store.n = (metator.store.n or 0) + 1\nmetator.action('bump', function() metator.store.n += 1 end)\n";
    let s = scripts(&[("counter", counter)]);
    let mut m = model(&s);
    assert_eq!(store(&s, "counter")["n"], Value::Null, "taken after a call or a load");
    run::call(
        &mut m,
        &s,
        &Call::Action {
            name: "bump".into(),
            args: vec![],
        },
    )
    .unwrap();
    let (kept, version) = s.store();
    assert_eq!(kept["counter"]["n"], 2);
    s.reload();
    run::call(
        &mut m,
        &s,
        &Call::Action {
            name: "bump".into(),
            args: vec![],
        },
    )
    .unwrap();
    let (kept, later) = s.store();
    assert_eq!(kept["counter"]["n"], 4, "1 + bump, then + 1 at the load and a bump");
    assert!(later > version);
    // A later run starts from what the state file kept.
    let mut saved = BTreeMap::new();
    saved.insert("counter".to_owned(), json!({ "n": 10 }));
    let next = Scripts::with_texts(settings(), &[("counter", counter)], saved);
    let mut m = model(&next);
    run::call(
        &mut m,
        &next,
        &Call::Action {
            name: "bump".into(),
            args: vec![],
        },
    )
    .unwrap();
    assert_eq!(next.store().0["counter"]["n"], 12);
}

#[test]
fn the_read_api_sees_the_model_as_it_is() {
    let s = scripts(&[(
        "read",
        r#"
metator.action("look", function()
    local st = metator.state()
    metator.store.mode = st.mode
    metator.store.focused = metator.focused().app_id
    metator.store.count = #metator.windows()
    metator.store.second = metator.window(2).title
    metator.store.outputs = metator.outputs()[1].name
    metator.store.shown = metator.workspaces("DP-1")[1].shown
    metator.store.layouts = #st.layouts
    local ok = pcall(function() st.mode = "x" end)
    metator.store.frozen = not ok
end)
"#,
    )]);
    let mut m = model(&s);
    open(&mut m, 1, "a", "first");
    open(&mut m, 2, "b", "second");
    run::call(
        &mut m,
        &s,
        &Call::Action {
            name: "look".into(),
            args: vec![],
        },
    )
    .unwrap();
    let st = store(&s, "read");
    assert_eq!(st["mode"], "scrolling");
    assert_eq!(st["focused"], "b");
    assert_eq!(st["count"], 2);
    assert_eq!(st["second"], "second");
    assert_eq!(st["outputs"], "DP-1");
    assert_eq!(st["shown"], true);
    assert_eq!(st["layouts"], 6);
    assert_eq!(st["frozen"], true, "snapshots are read-only");
}

#[test]
fn the_stores_go_into_the_state_file_beside_the_remembered_places() {
    let path = std::env::temp_dir().join(format!("metator-script-state-{}.json", std::process::id()));
    let mut remembered = BTreeMap::new();
    remembered.insert(
        "foot".to_owned(),
        metator::model::Remembered {
            size: metator::geom::Size::new(800, 600),
            at: metator::geom::Point::new(40, 30),
            output: "DP-1".into(),
        },
    );
    let mut stores = BTreeMap::new();
    // A float of 17 digits comes back to the last bit (serde_json's
    // `float_roundtrip`: without it, 0.38749999999999996 came back 0.3875).
    stores.insert(
        "init".to_owned(),
        json!({ "starts": 3, "seen": ["a", "b"], "share": 0.38749999999999996 }),
    );
    metator::state_file::save_all(&path, &remembered, &stores).unwrap();
    assert_eq!(metator::state_file::load_scripts(&path), stores);
    assert_eq!(
        metator::state_file::load(&path).len(),
        1,
        "the places are read as before"
    );
    // A file written without stores has none.
    metator::state_file::save(&path, &remembered).unwrap();
    assert!(metator::state_file::load_scripts(&path).is_empty());
    let _ = std::fs::remove_file(&path);
}

/// A laptop's lid and tablet mode (`limen_seat_v1.switch_toggled`): the
/// `switch` hook hears every change in order, a lid closed and opened
/// again within one update too, and may act on it.
#[test]
fn the_switch_hook_hears_every_change_of_a_switch() {
    use metator::model::SwitchKind;
    let scripts = scripts(&[(
        "lid",
        r#"
metator.store.log = {}
metator.on("switch", function(ev)
    table.insert(metator.store.log, ev.kind .. (if ev.on then " on" else " off"))
    if ev.kind == "lid" and ev.on then metator.run("toggle-mode") end
end)
"#,
    )]);
    let mut model = model(&scripts);
    assert_eq!(model.switch(SwitchKind::Lid), None);
    let mode = model.mode();
    update(&mut model, &scripts, |m| {
        m.apply(Input::Switch {
            kind: SwitchKind::Lid,
            on: true,
        });
        m.apply(Input::Switch {
            kind: SwitchKind::Lid,
            on: false,
        });
        m.apply(Input::Switch {
            kind: SwitchKind::TabletMode,
            on: true,
        });
    });
    assert_eq!(
        store(&scripts, "lid")["log"],
        json!(["lid on", "lid off", "tablet_mode on"])
    );
    assert_ne!(model.mode(), mode, "the hook ran an action");
    assert_eq!(model.switch(SwitchKind::Lid), Some(false));
    assert_eq!(model.switch(SwitchKind::TabletMode), Some(true));
    // Nothing new: no event.
    update(&mut model, &scripts, |_| {});
    assert_eq!(store(&scripts, "lid")["log"].as_array().map(Vec::len), Some(3));
}
