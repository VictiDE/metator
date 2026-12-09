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
//! # Whose environment
//!
//! `/proc/PID/environ` is what the process was started with (`execve`'s
//! environment; what it sets later does not show there). The pid is the
//! one that made the Wayland connection, which is not always the process
//! the launcher started: a program may connect from a child it started
//! with another environment, and a sandbox (`bwrap`, flatpak) starts the
//! program with one of its own making. So when the window's process says
//! neither variable, metator asks its parent, then that one's, up to
//! [`ANCESTORS`] of them ([`of_process`]):
//!
//! - only while each is owned by the same user as the window's process
//!   (what `/proc/PID` says; a process that gave up being readable, a
//!   setuid one, is root's there), never pid 1, never metator itself or
//!   anything above it;
//! - the first process that says both variables decides, whether its start
//!   is still fresh or not: a program that says "started two minutes ago"
//!   is not sent where its parent was started ten seconds ago;
//! - a process whose environment cannot be read (it has ended, it is
//!   another user's) ends the search with nothing.
//!
//! What this does not reach, and opens on the focused output: a program
//! that drops its environment in place (`env -i program`: the same
//! process, whose parent is the launcher), one that detaches from what
//! started it before connecting (its parent is then pid 1 or the user's
//! service manager), and a window handed to an older process.
//!
//! A process between `fork` and `execve` still shows its parent's
//! environment (and for a moment during `execve` none): a real client
//! connects long after, so the window's process is past it; a test that
//! names a process it has just started must wait until that process shows
//! the variables. A pid used again by another process between the
//! connection and the window would be read as that process; the client
//! holds its connection while its window exists, so that takes a program
//! that passed its connection on and ended, and the hint it finds would
//! have to be less than a minute old.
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

/// How many processes above the window's own are asked when it says
/// neither variable: a sandbox is two or three deep (`flatpak run`, `bwrap`,
/// its inner copy, the program).
pub const ANCESTORS: usize = 4;

/// What a process's environment says about where it was started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// Neither variable, or half of them, or not readable as they must be.
    Nothing,
    /// Both, with a start too long ago (or too far ahead).
    Stale,
    /// Both, started less than [`LIFETIME`] ago: the output's name.
    Output(String),
}

/// The output a process says it was started from (its environment, as
/// `/proc/PID/environ` gives it: `NAME=VALUE` entries ending in NUL), if it
/// was started less than [`LIFETIME`] before `now`.
pub fn from_environ(environ: &[u8], now: SystemTime) -> Option<String> {
    match said(environ, now) {
        Said::Output(o) => Some(o),
        Said::Nothing | Said::Stale => None,
    }
}

/// What an environment says ([`Said`]).
pub fn said(environ: &[u8], now: SystemTime) -> Said {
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
    let (Some(output), Some(time)) = (output.filter(|o| !o.is_empty()), time) else {
        return Said::Nothing;
    };
    let started = UNIX_EPOCH + Duration::from_millis(time);
    let fresh = match now.duration_since(started) {
        Ok(age) => age < LIFETIME,
        Err(ahead) => ahead.duration() <= AHEAD,
    };
    if fresh { Said::Output(output) } else { Said::Stale }
}

/// What is known of one process, for the walk up from a window's process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    /// The user it is owned by, as `/proc/PID` says.
    pub uid: u32,
    /// Its parent's pid (0: none).
    pub parent: u32,
    /// Its environment; `None` when it cannot be read.
    pub environ: Option<Vec<u8>>,
}

/// The output the window's process `pid` says it was started from, or the
/// nearest process above it that says one (the module's "Whose
/// environment"). `look` gives a process by its pid (`None`: there is none)
/// and `me` is metator's own pid, where the walk stops.
pub fn resolve(pid: u32, me: u32, now: SystemTime, look: impl Fn(u32) -> Option<Process>) -> Option<String> {
    let mut at = pid;
    let mut owner = None;
    for _ in 0..=ANCESTORS {
        if at <= 1 || at == me {
            return None;
        }
        let process = look(at)?;
        if *owner.get_or_insert(process.uid) != process.uid {
            return None;
        }
        match said(&process.environ?, now) {
            Said::Output(o) => return Some(o),
            Said::Stale => return None,
            Said::Nothing => at = process.parent,
        }
    }
    None
}

/// A process as `/proc` has it.
fn process(pid: u32) -> Option<Process> {
    use std::os::unix::fs::MetadataExt;
    let dir = format!("/proc/{pid}");
    let uid = std::fs::metadata(&dir).ok()?.uid();
    // `pid (comm) state ppid ...`: the name may hold spaces and brackets,
    // so the fields are counted from its last bracket.
    let stat = std::fs::read_to_string(format!("{dir}/stat")).ok()?;
    let parent = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()?;
    Some(Process {
        uid,
        parent,
        environ: std::fs::read(format!("{dir}/environ")).ok(),
    })
}

