//! The shell's socket: state, events and actions as line-delimited JSON.
//!
//! metator listens on `$XDG_RUNTIME_DIR/metator-<display>.sock` (see
//! [`socket_path`]). Each request is one line of text, each reply one line
//! of JSON; `subscribe` turns the connection into an event stream. The
//! protocol is described in `docs/ipc.md`.
//!
//! Threads: one accepts connections, one serves each connection. They never
//! touch the model: the main loop publishes a [`State`] after every update
//! ([`Server::publish`]), `state` answers from the last one, events go out
//! from `publish`, and actions are handed to the main loop through the
//! [`Inbox`](crate::inbox::Inbox), which applies them in the next update.

pub mod client;

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// The longest request line read; a longer one is answered with an error
/// and the connection is closed.
pub const MAX_LINE: usize = 64 * 1024;

/// How many event lines wait for a subscriber that does not read; past
/// that it is dropped (its connection closes), so it never holds memory
/// or the window manager.
pub const SUBSCRIBER_QUEUE: usize = 1024;

/// How long a write to a client may block before the client is dropped.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

use serde_json::{Value, json};

use crate::bindings::actions;
use crate::inbox::{Inbound, InboxSender};
use crate::state_out::{State, VERSION};

/// The socket a metator on `display` listens on: `METATOR_SOCKET` if set,
/// else `$XDG_RUNTIME_DIR/metator-<display>.sock`. `display` is the
/// client display (`WAYLAND_DISPLAY` of the shell, `limen-0`); metator's own
/// `WAYLAND_DISPLAY` is the window-manager socket, `limen-0-wm`, and the
/// `-wm` is dropped so both sides arrive at the same name.
pub fn socket_path(display: Option<&str>) -> Option<PathBuf> {
    socket_path_from(
        std::env::var_os("METATOR_SOCKET").as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
        display,
    )
}

/// [`socket_path`] with the environment given.
pub fn socket_path_from(
    explicit: Option<&std::ffi::OsStr>,
    runtime: Option<&std::ffi::OsStr>,
    display: Option<&str>,
) -> Option<PathBuf> {
    if let Some(path) = explicit.filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let runtime = runtime.filter(|d| !d.is_empty())?;
    let display = display.unwrap_or("wayland-0");
    let name = Path::new(display).file_name()?.to_str()?;
    let name = name.strip_suffix("-wm").unwrap_or(name);
    Some(PathBuf::from(runtime).join(format!("metator-{name}.sock")))
}

/// A request line.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    State,
    Version,
    Subscribe,
    Action(victi_config::Action),
    /// An action on a named output (`focus-workspace N OUTPUT`,
    /// `focus-output NAME`) or window (`focus-window ID`, `close-window ID`,
    /// `minimize-window ID`).
    OnOutput(crate::inbox::OutputRequest),
    /// `overview [--app ID]... [--output NAME] [--name TEXT]`: answered by
    /// the main loop (whether it opened, for how many windows).
    Overview(crate::inbox::OverviewRequest),
    /// `script list|reload|disable NAME|enable NAME|eval CODE`, or an
    /// action whose name only a script may know; answered by the main
    /// loop.
    Script(crate::inbox::ScriptRequest),
    /// `plugin-keys [CHORD PLUGIN ACTION]...`: the enabled plugins'
    /// shortcuts (the shell's, which has checked them against every other
    /// binding); a chord the configuration or a script uses stays theirs.
    PluginKeys(Vec<(victi_config::Chord, String, String)>),
    /// `plugin-remaps [PLUGIN APP LAYER[@ACTION] FROM>TO,…]…`: the enabled
    /// plugins' approved key remap tables, from the shell
    /// (`crate::remaps`); none: there are none.
    PluginRemaps(Vec<victi_config::plugin::remap::Table>),
    /// `plugin-mode PLUGIN TIMEOUT_MS end|swallow [KEY ACTION]...` and
    /// `plugin-mode-end PLUGIN|*`: a plugin's keyboard mode, from the shell
    /// (`chrome::keymode`); answered by the main loop.
    PluginMode(crate::chrome::keymode::Request),
    /// `corner trigger OUTPUT CORNER`: runs that hot corner now, as if the
    /// pointer had rested there (for tests); answered by the main loop.
    Corner(String, victi_config::Corner),
    /// `corners`: the hot corners as the state has them.
    Corners,
    /// `set-struts NAME OUTPUT LEFT TOP RIGHT BOTTOM` (`*` for every
    /// output), or `action set-struts TOP RIGHT BOTTOM LEFT [OUTPUT]`
    /// (victi-hypr's, CSS order, named after the asking process): room kept
    /// free, held by the process that asked.
    SetStruts {
        name: Option<String>,
        output: Option<String>,
        sides: [u32; 4],
    },
    /// `clear-struts NAME`.
    ClearStruts(String),
    /// `gpu-memory [table|json]`: what the scenes (frames, the overview…)
    /// hold on the card, item by item (scaena's report).
    GpuMemory {
        table: bool,
    },
    /// `memory [trim]`: with `trim`, what the scenes can give back is given
    /// back (scaena's caches, malloc's free pages); answered with the GPU
    /// memory's totals after.
    Memory {
        trim: bool,
    },
    /// `set-palette NAME=#rrggbb|NAME=default...` or `set-palette reset`:
    /// the window frames' colours over victi.toml's `[theme.palette]`.
    SetPalette {
        reset: bool,
        colors: Vec<(String, Option<victi_config::Color>)>,
    },
    /// `window-effect [--window ID] KEY VALUE`: an effect over one window
    /// (the focused one without `--window`), over what `[effects]` and the
    /// rules say; kept across restarts (`crate::effects::set_override`).
    WindowEffect {
        window: Option<String>,
        key: String,
        value: String,
    },
}

/// What `window-effect` takes.
const WINDOW_EFFECT_USAGE: &str = "window-effect [--window ID] KEY VALUE|default, or window-effect [--window ID] reset (KEY: inactive-opacity, blur, corner, shadow, dim, tint, saturation, brightness, shader)";

/// What `set-struts` takes.
const STRUTS_USAGE: &str = "set-struts NAME OUTPUT|* LEFT TOP RIGHT BOTTOM, or action set-struts TOP RIGHT BOTTOM LEFT [OUTPUT] (logical pixels, 0 to 2048)";

/// A side of `set-struts`.
fn strut(v: &str) -> Result<u32, String> {
    match v.parse::<u32>() {
        Ok(n) if n <= victi_config::MAX_STRUT => Ok(n),
        _ => Err(format!(
            "a strut is 0 to {}, got \"{v}\": {STRUTS_USAGE}",
            victi_config::MAX_STRUT
        )),
    }
}

/// What `set-palette` takes.
fn palette_usage() -> String {
    format!(
        "set-palette reset | set-palette NAME=#rrggbb|NAME=default... (NAME: {})",
        victi_config::Palette::NAMES.join(", ")
    )
}

/// What a socket request may name as a workspace: its place (or number,
/// with fixed workspaces), its name, or its id (`id:K`, `outputs[].workspaces[].id`).
#[derive(Debug, Clone, PartialEq)]
pub enum WorkspaceTarget {
    Index(usize),
    Name(String),
    Id(u64),
}

