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
        Action::ToggleMaximize => Command::ToggleMaximize,
        Action::ToggleFullscreen => Command::ToggleFullscreen,
        Action::MoveWindowToOutputLeft => Command::MoveWindowToOutput(Horizontal::Left),
        Action::MoveWindowToOutputRight => Command::MoveWindowToOutput(Horizontal::Right),
        Action::FocusWorkspace { workspace } => Command::FocusWorkspace(*workspace as usize),
        Action::Spawn { command } => return Dispatch::Spawn(command.clone()),
    };
    Dispatch::Model(command)
}

/// The actions without arguments, by the names `metator.toml` uses.
const SIMPLE_ACTIONS: &[(&str, Action)] = &[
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
    ("toggle-maximize", Action::ToggleMaximize),
    ("toggle-fullscreen", Action::ToggleFullscreen),
    ("move-window-to-output-left", Action::MoveWindowToOutputLeft),
    ("move-window-to-output-right", Action::MoveWindowToOutputRight),
];

/// Every action name the IPC accepts: all the actions victi-config can bind.
pub fn names() -> Vec<&'static str> {
    let mut names: Vec<&str> = SIMPLE_ACTIONS.iter().map(|(n, _)| *n).collect();
    names.extend(["focus-workspace", "spawn"]);
    names
}

/// Parses an action name and its arguments, as the IPC gets them:
/// `spawn PROGRAM ARGS...`, `focus-workspace N` (from 1), every other action
/// without arguments.
pub fn parse(name: &str, args: &[String]) -> Result<Action, String> {
    if let Some((_, action)) = SIMPLE_ACTIONS.iter().find(|(n, _)| *n == name) {
        return if args.is_empty() {
            Ok(action.clone())
        } else {
            Err(format!("action \"{name}\" takes no arguments"))
        };
    }
    match name {
        "spawn" if !args.is_empty() && !args[0].is_empty() => Ok(Action::Spawn {
            command: args.to_vec(),
        }),
        "spawn" => Err("action \"spawn\" needs a program: spawn PROGRAM [ARGS...]".into()),
        "focus-workspace" => match args {
            [n] => match n.parse::<u32>() {
                Ok(workspace) if workspace >= 1 => Ok(Action::FocusWorkspace { workspace }),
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
