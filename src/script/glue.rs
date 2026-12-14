//! The connection's side of the scripts: where in the update sequence
//! they run, their key bindings, their requests from the shell's socket,
//! the live reload and the timers. `conn.rs` calls in at fixed points
//! ([`Wm::scripts_begin`] at `update_start`, [`Wm::scripts_end`] after the
//! update's inputs, [`Wm::scripts_after`] after `update_finish`), and
//! `wire.rs` hands over what the inbox brings ([`Wm::scripts_inbound`]).
//!
//! Key bindings: `metator.toml`'s `[[bindings]]` win over a script's
//! binding of the same chord (the script's is not registered, and the log
//! and the socket say so; victi-config's default list counts); of two
//! scripts the later one wins.

use std::sync::mpsc::Sender;
use std::time::Instant;

use serde_json::{Value, json};
use wayland_client::QueueHandle;

use crate::bindings::Bound;
use crate::conn::Wm;
use crate::inbox::{Inbound, ScriptRequest};

use super::events::{self, Digest};
use super::watch::{Timer, Watch};
use super::{Call, Level, Notice, Scripts, run};

/// What the connection keeps for the scripts.
#[derive(Default)]
pub struct Glue {
    /// A file changed: load them again in the next update.
    reload: bool,
    /// Requests from the socket that run script code, answered in the next
    /// update.
    requests: Vec<(ScriptRequest, Sender<Value>)>,
    watch: Option<Watch>,
    timer: Option<Timer>,
    /// A timer said it is due.
    due: bool,
    /// The scripts' generation the bindings were registered for.
    generation: Option<u64>,
    /// The configured chords the conflicts were last checked against.
    checked: Vec<victi_config::Chord>,
    /// Said here, for the socket (with the scripts' own).
    notices: Vec<Notice>,
}

impl Glue {
    /// The scripts are loaded again in the next update (the enabled
    /// plugins changed).
    pub(crate) fn ask_reload(&mut self) {
        self.reload = true;
    }

    /// Starts the watcher of the scripts' folder and the timers' thread.
    pub fn start(scripts: &Scripts, inbox: impl Fn() -> std::io::Result<crate::inbox::InboxSender>) -> Glue {
        let settings = scripts.settings();
        let watch = match (&settings.dir, settings.watch && settings.enabled) {
            (Some(dir), true) => inbox().ok().and_then(|tx| Watch::start(dir, tx)),
            _ => None,
        };
        let timer = inbox().and_then(Timer::start).ok();
        Glue {
            watch,
            timer,
            ..Glue::default()
        }
    }
}

impl Wm {
    fn scripts_handle(&self) -> Option<Scripts> {
        self.model.scripts().cloned()
    }

    /// At `update_start`, before anything is applied: a reload, the
    /// requests that run code, the timers due. Returns what the hooks will
    /// compare the update's end with.
    pub(crate) fn scripts_begin(&mut self) -> Option<Digest> {
        let scripts = self.scripts_handle()?;
        let before = scripts.has_hooks().then(|| events::digest(&self.model));
        if std::mem::take(&mut self.script.reload) {
            tracing::info!("scripts: a file changed, loading them again");
            scripts.reload();
            if let Some(w) = &mut self.script.watch {
                w.refresh();
            }
        }
        let outside = run::apply(&mut self.model, &scripts, scripts.take_orders());
        self.run_outside(outside);
        for (request, reply) in std::mem::take(&mut self.script.requests) {
            let answer = self.script_request_now(&scripts, request);
            let _ = reply.send(answer);
        }
        if std::mem::take(&mut self.script.due) {
            let outside = run::timers(&mut self.model, &scripts, Instant::now());
            self.run_outside(outside);
        }
        before
    }

    /// A script's action or binding from the update's queue.
    pub(crate) fn scripts_call(&mut self, call: &Call) {
        let Some(scripts) = self.scripts_handle() else {
            return;
        };
        match run::call(&mut self.model, &scripts, call) {
            Ok(outside) => self.run_outside(outside),
            Err(e) => tracing::info!("scripts: {e}"),
        }
    }

    /// After the update's inputs: the hooks, then the scripts' bindings if
    /// they changed.
    pub(crate) fn scripts_end(&mut self, before: Option<Digest>, qh: &QueueHandle<Wm>) {
        let Some(scripts) = self.scripts_handle() else {
            return;
        };
        if let Some(before) = before {
            let outside = run::hooks(&mut self.model, &scripts, &before);
            self.run_outside(outside);
        }
        let generation = scripts.generation();
        let chords: Vec<victi_config::Chord> = self.bindings.list().iter().map(|b| b.chord.clone()).collect();
        if self.script.generation != Some(generation) || self.script.checked != chords {
            let wanted = scripts.bindings();
            self.check_conflicts(&wanted, &chords);
            self.script.checked = chords;
            if self.script.generation != Some(generation) {
                self.script.generation = Some(generation);
                if self.bindings.scripted() != wanted.as_slice() {
                    // Only seats that have their bindings already; new ones
                    // get every binding, these included, in this update.
                    let seats = self
                        .mirror
                        .seats
                        .iter()
                        .filter(|(_, s)| s.bindings_registered)
                        .map(|(&id, s)| (id, &s.proxy));
                    self.bindings.set_scripted(wanted, seats, qh);
                }
            }
        }
    }

