//! What each action does: the ones victi-config names (`[[bindings]]` of
//! `metator.toml`), which the shell's socket runs by the same names.

use std::ffi::{OsStr, OsString};
use std::process::{Command as Process, Stdio};

use victi_config::{Action, KeyboardLayout, SizeChange};

use crate::inbox::LayoutChoice;

use crate::layout::{Direction, Horizontal, Kind, Message};
use crate::model::{Command, Model, OutputSide, Vertical};

/// How much of the usable width `grow-column` and `shrink-column` change a
/// column's width by.
pub const COLUMN_STEP: f64 = 0.1;

/// Where an action goes.
pub fn dispatch(action: &Action) -> Dispatch {
    match action {
        Action::FocusWorkspaceNamed { name } => Dispatch::Named(Named::FocusWorkspace(name.clone())),
        Action::MoveWindowToWorkspaceNamed { name } => Dispatch::Named(Named::MoveToWorkspace {
            name: name.clone(),
            column: false,
        }),
        Action::MoveColumnToWorkspaceNamed { name } => Dispatch::Named(Named::MoveToWorkspace {
            name: name.clone(),
            column: true,
        }),
        Action::FocusOutputNamed { output } => Dispatch::Named(Named::FocusOutput(output.clone())),
        Action::MoveWindowToOutputNamed { output } => Dispatch::Named(Named::MoveWindowToOutput(output.clone())),
        Action::MoveColumnToOutputNamed { output } => Dispatch::Named(Named::MoveColumnToOutput(output.clone())),
        Action::MoveWorkspaceToOutputNamed { output } => Dispatch::Named(Named::MoveWorkspaceToOutput(output.clone())),
        Action::Spawn { command } => Dispatch::Spawn(command.clone()),
        Action::SwitcherNext => Dispatch::Chrome(crate::chrome::settings::ChromeAction::SwitcherNext),
        Action::SwitcherPrevious => Dispatch::Chrome(crate::chrome::settings::ChromeAction::SwitcherPrevious),
        Action::ToggleOverview => Dispatch::Chrome(crate::chrome::settings::ChromeAction::ToggleOverview),
        Action::WindowMenu => Dispatch::Chrome(crate::chrome::settings::ChromeAction::WindowMenu),
        Action::SwitchKeyboardLayout { to } => Dispatch::KeyboardLayout(match to {
            KeyboardLayout::Next => LayoutChoice::Next,
            KeyboardLayout::Index(n) => LayoutChoice::Index(*n),
        }),
        Action::ToggleKeyboardShortcutsInhibit => Dispatch::ShortcutsInhibitor,
        action => Dispatch::Model(model_command(action)),
    }
}

