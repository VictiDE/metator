//! metator against the real limen, headless, driven and looked at through
//! limen's debug socket (`limen --debug-socket`, see limen's README).
//!
//! Needs two binaries, from the environment (the same variables the
//! scenarios in `victi-session/tests/scenarios` use):
//!
//! - `VICTI_LIMEN`: `limen`
//! - `VICTI_STUB_CLIENT`: limen's `stub-client`
//!
//! Without them the test prints why and passes. metator is the binary this
//! crate builds. The frames' test (`frames.rs`) also needs `VICTI_SCENES`:
//! a victi-shell checkout, whose `wm/` scenes metator draws with. Everything runs in a private runtime directory
//! (`/tmp/metator-e2e-*`, mode 700) with software Vulkan (lavapipe) unless
//! `VICTI_SCENARIO_GPU=hardware`; no session bus, nothing of the caller's
//! display. Every process is stopped when the test ends.

#[path = "../children.rs"]
mod children;
#[path = "../skip/mod.rs"]
mod skip;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

mod a11y;
mod corners;
mod dock;
mod effects;
mod frames;
mod fullscreen;
mod gestures;
mod look_effects;
mod maximize;
mod menu;
mod mode_burst;
mod modes;
mod objects;
mod outputs;
mod polish;
mod restart;
mod rev5;
mod script;
mod sizing;
mod stall;
mod strip;
mod switch;
mod update_bound;
mod verbs;
mod wm2;
mod x11pop;

const TIMEOUT: Duration = Duration::from_secs(60);
const LAVAPIPE_ICD: &str = "/usr/share/vulkan/icd.d/lvp_icd.json";
const SOCKET: &str = "e2e";
const DEBUG_SOCKET: &str = "e2e-debug";
const KEY_LEFTMETA: u32 = 125;
const BTN_LEFT: u32 = 272;
const BTN_RIGHT: u32 = 273;

const CONFIG: &str = r#"
[[rules]]
app_id = "dialog*"
floating = true
size = [300, 200]
"#;

struct Binaries {
    limen: PathBuf,
    stub: PathBuf,
}

fn binaries() -> Result<Binaries, String> {
    let get = |name: &str| match std::env::var_os(name).map(PathBuf::from) {
        Some(path) if path.exists() => Ok(path),
        Some(path) => Err(format!("{name}={} does not exist", path.display())),
        None => Err(format!("{name} is not set")),
    };
    Ok(Binaries {
        limen: get("VICTI_LIMEN")?,
        stub: get("VICTI_STUB_CLIENT")?,
    })
}

/// limen, metator and the stub clients of one run.
struct Session {
    runtime: PathBuf,
    out: PathBuf,
    limen: Child,
    metator: Option<Child>,
    stubs: Vec<(String, Child)>,
    debug: BufReader<UnixStream>,
    stub_bin: PathBuf,
    /// How metator was started, for a restart: its scenes, its environment.
    scenes: Option<PathBuf>,
    env: Vec<(String, String)>,
    /// metator's starts so far.
    starts: usize,
}

/// A process of a session, with nothing of the caller's desktop session:
/// its own runtime directory (so its own sockets), no display, no session
/// bus or AT-SPI bus of the caller's (a test that wants buses passes its
/// private ones), none of limen's, metator's or the session's variables, and
/// an empty configuration home (limen without `--config-dir` reads
/// `$XDG_CONFIG_HOME/limen`); it dies with the test.
fn command(program: &Path, runtime: &Path) -> Command {
    let mut command = Command::new(program);
    for (name, _) in std::env::vars_os() {
        let inherited = name.to_str().is_some_and(|n| {
            ["METATOR_", "LIMEN_", "VICTI_", "XDG_SESSION_", "PLEAMAR_"]
                .iter()
                .any(|p| n.starts_with(p))
        });
        if inherited {
            command.env_remove(name);
        }
    }
    command
        .env("XDG_RUNTIME_DIR", runtime)
        .env("XDG_CONFIG_HOME", runtime.join("config-home"))
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .env_remove("AT_SPI_BUS_ADDRESS")
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}/no-bus", runtime.display()),
        )
        .stdin(Stdio::null());
    children::die_with_test(&mut command);
    if !gpu_hardware() {
        command.env("VK_ICD_FILENAMES", LAVAPIPE_ICD);
    }
    command
}

