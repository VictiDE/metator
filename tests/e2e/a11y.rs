//! What the window manager's scenes are to assistive technologies (AT-SPI),
//! and the text scaena makes for its keys with limen's keymap, under the
//! real headless limen.
//!
//! The AT-SPI test runs on a private session bus with AT-SPI's bus launcher
//! on it (never the user's buses), as scaena's `tests/embed_limen.rs` does,
//! and reads the bus with `atspi.py` (python3 with gi's Atspi). Without
//! those it says it was skipped and passes.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::frames::{KEY_ESC, KEY_LEFTALT, KEY_TAB, frame_of, setup};
use super::{Session, Setup, window};

/// A private session bus with AT-SPI's bus launcher on it and assistive
/// technologies turned on.
struct Buses {
    address: String,
    runtime: PathBuf,
    groups: Vec<Child>,
}

impl Buses {
    fn start(name: &str) -> Option<Buses> {
        let atspi = Command::new("python3")
            .args(["-I", "-c", "import gi; gi.require_version('Atspi', '2.0')"])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|st| st.success());
        let launcher = ["/usr/lib/at-spi-bus-launcher", "/usr/libexec/at-spi-bus-launcher"]
            .into_iter()
            .map(Path::new)
            .find(|p| p.is_file())
            .filter(|_| atspi)?;
        let runtime = PathBuf::from(format!("/tmp/metator-e2e-buses-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&runtime);
        std::fs::create_dir_all(&runtime).ok()?;
        std::fs::set_permissions(&runtime, std::os::unix::fs::PermissionsExt::from_mode(0o700)).ok()?;
        let quiet = |c: &mut Command| {
            c.env("XDG_RUNTIME_DIR", &runtime)
                .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("DISPLAY");
            std::os::unix::process::CommandExt::process_group(c, 0);
        };
        let mut c = Command::new("dbus-daemon");
        c.args(["--session", "--nofork", "--print-address=1"])
            .arg(format!("--address=unix:path={}", runtime.join("session-bus").display()))
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        quiet(&mut c);
        let mut daemon = super::children::die_with_test(&mut c).spawn().ok()?;
        let mut line = String::new();
        BufReader::new(daemon.stdout.take()?).read_line(&mut line).ok()?;
        let mut buses = Buses {
            address: line.trim().to_owned(),
            runtime: runtime.clone(),
            groups: vec![daemon],
        };
        let mut c = Command::new(launcher);
        c.arg("--launch-immediately")
            .env("DBUS_SESSION_BUS_ADDRESS", &buses.address)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        quiet(&mut c);
        buses.groups.push(super::children::die_with_test(&mut c).spawn().ok()?);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !buses
            .gdbus(&[
                "--dest",
                "org.freedesktop.DBus",
                "--object-path",
                "/org/freedesktop/DBus",
                "--method",
                "org.freedesktop.DBus.NameHasOwner",
                "org.a11y.Bus",
            ])
            .contains("true")
        {
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        buses.gdbus(&[
            "--dest",
            "org.a11y.Bus",
            "--object-path",
            "/org/a11y/bus",
            "--method",
            "org.freedesktop.DBus.Properties.Set",
            "org.a11y.Status",
            "IsEnabled",
            "<true>",
        ]);
        Some(buses)
    }

    fn gdbus(&self, args: &[&str]) -> String {
        Command::new("gdbus")
            .args(["call", "--address", &self.address])
            .args(args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    }

    /// `atspi.py` with these arguments, on these buses.
    fn client(&self, args: &[&str]) -> Command {
        let mut c = Command::new("python3");
        super::children::die_with_test(&mut c);
        c.arg("-I")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/e2e/atspi.py"))
            .args(args)
            .env("DBUS_SESSION_BUS_ADDRESS", &self.address)
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env_remove("AT_SPI_BUS_ADDRESS")
            // No GVFS daemons started on the private bus for the client.
            .env("GIO_USE_VFS", "local")
            .env("GVFS_DISABLE_FUSE", "1")
            .stderr(Stdio::null());
        c
    }

    fn lines(&self, args: &[&str]) -> Vec<Value> {
        let Ok(out) = self.client(args).output() else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// metator's windows on the bus.
    fn windows(&self) -> Vec<String> {
        self.lines(&["metator", "windows"])
            .iter()
            .filter_map(|w| w["name"].as_str().map(str::to_owned))
            .collect()
    }

    /// An event listener registered, as a screen reader has from its start:
    /// lazy windows are on the bus only while one is.
    fn listen(&self) -> Option<Child> {
        let mut c = self.client(&["metator", "listen"]);
        c.stdout(Stdio::piped());
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let mut child = c.spawn().ok()?;
        let mut line = String::new();
        BufReader::new(child.stdout.take()?).read_line(&mut line).ok()?;
        line.contains("listening").then_some(child)
    }

    /// An event listener that also says every node that gets the focus, as
    /// a screen reader hears it: (name, role) as they come.
    fn follow(&self) -> Option<(Ended, std::sync::mpsc::Receiver<(String, String)>)> {
        let mut c = self.client(&["metator", "follow"]);
        c.stdout(Stdio::piped());
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let mut child = c.spawn().ok()?;
        let mut out = BufReader::new(child.stdout.take()?);
        let mut line = String::new();
        out.read_line(&mut line).ok()?;
        if !line.contains("listening") {
            return None;
        }
        let (send, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in out.lines() {
                let Ok(line) = line else { break };
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    let name = v["name"].as_str().unwrap_or("").to_owned();
                    let role = v["role"].as_str().unwrap_or("").to_owned();
                    if send.send((name, role)).is_err() {
                        break;
                    }
                }
            }
        });
        Some((Ended(child), heard))
    }

    /// The nodes of a window, read until `ready` holds (or the timeout).
    fn tree_until(&self, window: &str, ready: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let nodes = self.lines(&[window, "tree"]);
            if ready(&nodes) || Instant::now() > deadline {
                return nodes;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Waits until metator has a window of this name on the bus.
    fn wait_window(&self, name: &str) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let windows = self.windows();
            if windows.iter().any(|w| w == name) {
                return windows;
            }
            assert!(Instant::now() < deadline, "no window «{name}» on the bus: {windows:?}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Drop for Buses {
    /// Each started in a process group of its own: the group goes, with
    /// whatever the buses started (the accessibility bus, its registry).
    fn drop(&mut self) {
        for c in self.groups.iter_mut().rev() {
            // SAFETY: a signal to a process group we started.
            unsafe { libc::kill(-(c.id() as i32), libc::SIGTERM) };
            let _ = c.wait();
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while std::fs::remove_dir_all(&self.runtime).is_err() && self.runtime.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// A child of ours (the listener), ended with its process group when it
/// goes, also when the test fails.
struct Ended(Child);

impl Drop for Ended {
    fn drop(&mut self) {
        // SAFETY: a signal to a process group we started.
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGTERM) };
        let _ = self.0.wait();
    }
}

fn show(nodes: &[Value]) {
    for n in nodes {
        eprintln!(
            "{}{} «{}» screen {} {}",
            "  ".repeat(n["depth"].as_u64().unwrap_or(0) as usize),
            n["role"].as_str().unwrap_or(""),
            n["name"].as_str().unwrap_or(""),
            n["screen"],
            n["states"]
        );
    }
}

fn numbers(v: &Value) -> Vec<i64> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

/// A window's frame is a window of metator's on AT-SPI, "frame of" its
/// title, holding its buttons by name (Close, Maximize, Minimize) where the
/// frame shows them on the screen; Close pressed over AT-SPI closes the
/// window. The overview is a window "Overview" whose items are the windows
/// on screen by title and whose tabs are the workspaces. Frames are lazy: on the bus only while an assistive technology
/// listens.
#[test]
fn frames_and_the_overview_are_read_and_pressed_over_at_spi() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let Some(buses) = Buses::start("atspi") else {
        crate::skip::skipped(format_args!(
            "skipped: no dbus-daemon, at-spi-bus-launcher or python3 with Atspi here"
        ));
        return;
    };
    let bus = buses.address.clone();
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "atspi",
            limen_args: &[],
            outputs: None,
            // A free window has a title bar with its buttons (a tiled one
            // only a border).
            config: "[[rules]]\napp_id = \"a\"\nfloating = true\nsize = [400, 300]\n",
            scenes: Some(&scenes),
            files: &[],
            env: &[
                ("DBUS_SESSION_BUS_ADDRESS", &bus),
                ("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent"),
            ],
        },
    );
    s.open_window("a", "c84040");
    s.open_window("b", "4060c8");
    s.wait_for("the frames", |st| {
        frame_of(st, "a").is_some() && frame_of(st, "b").is_some()
    });
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        !buses.windows().iter().any(|w| w.starts_with("frame of")),
        "lazy frames are on the bus with nobody listening: {:?}",
        buses.windows()
    );

    let listener = Ended(buses.listen().expect("an event listener"));
    let windows = buses.wait_window("frame of stub a");
    eprintln!("windows: {windows:?}");
    assert!(windows.iter().any(|w| w == "frame of stub b"), "{windows:?}");
    let nodes = buses.tree_until("frame of stub a", |n| {
        n.iter().any(|n| n["name"] == "Close") && n.iter().any(|n| n["screen"].is_array())
    });
    show(&nodes);
    assert_eq!(
        nodes.first().map(|n| n["role"].clone()),
        Some(Value::from("frame")),
        "{nodes:?}"
    );
    for name in ["Close", "Maximize", "Minimize"] {
        let b = nodes
            .iter()
            .find(|n| n["name"] == name)
            .unwrap_or_else(|| panic!("no {name} button: {nodes:?}"));
        assert!(b["role"] == "button" || b["role"] == "push button", "{b}");
    }
    // On the screen where limen shows the frame: the content's corner plus
    // the decoration's offset, as the box in the frame says.
    let st = s.settle();
    let close = nodes.iter().find(|n| n["name"] == "Close").unwrap();
    let (screen, local) = (numbers(&close["screen"]), numbers(&close["window"]));
    let w = window(&st, "a").unwrap();
    let ([dx, dy], _) = frame_of(&st, "a").unwrap();
    let at = (
        w["rect"][0].as_f64().unwrap().round() as i64 + dx,
        w["rect"][1].as_f64().unwrap().round() as i64 + dy,
    );
    assert!(
        (screen[0] - local[0] - at.0).abs() <= 1 && (screen[1] - local[1] - at.1).abs() <= 1,
        "the close button on the screen {screen:?}, in the frame {local:?}; the frame is at {at:?}"
    );
    // Pressed through AT-SPI: the frame asks metator to close the window.
    let out = buses.client(&["frame of stub a", "press", "Close"]).output().unwrap();
    eprintln!("{}", String::from_utf8_lossy(&out.stdout));
    s.wait_for("a closed", |st| window(st, "a").is_none());
    let deadline = Instant::now() + Duration::from_secs(20);
    while buses.windows().iter().any(|w| w == "frame of stub a") {
        assert!(Instant::now() < deadline, "the closed window's frame stays on the bus");
        std::thread::sleep(Duration::from_millis(200));
    }

    // The overview: its windows by title.
    let mut ipc = s.ipc();
    ipc.request("action toggle-overview");
    s.wait_for("the overview", |st| {
        super::frames::shells(st) >= super::frames::zoom_shells(1, 2)
    });
    buses.wait_window("Overview");
    let item = |n: &Value| n["name"] == "stub b" && (n["role"] == "list item" || n["role"] == "menu item");
    let nodes = buses.tree_until("Overview", |n| n.iter().any(item));
    show(&nodes);
    assert!(nodes.iter().any(item), "no item for b: {nodes:?}");
    assert!(
        nodes
            .iter()
            .any(|n| n["name"] == "Workspace 1" && n["role"] == "page tab"),
        "no workspace pill: {nodes:?}"
    );
    s.key(KEY_ESC, true);
    s.key(KEY_ESC, false);
    s.wait_for("the overview left", |st| super::frames::shells(st) == 0);
    drop(listener);
}

/// The node of a window AT-SPI says has the focus, read until it is named
/// `name` (or the timeout): its name.
fn focused_node(buses: &Buses, window: &str, name: impl Fn(&str) -> bool) -> Option<String> {
    let focused = |n: &Value| {
        n["states"].as_array().is_some_and(|s| s.iter().any(|s| s == "focused"))
            && n["depth"].as_u64().is_some_and(|d| d > 0)
    };
    let nodes = buses.tree_until(window, |nodes| {
        nodes
            .iter()
            .any(|n| focused(n) && n["name"].as_str().is_some_and(&name))
    });
    let found = nodes
        .iter()
        .find(|n| focused(n))
        .and_then(|n| n["name"].as_str())
        .map(str::to_owned);
    if !found.as_deref().is_some_and(&name) {
        show(&nodes);
    }
    found
}

/// Waits until the screen reader heard the focus go to a node named
/// `name`, and says what it heard meanwhile.
fn heard(from: &std::sync::mpsc::Receiver<(String, String)>, name: &str) -> Result<(), Vec<(String, String)>> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut all = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match from.recv_timeout(left) {
            Ok(event) => {
                let found = event.0 == name;
                all.push(event);
                if found {
                    return Ok(());
                }
            }
            Err(_) => break,
        }
    }
    Err(all)
}