/// The model command of an action that changes window management state.
fn model_command(action: &Action) -> Command {
    match action {
        Action::CloseWindow => Command::CloseWindow,
        Action::FocusLeft => Command::Focus(Direction::Left),
        Action::FocusRight => Command::Focus(Direction::Right),
        Action::FocusUp => Command::Focus(Direction::Up),
        Action::FocusDown => Command::Focus(Direction::Down),
        Action::MoveColumnLeft => Command::MoveColumn(Horizontal::Left),
        Action::MoveColumnRight => Command::MoveColumn(Horizontal::Right),
        Action::ToggleMode => Command::ToggleMode,
        Action::SetMode { mode } => Command::SetMode((*mode).into()),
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
        Action::NextLayout => Command::CycleLayout(true),
        Action::PreviousLayout => Command::CycleLayout(false),
        Action::SetLayout { layout } => Command::SetLayout((*layout).into()),
        Action::SwapLeft => Command::Layout(Message::Swap(Direction::Left)),
        Action::SwapRight => Command::Layout(Message::Swap(Direction::Right)),
        Action::SwapUp => Command::Layout(Message::Swap(Direction::Up)),
        Action::SwapDown => Command::Layout(Message::Swap(Direction::Down)),
        Action::IncreaseMasters => Command::Layout(Message::MasterCount(1)),
        Action::DecreaseMasters => Command::Layout(Message::MasterCount(-1)),
        Action::RotateLayout => Command::Layout(Message::Rotate),
        Action::CycleColumnWidth => Command::Layout(Message::CyclePresetWidth(true)),
        Action::CycleColumnWidthBack => Command::Layout(Message::CyclePresetWidth(false)),
        Action::CycleWindowHeight => Command::Layout(Message::CyclePresetHeight(true)),
        Action::CycleWindowHeightBack => Command::Layout(Message::CyclePresetHeight(false)),
        Action::ToggleTabbedColumn => Command::Layout(Message::ToggleTabbed),
        Action::CentreColumn => Command::Layout(Message::CentreColumn),
        Action::MoveColumnToWorkspaceUp => Command::MoveColumnToWorkspace(Vertical::Up),
        Action::MoveColumnToWorkspaceDown => Command::MoveColumnToWorkspace(Vertical::Down),
        Action::MoveColumnToOutputLeft => Command::MoveColumnToOutput(Horizontal::Left),
        Action::MoveColumnToOutputRight => Command::MoveColumnToOutput(Horizontal::Right),
        Action::SnapLeft => Command::Snap(Direction::Left),
        Action::SnapRight => Command::Snap(Direction::Right),
        Action::SnapUp => Command::Snap(Direction::Up),
        Action::SnapDown => Command::Snap(Direction::Down),
        Action::ToggleAlwaysOnTop => Command::ToggleOnTop,
        Action::ToggleOnAllWorkspaces => Command::ToggleSticky,
        Action::MoveWorkspaceToOutputLeft => Command::MoveWorkspaceToOutput(Horizontal::Left),
        Action::MoveWorkspaceToOutputRight => Command::MoveWorkspaceToOutput(Horizontal::Right),
        Action::FocusWorkspacePrevious => Command::FocusWorkspacePrevious,
        Action::MoveToScratchpad => Command::MoveToScratchpad,
        Action::ToggleScratchpad => Command::ToggleScratchpad,
        Action::FocusColumnFirst => Command::FocusColumnEnd(false),
        Action::FocusColumnLast => Command::FocusColumnEnd(true),
        Action::FocusColumnRightOrFirst => Command::FocusWrap(Horizontal::Right),
        Action::FocusColumnLeftOrLast => Command::FocusWrap(Horizontal::Left),
        Action::FocusLeftOrOutput => Command::FocusOrOutput(Direction::Left),
        Action::FocusRightOrOutput => Command::FocusOrOutput(Direction::Right),
        Action::FocusUpOrOutput => Command::FocusOrOutput(Direction::Up),
        Action::FocusDownOrOutput => Command::FocusOrOutput(Direction::Down),
        Action::FocusUpOrWorkspace => Command::FocusOrWorkspace(Vertical::Up),
        Action::FocusDownOrWorkspace => Command::FocusOrWorkspace(Vertical::Down),
        Action::FocusDownOrLeft => Command::FocusEither(Direction::Down, Direction::Left),
        Action::FocusDownOrRight => Command::FocusEither(Direction::Down, Direction::Right),
        Action::FocusUpOrLeft => Command::FocusEither(Direction::Up, Direction::Left),
        Action::FocusUpOrRight => Command::FocusEither(Direction::Up, Direction::Right),
        Action::FocusDownOrTop => Command::FocusRound(Vertical::Down),
        Action::FocusUpOrBottom => Command::FocusRound(Vertical::Up),
        Action::FocusWindowTop => Command::FocusColumnEdge(false),
        Action::FocusWindowBottom => Command::FocusColumnEdge(true),
        Action::FocusWindowPrevious => Command::FocusWindowPrevious,
        Action::FocusFloating => Command::FocusFloating,
        Action::FocusTiling => Command::FocusTiling,
        Action::SwitchFocusFloatingTiling => Command::SwitchFocusFloatingTiling,
        Action::MoveWindowToFloating => Command::SetFloating(true),
        Action::MoveWindowToTiling => Command::SetFloating(false),
        Action::MoveColumnToFirst => Command::Layout(Message::MoveColumnTo(0)),
        Action::MoveColumnToLast => Command::Layout(Message::MoveColumnTo(usize::MAX)),
        Action::MoveWindowUpOrToWorkspaceUp => Command::MoveWindowOrToWorkspace(Vertical::Up),
        Action::MoveWindowDownOrToWorkspaceDown => Command::MoveWindowOrToWorkspace(Vertical::Down),
        Action::MoveColumnLeftOrToOutputLeft => Command::MoveColumnOrToOutput(Horizontal::Left),
        Action::MoveColumnRightOrToOutputRight => Command::MoveColumnOrToOutput(Horizontal::Right),
        Action::ConsumeOrExpelLeft => Command::Layout(Message::ConsumeOrExpel(Horizontal::Left)),
        Action::ConsumeOrExpelRight => Command::Layout(Message::ConsumeOrExpel(Horizontal::Right)),
        Action::CentreVisibleColumns => Command::Layout(Message::CentreVisible),
        Action::ExpandColumnToAvailableWidth => Command::Layout(Message::ExpandColumn),
        Action::ResetWindowHeight => Command::Layout(Message::ResetWindowHeight),
        Action::MoveWorkspaceUp => Command::MoveWorkspace(Vertical::Up),
        Action::MoveWorkspaceDown => Command::MoveWorkspace(Vertical::Down),
        Action::FocusOutputUp => Command::FocusOutputTo(OutputSide::Up),
        Action::FocusOutputDown => Command::FocusOutputTo(OutputSide::Down),
        Action::FocusOutputNext => Command::FocusOutputTo(OutputSide::Next),
        Action::FocusOutputPrevious => Command::FocusOutputTo(OutputSide::Previous),
        Action::MoveWindowToOutputUp => Command::MoveWindowToOutputTo(OutputSide::Up),
        Action::MoveWindowToOutputDown => Command::MoveWindowToOutputTo(OutputSide::Down),
        Action::MoveWindowToOutputNext => Command::MoveWindowToOutputTo(OutputSide::Next),
        Action::MoveWindowToOutputPrevious => Command::MoveWindowToOutputTo(OutputSide::Previous),
        Action::MoveColumnToOutputUp => Command::MoveColumnToOutputTo(OutputSide::Up),
        Action::MoveColumnToOutputDown => Command::MoveColumnToOutputTo(OutputSide::Down),
        Action::MoveColumnToOutputNext => Command::MoveColumnToOutputTo(OutputSide::Next),
        Action::MoveColumnToOutputPrevious => Command::MoveColumnToOutputTo(OutputSide::Previous),
        Action::MoveWorkspaceToOutputUp => Command::MoveWorkspaceToOutputTo(OutputSide::Up),
        Action::MoveWorkspaceToOutputDown => Command::MoveWorkspaceToOutputTo(OutputSide::Down),
        Action::MoveWorkspaceToOutputNext => Command::MoveWorkspaceToOutputTo(OutputSide::Next),
        Action::MoveWorkspaceToOutputPrevious => Command::MoveWorkspaceToOutputTo(OutputSide::Previous),
        Action::FocusColumn { column } => Command::FocusColumn(*column as usize),
        Action::MoveColumnToIndex { column } => {
            Command::Layout(Message::MoveColumnTo((*column as usize).saturating_sub(1)))
        }
        Action::MoveWindowToWorkspace { workspace } => Command::MoveToWorkspace {
            output: None,
            workspace: *workspace as usize,
            column: false,
        },
        Action::MoveColumnToWorkspace { workspace } => Command::MoveToWorkspace {
            output: None,
            workspace: *workspace as usize,
            column: true,
        },
        Action::MoveWorkspaceToIndex { workspace } => Command::MoveWorkspaceToIndex(*workspace as usize),
        Action::SetColumnWidth { width } => match width {
            SizeChange::Set(_) => Command::Layout(Message::SetColumnWidth(width.fraction())),
            SizeChange::Adjust(_) => Command::Layout(Message::ResizeColumn(width.fraction())),
        },
        Action::SetWindowHeight { height } => match height {
            SizeChange::Set(_) => Command::Layout(Message::SetWindowHeight(height.fraction())),
            SizeChange::Adjust(_) => Command::ResizeWindowHeight(height.fraction()),
        },
        Action::FocusWorkspaceNamed { .. }
        | Action::MoveWindowToWorkspaceNamed { .. }
        | Action::MoveColumnToWorkspaceNamed { .. }
        | Action::FocusOutputNamed { .. }
        | Action::MoveWindowToOutputNamed { .. }
        | Action::MoveColumnToOutputNamed { .. }
        | Action::MoveWorkspaceToOutputNamed { .. }
        | Action::Spawn { .. }
        | Action::SwitcherNext
        | Action::SwitcherPrevious
        | Action::ToggleOverview
        | Action::WindowMenu
        | Action::SwitchKeyboardLayout { .. }
        | Action::ToggleKeyboardShortcutsInhibit => unreachable!("dispatched by their own variants"),
    }
}

