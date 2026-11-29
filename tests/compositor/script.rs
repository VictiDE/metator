//! Scripts in the whole of metator against the fake compositor: their key
//! bindings registered (and the configuration's winning a chord both
//! bind), a binding pressed, a scripted layout chosen from the socket, a
//! hook placing a new window, `script ...` requests and a script's action
//! on the socket, the `script` events.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use serde_json::Value;
use victi_config::MetatorConfig;

use super::features::socket_path;
use super::*;

const KEY_G: u32 = 0x67;

const SCRIPT: &str = r#"
metator.bind("Super+G", function() metator.spawn("from-a-binding") end)
-- metator.toml binds Super+Q (close-window): it wins.
metator.bind("Super+Q", function() metator.spawn("never") end)
metator.action("gather", function(word) metator.spawn("gathered", word) end)
metator.layout("row", function(ctx)
    local a, n, out = ctx.area, ctx.count, {}
    for i = 1, n do out[i] = { x = a.x + a.w / n * (i - 1), y = a.y, w = a.w / n, h = a.h } end
    return out
end)
metator.on("window-opened", function(ev)
    if ev.window.app_id == "mail" then metator.move_to_workspace(ev.window, 2) end
end)
"#;

struct Client(BufReader<UnixStream>);

impl Client {
    fn connect(path: &std::path::Path) -> Client {
        let stream = UnixStream::connect(path).expect("metator's socket answers");
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        Client(BufReader::new(stream))
    }

    fn send(&mut self, line: &str) {
        writeln!(self.0.get_mut(), "{line}").unwrap();
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.0.read_line(&mut line).expect("a line from metator");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line:?}"))
    }

    fn request(&mut self, line: &str) -> Value {
        self.send(line);
        self.read()
    }
}

#[test]
fn scripts_bind_keys_answer_the_socket_and_place_windows() {
    let path = socket_path("script");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| {
        o.ipc_socket = Some(socket);
        o.script_texts = vec![("keys".into(), SCRIPT.into())];
    });
    let mut events = Client::connect(&path);
    assert_eq!(events.request("subscribe")["ok"], true);
    desktop(&mut h);
    h.add_window("w1");
    let log = h.update();
    assert_eq!(
        count(&log, |r| *r == Req::NewBinding(KEY_G, SUPER)),
        1,
        "the script's chord"
    );
    assert_eq!(
        count(&log, |r| *r == Req::NewBinding(KEY_Q, SUPER)),
        1,
        "the configuration's only"
    );

    // The socket heard that the configuration won Super+Q.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let e = events.read();
        if e["event"] == "script" && e["level"] == "warning" {
            assert!(e["message"].as_str().unwrap().contains("Super+Q"), "{e}");
            break;
        }
        assert!(Instant::now() < deadline, "no warning about Super+Q");
    }

    h.press(KEY_G, SUPER);
    h.update();
    assert_eq!(h.spawned.lock().unwrap().as_slice(), [vec![s("from-a-binding")]]);
    h.press(KEY_Q, SUPER);
    let log = h.update();
    assert!(log.contains(&Req::Close(s("w1"))), "Super+Q is still close-window");
    assert_eq!(h.spawned.lock().unwrap().len(), 1);

    let mut ipc = Client::connect(&path);
    let list = ipc.request("script list");
    assert_eq!(list["ok"], true, "{list}");
    assert_eq!(list["scripts"][0]["name"], "keys");
    assert_eq!(list["scripts"][0]["status"], "running");
    assert_eq!(list["scripts"][0]["layouts"], serde_json::json!(["row"]));
    let off = ipc.request("script eval return 1");
    assert_eq!(off["ok"], false);
    assert!(off["error"].as_str().unwrap().contains("eval is off"), "{off}");
    let unknown = ipc.request("action no-such-thing");
    assert_eq!(unknown["ok"], false);
    assert!(
        unknown["error"].as_str().unwrap().contains("unknown action"),
        "{unknown}"
    );
    assert_eq!(ipc.request("script frobnicate")["ok"], false);

    // A script's action: answered once the update that runs it is done.
    let dirty = h.fake.dirty_requests;
    ipc.send("action gather now");
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    h.update();
    assert_eq!(ipc.read()["ok"], true);
    assert_eq!(h.spawned.lock().unwrap()[1], [s("gathered"), s("now")]);

    // A scripted layout from the socket, like a built-in one.
    h.add_window("w2");
    h.add_window("w3");
    h.update();
    let state = ipc.request("state");
    assert!(
        state["state"]["layouts"]
            .as_array()
            .unwrap()
            .contains(&Value::from("row")),
        "{state}"
    );
    let dirty = h.fake.dirty_requests;
    assert_eq!(ipc.request("action set-layout row")["ok"], true);
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    let log = h.update();
    // Thirds of the usable area, gaps of 8 (columns had them 948 wide).
    assert!(log.contains(&Req::Propose(s("w2"), 630, 1024)), "{log:#?}");
    assert_eq!(position(&log, "w2"), Some((645, 48)));
    assert_eq!(ipc.request("state")["state"]["layout"], "row");

    // A hook sends mail to the second workspace.
    let m = h.add_window("m1");
    m.app_id(Some("mail".into()));
    let log = h.update();
    assert!(
        log.iter().any(|r| matches!(r, Req::Tag(w, t)
            if w == "m1" && metator::wire::parse_tag(t) == Some(("wl_output-30".into(), 1, false)))),
        "{log:#?}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_script_that_fails_is_disabled_and_the_socket_hears_it() {
    let path = socket_path("script-fail");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| {
        o.ipc_socket = Some(socket);
        o.script_texts = vec![(
            "bad".into(),
            "metator.on('focus-changed', function() error('always') end)".into(),
        )];
    });
    let mut events = Client::connect(&path);
    assert_eq!(events.request("subscribe")["ok"], true);
    desktop(&mut h);
    for n in 1..=4 {
        h.add_window(&format!("w{n}"));
        h.update();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut errors = 0;
    loop {
        let e = events.read();
        if e["event"] == "script" && e["level"] == "error" {
            assert!(e["message"].as_str().unwrap().contains("bad.luau:1: always"), "{e}");
            errors += 1;
        }
        if e["event"] == "script" && e["level"] == "disabled" {
            break;
        }
        assert!(Instant::now() < deadline, "the script was never disabled");
    }
    assert_eq!(errors, 3);
    let list = Client::connect(&path).request("script list");
    assert_eq!(list["scripts"][0]["status"], "disabled");
    let _ = std::fs::remove_file(&path);
}

