//! Where a program was started from: the output its windows open on.
//!
//! A program started from a launcher, a dock or a key opens its windows on
//! the output it was started from, even when the focus has moved to another
//! output by the time the window comes (a program that takes a second to
//! show its window, a click elsewhere meanwhile). Whatever starts it says
//! that output in its environment:
//!
//! - `VICTI_LAUNCH_OUTPUT`: the output's name (`DP-1`), as metator names
//!   outputs (`outputs[].name` in the state);
//! - `VICTI_LAUNCH_TIME`: when it was started, in milliseconds since the
//!   Unix epoch.
//!
//! metator reads them from the window's process (`/proc/PID/environ`, the
//! pid limen says for the window) when the window appears, and opens it on
//! that output's shown workspace if the output is there and the start was
//! less than [`LIFETIME`] ago; a window rule's output, and a dialog's
//! parent, still win. A program started from that one later inherits the
//! variables, and the time keeps it from being sent to the same output
//! long after. Without them (a program that hands its window to a copy of
//! itself that was already running, a sandboxed one whose pid limen does
//! not say, an X11 one, whose pid is xwayland-satellite's), the window opens
//! on the focused output when it appears.
//!
//! metator's own `spawn` (bindings, `metator msg action spawn`) sets them to
//! the focused output at the moment it starts the program; a command given
//! as `env VICTI_LAUNCH_OUTPUT=NAME VICTI_LAUNCH_TIME=MS ...` says others
//! (a shell look's `hyprctl dispatch exec`, through victi-hypr). scaena
//! sets them for what a scene starts (`apps.launch`: VictiDE's launcher,
//! dock and widgets; a logic's `run` and `spawn`) to the output of the
//! scene's surface that was last pressed or typed into, and its time.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The output's name.
pub const OUTPUT_VAR: &str = "VICTI_LAUNCH_OUTPUT";
/// When it was started, in milliseconds since the Unix epoch.
pub const TIME_VAR: &str = "VICTI_LAUNCH_TIME";
/// How long after its start a program's windows still open where it was
/// started.
pub const LIFETIME: Duration = Duration::from_secs(60);
/// A start time this far ahead of metator's clock is still taken (two
/// clocks read a moment apart).
const AHEAD: Duration = Duration::from_secs(5);

/// The variables for a program started now from `output`.
pub fn vars(output: &str, now: SystemTime) -> Vec<(String, String)> {
    let ms = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    vec![
        (OUTPUT_VAR.to_owned(), output.to_owned()),
        (TIME_VAR.to_owned(), ms.to_string()),
    ]
}

/// The output a process says it was started from (its environment, as
/// `/proc/PID/environ` gives it: `NAME=VALUE` entries ending in NUL), if it
/// was started less than [`LIFETIME`] before `now`.
pub fn from_environ(environ: &[u8], now: SystemTime) -> Option<String> {
    let mut output = None;
    let mut time = None;
    for entry in environ.split(|&b| b == 0) {
        let Ok(entry) = std::str::from_utf8(entry) else {
            continue;
        };
        if let Some(v) = entry.strip_prefix(OUTPUT_VAR).and_then(|r| r.strip_prefix('=')) {
            output = Some(v.trim().to_owned());
        } else if let Some(v) = entry.strip_prefix(TIME_VAR).and_then(|r| r.strip_prefix('=')) {
            time = v.trim().parse::<u64>().ok();
        }
    }
    let output = output.filter(|o| !o.is_empty())?;
    let started = UNIX_EPOCH + Duration::from_millis(time?);
    let fresh = match now.duration_since(started) {
        Ok(age) => age < LIFETIME,
        Err(ahead) => ahead.duration() <= AHEAD,
    };
    fresh.then_some(output)
}

/// The output process `pid` says it was started from ([`from_environ`]),
/// now. `None` when it says none, too long ago, or its environment cannot
/// be read (another user's process, one that has ended).
pub fn of_process(pid: u32) -> Option<String> {
    let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    from_environ(&environ, SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environ(vars: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (k, v) in vars {
            out.extend_from_slice(format!("{k}={v}").as_bytes());
            out.push(0);
        }
        out
    }

    fn at(ms: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(ms)
    }

    #[test]
    fn a_recent_start_names_its_output() {
        let now = at(1_000_000_000);
        let env = environ(&[
            ("PATH", "/usr/bin"),
            ("VICTI_LAUNCH_OUTPUT", "DP-2"),
            ("VICTI_LAUNCH_TIME", "999990000"),
        ]);
        assert_eq!(from_environ(&env, now).as_deref(), Some("DP-2"));
    }

    #[test]
    fn what_metator_sets_reads_back() {
        let now = at(1_700_000_000_123);
        let mut env = Vec::new();
        for (k, v) in vars("HDMI-A-1", now) {
            env.extend_from_slice(format!("{k}={v}\0").as_bytes());
        }
        assert_eq!(
            from_environ(&env, now + Duration::from_secs(3)).as_deref(),
            Some("HDMI-A-1")
        );
    }

    #[test]
    fn an_old_start_or_one_far_ahead_names_none() {
        let env = environ(&[("VICTI_LAUNCH_OUTPUT", "DP-2"), ("VICTI_LAUNCH_TIME", "1000000")]);
        assert_eq!(from_environ(&env, at(1_000_000 + 59_000)).as_deref(), Some("DP-2"));
        assert_eq!(from_environ(&env, at(1_000_000 + 61_000)), None);
        assert_eq!(from_environ(&env, at(1_000_000 - 4_000)).as_deref(), Some("DP-2"));
        assert_eq!(from_environ(&env, at(1_000_000 - 6_000)), None);
    }

    #[test]
    fn half_a_hint_is_none() {
        let now = at(5_000);
        assert_eq!(from_environ(&environ(&[("VICTI_LAUNCH_OUTPUT", "DP-2")]), now), None);
        assert_eq!(from_environ(&environ(&[("VICTI_LAUNCH_TIME", "5000")]), now), None);
        assert_eq!(
            from_environ(
                &environ(&[("VICTI_LAUNCH_OUTPUT", ""), ("VICTI_LAUNCH_TIME", "5000")]),
                now
            ),
            None
        );
        assert_eq!(
            from_environ(
                &environ(&[("VICTI_LAUNCH_OUTPUT", "DP-1"), ("VICTI_LAUNCH_TIME", "soon")]),
                now
            ),
            None
        );
        // A longer name that starts the same is another variable.
        assert_eq!(
            from_environ(
                &environ(&[("VICTI_LAUNCH_OUTPUTS", "DP-1"), ("VICTI_LAUNCH_TIME", "5000")]),
                now
            ),
            None
        );
    }

    #[test]
    fn the_last_of_a_variable_given_twice_counts() {
        // `env VICTI_LAUNCH_OUTPUT=... cmd` after metator's own: the
        // environment holds the later value only, but a hand-made one may
        // hold both.
        let env = environ(&[
            ("VICTI_LAUNCH_OUTPUT", "DP-1"),
            ("VICTI_LAUNCH_TIME", "5000"),
            ("VICTI_LAUNCH_OUTPUT", "DP-2"),
        ]);
        assert_eq!(from_environ(&env, at(6_000)).as_deref(), Some("DP-2"));
    }

    #[test]
    fn this_process_without_the_variables_names_none() {
        if std::env::var_os(OUTPUT_VAR).is_none() {
            assert_eq!(of_process(std::process::id()), None);
        }
    }
}
