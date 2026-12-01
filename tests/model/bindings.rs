//! The default key bindings against the model and the protocol's masks.

use metator::bindings::actions::{Dispatch, Named, dispatch};
use metator::bindings::keys;
use metator::layout::{Horizontal, Message};
use metator::model::{Command, Vertical};
use victi_config::{Action, Chord, MetatorConfig};

fn chord(s: &str) -> Chord {
    s.parse().unwrap()
}

#[test]
fn every_default_binding_has_a_keysym_and_a_model_command_or_spawn() {
    let defaults = MetatorConfig::default().bindings;
    for (chord, action) in [
        ("Alt+Tab", Action::SwitcherNext),
        ("Alt+Shift+Tab", Action::SwitcherPrevious),
        ("Super+Tab", Action::ToggleOverview),
    ] {
        assert!(
            defaults
                .iter()
                .any(|b| b.chord.to_string() == chord && b.action == action),
            "{chord} is not bound to {action:?} by default"
        );
    }
    for binding in MetatorConfig::default().bindings {
        assert!(keys::chord(&binding.chord).is_some(), "{}", binding.chord);
        match (&binding.action, dispatch(&binding.action)) {
            (Action::Spawn { .. }, Dispatch::Spawn(_)) => {}
            (_, Dispatch::Model(_)) => {}
            (Action::SwitcherNext | Action::SwitcherPrevious | Action::ToggleOverview, Dispatch::Chrome(_)) => {}
            // The compositor's to do (the protocol's next revision).
            (Action::ToggleKeyboardShortcutsInhibit, Dispatch::ShortcutsInhibitor) => {}
            (action, other) => panic!("{action:?} dispatches to {other:?}"),
        }
    }
}

#[test]
fn chords_become_keysyms_and_protocol_masks() {
    assert_eq!(keys::chord(&chord("Super+Q")), Some((0x71, keys::mask::MOD4)));
    assert_eq!(
        keys::chord(&chord("Super+Shift+Ctrl+Alt+Return")),
        Some((
            0xff0d,
            keys::mask::MOD4 | keys::mask::SHIFT | keys::mask::CTRL | keys::mask::MOD1
        ))
    );
    assert_eq!(keys::chord(&chord("F12")), Some((0xffc9, 0)));
}

#[test]
fn the_new_actions_map_to_commands() {
    let command = |a: Action| match dispatch(&a) {
        Dispatch::Model(c) => c,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        command(Action::ConsumeIntoColumnLeft),
        Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left))
    );
    assert_eq!(
        command(Action::ConsumeIntoColumnRight),
        Command::Layout(Message::ConsumeIntoColumn(Horizontal::Right))
    );
    assert_eq!(
        command(Action::ExpelFromColumn),
        Command::Layout(Message::ExpelFromColumn)
    );
    let (Command::Layout(Message::ResizeColumn(grow)), Command::Layout(Message::ResizeColumn(shrink))) =
        (command(Action::GrowColumn), command(Action::ShrinkColumn))
    else {
        panic!("resize commands");
    };
    assert!(grow > 0.0 && shrink == -grow);
    assert_eq!(
        command(Action::MoveWindowToWorkspaceUp),
        Command::MoveWindowToWorkspace(Vertical::Up)
    );
    assert_eq!(
        command(Action::MoveWindowToWorkspaceDown),
        Command::MoveWindowToWorkspace(Vertical::Down)
    );
    assert_eq!(command(Action::FocusOutputLeft), Command::FocusOutput(Horizontal::Left));
    assert_eq!(
        command(Action::FocusOutputRight),
        Command::FocusOutput(Horizontal::Right)
    );
}

#[test]
fn the_new_actions_dispatch_to_model_commands() {
    let command = |action: Action| match dispatch(&action) {
        Dispatch::Model(command) => command,
        other => panic!("{other:?}"),
    };
    assert_eq!(command(Action::ToggleMaximize), Command::ToggleMaximize);
    assert_eq!(command(Action::ToggleFullscreen), Command::ToggleFullscreen);
    assert_eq!(
        command(Action::MoveWindowToOutputLeft),
        Command::MoveWindowToOutput(Horizontal::Left)
    );
    assert_eq!(
        command(Action::MoveWindowToOutputRight),
        Command::MoveWindowToOutput(Horizontal::Right)
    );
    assert_eq!(
        command(Action::FocusWorkspace { workspace: 4 }),
        Command::FocusWorkspace(4)
    );
}

