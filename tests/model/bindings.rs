//! The default key bindings against the model and the protocol's masks.

use metator::bindings::actions::{Dispatch, Own, WmAction, dispatch};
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
        match (&binding.action, dispatch(&binding.action.clone().into())) {
            (Action::Spawn { .. }, Dispatch::Spawn(_)) => {}
            (_, Dispatch::Model(_)) => {}
            (Action::SwitcherNext | Action::SwitcherPrevious | Action::ToggleOverview, Dispatch::Chrome(_)) => {}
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
    let command = |a: Action| match dispatch(&a.into()) {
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
    let command = |action: Action| match dispatch(&action.into()) {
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
    use metator::bindings::actions::{names, parse};
    let mut parsed = Vec::new();
    for name in names() {
        if name == "set-layout" || parse(name, &[]).is_ok_and(|a| matches!(a, WmAction::Own(_))) {
            // One of metator's own: victi-config has no name for it yet.
            continue;
        }
        let (args, toml): (&[String], String) = match name {
            "spawn" => (&[String::from("foot")], "command = [\"foot\"]\n".into()),
            "focus-workspace" => (&[String::from("3")], "workspace = 3\n".into()),
            _ => (&[], String::new()),
        };
        let action = parse(name, args).unwrap_or_else(|e| panic!("{name}: {e}"));
        let source = format!("[[bindings]]\nchord = \"Super+A\"\naction = \"{name}\"\n{toml}");
        let config: MetatorConfig = victi_config::load_str(std::path::Path::new("metator.toml"), &source)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(WmAction::Config(config.bindings[0].action.clone()), action, "{name}");
        parsed.push(action);
    }
    // Every action has a name on the IPC, and every default binding's action is one of them.
    for binding in MetatorConfig::default().bindings {
        let same_kind = |a: &WmAction| match a {
            WmAction::Config(a) => std::mem::discriminant(a) == std::mem::discriminant(&binding.action),
            WmAction::Own(_) | WmAction::Script(_) => false,
        };
        assert!(parsed.iter().any(same_kind), "{:?} has no IPC name", binding.action);
    }
    assert!(parse("focus-workspace", &[]).is_err());
    assert!(parse("focus-workspace", &[String::from("0")]).is_err());
    // Not a number: a workspace's name.
    assert_eq!(
        parse("focus-workspace", &[String::from("web")]),
        Ok(WmAction::Own(Own::FocusWorkspaceNamed("web".into())))
    );
    assert!(parse("toggle-maximize", &[String::from("1")]).is_err());
    assert!(parse("nope", &[]).is_err());
}

#[test]
fn metator_s_own_actions_have_names_chords_and_commands() {
    use metator::bindings::actions::{OWN_ACTIONS, own_name, parse};
    use metator::layout::{Direction, Kind};
    for (name, action) in OWN_ACTIONS {
        assert_eq!(parse(name, &[]), Ok(WmAction::Own(action.clone())), "{name}");
        assert_eq!(own_name(action), Some(*name));
        let Dispatch::Model(_) = dispatch(&WmAction::Own(action.clone())) else {
            panic!("{name} is not a model command");
        };
    }
    assert_eq!(
        parse("set-layout", &[String::from("grid")]),
        Ok(WmAction::Own(Own::SetLayout(Kind::Grid)))
    );
    assert!(parse("set-layout", &[]).is_err());
    assert_eq!(
        dispatch(&WmAction::Own(Own::Swap(Direction::Up))),
        Dispatch::Model(Command::Layout(Message::Swap(Direction::Up)))
    );
    // Every built-in chord is a valid chord with a keysym, and none takes a
    // chord victi-config binds by default.
    let defaults = MetatorConfig::default().bindings;
    for (chord, action) in metator::policy::own_bindings() {
        assert!(keys::chord(&chord).is_some(), "{chord}");
        assert!(
            !defaults.iter().any(|b| b.chord == chord),
            "{chord} ({action:?}) is bound by default already"
        );
    }
}

#[test]
fn a_configured_chord_wins_over_a_built_in_one() {
    use metator::bindings::KeyBindings;
    let mut config = MetatorConfig::default();
    config.bindings.push(victi_config::Binding {
        chord: chord("Super+Shift+Space"),
        action: Action::ToggleMode,
    });
    let bindings = KeyBindings::new(config.bindings.clone());
    let effective = bindings.effective();
    let on = |c: &str| {
        effective
            .iter()
            .filter(|(k, _)| *k == chord(c))
            .map(|(_, a)| a.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(on("Super+Shift+Space"), [WmAction::Config(Action::ToggleMode)]);
    assert_eq!(on("Super+Ctrl+Space"), [WmAction::Own(Own::CycleLayout(false))]);
    assert_eq!(
        effective.len(),
        config.bindings.len() + metator::policy::own_bindings().len() - 1
    );
}
