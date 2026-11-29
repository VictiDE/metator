//! What wakes the main loop for the scripts: a file in their folder that
//! changed (live reload) and a timer that is due. Both only send a message
//! through the inbox; the reload and the timer's call happen in the next
//! update, like everything else.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Instant;

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::inbox::{Inbound, InboxSender};

/// Watches the scripts' folder (or, while it does not exist, the folder it
/// would be made in).
pub struct Watch {
    watcher: RecommendedWatcher,
    dir: PathBuf,
    on_dir: bool,
}

impl Watch {
    pub fn start(dir: &Path, inbox: InboxSender) -> Option<Watch> {
        let target = dir.to_path_buf();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else {
                return;
            };
            if matches!(event.kind, notify::EventKind::Access(_)) {
                return;
            }
            // Scripts, or the folder itself appearing; not an editor's
            // swap files.
            let relevant = event.paths.iter().any(|p| {
                p == &target || (p.extension().is_some_and(|e| e == "luau") && p.parent() == Some(target.as_path()))
            });
            if relevant {
                inbox.send(Inbound::ScriptsChanged);
            }
        });
        let watcher = match watcher {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!("scripts: changes will not load live: {e}");
                return None;
            }
        };
        let mut watch = Watch {
            watcher,
            dir: dir.to_path_buf(),
            on_dir: false,
        };
        watch.refresh_or_parent();
        Some(watch)
    }

    fn refresh_or_parent(&mut self) {
        if self.dir.is_dir() {
            match self.watcher.watch(&self.dir, RecursiveMode::NonRecursive) {
                Ok(()) => self.on_dir = true,
                Err(e) => tracing::warn!("scripts: cannot watch {}: {e}", self.dir.display()),
            }
        } else if let Some(parent) = self.dir.parent().filter(|p| p.is_dir())
            && let Err(e) = self.watcher.watch(parent, RecursiveMode::NonRecursive)
        {
            tracing::debug!("scripts: cannot watch {}: {e}", parent.display());
        }
    }

    /// After a change: the folder itself once it exists.
    pub fn refresh(&mut self) {
        if !self.on_dir && self.dir.is_dir() {
            if let Some(parent) = self.dir.parent() {
                let _ = self.watcher.unwatch(parent);
            }
            self.refresh_or_parent();
        }
    }
}

/// A thread that wakes the main loop when the next script timer is due.
pub struct Timer {
    tx: Sender<Option<Instant>>,
}

impl Timer {
    pub fn start(inbox: InboxSender) -> std::io::Result<Timer> {
        let (tx, rx) = mpsc::channel::<Option<Instant>>();
        std::thread::Builder::new()
            .name("metator-script-timer".into())
            .spawn(move || {
                let mut due: Option<Instant> = None;
                loop {
                    let next = match due {
                        Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                        None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    };
                    match next {
                        Ok(at) => due = at,
                        Err(RecvTimeoutError::Timeout) => {
                            due = None;
                            if !inbox.send(Inbound::ScriptTimer) {
                                return;
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })?;
        Ok(Timer { tx })
    }

    /// When to wake next (none: not at all).
    pub fn set(&self, due: Option<Instant>) {
        let _ = self.tx.send(due);
    }
}
