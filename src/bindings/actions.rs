//! What each configured action does.

use std::process::{Command as Process, Stdio};

use victi_config::Action;

use crate::layout::{Direction, Horizontal, Message};
use crate::model::{Command, Vertical};

/// How much of the usable width `grow-column` and `shrink-column` change a
/// column's width by.
pub const COLUMN_STEP: f64 = 0.1;

/// Where an action goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Dispatch {
    /// A change to window management state.
    Model(Command),
    /// Start a program.
    Spawn(Vec<String>),
}

pub fn dispatch(action: &Action) -> Dispatch {
    let command = match action {
        Action::CloseWindow => Command::CloseWindow,
        Action::FocusLeft => Command::Focus(Direction::Left),
        Action::FocusRight => Command::Focus(Direction::Right),
        Action::FocusUp => Command::Focus(Direction::Up),
        Action::FocusDown => Command::Focus(Direction::Down),
        Action::MoveColumnLeft => Command::MoveColumn(Horizontal::Left),
        Action::MoveColumnRight => Command::MoveColumn(Horizontal::Right),
        Action::ToggleMode => Command::ToggleMode,
        Action::ToggleFloating => Command::ToggleFloating,
        Action::SwitchWorkspaceUp => Command::SwitchWorkspace(Vertical::Up),
        Action::SwitchWorkspaceDown => Command::SwitchWorkspace(Vertical::Down),
        Action::ConsumeIntoColumnLeft => Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)),
        Action::ConsumeIntoColumnRight => Command::Layout(Message::ConsumeIntoColumn(Horizontal::Right)),
        Action::ExpelFromColumn => Command::Layout(Message::ExpelFromColumn),
        Action::GrowColumn => Command::Layout(Message::ResizeColumn(COLUMN_STEP)),
        Action::ShrinkColumn => Command::Layout(Message::ResizeColumn(-COLUMN_STEP)),
        Action::MoveWindowToWorkspaceUp => Command::MoveWindowToWorkspace(Vertical::Up),
        Action::MoveWindowToWorkspaceDown => Command::MoveWindowToWorkspace(Vertical::Down),
        Action::FocusOutputLeft => Command::FocusOutput(Horizontal::Left),
        Action::FocusOutputRight => Command::FocusOutput(Horizontal::Right),
        Action::Spawn { command } => return Dispatch::Spawn(command.clone()),
    };
    Dispatch::Model(command)
}

/// The actions victi-config defines, by the names `metator.toml` uses.
const CONFIG_ACTIONS: &[(&str, Action)] = &[
    ("close-window", Action::CloseWindow),
    ("focus-left", Action::FocusLeft),
    ("focus-right", Action::FocusRight),
    ("focus-up", Action::FocusUp),
    ("focus-down", Action::FocusDown),
    ("move-column-left", Action::MoveColumnLeft),
    ("move-column-right", Action::MoveColumnRight),
    ("toggle-mode", Action::ToggleMode),
    ("toggle-floating", Action::ToggleFloating),
    ("switch-workspace-up", Action::SwitchWorkspaceUp),
    ("switch-workspace-down", Action::SwitchWorkspaceDown),
    ("consume-into-column-left", Action::ConsumeIntoColumnLeft),
    ("consume-into-column-right", Action::ConsumeIntoColumnRight),
    ("expel-from-column", Action::ExpelFromColumn),
    ("grow-column", Action::GrowColumn),
    ("shrink-column", Action::ShrinkColumn),
    ("move-window-to-workspace-up", Action::MoveWindowToWorkspaceUp),
    ("move-window-to-workspace-down", Action::MoveWindowToWorkspaceDown),
    ("focus-output-left", Action::FocusOutputLeft),
    ("focus-output-right", Action::FocusOutputRight),
];

/// Actions metator has that victi-config cannot bind yet (they run from
/// the shell, through the IPC).
const OWN_ACTIONS: &[(&str, Command)] = &[
    ("toggle-maximize", Command::ToggleMaximize),
    ("toggle-fullscreen", Command::ToggleFullscreen),
    ("move-window-to-output-left", Command::MoveWindowToOutput(Horizontal::Left)),
    ("move-window-to-output-right", Command::MoveWindowToOutput(Horizontal::Right)),
];

/// Every action name the IPC accepts.
pub fn names() -> Vec<&'static str> {
    let mut names: Vec<&str> = CONFIG_ACTIONS.iter().map(|(n, _)| *n).collect();
    names.extend(OWN_ACTIONS.iter().map(|(n, _)| *n));
    names.extend(["focus-workspace", "spawn"]);
    names
}

/// An action named on the IPC: one of victi-config's (bindable), or one of
/// metator's own.
#[derive(Debug, Clone, PartialEq)]
pub enum Named {
    Config(Action),
    Command(Command),
}

/// Parses an action name and its arguments: `spawn PROGRAM ARGS...`,
/// `focus-workspace N` (from 1), every other action without arguments.
pub fn parse(name: &str, args: &[String]) -> Result<Named, String> {
    let no_args = |named: Named| {
        if args.is_empty() {
            Ok(named)
        } else {
            Err(format!("action \"{name}\" takes no arguments"))
        }
    };
    if let Some((_, action)) = CONFIG_ACTIONS.iter().find(|(n, _)| *n == name) {
        return no_args(Named::Config(action.clone()));
    }
    if let Some((_, command)) = OWN_ACTIONS.iter().find(|(n, _)| *n == name) {
        return no_args(Named::Command(*command));
    }
    match name {
        "spawn" if !args.is_empty() && !args[0].is_empty() => Ok(Named::Config(Action::Spawn {
            command: args.to_vec(),
        })),
        "spawn" => Err("action \"spawn\" needs a program: spawn PROGRAM [ARGS...]".into()),
        "focus-workspace" => match args {
            [n] => match n.parse::<usize>() {
                Ok(n) if n >= 1 => Ok(Named::Command(Command::FocusWorkspace(n))),
                _ => Err(format!("focus-workspace wants a number from 1, got \"{n}\"")),
            },
            _ => Err("action \"focus-workspace\" needs one number: focus-workspace N".into()),
        },
        _ => Err(format!("unknown action \"{name}\"")),
    }
}

/// Starts a program detached from metator: no standard input, its own
/// process group, and a thread that reaps it when it exits. It does not get
/// metator's own Wayland socket.
pub fn spawn(command: &[String]) {
    let Some((program, args)) = command.split_first() else {
        return;
    };
    let mut process = Process::new(program);
    process.args(args).stdin(Stdio::null()).env_remove("WAYLAND_SOCKET");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
    }
    match process.spawn() {
        Ok(mut child) => {
            let name = program.clone();
            let reaper = std::thread::Builder::new()
                .name("metator-reap".into())
                .spawn(move || match child.wait() {
                    Ok(status) => tracing::debug!("{name} exited: {status}"),
                    Err(e) => tracing::warn!("waiting for {name}: {e}"),
                });
            if let Err(e) = reaper {
                tracing::warn!("cannot start a thread to reap {program}: {e}");
            }
        }
        Err(e) => tracing::warn!("cannot start {program}: {e}"),
    }
}