pub fn gpu_hardware() -> bool {
    std::env::var("VICTI_SCENARIO_GPU").as_deref() == Ok("hardware")
}

fn log(out: &Path, name: &str) -> (Stdio, Stdio) {
    let file = fs::File::create(out.join(name)).expect("creating a log file");
    (Stdio::from(file.try_clone().unwrap()), Stdio::from(file))
}

/// How one test's session is set up.
struct Setup<'a> {
    /// Names its runtime directory and its output folder.
    name: &'a str,
    /// `metator.toml`.
    config: &'a str,
    /// The scenes metator draws with (`--scenes`); none: `--no-scenes`.
    scenes: Option<&'a Path>,
    /// More files for the configuration directory (`victi.toml`).
    files: &'a [(&'a str, &'a str)],
    /// More environment for metator.
    env: &'a [(&'a str, &'a str)],
    /// limen's headless outputs (`--outputs`); none: one of 1280 × 720.
    outputs: Option<&'a str>,
    /// More arguments for limen (`--config-dir` with a keymap).
    limen_args: &'a [&'a str],
}

/// The names sessions of this test process were given: each test's session
/// has its own, so that its runtime directory, its sockets and its logs are
/// its own (two tests that both took one name once shared limen's sockets
/// when run in parallel, and saw each other's windows).
static NAMES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

impl Session {
    /// A session with the default setup, named `name`.
    fn start(bin: &Binaries, name: &str) -> Session {
        Session::start_with(
            bin,
            Setup {
                name,
                limen_args: &[],
                outputs: None,
                config: CONFIG,
                scenes: None,
                files: &[],
                env: &[],
            },
        )
    }

