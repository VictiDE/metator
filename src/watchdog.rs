//! A watchdog for the update sequence.
//!
//! limen ends a window manager whose update stays open 10 s
//! (`limen_window_manager_v1.error.unresponsive`); metator must never get
//! near that. Every step between `update_start` and `update_finish` has a
//! budget far below it (a frame's redraw 250 ms, a script's call 100 ms,
//! nothing at all for a scene's start or stop, which run off the main
//! thread). The watchdog is the check that this holds in a real session:
//! the main loop says what it is doing ([`Watchdog::step`]) and a thread of
//! its own looks at it. An update open longer than [`Watchdog::limit`]
//! (2 s) is logged as an error at once, with the step it is in and for how
//! long, and again every further `limit`; a finished update that took more
//! than a quarter of it is logged with its slowest step. The loop's other
//! dispatches (events between updates) are watched the same way: a main
//! thread stuck there holds up the next update just as much.
//!
//! An update open [`DUMP_AFTER`] (1 s) also has every thread's stack
//! written to the log, once ([`crate::stacks`]): the next stall says what
//! held it, not only in which step.

use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The longest an update may stay open before the watchdog speaks.
pub const LIMIT: Duration = Duration::from_secs(2);

/// How long an update may stay open before every thread's stack is logged
/// (once an update).
pub const DUMP_AFTER: Duration = Duration::from_secs(1);

/// What the watchdog says (to the log; tests collect it).
#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    /// Still open after `open`: in `step`, for `in_step`.
    Stuck {
        what: &'static str,
        step: String,
        open: Duration,
        in_step: Duration,
    },
    /// Every thread's stack, taken once `open` reached the dump time.
    Stacks {
        what: &'static str,
        step: String,
        open: Duration,
        stacks: String,
    },
    /// Finished after `took`; its slowest step and how long it took.
    Slow {
        what: &'static str,
        took: Duration,
        slowest: String,
        slowest_took: Duration,
    },
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Report::Stuck {
                what,
                step,
                open,
                in_step,
            } => write!(
                f,
                "watchdog: the {what} has been running {:.1} s (limen ends the window manager at 10 s); \
                 it is in \"{step}\", for {:.1} s",
                open.as_secs_f64(),
                in_step.as_secs_f64()
            ),
            Report::Stacks {
                what,
                step,
                open,
                stacks,
            } => write!(
                f,
                "watchdog: the {what} has been running {:.1} s, in \"{step}\"; every thread's stack: {stacks}",
                open.as_secs_f64()
            ),
            Report::Slow {
                what,
                took,
                slowest,
                slowest_took,
            } => write!(
                f,
                "watchdog: the {what} took {} ms; the slowest step, \"{slowest}\", {} ms",
                took.as_millis(),
                slowest_took.as_millis()
            ),
        }
    }
}

type Sink = Box<dyn Fn(Report) + Send + Sync>;

/// What takes every thread's stack ([`crate::stacks::dump`]).
type Dumper = Box<dyn Fn() -> String + Send + Sync>;

#[derive(Default)]
struct Open {
    what: &'static str,
    since: Option<Instant>,
    step: String,
    step_since: Option<Instant>,
    slowest: (String, Duration),
    /// How many times this one was reported stuck.
    told: u32,
    /// Its stacks were taken.
    dumped: bool,
}

struct Shared {
    open: Mutex<(Open, bool)>,
    changed: Condvar,
    limit: Duration,
    sink: Sink,
    /// When to take the stacks, and how.
    dump: Option<(Duration, Dumper)>,
}

