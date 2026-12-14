//! User scripts in Luau: layouts, rules, hooks, key bindings and actions
//! (`docs/scripting.md`).
//!
//! Scripts are the `*.luau` files of `~/.config/victi/metator/`
//! (`init.luau` first, then the others by name; `*.d.luau` are type
//! definitions and not run). Each runs in a VM of its own ([`engine`]):
//! sandboxed, with a memory cap and a budget per call, its errors caught
//! and logged with file and line. A script that keeps failing is disabled
//! (logged, and a `script` event on the shell's socket) and what it did
//! falls back to the built-in behaviour; it comes back when its file
//! changes or `metator msg script enable NAME`.
//!
//! Scripts only ever run inside an update (layouts while the model
//! arranges, rules while a window opens, hooks after the update's inputs,
//! bindings and actions where they are queued), or for their own timers.
//! What they return and ask for is data, read and checked here; the model
//! stays the only thing that changes the model.
//!
//! - [`Scripts`]: the handle the model and the connection hold.
//! - [`layout`]: a scripted layout ([`Scripted`](layout::Scripted)).
//! - [`events`]: what the hooks hear; [`snapshot`]: what scripts read.
//! - [`validate`]: what a layout returned, made safe.
//! - [`settings`]: `[scripts]` before victi-config has it.
//! - [`run`]: the scripts' part of an update.

pub mod data;
pub mod engine;
pub mod events;
pub(crate) mod glue;
pub mod layout;
pub mod run;
pub mod settings;
pub mod snapshot;
pub mod validate;
pub mod watch;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::Instant;

use serde_json::{Value, json};

use crate::bindings::Bound;
use crate::bindings::actions;
use crate::layout::Kind;
use crate::model::{ScriptCommand, WindowId, WindowInfo};
use crate::rules::Resolved;

use engine::{Bind, Called, Matcher, RuleProps, Script, Status};
pub use settings::Settings;

/// The type definitions shipped for editors (`luau-lsp`).
pub const TYPES: &str = include_str!("../../scripts/metator.d.luau");

/// Something a script asked for, applied after its call.
#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    /// A command addressed to a window or workspace.
    Model(ScriptCommand),
    /// An action, as a binding runs it (on the focused window).
    Run(Bound),
    /// A program a plugin's script starts (`metator.spawn`, or `metator.run`
    /// of `spawn`): started as the plugin's, never with the person's
    /// session (`bindings::actions::spawn_for_plugin`).
    PluginSpawn { plugin: String, command: Vec<String> },
    /// What a plugin's script asked (a command, an action): applied only
    /// while no secret window has the focus, and never to a secret window
    /// (`Model::plugin_order_refused`).
    Plugin(Box<Order>),
}

/// A script's action or binding, as bindings and the socket name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// `metator.action(name, fn)`, run with its arguments.
    Action { name: String, args: Vec<String> },
    /// `metator.bind(chord, fn)`, by its chord.
    Binding { chord: String },
    /// `set-layout NAME` of a scripted layout, which victi-config's
    /// `Action::SetLayout` cannot name (its `LayoutKind` is closed).
    SetLayout { name: String },
}

/// An action by name and words, as bindings, `metator.run` and the socket
/// name them: one of victi-config's, else `set-layout` of a scripted layout
/// or a script's action (looked up when it runs).
pub fn parse_action(name: &str, args: &[String]) -> Result<Bound, String> {
    match actions::parse(name, args) {
        Ok(action) => Ok(Bound::Action(action)),
        Err(e) => match (name, args) {
            ("set-layout", [layout]) if engine::valid_name(layout) && Kind::builtin(layout).is_none() => {
                Ok(Bound::Script(Call::SetLayout { name: layout.clone() }))
            }
            _ if e.starts_with("unknown action") && engine::valid_name(name) => Ok(Bound::Script(Call::Action {
                name: name.to_owned(),
                args: args.to_vec(),
            })),
            _ => Err(e),
        },
    }
}

/// How much a notice matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// What a script printed.
    Print,
    Info,
    Warning,
    Error,
    /// The script was disabled.
    Disabled,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Print => "print",
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
            Level::Disabled => "disabled",
        }
    }
}

/// What the log and the shell's socket hear about scripts.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub script: String,
    pub level: Level,
    pub message: String,
}

impl Notice {
    /// As a `script` event on the socket.
    pub fn event(&self) -> Value {
        json!({ "event": "script", "script": self.script, "level": self.level.name(), "message": self.message })
    }
}

/// What a scripted layout's workspace needs to know of its definition.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutSpec {
    pub gaps: bool,
    pub sequential: bool,
    pub fallback: Kind,
    pub cycle: bool,
    pub state: Value,
    pub hooks: Vec<&'static str>,
    /// A plugin's layout: it never hides, covers or moves away a secret
    /// window (`script::layout`).
    pub plugin: bool,
}

