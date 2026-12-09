//! `metator [--config-dir DIR]`: connect to `$WAYLAND_DISPLAY` and manage
//! windows until the compositor is done with us.
//!
//! `metator msg REQUEST`: talk to a running metator through its socket
//! (`docs/ipc.md`).

// The same file in every VictiDE program: never reformatted here (see its head).
#[rustfmt::skip]
mod victi_version;

use std::path::PathBuf;
use std::process::ExitCode;

use metator::bindings::actions;
use metator::policy::Policy;
use metator::{Exit, Options};
use tracing_subscriber::EnvFilter;
use victi_config::{MetatorConfig, SharedConfig};
use wayland_client::Connection;

const USAGE: &str = "usage: metator [--config-dir DIR] [--scenes DIR | --no-scenes] [--client-display NAME]
       metator msg REQUEST...

  --config-dir DIR   read metator.toml and victi.toml, and the scripts in
                     DIR/metator/*.luau, from DIR (default:
                     $XDG_CONFIG_HOME/victi or ~/.config/victi)
  --scenes DIR       draw frames, the switcher and the overview with the
                     shell's scenes at DIR (its wm/ folder); default
                     METATOR_SCENES, else the first of VICTI_SCENES,
                     PREFIX/share/victi/scenes (for PREFIX/bin/metator),
                     $XDG_DATA_HOME/victi/scenes and victi/scenes in each
                     of $XDG_DATA_DIRS that has wm/frame/frame.scn
  --no-scenes        draw nothing: windows keep their own decorations
  --client-display NAME
                     the compositor's socket for ordinary clients, which the
                     programs metator starts get as WAYLAND_DISPLAY; default
                     METATOR_CLIENT_DISPLAY, else WAYLAND_DISPLAY without a
                     trailing -wm
  -h, --help         show this help
  -V, --version      show the version
  msg REQUEST...     send a request to the running metator (`metator msg --help`)

The shell's socket is METATOR_SOCKET if set, else
$XDG_RUNTIME_DIR/metator-<display>.sock (the client display, else
WAYLAND_DISPLAY without a trailing -wm). Programs metator starts get none of
LIMEN_WM_DISPLAY, WAYLAND_SOCKET and the METATOR_ variables.
Logging goes to stderr; set METATOR_LOG (for example METATOR_LOG=debug) to
change how much.";

struct Args {
    dir: Option<PathBuf>,
    scenes: Option<PathBuf>,
    no_scenes: bool,
    client_display: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = std::env::args_os().skip(1);
    let mut dir = None;
    let mut scenes = None;
    let mut no_scenes = false;
    let mut client_display = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--scenes") => {
                let value = args.next().ok_or("--scenes needs a directory")?;
                scenes = Some(PathBuf::from(value));
            }
            Some("--no-scenes") => no_scenes = true,
            Some("--client-display") => {
                let value = args.next().ok_or("--client-display needs a display name")?;
                let value = value.into_string().map_err(|_| "--client-display: not UTF-8")?;
                client_display = Some(value);
            }
            Some("--config-dir") => {
                let value = args.next().ok_or("--config-dir needs a directory")?;
                dir = Some(PathBuf::from(value));
            }
            Some(s) if s.starts_with("--config-dir=") => {
                dir = Some(PathBuf::from(&s["--config-dir=".len()..]));
            }
            Some("-h" | "--help") => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            Some("-V" | "--version") => {
                println!("{}", victi_version::line("metator"));
                std::process::exit(0);
            }
            _ => return Err(format!("unknown argument {}\n\n{USAGE}", arg.to_string_lossy())),
        }
    }
    Ok(Args {
        dir,
        scenes,
        no_scenes,
        client_display,
    })
}

/// Where the scenes are (`chrome::lookup`), said in the log either way.
fn scene_root(args: &Args) -> Option<PathBuf> {
    use metator::chrome::lookup::{self, Found, MARKER};
    if args.no_scenes {
        tracing::info!(
            "scenes: off (--no-scenes); no frames, switcher or overview, windows keep their own decorations"
        );
        return None;
    }
    match lookup::find(&lookup::Sources::from_env(args.scenes.clone())) {
        Found::At(c) => {
            tracing::info!("scenes: {} (from {})", c.dir.display(), c.from);
            Some(c.dir)
        }
        Found::Incomplete(c) => {
            tracing::warn!(
                "scenes: {} (from {}) has no {MARKER}: frames are off, windows keep their own decorations",
                c.dir.display(),
                c.from
            );
            Some(c.dir)
        }
        Found::Nowhere(all) => {
            let list: Vec<String> = all.iter().map(|d| d.display().to_string()).collect();
            tracing::warn!(
                "scenes: none found (looked in {}): no frames, switcher or overview, windows keep their own decorations",
                list.join(", ")
            );
            None
        }
    }
}

fn main() -> ExitCode {
    // Before any thread: malloc's arenas kept few, so what a dropped frame
    // freed is used again by the next.
    metator::chrome::scaena::bound_malloc();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("msg") {
        return metator::ipc::client::run(&args[1..]);
    }

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        // wgpu's own information is not metator's: every scene instance
        // looks the cards up once (scaena's `Gpu::new`, on the shared
        // device; 0.2 ms), and wgpu-hal says "Found N cooperative matrix
        // configurations" for each card each time, which filled the
        // session's log with a pair of lines per window.
        .with_env_filter(
            EnvFilter::try_from_env("METATOR_LOG")
                .unwrap_or_else(|_| EnvFilter::new("info,wgpu_hal=warn,wgpu_core=warn")),
        )
        .init();

    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("metator: {message}");
            return ExitCode::from(2);
        }
    };
    let dir = match args.dir.clone() {
        Some(dir) => dir,
        None => match metator::config::default_dir() {
            Some(dir) => dir,
            None => {
                tracing::error!("no configuration directory: set XDG_CONFIG_HOME or HOME, or pass --config-dir");
                return ExitCode::FAILURE;
            }
        },
    };

    let config = match victi_config::load_dir::<MetatorConfig>(&dir) {
        Ok(config) => match Policy::from_config(&config)
            .and_then(|_| metator::chrome::settings::ChromeSettings::from_config(&config.frames))
        {
            Ok(_) => config,
            Err(e) => {
                tracing::warn!("using the default configuration: {e}");
                MetatorConfig::default()
            }
        },
        Err(e) => {
            tracing::warn!("using the default configuration: {e}");
            MetatorConfig::default()
        }
    };
    for note in &config.notices {
        tracing::info!("metator.toml: {note}");
    }
    let mut options = Options::new(config);
    // The user's scripts: DIR/metator/*.luau (`docs/scripting.md`).
    options.scripts = metator::script::Settings::in_config_dir(&dir);
    // Keep the watcher alive for the whole run.
    let _watch = match victi_config::watch_channel::<MetatorConfig>(&dir) {
        Ok((handle, events)) => {
            options.config_events = Some(events);
            Some(handle)
        }
        Err(e) => {
            tracing::warn!("configuration changes will not apply live: {e}");
            None
        }
    };

    // What metator draws: the scenes, the frames' settings and the theme.
    if let Some(root) = scene_root(&args) {
        options.chrome.stage = Some(metator::chrome::scaena(root));
    }
    match metator::chrome::settings::ChromeSettings::from_config(&options.config.frames) {
        Ok(settings) => options.chrome.settings = settings,
        Err(e) => tracing::warn!("frames: using the default settings: {e}"),
    }
    match victi_config::load_dir::<SharedConfig>(&dir) {
        Ok(shared) => {
            options.scripts.plugins = metator::script::plugin_scripts(&shared.plugins);
            options.chrome.appearance = shared.appearance;
            options.chrome.palette = shared.theme.palette;
            options.chrome.look = shared.look.id;
        }
        Err(e) => tracing::warn!("ignoring victi.toml: {e}"),
    }
    let _watch_theme = match victi_config::watch_channel::<SharedConfig>(&dir) {
        Ok((handle, events)) => {
            options.chrome.appearance_events = Some(events);
            Some(handle)
        }
        Err(e) => {
            tracing::warn!("changes to victi.toml will not apply live: {e}");
            None
        }
    };

    // limen.toml's [motion]: how a switch of workspace is drawn.
    match victi_config::load_dir::<victi_config::LimenConfig>(&dir) {
        Ok(limen) => options.motion = limen.motion,
        Err(e) => tracing::warn!("limen.toml: using the default motion for switching workspace: {e}"),
    }
    let _watch_motion = match victi_config::watch_channel::<victi_config::LimenConfig>(&dir) {
        Ok((handle, events)) => {
            options.motion_events = Some(events);
            Some(handle)
        }
        Err(e) => {
            tracing::warn!("changes to limen.toml's [motion] will not apply live: {e}");
            None
        }
    };

    let display = std::env::var("WAYLAND_DISPLAY").ok();
    // Programs metator starts are clients of the ordinary socket, never of
    // the window manager's.
    let explicit = args
        .client_display
        .clone()
        .or_else(|| std::env::var(actions::CLIENT_DISPLAY_VAR).ok());
    let client_display = actions::client_display(explicit.as_deref(), display.as_deref());
    match &client_display {
        Some(name) => tracing::info!("programs started from bindings connect to {name}"),
        None => tracing::warn!(
            "no client display (--client-display, {} or a WAYLAND_DISPLAY ending in -wm): \
             programs started from bindings get no WAYLAND_DISPLAY",
            actions::CLIENT_DISPLAY_VAR
        ),
    }
    options.ipc_socket = metator::ipc::socket_path(client_display.as_deref().or(display.as_deref()));
    // What a restarted metator takes back that windows' tags cannot hold,
    // in the runtime directory, by the compositor's client socket.
    options.resume_file = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .zip(client_display.as_deref().or(display.as_deref()))
        .and_then(|(runtime, name)| {
            metator::resume_file::ResumeFile::for_display(std::path::Path::new(&runtime), name)
        });
    options.spawn = Box::new(move |command, vars| actions::spawn_on(command, client_display.as_deref(), vars));
    if options.ipc_socket.is_none() {
        tracing::warn!("no socket for the shell: XDG_RUNTIME_DIR is not set");
    }

    let conn = match Connection::connect_to_env() {
        Ok(conn) => conn,
        Err(e) => {
            tracing::error!("cannot connect to the compositor: {e}");
            return ExitCode::FAILURE;
        }
    };

    quiet_scenes_without_connection();
    match metator::run(conn, options) {
        Ok(Exit::Finished) => {
            tracing::info!("finished");
            ExitCode::SUCCESS
        }
        Ok(Exit::Disconnected) => {
            tracing::warn!("the compositor closed the connection: metator ends (the session starts it again)");
            ExitCode::SUCCESS
        }
        Err(e @ metator::Error::Wayland(_)) => {
            tracing::error!("the compositor ended the connection ({e}): metator ends (the session starts it again)");
            ExitCode::FAILURE
        }
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// The scenes metator draws with run threads of their own on its
/// connection. When the connection goes, each finds its surface gone and
/// may stop with a panic whose message is about something else (scaena's
/// "no graphics driver can paint here"): those panics are said in one line
/// at debug level instead, and metator says once why it ends.
fn quiet_scenes_without_connection() {
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let main = std::thread::current().name() == Some("main");
        if !main && metator::conn::connection_gone() {
            let what = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_default();
            tracing::debug!(
                "a scene's thread stopped with the connection ({}): {what}",
                std::thread::current().name().unwrap_or("?")
            );
            return;
        }
        earlier(info);
    }));
}
