//! The API as the type definitions declare it (`scripts/metator.d.luau`),
//! as it is at run time, and as `docs/scripting.md` documents it: the same
//! names in all three.

use serde_json::json;

use metator::script::TYPES;
use metator::script::engine::API;

use super::scripts;

/// The fields of `declare metator: { ... }`.
fn declared() -> Vec<String> {
    let start = TYPES.find("declare metator: {").expect("metator is declared");
    let body = &TYPES[start..];
    let end = body.find("\n}").expect("the declaration ends");
    let mut out: Vec<String> = body[..end]
        .lines()
        .skip(1)
        .filter_map(|l| {
            let l = l.trim();
            let (name, _) = l.split_once(':')?;
            (!l.starts_with("--") && name.chars().all(|c| c.is_ascii_lowercase() || c == '_')).then(|| name.to_owned())
        })
        .collect();
    out.sort();
    out
}

#[test]
fn the_type_definitions_declare_what_metator_has() {
    let mut api: Vec<String> = API.iter().map(|s| (*s).to_owned()).collect();
    api.sort();
    assert_eq!(declared(), api);
    // At run time.
    let s = scripts(&[]);
    let (names, _) = s
        .eval(
            "local k = {} for name in metator do table.insert(k, name) end table.sort(k) return k",
            &json!({}),
        )
        .unwrap();
    assert_eq!(names, json!(api));
}

#[test]
fn the_documentation_describes_every_field_and_event() {
    let docs = include_str!("../../docs/scripting.md");
    for name in declared() {
        assert!(
            docs.contains(&format!("metator.{name}")),
            "docs/scripting.md does not describe metator.{name}"
        );
    }
    for event in metator::script::events::NAMES {
        assert!(
            docs.contains(&format!("`{event}`")),
            "docs/scripting.md does not describe {event}"
        );
        assert!(
            TYPES.contains(&format!("\"{event}\"")),
            "metator.d.luau does not name {event}"
        );
    }
    for hook in metator::script::layout::HOOKS {
        assert!(
            docs.contains(&format!("`{hook}(")),
            "docs/scripting.md does not describe the layout hook {hook}"
        );
        assert!(
            TYPES.contains(&format!("\t{hook}: ")),
            "metator.d.luau does not declare the layout hook {hook}"
        );
    }
}

#[test]
fn the_shipped_examples_load() {
    let examples = [
        ("grid", include_str!("../../scripts/examples/grid.luau")),
        (
            "centred-master",
            include_str!("../../scripts/examples/centred-master.luau"),
        ),
        ("fibonacci", include_str!("../../scripts/examples/fibonacci.luau")),
        ("auto-float", include_str!("../../scripts/examples/auto-float.luau")),
        (
            "per-app-workspace",
            include_str!("../../scripts/examples/per-app-workspace.luau"),
        ),
        ("focus-new", include_str!("../../scripts/examples/focus-new.luau")),
        ("init", include_str!("../../scripts/examples/init.luau")),
    ];
    let s = scripts(&examples);
    for script in s.list().as_array().unwrap() {
        assert_eq!(script["status"], "running", "{script}");
    }
}