#[test]
fn ipc_action_names_are_the_names_metator_toml_uses() {
    use metator::bindings::actions::{name, names, parse};
    let mut parsed = Vec::new();
    for action_name in names() {
        // The arguments an action takes, on the IPC and in the file.
        let (args, toml): (&[String], String) = match action_name {
            "spawn" => (&[String::from("foot")], "command = [\"foot\"]\n".into()),
            "focus-workspace" => (&[String::from("3")], "workspace = 3\n".into()),
            "set-layout" => (&[String::from("grid")], "layout = \"grid\"\n".into()),
            "set-mode" => (&[String::from("tiling")], "mode = \"tiling\"\n".into()),
            "focus-column" | "move-column-to-index" => (&[String::from("2")], "column = 2\n".into()),
            "move-window-to-workspace" | "move-column-to-workspace" | "move-workspace-to-index" => {
                (&[String::from("3")], "workspace = 3\n".into())
            }
            "focus-output" | "move-window-to-output" | "move-column-to-output" | "move-workspace-to-output" => {
                (&[String::from("DP-1")], "output = \"DP-1\"\n".into())
            }
            "set-column-width" => (&[String::from("+10%")], "width = \"+10%\"\n".into()),
            "set-window-height" => (&[String::from("50%")], "height = \"50%\"\n".into()),
            _ => (&[], String::new()),
        };
        let action = parse(action_name, args).unwrap_or_else(|e| panic!("{action_name}: {e}"));
        let source = format!("[[bindings]]\nchord = \"Super+A\"\naction = \"{action_name}\"\n{toml}");
        let config: MetatorConfig = victi_config::load_str(std::path::Path::new("metator.toml"), &source)
            .unwrap_or_else(|e| panic!("{action_name}: {e}"));
        assert_eq!(config.bindings[0].action, action, "{action_name}");
        assert_eq!(name(&action), action_name);
        parsed.push(action);
    }
    // Every action has a name on the IPC, and every default binding's action is one of them.
    for binding in MetatorConfig::default().bindings {
        let same_kind = |a: &Action| std::mem::discriminant(a) == std::mem::discriminant(&binding.action);
        assert!(parsed.iter().any(same_kind), "{:?} has no IPC name", binding.action);
    }
    assert!(parse("focus-workspace", &[]).is_err());
    assert!(parse("focus-workspace", &[String::from("0")]).is_err());
    // Not a number: a workspace's name.
    assert_eq!(
        parse("focus-workspace", &[String::from("web")]),
        Ok(Action::FocusWorkspaceNamed { name: "web".into() })
    );
    assert!(parse("toggle-maximize", &[String::from("1")]).is_err());
    assert!(parse("next-layout", &[String::from("1")]).is_err());
    assert!(parse("set-mode", &[String::from("columns")]).is_err());
    assert!(parse("set-mode", &[]).is_err());
    assert_eq!(
        parse("set-mode", &[String::from("stacking")]),
        Ok(Action::SetMode {
            mode: victi_config::Mode::Stacking
        })
    );
    assert!(parse("nope", &[]).is_err());
}

