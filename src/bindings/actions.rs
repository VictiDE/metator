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