    fn start_with(bin: &Binaries, setup: Setup) -> Session {
        {
            let mut names = NAMES.lock().unwrap_or_else(|p| p.into_inner());
            assert!(
                !names.iter().any(|n| n == setup.name),
                "two sessions named {:?}: each test needs a name of its own",
                setup.name
            );
            names.push(setup.name.to_owned());
        }
        // Everything of the session lives here: limen's sockets (client,
        // window manager, debug), metator's socket, the configuration, the
        // stubs' runtime. Nothing is inherited from the caller's session:
        // see `command`.
        let runtime = PathBuf::from(format!("/tmp/metator-e2e-{}-{}", std::process::id(), setup.name));
        let _ = fs::remove_dir_all(&runtime);
        fs::create_dir_all(runtime.join("config")).unwrap();
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(runtime.join("config/metator.toml"), setup.config).unwrap();
        for (name, text) in setup.files {
            let path = runtime.join("config").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("e2e").join(setup.name);
        let _ = fs::remove_dir_all(&out);
        fs::create_dir_all(&out).unwrap();

        let (stdout, stderr) = log(&out, "limen.log");
        let limen = command(&bin.limen, &runtime)
            .args(["--backend", "headless", "--socket", SOCKET])
            .args(match setup.outputs {
                Some(specs) => ["--outputs", specs],
                None => ["--size", "1280x720"],
            })
            .args(["--debug-socket", DEBUG_SOCKET])
            .args(setup.limen_args)
            // On a GPU, scaena's frames carry explicit-sync acquire points;
            // limen keeps a window's new buffer held until its synced frame
            // is ready, so explicit sync stays on.
            .args(std::env::var("E2E_LIMEN_ARGS").unwrap_or_default().split_whitespace())
            .env(
                "RUST_LOG",
                std::env::var("E2E_LIMEN_LOG").unwrap_or_else(|_| "info".into()),
            )
            // The debug socket's test hooks (`switch lid closed`, ...):
            // nothing changes until a test asks for one.
            .env("LIMEN_TEST_HOOKS", "1")
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .expect("starting limen");
        let deadline = Instant::now() + TIMEOUT;
        let debug = loop {
            if let Ok(stream) = UnixStream::connect(runtime.join(DEBUG_SOCKET)) {
                stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                break BufReader::new(stream);
            }
            assert!(
                Instant::now() < deadline,
                "limen's debug socket never appeared; see {}",
                out.display()
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut session = Session {
            runtime,
            out,
            limen,
            metator: None,
            stubs: Vec::new(),
            debug,
            stub_bin: bin.stub.clone(),
            scenes: setup.scenes.map(Path::to_path_buf),
            env: setup.env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            starts: 0,
        };

        session.spawn_metator();
        session
    }

    /// Starts metator (again), and waits until it has bound.
    fn spawn_metator(&mut self) {
        self.starts += 1;
        let name = match self.starts {
            1 => "metator.log".to_owned(),
            n => format!("metator-{n}.log"),
        };
        let (stdout, stderr) = log(&self.out, &name);
        // `E2E_METATOR` runs another build (an installed one) in the same test.
        let program = std::env::var_os("E2E_METATOR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_metator")));
        let mut metator = command(&program, &self.runtime);
        match &self.scenes {
            Some(dir) => metator.arg("--scenes").arg(dir),
            None => metator.arg("--no-scenes"),
        };
        let metator = metator
            .env("WAYLAND_DISPLAY", format!("{SOCKET}-wm"))
            // As the session launcher sets it.
            .env("LIMEN_WM_DISPLAY", format!("{SOCKET}-wm"))
            .env(
                "METATOR_LOG",
                std::env::var("E2E_METATOR_LOG")
                    .unwrap_or_else(|_| "debug,naga=warn,wgpu_core=warn,wgpu_hal=warn".into()),
            )
            .env("PLEAMAR_NO_PORTAL", "1")
            .envs(self.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .arg("--config-dir")
            .arg(self.runtime.join("config"))
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .expect("starting metator");
        self.metator = Some(metator);
        self.wait_for("metator to bind", |s| s["wm"]["bound"] == true);
    }

    /// Ends metator with `signal`, as a crash or the soak would
    /// ([`Session::spawn_metator`] starts it again, as the session launcher
    /// does).
    fn stop_metator(&mut self, signal: i32) {
        if let Some(mut metator) = self.metator.take() {
            // SAFETY: kill(2) on a child of this process, which it has not
            // reaped yet.
            unsafe { libc::kill(metator.id() as i32, signal) };
            let _ = metator.wait();
        }
        self.wait_for("limen to let metator go", |s| s["wm"]["bound"] != true);
    }

    fn fail(&self, message: &str) -> ! {
        let tail = |name: &str| {
            let text = fs::read_to_string(self.out.join(name)).unwrap_or_default();
            let lines: Vec<&str> = text.lines().filter(|l| !l.contains("frame rendered")).collect();
            lines[lines.len().saturating_sub(30)..].join("\n")
        };
        panic!(
            "{message}\n--- metator.log ---\n{}\n--- limen.log ---\n{}",
            tail("metator.log"),
            tail("limen.log")
        );
    }

    fn debug(&mut self, request: &str) -> Value {
        writeln!(self.debug.get_mut(), "{request}").unwrap();
        let mut line = String::new();
        if self.debug.read_line(&mut line).is_err() || line.is_empty() {
            self.fail(&format!("limen stopped answering {request:?}"));
        }
        let reply: Value = serde_json::from_str(&line).unwrap();
        if reply["ok"] != true {
            self.fail(&format!("{request:?} failed: {reply}"));
        }
        reply
    }

    /// Polls until the scene is settled and `ready` holds.
    fn wait_for(&mut self, what: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let state = self.debug("state");
            if state["settled"] == true && ready(&state) {
                return state;
            }
            if let Some(metator) = &mut self.metator
                && let Ok(Some(status)) = metator.try_wait()
            {
                self.fail(&format!("metator exited ({status}) while waiting for {what}"));
            }
            if Instant::now() > deadline {
                let state = serde_json::to_string_pretty(&state).unwrap();
                self.fail(&format!("timed out waiting for {what}; last state:\n{state}"));
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn settle(&mut self) -> Value {
        self.wait_for("the scene to settle", |_| true)
    }

    fn stub(&mut self, name: &str, args: &[&str]) {
        let (stdout, stderr) = log(&self.out, &format!("stub-{name}.log"));
        let child = command(&self.stub_bin, &self.runtime)
            .env("WAYLAND_DISPLAY", SOCKET)
            .args(args)
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .expect("starting stub-client");
        self.stubs.push((name.into(), child));
    }

    /// Starts any Wayland program as a client (a terminal), killed with
    /// the session.
    fn spawn_client(&mut self, name: &str, program: &str, args: &[&str]) {
        let (stdout, stderr) = log(&self.out, &format!("client-{name}.log"));
        let child = command(Path::new(program), &self.runtime)
            .env("WAYLAND_DISPLAY", SOCKET)
            .args(args)
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .unwrap_or_else(|e| panic!("starting {program}: {e}"));
        self.stubs.push((name.into(), child));
    }

    fn open_window(&mut self, app_id: &str, color: &str) -> Value {
        self.stub(app_id, &["--window", &format!("{app_id}={color}")]);
        let id = app_id.to_owned();
        self.wait_for(&format!("{app_id} to be shown"), move |s| {
            window(s, &id).is_some_and(|w| w["visible"] == true)
        })
    }

    fn close_stub(&mut self, name: &str) {
        if let Some(i) = self.stubs.iter().position(|(n, _)| n == name) {
            let (_, mut child) = self.stubs.remove(i);
            let _ = child.kill();
            let _ = child.wait();
        }
        // A stub is a window or a layer surface (`--layer NAME=…`, whose
        // namespace is its name): both gone from limen's state. Before, a
        // layer stub was not waited for at all, and the window menu's test
        // right-clicked while limen still had the closed exclusive layer
        // (the grab refused, no menu: once under load, 2026-12-01).
        let id = name.to_owned();
        self.wait_for(&format!("{name} to go"), move |s| {
            window(s, &id).is_none()
                && !s["layers"]
                    .as_array()
                    .is_some_and(|l| l.iter().any(|l| l["namespace"] == id.as_str()))
        });
    }

    /// Super + drag with a button from one point to another.
    fn super_drag(&mut self, button: u32, from: (f64, f64), to: (f64, f64)) -> Value {
        self.debug(&format!("key {KEY_LEFTMETA} press"));
        self.debug(&format!("pointer {} {}", from.0, from.1));
        self.settle();
        self.debug(&format!("button {button} press"));
        // The pointer operation starts with the update that reports the press.
        self.settle();
        let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        self.debug(&format!("pointer {} {}", mid.0, mid.1));
        self.settle();
        self.debug(&format!("pointer {} {}", to.0, to.1));
        self.settle();
        self.debug(&format!("button {button} release"));
        self.settle();
        self.debug(&format!("key {KEY_LEFTMETA} release"));
        self.settle()
    }

    fn ipc(&self) -> Ipc {
        Ipc::connect(&self.runtime.join(format!("metator-{SOCKET}.sock")))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        for (_, child) in &mut self.stubs {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(metator) = &mut self.metator {
            let _ = metator.kill();
            let _ = metator.wait();
        }
        let _ = self.limen.kill();
        let _ = self.limen.wait();
        let _ = fs::remove_dir_all(&self.runtime);
    }
}

struct Ipc(BufReader<UnixStream>);

impl Ipc {
    fn connect(path: &Path) -> Ipc {
        let stream = UnixStream::connect(path).unwrap_or_else(|e| panic!("metator's socket {}: {e}", path.display()));
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        Ipc(BufReader::new(stream))
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.0.read_line(&mut line).expect("a line from metator");
        serde_json::from_str(&line).unwrap()
    }

    fn request(&mut self, line: &str) -> Value {
        writeln!(self.0.get_mut(), "{line}").unwrap();
        let reply = self.read();
        assert_eq!(reply["ok"], true, "{line}: {reply}");
        reply
    }

    /// Reads events until one matches.
    fn until(&mut self, what: &str, matches: impl Fn(&Value) -> bool) -> Value {
        loop {
            let event = self.read();
            if matches(&event) {
                return event;
            }
            assert!(
                event["event"].is_string(),
                "not an event while waiting for {what}: {event}"
            );
        }
    }
}

fn window<'a>(state: &'a Value, app_id: &str) -> Option<&'a Value> {
    state["windows"].as_array()?.iter().find(|w| w["app_id"] == app_id)
}

fn rect(state: &Value, app_id: &str) -> [i64; 4] {
    let r = &window(state, app_id).unwrap_or_else(|| panic!("no window {app_id}"))["rect"];
    [0, 1, 2, 3].map(|i| r[i].as_f64().unwrap().round() as i64)
}

fn content(state: &Value, app_id: &str) -> [i64; 2] {
    let c = &window(state, app_id).unwrap()["content"];
    [c[0].as_i64().unwrap(), c[1].as_i64().unwrap()]
}

fn bar_hidden(state: &Value) -> bool {
    let layers = state["layers"].as_array().unwrap();
    layers.iter().find(|l| l["namespace"] == "bar").expect("the bar")["hidden"] == true
}

#[test]
fn metator_under_limen() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!("skipping the end-to-end test against limen: {why}"));
            return;
        }
    };
    let mut s = Session::start(&bin, "e2e");

    // A 32 pixel bar: the usable area is 1280 × 688 at y 32.
    s.stub(
        "bar",
        &[
            "--layer",
            "bar=00ff00",
            "--layer-anchor",
            "top,left,right",
            "--layer-size",
            "0x32",
            "--layer-exclusive",
            "32",
        ],
    );
    s.wait_for("the bar", |st| st["output"]["usable_area"][1] == 32);
    s.open_window("a", "ff0000");
    s.open_window("b", "0000ff");

    // The shell's view.
    let mut ipc = s.ipc();
    let state = &ipc.request("state")["state"];
    assert_eq!(state["mode"], "scrolling");
    assert_eq!(state["focus"]["app_id"], "b");
    assert_eq!(
        state["outputs"][0]["usable_area"],
        serde_json::json!([0, 32, 1280, 688])
    );
    assert_eq!(state["outputs"][0]["workspaces"][0]["windows"], 2);
    let mut events = s.ipc();
    events.request("subscribe");
    assert_eq!(events.read()["event"], "state");

    // Columns of 636 in an inner area at 4: windows at 8 and 644, 628 wide.
    let st = s.settle();
    assert_eq!(rect(&st, "a"), [8, 40, 628, 672]);
    assert_eq!(rect(&st, "b"), [644, 40, 628, 672]);

    // A rule floats the dialog at its size, centred over the usable area.
    s.open_window("dialog-1", "ffff00");
    let st = s.settle();
    assert_eq!(rect(&st, "dialog-1"), [490, 276, 300, 200]);
    assert_eq!(rect(&st, "b"), [644, 40, 628, 672], "the tiled windows did not move");
    s.close_stub("dialog-1");
    let st = s.settle();
    assert!(window(&st, "b").unwrap()["focused"] == true, "focus went back to b");

    // Super + left drag b over a's left edge: b becomes the first column.
    let st = s.super_drag(BTN_LEFT, (900.0, 300.0), (40.0, 300.0));
    assert_eq!(rect(&st, "b"), [8, 40, 628, 672], "{st}");
    assert_eq!(rect(&st, "a"), [644, 40, 628, 672]);

    // Stacking: windows stay where they are; Super + drag moves exactly.
    ipc.request("action set-mode stacking");
    events.until("the mode", |e| e["event"] == "mode" && e["mode"] == "stacking");
    s.settle();
    let st = s.super_drag(BTN_LEFT, (300.0, 300.0), (400.0, 350.0));
    assert_eq!(rect(&st, "b"), [108, 90, 628, 672]);

    // Super + right drag near the bottom-right corner resizes from there;
    // the bottom edge, which ends 2 px short of the usable area's (720),
    // sticks to it (magnetic edges).
    let st = s.super_drag(BTN_RIGHT, (600.0, 650.0), (680.0, 610.0));
    assert_eq!(content(&st, "b"), [708, 630]);
    assert_eq!(&rect(&st, "b")[..2], &[108, 90]);

    // Fullscreen covers the output and hides the bar; leaving restores both.
    ipc.request("action toggle-fullscreen");
    let st = s.wait_for("b fullscreen", |st| rect(st, "b") == [0, 0, 1280, 720]);
    assert!(bar_hidden(&st));
    ipc.request("action toggle-fullscreen");
    let st = s.wait_for("b back", |st| rect(st, "b") == [108, 90, 708, 630]);
    assert!(!bar_hidden(&st));

    // Maximized: the usable area.
    ipc.request("action toggle-maximize");
    s.wait_for("b maximized", |st| rect(st, "b") == [0, 32, 1280, 688]);
    ipc.request("action toggle-maximize");
    s.wait_for("b restored", |st| rect(st, "b") == [108, 90, 708, 630]);

    // The bar learns about focus changes.
    ipc.request("action focus-right");
    let focus = events.until("focus on a", |e| e["event"] == "focus" && e["focus"]["app_id"] == "a");
    assert_eq!(
        focus["focus"]["output"],
        ipc.request("state")["state"]["outputs"][0]["name"]
    );
}