/// Where the scripts come from.
#[derive(Debug, Clone)]
enum Source {
    /// The folder in the settings (none: no files).
    Files,
    /// Given as text (tests): (name, source), in order.
    Texts(Vec<(String, String)>),
}

struct Host {
    settings: Settings,
    source: Source,
    scripts: Vec<Script>,
    /// `script eval`'s own VM, made at the first eval.
    eval: Option<Script>,
    /// Each script's `metator.store`, as last taken.
    store: BTreeMap<String, Value>,
    store_version: u64,
    notices: Vec<Notice>,
    /// Changes whenever what the scripts define may have changed (a load,
    /// a script disabled): layouts compute again, bindings register again.
    generation: u64,
    /// Warnings said once per generation.
    warned: BTreeSet<String>,
    /// A script ran a hook, an action or a timer since the store was taken.
    dirty_store: bool,
}

/// The scripts, shared by the model (scripted layouts, rules) and the
/// connection (hooks, bindings, actions, the socket). Every call takes the
/// lock with `try_lock`: a script can never reach back into metator while
/// one of its own calls runs, and if it somehow did, the inner call would
/// find the scripts busy and use the built-in behaviour instead of
/// deadlocking.
#[derive(Clone)]
pub struct Scripts {
    host: Arc<Mutex<Host>>,
}

impl std::fmt::Debug for Scripts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.host.try_lock() {
            Ok(h) => f
                .debug_struct("Scripts")
                .field("scripts", &h.scripts.iter().map(|s| &s.name).collect::<Vec<_>>())
                .field("generation", &h.generation)
                .finish(),
            Err(_) => f.write_str("Scripts(busy)"),
        }
    }
}

/// The scripts of the enabled plugins that may run, those that may not
/// said in the log. Nothing is read when none is enabled.
pub fn plugin_scripts(cfg: &victi_config::PluginsConfig) -> Vec<victi_config::plugin::MetatorScript> {
    if cfg.enabled.is_empty() {
        return Vec::new();
    }
    let (list, skipped) = victi_config::plugin::metator_scripts(cfg);
    for (id, why) in skipped {
        tracing::warn!("plugin {id}: its scripts are not loaded: {why}");
    }
    list
}

/// The scripts of a folder: `init.luau` first, then the other `*.luau`
/// files by name, without the `*.d.luau` type definitions.
pub fn files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            p.is_file() && name.ends_with(".luau") && !name.ends_with(".d.luau") && !name.starts_with('.')
        })
        .collect();
    files.sort_by_key(|p| (p.file_name().and_then(|n| n.to_str()) != Some("init.luau"), p.clone()));
    files
}

impl Host {
    fn notice(&mut self, script: &str, level: Level, message: String) {
        match level {
            Level::Print => tracing::info!("script {script}: {message}"),
            Level::Info => tracing::info!("script {script}: {message}"),
            Level::Warning => tracing::warn!("script {script}: {message}"),
            Level::Error | Level::Disabled => tracing::warn!("script {script}: {message}"),
        }
        if self.notices.len() < 512 {
            self.notices.push(Notice {
                script: script.to_owned(),
                level,
                message,
            });
        }
    }

    /// A warning said once per generation.
    fn warn_once(&mut self, script: &str, message: String) {
        if self.warned.len() < 256 && self.warned.insert(format!("{script}: {message}")) {
            self.notice(script, Level::Warning, message);
        }
    }

    /// Takes what a script printed into notices, and its orders.
    fn drain(&mut self, i: usize) -> Vec<Order> {
        let prints = std::mem::take(&mut self.scripts[i].prints);
        let name = self.scripts[i].name.clone();
        for p in prints {
            self.notice(&name, Level::Print, p);
        }
        std::mem::take(&mut self.scripts[i].orders)
    }

    /// After a call: a failure is said, and the script disabled after too
    /// many in a row.
    fn after_call(&mut self, i: usize, called: &Called) {
        if let Called::Failed(why) = called {
            let name = self.scripts[i].name.clone();
            self.notice(&name, Level::Error, why.clone());
            self.check_failures(i);
        }
    }

    fn check_failures(&mut self, i: usize) {
        let s = &self.scripts[i];
        if s.running() && s.failures >= self.settings.max_failures.max(1) {
            let why = format!(
                "disabled after {} failures in a row (the last: {})",
                s.failures,
                s.last_error.as_deref().unwrap_or("?")
            );
            let name = s.name.clone();
            self.take_store(i);
            self.scripts[i].disable(why.clone());
            self.generation += 1;
            self.warned.clear();
            self.notice(&name, Level::Disabled, why);
        }
    }