/// Where an action goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Dispatch {
    /// A change to window management state.
    Model(Command),
    /// Start a program.
    Spawn(Vec<String>),
    /// One of what metator draws: the switcher, the overview.
    Chrome(crate::chrome::settings::ChromeAction),
    /// What names a workspace or an output: the model finds it
    /// ([`resolve`]).
    Named(Named),
    /// Switch the keyboard's layout (`limen_seat_v1.set_keyboard_layout`,
    /// sent with the update).
    KeyboardLayout(LayoutChoice),
    /// Let the focused window's keyboard shortcuts inhibitor go, or take
    /// effect again: the compositor's to do
    /// (`limen_seat_v1.toggle_shortcuts_inhibitor`).
    ShortcutsInhibitor,
}

/// An action that names a workspace (`[[workspaces]]`) or an output (by
/// its connector name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    /// Show the workspace with this name.
    FocusWorkspace(String),
    /// Move the focused window (or its column) there, and follow it.
    MoveToWorkspace {
        name: String,
        column: bool,
    },
    FocusOutput(String),
    MoveWindowToOutput(String),
    MoveColumnToOutput(String),
    MoveWorkspaceToOutput(String),
}

/// The model command a named action is, with the workspace or the output
/// found; `None` (logged) when there is none of that name.
pub fn resolve(model: &Model, named: &Named) -> Option<Command> {
    let command = match named {
        Named::FocusWorkspace(name) => model
            .named_workspace(name)
            .map(|(output, i)| Command::FocusWorkspaceOn {
                output,
                workspace: i + 1,
            }),
        Named::MoveToWorkspace { name, column } => {
            model.named_workspace(name).map(|(output, i)| Command::MoveToWorkspace {
                output: Some(output),
                workspace: i + 1,
                column: *column,
            })
        }
        Named::FocusOutput(key) => model.output_by_key(key).map(Command::FocusOutputId),
        Named::MoveWindowToOutput(key) => model.output_by_key(key).map(Command::MoveWindowToOutputId),
        Named::MoveColumnToOutput(key) => model.output_by_key(key).map(Command::MoveColumnToOutputId),
        Named::MoveWorkspaceToOutput(key) => model.output_by_key(key).map(Command::MoveWorkspaceToOutputId),
    };
    if command.is_none() {
        tracing::info!("{named:?}: no workspace or output of that name");
    }
    command
}

