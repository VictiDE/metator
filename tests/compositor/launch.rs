//! Where a started program's windows open, against the fake compositor: on
//! the output its process says it was started from (`metator::launch`,
//! read from `/proc/PID/environ` with the pid the compositor says), in every
//! mode, whichever output has the focus when the window comes; a process
//! that was started without the variables is answered by its parent; and
//! what metator itself starts says the output that had the focus then.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use metator::launch::Said;

use victi_config::{MetatorConfig, Mode};

use super::*;

const KEY_RIGHT: u32 = 0xff53;
const KEY_LEFT: u32 = 0xff51;

/// Waits until `seen` says so of process `pid`, as `/proc` shows it.
fn until(pid: u32, what: &str, seen: impl Fn(u32) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !seen(pid) {
        assert!(Instant::now() < deadline, "process {pid} never {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// What process `pid`'s own environment says of its start.
fn says(pid: u32) -> Said {
    let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    metator::launch::said(&environ, SystemTime::now())
}

/// A process that says it was started from `output` just now. `spawn`
/// returns before the new process has its own environment (until `execve`
/// is through, `/proc/PID/environ` shows the test's, or nothing), and a
/// real client's window comes long after that: so this returns only once
/// the process shows the variables.
fn started_from(output: &str) -> Child {
    let mut command = Command::new("sleep");
    command.arg("60");
    for (k, v) in metator::launch::vars(output, SystemTime::now()) {
        command.env(k, v);
    }
    let child = crate::children::die_with_test(&mut command)
        .spawn()
        .expect("cannot start sleep");
    until(child.id(), "showed its environment", |p| says(p) != Said::Nothing);
    child
}

/// A shell that says it was started from `output`, and a child of it
/// started with an empty environment (`env -i`), as a sandbox starts a
/// program: the shell, and the child's pid.
fn started_from_with_a_bare_child(output: &str) -> (Child, u32) {
    let mut command = Command::new("sh");
    command
        .args(["-c", "env -i sleep 60 & echo $!; wait"])
        .stdout(Stdio::piped());
    for (k, v) in metator::launch::vars(output, SystemTime::now()) {
        command.env(k, v);
    }
    let mut shell = crate::children::die_with_test(&mut command)
        .spawn()
        .expect("cannot start sh");
    let mut line = String::new();
    BufReader::new(shell.stdout.take().unwrap())
        .read_line(&mut line)
        .expect("the shell says its child");
    let bare: u32 = line.trim().parse().expect("a pid");
    // The child is `sleep` once both of its `execve`s are through; until
    // then it shows the shell's environment, then `env`'s.
    until(bare, "became sleep", |p| {
        std::fs::read(format!("/proc/{p}/cmdline")).is_ok_and(|c| c.starts_with(b"sleep\0"))
    });
    (shell, bare)
}

fn two_outputs(h: &mut Harness) {
    let (dp, _) = h.add_wl_output("DP-1");
    let (hdmi, _) = h.add_wl_output("HDMI-A-1");
    h.add_output(dp, (0, 0, 1920, 1080), (0, 0, 1920, 1080));
    h.add_output(hdmi, (1920, 0, 1280, 1024), (1920, 0, 1280, 1024));
    h.add_seat();
}

/// The window's place once it has a size: drawn where metator put it.
fn placed_x(h: &mut Harness, name: &str) -> i32 {
    h.resize(name, 640, 480);
    h.update();
    h.fake.drawn(name).unwrap_or_else(|| panic!("{name} is not drawn")).0
}

#[test]
fn a_window_opens_on_the_output_its_program_was_started_from_in_every_mode() {
    for mode in Mode::ALL {
        let mut h = Harness::new();
        h.connect(
            MetatorConfig {
                mode,
                ..MetatorConfig::default()
            },
            None,
        );
        two_outputs(&mut h);
        // The focus on DP-1, with a window there; HDMI-A-1 empty.
        h.add_window("w0");
        h.update();
        assert!(placed_x(&mut h, "w0") < 1920, "{mode:?}");

        // Started from HDMI-A-1: its window opens there, not on DP-1.
        let mut child = started_from("HDMI-A-1");
        let w1 = h.add_window("w1");
        w1.pid(child.id() as i32, 1000, 1000);
        h.update();
        assert!(placed_x(&mut h, "w1") >= 1920, "{mode:?}: w1 on HDMI-A-1");
        h.close("w1");
        h.update();

        // The focus back on DP-1, another window of the same process comes:
        // it still opens where the program was started.
        h.press(KEY_LEFT, SUPER | CTRL);
        h.update();
        let w2 = h.add_window("w2");
        w2.pid(child.id() as i32, 1000, 1000);
        h.update();
        assert!(placed_x(&mut h, "w2") >= 1920, "{mode:?}: w2 on HDMI-A-1");
        h.close("w2");
        h.update();
        let _ = child.kill();
        let _ = child.wait();

        // A window whose process says nothing: the focused output.
        h.press(KEY_LEFT, SUPER | CTRL);
        h.update();
        h.add_window("w3");
        h.update();
        assert!(placed_x(&mut h, "w3") < 1920, "{mode:?}: w3 on the focused DP-1");
        assert_eq!(h.finish(), Exit::Finished);
    }
}

#[test]
fn a_window_of_a_process_without_the_variables_opens_where_its_parent_was_started() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    two_outputs(&mut h);
    h.add_window("w0");
    h.update();
    assert!(placed_x(&mut h, "w0") < 1920);

    let (mut shell, bare) = started_from_with_a_bare_child("HDMI-A-1");
    assert_eq!(says(bare), Said::Nothing, "the child has no variable of its own");
    assert_eq!(metator::launch::of_process(bare).as_deref(), Some("HDMI-A-1"));
    let w1 = h.add_window("w1");
    w1.pid(bare as i32, 1000, 1000);
    h.update();
    assert!(
        placed_x(&mut h, "w1") >= 1920,
        "w1 on HDMI-A-1, where its parent was started"
    );

    h.close("w1");
    h.update();
    h.press(KEY_LEFT, SUPER | CTRL);
    h.update();

    // Its parent gone, nothing says where: the focused output.
    let _ = shell.kill();
    let _ = shell.wait();
    until(bare, "was handed to another parent", |p| {
        metator::launch::of_process(p).is_none()
    });
    let w2 = h.add_window("w2");
    w2.pid(bare as i32, 1000, 1000);
    h.update();
    assert!(placed_x(&mut h, "w2") < 1920, "w2 on the focused DP-1");
    if let Some(pid) = rustix::process::Pid::from_raw(bare as i32) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    }
    assert_eq!(h.finish(), Exit::Finished);
}

#[test]
fn what_metator_starts_says_the_focused_output_it_was_started_from() {
    let mut h = Harness::new();
    h.connect(MetatorConfig::default(), None);
    two_outputs(&mut h);
    h.update();
    // Super+Return (the default terminal) with the focus on HDMI-A-1.
    h.press(KEY_RIGHT, SUPER | CTRL);
    h.update();
    h.press(KEY_RETURN, SUPER);
    h.update();
    let vars = h.spawned_vars.lock().unwrap().clone();
    assert_eq!(vars.len(), 1, "{vars:?}");
    let get = |k: &str| vars[0].iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert_eq!(get("VICTI_LAUNCH_OUTPUT").as_deref(), Some("HDMI-A-1"));
    let ms: u128 = get("VICTI_LAUNCH_TIME").unwrap().parse().unwrap();
    let now = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    assert!(now >= ms && now - ms < 10_000, "started {ms}, now {now}");
    // Read back as a process's environment, it names the output.
    let mut environ = Vec::new();
    for (k, v) in &vars[0] {
        environ.extend_from_slice(format!("{k}={v}\0").as_bytes());
    }
    assert_eq!(
        metator::launch::from_environ(&environ, SystemTime::now()).as_deref(),
        Some("HDMI-A-1")
    );
    assert_eq!(h.finish(), Exit::Finished);
}
