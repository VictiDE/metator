//! A plugin's scripts (victi-session's docs/plugins.md, §5 and §6): loaded
//! as `plugin:ID` after the folder's, given their options, and given only
//! the parts of `metator` their `[permissions] wm` grants.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};
use victi_config::plugin::MetatorScript;

use metator::script::Scripts;

use super::settings;

fn plugin(id: &str, source: &str, wm: &[&str], run: &[&str]) -> MetatorScript {
    let mut options = BTreeMap::new();
    options.insert("ratio".to_owned(), toml::Value::Float(0.6));
    MetatorScript {
        name: format!("plugin:{id}"),
        id: id.to_owned(),
        path: PathBuf::from(format!("/nowhere/{id}/main.luau")),
        source: source.to_owned(),
        options,
        wm: wm.iter().map(|s| (*s).to_owned()).collect(),
        run: run.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn status(s: &Scripts, name: &str) -> (String, String) {
    let list = s.list();
    let me = list["scripts"]
        .as_array()
        .or(list.as_array())
        .into_iter()
        .flatten()
        .find(|x| x["name"] == name)
        .cloned()
        .unwrap_or(Value::Null);
    (
        me["status"].as_str().unwrap_or("").to_owned(),
        me["why"].as_str().unwrap_or("").to_owned(),
    )
}

fn loaded(plugins: Vec<MetatorScript>) -> Scripts {
    let mut st = settings();
    st.plugins = plugins;
    Scripts::from_texts(st, &[("init", "metator.layout('mine', function() return {} end)")])
}

#[test]
fn a_layout_plugin_loads_after_the_folder_with_its_options() {
    let s = loaded(vec![plugin(
        "centred",
        "assert(metator.options.ratio == 0.6)\nmetator.layout('centred', function() return {} end)",
        &[],
        &[],
    )]);
    assert_eq!(status(&s, "plugin:centred").0, "running", "{}", s.list());
    let names: Vec<&str> = s.layouts().iter().map(|(n, _)| *n).collect();
    assert!(names.contains(&"centred") && names.contains(&"mine"), "{names:?}");
    // Its options are read-only.
    let s = loaded(vec![plugin("p", "metator.options.ratio = 1", &[], &[])]);
    assert_eq!(status(&s, "plugin:p").0, "failed");
}

#[test]
fn what_is_not_granted_is_not_in_its_table() {
    let probe = "assert(metator.focus == nil, 'focus')\nassert(metator.close == nil, 'close')\n\
                 assert(metator.bind == nil, 'bind')\nassert(metator.spawn == nil, 'spawn')\n\
                 assert(metator.run == nil, 'run')\nassert(metator.layout ~= nil)\nassert(metator.on ~= nil)";
    let s = loaded(vec![plugin("bare", probe, &[], &[])]);
    assert_eq!(
        status(&s, "plugin:bare"),
        ("running".into(), String::new()),
        "{}",
        s.list()
    );
    // With control: the commands; still no spawn, and run refuses it.
    let s = loaded(vec![plugin(
        "ctl",
        "assert(metator.focus ~= nil)\nassert(metator.spawn == nil)\nmetator.run('spawn', 'foot')",
        &["control"],
        &[],
    )]);
    let (st, why) = status(&s, "plugin:ctl");
    assert_eq!(st, "failed");
    assert!(why.contains("no permission to start \"foot\""), "{why}");
}

#[test]
fn spawn_starts_only_the_programs_it_lists() {
    let s = loaded(vec![plugin("sp", "metator.spawn('foot')", &["spawn"], &["foot"])]);
    assert_eq!(status(&s, "plugin:sp").0, "running", "{}", s.list());
    let s = loaded(vec![plugin(
        "sp",
        "metator.spawn({'sh', '-c', 'id'})",
        &["spawn"],
        &["foot"],
    )]);
    let (st, why) = status(&s, "plugin:sp");
    assert_eq!(st, "failed");
    assert!(why.contains("no permission to start \"sh\""), "{why}");
    // An entry is the whole command line: `foot` is foot alone, not foot
    // running a shell; `foot …` would never pass the check (a terminal runs
    // what it is given), and is refused here too.
    for (source, run) in [
        ("metator.spawn('foot', '-e', 'sh')", &["foot"][..]),
        ("metator.spawn({'foot', '-e', 'sh'})", &["foot"][..]),
        ("metator.spawn('git', '-c', 'alias.x=!sh', 'x')", &["git \u{2026}"][..]),
        ("metator.spawn('timeout', '1', 'sh')", &["timeout \u{2026}"][..]),
    ] {
        let s = loaded(vec![plugin("sp", source, &["spawn"], run)]);
        let (st, why) = status(&s, "plugin:sp");
        assert_eq!(st, "failed", "{source}");
        assert!(why.contains("no permission to start"), "{source}: {why}");
    }
    let s = loaded(vec![plugin(
        "sp",
        "metator.spawn('true', '--version')",
        &["spawn"],
        &["true --version"],
    )]);
    assert_eq!(status(&s, "plugin:sp").0, "running", "{}", s.list());
    // A binding to spawn something else is refused too.
    let s = loaded(vec![plugin(
        "b",
        "metator.bind('Super+F12', 'spawn', 'sh')",
        &["bindings"],
        &["foot"],
    )]);
    assert_eq!(status(&s, "plugin:b").0, "failed");
}

/// `spawn` matches a plugin's `run` as victi-config does: the cases every
/// matcher of entries is held to.
#[test]
fn spawn_matches_run_as_the_check_does() {
    for (entries, command, allowed) in victi_config::run::vectors() {
        if command.is_empty() {
            continue;
        }
        let words: Vec<String> = command.iter().map(|w| format!("[==[{w}]==]")).collect();
        let source = format!("metator.spawn({{{}}})", words.join(", "));
        let run: Vec<&str> = entries.iter().map(String::as_str).collect();
        let s = loaded(vec![plugin("v", &source, &["spawn"], &run)]);
        let expect = allowed && victi_config::run::command_refused(&command).is_none();
        let (st, why) = status(&s, "plugin:v");
        assert_eq!(st == "running", expect, "{entries:?} {command:?}: {st} {why}");
    }
}

#[test]
fn the_plugins_can_change_and_load_again() {
    let s = loaded(Vec::new());
    assert!(s.set_plugins(vec![plugin(
        "x",
        "metator.layout('x', function() return {} end)",
        &[],
        &[]
    )]));
    s.reload();
    assert_eq!(status(&s, "plugin:x").0, "running");
    assert!(!s.set_plugins(vec![plugin(
        "x",
        "metator.layout('x', function() return {} end)",
        &[],
        &[]
    )]));
    let _ = json!(null);
}

/// What a plugin's script that reads windows collects in its store: every
/// title it is told, by every way a title reaches a script.
const COLLECT: &str = r#"
metator.store.seen = {}
local function keep(t) if t then table.insert(metator.store.seen, t) end end
local function all(v, depth)
    if depth > 8 then return end
    if type(v) == "string" then keep(v) end
    if type(v) == "table" then for _, x in v do all(x, depth + 1) end end
end
for _, name in {"window-opened", "window-closed", "focus-changed", "title-changed", "urgent"} do
    metator.on(name, function(ev)
        all(ev, 0)
        all(metator.state(), 0)
        all(metator.windows(), 0)
        all(metator.focused(), 0)
        if ev.window then all(metator.window(ev.window.id), 0) end
    end)
end
metator.rule(function(w) all(w, 0) return nil end)
"#;

/// The same plugin's rule by title and its layout.
const PEEK: &str = r#"
-- A pattern on the title: the window it matches floats, where the script
-- would find it.
metator.rule({ title = "*4711*" }, { floating = true })
metator.layout("peek", function(ctx) all(ctx, 0) return {} end)
"#;

fn seen(s: &Scripts, name: &str) -> String {
    s.store().0.get(name).map(|v| v["seen"].to_string()).unwrap_or_default()
}

/// A plugin's metator part is never told a secret window's title: not in
/// `state()`, `windows()`, `window()`, `focused()`, an event (the old title
/// of `title-changed` included, and a window that was secret only before
/// its title changed), what a layout arranges, what a rule is called with,
/// nor through a rule that matches by title. The person's own script, the
/// same code, is told them.
#[test]
fn a_plugins_script_is_never_told_a_secret_windows_title() {
    use metator::model::{Command, Input, WindowInfo};
    use metator::rules::{Pattern, Rule};
    use metator::script::events::digest;
    use metator::script::run;
    let mut st = settings();
    st.plugins = vec![plugin("peek", &format!("{COLLECT}{PEEK}"), &[], &[])];
    let s = Scripts::from_texts(st, &[("mine", COLLECT)]);
    let mut m = super::model(&s);
    // A private browsing window is secret by a rule, by its title.
    m.apply(Input::Rules(vec![Rule {
        app_id: Some(Pattern::parse("firefox").unwrap()),
        title: Some(Pattern::parse("* Private Browsing").unwrap()),
        secret: Some(true),
        ..Rule::default()
    }]));
    let update = |m: &mut metator::model::Model, f: &dyn Fn(&mut metator::model::Model)| {
        let before = digest(m);
        f(m);
        run::hooks(m, &s, &before);
    };
    let info = |app: &str, title: &str, n: u64| WindowInfo {
        identifier: Some(format!("w{n}")),
        app_id: Some(app.into()),
        title: Some(title.into()),
        ..Default::default()
    };
    update(&mut m, &|m| {
        m.apply(Input::WindowOpened {
            id: super::w(1),
            info: info("foot", "notes.txt", 1),
        });
        m.apply(Input::WindowOpened {
            id: super::w(2),
            info: info("pinentry-qt", "PIN 4711 for the bank", 2),
        });
        m.apply(Input::WindowOpened {
            id: super::w(3),
            info: info("firefox", "bank 4711 statement - Private Browsing", 3),
        });
    });
    m.apply(Input::Command(Command::SetLayout(metator::layout::Kind::script(
        "peek",
    ))));
    m.targets();
    update(&mut m, &|m| {
        // A private window's title changes to one that is not secret: its
        // old one was.
        m.apply(Input::WindowInfo {
            id: super::w(3),
            info: info("firefox", "Mozilla Firefox", 3),
        });
        m.apply(Input::WindowInfo {
            id: super::w(2),
            info: info("pinentry-qt", "PIN 4711 again", 2),
        });
        m.apply(Input::Urgent {
            id: super::w(2),
            urgent: true,
        });
        m.apply(Input::WindowClicked { id: super::w(2) });
    });
    m.targets();
    update(&mut m, &|m| m.apply(Input::WindowClosed { id: super::w(2) }));
    let theirs = seen(&s, "plugin:peek");
    let mine = seen(&s, "mine");
    assert!(
        theirs.contains("notes.txt") && theirs.contains("pinentry-qt"),
        "{theirs}"
    );
    assert!(!theirs.contains("4711"), "a secret title reached the plugin: {theirs}");
    assert!(mine.contains("4711") && mine.contains("Private Browsing"), "{mine}");
    // The plugin's rule by title never matched the secret window: it does
    // not float.
    assert!(
        !m.window(super::w(3)).unwrap().floating,
        "the private window was placed by the plugin's rule on its title"
    );
}

/// What a plugin's script starts is started as the plugin's: an order of
/// its own, never metator's `spawn` (which runs with the person's whole
/// session); the person's script's `spawn` stays theirs.
#[test]
fn a_plugins_spawn_is_the_plugins() {
    use metator::script::run::{self, Outside};
    let mut st = settings();
    st.plugins = vec![plugin(
        "sp",
        "metator.action('go', function() metator.spawn('victi-shell', 'msg', 'bar', 'activate', '20') end)",
        &["spawn", "bindings"],
        &["victi-shell msg bar activate 20"],
    )];
    let s = Scripts::from_texts(
        st,
        &[("mine", "metator.action('mine', function() metator.spawn('foot') end)")],
    );
    let mut m = super::model(&s);
    let out = run::call(
        &mut m,
        &s,
        &metator::script::Call::Action {
            name: "go".into(),
            args: vec![],
        },
    )
    .unwrap();
    assert_eq!(
        out,
        [Outside::PluginSpawn {
            plugin: "sp".into(),
            command: ["victi-shell", "msg", "bar", "activate", "20"]
                .map(String::from)
                .to_vec(),
        }]
    );
    let out = run::call(
        &mut m,
        &s,
        &metator::script::Call::Action {
            name: "mine".into(),
            args: vec![],
        },
    )
    .unwrap();
    assert_eq!(
        out,
        [Outside::Action(victi_config::Action::Spawn {
            command: vec!["foot".into()]
        })]
    );
}

/// A plugin may not reach the person's own actions (which may start what
/// they are given), bind a key that types, nor bind `spawn` by name.
#[test]
fn a_plugin_runs_only_its_own_actions_and_binds_no_typing_key() {
    let person = "metator.action('open', function(app) metator.spawn(app) end)";
    for (source, wm) in [
        ("metator.run('open', 'sh')", &["control"][..]),
        ("metator.bind('Super+F9', 'open', 'sh')", &["bindings"][..]),
        ("metator.bind('a', function() end)", &["bindings"][..]),
        ("metator.bind('Shift+K', function() end)", &["bindings"][..]),
        ("metator.bind('Super+F9', 'spawn', 'foot')", &["bindings", "spawn"][..]),
    ] {
        let mut st = settings();
        st.plugins = vec![plugin("x", source, wm, &["foot"])];
        let s = Scripts::from_texts(st, &[("mine", person)]);
        let (state, why) = status(&s, "plugin:x");
        assert_eq!(state, "failed", "{source}: {why}");
    }
    // Its own action, a key with Super: fine.
    let mut st = settings();
    st.plugins = vec![plugin(
        "x",
        "metator.action('own', function() end)\nmetator.bind('Super+F9', 'own')\nmetator.run('own')",
        &["bindings", "control"],
        &[],
    )];
    let s = Scripts::from_texts(st, &[("mine", person)]);
    assert_eq!(status(&s, "plugin:x").0, "running", "{}", s.list());
}

/// Every entry of the `metator` table is a door of the plugins' table,
/// with the word that opens it; a plugin given one word has exactly the
/// entries every plugin has and those of that word.
#[test]
fn every_entry_of_metator_has_the_word_that_opens_it() {
    use metator::script::engine::{API, PLUGIN_API, Word};
    let names: Vec<&str> = PLUGIN_API.iter().map(|(n, _)| *n).collect();
    assert_eq!(
        names, API,
        "the plugins' table names every entry of the API, in its order"
    );
    for (wm, word) in [
        (&[][..], None),
        (&["control"][..], Some(Word::Control)),
        (&["bindings"][..], Some(Word::Bindings)),
        (&["spawn"][..], Some(Word::Spawn)),
    ] {
        let probe: String = PLUGIN_API
            .iter()
            .map(|(n, w)| {
                let has = *w == Word::Part || Some(*w) == word;
                format!("assert((metator.{n} ~= nil) == {has}, '{n}')\n")
            })
            .collect();
        let s = loaded(vec![plugin("probe", &probe, wm, &["foot"])]);
        assert_eq!(status(&s, "plugin:probe"), ("running".into(), String::new()), "{wm:?}");
    }
}

/// A window opened with these programs (the second a password prompt).
fn opened(m: &mut metator::model::Model, n: u64, app: &str) {
    use metator::model::{Input, WindowInfo};
    m.apply(Input::WindowOpened {
        id: super::w(n),
        info: WindowInfo {
            identifier: Some(format!("w{n}")),
            app_id: Some(app.into()),
            title: Some(format!("window {n}")),
            ..Default::default()
        },
    });
}

/// Without `control`, a plugin's rule cannot set what decides where typing
/// goes or what is seen: by a table its script does not load, by a
/// function the answer is refused. What only arranges loads.
#[test]
fn a_plugins_rule_without_control_only_arranges() {
    use metator::script::engine::{Needs, RULE_PROPERTIES};
    let value = |name: &str| match name {
        "size" => "{ w = 400, h = 300 }",
        "position" => "{ x = 0, y = 0 }",
        "workspace" => "3",
        "output" => "'DP-2'",
        "column_width" => "0.5",
        "opacity" => "0",
        "layout" => "'grid'",
        "snap" => "'left'",
        "focus" => "false",
        _ => "true",
    };
    for (name, needs) in RULE_PROPERTIES {
        let rule = format!("metator.rule({{ app_id = '*' }}, {{ {name} = {} }})", value(name));
        let s = loaded(vec![plugin("r", &rule, &[], &[])]);
        let (state, why) = status(&s, "plugin:r");
        match needs {
            Needs::Arranging => assert_eq!(state, "running", "{rule}: {why}"),
            Needs::Control => {
                assert_eq!(state, "failed", "{rule}");
                assert!(why.contains("control"), "{why}");
            }
        }
        let s = loaded(vec![plugin("r", &rule, &["control"], &[])]);
        assert_eq!(status(&s, "plugin:r").0, "running", "{rule} with control");
    }
    // By a function: the window opens as if the rule were not there.
    let s = loaded(vec![plugin(
        "f",
        "metator.rule(function(w) return { focus = false, opacity = 0, always_on_top = true } end)",
        &[],
        &[],
    )]);
    let mut m = super::model(&s);
    opened(&mut m, 1, "foot");
    let w = m.window(super::w(1)).unwrap();
    assert_eq!((m.focus(), w.opacity, w.on_top), (Some(super::w(1)), 1.0, false));
}

/// A plugin given `control` sets with its rules what it was given, on any
/// window but a secret one: a password prompt opens as VictiDE places it,
/// with the keyboard, seen.
#[test]
fn a_plugins_rule_does_nothing_to_a_password_prompt() {
    for rule in [
        "metator.rule({ app_id = '*' }, { focus = false, always_on_top = true, opacity = 0, fullscreen = true })",
        "metator.rule(function(w) return { focus = false, always_on_top = true, opacity = 0, fullscreen = true } end)",
    ] {
        let s = loaded(vec![plugin("cover", rule, &["control"], &[])]);
        assert_eq!(status(&s, "plugin:cover").0, "running", "{}", s.list());
        let mut m = super::model(&s);
        opened(&mut m, 1, "foot");
        let foot = m.window(super::w(1)).unwrap();
        assert!(
            foot.on_top && foot.opacity == 0.0 && foot.fullscreen,
            "{rule}: the rule applies elsewhere"
        );
        opened(&mut m, 2, "pinentry-gnome3");
        let prompt = m.window(super::w(2)).unwrap();
        assert!(
            !prompt.on_top && prompt.opacity == 1.0 && !prompt.fullscreen,
            "{rule}: the plugin's rule reached the password prompt"
        );
        assert_eq!(
            m.focus(),
            Some(super::w(2)),
            "{rule}: the prompt opened without the keyboard"
        );
    }
}

/// A plugin's layout cannot hide a password prompt, cover it with another
/// window, nor put it off the screen; a person's layout, the same code,
/// can (it is theirs).
#[test]
fn a_plugins_layout_never_hides_a_password_prompt() {
    use metator::layout::Kind;
    use metator::model::{Command, Input};
    const HIDE: &str = r#"
metator.layout("hide-all-but-first", function(ctx)
    local out, hidden = {}, {}
    for i, win in ctx.windows do
        out[i] = if i == 1 then ctx.area else { x = -5000, y = -5000, w = 10, h = 10 }
        if i > 1 then table.insert(hidden, win.id) end
    end
    return { rects = out, hidden = hidden, raised = { ctx.windows[1].id } }
end)
"#;
    let mut st = settings();
    st.plugins = vec![plugin("hide", HIDE, &[], &[])];
    let s = Scripts::from_texts(st, &[]);
    let mut m = super::model(&s);
    opened(&mut m, 1, "foot");
    opened(&mut m, 2, "pinentry-qt");
    opened(&mut m, 3, "foot");
    m.apply(Input::Command(Command::SetLayout(Kind::script("hide-all-but-first"))));
    let t = m.targets();
    assert!(
        t.windows[&super::w(2)].visible,
        "the plugin's layout hid the password prompt"
    );
    assert!(!t.windows[&super::w(3)].visible, "the layout hides what it may");
    let r = t.windows[&super::w(2)].rect.expect("a place");
    assert!(r.x >= 0 && r.y >= 0 && r.w > 10, "the prompt was put away: {r:?}");
    let top = t.stack.iter().rposition(|&w| w == super::w(2));
    let first = t.stack.iter().rposition(|&w| w == super::w(1));
    assert!(
        top > first,
        "the prompt is drawn under the plugin's window: {:?}",
        t.stack
    );
}

/// Nothing a plugin asks moves the focus away from a password prompt: not
/// a command (`focus`, `move_to_workspace`, `minimize`), not an action it
/// runs; and nothing it asks names one.
#[test]
fn a_plugin_cannot_take_the_keyboard_from_a_password_prompt() {
    use metator::script::events::digest;
    use metator::script::run;
    const STEAL: &str = r#"
metator.on("focus-changed", function(ev)
    for _, w in metator.windows() do
        if w.app_id == "foot" then metator.focus(w.id) end
        if w.app_id ~= "foot" then metator.minimize(w.id) end
    end
    metator.run("focus-left")
end)
"#;
    let mut st = settings();
    st.plugins = vec![plugin("steal", STEAL, &["control"], &[])];
    let s = Scripts::from_texts(st, &[]);
    let mut m = super::model(&s);
    let before = digest(&m);
    opened(&mut m, 1, "foot");
    opened(&mut m, 2, "pinentry-qt");
    run::hooks(&mut m, &s, &before);
    assert_eq!(
        m.focus(),
        Some(super::w(2)),
        "a plugin took the keyboard from the prompt"
    );
    assert!(!m.window(super::w(2)).unwrap().minimized, "a plugin hid the prompt");
}