    /// Keeps a running script's store before its VM goes.
    fn take_store(&mut self, i: usize) {
        if let Some(store) = self.scripts[i].store() {
            let name = self.scripts[i].name.clone();
            if self.store.get(&name) != Some(&store) {
                self.store.insert(name, store);
                self.store_version += 1;
            }
        }
    }

    fn load_one(&mut self, name: &str, path: Option<PathBuf>, source: String, now: Instant) -> Script {
        let store = self.store.get(name).cloned();
        let script = Script::load(name, path, source, &self.settings, store.as_ref(), now);
        match &script.status {
            Status::Running => {
                let what = script
                    .with_registry(|r| {
                        format!(
                            "{} layouts, {} hooks, {} rules, {} bindings, {} actions, {} timers",
                            r.layouts.len(),
                            r.hooks.len(),
                            r.rules.len(),
                            r.binds.len(),
                            r.actions.len(),
                            r.timers.len()
                        )
                    })
                    .unwrap_or_default();
                let ms = script.time.as_secs_f64() * 1000.0;
                self.notice(name, Level::Info, format!("loaded in {ms:.1} ms: {what}"));
            }
            Status::Failed(why) => self.notice(name, Level::Error, format!("not loaded: {why}")),
            Status::Disabled(_) => {}
        }
        script
    }

    /// Loads every script again from its source: what the old VMs kept in
    /// `metator.store` goes over to the new ones.
    fn load_all(&mut self, now: Instant) {
        for i in 0..self.scripts.len() {
            self.take_store(i);
        }
        let mut scripts = Vec::new();
        if self.settings.enabled {
            let sources: Vec<(String, Option<PathBuf>, String)> = match &self.source {
                Source::Texts(texts) => texts.iter().map(|(n, s)| (n.clone(), None, s.clone())).collect(),
                Source::Files => {
                    let dir = self.settings.dir.clone();
                    let mut out = Vec::new();
                    for path in dir.as_deref().map(files).unwrap_or_default() {
                        let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("script").to_owned();
                        match std::fs::metadata(&path) {
                            Ok(m) if m.len() > 1 << 20 => {
                                self.notice(&name, Level::Error, "not loaded: larger than 1 MB".into());
                                continue;
                            }
                            _ => {}
                        }
                        match std::fs::read_to_string(&path) {
                            Ok(text) => out.push((name, Some(path), text)),
                            Err(e) => self.notice(&name, Level::Error, format!("not loaded: {}: {e}", path.display())),
                        }
                    }
                    out
                }
            };
            for (name, path, text) in sources {
                if scripts.iter().any(|s: &Script| s.name == name) {
                    continue;
                }
                scripts.push(self.load_one(&name, path, text, now));
            }
        }
        // The enabled plugins' scripts, each with its grants.
        for p in self.settings.plugins.clone() {
            if scripts.iter().any(|s: &Script| s.name == p.name) {
                continue;
            }
            let grant = engine::PluginGrant {
                id: p.id.clone(),
                options: serde_json::to_value(&p.options).unwrap_or(Value::Null),
                wm: p.wm.clone(),
                run: p.run.clone(),
            };
            let store = self.store.get(&p.name).cloned();
            let script = Script::load_with(
                &p.name,
                Some(p.path.clone()),
                p.source.clone(),
                &self.settings,
                store.as_ref(),
                now,
                Some(&grant),
            );
            match &script.status {
                Status::Running => self.notice(&p.name, Level::Info, "loaded (a plugin)".into()),
                Status::Failed(why) => self.notice(&p.name, Level::Error, format!("not loaded: {why}")),
                Status::Disabled(_) => {}
            }
            scripts.push(script);
        }
        self.scripts = scripts;
        self.generation += 1;
        self.warned.clear();
        self.register_names();
        self.check_duplicates();
    }

    /// Registers the scripted layouts' names for `set-layout` and the rest.
    fn register_names(&self) {
        for s in &self.scripts {
            s.with_registry(|r| {
                for (name, _) in &r.layouts {
                    Kind::script(name);
                }
            });
        }
    }

    /// Two scripts that define the same layout, action or chord: the later
    /// one wins, and the log says so.
    fn check_duplicates(&mut self) {
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        let mut warnings = Vec::new();
        for s in &self.scripts {
            let names = s
                .with_registry(|r| {
                    let mut v: Vec<String> = r.layouts.iter().map(|(n, _)| format!("layout {n}")).collect();
                    v.extend(r.actions.iter().map(|(n, _)| format!("action {n}")));
                    v.extend(r.binds.iter().map(|(c, _)| format!("binding {c}")));
                    v
                })
                .unwrap_or_default();
            for n in names {
                if let Some(other) = seen.insert(n.clone(), s.name.clone()) {
                    warnings.push((
                        s.name.clone(),
                        format!("{n} is also defined by {other}; this one is used"),
                    ));
                }
            }
        }
        for (script, w) in warnings {
            self.warn_once(&script, w);
        }
    }