/// The actions without arguments, by the names `metator.toml` uses.
pub const SIMPLE_ACTIONS: &[(&str, Action)] = &[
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
    ("switcher-next", Action::SwitcherNext),
    ("switcher-previous", Action::SwitcherPrevious),
    ("toggle-overview", Action::ToggleOverview),
    ("window-menu", Action::WindowMenu),
    ("next-layout", Action::NextLayout),
    ("previous-layout", Action::PreviousLayout),
    ("swap-left", Action::SwapLeft),
    ("swap-right", Action::SwapRight),
    ("swap-up", Action::SwapUp),
    ("swap-down", Action::SwapDown),
    ("increase-masters", Action::IncreaseMasters),
    ("decrease-masters", Action::DecreaseMasters),
    ("rotate-layout", Action::RotateLayout),
    ("cycle-column-width", Action::CycleColumnWidth),
    ("cycle-column-width-back", Action::CycleColumnWidthBack),
    ("cycle-window-height", Action::CycleWindowHeight),
    ("cycle-window-height-back", Action::CycleWindowHeightBack),
    ("toggle-tabbed-column", Action::ToggleTabbedColumn),
    ("centre-column", Action::CentreColumn),
    ("move-column-to-workspace-up", Action::MoveColumnToWorkspaceUp),
    ("move-column-to-workspace-down", Action::MoveColumnToWorkspaceDown),
    ("move-column-to-output-left", Action::MoveColumnToOutputLeft),
    ("move-column-to-output-right", Action::MoveColumnToOutputRight),
    ("snap-left", Action::SnapLeft),
    ("snap-right", Action::SnapRight),
    ("snap-up", Action::SnapUp),
    ("snap-down", Action::SnapDown),
    ("toggle-always-on-top", Action::ToggleAlwaysOnTop),
    ("toggle-on-all-workspaces", Action::ToggleOnAllWorkspaces),
    ("move-workspace-to-output-left", Action::MoveWorkspaceToOutputLeft),
    ("move-workspace-to-output-right", Action::MoveWorkspaceToOutputRight),
    ("focus-workspace-previous", Action::FocusWorkspacePrevious),
    ("move-to-scratchpad", Action::MoveToScratchpad),
    ("toggle-scratchpad", Action::ToggleScratchpad),
    ("focus-column-first", Action::FocusColumnFirst),
    ("focus-column-last", Action::FocusColumnLast),
    ("focus-column-right-or-first", Action::FocusColumnRightOrFirst),
    ("focus-column-left-or-last", Action::FocusColumnLeftOrLast),
    ("focus-left-or-output", Action::FocusLeftOrOutput),
    ("focus-right-or-output", Action::FocusRightOrOutput),
    ("focus-up-or-output", Action::FocusUpOrOutput),
    ("focus-down-or-output", Action::FocusDownOrOutput),
    ("focus-up-or-workspace", Action::FocusUpOrWorkspace),
    ("focus-down-or-workspace", Action::FocusDownOrWorkspace),
    ("focus-down-or-left", Action::FocusDownOrLeft),
    ("focus-down-or-right", Action::FocusDownOrRight),
    ("focus-up-or-left", Action::FocusUpOrLeft),
    ("focus-up-or-right", Action::FocusUpOrRight),
    ("focus-down-or-top", Action::FocusDownOrTop),
    ("focus-up-or-bottom", Action::FocusUpOrBottom),
    ("focus-window-top", Action::FocusWindowTop),
    ("focus-window-bottom", Action::FocusWindowBottom),
    ("focus-window-previous", Action::FocusWindowPrevious),
    ("focus-floating", Action::FocusFloating),
    ("focus-tiling", Action::FocusTiling),
    ("switch-focus-floating-tiling", Action::SwitchFocusFloatingTiling),
    ("move-window-to-floating", Action::MoveWindowToFloating),
    ("move-window-to-tiling", Action::MoveWindowToTiling),
    ("move-column-to-first", Action::MoveColumnToFirst),
    ("move-column-to-last", Action::MoveColumnToLast),
    ("move-window-up-or-to-workspace-up", Action::MoveWindowUpOrToWorkspaceUp),
    (
        "move-window-down-or-to-workspace-down",
        Action::MoveWindowDownOrToWorkspaceDown,
    ),
    (
        "move-column-left-or-to-output-left",
        Action::MoveColumnLeftOrToOutputLeft,
    ),
    (
        "move-column-right-or-to-output-right",
        Action::MoveColumnRightOrToOutputRight,
    ),
    ("consume-or-expel-left", Action::ConsumeOrExpelLeft),
    ("consume-or-expel-right", Action::ConsumeOrExpelRight),
    ("centre-visible-columns", Action::CentreVisibleColumns),
    ("expand-column-to-available-width", Action::ExpandColumnToAvailableWidth),
    ("reset-window-height", Action::ResetWindowHeight),
    ("move-workspace-up", Action::MoveWorkspaceUp),
    ("move-workspace-down", Action::MoveWorkspaceDown),
    ("focus-output-up", Action::FocusOutputUp),
    ("focus-output-down", Action::FocusOutputDown),
    ("focus-output-next", Action::FocusOutputNext),
    ("focus-output-previous", Action::FocusOutputPrevious),
    ("move-window-to-output-up", Action::MoveWindowToOutputUp),
    ("move-window-to-output-down", Action::MoveWindowToOutputDown),
    ("move-window-to-output-next", Action::MoveWindowToOutputNext),
    ("move-window-to-output-previous", Action::MoveWindowToOutputPrevious),
    ("move-column-to-output-up", Action::MoveColumnToOutputUp),
    ("move-column-to-output-down", Action::MoveColumnToOutputDown),
    ("move-column-to-output-next", Action::MoveColumnToOutputNext),
    ("move-column-to-output-previous", Action::MoveColumnToOutputPrevious),
    ("move-workspace-to-output-up", Action::MoveWorkspaceToOutputUp),
    ("move-workspace-to-output-down", Action::MoveWorkspaceToOutputDown),
    ("move-workspace-to-output-next", Action::MoveWorkspaceToOutputNext),
    (
        "move-workspace-to-output-previous",
        Action::MoveWorkspaceToOutputPrevious,
    ),
    (
        "toggle-keyboard-shortcuts-inhibit",
        Action::ToggleKeyboardShortcutsInhibit,
    ),
];

/// Every action name the IPC accepts: all the actions victi-config can bind.
pub fn names() -> Vec<&'static str> {
    let mut names: Vec<&str> = SIMPLE_ACTIONS.iter().map(|(n, _)| *n).collect();
    names.extend(["focus-workspace", "spawn", "set-layout", "set-mode", "switch-layout"]);
    names.extend(ARGUMENT_ACTIONS);
    names
}

/// The actions with an argument besides `focus-workspace`, `spawn`,
/// `set-layout`, `set-mode` and `switch-layout`.
pub const ARGUMENT_ACTIONS: [&str; 11] = [
    "focus-column",
    "move-column-to-index",
    "move-window-to-workspace",
    "move-column-to-workspace",
    "move-workspace-to-index",
    "focus-output",
    "move-window-to-output",
    "move-column-to-output",
    "move-workspace-to-output",
    "set-column-width",
    "set-window-height",
];

/// The name of an action as `metator.toml` writes it (without its arguments).
pub fn name(action: &Action) -> &'static str {
    match action {
        Action::FocusWorkspace { .. } | Action::FocusWorkspaceNamed { .. } => "focus-workspace",
        Action::Spawn { .. } => "spawn",
        Action::SetLayout { .. } => "set-layout",
        Action::SetMode { .. } => "set-mode",
        Action::SwitchKeyboardLayout { .. } => "switch-layout",
        Action::FocusColumn { .. } => "focus-column",
        Action::MoveColumnToIndex { .. } => "move-column-to-index",
        Action::MoveWindowToWorkspace { .. } | Action::MoveWindowToWorkspaceNamed { .. } => "move-window-to-workspace",
        Action::MoveColumnToWorkspace { .. } | Action::MoveColumnToWorkspaceNamed { .. } => "move-column-to-workspace",
        Action::MoveWorkspaceToIndex { .. } => "move-workspace-to-index",
        Action::FocusOutputNamed { .. } => "focus-output",
        Action::MoveWindowToOutputNamed { .. } => "move-window-to-output",
        Action::MoveColumnToOutputNamed { .. } => "move-column-to-output",
        Action::MoveWorkspaceToOutputNamed { .. } => "move-workspace-to-output",
        Action::SetColumnWidth { .. } => "set-column-width",
        Action::SetWindowHeight { .. } => "set-window-height",
        other => SIMPLE_ACTIONS
            .iter()
            .find(|(_, a)| a == other)
            .map_or("", |(name, _)| name),
    }
}

