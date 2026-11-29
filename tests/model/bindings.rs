//! The default key bindings against the model and the protocol's masks.

use metator::bindings::actions::{Dispatch, dispatch};
use metator::bindings::keys;
use metator::layout::{Horizontal, Message};
use metator::model::{Command, Vertical};
use victi_config::{Action, Chord, MetatorConfig};

fn chord(s: &str) -> Chord {
    s.parse().unwrap()
}

#[test]
fn every_default_binding_has_a_keysym_and_a_model_command_or_spawn() {
    for binding in MetatorConfig::default().bindings {
        assert!(keys::chord(&binding.chord).is_some(), "{}", binding.chord);
        match (&binding.action, dispatch(&binding.action)) {
            (Action::Spawn { .. }, Dispatch::Spawn(_)) => {}
            (_, Dispatch::Model(_)) => {}
            (action, other) => panic!("{action:?} dispatches to {other:?}"),
        }
    }
}

#[test]
fn chords_become_keysyms_and_protocol_masks() {
    assert_eq!(keys::chord(&chord("Super+Q")), Some((0x71, keys::mask::MOD4)));
    assert_eq!(
        keys::chord(&chord("Super+Shift+Ctrl+Alt+Return")),
        Some((0xff0d, keys::mask::MOD4 | keys::mask::SHIFT | keys::mask::CTRL | keys::mask::MOD1))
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
    assert_eq!(command(Action::ExpelFromColumn), Command::Layout(Message::ExpelFromColumn));
    let (Command::Layout(Message::ResizeColumn(grow)), Command::Layout(Message::ResizeColumn(shrink))) =
        (command(Action::GrowColumn), command(Action::ShrinkColumn))
    else {
        panic!("resize commands");
    };
    assert!(grow > 0.0 && shrink == -grow);
    assert_eq!(command(Action::MoveWindowToWorkspaceUp), Command::MoveWindowToWorkspace(Vertical::Up));
    assert_eq!(command(Action::MoveWindowToWorkspaceDown), Command::MoveWindowToWorkspace(Vertical::Down));
    assert_eq!(command(Action::FocusOutputLeft), Command::FocusOutput(Horizontal::Left));
    assert_eq!(command(Action::FocusOutputRight), Command::FocusOutput(Horizontal::Right));
}

#[test]
fn ipc_action_names_are_the_names_metator_toml_uses() {
    use metator::bindings::actions::{Named, names, parse};
    let mut config_names = 0;
    for name in names() {
        let args: &[String] = match name {
            "spawn" => &[String::from("foot")],
            "focus-workspace" => &[String::from("1")],
            _ => &[],
        };
        let Ok(Named::Config(action)) = parse(name, args) else {
            continue;
        };
        let source = match name {
            "spawn" => format!("[[bindings]]\nchord = \"Super+A\"\naction = \"{name}\"\ncommand = [\"foot\"]\n"),
            _ => format!("[[bindings]]\nchord = \"Super+A\"\naction = \"{name}\"\n"),
        };
        let config: MetatorConfig = victi_config::load_str(std::path::Path::new("metator.toml"), &source)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(config.bindings[0].action, action, "{name}");
        config_names += 1;
    }
    // Every action victi-config has is reachable by name.
    assert_eq!(config_names, MetatorConfig::default().bindings.len());
}