    /// Says which script bindings the configuration takes precedence over
    /// (its defaults included: victi-config's default `[[bindings]]` carry
    /// metator's own chords).
    fn check_conflicts(&mut self, wanted: &[(victi_config::Chord, Bound)], configured: &[victi_config::Chord]) {
        for (chord, _) in wanted {
            if configured.contains(chord) {
                let message =
                    format!("{chord} is bound in metator.toml, which wins: the script's binding is not registered");
                tracing::warn!("scripts: {message}");
                self.script.notices.push(Notice {
                    script: "bindings".into(),
                    level: Level::Warning,
                    message,
                });
            }
        }
    }

    /// After `update_finish`: what the scripts said goes to the socket;
    /// the timer thread learns when to wake next.
    pub(crate) fn scripts_after(&mut self) {
        let Some(scripts) = self.scripts_handle() else {
            return;
        };
        let mut notices = std::mem::take(&mut self.script.notices);
        notices.extend(scripts.take_notices());
        if let Some(server) = self.wire.ipc() {
            for n in &notices {
                server.script_event(n.event());
            }
        }
        if let Some(timer) = &self.script.timer {
            timer.set(scripts.next_due());
        }
    }

    /// What the inbox brought for the scripts; whether an update is wanted.
    pub(crate) fn scripts_inbound(&mut self, message: Inbound) -> bool {
        let Some(scripts) = self.scripts_handle() else {
            if let Inbound::Script(_, reply) = message {
                let _ = reply.send(json!({ "ok": false, "error": "no scripts" }));
            }
            return false;
        };
        match message {
            Inbound::ScriptsChanged => {
                self.script.reload = true;
                true
            }
            Inbound::ScriptTimer => {
                self.script.due = true;
                true
            }
            Inbound::Script(request, reply) => match request {
                // Answered now: nothing of a script runs.
                ScriptRequest::List => {
                    let _ = reply.send(json!({ "ok": true, "scripts": scripts.list() }));
                    false
                }
                ScriptRequest::Disable(name) => {
                    let answer = match scripts.disable(&name) {
                        Ok(()) => json!({ "ok": true }),
                        Err(e) => json!({ "ok": false, "error": e }),
                    };
                    let _ = reply.send(answer);
                    true
                }
                // A scripted layout: run like a binding's, in the next update.
                ScriptRequest::SetLayout(name) => {
                    if scripts.layouts().iter().any(|(n, _)| *n == name) {
                        self.pending
                            .push(crate::conn::Pending::Script(Call::SetLayout { name }));
                        let _ = reply.send(json!({ "ok": true }));
                        true
                    } else {
                        let _ = reply.send(json!({ "ok": false, "error": format!("unknown layout \"{name}\"") }));
                        false
                    }
                }
                ScriptRequest::Action { name, .. } if !scripts.actions().contains(&name) => {
                    let _ = reply.send(json!({ "ok": false, "error": format!("unknown action \"{name}\"") }));
                    false
                }
                ScriptRequest::Eval(_) if !scripts.settings().eval => {
                    let _ = reply.send(json!({
                        "ok": false,
                        "error": "eval is off ([scripts] eval = true turns it on)",
                    }));
                    false
                }
                // In the next update: they run script code.
                request => {
                    self.script.requests.push((request, reply));
                    true
                }
            },
            _ => false,
        }
    }

    /// A request that runs script code, inside an update.
    fn script_request_now(&mut self, scripts: &Scripts, request: ScriptRequest) -> Value {
        match request {
            ScriptRequest::Reload => {
                scripts.reload();
                if let Some(w) = &mut self.script.watch {
                    w.refresh();
                }
                let outside = run::apply(&mut self.model, scripts, scripts.take_orders());
                self.run_outside(outside);
                json!({ "ok": true, "scripts": scripts.list() })
            }
            ScriptRequest::Enable(name) => match scripts.enable(&name) {
                Ok(()) => {
                    let outside = run::apply(&mut self.model, scripts, scripts.take_orders());
                    self.run_outside(outside);
                    json!({ "ok": true })
                }
                Err(e) => json!({ "ok": false, "error": e }),
            },
            ScriptRequest::Eval(code) => match run::eval(&mut self.model, scripts, &code) {
                Ok((value, outside)) => {
                    self.run_outside(outside);
                    json!({ "ok": true, "value": value })
                }
                Err(e) => json!({ "ok": false, "error": e }),
            },
            ScriptRequest::Action { name, args } => {
                match run::call(&mut self.model, scripts, &Call::Action { name, args }) {
                    Ok(outside) => {
                        self.run_outside(outside);
                        json!({ "ok": true })
                    }
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            ScriptRequest::List | ScriptRequest::Disable(_) | ScriptRequest::SetLayout(_) => json!({ "ok": true }),
        }
    }

    fn run_outside(&mut self, outside: Vec<run::Outside>) {
        for o in outside {
            match o {
                run::Outside::Action(action) => self.run_action(action),
                run::Outside::PluginSpawn { plugin, command } => (self.plugin_spawn)(&plugin, &command),
            }
        }
    }
}