impl WorkspaceTarget {
    fn parse(word: &str) -> Result<WorkspaceTarget, String> {
        if let Some(id) = word.strip_prefix("id:") {
            return id
                .parse()
                .map(WorkspaceTarget::Id)
                .map_err(|_| format!("a workspace id is a number: id:K, got \"{word}\""));
        }
        match word.parse::<usize>() {
            Ok(n) if n >= 1 => Ok(WorkspaceTarget::Index(n)),
            Ok(_) => Err("workspaces count from 1".into()),
            Err(_) if word.is_empty() => Err("an empty workspace name".into()),
            Err(_) => Ok(WorkspaceTarget::Name(word.to_owned())),
        }
    }
}

/// `move-window-to-workspace WORKSPACE --window ID [--follow[=true|false]]`:
/// a window by id; `None` when no `--window` is given (the focused window's
/// action, victi-config's).
fn parse_move_window(args: &[String]) -> Result<Option<crate::inbox::OutputRequest>, String> {
    const USAGE: &str = "move-window-to-workspace N|NAME|id:K --window ID [--follow[=true|false]|--no-follow]";
    let mut window = None;
    let mut follow = false;
    let mut target = None;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if let Some(id) = word.strip_prefix("--window=") {
            window = Some(id.to_owned());
        } else if word == "--window" {
            window = Some(words.next().ok_or(USAGE)?.clone());
        } else if word == "--follow" {
            follow = true;
        } else if word == "--no-follow" {
            follow = false;
        } else if let Some(v) = word.strip_prefix("--follow=") {
            follow = match v {
                "true" => true,
                "false" => false,
                _ => return Err(format!("--follow is true or false, got \"{v}\"")),
            };
        } else if word.starts_with("--") {
            return Err(format!("unknown option \"{word}\": {USAGE}"));
        } else if target.is_none() {
            target = Some(WorkspaceTarget::parse(word)?);
        } else {
            return Err(USAGE.into());
        }
    }
    let Some(window) = window else {
        return Ok(None);
    };
    let target = target.ok_or(USAGE)?;
    Ok(Some(crate::inbox::OutputRequest::MoveWindow {
        window,
        workspace: target,
        follow,
    }))
}

/// What `script` takes.
const SCRIPT_USAGE: &str = "script list | script reload | script disable NAME | script enable NAME | script eval CODE";

/// Splits a line into words: spaces separate, double quotes group (with
/// `\"` and `\\` inside).
pub fn split_words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            '\\' if quoted => match chars.next() {
                Some(c) => word.push(c),
                None => return Err("a backslash ends the line".into()),
            },
            c if c.is_whitespace() && !quoted => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if quoted {
        return Err("unterminated quote".into());
    }
    if in_word {
        words.push(word);
    }
    Ok(words)
}

/// Parses one request line.
pub fn parse(line: &str) -> Result<Request, String> {
    let words = split_words(line)?;
    let Some((first, rest)) = words.split_first() else {
        return Err("empty request".into());
    };
    let no_args = |request: Request| {
        if rest.is_empty() {
            Ok(request)
        } else {
            Err(format!("\"{first}\" takes no arguments"))
        }
    };
    match first.as_str() {
        "state" => no_args(Request::State),
        "version" => no_args(Request::Version),
        "subscribe" => no_args(Request::Subscribe),
        "action" => {
            let Some((name, args)) = rest.split_first() else {
                return Err(format!(
                    "\"action\" needs an action name: {}",
                    actions::names().join(", ")
                ));
            };
            use crate::inbox::OutputRequest;
            match (name.as_str(), args) {
                ("focus-workspace", [n, output]) => {
                    return match n.parse::<usize>() {
                        Ok(workspace) if workspace >= 1 => Ok(Request::OnOutput(OutputRequest::FocusWorkspace {
                            workspace,
                            output: output.clone(),
                        })),
                        _ => Err(format!("focus-workspace wants a number from 1, got \"{n}\"")),
                    };
                }
                ("focus-output", [output]) => return Ok(Request::OnOutput(OutputRequest::Focus(output.clone()))),
                ("focus-output", _) => {
                    return Err("action \"focus-output\" needs an output name: focus-output NAME".into());
                }
                ("focus-window", [id]) => return Ok(Request::OnOutput(OutputRequest::FocusWindow(id.clone()))),
                ("focus-window", _) => {
                    return Err("action \"focus-window\" needs a window's id: focus-window ID".into());
                }
                ("close-window", [id]) => return Ok(Request::OnOutput(OutputRequest::CloseWindow(id.clone()))),
                ("minimize-window", [id]) => {
                    return Ok(Request::OnOutput(OutputRequest::MinimizeWindow(id.clone())));
                }
                ("minimize-window", _) => {
                    return Err("action \"minimize-window\" needs a window's id: minimize-window ID".into());
                }
                ("overview", args) => return parse_overview(args).map(Request::Overview),
                // victi-hypr's form: CSS order, the asking process's name.
                ("set-struts", [t, r, b, l, output @ ..]) if output.len() <= 1 => {
                    return Ok(Request::SetStruts {
                        name: None,
                        output: output.first().filter(|o| *o != "*").cloned(),
                        sides: [strut(l)?, strut(t)?, strut(r)?, strut(b)?],
                    });
                }
                ("set-struts", _) => return Err(format!("usage: {STRUTS_USAGE}")),
                ("move-window-to-workspace", args) => {
                    if let Some(request) = parse_move_window(args)? {
                        return Ok(Request::OnOutput(request));
                    }
                }
                _ => {}
            }
            // victi-config's actions; else perhaps a script's action or a
            // scripted layout, which the main loop knows.
            use crate::bindings::Bound;
            use crate::inbox::ScriptRequest;
            use crate::script::Call;
            match crate::script::parse_action(name, args)? {
                Bound::Action(action) => Ok(Request::Action(action)),
                Bound::Script(Call::SetLayout { name }) => Ok(Request::Script(ScriptRequest::SetLayout(name))),
                Bound::Script(Call::Action { name, args }) => Ok(Request::Script(ScriptRequest::Action { name, args })),
                Bound::Script(Call::Binding { .. }) | Bound::Plugin { .. } => Err(format!("unknown action \"{name}\"")),
            }
        }
        "corners" => no_args(Request::Corners),
        "set-struts" => match rest {
            [name, output, l, t, r, b] => Ok(Request::SetStruts {
                name: Some(name.clone()),
                output: (output != "*").then(|| output.clone()),
                sides: [strut(l)?, strut(t)?, strut(r)?, strut(b)?],
            }),
            _ => Err(format!("usage: {STRUTS_USAGE}")),
        },
        "window-effect" => {
            let (window, rest) = match rest {
                [flag, id, rest @ ..] if flag == "--window" => (Some(id.clone()), rest),
                rest => (None, rest),
            };
            let (key, value) = match rest {
                [key] if key == "reset" => (key.clone(), String::new()),
                [key, value] => (key.clone(), value.clone()),
                _ => return Err(format!("usage: {WINDOW_EFFECT_USAGE}")),
            };
            crate::effects::set_override(&mut crate::effects::EffectRule::default(), &key, &value)?;
            Ok(Request::WindowEffect { window, key, value })
        }
        "clear-struts" => match rest {
            [name] => Ok(Request::ClearStruts(name.clone())),
            _ => Err("usage: clear-struts NAME".into()),
        },
        "gpu-memory" => match rest {
            [] => Ok(Request::GpuMemory { table: false }),
            [w] if w == "json" => Ok(Request::GpuMemory { table: false }),
            [w] if w == "table" => Ok(Request::GpuMemory { table: true }),
            _ => Err("usage: gpu-memory [table|json]".into()),
        },
        "memory" => match rest {
            [] => Ok(Request::Memory { trim: false }),
            [w] if w == "trim" => Ok(Request::Memory { trim: true }),
            _ => Err("usage: memory [trim]".into()),
        },
        "set-palette" => match rest {
            [word] if word == "reset" => Ok(Request::SetPalette {
                reset: true,
                colors: Vec::new(),
            }),
            [] => Err(format!("usage: {}", palette_usage())),
            words => {
                let mut colors = Vec::new();
                for word in words {
                    let Some((name, value)) = word.split_once('=') else {
                        return Err(format!("usage: {}", palette_usage()));
                    };
                    if !victi_config::Palette::NAMES.contains(&name) {
                        return Err(format!("unknown colour \"{name}\": {}", palette_usage()));
                    }
                    let color = match value {
                        "default" => None,
                        v => Some(v.parse::<victi_config::Color>()?),
                    };
                    colors.push((name.to_owned(), color));
                }
                Ok(Request::SetPalette { reset: false, colors })
            }
        },
        "corner" => match rest {
            [cmd, output, corner] if cmd == "trigger" => {
                let corner = match corner.as_str() {
                    "top-left" => victi_config::Corner::TopLeft,
                    "top-right" => victi_config::Corner::TopRight,
                    "bottom-left" => victi_config::Corner::BottomLeft,
                    "bottom-right" => victi_config::Corner::BottomRight,
                    other => {
                        return Err(format!(
                            "unknown corner \"{other}\" (top-left, top-right, bottom-left, bottom-right)"
                        ));
                    }
                };
                Ok(Request::Corner(output.clone(), corner))
            }
            _ => Err("usage: corner trigger OUTPUT top-left|top-right|bottom-left|bottom-right".into()),
        },
        // The enabled plugins' shortcuts, from the shell, as triples:
        // `plugin-keys CHORD PLUGIN ACTION ...` (none: there are none).
        "plugin-keys" => {
            if rest.len() % 3 != 0 || rest.len() > 3 * 256 {
                return Err("usage: plugin-keys [CHORD PLUGIN ACTION]...".into());
            }
            let mut keys = Vec::new();
            for t in rest.chunks(3) {
                let chord: victi_config::Chord = t[0].parse()?;
                keys.push((chord, t[1].clone(), t[2].clone()));
            }
            Ok(Request::PluginKeys(keys))
        }
        "plugin-remaps" => victi_config::plugin::remap::parse_wire(rest).map(Request::PluginRemaps),
        "plugin-mode" => crate::chrome::keymode::Spec::parse(rest)
            .map(|s| Request::PluginMode(crate::chrome::keymode::Request::Enter(s))),
        "plugin-mode-end" => match rest {
            [plugin] => Ok(Request::PluginMode(crate::chrome::keymode::Request::End(
                plugin.clone(),
            ))),
            _ => Err("usage: plugin-mode-end PLUGIN|*".into()),
        },
        "script" => {
            use crate::inbox::ScriptRequest;
            let request = match rest {
                [cmd] if cmd == "list" => ScriptRequest::List,
                [cmd] if cmd == "reload" => ScriptRequest::Reload,
                [cmd, name] if cmd == "disable" => ScriptRequest::Disable(name.clone()),
                [cmd, name] if cmd == "enable" => ScriptRequest::Enable(name.clone()),
                [cmd, code @ ..] if cmd == "eval" && !code.is_empty() => ScriptRequest::Eval(code.join(" ")),
                _ => return Err(format!("usage: {SCRIPT_USAGE}")),
            };
            Ok(Request::Script(request))
        }
        other => Err(format!(
            "unknown request \"{other}\" (expected state, subscribe, version, action NAME [ARGS...], script ..., corners, corner trigger ..., set-struts ..., clear-struts NAME or set-palette ...)"
        )),
    }
}