#[test]
fn metator_s_own_actions_have_names_chords_and_commands() {
    use metator::bindings::actions::{SIMPLE_ACTIONS, parse};
    use metator::layout::{Direction, Kind};
    for (name, action) in SIMPLE_ACTIONS {
        assert_eq!(parse(name, &[]).as_ref(), Ok(action), "{name}");
        assert_eq!(metator::bindings::actions::name(action), *name);
        match dispatch(action) {
            Dispatch::Model(_) | Dispatch::Chrome(_) | Dispatch::ShortcutsInhibitor => {}
            other => panic!("{name} dispatches to {other:?}"),
        }
    }
    assert_eq!(
        parse("set-layout", &[String::from("grid")]),
        Ok(Action::SetLayout {
            layout: victi_config::LayoutKind::Grid
        })
    );
    assert_eq!(
        dispatch(&Action::SetLayout {
            layout: victi_config::LayoutKind::Dwindle
        }),
        Dispatch::Model(Command::SetLayout(Kind::Dwindle))
    );
    assert!(parse("set-layout", &[]).is_err());
    assert!(parse("set-layout", &[String::from("tabs")]).is_err());
    assert_eq!(
        dispatch(&Action::SwapUp),
        Dispatch::Model(Command::Layout(Message::Swap(Direction::Up)))
    );
    assert_eq!(
        dispatch(&Action::FocusWorkspaceNamed { name: "web".into() }),
        Dispatch::Named(Named::FocusWorkspace("web".into()))
    );
    // victi-config's chords for them: each has a keysym and none is bound twice.
    let defaults = MetatorConfig::default().bindings;
    let mut seen = std::collections::HashSet::new();
    for binding in &defaults {
        assert!(keys::chord(&binding.chord).is_some(), "{}", binding.chord);
        assert!(seen.insert(binding.chord.clone()), "{} is bound twice", binding.chord);
    }
    // The chords metator had for them before victi-config did, unchanged.
    for (chord_name, action_name) in [
        ("Super+Shift+Space", "next-layout"),
        ("Super+Ctrl+Space", "previous-layout"),
        ("Super+Shift+Up", "swap-up"),
        ("Super+Shift+Down", "swap-down"),
        ("Super+I", "increase-masters"),
        ("Super+Shift+I", "decrease-masters"),
        ("Super+O", "rotate-layout"),
        ("Super+R", "cycle-column-width"),
        ("Super+Shift+R", "cycle-column-width-back"),
        ("Super+W", "toggle-tabbed-column"),
        ("Super+C", "centre-column"),
        ("Super+Ctrl+Page_Up", "move-column-to-workspace-up"),
        ("Super+Ctrl+Page_Down", "move-column-to-workspace-down"),
        ("Super+Alt+Left", "snap-left"),
        ("Super+Alt+Right", "snap-right"),
        ("Super+Alt+Up", "snap-up"),
        ("Super+Alt+Down", "snap-down"),
        ("Super+Shift+T", "toggle-always-on-top"),
        ("Super+Shift+A", "toggle-on-all-workspaces"),
        ("Super+Alt+Shift+Left", "move-workspace-to-output-left"),
        ("Super+Alt+Shift+Right", "move-workspace-to-output-right"),
        ("Super+grave", "focus-workspace-previous"),
        ("Super+Shift+minus", "move-to-scratchpad"),
        ("Super+S", "toggle-scratchpad"),
    ] {
        let bound = defaults.iter().find(|b| b.chord == chord(chord_name));
        assert_eq!(
            bound.map(|b| metator::bindings::actions::name(&b.action)),
            Some(action_name),
            "{chord_name}"
        );
    }
}

#[test]
fn a_configured_list_replaces_the_defaults_with_the_actions_of_metator_s_own() {
    use metator::bindings::{Bound, KeyBindings};
    let source = "[[bindings]]\nchord = \"Super+Shift+Space\"\naction = \"toggle-mode\"\n\
                  [[bindings]]\nchord = \"Super+G\"\naction = \"set-layout\"\nlayout = \"grid\"\n";
    let config: MetatorConfig = victi_config::load_str(std::path::Path::new("metator.toml"), source).unwrap();
    let effective = KeyBindings::new(config.bindings.clone()).effective();
    assert_eq!(
        effective,
        [
            (chord("Super+Shift+Space"), Bound::Action(Action::ToggleMode)),
            (
                chord("Super+G"),
                Bound::Action(Action::SetLayout {
                    layout: victi_config::LayoutKind::Grid
                })
            ),
        ],
        "no built-in chord is added to a list the file writes"
    );
    // The defaults bind every action of metator's own and the effective
    // list is the configured one.
    let defaults = MetatorConfig::default().bindings;
    assert_eq!(KeyBindings::new(defaults.clone()).effective().len(), defaults.len());
}

/// Every action name victi-config knows (the list in the comment of its
/// default `metator.toml`, which victi-config's own tests keep whole) is
/// one metator runs, and the other way round: no branch added a name on
/// one side only.
#[test]
fn victi_config_and_metator_know_the_same_action_names() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../victi-config/defaults/metator.toml");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut listed = std::collections::BTreeSet::new();
    let mut inside = false;
    for line in text.lines() {
        let Some(rest) = line.strip_prefix('#') else {
            inside = false;
            continue;
        };
        let rest = rest.trim();
        if let Some(list) = rest.strip_prefix("action:")
            && listed.is_empty()
        {
            inside = true;
            listed.extend(
                list.split(',')
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(String::from),
            );
        } else if inside && !rest.contains(':') {
            listed.extend(
                rest.split(',')
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(String::from),
            );
        } else {
            inside = false;
        }
    }
    let ours: std::collections::BTreeSet<String> = metator::bindings::actions::names()
        .into_iter()
        .map(String::from)
        .collect();
    assert!(listed.len() > 100, "the list was read: {listed:?}");
    let only_config: Vec<_> = listed.difference(&ours).collect();
    let only_metator: Vec<_> = ours.difference(&listed).collect();
    assert!(
        only_config.is_empty() && only_metator.is_empty(),
        "victi-config only: {only_config:?}; metator only: {only_metator:?}"
    );
}