const KEY_HOME: u32 = 102;
const KEY_UP: u32 = 103;
const KEY_END: u32 = 107;
const KEY_DOWN: u32 = 108;

/// metator keeps the selection of the switcher, the overview and the
/// window menu itself (it decides what a released Alt, Return or a click
/// picks), and says where it is to AT-SPI as it moves
/// (`Instance::set_focus`): the switcher's selected window, the overview's
/// selected window, the menu's selected row are the focused node of their
/// window on the bus, and a screen reader hears the focus go there.
#[test]
fn the_switcher_the_overview_and_the_menu_say_where_their_selection_is() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let Some(buses) = Buses::start("a11y-focus") else {
        crate::skip::skipped(format_args!(
            "skipped: no dbus-daemon, at-spi-bus-launcher or python3 with Atspi here"
        ));
        return;
    };
    let bus = buses.address.clone();
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "a11y-focus",
            limen_args: &[],
            outputs: None,
            // Free windows have title bars, for the menu's right click.
            config: "[[rules]]\napp_id = \"*\"\nfloating = true\nsize = [360, 240]\n",
            scenes: Some(&scenes),
            files: &[],
            env: &[
                ("DBUS_SESSION_BUS_ADDRESS", &bus),
                ("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent"),
            ],
        },
    );
    for (app, colour) in [("a", "c84040"), ("b", "40c860"), ("c", "4060c8")] {
        s.open_window(app, colour);
    }
    s.wait_for("c focused and framed", |st| {
        window(st, "c").is_some_and(|w| w["focused"] == true) && frame_of(st, "c").is_some()
    });
    let (_follower, events) = buses.follow().expect("a screen reader's listener");

    // The switcher: the window before the focused one is selected (b),
    // then Tab moves the selection to a, then on round to c.
    s.key(KEY_LEFTALT, true);
    tap(&mut s, KEY_TAB);
    s.wait_for("the switcher", |st| super::frames::shells(st) >= 1);
    buses.wait_window("Switch windows");
    let stub = |id: &'static str| move |n: &str| n == format!("stub {id}");
    assert_eq!(
        focused_node(&buses, "Switch windows", stub("b")).as_deref(),
        Some("stub b"),
        "the switcher's selection"
    );
    heard(&events, "stub b").unwrap_or_else(|h| panic!("the screen reader heard {h:?}, not stub b"));
    tap(&mut s, KEY_TAB);
    assert_eq!(
        focused_node(&buses, "Switch windows", stub("a")).as_deref(),
        Some("stub a"),
        "the switcher's selection after Tab"
    );
    heard(&events, "stub a").unwrap_or_else(|h| panic!("the screen reader heard {h:?}, not stub a"));
    // Back to c and let go: c stays focused.
    tap(&mut s, KEY_TAB);
    assert_eq!(
        focused_node(&buses, "Switch windows", stub("c")).as_deref(),
        Some("stub c")
    );
    s.key(KEY_LEFTALT, false);
    s.wait_for("the switcher gone, c focused", |st| {
        super::frames::shells(st) == 0 && window(st, "c").is_some_and(|w| w["focused"] == true)
    });

    // The overview: the focused window is selected; the arrows move it.
    s.ipc().request("action toggle-overview");
    s.wait_for("the overview", |st| {
        super::frames::shells(st) >= super::frames::zoom_shells(1, 2) && super::frames::shell_focused(st)
    });
    buses.wait_window("Overview");
    assert_eq!(
        focused_node(&buses, "Overview", stub("c")).as_deref(),
        Some("stub c"),
        "the overview's selection"
    );
    // An arrow moves it as the same key does outside: these free windows
    // lie over one another, so Down goes to the next window below if there
    // is one, else to the empty workspace below, whose tab is selected.
    let moved = |n: &str| n != "stub c" && (n.starts_with("stub ") || n.starts_with("Workspace "));
    tap(&mut s, KEY_DOWN);
    let other = focused_node(&buses, "Overview", moved)
        .filter(|n| moved(n))
        .expect("the overview's selection moved by an arrow");
    heard(&events, &other).unwrap_or_else(|h| panic!("the screen reader heard {h:?}, not {other}"));
    // Up again: back to c, which leaving keeps focused.
    tap(&mut s, KEY_UP);
    assert_eq!(
        focused_node(&buses, "Overview", stub("c")).as_deref(),
        Some("stub c"),
        "the overview's selection back on c"
    );
    tap(&mut s, KEY_ESC);
    s.wait_for("the overview left", |st| super::frames::shells(st) == 0);

    // The window menu: End selects its last row (Close), Home the first
    // (Minimize), Down the next, Up back.
    let st = s.settle();
    let focused_app = ["a", "b", "c"]
        .into_iter()
        .find(|a| window(&st, a).is_some_and(|w| w["focused"] == true))
        .expect("a focused window");
    let at = super::frames::title(&st, focused_app);
    s.click(at, super::BTN_RIGHT);
    s.wait_for("the menu", |st| super::frames::menu_popup(st, focused_app).is_some());
    buses.wait_window("Window menu");
    tap(&mut s, KEY_END);
    assert_eq!(
        focused_node(&buses, "Window menu", |n| n == "Close").as_deref(),
        Some("Close"),
        "the menu's selection after End"
    );
    heard(&events, "Close").unwrap_or_else(|h| panic!("the screen reader heard {h:?}, not Close"));
    tap(&mut s, KEY_HOME);
    assert_eq!(
        focused_node(&buses, "Window menu", |n| n == "Minimize").as_deref(),
        Some("Minimize")
    );
    tap(&mut s, KEY_DOWN);
    let second = focused_node(&buses, "Window menu", |n| {
        n != "Minimize" && n != "Close" && !n.is_empty()
    })
    .expect("the second row focused");
    tap(&mut s, KEY_UP);
    assert_eq!(
        focused_node(&buses, "Window menu", |n| n == "Minimize").as_deref(),
        Some("Minimize"),
        "back from {second}"
    );
    tap(&mut s, KEY_ESC);
    s.wait_for("the menu closed", |st| {
        super::frames::menu_popup(st, focused_app).is_none()
    });
}