/// Watches the main loop from a thread of its own. Dropping it stops the
/// thread.
pub struct Watchdog {
    shared: Arc<Shared>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Watchdog {
    /// Logs through `tracing`, with [`LIMIT`], and the stacks after
    /// [`DUMP_AFTER`] where they can be taken.
    pub fn new() -> Watchdog {
        let dump: Option<(Duration, Dumper)> =
            crate::stacks::install().then(|| (DUMP_AFTER, Box::new(crate::stacks::dump) as Dumper));
        Watchdog::with_dump(
            LIMIT,
            Box::new(|r| match r {
                Report::Stuck { .. } | Report::Stacks { .. } => tracing::error!("{r}"),
                Report::Slow { .. } => tracing::warn!("{r}"),
            }),
            dump,
        )
    }

    /// With another limit and another place for what it says; no stacks.
    pub fn with(limit: Duration, sink: Sink) -> Watchdog {
        Watchdog::with_dump(limit, sink, None)
    }

    /// With the stacks taken by `dump.1` once something has been open for
    /// `dump.0`.
    pub fn with_dump(limit: Duration, sink: Sink, dump: Option<(Duration, Dumper)>) -> Watchdog {
        let shared = Arc::new(Shared {
            open: Mutex::new((Open::default(), false)),
            changed: Condvar::new(),
            limit,
            sink,
            dump,
        });
        let thread = {
            let shared = shared.clone();
            thread::Builder::new()
                .name("metator-watchdog".into())
                .spawn(move || watch(&shared))
                .map_err(|e| tracing::warn!("watchdog: not started: {e}"))
                .ok()
        };
        Watchdog { shared, thread }
    }

    pub fn limit(&self) -> Duration {
        self.shared.limit
    }

    /// The main loop starts something to watch (`what`: "update", or
    /// "dispatch" for events between updates), in its first step.
    pub fn begin(&self, what: &'static str, step: impl Into<String>) {
        let now = Instant::now();
        let mut g = self.shared.open.lock().unwrap_or_else(|p| p.into_inner());
        g.0 = Open {
            what,
            since: Some(now),
            step: step.into(),
            step_since: Some(now),
            slowest: (String::new(), Duration::ZERO),
            told: 0,
            dumped: false,
        };
        drop(g);
        self.shared.changed.notify_all();
    }

    /// The next step of what is open.
    pub fn step(&self, step: impl Into<String>) {
        let now = Instant::now();
        let mut g = self.shared.open.lock().unwrap_or_else(|p| p.into_inner());
        let open = &mut g.0;
        if open.since.is_none() {
            return;
        }
        close_step(open, now);
        open.step = step.into();
        open.step_since = Some(now);
    }

    /// It is over: how long it took. Reported if it took more than a
    /// quarter of the limit.
    pub fn end(&self) -> Duration {
        let now = Instant::now();
        let mut g = self.shared.open.lock().unwrap_or_else(|p| p.into_inner());
        let open = &mut g.0;
        let Some(since) = open.since.take() else {
            return Duration::ZERO;
        };
        close_step(open, now);
        let took = now - since;
        let what = open.what;
        let slowest = std::mem::take(&mut open.slowest);
        let told = open.told;
        drop(g);
        self.shared.changed.notify_all();
        if took >= self.shared.limit / 4 || told > 0 {
            (self.shared.sink)(Report::Slow {
                what,
                took,
                slowest: slowest.0,
                slowest_took: slowest.1,
            });
        }
        took
    }
}

impl Default for Watchdog {
    fn default() -> Self {
        Watchdog::new()
    }
}

fn close_step(open: &mut Open, now: Instant) {
    if let Some(at) = open.step_since.take() {
        let took = now - at;
        if took >= open.slowest.1 {
            open.slowest = (std::mem::take(&mut open.step), took);
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.shared.open.lock().unwrap_or_else(|p| p.into_inner()).1 = true;
        self.shared.changed.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn watch(shared: &Shared) {
    let mut g = shared.open.lock().unwrap_or_else(|p| p.into_inner());
    loop {
        if g.1 {
            return;
        }
        let open = &g.0;
        let Some(since) = open.since else {
            g = shared.changed.wait(g).unwrap_or_else(|p| p.into_inner());
            continue;
        };
        // Due at limit, 2 × limit, ...; the stacks once at their time.
        let due = since + shared.limit * (open.told + 1);
        let dump_due = shared
            .dump
            .as_ref()
            .filter(|_| !open.dumped && open.what == "update")
            .map(|(after, _)| since + *after);
        let now = Instant::now();
        if let Some(at) = dump_due
            && now >= at
        {
            let open = &mut g.0;
            open.dumped = true;
            let (what, step) = (open.what, open.step.clone());
            drop(g);
            if let Some((_, dumper)) = &shared.dump {
                let stacks = dumper();
                (shared.sink)(Report::Stacks {
                    what,
                    step,
                    open: now - since,
                    stacks,
                });
            }
            g = shared.open.lock().unwrap_or_else(|p| p.into_inner());
            continue;
        }
        let next = dump_due.map_or(due, |d| d.min(due));
        if now < next {
            g = shared
                .changed
                .wait_timeout(g, next - now)
                .unwrap_or_else(|p| p.into_inner())
                .0;
            continue;
        }
        let open = &mut g.0;
        open.told += 1;
        let report = Report::Stuck {
            what: open.what,
            step: open.step.clone(),
            open: now - since,
            in_step: open.step_since.map_or(Duration::ZERO, |s| now - s),
        };
        // Said without the lock: the main thread is not held up by the log.
        drop(g);
        (shared.sink)(report);
        g = shared.open.lock().unwrap_or_else(|p| p.into_inner());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collecting(limit: Duration) -> (Watchdog, Arc<Mutex<Vec<Report>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let dog = Watchdog::with(limit, Box::new(move |r| sink.lock().unwrap().push(r)));
        (dog, seen)
    }

    #[test]
    fn an_update_stuck_in_a_step_is_said_while_it_lasts_with_the_step() {
        let (dog, seen) = collecting(Duration::from_millis(100));
        dog.begin("update", "the model's inputs");
        dog.step("waiting for the frame of window 3");
        std::thread::sleep(Duration::from_millis(250));
        let stuck: Vec<Report> = seen.lock().unwrap().clone();
        assert!(stuck.len() >= 2, "said at 100 and 200 ms: {stuck:?}");
        match &stuck[0] {
            Report::Stuck { what, step, open, .. } => {
                assert_eq!(*what, "update");
                assert_eq!(step, "waiting for the frame of window 3");
                assert!(*open >= Duration::from_millis(100));
            }
            other => panic!("{other:?}"),
        }
        dog.end();
        let last = seen.lock().unwrap().last().cloned().unwrap();
        assert!(
            matches!(&last, Report::Slow { slowest, took, .. }
                if slowest == "waiting for the frame of window 3" && *took >= Duration::from_millis(250)),
            "{last:?}"
        );
    }

    #[test]
    fn a_long_update_has_its_stacks_taken_once() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let dog = Watchdog::with_dump(
            Duration::from_secs(10),
            Box::new(move |r| sink.lock().unwrap().push(r)),
            Some((Duration::from_millis(50), Box::new(|| "the stacks".to_owned()))),
        );
        dog.begin("update", "the targets");
        std::thread::sleep(Duration::from_millis(200));
        dog.end();
        let seen = seen.lock().unwrap();
        let stacks: Vec<&Report> = seen.iter().filter(|r| matches!(r, Report::Stacks { .. })).collect();
        assert_eq!(stacks.len(), 1, "{seen:?}");
        assert!(
            matches!(stacks[0], Report::Stacks { step, stacks, .. } if step == "the targets" && stacks == "the stacks")
        );
        // Not for the loop's own dispatches.
        drop(seen);
    }

    #[test]
    fn a_quick_update_says_nothing() {
        let (dog, seen) = collecting(Duration::from_millis(200));
        for _ in 0..50 {
            dog.begin("update", "a");
            dog.step("b");
            dog.end();
        }
        std::thread::sleep(Duration::from_millis(300));
        assert!(seen.lock().unwrap().is_empty(), "{:?}", seen.lock().unwrap());
    }
}