/// What `action overview` takes.
const OVERVIEW_USAGE: &str = "overview [--app APP_ID]... [--output NAME] [--name TEXT]";

/// The words after `action overview`: `--app ID` (again for more programs),
/// `--output NAME`, `--name TEXT`, each also as `--option=VALUE`.
fn parse_overview(args: &[String]) -> Result<crate::inbox::OverviewRequest, String> {
    let mut request = crate::inbox::OverviewRequest::default();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let (option, inline) = match word.split_once('=') {
            Some((o, v)) if o.starts_with("--") => (o, Some(v.to_owned())),
            _ => (word.as_str(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| words.next().cloned())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("{option} needs a value: {OVERVIEW_USAGE}"))
        };
        match option {
            "--app" => request.apps.push(value()?),
            "--output" if request.output.is_none() => request.output = Some(value()?),
            "--name" if request.name.is_none() => request.name = Some(value()?),
            "--output" | "--name" => return Err(format!("{option} given twice: {OVERVIEW_USAGE}")),
            other => return Err(format!("unknown word \"{other}\": {OVERVIEW_USAGE}")),
        }
    }
    Ok(request)
}

/// The events that tell subscribers what changed between two states.
pub fn events(old: Option<&State>, new: &State) -> Vec<Value> {
    let mut out = Vec::new();
    if old.is_none_or(|o| o.outputs != new.outputs) {
        out.push(json!({ "event": "workspaces", "outputs": new.outputs }));
    }
    if old.is_none_or(|o| o.focus != new.focus) {
        out.push(json!({ "event": "focus", "focus": new.focus }));
    }
    if old.is_none_or(|o| o.mode != new.mode || o.layout != new.layout) {
        out.push(json!({ "event": "mode", "mode": new.mode, "layout": new.layout }));
    }
    if old.is_none_or(|o| o.attention != new.attention) {
        out.push(json!({ "event": "attention", "attention": new.attention }));
    }
    if old.is_none_or(|o| o.windows != new.windows) {
        out.push(json!({ "event": "windows", "windows": new.windows }));
    }
    // The active layout and the lock keys (the shell's on-screen display
    // shows them as they change).
    if new.keyboard.is_some() && old.is_none_or(|o| o.keyboard != new.keyboard) {
        out.push(json!({ "event": "keyboard", "keyboard": new.keyboard }));
    }
    // A lid closed or opened, tablet mode on or off.
    if old.is_some_and(|o| o.switches != new.switches) {
        out.push(json!({ "event": "switches", "switches": new.switches }));
    }
    // The shell's dock hides while the switcher, the overview or the
    // window menu is open.
    if old.is_none_or(|o| o.overlays != new.overlays) {
        out.push(json!({ "event": "overlays", "overlays": new.overlays }));
    }
    // The screen or a window began or stopped being captured (the shell's
    // privacy indicator).
    if old.is_some_and(|o| o.capture != new.capture) {
        out.push(json!({ "event": "capture", "capture": new.capture }));
    }
    out
}

struct Inner {
    state: State,
    /// Each subscriber, and whether it is a plugin's program (told the
    /// state without secret titles, [`State::without_secret_titles`]).
    subscribers: Vec<(SyncSender<String>, bool)>,
}