/// limen's keymap in a private configuration folder.
fn keymap_dir(name: &str, layout: &str, variant: &str) -> PathBuf {
    let dir = PathBuf::from(format!("/tmp/metator-e2e-keys-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!("[input.keyboard]\nlayout = \"{layout}\"\nvariant = \"{variant}\"\n"),
    )
    .unwrap();
    dir
}

/// How many windows of the program are drawn.
fn shown_of(st: &Value, app_id: &str) -> usize {
    st["windows"].as_array().map_or(0, |w| {
        w.iter()
            .filter(|w| w["app_id"] == app_id && w["visible"] == true)
            .count()
    })
}

fn tap(s: &mut Session, code: u32) {
    s.key(code, true);
    s.key(code, false);
    s.settle();
}

/// Typing into the filter of a program's overview (the dock's Show All
/// Windows; the overview of every workspace has none, typing leaves it)
/// with limen's keymap: on US international a dead acute and an e type one
/// é; on a Russian layout the keys type Cyrillic. Two windows of a program
/// named so: what was typed keeps them, a key more that is in neither name
/// hides them, Backspace brings them back only if what is left is the name.
#[test]
fn the_overview_filter_takes_composed_and_non_latin_text() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    const KEY_Q: u32 = 16;
    const KEY_BACKSPACE: u32 = 14;
    for (name, layout, variant, app, keys) in [
        // ' then e: é.
        ("keys-intl", "us", "intl", "café", &[40u32, 18][..]),
        // L, J, V: д, о, м.
        ("keys-ru", "ru", "", "дом", &[38, 36, 47][..]),
    ] {
        let dir = keymap_dir(name, layout, variant);
        let cfg = dir.to_string_lossy().into_owned();
        let mut s = Session::start_with(
            &bin,
            Setup {
                name,
                limen_args: &["--config-dir", &cfg],
                outputs: None,
                config: "",
                scenes: Some(&scenes),
                files: &[],
                env: &[],
            },
        );
        let window = format!("{app}=c84040");
        s.stub("one", &["--window", &window]);
        let window = format!("{app}=4060c8");
        s.stub("two", &["--window", &window]);
        let both = move |st: &Value| shown_of(st, app) == 2;
        s.wait_for("both windows", both);
        let mut ipc = s.ipc();
        let reply = ipc.request(&format!("action overview --app {app}"));
        assert_eq!(reply["overview"], "open", "{reply}");
        s.wait_for("the overview", |st| {
            super::frames::shells(st) == 2
                && super::frames::shells_shown(st)
                && super::frames::shell_focused(st)
                && both(st)
        });
        for code in keys {
            tap(&mut s, *code);
        }
        tap(&mut s, KEY_Q);
        s.wait_for("none for a key more", |st| shown_of(st, app) == 0);
        tap(&mut s, KEY_BACKSPACE);
        s.wait_for(&format!("both again: the filter is {app}"), both);
        let log = std::fs::read_to_string(s.out.join("metator.log")).unwrap_or_default();
        assert!(!log.contains("no text from keys"), "{log}");
        s.picture(&format!("{name}-filter"));
        // Escape clears the filter: both stay.
        tap(&mut s, KEY_ESC);
        s.wait_for("both after Escape", both);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
