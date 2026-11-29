//! `metator [--config-dir DIR]`: connect to `$WAYLAND_DISPLAY` and manage
//! windows until the compositor is done with us.
//!
//! `metator msg REQUEST`: talk to a running metator through its socket
//! (`docs/ipc.md`).

use std::path::PathBuf;
use std::process::ExitCode;

use metator::policy::ExtraConfig;
use metator::{Exit, Options};
use tracing_subscriber::EnvFilter;
use victi_config::MetatorConfig;
use wayland_client::Connection;

const USAGE: &str = "usage: metator [--config-dir DIR]
       metator msg REQUEST...

  --config-dir DIR   read metator.toml and metator-extra.toml from DIR
                     (default: $XDG_CONFIG_HOME/victi or ~/.config/victi)
  -h, --help         show this help
  -V, --version      show the version
  msg REQUEST...     send a request to the running metator (`metator msg --help`)

The shell's socket is METATOR_SOCKET if set, else
$XDG_RUNTIME_DIR/metator-<display>.sock (the display without a trailing -wm).
Logging goes to stderr; set METATOR_LOG (for example METATOR_LOG=debug) to
change how much.";

fn parse_args() -> Result<Option<PathBuf>, String> {
    let mut args = std::env::args_os().skip(1);
    let mut dir = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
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
                println!("metator {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            _ => return Err(format!("unknown argument {}\n\n{USAGE}", arg.to_string_lossy())),
        }
    }
    Ok(dir)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("msg") {
        return metator::ipc::client::run(&args[1..]);
    }

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::try_from_env("METATOR_LOG").unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let dir = match parse_args() {
        Ok(Some(dir)) => dir,
        Ok(None) => match metator::config::default_dir() {
            Some(dir) => dir,
            None => {
                tracing::error!("no configuration directory: set XDG_CONFIG_HOME or HOME, or pass --config-dir");
                return ExitCode::FAILURE;
            }
        },
        Err(message) => {
            eprintln!("metator: {message}");
            return ExitCode::from(2);
        }
    };

    let config = match victi_config::load_dir::<MetatorConfig>(&dir) {
        Ok(config) => config,
        Err(e) => {
            tracing::warn!("using the default configuration: {e}");
            MetatorConfig::default()
        }
    };
    let mut options = Options::new(config);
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

    match victi_config::load_dir::<ExtraConfig>(&dir) {
        Ok(extra) => options.extra = extra,
        Err(e) => tracing::warn!("ignoring metator-extra.toml: {e}"),
    }
    let _watch_extra = match victi_config::watch_channel::<ExtraConfig>(&dir) {
        Ok((handle, events)) => {
            options.extra_events = Some(events);
            Some(handle)
        }
        Err(e) => {
            tracing::warn!("changes to metator-extra.toml will not apply live: {e}");
            None
        }
    };
    let display = std::env::var("WAYLAND_DISPLAY").ok();
    options.ipc_socket = metator::ipc::socket_path(display.as_deref());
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

    match metator::run(conn, options) {
        Ok(Exit::Finished) => {
            tracing::info!("finished");
            ExitCode::SUCCESS
        }
        Ok(Exit::Disconnected) => {
            tracing::info!("the compositor closed the connection");
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}