/// A window's process (`limen_window_v1.pid`): on the socket's windows, and
/// to scripts, in a rule's function and in `metator.state()`. A window limen
/// says no pid for has none.
#[test]
fn a_windows_pid_reaches_the_socket_and_the_scripts() {
    const PID_SCRIPT: &str = r#"
metator.rule(function(win) return win.pid == 4242 end, { floating = true })
metator.action("pids", function()
    local out = {}
    for _, w in metator.windows() do table.insert(out, w.app_id .. "=" .. tostring(w.pid)) end
    table.sort(out)
    metator.spawn(table.unpack(out))
end)
"#;
    let path = socket_path("pid");
    let mut h = Harness::new();
    let socket = path.clone();
    h.connect_with(MetatorConfig::default(), None, move |o| {
        o.ipc_socket = Some(socket);
        o.script_texts = vec![("pids".into(), PID_SCRIPT.into())];
    });
    desktop(&mut h);
    let w1 = h.add_window("w1");
    w1.app_id(Some("one".into()));
    w1.pid(4242, 1000, 1000);
    let w2 = h.add_window("w2");
    w2.app_id(Some("two".into()));
    w2.pid(77, 1000, 1000);
    // A sandboxed client: no pid.
    let w3 = h.add_window("w3");
    w3.app_id(Some("three".into()));
    h.update();

    let mut ipc = Client::connect(&path);
    let state = ipc.request("state");
    let windows = state["state"]["windows"].as_array().unwrap();
    let pid = |id: &str| {
        windows
            .iter()
            .find(|w| w["id"] == id)
            .unwrap_or_else(|| panic!("no {id}: {state}"))["pid"]
            .clone()
    };
    assert_eq!(pid("w1"), 4242);
    assert_eq!(pid("w2"), 77);
    assert_eq!(pid("w3"), Value::Null);
    // The rule's function saw the pid.
    let floating = |id: &str| windows.iter().find(|w| w["id"] == id).unwrap()["floating"].clone();
    assert_eq!(floating("w1"), true, "{state}");
    assert_eq!(floating("w2"), false, "{state}");

    let dirty = h.fake.dirty_requests;
    ipc.send("action pids");
    h.pump_until("update_dirty", |f| f.dirty_requests > dirty);
    h.update();
    assert_eq!(ipc.read()["ok"], true);
    assert_eq!(
        h.spawned.lock().unwrap().last().unwrap(),
        &[s("one=4242"), s("three=nil"), s("two=77")]
    );
    assert_eq!(h.finish(), Exit::Finished);
    let _ = std::fs::remove_file(&path);
}