    /// The script (index) that defines a layout: the last loaded.
    fn layout_owner(&self, name: &str) -> Option<usize> {
        (0..self.scripts.len()).rev().find(|&i| {
            self.scripts[i]
                .with_registry(|r| r.layouts.iter().any(|(n, _)| n == name))
                .unwrap_or(false)
        })
    }

    fn action_owner(&self, name: &str) -> Option<usize> {
        (0..self.scripts.len()).rev().find(|&i| {
            self.scripts[i]
                .with_registry(|r| r.actions.iter().any(|(n, _)| n == name))
                .unwrap_or(false)
        })
    }

    fn binding_owner(&self, chord: &str) -> Option<usize> {
        (0..self.scripts.len()).rev().find(|&i| {
            self.scripts[i]
                .with_registry(|r| r.binds.iter().any(|(c, _)| c.to_string() == chord))
                .unwrap_or(false)
        })
    }

    /// Calls a script function chosen from the registry with data
    /// arguments; the arguments are read-only tables.
    fn call_with(
        &mut self,
        i: usize,
        model: Option<&Value>,
        pick: impl FnOnce(&engine::Registry) -> Option<mlua::Function>,
        args: Vec<Value>,
    ) -> Called {
        let settings = self.settings.clone();
        // A plugin's script is never told a secret window's title: not in
        // the model it reads, not in what it is called with.
        let (model, args) = if self.scripts[i].plugin {
            let mut model = model.cloned();
            if let Some(m) = &mut model {
                snapshot::without_secret_titles(m);
            }
            let mut args = args;
            args.iter_mut().for_each(snapshot::without_secret_titles);
            (model, args)
        } else {
            (model.cloned(), args)
        };
        let called = self.scripts[i].call(&settings, Instant::now(), model.as_ref(), |lua| {
            let f = lua.app_data_ref::<engine::Registry>().and_then(|r| pick(&r));
            let Some(f) = f else {
                return Ok(None);
            };
            let args = args
                .iter()
                .map(|a| data::to_lua(lua, a, true))
                .collect::<mlua::Result<Vec<_>>>()?;
            Ok(Some((f, args)))
        });
        self.after_call(i, &called);
        called
    }