/// Parses an action name and its arguments, as the IPC gets them:
/// `spawn PROGRAM ARGS...`, `focus-workspace N` (from 1) or `focus-workspace
/// NAME`, `set-layout NAME`, `set-mode scrolling|tiling|stacking`, `switch-layout [next|N]` (N from 0; without an
/// argument the next layout), `focus-column N`, `move-column-to-index N`,
/// `move-window-to-workspace N|NAME`, `move-column-to-workspace N|NAME`,
/// `move-workspace-to-index N`, `focus-output NAME` and the three
/// `move-...-to-output NAME`, `set-column-width SIZE` and `set-window-height
/// SIZE` (`50%`, `+10%`, `-10%`), every other action without arguments.
pub fn parse(name: &str, args: &[String]) -> Result<Action, String> {
    if let Some((_, action)) = SIMPLE_ACTIONS.iter().find(|(n, _)| *n == name) {
        return if args.is_empty() {
            Ok(action.clone())
        } else {
            Err(format!("action \"{name}\" takes no arguments"))
        };
    }
    match name {
        "spawn" if !args.is_empty() && !args[0].is_empty() => Ok(Action::Spawn { command: args.to_vec() }),
        "spawn" => Err("action \"spawn\" needs a program: spawn PROGRAM [ARGS...]".into()),
        "focus-workspace" => match args {
            [n] => match n.parse::<u32>() {
                Ok(workspace) if workspace >= 1 => Ok(Action::FocusWorkspace { workspace }),
                Ok(_) => Err(format!("focus-workspace wants a number from 1, got \"{n}\"")),
                // Not a number: a named workspace.
                Err(_) if !n.is_empty() => Ok(Action::FocusWorkspaceNamed { name: n.clone() }),
                Err(_) => Err("focus-workspace wants a number from 1 or a workspace's name".into()),
            },
            _ => Err("action \"focus-workspace\" needs one number or name: focus-workspace N".into()),
        },
        "set-layout" => match args {
            // victi-config's layouts only: a scripted layout (`Kind::Script`)
            // has no `LayoutKind` yet; the socket takes those as a script
            // request (`ipc::parse`).
            [layout] => Kind::builtin(layout)
                .map(|k| Action::SetLayout { layout: k.into() })
                .ok_or_else(|| {
                    format!(
                        "unknown layout \"{layout}\" (expected one of {})",
                        Kind::names().join(", ")
                    )
                }),
            _ => Err(format!(
                "action \"set-layout\" needs a layout: set-layout {}",
                Kind::names().join("|")
            )),
        },
        "set-mode" => match args {
            [mode] => crate::model::Mode::from_name(mode)
                .map(|m| Action::SetMode { mode: m.into() })
                .ok_or_else(|| format!("unknown mode \"{mode}\" (expected scrolling, tiling or stacking)")),
            _ => Err("action \"set-mode\" needs a mode: set-mode scrolling|tiling|stacking".into()),
        },
        "switch-layout" => match args {
            [] => Ok(Action::SwitchKeyboardLayout {
                to: KeyboardLayout::Next,
            }),
            [which] if which == "next" => Ok(Action::SwitchKeyboardLayout {
                to: KeyboardLayout::Next,
            }),
            [n] => n
                .parse::<u32>()
                .map(|n| Action::SwitchKeyboardLayout {
                    to: KeyboardLayout::Index(n),
                })
                .map_err(|_| format!("switch-layout wants next or a layout's number from 0, got \"{n}\"")),
            _ => Err("action \"switch-layout\" takes next or a number: switch-layout [next|N]".into()),
        },
        "focus-column" | "move-column-to-index" => match args {
            [n] => match n.parse::<u32>() {
                Ok(column) if column >= 1 && name == "focus-column" => Ok(Action::FocusColumn { column }),
                Ok(column) if column >= 1 => Ok(Action::MoveColumnToIndex { column }),
                _ => Err(format!("{name} wants a column's number from 1, got \"{n}\"")),
            },
            _ => Err(format!("action \"{name}\" needs one number: {name} N")),
        },
        "move-window-to-workspace" | "move-column-to-workspace" => {
            let column = name == "move-column-to-workspace";
            match args {
                [n] => match n.parse::<u32>() {
                    Ok(workspace) if workspace >= 1 && column => Ok(Action::MoveColumnToWorkspace { workspace }),
                    Ok(workspace) if workspace >= 1 => Ok(Action::MoveWindowToWorkspace { workspace }),
                    Ok(_) => Err(format!("{name} wants a number from 1, got \"{n}\"")),
                    Err(_) if !n.is_empty() && column => Ok(Action::MoveColumnToWorkspaceNamed { name: n.clone() }),
                    Err(_) if !n.is_empty() => Ok(Action::MoveWindowToWorkspaceNamed { name: n.clone() }),
                    Err(_) => Err(format!("{name} wants a number from 1 or a workspace's name")),
                },
                _ => Err(format!("action \"{name}\" needs one number or name: {name} N")),
            }
        }
        "move-workspace-to-index" => match args {
            [n] => match n.parse::<u32>() {
                Ok(workspace) if workspace >= 1 => Ok(Action::MoveWorkspaceToIndex { workspace }),
                _ => Err(format!("move-workspace-to-index wants a place from 1, got \"{n}\"")),
            },
            _ => Err("action \"move-workspace-to-index\" needs one number: move-workspace-to-index N".into()),
        },
        "focus-output" | "move-window-to-output" | "move-column-to-output" | "move-workspace-to-output" => match args {
            [output] if !output.trim().is_empty() => {
                let output = output.trim().to_owned();
                Ok(match name {
                    "focus-output" => Action::FocusOutputNamed { output },
                    "move-window-to-output" => Action::MoveWindowToOutputNamed { output },
                    "move-column-to-output" => Action::MoveColumnToOutputNamed { output },
                    _ => Action::MoveWorkspaceToOutputNamed { output },
                })
            }
            _ => Err(format!(
                "action \"{name}\" needs an output's connector name: {name} DP-1"
            )),
        },
        "set-column-width" | "set-window-height" => match args {
            [size] => {
                let size: SizeChange = size.parse()?;
                Ok(if name == "set-column-width" {
                    Action::SetColumnWidth { width: size }
                } else {
                    Action::SetWindowHeight { height: size }
                })
            }
            _ => Err(format!("action \"{name}\" needs a size: {name} 50%|+10%|-10%")),
        },
        _ => Err(format!("unknown action \"{name}\"")),
    }
}