/// Queues a line for a subscriber; false (drop it) when it is gone or has
/// fallen too far behind.
fn offer(tx: &SyncSender<String>, line: &str) -> bool {
    match tx.try_send(line.to_owned()) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) => {
            tracing::info!("ipc: a subscriber does not keep up; dropping it");
            false
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}

struct Shared {
    inner: Mutex<Inner>,
    inbox: InboxSender,
}

/// The listening socket and its threads.
pub struct Server {
    path: PathBuf,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

impl Server {
    /// Listens on `path`. A socket file left behind by a metator that is
    /// gone is replaced; one that still answers is not.
    pub fn start(path: &Path, inbox: InboxSender, state: State) -> io::Result<Server> {
        if path.exists() {
            if crate::sockpath::connect(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("{} is in use by another metator", path.display()),
                ));
            }
            std::fs::remove_file(path)?;
        }
        // However long the runtime directory (`sockpath`).
        let listener = crate::sockpath::bind(path)?;
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                state,
                subscribers: Vec::new(),
            }),
            inbox,
        });
        let stop = Arc::new(AtomicBool::new(false));
        let accept = {
            let (shared, stop) = (shared.clone(), stop.clone());
            thread::Builder::new().name("metator-ipc".into()).spawn(move || {
                for stream in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = stream else {
                        continue;
                    };
                    let shared = shared.clone();
                    let spawned = thread::Builder::new()
                        .name("metator-ipc-client".into())
                        .spawn(move || serve(stream, &shared));
                    if let Err(e) = spawned {
                        tracing::warn!("ipc: cannot start a thread for a client: {e}");
                    }
                }
            })?
        };
        tracing::info!("ipc: listening on {}", path.display());
        Ok(Server {
            path: path.to_path_buf(),
            shared,
            stop,
            accept: Some(accept),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A bell rang, for a window (its identifier) or for none: every
    /// subscriber hears it at once.
    pub fn bell(&self, window: Option<String>) {
        let line = json!({ "event": "bell", "window": window }).to_string();
        let mut inner = self.shared.inner.lock().expect("ipc state lock");
        inner.subscribers.retain(|(tx, _)| offer(tx, &line));
    }

    /// A plugin's shortcut was pressed: its action's name, to every
    /// subscriber at once (the shell hands it to the plugin).
    pub fn plugin_key(&self, plugin: &str, action: &str) {
        let line = json!({ "event": "plugin-key", "plugin": plugin, "action": action }).to_string();
        let mut inner = self.shared.inner.lock().expect("ipc state lock");
        // For the shell, which hands it to that plugin: never told another
        // plugin's program.
        inner.subscribers.retain(|(tx, plugin)| *plugin || offer(tx, &line));
    }

    /// An event for the shell (a plugin's keyboard mode): to every
    /// subscriber at once.
    pub fn plugin_event(&self, event: Value) {
        let line = event.to_string();
        let mut inner = self.shared.inner.lock().expect("ipc state lock");
        inner.subscribers.retain(|(tx, plugin)| *plugin || offer(tx, &line));
    }

    /// What the scripts said (errors, prints, a script disabled): every
    /// subscriber hears it as a `script` event.
    pub fn script_event(&self, event: Value) {
        let line = event.to_string();
        let mut inner = self.shared.inner.lock().expect("ipc state lock");
        // What the person's scripts print may hold any title: never told a
        // plugin's program.
        inner
            .subscribers
            .retain(|(tx, plugin)| *plugin || tx.send(line.clone()).is_ok());
    }

    /// The state after an update: kept for `state`, and what changed goes
    /// to every subscriber.
    pub fn publish(&self, state: State) {
        let mut inner = self.shared.inner.lock().expect("ipc state lock");
        if inner.state == state {
            return;
        }
        let lines: Vec<String> = events(Some(&inner.state), &state)
            .into_iter()
            .map(|e| e.to_string())
            .collect();
        // A plugin's program is told the same changes without secret
        // titles (worked out only when one listens).
        let blanked: Vec<String> = if inner.subscribers.iter().any(|(_, plugin)| *plugin) {
            events(
                Some(&inner.state.without_secret_titles()),
                &state.without_secret_titles(),
            )
            .into_iter()
            .map(|e| e.to_string())
            .collect()
        } else {
            Vec::new()
        };
        inner.state = state;
        inner.subscribers.retain(|(tx, plugin)| {
            let lines = if *plugin { &blanked } else { &lines };
            lines.iter().all(|line| offer(tx, line))
        });
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept thread so it sees the flag and drops the
        // listener. It is not joined: if the socket file was removed from
        // under us, nothing can wake it, and it must not hold up the exit.
        if crate::sockpath::connect(&self.path).is_ok()
            && let Some(accept) = self.accept.take()
        {
            let _ = accept.join();
        }
        let _ = std::fs::remove_file(&self.path);
        if let Ok(mut inner) = self.shared.inner.lock() {
            inner.subscribers.clear();
        }
    }
}

fn reply(stream: &mut UnixStream, value: &Value) -> io::Result<()> {
    let mut line = value.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes())
}

/// Reads one request line of at most [`MAX_LINE`] bytes: `Ok(None)` at
/// the end, an error for a longer line or one that is not UTF-8.
fn read_line(reader: &mut impl BufRead) -> io::Result<Option<Result<String, String>>> {
    let mut buf = Vec::new();
    let n = reader.by_ref().take(MAX_LINE as u64 + 1).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if buf.len() > MAX_LINE {
        return Ok(Some(Err(format!("request longer than {MAX_LINE} bytes"))));
    }
    Ok(Some(
        String::from_utf8(buf).map_err(|_| "request is not UTF-8".to_owned()),
    ))
}

