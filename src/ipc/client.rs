//! `metator msg ...`: one request to a running metator, the reply on
//! stdout.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::Value;

pub const USAGE: &str = "usage: metator msg [--socket PATH] REQUEST

  state                      print the state (outputs, workspaces, focus, mode)
  subscribe                  print the state, then one line per change, until interrupted
  version                    print the IPC version
  action NAME [ARGS...]      run an action, e.g. `action toggle-mode`,
                             `action focus-workspace 2`, `action spawn foot`,
                             or a script's (`metator.action`)
  script list                the scripts, what they define, their errors
  script reload              load every script again
  script disable NAME        turn a script off; `script enable NAME` again
  script eval CODE           run Luau code (only with [scripts] eval = true)

The socket is METATOR_SOCKET if set, else $XDG_RUNTIME_DIR/metator-$WAYLAND_DISPLAY.sock.
See docs/ipc.md.";

/// Quotes a word for the request line if it needs it.
fn quote(word: &str) -> String {
    if !word.is_empty() && !word.contains(|c: char| c.is_whitespace() || c == '"' || c == '\\') {
        return word.to_owned();
    }
    let mut out = String::from("\"");
    for c in word.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Runs `metator msg` with the arguments after `msg`.
pub fn run(args: &[String]) -> ExitCode {
    let mut socket: Option<PathBuf> = None;
    let mut words = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--socket" if words.is_empty() => match iter.next() {
                Some(path) => socket = Some(PathBuf::from(path)),
                None => {
                    eprintln!("metator msg: --socket needs a path\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "-h" | "--help" if words.is_empty() => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => words.push(arg.clone()),
        }
    }
    if words.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let display = std::env::var("WAYLAND_DISPLAY").ok();
    let Some(path) = socket.or_else(|| super::socket_path(display.as_deref())) else {
        eprintln!("metator msg: no socket: set METATOR_SOCKET, or XDG_RUNTIME_DIR and WAYLAND_DISPLAY");
        return ExitCode::FAILURE;
    };
    let mut stream = match UnixStream::connect(&path) {
        Ok(stream) => stream,
        Err(e) => {
            eprintln!("metator msg: cannot connect to {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let line: Vec<String> = words.iter().map(|w| quote(w)).collect();
    if let Err(e) = writeln!(stream, "{}", line.join(" ")) {
        eprintln!("metator msg: {e}");
        return ExitCode::FAILURE;
    }
    let subscribe = words[0] == "subscribe";
    let mut ok = true;
    let reader = BufReader::new(stream);
    let stdout = std::io::stdout();
    for (n, line) in reader.lines().enumerate() {
        let Ok(line) = line else {
            break;
        };
        if n == 0 {
            let reply: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            ok = reply["ok"] == true;
            if !ok {
                eprintln!("metator msg: {}", reply["error"].as_str().unwrap_or(&line));
                break;
            }
            if subscribe {
                continue;
            }
        }
        let mut out = stdout.lock();
        if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
            break;
        }
        if !subscribe {
            break;
        }
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