/// Names the client display explicitly, as `--client-display` does.
pub const CLIENT_DISPLAY_VAR: &str = "METATOR_CLIENT_DISPLAY";

/// The Wayland display of ordinary clients, which the programs metator
/// starts connect to: `explicit` (`--client-display`, else
/// `METATOR_CLIENT_DISPLAY`) if given, else metator's own display (limen's
/// window-manager socket) without the `-wm` limen appends to the client
/// socket's name. None when neither gives one.
pub fn client_display(explicit: Option<&str>, own: Option<&str>) -> Option<String> {
    if let Some(display) = explicit.filter(|d| !d.is_empty()) {
        return Some(display.to_owned());
    }
    own?.strip_suffix("-wm").filter(|d| !d.is_empty()).map(str::to_owned)
}

/// [`client_display`] from metator's environment.
pub fn client_display_from_env() -> Option<String> {
    client_display(
        std::env::var(CLIENT_DISPLAY_VAR).ok().as_deref(),
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
    )
}

/// Variables a started program does not get: metator's own (`METATOR_*`)
/// and those that lead to the window-manager socket (`WAYLAND_DISPLAY` is
/// then set to the client display).
fn withheld(name: &OsStr) -> bool {
    name == "WAYLAND_DISPLAY"
        || name == "WAYLAND_SOCKET"
        || name == "LIMEN_WM_DISPLAY"
        || name.as_encoded_bytes().starts_with(b"METATOR_")
}

/// The environment of a started program: `vars` (metator's) without what
/// [`withheld`] names, and `WAYLAND_DISPLAY` set to `display`, the client
/// display; without one the program gets no `WAYLAND_DISPLAY`.
pub fn child_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    display: Option<&str>,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<_> = vars.into_iter().filter(|(name, _)| !withheld(name)).collect();
    if let Some(display) = display {
        env.push(("WAYLAND_DISPLAY".into(), display.into()));
    }
    env
}

/// Starts a program on the client display metator's environment gives
/// ([`client_display_from_env`]), with `vars` besides metator's
/// environment; see [`spawn_with_env`].
pub fn spawn(command: &[String], vars: &[(String, String)]) {
    spawn_on(command, client_display_from_env().as_deref(), vars);
}

/// Starts a program on `display`, with `vars` besides metator's
/// environment (they win over its own); see [`spawn_with_env`].
pub fn spawn_on(command: &[String], display: Option<&str>, vars: &[(String, String)]) {
    let extra = vars.iter().map(|(k, v)| (OsString::from(k), OsString::from(v)));
    spawn_with_env(command, display, std::env::vars_os().chain(extra));
}