/// Numbers the connections (struts are held by the one that asked).
static NEXT_CONNECTION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Serves one connection until it closes; then what it held (struts held
/// by the connection) goes.
fn serve(stream: UnixStream, shared: &Shared) {
    let connection = NEXT_CONNECTION.fetch_add(1, Ordering::SeqCst);
    let owner = owner_of(&stream, connection);
    if let crate::clients::Owner::Process(pid) = owner {
        match held_of(pid) {
            Some(Held::Plugin(plugin)) => return serve_plugin(stream, shared, &plugin),
            Some(Held::LookPart) => return serve_look_part(stream, shared),
            None => {}
        }
    }
    let mut held = false;
    serve_connection(stream, shared, owner, &mut held);
    if held && let crate::clients::Owner::Connection(_) = owner {
        shared.inbox.send(Inbound::OwnerGone(owner));
    }
}

/// Who holds what a connection asks for: its process (from the socket's
/// credentials) while it can be watched, else the connection.
fn owner_of(stream: &UnixStream, connection: u64) -> crate::clients::Owner {
    use crate::clients::Owner;
    let pid = rustix::net::sockopt::socket_peercred(stream)
        .ok()
        .map(|c| c.pid.as_raw_nonzero().get())
        .filter(|pid| *pid != std::process::id() as i32);
    match pid {
        Some(pid) => Owner::Process(pid),
        None => Owner::Connection(connection),
    }
}

/// [`held_of`]'s plugin, if it is one.
#[cfg(test)]
fn plugin_of(pid: i32) -> Option<String> {
    match held_of(pid) {
        Some(Held::Plugin(p)) => Some(p),
        _ => None,
    }
}

/// Whom a connection's process is held to.
#[derive(Debug, PartialEq, Eq)]
enum Held {
    /// A plugin's program: which one, or `""` for one unsaid.
    Plugin(String),
    /// A program a look's part ran, below the box scaena runs it in
    /// (`victi_config::run::BoxKind::Look`): held to what a part's `run`
    /// may name of `metator msg` ([`look_part_may`]).
    LookPart,
}

/// Whom `pid` is held to. A plugin's program: by its `VICTI_PLUGIN_ID`
/// (`victi_config::run::PLUGIN_VAR`), which the programs a plugin starts
/// carry (metator's `spawn` for a plugin's script, the shell's plugin
/// host), or that of a process it descends from (a program that cleared
/// its environment still descends from the plugin's), or the box every
/// such program runs in (`victi_config::run::boxed`, whose anchor's name
/// nothing inside can change; a program that forks away and leaves its
/// session stays below it). `Held::Plugin("")`: a plugin's, which one
/// unsaid (a box of metator's own, its environment metator's).
///
/// An ancestry that cannot be read to its end (a process gone while it was
/// read, twice; a chain deeper than any process tree) is held to what a
/// plugin may ask: a plugin's program could otherwise hide behind one.
/// A look's part's program: below a look's box (`victi:look`), which
/// scaena runs a part's programs in.
fn held_of(pid: i32) -> Option<Held> {
    ancestry_held(pid)
        .or_else(|| ancestry_held(pid))
        .unwrap_or(Some(Held::Plugin(String::new())))
}

/// [`held_of`] once: `None` if the ancestry could not be read.
fn ancestry_held(pid: i32) -> Option<Option<Held>> {
    // The process and those it descends from, up to metator or init.
    let me = std::process::id() as i32;
    let mut at = pid;
    let (mut plugin_box, mut look_box) = (false, false);
    for _ in 0..256 {
        if at <= 1 || at == me {
            return Some(if plugin_box {
                Some(Held::Plugin(String::new()))
            } else {
                look_box.then_some(Held::LookPart)
            });
        }
        if let Some(p) = std::fs::read(format!("/proc/{at}/environ"))
            .ok()
            .and_then(|e| plugin_in(&e))
        {
            return Some(Some(Held::Plugin(p)));
        }
        #[cfg(target_os = "linux")]
        {
            plugin_box |= victi_config::run::is_plugin_box(at as u32);
            look_box |= victi_config::run::is_look_box(at as u32);
        }
        let stat = std::fs::read_to_string(format!("/proc/{at}/stat")).ok()?;
        at = stat[stat.rfind(')')? + 1..].split_whitespace().nth(1)?.parse().ok()?;
    }
    None
}

/// What a look's part's program may ask: the version, and an action of
/// the view's (`victi_config::look::manifest::METATOR_ACTIONS`, the only
/// `metator msg` a part's `run` may name).
pub fn look_part_may(request: &Request) -> bool {
    match request {
        Request::Version => true,
        Request::Action(a) => victi_config::look::manifest::METATOR_ACTIONS.contains(&actions::name(a)),
        _ => false,
    }
}

/// Serves a look's part's program ([`look_part_may`]).
fn serve_look_part(stream: UnixStream, shared: &Shared) {
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    loop {
        let line = match read_line(&mut reader) {
            Ok(Some(Ok(line))) => line,
            Ok(Some(Err(error))) => {
                let _ = reply(&mut out, &json!({ "ok": false, "error": error }));
                return;
            }
            Ok(None) | Err(_) => return,
        };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match parse(&line) {
            Ok(r) if !look_part_may(&r) => {
                let what: Vec<&str> = line.split_whitespace().take(2).collect();
                tracing::info!("ipc: {} from a look's part's program: refused", what.join(" "));
                json!({ "ok": false, "error": "refused: a look's part's program may move the view, nothing more" })
            }
            Ok(Request::Action(action)) => {
                if shared.inbox.send(Inbound::Action(action)) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::Version) => json!({ "ok": true, "version": VERSION, "metator": env!("CARGO_PKG_VERSION") }),
            Ok(_) => json!({ "ok": false, "error": "refused" }),
            Err(error) => json!({ "ok": false, "error": error }),
        };
        if reply(&mut out, &answer).is_err() {
            return;
        }
    }
}

/// The plugin's id in an environment block (`NAME=VALUE\0…`).
fn plugin_in(env: &[u8]) -> Option<String> {
    let key = format!("{}=", victi_config::run::PLUGIN_VAR);
    env.split(|b| *b == 0)
        .find_map(|v| v.strip_prefix(key.as_bytes()))
        .map(|v| String::from_utf8_lossy(v).into_owned())
}

/// What a plugin's program may ask (a plugin runs `metator msg …` only
/// with an entry of its approved `run`): the state and its changes without
/// a secret window's title, the version, and an action of
/// `victi_config::look::manifest::METATOR_ACTIONS` (what moves the view or
/// the focus, as its approval says); nothing that starts a program, closes
/// a window, reserves space, runs script code or changes the colours.
pub fn plugin_may(request: &Request) -> bool {
    match request {
        Request::State | Request::Version | Request::Subscribe => true,
        Request::Action(a) => victi_config::look::manifest::METATOR_ACTIONS.contains(&actions::name(a)),
        _ => false,
    }
}

/// Serves a plugin's program ([`plugin_may`]).
fn serve_plugin(stream: UnixStream, shared: &Shared, plugin: &str) {
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    loop {
        let line = match read_line(&mut reader) {
            Ok(Some(Ok(line))) => line,
            Ok(Some(Err(error))) => {
                let _ = reply(&mut out, &json!({ "ok": false, "error": error }));
                return;
            }
            Ok(None) | Err(_) => return,
        };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match parse(&line) {
            Ok(r) if !plugin_may(&r) => {
                let what: Vec<&str> = line.split_whitespace().take(2).collect();
                let whose = if plugin.is_empty() {
                    "a plugin's program".to_owned()
                } else {
                    format!("plugin {plugin}'s program")
                };
                tracing::info!("ipc: {} from {whose}: refused", what.join(" "));
                json!({ "ok": false, "error": format!("refused: {whose} may read the state and move the view, nothing more") })
            }
            Ok(Request::State) => {
                let inner = shared.inner.lock().expect("ipc state lock");
                json!({ "ok": true, "state": inner.state.without_secret_titles() })
            }
            Ok(Request::Version) => json!({ "ok": true, "version": VERSION, "metator": env!("CARGO_PKG_VERSION") }),
            Ok(Request::Subscribe) => {
                subscribe(out, shared, true);
                return;
            }
            Ok(Request::Action(action)) => {
                if shared.inbox.send(Inbound::Action(action)) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(_) => json!({ "ok": false, "error": "refused" }),
            Err(error) => json!({ "ok": false, "error": error }),
        };
        if reply(&mut out, &answer).is_err() {
            return;
        }
    }
}

/// The processes already watched for their end.
static WATCHED: Mutex<Vec<i32>> = Mutex::new(Vec::new());

/// Tells the main loop when process `pid` ends (`Inbound::OwnerGone`), from
/// a thread that sleeps on its pidfd until then (nothing wakes before). A
/// process watched already is not watched twice; one that cannot be (no
/// pidfd) holds its struts until `clear-struts` or metator's end.
fn watch_process(pid: i32, inbox: InboxSender) {
    {
        let mut watched = WATCHED.lock().expect("watched lock");
        if watched.contains(&pid) {
            return;
        }
        watched.push(pid);
    }
    let Some(raw) = rustix::process::Pid::from_raw(pid) else {
        return;
    };
    let fd = match rustix::process::pidfd_open(raw, rustix::process::PidfdFlags::empty()) {
        Ok(fd) => fd,
        Err(e) => {
            tracing::warn!("ipc: cannot watch process {pid} for its end ({e}): its struts stay until cleared");
            return;
        }
    };
    let spawned = thread::Builder::new().name("metator-owner".into()).spawn(move || {
        let mut fds = [rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN)];
        while rustix::event::poll(&mut fds, None).is_err() {}
        WATCHED.lock().expect("watched lock").retain(|p| *p != pid);
        inbox.send(Inbound::OwnerGone(crate::clients::Owner::Process(pid)));
    });
    if let Err(e) = spawned {
        tracing::warn!("ipc: cannot watch process {pid}: {e}");
    }
}

fn serve_connection(stream: UnixStream, shared: &Shared, owner: crate::clients::Owner, held: &mut bool) {
    // A client that does not read its answers is dropped, not waited for.
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    loop {
        let line = match read_line(&mut reader) {
            Ok(Some(Ok(line))) => line,
            Ok(Some(Err(error))) => {
                // Past this, the rest of the stream cannot be framed.
                let _ = reply(&mut out, &json!({ "ok": false, "error": error }));
                return;
            }
            Ok(None) | Err(_) => return,
        };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match parse(&line) {
            Ok(Request::State) => {
                let inner = shared.inner.lock().expect("ipc state lock");
                json!({ "ok": true, "state": inner.state })
            }
            Ok(Request::Version) => json!({ "ok": true, "version": VERSION, "metator": env!("CARGO_PKG_VERSION") }),
            Ok(Request::Subscribe) => {
                subscribe(out, shared, false);
                return;
            }
            Ok(Request::OnOutput(request)) => {
                if shared.inbox.send(Inbound::OnOutput(request)) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::Action(action)) => {
                if shared.inbox.send(Inbound::Action(action)) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::Overview(request)) => {
                let (tx, rx) = mpsc::channel();
                if shared.inbox.send(Inbound::Overview(request, tx)) {
                    rx.recv_timeout(std::time::Duration::from_secs(10))
                        .unwrap_or_else(|_| json!({ "ok": false, "error": "metator did not answer" }))
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::SetStruts { name, output, sides }) => {
                *held = true;
                let name = name.unwrap_or_else(|| match owner {
                    crate::clients::Owner::Process(pid) => format!("process {pid}"),
                    crate::clients::Owner::Connection(c) => format!("connection {c}"),
                });
                if let crate::clients::Owner::Process(pid) = owner
                    && let Some(sender) = shared.inbox.try_clone()
                {
                    watch_process(pid, sender);
                }
                if shared.inbox.send(Inbound::Struts {
                    owner,
                    name,
                    output,
                    sides,
                }) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::ClearStruts(name)) => {
                if shared.inbox.send(Inbound::ClearStruts(name)) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::WindowEffect { window, key, value }) => {
                if shared.inbox.send(Inbound::WindowEffect { window, key, value }) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::SetPalette { reset, colors }) => {
                if shared.inbox.send(Inbound::Palette { reset, colors }) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::GpuMemory { table: true }) => {
                json!({ "ok": true, "table": pleamar::embed::gpu_memory(false) })
            }
            Ok(Request::GpuMemory { table: false }) => {
                let report: Value = serde_json::from_str(&pleamar::embed::gpu_memory(true)).unwrap_or(Value::Null);
                json!({ "ok": true, "gpu_memory": report })
            }
            Ok(Request::Memory { trim }) => {
                if trim {
                    pleamar::embed::trim();
                }
                let report: Value = serde_json::from_str(&pleamar::embed::gpu_memory(true)).unwrap_or(Value::Null);
                json!({
                    "ok": true,
                    "trimmed": trim,
                    "gpu": {
                        "reserved": report["reserved"],
                        "allocated": report["allocated"],
                        "ours_total": report["ours_total"],
                        "shared_frames": report["shared_frames"],
                        "by_kind": report["by_kind"],
                    },
                })
            }
            Ok(Request::Corners) => {
                let inner = shared.inner.lock().expect("ipc state lock");
                json!({ "ok": true, "corners": inner.state.corners })
            }
            Ok(Request::Corner(output, corner)) => {
                let (tx, rx) = mpsc::channel();
                if shared.inbox.send(Inbound::Corner(output, corner, tx)) {
                    rx.recv_timeout(std::time::Duration::from_secs(10))
                        .unwrap_or_else(|_| json!({ "ok": false, "error": "metator did not answer" }))
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::PluginMode(request)) => {
                let (tx, rx) = mpsc::channel();
                if shared.inbox.send(Inbound::PluginMode(request, tx)) {
                    rx.recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap_or_else(|_| json!({ "ok": false, "error": "metator did not answer" }))
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::PluginKeys(keys)) => {
                if shared.inbox.send(Inbound::PluginKeys(keys)) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::PluginRemaps(tables)) => {
                if shared.inbox.send(Inbound::PluginRemaps(tables)) {
                    json!({ "ok": true })
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Ok(Request::Script(request)) => {
                let (tx, rx) = mpsc::channel();
                if shared.inbox.send(Inbound::Script(request, tx)) {
                    rx.recv_timeout(std::time::Duration::from_secs(10))
                        .unwrap_or_else(|_| json!({ "ok": false, "error": "metator did not answer" }))
                } else {
                    json!({ "ok": false, "error": "metator is shutting down" })
                }
            }
            Err(error) => json!({ "ok": false, "error": error }),
        };
        if reply(&mut out, &answer).is_err() {
            return;
        }
    }
}

/// Turns the connection into an event stream: the whole state first, then
/// what changes, until the client goes away.
fn subscribe(mut out: UnixStream, shared: &Shared, plugin: bool) {
    let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_QUEUE);
    let state = {
        let mut inner = shared.inner.lock().expect("ipc state lock");
        inner.subscribers.push((tx, plugin));
        if plugin {
            inner.state.without_secret_titles()
        } else {
            inner.state.clone()
        }
    };
    if reply(&mut out, &json!({ "ok": true })).is_err()
        || reply(&mut out, &json!({ "event": "state", "state": state })).is_err()
    {
        return;
    }
    for line in rx {
        if out.write_all(line.as_bytes()).is_err() || out.write_all(b"\n").is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Command, Mode, Model};

    /// A plugin's program is known by its mark, and may ask only to read
    /// and to move the view: never to start a program, close a window,
    /// reserve space, run script code or change the colours.
    #[test]
    fn a_plugins_program_may_read_and_move_the_view_only() {
        assert_eq!(
            plugin_in(b"A=1\0VICTI_PLUGIN_ID=org.example.p\0B=2\0"),
            Some("org.example.p".into())
        );
        assert_eq!(plugin_in(b"XVICTI_PLUGIN_ID=x\0"), None);
        assert_eq!(plugin_in(b""), None);
        // This test's own process carries no mark, nor do its parents.
        assert_eq!(plugin_of(std::process::id() as i32), None);
        for line in [
            "state",
            "version",
            "subscribe",
            "action focus-left",
            "action toggle-overview",
        ] {
            assert!(plugin_may(&parse(line).unwrap()), "{line}");
        }
        for line in [
            "action spawn foot",
            "action close-window",
            "action toggle-fullscreen",
            "action move-window-to-workspace 2",
            "script eval return 1",
            "script reload",
            "set-struts x * 500 0 0 0",
            "set-palette reset",
            "focus-window 1",
            "close-window 1",
        ] {
            if let Ok(r) = parse(line) {
                assert!(!plugin_may(&r), "{line}");
            }
        }
    }

    /// A look's part's program may move the view (an action a part's
    /// `run` may name) and nothing else.
    #[test]
    fn a_look_parts_program_may_move_the_view_only() {
        assert_eq!(held_of(std::process::id() as i32), None);
        for line in ["version", "action toggle-overview", "action focus-left"] {
            assert!(look_part_may(&parse(line).unwrap()), "{line}");
        }
        for line in [
            "state",
            "subscribe",
            "action spawn foot",
            "action close-window",
            "set-struts x * 500 0 0 0",
            "script eval return 1",
            "outputs",
        ] {
            if let Ok(r) = parse(line) {
                assert!(!look_part_may(&r), "{line}");
            }
        }
    }

    #[test]
    fn words_split_on_spaces_and_group_in_quotes() {
        assert_eq!(
            split_words("  action  spawn foot ").unwrap(),
            ["action", "spawn", "foot"]
        );
        assert_eq!(
            split_words(r#"action spawn sh -c "echo \"hi\" there""#).unwrap(),
            ["action", "spawn", "sh", "-c", r#"echo "hi" there"#]
        );
        assert_eq!(split_words(r#"a "" b"#).unwrap(), ["a", "", "b"]);
        assert!(split_words(r#"a "b"#).is_err());
    }

    /// The shell's plugin shortcuts: triples, each chord checked; a
    /// malformed or oversized request is refused whole.
    #[test]
    fn plugin_keys_parse_as_triples() {
        match parse("plugin-keys Super+grave org.x switch Super+Alt+R org.x resize").unwrap() {
            Request::PluginKeys(k) => {
                assert_eq!(k.len(), 2);
                assert_eq!(k[0].0.to_string(), "Super+grave");
                assert_eq!((k[1].1.as_str(), k[1].2.as_str()), ("org.x", "resize"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(parse("plugin-keys").unwrap(), Request::PluginKeys(k) if k.is_empty()));
        assert!(parse("plugin-keys Super+grave org.x").is_err());
        assert!(parse("plugin-keys Hyper+Q org.x a").is_err());
        let many = "Super+Q p a ".repeat(257);
        assert!(parse(&format!("plugin-keys {many}")).is_err());
    }

    /// The shell's remap tables: groups of four words, checked again here
    /// (no reserved combination, no modifier key, a layer with its action).
    #[test]
    fn plugin_remaps_parse_as_groups() {
        match parse("plugin-remaps org.x * base CapsLock>Escape,Ctrl+h>BackSpace org.x * nav@nav h>Left").unwrap() {
            Request::PluginRemaps(t) => {
                assert_eq!(t.len(), 2);
                assert_eq!(t[1].action.as_deref(), Some("nav"));
                assert_eq!(t[0].rules.len(), 2);
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(parse("plugin-remaps").unwrap(), Request::PluginRemaps(t) if t.is_empty()));
        for bad in [
            "plugin-remaps org.x * base",
            "plugin-remaps org.x * base Ctrl+Alt+Delete>a",
            "plugin-remaps org.x * base a>Super+l",
            "plugin-remaps org.x * base Shift_L>a",
            "plugin-remaps org.x * base Escape>a",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn struts_moves_by_id_and_palettes_parse() {
        use crate::inbox::OutputRequest;
        assert_eq!(
            parse("set-struts frame * 40 0 0 20").unwrap(),
            Request::SetStruts {
                name: Some("frame".into()),
                output: None,
                sides: [40, 0, 0, 20]
            }
        );
        // victi-hypr's: top right bottom left, an output last.
        assert_eq!(
            parse("action set-struts 67 24 24 12 DP-1").unwrap(),
            Request::SetStruts {
                name: None,
                output: Some("DP-1".into()),
                sides: [12, 67, 24, 24]
            }
        );
        assert!(parse("action set-struts 1 2 3").is_err());
        assert!(parse("set-struts frame * 1 2 3 9999").is_err());
        assert_eq!(
            parse("clear-struts frame").unwrap(),
            Request::ClearStruts("frame".into())
        );
        assert_eq!(
            parse("action move-window-to-workspace 2 --window limen-window-3 --no-follow").unwrap(),
            Request::OnOutput(OutputRequest::MoveWindow {
                window: "limen-window-3".into(),
                workspace: WorkspaceTarget::Index(2),
                follow: false
            })
        );
        assert_eq!(
            parse("action move-window-to-workspace id:7 --window=w --follow").unwrap(),
            Request::OnOutput(OutputRequest::MoveWindow {
                window: "w".into(),
                workspace: WorkspaceTarget::Id(7),
                follow: true
            })
        );
        // Without --window: the focused window's action, as before.
        assert!(matches!(
            parse("action move-window-to-workspace 2").unwrap(),
            Request::Action(_)
        ));
        assert_eq!(
            parse("set-palette text=#ffffff urgent=default").unwrap(),
            Request::SetPalette {
                reset: false,
                colors: vec![
                    ("text".into(), Some(victi_config::Color::rgb(255, 255, 255))),
                    ("urgent".into(), None)
                ]
            }
        );
        assert!(parse("set-palette glow=#ffffff").is_err());
        assert!(parse("set-palette text=white").is_err());
    }

    #[test]
    fn requests_parse() {
        assert_eq!(parse("state"), Ok(Request::State));
        assert_eq!(parse("subscribe"), Ok(Request::Subscribe));
        assert!(parse("state now").is_err());
        assert_eq!(
            parse("action toggle-fullscreen"),
            Ok(Request::Action(victi_config::Action::ToggleFullscreen))
        );
        assert_eq!(
            parse("action focus-workspace 3"),
            Ok(Request::Action(victi_config::Action::FocusWorkspace { workspace: 3 }))
        );
        assert_eq!(
            parse("action spawn foot -e top"),
            Ok(Request::Action(victi_config::Action::Spawn {
                command: vec!["foot".into(), "-e".into(), "top".into()],
            }))
        );
        assert_eq!(
            parse("action set-layout master-stack"),
            Ok(Request::Action(victi_config::Action::SetLayout {
                layout: victi_config::LayoutKind::MasterStack
            }))
        );
        // A name that is no built-in layout may be a scripted one: the
        // main loop knows (and refuses it if no script defines it).
        assert_eq!(
            parse("action set-layout tabs"),
            Ok(Request::Script(crate::inbox::ScriptRequest::SetLayout("tabs".into())))
        );
        assert!(parse("action set-layout Tabs!").is_err());
        assert!(parse("action next-layout").is_ok());
        assert!(parse("action spawn").is_err());
        // One word is a window's id (below); more is an error.
        assert!(parse("action close-window two words").is_err());
        assert_eq!(
            parse("action switcher-next"),
            Ok(Request::Action(victi_config::Action::SwitcherNext))
        );
        assert_eq!(
            parse("action focus-workspace 2 DP-1"),
            Ok(Request::OnOutput(crate::inbox::OutputRequest::FocusWorkspace {
                workspace: 2,
                output: "DP-1".into(),
            }))
        );
        assert!(parse("action focus-workspace 0 DP-1").is_err());
        assert_eq!(
            parse("action focus-output HDMI-A-1"),
            Ok(Request::OnOutput(crate::inbox::OutputRequest::Focus("HDMI-A-1".into())))
        );
        assert!(parse("action focus-output").is_err());
        assert_eq!(
            parse("action focus-window limen-window-7"),
            Ok(Request::OnOutput(crate::inbox::OutputRequest::FocusWindow(
                "limen-window-7".into()
            )))
        );
        assert!(parse("action focus-window").is_err());
        assert_eq!(
            parse("action close-window limen-window-7"),
            Ok(Request::OnOutput(crate::inbox::OutputRequest::CloseWindow(
                "limen-window-7".into()
            )))
        );
        assert!(
            matches!(
                parse("action close-window"),
                Ok(Request::Action(victi_config::Action::CloseWindow))
            ),
            "without an id it is the focused window's, as before"
        );
        assert_eq!(
            parse("action minimize-window w2"),
            Ok(Request::OnOutput(crate::inbox::OutputRequest::MinimizeWindow(
                "w2".into()
            )))
        );
        assert!(parse("action minimize-window").is_err());
        use crate::inbox::OverviewRequest;
        assert_eq!(
            parse(r#"action overview --app org.gnome.Nautilus --app=nautilus --output DP-1 --name "Files""#),
            Ok(Request::Overview(OverviewRequest {
                apps: vec!["org.gnome.Nautilus".into(), "nautilus".into()],
                output: Some("DP-1".into()),
                name: Some("Files".into()),
            }))
        );
        assert_eq!(
            parse("action overview"),
            Ok(Request::Overview(OverviewRequest::default()))
        );
        assert!(parse("action overview --app").is_err(), "a value is needed");
        assert!(parse("action overview --app=").is_err());
        assert!(parse("action overview foot").is_err(), "not an option");
        assert!(parse("action overview --output A --output B").is_err());
        assert!(parse("action overview --frobnicate x").is_err());
        assert!(parse("action").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn events_name_what_changed() {
        let mut model = Model::new(Mode::Scrolling, crate::layout::LayoutParams::default());
        let before = crate::state_out::snapshot(&model);
        assert_eq!(events(None, &before).len(), 6, "everything is new to a new subscriber");
        assert!(events(Some(&before), &before).is_empty());
        assert_eq!((before.mode, before.layout), ("scrolling", "columns"));
        model.apply(crate::model::Input::Command(Command::ToggleMode));
        let tiling = crate::state_out::snapshot(&model);
        let changed = events(Some(&before), &tiling);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0]["event"], "mode");
        assert_eq!(
            (&changed[0]["mode"], &changed[0]["layout"]),
            (&json!("tiling"), &json!("master-stack"))
        );
        model.apply(crate::model::Input::Command(Command::ToggleMode));
        let after = crate::state_out::snapshot(&model);
        let events = events(Some(&tiling), &after);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "mode");
        assert_eq!(events[0]["mode"], "stacking");
        // The switcher opens: an `overlays` event, alone.
        let mut open = after.clone();
        open.overlays.switcher = crate::state_out::OverlayState {
            open: true,
            output: Some("DP-1".into()),
        };
        let changed = super::events(Some(&after), &open);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0]["event"], "overlays");
        assert_eq!(
            changed[0]["overlays"],
            json!({
                "switcher": {"open": true, "output": "DP-1"},
                "overview": {"open": false, "output": null, "apps": [], "name": null},
                "menu": {"open": false, "output": null, "window": null},
            })
        );
        // The screen is captured: a `capture` event, alone; nothing more
        // while the counts stay.
        let mut captured = open.clone();
        captured.capture = crate::state_out::CaptureState { outputs: 1, windows: 2 };
        let changed = super::events(Some(&open), &captured);
        assert_eq!(changed.len(), 1);
        assert_eq!(
            changed[0],
            json!({"event": "capture", "capture": {"outputs": 1, "windows": 2}})
        );
        assert!(super::events(Some(&captured), &captured.clone()).is_empty());
        let changed = super::events(Some(&captured), &open);
        assert_eq!(changed[0]["capture"], json!({"outputs": 0, "windows": 0}));
        // A new subscriber has it in the whole state.
        assert_eq!(serde_json::to_value(&captured).unwrap()["capture"]["windows"], 2);
    }

    #[test]
    fn a_window_that_asks_for_attention_is_listed_until_it_has_focus() {
        use crate::model::{Input, WindowId};
        let mut model = Model::new(Mode::Tiling, crate::layout::LayoutParams::default());
        model.apply(Input::OutputAdded {
            id: crate::model::OutputId(1),
            key: "DP-1".into(),
            area: crate::geom::IRect::new(0, 0, 1920, 1080),
        });
        for id in [1, 2] {
            model.apply(Input::WindowOpened {
                id: WindowId(id),
                info: crate::model::WindowInfo {
                    identifier: Some(format!("w{id}")),
                    ..Default::default()
                },
            });
        }
        let before = crate::state_out::snapshot(&model);
        assert!(before.attention.is_empty());
        // Window 1 rings the bell while 2 has focus.
        model.apply(Input::Bell { id: WindowId(1) });
        let after = crate::state_out::snapshot(&model);
        assert_eq!(after.attention.len(), 1);
        assert_eq!(after.attention[0].window.as_deref(), Some("w1"));
        assert_eq!(after.attention[0].workspace, Some(1));
        let changed = events(Some(&before), &after);
        assert!(
            changed
                .iter()
                .any(|e| e["event"] == "attention" && e["attention"][0]["window"] == "w1")
        );
        assert!(after.outputs[0].workspaces[0].urgent);
        // The focused window's bell asks nothing; focusing 1 clears it.
        model.apply(Input::Bell { id: WindowId(2) });
        assert_eq!(crate::state_out::snapshot(&model).attention.len(), 1);
        model.apply(Input::WindowClicked { id: WindowId(1) });
        assert!(crate::state_out::snapshot(&model).attention.is_empty());
    }

    #[test]
    fn the_socket_is_named_after_the_client_display() {
        use std::ffi::OsStr;
        let rt = Some(OsStr::new("/run/user/1000"));
        let path =
            |explicit, runtime, display| socket_path_from(explicit, runtime, display).map(|p| p.display().to_string());
        // metator sees the window-manager socket, the shell the display.
        assert_eq!(
            path(None, rt, Some("limen-0-wm")).as_deref(),
            Some("/run/user/1000/metator-limen-0.sock")
        );
        assert_eq!(
            path(None, rt, Some("limen-0")).as_deref(),
            Some("/run/user/1000/metator-limen-0.sock")
        );
        assert_eq!(
            path(None, rt, Some("/tmp/x/wayland-1")).as_deref(),
            Some("/run/user/1000/metator-wayland-1.sock")
        );
        assert_eq!(
            path(None, rt, None).as_deref(),
            Some("/run/user/1000/metator-wayland-0.sock")
        );
        assert_eq!(
            path(Some(OsStr::new("/tmp/m.sock")), rt, None).as_deref(),
            Some("/tmp/m.sock")
        );
        assert_eq!(path(None, None, Some("limen-0")), None);
    }
}