/// Kills the process whose pid is in a file, when dropped.
struct KillOnDrop(PathBuf);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Ok(pid) = fs::read_to_string(&self.0) {
            let _ = Command::new("kill").arg(pid.trim()).status();
        }
    }
}

/// A program started from the shell's socket (as from a binding) is an
/// ordinary client: it gets limen's client socket, not the window manager's,
/// and none of metator's variables, and its window opens.
#[test]
fn a_spawned_program_is_an_ordinary_client() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!("skipping the end-to-end test against limen: {why}"));
            return;
        }
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "spawn",
            limen_args: &[],
            outputs: None,
            config: CONFIG,
            scenes: None,
            files: &[],
            env: &[],
        },
    );
    let env = s.runtime.join("spawned.env");
    let pid = s.runtime.join("spawned.pid");
    let _stub = KillOnDrop(pid.clone());
    let script = format!(
        "env > '{}'; echo $$ > '{}'; exec '{}' --window spawned=ff00ff",
        env.display(),
        pid.display(),
        s.stub_bin.display()
    );
    let quoted = script.replace('\\', "\\\\").replace('"', "\\\"");
    s.ipc().request(&format!("action spawn sh -c \"{quoted}\""));
    s.wait_for("the spawned program's window", |st| {
        window(st, "spawned").is_some_and(|w| w["visible"] == true)
    });

    let text = fs::read_to_string(&env).expect("the spawned program wrote its environment");
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.contains(&format!("WAYLAND_DISPLAY={SOCKET}").as_str()), "{text}");
    let runtime = format!("XDG_RUNTIME_DIR={}", s.runtime.display());
    assert!(lines.contains(&runtime.as_str()), "{text}");
    for name in ["LIMEN_WM_DISPLAY=", "WAYLAND_SOCKET=", "METATOR_"] {
        assert!(
            !lines.iter().any(|l| l.starts_with(name)),
            "{name} reached the program:\n{text}"
        );
    }
}
