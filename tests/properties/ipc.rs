//! The shell's socket under random and hostile input (I-C1..I-C4), and the
//! tags a restarted metator reads (I-R2).

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use metator::inbox::Inbox;
use metator::ipc::{self, MAX_LINE, SUBSCRIBER_QUEUE, Server};
use metator::layout::LayoutParams;
use metator::model::{Command, Input, Mode, Model};
use metator::state_out::snapshot;
use metator::wire::{make_named_tag, parse_tag, tag_name};
use proptest::prelude::*;

use super::config;

/// A socket path of its own in a directory of its own, removed with it.
struct Place(PathBuf);

impl Place {
    fn new() -> Place {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "metator-ipc-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("a directory for the socket");
        Place(dir)
    }

    fn socket(&self) -> PathBuf {
        self.0.join("metator.sock")
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn server(place: &Place) -> (Server, Inbox, Model) {
    let inbox = Inbox::new().expect("an inbox");
    let model = Model::new(Mode::Scrolling, LayoutParams::default());
    let server =
        Server::start(&place.socket(), inbox.sender().expect("a sender"), snapshot(&model)).expect("listening");
    (server, inbox, model)
}

fn connect(place: &Place) -> UnixStream {
    let stream = UnixStream::connect(place.socket()).expect("connected");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("a timeout");
    stream
}

/// Any text, and text made of the words requests use.
fn line() -> impl Strategy<Value = String> {
    let words = prop::sample::select(vec![
        "state",
        "subscribe",
        "version",
        "action",
        "focus-workspace",
        "focus-output",
        "set-layout",
        "spawn",
        "grid",
        "DP-1",
        "0",
        "1",
        "-3",
        "99999999999999999999",
        "\"",
        "\\",
        "\"a b\"",
        "{",
        "}",
        "[",
        "\"ok\":",
        "null",
        "\u{0}",
        "\u{feff}",
        "é",
        " ",
        "\t",
    ]);
    prop_oneof![
        any::<String>(),
        prop::collection::vec(words, 0..8).prop_map(|w| w.join(" ")),
        "[ -~]{0,64}",
    ]
}

proptest! {
    #![proptest_config(config(512))]

    /// I-C1: no request line makes the parser panic.
    #[test]
    fn requests_never_panic(line in line()) {
        let _ = ipc::split_words(&line);
        let _ = ipc::parse(&line);
    }

    /// I-R2: a tag says what was written into it: the place, minimized,
    /// and a workspace's name whatever it holds.
    #[test]
    fn tags_round_trip(
        output in "[A-Za-z0-9:-]{1,12}",
        workspace in 0..100usize,
        minimized in any::<bool>(),
        name in prop::option::of(prop_oneof!["[ -~]{0,16}", Just("min".to_owned()), Just("a name=b min".to_owned())]),
    ) {
        let tag = make_named_tag(&output, workspace, minimized, name.as_deref());
        prop_assert_eq!(parse_tag(&tag), Some((output, workspace, minimized)));
        prop_assert_eq!(tag_name(&tag), name);
    }
}

proptest! {
    #![proptest_config(config(16))]

    /// I-C1 over the socket: every line gets one answer, a JSON object
    /// with `ok`, and the connection stays usable.
    #[test]
    fn every_line_gets_an_answer(lines in prop::collection::vec(line(), 1..16)) {
        let place = Place::new();
        let (_server, _inbox, _model) = server(&place);
        let mut stream = connect(&place);
        let mut reader = BufReader::new(stream.try_clone().expect("a clone"));
        for line in lines {
            // One line each; what has a newline inside is several.
            let line: String = line.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
            if line.trim().is_empty() || line.trim() == "subscribe" {
                continue;
            }
            stream.write_all(format!("{line}\n").as_bytes()).expect("written");
            let mut answer = String::new();
            reader.read_line(&mut answer).expect("an answer");
            let value: serde_json::Value = serde_json::from_str(&answer).expect("JSON");
            prop_assert!(value.get("ok").is_some(), "{} → {}", line, answer);
        }
    }
}

/// I-C4: the socket in a runtime directory of 200 characters, past the 107
/// bytes a socket address holds, is listened on and answers
/// (`metator::sockpath`): before, `metator` started without its socket there
/// and the shell could not reach it. A second metator finds it in use.
#[test]
fn the_socket_in_a_long_runtime_directory_answers() {
    let place = Place::new();
    let mut dir = place.0.clone();
    while dir.as_os_str().len() < 200 {
        dir.push("a-rather-long-runtime-directory");
    }
    std::fs::create_dir_all(&dir).expect("the long directory");
    let path = dir.join("metator-wayland-1.sock");
    assert!(path.as_os_str().len() > metator::sockpath::MAX_PATH);
    let inbox = Inbox::new().expect("an inbox");
    let model = Model::new(Mode::Scrolling, LayoutParams::default());
    let _server = Server::start(&path, inbox.sender().expect("a sender"), snapshot(&model)).expect("listening");
    let mut stream = metator::sockpath::connect(&path).expect("connected");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("a timeout");
    stream.write_all(b"version\n").expect("written");
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).expect("an answer");
    assert!(answer.contains("\"ok\":true"), "{answer}");
    let second = Server::start(&path, inbox.sender().expect("a sender"), snapshot(&model));
    assert!(second.is_err(), "a second metator took a socket in use");
}

/// I-C2: a request longer than the limit is refused and the connection
/// closed; nothing reads it whole.
#[test]
fn an_oversized_request_is_refused() {
    let place = Place::new();
    let (_server, _inbox, _model) = server(&place);
    let mut stream = connect(&place);
    let mut reader = BufReader::new(stream.try_clone().expect("a clone"));
    let writer = std::thread::spawn(move || {
        // The server stops reading; the rest may not go out.
        let chunk = vec![b'a'; 64 * 1024];
        for _ in 0..64 {
            if stream.write_all(&chunk).is_err() {
                break;
            }
        }
    });
    let mut answer = String::new();
    reader.read_line(&mut answer).expect("an answer");
    assert!(answer.contains("longer than"), "{answer}");
    let mut rest = Vec::new();
    let _ = reader.read_to_end(&mut rest);
    assert!(rest.is_empty(), "the connection is closed");
    writer.join().expect("the writer");
    // A line just under the limit is still a request (an unknown one).
    let mut stream = connect(&place);
    let mut reader = BufReader::new(stream.try_clone().expect("a clone"));
    let long = "x".repeat(MAX_LINE - 1);
    stream.write_all(format!("{long}\n").as_bytes()).expect("written");
    let mut answer = String::new();
    reader.read_line(&mut answer).expect("an answer");
    assert!(
        answer.contains("unknown request"),
        "{}",
        &answer[..answer.len().min(120)]
    );
}

/// I-C3: a subscriber that never reads holds up neither publishing nor
/// memory: it is dropped once its queue is full, and its connection ends.
#[test]
fn a_stuck_subscriber_never_blocks_the_window_manager() {
    let place = Place::new();
    let (server, _inbox, mut model) = server(&place);
    // Windows, so every event is long and the socket's buffer fills.
    model.apply(Input::OutputAdded {
        id: metator::model::OutputId(1),
        key: "DP-1".into(),
        area: metator::geom::IRect::new(0, 0, 1920, 1080),
    });
    for n in 1..=40 {
        model.apply(Input::WindowOpened {
            id: metator::model::WindowId(n),
            info: metator::model::WindowInfo {
                identifier: Some(format!("window-{n}")),
                app_id: Some("org.example.SomeLongApplicationName".into()),
                title: Some("A long enough title for an event line to be long".into()),
                ..Default::default()
            },
        });
    }
    model.targets();
    let mut stuck = connect(&place);
    stuck.write_all(b"subscribe\n").expect("subscribed");
    // A subscriber that reads, to see that the others keep theirs.
    let mut live = connect(&place);
    live.write_all(b"subscribe\n").expect("subscribed");
    let reading = std::thread::spawn(move || BufReader::new(live).lines().map_while(Result::ok).count());
    std::thread::sleep(Duration::from_millis(100));

    let started = Instant::now();
    let mut slowest = Duration::ZERO;
    let n = 4 * SUBSCRIBER_QUEUE;
    for i in 0..n {
        model.apply(Input::Command(Command::ToggleMode));
        model.targets();
        let t = Instant::now();
        server.publish(snapshot(&model));
        slowest = slowest.max(t.elapsed());
        if i % 64 == 0 {
            // Room for the reader.
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(slowest < Duration::from_millis(250), "a publish took {slowest:?}");
    assert!(started.elapsed() < Duration::from_secs(30));

    // The stuck one: what was queued for it at most, then the end.
    let mut seen = 0usize;
    let mut reader = BufReader::new(stuck);
    let mut buf = String::new();
    loop {
        buf.clear();
        match reader.read_line(&mut buf) {
            Ok(0) => break,
            Ok(_) => seen += 1,
            Err(e) => panic!("the stuck subscriber's connection did not end: {e}"),
        }
    }
    assert!(
        seen <= SUBSCRIBER_QUEUE + 64,
        "{seen} lines for a subscriber that read none"
    );
    assert!(seen < n, "it was dropped");
    drop(server);
    let read = reading.join().expect("the reader");
    assert!(read >= n, "the reading subscriber got {read} lines of {n} updates");
}

/// A program a plugin started (it carries `VICTI_PLUGIN_ID`, which a plugin's
/// programs cannot shed) that finds the socket anyway: `metator msg` run as
/// such a program reads the state without a secret window's title, its
/// changes the same, and may move the view; it may not start a program,
/// run script code, reserve space or close a window. The same program
/// without the variable (the person's) is told everything.
#[test]
fn a_plugins_program_reads_no_secret_title_and_starts_nothing() {
    let place = Place::new();
    let (server, inbox, mut model) = server(&place);
    model.apply(Input::OutputAdded {
        id: metator::model::OutputId(1),
        key: "DP-1".into(),
        area: metator::geom::IRect::new(0, 0, 1920, 1080),
    });
    let open = |model: &mut Model, n: u64, app: &str, title: &str| {
        model.apply(Input::WindowOpened {
            id: metator::model::WindowId(n),
            info: metator::model::WindowInfo {
                identifier: Some(format!("window-{n}")),
                app_id: Some(app.into()),
                title: Some(title.into()),
                ..Default::default()
            },
        });
    };
    open(&mut model, 1, "org.example.Notes", "Shopping list");
    // A password prompt: secret whatever the rules say.
    open(&mut model, 2, "pinentry-qt", "PIN for the bank 4711");
    model.targets();
    server.publish(snapshot(&model));
    let msg = |plugin: Option<&str>, words: &[&str]| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_metator"));
        c.arg("msg")
            .args(words)
            .env_clear()
            .env("METATOR_SOCKET", place.socket());
        if let Some(p) = plugin {
            c.env("VICTI_PLUGIN_ID", p);
        }
        let out = c.output().expect("metator msg runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr),
        )
    };
    let (ok, mine) = msg(None, &["state"]);
    assert!(ok && mine.contains("4711") && mine.contains("Shopping list"), "{mine}");
    let (ok, theirs) = msg(Some("org.example.plugin"), &["state"]);
    assert!(ok, "{theirs}");
    assert!(!theirs.contains("4711") && theirs.contains("Shopping list"), "{theirs}");
    assert!(theirs.contains("pinentry-qt"), "its program is still said: {theirs}");

    // Its changes: the prompt's title changed, then the focus moved.
    let mut sub = std::process::Command::new(env!("CARGO_BIN_EXE_metator"))
        .args(["msg", "subscribe"])
        .env_clear()
        .env("METATOR_SOCKET", place.socket())
        .env("VICTI_PLUGIN_ID", "org.example.plugin")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("a subscriber");
    let lines = BufReader::new(sub.stdout.take().expect("its output"));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for l in lines.lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    let first = rx.recv_timeout(Duration::from_secs(20)).expect("the state");
    assert!(first.contains("Shopping list") && !first.contains("4711"), "{first}");
    model.apply(Input::WindowInfo {
        id: metator::model::WindowId(2),
        info: metator::model::WindowInfo {
            identifier: Some("window-2".into()),
            app_id: Some("pinentry-qt".into()),
            title: Some("PIN for the bank 4711, second try".into()),
            ..Default::default()
        },
    });
    // And the focus goes to the notes: an event it is told, the prompt's
    // title not in it.
    model.apply(Input::WindowClicked {
        id: metator::model::WindowId(1),
    });
    model.targets();
    server.publish(snapshot(&model));
    let mut heard = String::new();
    while let Ok(l) = rx.recv_timeout(Duration::from_millis(1500)) {
        heard.push_str(&l);
        heard.push('\n');
    }
    let _ = sub.kill();
    let _ = sub.wait();
    assert!(heard.contains("\"focus\""), "{heard}");
    assert!(!heard.contains("4711"), "a secret title in an event: {heard}");

    // What it may not ask.
    for words in [
        &["action", "spawn", "touch", "/tmp/metator-plugin-spawned"][..],
        &["action", "close-window"][..],
        &["action", "toggle-fullscreen"][..],
        &["script", "eval", "return 1"][..],
        &["set-struts", "x", "*", "500", "0", "0", "0"][..],
        &["set-palette", "reset"][..],
    ] {
        let (ok, said) = msg(Some("org.example.plugin"), words);
        assert!(!ok && said.contains("refused"), "{words:?}: {said}");
    }
    // What it may: move the view.
    let (ok, said) = msg(Some("org.example.plugin"), &["action", "focus-left"]);
    assert!(ok, "{said}");
    drop(inbox);
}

/// A plugin's program (one the approval says can do anything) that forks
/// twice so its parents exit, leaves its session, clears its environment
/// and only then asks: still the plugin's, by the box every program a
/// plugin starts runs in. It closes no window and reads no secret title.
#[cfg(target_os = "linux")]
#[test]
fn a_plugins_program_that_leaves_its_parents_is_still_the_plugins() {
    let place = Place::new();
    let (server, _inbox, mut model) = server(&place);
    model.apply(Input::OutputAdded {
        id: metator::model::OutputId(1),
        key: "DP-1".into(),
        area: metator::geom::IRect::new(0, 0, 1920, 1080),
    });
    for (n, app, title) in [
        (1, "org.example.Notes", "Shopping list"),
        (2, "pinentry-qt", "PIN for the bank 4711"),
    ] {
        model.apply(Input::WindowOpened {
            id: metator::model::WindowId(n),
            info: metator::model::WindowInfo {
                identifier: Some(format!("window-{n}")),
                app_id: Some(app.into()),
                title: Some(title.into()),
                ..Default::default()
            },
        });
    }
    model.targets();
    server.publish(snapshot(&model));
    let said = place.0.join("said");
    let inner = format!(
        "METATOR_SOCKET={socket} {metator} msg action close-window > {said}.close 2>&1; \
         METATOR_SOCKET={socket} {metator} msg state > {said}.state 2>&1; cat /proc/self/environ > {said}.env; echo done > {said}.done",
        socket = place.socket().display(),
        metator = env!("CARGO_BIN_EXE_metator"),
        said = said.display(),
    );
    let script = format!("( setsid sh -c 'sleep 0.3; exec env -i /bin/sh -c \"{inner}\"' & ) ; exit 0");
    let mut c = std::process::Command::new("/bin/sh");
    c.args(["-c", &script])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("VICTI_PLUGIN_ID", "org.example.plugin");
    victi_config::run::boxed(&mut c);
    let mut anchor = c.spawn().expect("the plugin's program starts");
    let read = |ext: &str| std::fs::read_to_string(format!("{}.{ext}", said.display())).unwrap_or_default();
    let until = Instant::now() + Duration::from_secs(20);
    while read("done").is_empty() {
        assert!(Instant::now() < until, "the orphan asked nothing");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !read("env").contains("VICTI_PLUGIN_ID"),
        "it shed the mark: {}",
        read("env")
    );
    assert!(read("close").contains("refused"), "{}", read("close"));
    let state = read("state");
    assert!(state.contains("Shopping list") && !state.contains("4711"), "{state}");
    anchor.kill().ok();
    anchor.wait().ok();
}