    /// Applies the orders of a call (`Order`s), collected.
    fn run_hooks(&mut self, events: &[(&'static str, Value)], model: &Value) -> Vec<Order> {
        let mut orders = Vec::new();
        for i in 0..self.scripts.len() {
            if !self.scripts[i].running() {
                continue;
            }
            let count = self.scripts[i].with_registry(|r| r.hooks.len()).unwrap_or(0);
            if count == 0 {
                continue;
            }
            for (event, payload) in events {
                for h in 0..count {
                    let matches = self.scripts[i]
                        .with_registry(|r| r.hooks.get(h).is_some_and(|(e, _)| e == event))
                        .unwrap_or(false);
                    if !matches || !self.scripts[i].running() {
                        continue;
                    }
                    let mut ev = payload.clone();
                    if let Value::Object(map) = &mut ev {
                        map.insert("event".into(), json!(event));
                    }
                    self.dirty_store = true;
                    self.call_with(i, Some(model), |r| r.hooks.get(h).map(|(_, f)| f.clone()), vec![ev]);
                    orders.extend(self.drain(i));
                }
            }
        }
        orders
    }
}

/// Merges a rule's properties over what earlier rules said.
fn merge(into: &mut Resolved, from: &Resolved) {
    macro_rules! take {
        ($($field:ident),*) => {
            $(if from.$field.is_some() { into.$field = from.$field.clone(); })*
        };
    }
    take!(
        floating,
        size,
        position,
        workspace,
        output,
        column_width,
        fullscreen,
        maximized,
        focus,
        opacity,
        layout,
        always_on_top,
        all_workspaces,
        snap
    );
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

impl Scripts {
    fn make(settings: Settings, source: Source) -> Scripts {
        Scripts {
            host: Arc::new(Mutex::new(Host {
                settings,
                source,
                scripts: Vec::new(),
                eval: None,
                store: BTreeMap::new(),
                store_version: 0,
                notices: Vec::new(),
                generation: 0,
                warned: BTreeSet::new(),
                dirty_store: false,
            })),
        }
    }

    /// The scripts of the settings' folder, loaded, with the stores kept
    /// from an earlier run. The folder gets the type definitions
    /// (`metator.d.luau`) if it has none.
    pub fn new(settings: Settings, store: BTreeMap<String, Value>) -> Scripts {
        if let Some(dir) = settings.dir.as_deref().filter(|d| d.is_dir() && settings.enabled) {
            let types = dir.join("metator.d.luau");
            if !types.exists() {
                match std::fs::write(&types, TYPES) {
                    Ok(()) => tracing::info!("scripts: wrote the type definitions to {}", types.display()),
                    Err(e) => tracing::debug!("scripts: {}: {e}", types.display()),
                }
            }
        }
        let scripts = Scripts::make(settings, Source::Files);
        scripts.set_store(store);
        scripts.reload();
        scripts
    }

    /// Scripts given as text, (name, source) in load order: for tests and
    /// for embedding.
    pub fn from_texts(settings: Settings, texts: &[(&str, &str)]) -> Scripts {
        Scripts::with_texts(settings, texts, BTreeMap::new())
    }

    /// The same, with the stores kept from an earlier run.
    pub fn with_texts(settings: Settings, texts: &[(&str, &str)], store: BTreeMap<String, Value>) -> Scripts {
        let scripts = Scripts::make(
            settings,
            Source::Texts(texts.iter().map(|(n, s)| ((*n).to_owned(), (*s).to_owned())).collect()),
        );
        scripts.set_store(store);
        scripts.reload();
        scripts
    }

    /// What the scripts asked for outside a call (at their top level when
    /// they loaded), to apply in the update.
    pub fn take_orders(&self) -> Vec<Order> {
        self.with(|h| {
            let mut orders = Vec::new();
            for i in 0..h.scripts.len() {
                orders.extend(h.drain(i));
            }
            orders
        })
        .unwrap_or_default()
    }

    /// A notice of metator's own about the scripts (a binding that cannot
    /// be registered), said once per generation.
    pub fn warn(&self, script: &str, message: String) {
        self.with(|h| h.warn_once(script, message));
    }

    fn with<R>(&self, f: impl FnOnce(&mut Host) -> R) -> Option<R> {
        match self.host.try_lock() {
            Ok(mut host) => Some(f(&mut host)),
            Err(TryLockError::Poisoned(p)) => Some(f(&mut p.into_inner())),
            Err(TryLockError::WouldBlock) => {
                tracing::warn!("scripts: called while a script runs; the built-in behaviour is used");
                None
            }
        }
    }

    /// The enabled plugins' scripts: whether they changed (then the
    /// caller reloads, inside an update).
    pub fn set_plugins(&self, plugins: Vec<victi_config::plugin::MetatorScript>) -> bool {
        self.with(|h| {
            if h.settings.plugins == plugins {
                return false;
            }
            h.settings.plugins = plugins;
            true
        })
        .unwrap_or(false)
    }

    /// Loads every script again (their files changed, `script reload`).
    pub fn reload(&self) {
        self.with(|h| h.load_all(Instant::now()));
    }

    /// Changes whenever what the scripts define may have changed.
    pub fn generation(&self) -> u64 {
        self.with(|h| h.generation).unwrap_or(0)
    }

    pub fn settings(&self) -> Settings {
        self.with(|h| h.settings.clone()).unwrap_or_default()
    }

    /// What the log and the socket have not heard yet.
    pub fn take_notices(&self) -> Vec<Notice> {
        self.with(|h| std::mem::take(&mut h.notices)).unwrap_or_default()
    }

    // Layouts -------------------------------------------------------------

    /// The scripted layouts there are now, with whether each goes in the
    /// default cycle; each name once, in load order.
    pub fn layouts(&self) -> Vec<(&'static str, bool)> {
        self.with(|h| {
            let mut out: Vec<(&'static str, bool)> = Vec::new();
            for s in h.scripts.iter().filter(|s| s.running()) {
                s.with_registry(|r| {
                    for (name, def) in &r.layouts {
                        let Kind::Script(n) = Kind::script(name) else {
                            continue;
                        };
                        out.retain(|(o, _)| *o != n);
                        out.push((n, def.cycle));
                    }
                });
            }
            out
        })
        .unwrap_or_default()
    }

    pub fn layout_spec(&self, name: &str) -> Option<LayoutSpec> {
        self.with(|h| {
            let i = h.layout_owner(name)?;
            let plugin = h.scripts[i].plugin;
            h.scripts[i].with_registry(|r| {
                let (_, d) = r.layouts.iter().find(|(n, _)| n == name)?;
                Some(LayoutSpec {
                    plugin,
                    gaps: d.gaps,
                    sequential: d.sequential,
                    fallback: d.fallback,
                    cycle: d.cycle,
                    state: d.state.clone(),
                    hooks: d.hooks.iter().map(|(h, _)| *h).collect(),
                })
            })?
        })
        .flatten()
    }

    /// Calls a scripted layout's function (`arrange` or a hook); `None` if
    /// there is none or it failed (said and counted).
    pub fn layout_call(&self, name: &str, hook: &str, args: Vec<Value>) -> Option<Value> {
        self.with(|h| {
            let i = h.layout_owner(name)?;
            let called = h.call_with(
                i,
                None,
                |r| {
                    let (_, d) = r.layouts.iter().find(|(n, _)| n == name)?;
                    if hook == "arrange" {
                        Some(d.arrange.clone())
                    } else {
                        d.hooks.iter().find(|(h, _)| *h == hook).map(|(_, f)| f.clone())
                    }
                },
                args,
            );
            let _ = h.drain(i);
            match called {
                Called::Done(v) => Some(v),
                _ => None,
            }
        })
        .flatten()
    }

    /// A scripted layout's result could not be used: a failure of its
    /// script.
    pub fn layout_failed(&self, name: &str, why: &str) {
        self.with(|h| {
            if let Some(i) = h.layout_owner(name) {
                let script = h.scripts[i].name.clone();
                h.scripts[i].fail(format!("layout {name}: {why}"));
                h.notice(&script, Level::Error, format!("layout {name}: {why}"));
                h.check_failures(i);
            }
        });
    }

    /// Something a scripted layout returned was changed to be usable.
    pub fn layout_warning(&self, name: &str, message: &str) {
        self.with(|h| {
            let script = h
                .layout_owner(name)
                .map_or_else(|| name.to_owned(), |i| h.scripts[i].name.clone());
            h.warn_once(&script, format!("layout {name}: {message}"));
        });
    }

    // Rules ---------------------------------------------------------------

    /// The script rules for a window that opens, merged over `out` (what
    /// the configured rules said), in load order. `secret`: the window rules
    /// mark it secret (`crate::rules::is_secret`: a password, polkit or
    /// secret prompt, a portal picker, a window marked secret): no plugin's
    /// rule applies to it, by pattern or by function, so it opens as
    /// metator's own rules and the person's place it, with the keyboard. A
    /// plugin's rule sets only what its grant allows
    /// ([`engine::RULE_PROPERTIES`]); a function's answer that sets more is
    /// a failure of its script.
    pub fn apply_rules(&self, id: WindowId, info: &WindowInfo, secret: bool, out: &mut Resolved) {
        let window = snapshot::info(id, info, secret);
        self.with(|h| {
            for i in 0..h.scripts.len() {
                if h.scripts[i].plugin && secret {
                    continue;
                }
                let n = h.scripts[i].with_registry(|r| r.rules.len()).unwrap_or(0);
                for k in 0..n {
                    if !h.scripts[i].running() {
                        break;
                    }
                    enum Step {
                        Fixed(bool, Resolved),
                        Call(bool),
                    }
                    let step = h.scripts[i].with_registry(|r| {
                        let rule = &r.rules[k];
                        match (&rule.matcher, &rule.props) {
                            (Matcher::Patterns { app_id, title }, RuleProps::Fixed(p)) => {
                                let ok = |pat: &Option<crate::rules::Pattern>, key: &str| {
                                    pat.as_ref()
                                        .is_none_or(|p| p.matches(window[key].as_str().unwrap_or("")))
                                };
                                Step::Fixed(ok(app_id, "app_id") && ok(title, "title"), p.clone())
                            }
                            (Matcher::Function(_), RuleProps::Fixed(_)) => Step::Call(true),
                            _ => Step::Call(false),
                        }
                    });
                    match step {
                        Some(Step::Fixed(true, p)) => merge(out, &p),
                        Some(Step::Call(fixed)) => {
                            let called = h.call_with(
                                i,
                                None,
                                |r| match &r.rules.get(k)?.matcher {
                                    Matcher::Function(f) => Some(f.clone()),
                                    Matcher::Patterns { .. } => None,
                                },
                                vec![window.clone()],
                            );
                            let _ = h.drain(i);
                            let Called::Done(v) = called else {
                                continue;
                            };
                            if fixed {
                                if truthy(&v)
                                    && let Some(RuleProps::Fixed(p)) = h.scripts[i]
                                        .with_registry(|r| match &r.rules[k].props {
                                            RuleProps::Fixed(p) => Some(RuleProps::Fixed(p.clone())),
                                            RuleProps::Returned => None,
                                        })
                                        .flatten()
                                {
                                    merge(out, &p);
                                }
                            } else if truthy(&v) {
                                let read = engine::read_props(&v).and_then(|p| {
                                    let s = &h.scripts[i];
                                    match engine::plugin_props_refused(&p, s.control) {
                                        Some(why) if s.plugin => Err(why),
                                        _ => Ok(p),
                                    }
                                });
                                match read {
                                    Ok(p) => merge(out, &p),
                                    Err(e) => {
                                        let name = h.scripts[i].name.clone();
                                        h.scripts[i].fail(format!("rule {}: {e}", k + 1));
                                        h.notice(&name, Level::Error, format!("rule {}: {e}", k + 1));
                                        h.check_failures(i);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        });
    }

    // Hooks, bindings, actions, timers -----------------------------------

    /// Whether any script listens to any event.
    pub fn has_hooks(&self) -> bool {
        self.with(|h| {
            h.scripts
                .iter()
                .any(|s| s.running() && s.with_registry(|r| !r.hooks.is_empty()).unwrap_or(false))
        })
        .unwrap_or(false)
    }

    /// Runs the hooks for these events (each script's in the order they
    /// were registered, scripts in load order) with the model as it is.
    pub fn fire(&self, events: &[(&'static str, Value)], model: &Value) -> Vec<Order> {
        if events.is_empty() {
            return Vec::new();
        }
        self.with(|h| h.run_hooks(events, model)).unwrap_or_default()
    }

    /// The key bindings the scripts define: a function's runs it
    /// ([`Call::Binding`]), an action's runs that action. For a chord bound
    /// by two scripts, the later one.
    pub fn bindings(&self) -> Vec<(victi_config::Chord, Bound)> {
        self.with(|h| {
            let mut out: Vec<(victi_config::Chord, Bound)> = Vec::new();
            for s in h.scripts.iter().filter(|s| s.running()) {
                s.with_registry(|r| {
                    for (chord, bound) in &r.binds {
                        out.retain(|(c, _)| c != chord);
                        let action = match bound {
                            Bind::Function(_) => Bound::Script(Call::Binding {
                                chord: chord.to_string(),
                            }),
                            Bind::Run(a) => a.clone(),
                        };
                        out.push((chord.clone(), action));
                    }
                });
            }
            out
        })
        .unwrap_or_default()
    }

    /// The actions the scripts define, by name.
    pub fn actions(&self) -> Vec<String> {
        self.with(|h| {
            let mut out: Vec<String> = Vec::new();
            for s in h.scripts.iter().filter(|s| s.running()) {
                s.with_registry(|r| out.extend(r.actions.iter().map(|(n, _)| n.clone())));
            }
            out.sort();
            out.dedup();
            out
        })
        .unwrap_or_default()
    }

    /// Runs a script's action or binding with the model as it is; what it
    /// asks for comes back. An error says why it did not run.
    pub fn run_call(&self, call: &Call, model: &Value) -> Result<Vec<Order>, String> {
        self.with(|h| {
            let (i, args) = match call {
                Call::Action { name, args } => (
                    h.action_owner(name)
                        .ok_or_else(|| format!("unknown action \"{name}\""))?,
                    args.iter().map(|a| json!(a)).collect::<Vec<_>>(),
                ),
                Call::Binding { chord } => (
                    h.binding_owner(chord)
                        .ok_or_else(|| format!("no script binds {chord}"))?,
                    vec![json!(chord)],
                ),
                Call::SetLayout { name } => return Err(format!("set-layout {name} is not a script's call")),
            };
            h.dirty_store = true;
            let called = h.call_with(
                i,
                Some(model),
                |r| match call {
                    Call::Action { name, .. } => r.actions.iter().find(|(n, _)| n == name).map(|(_, f)| f.clone()),
                    Call::Binding { chord } => {
                        r.binds
                            .iter()
                            .find(|(c, _)| c.to_string() == *chord)
                            .and_then(|(_, b)| match b {
                                Bind::Function(f) => Some(f.clone()),
                                Bind::Run(_) => None,
                            })
                    }
                    Call::SetLayout { .. } => None,
                },
                args,
            );
            let orders = h.drain(i);
            match called {
                Called::Failed(why) => Err(why),
                _ => Ok(orders),
            }
        })
        .unwrap_or_else(|| Err("the scripts are busy".into()))
    }

    /// When the next timer is due.
    pub fn next_due(&self) -> Option<Instant> {
        self.with(|h| {
            h.scripts
                .iter()
                .filter(|s| s.running())
                .filter_map(|s| s.with_registry(|r| r.timers.iter().map(|t| t.due).min()).flatten())
                .min()
        })
        .flatten()
    }

    /// Runs the timers due at `now`; what they ask for comes back.
    pub fn run_due(&self, now: Instant, model: &Value) -> Vec<Order> {
        self.with(|h| {
            let mut orders = Vec::new();
            for i in 0..h.scripts.len() {
                let due: Vec<u32> = h.scripts[i]
                    .with_registry(|r| r.timers.iter().filter(|t| t.due <= now).map(|t| t.id).collect())
                    .unwrap_or_default();
                for id in due {
                    let f = h.scripts[i]
                        .with_registry_mut(|r| {
                            let pos = r.timers.iter().position(|t| t.id == id)?;
                            let f = r.timers[pos].f.clone();
                            match r.timers[pos].every {
                                Some(every) => {
                                    let t = &mut r.timers[pos];
                                    t.due += every;
                                    if t.due <= now {
                                        t.due = now + every;
                                    }
                                }
                                None => {
                                    r.timers.remove(pos);
                                }
                            }
                            Some(f)
                        })
                        .flatten();
                    let Some(f) = f else {
                        continue;
                    };
                    h.dirty_store = true;
                    h.call_with(i, Some(model), move |_| Some(f), vec![json!(id)]);
                    orders.extend(h.drain(i));
                }
            }
            orders
        })
        .unwrap_or_default()
    }

    // The store -----------------------------------------------------------

    /// Every script's `metator.store` as last kept, and a version that
    /// changes when one does.
    pub fn store(&self) -> (BTreeMap<String, Value>, u64) {
        self.with(|h| {
            if std::mem::take(&mut h.dirty_store) {
                for i in 0..h.scripts.len() {
                    h.take_store(i);
                }
            }
            (h.store.clone(), h.store_version)
        })
        .unwrap_or_default()
    }

    /// The stores to start from (the state file's), before loading.
    pub fn set_store(&self, store: BTreeMap<String, Value>) {
        self.with(|h| h.store = store);
    }

    // The socket ------------------------------------------------------------

    /// `script list`.
    pub fn list(&self) -> Value {
        self.with(|h| {
            let list: Vec<Value> = h
                .scripts
                .iter()
                .map(|s| {
                    let (layouts, hooks, rules, bindings, actions, timers) = s
                        .with_registry(|r| {
                            (
                                r.layouts.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
                                r.hooks.iter().map(|(e, _)| *e).collect::<Vec<_>>(),
                                r.rules.len(),
                                r.binds.iter().map(|(c, _)| c.to_string()).collect::<Vec<_>>(),
                                r.actions.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
                                r.timers.len(),
                            )
                        })
                        .unwrap_or_default();
                    let why = match &s.status {
                        Status::Running => None,
                        Status::Failed(w) | Status::Disabled(w) => Some(w.clone()),
                    };
                    json!({
                        "name": s.name,
                        "path": s.path.as_ref().map(|p| p.display().to_string()),
                        "status": s.status.name(),
                        "why": why,
                        "layouts": layouts,
                        "hooks": hooks,
                        "rules": rules,
                        "bindings": bindings,
                        "actions": actions,
                        "timers": timers,
                        "calls": s.calls,
                        "errors": s.errors,
                        "failures": s.failures,
                        "last_error": s.last_error,
                        "time_ms": (s.time.as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
                        "memory": s.memory(),
                    })
                })
                .collect();
            json!(list)
        })
        .unwrap_or(Value::Null)
    }

    /// `script disable NAME`.
    pub fn disable(&self, name: &str) -> Result<(), String> {
        self.with(|h| {
            let i = h
                .scripts
                .iter()
                .position(|s| s.name == name)
                .ok_or_else(|| format!("no script \"{name}\""))?;
            h.take_store(i);
            h.scripts[i].disable("disabled from the socket".into());
            h.generation += 1;
            h.notice(name, Level::Disabled, "disabled from the socket".into());
            Ok(())
        })
        .unwrap_or_else(|| Err("the scripts are busy".into()))
    }

    /// `script enable NAME`: loads it again from its source.
    pub fn enable(&self, name: &str) -> Result<(), String> {
        self.with(|h| {
            let i = h
                .scripts
                .iter()
                .position(|s| s.name == name)
                .ok_or_else(|| format!("no script \"{name}\""))?;
            if h.scripts[i].running() {
                return Ok(());
            }
            let (path, mut source) = (h.scripts[i].path.clone(), h.scripts[i].source.clone());
            if let Some(p) = &path
                && let Ok(text) = std::fs::read_to_string(p)
            {
                source = text;
            }
            let script = h.load_one(name, path, source, Instant::now());
            h.scripts[i] = script;
            h.generation += 1;
            h.warned.clear();
            h.register_names();
            Ok(())
        })
        .unwrap_or_else(|| Err("the scripts are busy".into()))
    }

    /// `script eval CODE`: runs code in a VM of its own (kept between
    /// evals), with the model as it is; only when the settings allow it.
    pub fn eval(&self, code: &str, model: &Value) -> Result<(Value, Vec<Order>), String> {
        self.with(|h| {
            if !h.settings.eval {
                return Err("eval is off ([scripts] eval = true turns it on)".into());
            }
            let now = Instant::now();
            let settings = h.settings.clone();
            let eval = h
                .eval
                .get_or_insert_with(|| Script::load("eval", None, String::new(), &settings, None, now));
            let called = eval.eval(&settings, now, Some(model), code);
            let orders = std::mem::take(&mut eval.orders);
            let prints = std::mem::take(&mut eval.prints);
            // A failing eval is not a script's failure.
            eval.failures = 0;
            for p in prints {
                h.notice("eval", Level::Print, p);
            }
            match called {
                Called::Done(v) => Ok((v, orders)),
                Called::Missing => Ok((Value::Null, orders)),
                Called::Failed(why) => Err(why),
            }
        })
        .unwrap_or_else(|| Err("the scripts are busy".into()))
    }
}
