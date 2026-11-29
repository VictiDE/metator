//! What each action does: the ones victi-config names (`[[bindings]]` of
//! `metator.toml`) and metator's own that victi-config has no name for
//! yet ([`Own`]), which the shell's socket runs by the same kind of name and
//! which have built-in chords (`policy.rs`, the settings seam).

use std::ffi::{OsStr, OsString};
use std::process::{Command as Process, Stdio};

use victi_config::Action;

use crate::layout::{Direction, Horizontal, Kind, Message};
use crate::model::{Command, Vertical};

/// How much of the usable width `grow-column` and `shrink-column` change a
/// column's width by.
pub const COLUMN_STEP: f64 = 0.1;

/// Every action metator runs.
#[derive(Debug, Clone, PartialEq)]
pub enum WmAction {
    /// One victi-config names.
    Config(Action),
    /// One of metator's own.
    Own(Own),
    /// A script's action or key binding (`crate::script`).
    Script(crate::script::Call),
}

impl From<Action> for WmAction {
    fn from(action: Action) -> WmAction {
        WmAction::Config(action)
    }
}

impl From<Own> for WmAction {
    fn from(action: Own) -> WmAction {
        WmAction::Own(action)
    }
}

/// metator's own actions, which victi-config cannot bind yet. Their names
/// (kebab-case, as `metator.toml` writes actions) are in [`OWN_ACTIONS`]
/// and [`parse`].
#[derive(Debug, Clone, PartialEq)]
pub enum Own {
    /// `next-layout`, `previous-layout`: the next layout of the cycle on
    /// the focused workspace.
    CycleLayout(bool),
    /// `set-layout NAME`.
    SetLayout(Kind),
    /// `swap-left`, `-right`, `-up`, `-down`: swap the focused window with
    /// its neighbour (columns: move the column, or the window in it).
    Swap(Direction),
    /// `increase-masters`, `decrease-masters`.
    MasterCount(i32),
    /// `rotate-layout`: the master area or the spiral's first split a
    /// quarter turn on.
    RotateLayout,
    /// `cycle-column-width`, `cycle-column-width-back`: the next or
    /// previous preset width for the focused column.
    CycleColumnWidth(bool),
    /// `toggle-tabbed-column`.
    ToggleTabbed,
    /// `centre-column`.
    CentreColumn,
    /// `move-column-to-workspace-up`, `-down`.
    MoveColumnToWorkspace(Vertical),
    /// `move-column-to-output-left`, `-right`.
    MoveColumnToOutput(Horizontal),
    /// `snap-left`, `-right`, `-up`, `-down`: the focused free window to a
    /// half, a quarter, maximized, or back.
    Snap(Direction),
    /// `toggle-always-on-top`.
    ToggleOnTop,
    /// `toggle-on-all-workspaces`.
    ToggleSticky,
    /// `move-workspace-to-output-left`, `-right`.
    MoveWorkspaceToOutput(Horizontal),
    /// `focus-workspace-previous`: back and forth.
    FocusWorkspacePrevious,
    /// `focus-workspace NAME`: a named workspace, wherever it is.
    FocusWorkspaceNamed(String),
    /// `move-to-scratchpad`.
    MoveToScratchpad,
    /// `toggle-scratchpad`.
    ToggleScratchpad,
}

pub fn dispatch(action: &WmAction) -> Dispatch {
    match action {
        WmAction::Config(action) => dispatch_config(action),
        WmAction::Own(Own::FocusWorkspaceNamed(name)) => Dispatch::Named(name.clone()),
        WmAction::Script(call) => Dispatch::Script(call.clone()),
        WmAction::Own(action) => Dispatch::Model(own_command(action)),
    }
}

