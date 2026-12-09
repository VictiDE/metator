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
    // A binding to spawn something else is refused too.
    let s = loaded(vec![plugin(
        "b",
        "metator.bind('Super+F12', 'spawn', 'sh')",
        &["bindings"],
        &["foot"],
    )]);
    assert_eq!(status(&s, "plugin:b").0, "failed");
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