/// The process a plugin's script starts (`metator.spawn`), not started
/// yet: as the shell's plugin host starts a plugin's programs, never as a
/// program of the person's session. Found by its name in the system's
/// folders only (`victi_config::run::SYSTEM_PATH`); its environment the
/// language, the time zone, the home folder, that PATH and the plugin's id
/// (`victi_config::run::plugin_environment`): no `XDG_RUNTIME_DIR`, no
/// `WAYLAND_DISPLAY`, no session bus, so it reaches none of the session's
/// sockets by what it is given (the shell's, this window manager's, the
/// scenes'), opens no window and sends no message on the bus; and the shell
/// and the window manager hold a process with the plugin's id to what a
/// plugin may ask (gate). It starts in the home folder, without standard
/// input or output, and can never gain privileges (`no_new_privs`).
/// `Err`: why it is not started (a path, not installed in the system's
/// folders, or a program no plugin may run whatever its approval).
pub fn plugin_process(
    plugin: &str,
    command: &[String],
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<Process, String> {
    let Some(program) = command.first() else {
        return Err("no program".into());
    };
    if let Some(why) = victi_config::run::command_refused(command) {
        return Err(why);
    }
    let exe = victi_config::run::system_program(program)
        .ok_or_else(|| format!("{program} is not installed in the system's folders"))?;
    let env = victi_config::run::plugin_environment(vars, plugin);
    let home = env
        .iter()
        .find(|(k, _)| k == "HOME")
        .map(|(_, v)| std::path::PathBuf::from(v))
        .filter(|h| h.is_absolute() && h.is_dir())
        .unwrap_or_else(|| "/".into());
    let mut process = Process::new(exe);
    process
        .args(&command[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_clear()
        .envs(env)
        .current_dir(home);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
        // SAFETY: `close_inherited` and prctl are async-signal-safe.
        unsafe {
            process.pre_exec(|| {
                #[cfg(any(target_os = "linux", target_os = "android"))]
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                close_inherited()
            });
        }
    }
    // In a box of its own: nothing it starts leaves its ancestry, which
    // keeps the plugin's mark (victi_config::run::boxed).
    #[cfg(target_os = "linux")]
    victi_config::run::boxed(&mut process);
    Ok(process)
}

/// Starts what a plugin's script asked for ([`plugin_process`]), detached,
/// from a thread of its own that waits for it: its box dies with the
/// thread that started it, so that thread lives as long as the box does.
/// What is refused is said in the log.
pub fn spawn_for_plugin(plugin: &str, command: &[String]) {
    let shown = command.first().map(String::as_str).unwrap_or("").to_owned();
    let mut process = match plugin_process(plugin, command, std::env::vars_os()) {
        Ok(p) => p,
        Err(why) => {
            tracing::warn!("plugin {plugin}: {shown} not started: {why}");
            return;
        }
    };
    let (plugin, line) = (plugin.to_owned(), command.join(" "));
    let reaper = std::thread::Builder::new().name("metator-reap".into()).spawn(move || {
        let name = format!("{plugin}: {shown}");
        match process.spawn() {
            Ok(mut child) => {
                tracing::info!("plugin {plugin} starts {line}");
                match child.wait() {
                    Ok(status) => tracing::info!("plugin {name} exited: {status}"),
                    Err(e) => tracing::warn!("waiting for plugin {name}: {e}"),
                }
            }
            Err(e) => tracing::warn!("plugin {plugin}: cannot start {shown}: {e}"),
        }
    });
    if let Err(e) = reaper {
        tracing::warn!("cannot start a thread for a plugin's program: {e}");
    }
}

/// Marks every descriptor from 3 up close-on-exec, in the child between
/// fork and exec: the program then starts with standard input, output and
/// error only. metator holds descriptors it never meant to pass on, opened
/// by libraries without `O_CLOEXEC` (a Vulkan driver's `/dev/udmabuf`, its
/// memfds and pipes) and, with a launcher, its own privileged connection
/// (`WAYLAND_SOCKET`; wayland-client marks that one, but nothing should
/// depend on it). Close-on-exec rather than closed: std's own pipe that
/// reports a failed exec back must stay open until the exec.
///
/// Only async-signal-safe calls: no allocation, no locks.
#[cfg(unix)]
fn close_inherited() -> std::io::Result<()> {
    const FIRST: libc::c_uint = 3;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // close_range(2) with CLOSE_RANGE_CLOEXEC: Linux 5.11.
        const CLOSE_RANGE_CLOEXEC: libc::c_long = 1 << 2;
        // SAFETY: a plain system call on numbers.
        let r = unsafe {
            libc::syscall(
                libc::SYS_close_range,
                FIRST as libc::c_long,
                libc::c_uint::MAX as libc::c_long,
                CLOSE_RANGE_CLOEXEC,
            )
        };
        if r == 0 {
            return Ok(());
        }
        // ENOSYS (an older kernel) or EINVAL (no CLOEXEC flag): one by one.
    }
    // SAFETY: getrlimit and fcntl on numbers.
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    let top = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0 {
        // A huge or infinite limit is cut to what a process plausibly holds.
        limit.rlim_cur.min(1 << 20) as libc::c_int
    } else {
        4096
    };
    for fd in FIRST as libc::c_int..top {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags >= 0
            && flags & libc::FD_CLOEXEC == 0
            && unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Starts a program detached from metator: no standard input, its own
/// process group, no descriptor of metator's but standard output and error
/// ([`close_inherited`]), and a thread that reaps it when it exits. Its
/// environment is `vars` as [`child_env`] makes it: it is a client of the
/// ordinary socket, never of the window-manager one.
pub fn spawn_with_env(command: &[String], display: Option<&str>, vars: impl IntoIterator<Item = (OsString, OsString)>) {
    let Some((program, args)) = command.split_first() else {
        return;
    };
    let mut process = Process::new(program);
    process
        .args(args)
        .stdin(Stdio::null())
        .env_clear()
        .envs(child_env(vars, display));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
        // SAFETY: `close_inherited` is async-signal-safe.
        unsafe {
            process.pre_exec(close_inherited);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `window-menu`: a name of its own, read and written alike, and the
    /// chrome's to answer (the menu of the focused window, frame or none).
    #[test]
    fn the_window_menu_is_an_action_of_the_chrome() {
        let action = parse("window-menu", &[]).unwrap();
        assert_eq!(action, Action::WindowMenu);
        assert_eq!(name(&action), "window-menu");
        assert!(names().contains(&"window-menu"));
        assert_eq!(
            dispatch(&action),
            Dispatch::Chrome(crate::chrome::settings::ChromeAction::WindowMenu)
        );
        let binding: victi_config::Binding =
            toml::from_str("chord = \"Alt+Space\"\naction = \"window-menu\"\n").unwrap();
        assert_eq!(binding.action, Action::WindowMenu);
    }

    #[test]
    fn the_client_display_is_the_explicit_one_or_the_own_one_without_wm() {
        assert_eq!(
            client_display(Some("wayland-7"), Some("limen-0-wm")).as_deref(),
            Some("wayland-7")
        );
        assert_eq!(client_display(Some(""), Some("limen-0-wm")).as_deref(), Some("limen-0"));
        assert_eq!(client_display(None, Some("limen-0-wm")).as_deref(), Some("limen-0"));
        assert_eq!(
            client_display(None, Some("/run/user/1000/limen-0-wm")).as_deref(),
            Some("/run/user/1000/limen-0")
        );
        // Not a window-manager socket's name: nothing to give programs.
        assert_eq!(client_display(None, Some("wayland-1")), None);
        assert_eq!(client_display(None, Some("-wm")), None);
        assert_eq!(client_display(None, None), None);
    }

    /// The real spawn path: `sh` writes the environment it got to a file.
    #[test]
    fn a_spawned_program_gets_the_client_socket_and_none_of_metators_variables() {
        let dir = std::env::temp_dir().join(format!("metator-spawn-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("env");
        let done = dir.join("done");
        let vars: Vec<(OsString, OsString)> = [
            ("PATH", std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into())),
            ("HOME", "/home/someone".into()),
            ("XDG_RUNTIME_DIR", "/run/user/1000".into()),
            ("WAYLAND_DISPLAY", "limen-0-wm".into()),
            ("WAYLAND_SOCKET", "5".into()),
            ("LIMEN_WM_DISPLAY", "limen-0-wm".into()),
            ("METATOR_SOCKET", "/run/user/1000/metator-limen-0.sock".into()),
            ("METATOR_LOG", "debug".into()),
            ("METATOR_CLIENT_DISPLAY", "limen-0".into()),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        let script = format!("env > '{}'; : > '{}'", out.display(), done.display());
        spawn_with_env(&["sh".into(), "-c".into(), script], Some("limen-0"), vars);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !done.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the spawned sh never wrote its environment"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let env = std::fs::read_to_string(&out).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let lines: Vec<&str> = env.lines().collect();
        assert!(lines.contains(&"WAYLAND_DISPLAY=limen-0"), "{env}");
        assert!(lines.contains(&"XDG_RUNTIME_DIR=/run/user/1000"), "{env}");
        assert!(lines.contains(&"HOME=/home/someone"), "{env}");
        for name in ["WAYLAND_SOCKET=", "LIMEN_WM_DISPLAY=", "METATOR_"] {
            assert!(
                !lines.iter().any(|l| l.starts_with(name)),
                "{name} reached the program:\n{env}"
            );
        }
    }

    /// A spawned program holds standard input, output and error and
    /// nothing else of metator's: not a descriptor a library left without
    /// close-on-exec (a pipe here, as a Vulkan driver's), not the
    /// privileged connection `WAYLAND_SOCKET` names. The helper lists
    /// `/proc/self/fd`; besides 0, 1 and 2 it holds only the directory it
    /// reads.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_spawned_program_inherits_no_descriptor_but_the_standard_three() {
        let dir = std::env::temp_dir().join(format!("metator-spawn-fds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("fds");
        let tmp = dir.join("fds.tmp");

        // Descriptors metator holds without close-on-exec.
        let mut pipe = [0; 2];
        assert_eq!(unsafe { libc::pipe(pipe.as_mut_ptr()) }, 0);
        let mut pair = [0; 2];
        assert_eq!(
            unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, pair.as_mut_ptr()) },
            0
        );
        let leaked = [pipe[0], pipe[1], pair[0], pair[1]];
        for fd in leaked {
            assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) } & libc::FD_CLOEXEC, 0);
        }
        let vars: Vec<(OsString, OsString)> = [
            ("PATH", std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into())),
            ("WAYLAND_SOCKET", pair[0].to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        let script = format!(
            "ls -l /proc/self/fd > '{}' 2>&1; mv '{}' '{}'",
            tmp.display(),
            tmp.display(),
            out.display()
        );
        spawn_with_env(&["sh".into(), "-c".into(), script], Some("limen-0"), vars);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !out.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the spawned helper never listed its descriptors"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let listing = std::fs::read_to_string(&out).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        for fd in leaked {
            unsafe { libc::close(fd) };
        }

        // `lrwx------ 1 u g 64 Nov 29 12:00 3 -> /proc/4711/fd`
        let mut fds = Vec::new();
        for line in listing.lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            if let Some(arrow) = words.iter().position(|w| *w == "->") {
                let fd: i32 = words[arrow - 1].parse().expect(&listing);
                let target = words.get(arrow + 1).copied().unwrap_or("");
                fds.push((fd, target.to_owned()));
            }
        }
        assert!(
            fds.iter().any(|(fd, _)| *fd == 1),
            "no listing of descriptors:\n{listing}"
        );
        let others: Vec<_> = fds
            .iter()
            .filter(|(fd, target)| *fd > 2 && !(target.starts_with("/proc/") && target.ends_with("/fd")))
            .collect();
        assert!(others.is_empty(), "the program inherited {others:?}:\n{listing}");
        assert!(fds.len() <= 4, "{listing}");
    }

    #[test]
    fn without_a_client_display_a_program_gets_no_wayland_display() {
        let vars = [
            ("WAYLAND_DISPLAY".into(), "limen-0-wm".into()),
            ("HOME".into(), "/h".into()),
        ];
        assert_eq!(child_env(vars, None), [(OsString::from("HOME"), OsString::from("/h"))]);
    }

    /// What a plugin's script starts sees, by running it: `printenv` from
    /// the system's folders, given the session's whole environment (the
    /// runtime folder, the display, the bus, the shell's and the window
    /// manager's sockets, a PATH of the person's own, a preload). It gets
    /// the language, the home folder, the system's PATH and the plugin's
    /// id, nothing that leads to a socket of the session: `victi-shell msg`
    /// or `metator msg` started so finds no shell and no window manager.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_plugins_program_gets_none_of_the_sessions_sockets() {
        let home = std::env::temp_dir();
        let vars: Vec<(OsString, OsString)> = [
            ("PATH", "/home/user/.local/bin:/usr/bin"),
            ("HOME", home.to_str().unwrap()),
            ("LANG", "de_DE.UTF-8"),
            ("LC_TIME", "C"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("WAYLAND_DISPLAY", "limen-0"),
            ("WAYLAND_SOCKET", "5"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("VICTI_SHELL_SOCKET", "/run/user/1000/victi-shell-limen-0.sock"),
            ("METATOR_SOCKET", "/run/user/1000/metator-limen-0.sock"),
            ("PLEAMAR_SOCKETS", "/run/user/1000/scaena"),
            ("LD_PRELOAD", "/tmp/x.so"),
            ("DISPLAY", ":0"),
            ("VICTI_PLUGIN_ID", "someone.else"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
        let Ok(mut p) = plugin_process("org.example.p", &["printenv".to_owned()], vars.clone()) else {
            eprintln!("no printenv in the system's folders: skipped");
            return;
        };
        let out = p.stdout(Stdio::piped()).output().expect("printenv runs");
        let env = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut lines: Vec<&str> = env.lines().collect();
        lines.sort_unstable();
        let mut want = vec![
            format!("HOME={}", home.display()),
            "LANG=de_DE.UTF-8".to_owned(),
            "LC_TIME=C".to_owned(),
            format!("PATH={}", victi_config::run::SYSTEM_PATH),
            "VICTI_PLUGIN_ID=org.example.p".to_owned(),
        ];
        want.sort_unstable();
        assert_eq!(lines, want, "{env}");
        // Its working folder is the home folder, not metator's.
        let Ok(mut p) = plugin_process("p", &["pwd".to_owned()], vars.clone()) else {
            return;
        };
        let out = p.stdout(Stdio::piped()).output().expect("pwd runs");
        assert_eq!(
            std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()),
            home.canonicalize().unwrap()
        );
        // A path, a program not in the system's folders, a program that runs
        // any other: not started, whatever the plugin's approval said.
        for command in [
            &["/usr/bin/printenv"][..],
            &["../bin/printenv"][..],
            &["sh", "-c", "id"][..],
            &["env", "printenv"][..],
            &["no-such-program-anywhere"][..],
        ] {
            let command: Vec<String> = command.iter().map(|w| (*w).to_owned()).collect();
            assert!(plugin_process("p", &command, vars.clone()).is_err(), "{command:?}");
        }
    }
}