fn own_command(action: &Own) -> Command {
    match action {
        Own::FocusWorkspaceNamed(_) => unreachable!("dispatched by name"),
        Own::CycleLayout(forward) => Command::CycleLayout(*forward),
        Own::SetLayout(kind) => Command::SetLayout(*kind),
        Own::Swap(direction) => Command::Layout(Message::Swap(*direction)),
        Own::MasterCount(by) => Command::Layout(Message::MasterCount(*by)),
        Own::RotateLayout => Command::Layout(Message::Rotate),
        Own::CycleColumnWidth(forward) => Command::Layout(Message::CyclePresetWidth(*forward)),
        Own::ToggleTabbed => Command::Layout(Message::ToggleTabbed),
        Own::CentreColumn => Command::Layout(Message::CentreColumn),
        Own::MoveColumnToWorkspace(direction) => Command::MoveColumnToWorkspace(*direction),
        Own::MoveColumnToOutput(side) => Command::MoveColumnToOutput(*side),
        Own::Snap(direction) => Command::Snap(*direction),
        Own::ToggleOnTop => Command::ToggleOnTop,
        Own::ToggleSticky => Command::ToggleSticky,
        Own::MoveWorkspaceToOutput(side) => Command::MoveWorkspaceToOutput(*side),
        Own::FocusWorkspacePrevious => Command::FocusWorkspacePrevious,
        Own::MoveToScratchpad => Command::MoveToScratchpad,
        Own::ToggleScratchpad => Command::ToggleScratchpad,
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
    /// Show the workspace with this name.
    Named(String),
    /// Run a script's action or binding.
    Script(crate::script::Call),
}

fn dispatch_config(action: &Action) -> Dispatch {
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
        Action::SwitcherNext => return Dispatch::Chrome(crate::chrome::settings::ChromeAction::SwitcherNext),
        Action::SwitcherPrevious => {
            return Dispatch::Chrome(crate::chrome::settings::ChromeAction::SwitcherPrevious);
        }
        Action::ToggleOverview => return Dispatch::Chrome(crate::chrome::settings::ChromeAction::ToggleOverview),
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
    ("switcher-next", Action::SwitcherNext),
    ("switcher-previous", Action::SwitcherPrevious),
    ("toggle-overview", Action::ToggleOverview),
];

/// metator's own actions without arguments, by name.
pub const OWN_ACTIONS: &[(&str, Own)] = &[
    ("next-layout", Own::CycleLayout(true)),
    ("previous-layout", Own::CycleLayout(false)),
    ("swap-left", Own::Swap(Direction::Left)),
    ("swap-right", Own::Swap(Direction::Right)),
    ("swap-up", Own::Swap(Direction::Up)),
    ("swap-down", Own::Swap(Direction::Down)),
    ("increase-masters", Own::MasterCount(1)),
    ("decrease-masters", Own::MasterCount(-1)),
    ("rotate-layout", Own::RotateLayout),
    ("cycle-column-width", Own::CycleColumnWidth(true)),
    ("cycle-column-width-back", Own::CycleColumnWidth(false)),
    ("toggle-tabbed-column", Own::ToggleTabbed),
    ("centre-column", Own::CentreColumn),
    ("move-column-to-workspace-up", Own::MoveColumnToWorkspace(Vertical::Up)),
    (
        "move-column-to-workspace-down",
        Own::MoveColumnToWorkspace(Vertical::Down),
    ),
    ("move-column-to-output-left", Own::MoveColumnToOutput(Horizontal::Left)),
    (
        "move-column-to-output-right",
        Own::MoveColumnToOutput(Horizontal::Right),
    ),
    ("snap-left", Own::Snap(Direction::Left)),
    ("snap-right", Own::Snap(Direction::Right)),
    ("snap-up", Own::Snap(Direction::Up)),
    ("snap-down", Own::Snap(Direction::Down)),
    ("toggle-always-on-top", Own::ToggleOnTop),
    ("toggle-on-all-workspaces", Own::ToggleSticky),
    (
        "move-workspace-to-output-left",
        Own::MoveWorkspaceToOutput(Horizontal::Left),
    ),
    (
        "move-workspace-to-output-right",
        Own::MoveWorkspaceToOutput(Horizontal::Right),
    ),
    ("focus-workspace-previous", Own::FocusWorkspacePrevious),
    ("move-to-scratchpad", Own::MoveToScratchpad),
    ("toggle-scratchpad", Own::ToggleScratchpad),
];

/// Every action name the IPC accepts: all the actions victi-config can bind
/// and metator's own.
pub fn names() -> Vec<&'static str> {
    let mut names: Vec<&str> = SIMPLE_ACTIONS.iter().map(|(n, _)| *n).collect();
    names.extend(["focus-workspace", "spawn"]);
    names.extend(OWN_ACTIONS.iter().map(|(n, _)| *n));
    names.push("set-layout");
    names
}