/// The output process `pid` (a window's) says it was started from, now:
/// its own environment, else an ancestor's ([`resolve`]). `None` when none
/// says one, the one that does says it too long ago, or an environment on
/// the way cannot be read (another user's process, one that has ended).
pub fn of_process(pid: u32) -> Option<String> {
    resolve(pid, std::process::id(), SystemTime::now(), process)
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

    fn proc_of(uid: u32, parent: u32, vars: Option<&[(&str, &str)]>) -> Process {
        Process {
            uid,
            parent,
            environ: vars.map(environ),
        }
    }

    const FRESH: [(&str, &str); 2] = [("VICTI_LAUNCH_OUTPUT", "DP-2"), ("VICTI_LAUNCH_TIME", "999990000")];
    const OLD: [(&str, &str); 2] = [("VICTI_LAUNCH_OUTPUT", "DP-3"), ("VICTI_LAUNCH_TIME", "1000")];

    /// The walk over a made-up process table: pid -> process.
    fn walk(pid: u32, table: &[(u32, Process)]) -> Option<String> {
        resolve(pid, 50, at(1_000_000_000), |p| {
            table.iter().find(|(n, _)| *n == p).map(|(_, x)| x.clone())
        })
    }

    #[test]
    fn a_process_without_the_variables_is_answered_by_its_parent() {
        // A sandbox: the launcher's child (100) says them, the program two
        // below (102) was started with an environment of the sandbox's.
        let table = [
            (100, proc_of(1000, 60, Some(&FRESH))),
            (101, proc_of(1000, 100, Some(&[("PATH", "/usr/bin")]))),
            (102, proc_of(1000, 101, Some(&[]))),
        ];
        assert_eq!(walk(102, &table).as_deref(), Some("DP-2"));
        assert_eq!(walk(101, &table).as_deref(), Some("DP-2"));
        assert_eq!(walk(100, &table).as_deref(), Some("DP-2"));
        assert_eq!(walk(103, &table), None, "no such process");
    }

    #[test]
    fn the_nearest_process_that_says_both_decides() {
        // The program says an old start: its parent's fresh one is not its.
        let table = [
            (100, proc_of(1000, 60, Some(&FRESH))),
            (101, proc_of(1000, 100, Some(&OLD))),
            (102, proc_of(1000, 101, Some(&[]))),
        ];
        assert_eq!(walk(101, &table), None);
        assert_eq!(walk(102, &table), None);
        // Half a hint says nothing: the parent is asked.
        let table = [
            (100, proc_of(1000, 60, Some(&FRESH))),
            (101, proc_of(1000, 100, Some(&[("VICTI_LAUNCH_OUTPUT", "DP-9")]))),
        ];
        assert_eq!(walk(101, &table).as_deref(), Some("DP-2"));
    }

    #[test]
    fn the_walk_stays_with_one_user_and_below_metator() {
        // Another user's parent (a setuid helper's caller, a process that
        // is root's in /proc) is not asked.
        let table = [
            (100, proc_of(0, 60, Some(&FRESH))),
            (101, proc_of(1000, 100, Some(&[]))),
        ];
        assert_eq!(walk(101, &table), None);
        // An environment that cannot be read ends it.
        let table = [
            (100, proc_of(1000, 60, Some(&FRESH))),
            (101, proc_of(1000, 100, None)),
            (102, proc_of(1000, 101, Some(&[]))),
        ];
        assert_eq!(walk(102, &table), None);
        assert_eq!(walk(101, &table), None);
        // metator itself (50 here) and pid 1 are never asked, whatever
        // their environment says.
        let table = [
            (1, proc_of(1000, 0, Some(&FRESH))),
            (50, proc_of(1000, 1, Some(&FRESH))),
            (101, proc_of(1000, 50, Some(&[]))),
            (102, proc_of(1000, 1, Some(&[]))),
        ];
        assert_eq!(walk(101, &table), None);
        assert_eq!(walk(102, &table), None);
        assert_eq!(walk(50, &table), None);
        assert_eq!(walk(0, &table), None);
    }

    #[test]
    fn the_walk_is_bounded() {
        // A chain longer than ANCESTORS above the window's process: the
        // one at the top is out of reach, the one ANCESTORS up is not.
        let chain = |top: u32| -> Vec<(u32, Process)> {
            (100..=top)
                .map(|p| {
                    let vars: &[(&str, &str)] = if p == 100 { &FRESH } else { &[] };
                    (p, proc_of(1000, if p == 100 { 60 } else { p - 1 }, Some(vars)))
                })
                .collect()
        };
        let n = ANCESTORS as u32;
        assert_eq!(walk(100 + n, &chain(100 + n)).as_deref(), Some("DP-2"));
        assert_eq!(walk(101 + n, &chain(101 + n)), None);
        // A table that loops does not hang it.
        let table = [
            (100, proc_of(1000, 101, Some(&[]))),
            (101, proc_of(1000, 100, Some(&[]))),
        ];
        assert_eq!(walk(100, &table), None);
    }

    #[test]
    fn this_process_is_read_from_proc() {
        use std::os::unix::fs::MetadataExt;
        let me = process(std::process::id()).expect("/proc has this process");
        assert_eq!(me.uid, std::fs::metadata("/proc/self").unwrap().uid());
        assert_eq!(me.parent, std::os::unix::process::parent_id());
        let environ = me.environ.expect("its own environment is readable");
        assert!(environ.split(|&b| b == 0).any(|e| e.starts_with(b"PATH=")));
        assert_eq!(process(0), None);
    }

    #[test]
    fn this_process_without_the_variables_names_none() {
        if std::env::var_os(OUTPUT_VAR).is_none() {
            assert_eq!(of_process(std::process::id()), None);
        }
    }
}