/// The name of one of metator's own actions (without its arguments).
pub fn own_name(action: &Own) -> Option<&'static str> {
    match action {
        Own::SetLayout(_) => return Some("set-layout"),
        Own::FocusWorkspaceNamed(_) => return Some("focus-workspace"),
        _ => {}
    }
    OWN_ACTIONS.iter().find(|(_, a)| a == action).map(|(n, _)| *n)
}

/// Parses an action name and its arguments, as the IPC gets them:
/// `spawn PROGRAM ARGS...`, `focus-workspace N` (from 1), `set-layout
/// NAME`, every other action without arguments.
pub fn parse(name: &str, args: &[String]) -> Result<WmAction, String> {
    if let Some((_, action)) = SIMPLE_ACTIONS.iter().find(|(n, _)| *n == name) {
        return if args.is_empty() {
            Ok(action.clone().into())
        } else {
            Err(format!("action \"{name}\" takes no arguments"))
        };
    }
    if let Some((_, action)) = OWN_ACTIONS.iter().find(|(n, _)| *n == name) {
        return if args.is_empty() {
            Ok(action.clone().into())
        } else {
            Err(format!("action \"{name}\" takes no arguments"))
        };
    }
    match name {
        "spawn" if !args.is_empty() && !args[0].is_empty() => Ok(Action::Spawn { command: args.to_vec() }.into()),
        "spawn" => Err("action \"spawn\" needs a program: spawn PROGRAM [ARGS...]".into()),
        "focus-workspace" => match args {
            [n] => match n.parse::<u32>() {
                Ok(workspace) if workspace >= 1 => Ok(Action::FocusWorkspace { workspace }.into()),
                Ok(_) => Err(format!("focus-workspace wants a number from 1, got \"{n}\"")),
                // Not a number: a named workspace.
                Err(_) if !n.is_empty() => Ok(Own::FocusWorkspaceNamed(n.clone()).into()),
                Err(_) => Err("focus-workspace wants a number from 1 or a workspace's name".into()),
            },
            _ => Err("action \"focus-workspace\" needs one number: focus-workspace N".into()),
        },
        "set-layout" => match args {
            [layout] => Kind::from_name(layout)
                .map(|k| Own::SetLayout(k).into())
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
/// ([`client_display_from_env`]); see [`spawn_with_env`].
pub fn spawn(command: &[String]) {
    spawn_on(command, client_display_from_env().as_deref());
}

/// Starts a program on `display`; see [`spawn_with_env`].
pub fn spawn_on(command: &[String], display: Option<&str>) {
    spawn_with_env(command, display, std::env::vars_os());
}

/// Starts a program detached from metator: no standard input, its own
/// process group, and a thread that reaps it when it exits. Its environment
/// is `vars` as [`child_env`] makes it: it is a client of the ordinary
/// socket, never of the window-manager one.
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

    #[test]
    fn without_a_client_display_a_program_gets_no_wayland_display() {
        let vars = [
            ("WAYLAND_DISPLAY".into(), "limen-0-wm".into()),
            ("HOME".into(), "/h".into()),
        ];
        assert_eq!(child_env(vars, None), [(OsString::from("HOME"), OsString::from("/h"))]);
    }
}
