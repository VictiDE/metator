//! One script: a file of Luau with a VM of its own.
//!
//! - **The sandbox.** The VM has the base library, `coroutine`, `table`,
//!   `string`, `utf8`, `bit32`, `math`, `buffer` and `vector`; no `io`,
//!   `os`, `debug`, `require`, `loadstring`, `getfenv` or `setfenv`, and no
//!   way to load native code. Luau's sandbox is on (`Lua::sandbox`): the
//!   libraries and `metator` are read-only, a script's globals are its own.
//!   `math.random` starts from the same seed every time.
//! - **Memory.** Each VM has a heap cap (`[scripts] memory_mb`, 64 MB as
//!   scaena's scene logic has); an allocation past it is an error in the
//!   script, never in metator.
//! - **Budgets.** Every call (and the file's own top level when it loads)
//!   runs with a step budget and a deadline, checked by Luau's interrupt:
//!   at every loop turn and call, inside string matching and the garbage
//!   collector. Past either the call errors (with the file and line it was
//!   at) and keeps erroring until it returns, so a `pcall` cannot catch its
//!   way past it.
//! - **Errors** of a call are caught and described with file and line; they
//!   count as failures of the script ([`Script::failures`]); the host
//!   disables a script after `max_failures` in a row.
//!
//! What a script registers (layouts, hooks, rules, bindings, actions,
//! timers) is kept in its VM's registry; what its calls ask for (commands,
//! actions) is collected and handed back as [`Order`]s, so metator applies
//! it after the call, never during.

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mlua::{Function, Lua, LuaOptions, MultiValue, StdLib, Table, Value as LuaValue, VmState};
use serde_json::Value;

use crate::bindings::actions;
use crate::geom::{Point, Size};
use crate::layout::Kind;
use crate::model::{ScriptCommand, Target, WindowId, WorkspaceId};
use crate::rules::{Pattern, Position, Resolved};

use super::data;
use super::settings::Settings;
use super::{Order, events};

/// The fields of the `metator` table, as `metator.d.luau` declares them
/// (checked by `tests/script/api.rs`).
pub const API: &[&str] = &[
    "layout",
    "on",
    "rule",
    "bind",
    "action",
    "after",
    "every",
    "cancel",
    "state",
    "windows",
    "window",
    "focused",
    "outputs",
    "workspaces",
    "matches",
    "focus",
    "close",
    "move_to_workspace",
    "float",
    "set_size",
    "set_position",
    "set_layout",
    "maximize",
    "fullscreen",
    "minimize",
    "spawn",
    "run",
    "store",
    "script",
    "version",
];

/// What a plugin's script needs, for an entry of the `metator` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word {
    /// Every plugin with a `[metator]` part (no secret window's title, no
    /// rule on a secret window, no layout that hides one).
    Part,
    /// `wm = ["control"]`.
    Control,
    /// `wm = ["bindings"]`.
    Bindings,
    /// `wm = ["spawn"]` and the program in `[permissions] run`.
    Spawn,
}

/// Every door a plugin's metator part has to the windows and the focus:
/// each entry of the `metator` table ([`API`]), the word it needs
/// ([`restrict`] removes it without), and what it can do to what the
/// person types and sees. Nothing a plugin asks (a command, an action) is
/// applied while a secret window has the focus, nor to a secret window
/// (`Model::plugin_order_refused`). Checked whole against [`API`] by a
/// test: an entry added there without a line here fails it.
///
/// | entry | needs | what it can do |
/// |---|---|---|
/// | `layout` | part | places the windows of a workspace set to it (never a secret one: `script::layout`); its hooks choose the next window a focus key goes to |
/// | `on` | part | runs on events (what windows open, close, take the focus) |
/// | `rule` | part, `control` for some properties | how a window opens ([`RULE_PROPERTIES`]); never a secret window |
/// | `bind` | bindings | a key with a modifier runs its own function or one of VictiDE's actions |
/// | `action` | bindings | a named function, run by its own keys and `metator.run` |
/// | `after`, `every`, `cancel` | part | runs later, again and again |
/// | `state`, `windows`, `window`, `focused`, `outputs`, `workspaces`, `matches` | part | reads the windows (no secret window's title) |
/// | `focus` | control | gives a window the keyboard |
/// | `close` | control | asks a window to close |
/// | `move_to_workspace` | control | sends a window out of sight |
/// | `float`, `set_size`, `set_position` | control | moves a window, over others or off the screen |
/// | `set_layout` | control | switches a workspace's layout |
/// | `maximize`, `fullscreen` | control | covers the screen with a window |
/// | `minimize` | control | hides a window |
/// | `run` | control | runs VictiDE's actions (focus, close, switch workspace) and its own |
/// | `spawn` | spawn | starts a program its `run` lists, as the plugin's |
/// | `store`, `script`, `version` | part | its own data, its name, metator's version |
pub const PLUGIN_API: [(&str, Word); 30] = [
    ("layout", Word::Part),
    ("on", Word::Part),
    ("rule", Word::Part),
    ("bind", Word::Bindings),
    ("action", Word::Bindings),
    ("after", Word::Part),
    ("every", Word::Part),
    ("cancel", Word::Part),
    ("state", Word::Part),
    ("windows", Word::Part),
    ("window", Word::Part),
    ("focused", Word::Part),
    ("outputs", Word::Part),
    ("workspaces", Word::Part),
    ("matches", Word::Part),
    ("focus", Word::Control),
    ("close", Word::Control),
    ("move_to_workspace", Word::Control),
    ("float", Word::Control),
    ("set_size", Word::Control),
    ("set_position", Word::Control),
    ("set_layout", Word::Control),
    ("maximize", Word::Control),
    ("fullscreen", Word::Control),
    ("minimize", Word::Control),
    ("spawn", Word::Spawn),
    ("run", Word::Control),
    ("store", Word::Part),
    ("script", Word::Part),
    ("version", Word::Part),
];

/// Where a script stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Running,
    /// Its file did not load (a syntax error, an error at its top level).
    Failed(String),
    /// Turned off: after repeated failures, or by `script disable`.
    Disabled(String),
}

impl Status {
    pub fn name(&self) -> &'static str {
        match self {
            Status::Running => "running",
            Status::Failed(_) => "failed",
            Status::Disabled(_) => "disabled",
        }
    }
}

/// The budget of the call that is running: steps left and a deadline.
#[derive(Debug)]
struct Budget {
    base: Instant,
    /// Nanoseconds after `base`; `u64::MAX` while nothing runs.
    deadline: AtomicU64,
    steps: AtomicU64,
    /// The running call is past its deadline: every check fails.
    late: std::sync::atomic::AtomicBool,
    /// What the running call was given, for the message.
    given_steps: AtomicU64,
    given_ms: AtomicU64,
}

impl Budget {
    fn new() -> Budget {
        Budget {
            base: Instant::now(),
            deadline: AtomicU64::new(u64::MAX),
            steps: AtomicU64::new(u64::MAX),
            late: std::sync::atomic::AtomicBool::new(false),
            given_steps: AtomicU64::new(0),
            given_ms: AtomicU64::new(0),
        }
    }

    fn start(&self, time: Duration, steps: u64) {
        let deadline = self.base.elapsed().saturating_add(time).as_nanos();
        self.deadline
            .store(u64::try_from(deadline).unwrap_or(u64::MAX - 1), Ordering::Relaxed);
        self.steps.store(steps, Ordering::Relaxed);
        self.late.store(false, Ordering::Relaxed);
        self.given_steps.store(steps, Ordering::Relaxed);
        self.given_ms.store(time.as_millis() as u64, Ordering::Relaxed);
    }

    fn stop(&self) {
        self.deadline.store(u64::MAX, Ordering::Relaxed);
        self.steps.store(u64::MAX, Ordering::Relaxed);
    }

    /// Called by the interrupt: whether the call may go on.
    fn check(&self) -> Result<(), String> {
        let late = || format!("cut off: ran longer than {} ms", self.given_ms.load(Ordering::Relaxed));
        if self.late.load(Ordering::Relaxed) {
            return Err(late());
        }
        let left = self.steps.load(Ordering::Relaxed);
        if left == 0 {
            return Err(format!(
                "cut off: more than {} steps (loop turns and calls) in one call",
                self.given_steps.load(Ordering::Relaxed)
            ));
        }
        self.steps.store(left - 1, Ordering::Relaxed);
        // The clock every 32 steps: cheap enough, and fine enough.
        if left % 32 == 0 {
            let deadline = self.deadline.load(Ordering::Relaxed);
            if deadline != u64::MAX && self.base.elapsed().as_nanos() > u128::from(deadline) {
                // From now on every check fails until the call returns.
                self.late.store(true, Ordering::Relaxed);
                return Err(late());
            }
        }
        Ok(())
    }
}

/// A layout a script defines.
pub(crate) struct LayoutDef {
    pub arrange: Function,
    pub hooks: Vec<(&'static str, Function)>,
    pub gaps: bool,
    pub sequential: bool,
    pub fallback: Kind,
    pub cycle: bool,
    pub state: Value,
}

/// What a rule does when its matcher says yes.
pub(crate) enum RuleProps {
    /// Fixed properties.
    Fixed(Resolved),
    /// The matcher returns the properties itself (or nil).
    Returned,
}

pub(crate) enum Matcher {
    Function(Function),
    Patterns {
        app_id: Option<Pattern>,
        title: Option<Pattern>,
    },
}

pub(crate) struct RuleDef {
    pub matcher: Matcher,
    pub props: RuleProps,
}

/// What a key binding of a script runs.
pub(crate) enum Bind {
    Function(Function),
    /// An action by its name (a built-in one, a script's, `set-layout` of
    /// a scripted layout).
    Run(crate::bindings::Bound),
}

pub(crate) struct Timer {
    pub id: u32,
    pub due: Instant,
    pub every: Option<Duration>,
    pub f: Function,
}

/// Everything a script registered, kept in its VM.
#[derive(Default)]
pub(crate) struct Registry {
    pub layouts: Vec<(String, LayoutDef)>,
    pub hooks: Vec<(&'static str, Function)>,
    pub rules: Vec<RuleDef>,
    pub binds: Vec<(victi_config::Chord, Bind)>,
    pub actions: Vec<(String, Function)>,
    pub timers: Vec<Timer>,
    next_timer: u32,
}

/// What the running call asked for.
#[derive(Default)]
struct Outbox {
    orders: Vec<Order>,
    prints: Vec<String>,
}

/// The model as of this call, for `metator.state()` and its friends.
struct Snapshot(Value);

/// The time of this call, for timers.
struct Clock(Instant);

/// A call's outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum Called {
    /// The script has nothing to call there.
    Missing,
    /// It ran and returned this, and asked for these.
    Done(Value),
    /// It failed: why, with file and line where known.
    Failed(String),
}

/// One script and its VM.
pub struct Script {
    pub name: String,
    /// The file it was loaded from; none for a script given as text.
    pub path: Option<PathBuf>,
    pub source: String,
    /// A plugin's script: it is never told a secret window's title
    /// ([`super::snapshot::without_secret_titles`]), and its rules never
    /// apply to a secret window.
    pub plugin: bool,
    /// A plugin's script given `wm = ["control"]`: its rules may set every
    /// property of [`RULE_PROPERTIES`]; without it, only those a plugin
    /// arranges with.
    pub control: bool,
    lua: Option<Lua>,
    budget: Arc<Budget>,
    pub status: Status,
    /// Failed calls in a row.
    pub failures: u32,
    pub calls: u64,
    pub errors: u64,
    pub time: Duration,
    pub last_error: Option<String>,
    /// What its calls printed and asked for, until taken.
    pub prints: Vec<String>,
    pub orders: Vec<Order>,
}

impl std::fmt::Debug for Script {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Script")
            .field("name", &self.name)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// An error as one line (or a few) with the file and line it happened at.
pub fn describe(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { traceback, cause } => {
            let inner = describe(cause);
            // A Rust function the script called failed: the line of the call.
            let at = traceback
                .lines()
                .map(str::trim)
                .find(|l| l.contains(".luau:"))
                .and_then(|l| l.split_whitespace().next())
                .map(|l| l.trim_end_matches(':').to_owned());
            match at {
                Some(at) if !inner.starts_with(&at) => format!("{at}: {inner}"),
                _ => inner,
            }
        }
        mlua::Error::RuntimeError(m) => m.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::MemoryError(m) => format!("out of memory ({m})"),
        mlua::Error::WithContext { context, cause } => format!("{context}: {}", describe(cause)),
        other => other.to_string(),
    }
    .lines()
    .take(4)
    .collect::<Vec<_>>()
    .join(" / ")
}

/// Where the VM is now, as `file:line`, for a cut-off.
fn location(lua: &Lua) -> Option<String> {
    (0..8).find_map(|level| {
        lua.inspect_stack(level, |d| {
            let src = d.source().short_src.map(|s| s.into_owned())?;
            let line = d.current_line()?;
            (src != "[C]").then(|| format!("{src}:{line}"))
        })
        .flatten()
    })
}

fn rt(message: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(message.into())
}

/// A name for a layout or an action: lowercase letters, digits and dashes,
/// as the socket's words and `metator.toml` take them.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
}

/// A window named by a script: its id, or a table with `id`.
fn window_arg(v: &LuaValue) -> mlua::Result<WindowId> {
    match v {
        LuaValue::Integer(i) if *i >= 0 => Ok(WindowId(*i as u64)),
        LuaValue::Number(n) if *n >= 0.0 && n.fract() == 0.0 => Ok(WindowId(*n as u64)),
        LuaValue::Table(t) => window_arg(&t.get::<LuaValue>("id")?),
        other => Err(rt(format!(
            "a window is its id or a window table, not a {}",
            other.type_name()
        ))),
    }
}

fn opt_bool(v: &LuaValue) -> mlua::Result<Option<bool>> {
    match v {
        LuaValue::Nil => Ok(None),
        LuaValue::Boolean(b) => Ok(Some(*b)),
        other => Err(rt(format!("expected true or false, got a {}", other.type_name()))),
    }
}

/// What a plugin's script needs to set a rule's property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    /// Every plugin with a `[metator]` part: it arranges the window, and
    /// leaves where typing goes and what the person sees as they were.
    Arranging,
    /// `wm = ["control"]`: it decides what gets the keyboard, what is drawn
    /// over what, or where the window opens, out of the person's sight.
    Control,
}

/// Every property a rule may set (a script's `metator.rule`, by a table or
/// returned by its function), with what a plugin needs for it, and what it
/// can do to typing and to what the person sees. A property [`read_props`]
/// reads is read only if it is here: a new one is added here, with a
/// decision, or no rule can set it.
///
/// | property | needs | what it can do |
/// |---|---|---|
/// | `floating` | arranging | the window floats, centred where metator puts a new one |
/// | `size` | arranging | its size, within its own limits |
/// | `column_width` | arranging | its column's share of the screen |
/// | `layout` | arranging | the first window of a workspace chooses its layout |
/// | `focus` | control | `false`: it opens without the keyboard, so what the person types goes on into the window they were in |
/// | `always_on_top` | control | drawn over every other window: covers a prompt that opens under it |
/// | `fullscreen` | control | covers the whole screen, the bar included |
/// | `maximized` | control | covers the whole work area |
/// | `opacity` | control | `0`: invisible, still taking presses and the keyboard |
/// | `position` | control | anywhere, off the screen too (clamped to ±1e6) |
/// | `snap` | control | placed in a zone of the screen (half, a quarter, maximized) |
/// | `workspace` | control | opens on another workspace, out of sight |
/// | `output` | control | opens on another screen, out of sight |
/// | `all_workspaces` | control | shown on every workspace, over what the person switches to |
///
/// No plugin's rule applies to a secret window (a password, polkit or
/// secret prompt, a portal picker, a window marked secret: metator's
/// `rules::is_secret`), whatever it sets ([`super::Scripts::apply_rules`]).
pub const RULE_PROPERTIES: [(&str, Needs); 14] = [
    ("floating", Needs::Arranging),
    ("size", Needs::Arranging),
    ("column_width", Needs::Arranging),
    ("layout", Needs::Arranging),
    ("focus", Needs::Control),
    ("always_on_top", Needs::Control),
    ("fullscreen", Needs::Control),
    ("maximized", Needs::Control),
    ("opacity", Needs::Control),
    ("position", Needs::Control),
    ("snap", Needs::Control),
    ("workspace", Needs::Control),
    ("output", Needs::Control),
    ("all_workspaces", Needs::Control),
];

/// The properties of `props` a plugin without `control` may not set, by
/// name ([`RULE_PROPERTIES`]); empty when it may set them all.
pub fn needs_control(props: &Resolved) -> Vec<&'static str> {
    // Each field of a rule's properties, by its name: written out whole,
    // so a field added to `Resolved` fails to build here until it is named.
    let Resolved {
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
        snap,
    } = props;
    let set = [
        ("floating", floating.is_some()),
        ("size", size.is_some()),
        ("position", position.is_some()),
        ("workspace", workspace.is_some()),
        ("output", output.is_some()),
        ("column_width", column_width.is_some()),
        ("fullscreen", fullscreen.is_some()),
        ("maximized", maximized.is_some()),
        ("focus", focus.is_some()),
        ("opacity", opacity.is_some()),
        ("layout", layout.is_some()),
        ("always_on_top", always_on_top.is_some()),
        ("all_workspaces", all_workspaces.is_some()),
        ("snap", snap.is_some()),
    ];
    // One the table does not name needs `control`: no power without a
    // decision.
    set.iter()
        .filter(|(_, on)| *on)
        .filter(|(name, _)| {
            RULE_PROPERTIES
                .iter()
                .find(|(n, _)| n == name)
                .is_none_or(|(_, needs)| *needs == Needs::Control)
        })
        .map(|(n, _)| *n)
        .collect()
}

/// Why a plugin's rule may not set these properties, if it may not.
pub fn plugin_props_refused(props: &Resolved, control: bool) -> Option<String> {
    let strong = needs_control(props);
    (!control && !strong.is_empty()).then(|| {
        format!(
            "a rule of this plugin sets {}, which decide what gets the keyboard or what is seen: that needs wm = [\"control\"]; without it a plugin's rules only choose a window's layout, size, floating and column width",
            strong.join(", ")
        )
    })
}

/// Reads a rule's properties: the keys `[[rules]]` has, and `layout`,
/// `always_on_top`, `all_workspaces`, `snap` ([`RULE_PROPERTIES`]).
pub(crate) fn read_props(v: &Value) -> Result<Resolved, String> {
    let mut out = Resolved::default();
    let map = match v {
        Value::Object(map) => map,
        Value::Array(a) if a.is_empty() => return Ok(out),
        _ => return Err("a rule's properties are a table of keys".into()),
    };
    for (key, v) in map {
        if !RULE_PROPERTIES.iter().any(|(n, _)| n == key) {
            return Err(format!("a rule has no property \"{key}\""));
        }
        let num = |v: &Value| data::num(v).ok_or_else(|| format!("{key}: expected a number"));
        let flag = |v: &Value| v.as_bool().ok_or_else(|| format!("{key}: expected true or false"));
        let text = |v: &Value| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{key}: expected a string"))
        };
        let pair = |v: &Value, a: &str, b: &str| -> Result<(f64, f64), String> {
            let get = |name: &str, at: usize| match v {
                Value::Object(m) => m.get(name).or_else(|| m.get(&(at + 1).to_string())).and_then(data::num),
                Value::Array(l) => l.get(at).and_then(data::num),
                _ => None,
            };
            match (get(a, 0), get(b, 1)) {
                (Some(x), Some(y)) => Ok((x, y)),
                _ => Err(format!("{key}: expected {{{a}, {b}}} with two numbers")),
            }
        };
        match key.as_str() {
            "floating" => out.floating = Some(flag(v)?),
            "fullscreen" => out.fullscreen = Some(flag(v)?),
            "maximized" => out.maximized = Some(flag(v)?),
            "focus" => out.focus = Some(flag(v)?),
            "always_on_top" => out.always_on_top = Some(flag(v)?),
            "all_workspaces" => out.all_workspaces = Some(flag(v)?),
            "size" => {
                let (w, h) = pair(v, "w", "h")?;
                if !(1.0..=1e6).contains(&w) || !(1.0..=1e6).contains(&h) {
                    return Err("size: at least 1 x 1".into());
                }
                out.size = Some(Size::new(w.round() as i32, h.round() as i32));
            }
            "position" => {
                out.position = Some(match v.as_str() {
                    Some("centre" | "center") => Position::Centre,
                    Some(other) => return Err(format!("position: \"centre\" or {{x, y}}, not \"{other}\"")),
                    None => {
                        let (x, y) = pair(v, "x", "y")?;
                        Position::At(Point::new(x.clamp(-1e6, 1e6) as i32, y.clamp(-1e6, 1e6) as i32))
                    }
                });
            }
            "workspace" => {
                let n = num(v)?;
                if n < 1.0 {
                    return Err("workspace: from 1".into());
                }
                out.workspace = Some(n.min(1e6) as usize);
            }
            "output" => out.output = Some(text(v)?),
            "column_width" => {
                let w = num(v)?;
                if !(0.1..=1.0).contains(&w) {
                    return Err("column_width: 0.1 to 1".into());
                }
                out.column_width = Some(w);
            }
            "opacity" => {
                let o = num(v)?;
                if !(0.0..=1.0).contains(&o) {
                    return Err("opacity: 0 to 1".into());
                }
                out.opacity = Some(o);
            }
            "layout" => {
                let name = text(v)?;
                if !valid_name(&name) {
                    return Err(format!("layout: no layout \"{name}\""));
                }
                out.layout = Some(Kind::script(&name));
            }
            "snap" => {
                let name = text(v)?;
                out.snap = Some(
                    crate::stack::snap::Zone::from_name(&name).ok_or_else(|| format!("snap: no zone \"{name}\""))?,
                );
            }
            other => return Err(format!("a rule has no property \"{other}\"")),
        }
    }
    Ok(out)
}

/// Registry, outbox and snapshot of the VM a callback runs in.
fn registry(lua: &Lua) -> mlua::Result<mlua::AppDataRefMut<'_, Registry>> {
    lua.app_data_mut::<Registry>().ok_or_else(|| rt("no registry"))
}

/// The plugin a VM's script belongs to: what it starts is started as the
/// plugin's ([`Order::PluginSpawn`]), never as the person's; what else it
/// asks is marked as a plugin's ([`Order::Plugin`]); and whether it was
/// given `control`, for its rules ([`RULE_PROPERTIES`]).
struct PluginOrigin(String, bool);

fn order(lua: &Lua, order: Order) -> mlua::Result<()> {
    let plugin = lua.app_data_ref::<PluginOrigin>().map(|p| p.0.clone());
    let order = match (plugin, order) {
        (Some(plugin), Order::Run(crate::bindings::Bound::Action(victi_config::Action::Spawn { command }))) => {
            Order::PluginSpawn { plugin, command }
        }
        (Some(_), order @ (Order::Model(_) | Order::Run(_))) => Order::Plugin(Box::new(order)),
        (_, order) => order,
    };
    let mut outbox = lua.app_data_mut::<Outbox>().ok_or_else(|| rt("no outbox"))?;
    if outbox.orders.len() >= 1024 {
        return Err(rt("more than 1024 commands in one call"));
    }
    outbox.orders.push(order);
    Ok(())
}

fn snapshot(lua: &Lua) -> Value {
    lua.app_data_ref::<Snapshot>()
        .map(|s| s.0.clone())
        .unwrap_or(Value::Null)
}

fn command(lua: &Lua, cmd: ScriptCommand) -> mlua::Result<()> {
    order(lua, Order::Model(cmd))
}

fn workspace_target(v: &LuaValue) -> mlua::Result<Target> {
    match v {
        LuaValue::Integer(n) if *n >= 1 => Ok(Target::Index(*n as usize)),
        LuaValue::Number(n) if *n >= 1.0 && n.fract() == 0.0 => Ok(Target::Index(*n as usize)),
        LuaValue::String(s) => Ok(Target::Named(s.to_string_lossy())),
        LuaValue::Table(t) => match t.get::<Option<f64>>("id")? {
            Some(id) if id >= 0.0 => Ok(Target::Id(WorkspaceId(id as u64))),
            _ => Err(rt("a workspace table needs its id")),
        },
        other => Err(rt(format!(
            "a workspace is its index (from 1), its name or a workspace table, not a {}",
            other.type_name()
        ))),
    }
}

/// The `metator` table: registering, reading, commanding.
fn install(lua: &Lua, name: &str, store: Option<&Value>) -> mlua::Result<()> {
    let m = lua.create_table()?;

    // Registering --------------------------------------------------------

    m.set(
        "layout",
        lua.create_function(|lua, (name, spec): (String, LuaValue)| {
            if !valid_name(&name) {
                return Err(rt(format!(
                    "layout name \"{name}\": lowercase letters, digits and dashes"
                )));
            }
            if Kind::builtin(&name).is_some() {
                return Err(rt(format!("\"{name}\" is a built-in layout")));
            }
            let def = match spec {
                LuaValue::Function(arrange) => LayoutDef {
                    arrange,
                    hooks: Vec::new(),
                    gaps: true,
                    sequential: false,
                    fallback: Kind::Grid,
                    cycle: true,
                    state: Value::Object(Default::default()),
                },
                LuaValue::Table(t) => {
                    let arrange = t
                        .get::<Option<Function>>("arrange")?
                        .ok_or_else(|| rt(format!("layout \"{name}\" needs an arrange function")))?;
                    let mut hooks = Vec::new();
                    for hook in super::layout::HOOKS {
                        if let Some(f) = t.get::<Option<Function>>(*hook)? {
                            hooks.push((*hook, f));
                        }
                    }
                    let fallback = match t.get::<Option<String>>("fallback")? {
                        None => Kind::Grid,
                        Some(f) => match Kind::builtin(&f) {
                            Some(k) if k != Kind::Columns => k,
                            _ => {
                                return Err(rt(format!(
                                    "fallback \"{f}\": one of master-stack, monocle, grid, spiral, dwindle"
                                )));
                            }
                        },
                    };
                    let state = match t.get::<LuaValue>("state")? {
                        LuaValue::Nil => Value::Object(Default::default()),
                        v @ LuaValue::Table(_) => data::from_lua(&v).map_err(rt)?,
                        other => return Err(rt(format!("state: a table, not a {}", other.type_name()))),
                    };
                    LayoutDef {
                        arrange,
                        hooks,
                        gaps: t.get::<Option<bool>>("gaps")?.unwrap_or(true),
                        sequential: t.get::<Option<bool>>("sequential")?.unwrap_or(false),
                        fallback,
                        cycle: t.get::<Option<bool>>("cycle")?.unwrap_or(true),
                        state,
                    }
                }
                other => {
                    return Err(rt(format!(
                        "layout \"{name}\": a table with arrange (or the arrange function), not a {}",
                        other.type_name()
                    )));
                }
            };
            let mut reg = registry(lua)?;
            if reg.layouts.iter().any(|(n, _)| *n == name) {
                return Err(rt(format!("layout \"{name}\" is defined twice")));
            }
            reg.layouts.push((name, def));
            Ok(())
        })?,
    )?;

    m.set(
        "on",
        lua.create_function(|lua, (event, f): (String, Function)| {
            let Some(event) = events::NAMES.iter().copied().find(|e| *e == event) else {
                return Err(rt(format!(
                    "no event \"{event}\" (one of {})",
                    events::NAMES.join(", ")
                )));
            };
            registry(lua)?.hooks.push((event, f));
            Ok(())
        })?,
    )?;

    m.set(
        "rule",
        lua.create_function(|lua, (matcher, props): (LuaValue, LuaValue)| {
            let matcher = match matcher {
                LuaValue::Function(f) => Matcher::Function(f),
                LuaValue::Table(t) => {
                    let pattern = |key: &str| -> mlua::Result<Option<Pattern>> {
                        match t.get::<Option<String>>(key)? {
                            Some(p) => Pattern::parse(&p).map(Some).map_err(rt),
                            None => Ok(None),
                        }
                    };
                    let (app_id, title) = (pattern("app_id")?, pattern("title")?);
                    if app_id.is_none() && title.is_none() {
                        return Err(rt("a rule's matcher table needs app_id or title"));
                    }
                    Matcher::Patterns { app_id, title }
                }
                other => {
                    return Err(rt(format!(
                        "a rule matches with a function or {{app_id=, title=}}, not a {}",
                        other.type_name()
                    )));
                }
            };
            let props = match (&matcher, props) {
                (_, t @ LuaValue::Table(_)) => {
                    let props = read_props(&data::from_lua(&t).map_err(rt)?).map_err(rt)?;
                    if let Some(p) = lua.app_data_ref::<PluginOrigin>()
                        && let Some(why) = plugin_props_refused(&props, p.1)
                    {
                        return Err(rt(why));
                    }
                    RuleProps::Fixed(props)
                }
                (Matcher::Function(_), LuaValue::Nil) => RuleProps::Returned,
                (_, other) => {
                    return Err(rt(format!(
                        "a rule's properties are a table, not a {}",
                        other.type_name()
                    )));
                }
            };
            let mut reg = registry(lua)?;
            if reg.rules.len() >= 256 {
                return Err(rt("more than 256 rules"));
            }
            reg.rules.push(RuleDef { matcher, props });
            Ok(())
        })?,
    )?;

    m.set(
        "bind",
        lua.create_function(|lua, (chord, what, args): (String, LuaValue, mlua::Variadic<String>)| {
            let chord = victi_config::Chord::from_str(&chord).map_err(|e| rt(format!("chord \"{chord}\": {e}")))?;
            let bound = match what {
                LuaValue::Function(f) => Bind::Function(f),
                LuaValue::String(s) => {
                    let name = s.to_string_lossy();
                    Bind::Run(super::parse_action(&name, &args).map_err(rt)?)
                }
                other => {
                    return Err(rt(format!(
                        "a binding runs a function or an action's name, not a {}",
                        other.type_name()
                    )));
                }
            };
            let mut reg = registry(lua)?;
            if reg.binds.iter().any(|(c, _)| *c == chord) {
                return Err(rt(format!("{chord} is bound twice")));
            }
            reg.binds.push((chord, bound));
            Ok(true)
        })?,
    )?;

    m.set(
        "action",
        lua.create_function(|lua, (name, f): (String, Function)| {
            if !valid_name(&name) {
                return Err(rt(format!(
                    "action name \"{name}\": lowercase letters, digits and dashes"
                )));
            }
            if actions::names().contains(&name.as_str()) || matches!(name.as_str(), "focus-output") {
                return Err(rt(format!("\"{name}\" is a built-in action")));
            }
            let mut reg = registry(lua)?;
            if reg.actions.iter().any(|(n, _)| *n == name) {
                return Err(rt(format!("action \"{name}\" is defined twice")));
            }
            reg.actions.push((name, f));
            Ok(())
        })?,
    )?;

    let timer = |every: bool| {
        move |lua: &Lua, (ms, f): (f64, Function)| -> mlua::Result<u32> {
            if !ms.is_finite() {
                return Err(rt("a timer's time is a number of milliseconds"));
            }
            let now = lua.app_data_ref::<Clock>().map_or_else(Instant::now, |c| c.0);
            let delay = Duration::from_secs_f64(ms.clamp(if every { 10.0 } else { 0.0 }, 86_400_000.0) / 1000.0);
            let mut reg = registry(lua)?;
            if reg.timers.len() >= 64 {
                return Err(rt("more than 64 timers"));
            }
            reg.next_timer += 1;
            let id = reg.next_timer;
            reg.timers.push(Timer {
                id,
                due: now + delay,
                every: every.then_some(delay),
                f,
            });
            Ok(id)
        }
    };
    m.set("after", lua.create_function(timer(false))?)?;
    m.set("every", lua.create_function(timer(true))?)?;
    m.set(
        "cancel",
        lua.create_function(|lua, id: u32| {
            registry(lua)?.timers.retain(|t| t.id != id);
            Ok(())
        })?,
    )?;

    // Reading ------------------------------------------------------------

    m.set(
        "state",
        lua.create_function(|lua, ()| data::to_lua(lua, &snapshot(lua), true))?,
    )?;
    m.set(
        "windows",
        lua.create_function(|lua, ()| data::to_lua(lua, &snapshot(lua)["windows"], true))?,
    )?;
    m.set(
        "window",
        lua.create_function(|lua, id: LuaValue| {
            let id = window_arg(&id)?.0;
            let snap = snapshot(lua);
            let found = snap["windows"]
                .as_array()
                .and_then(|ws| ws.iter().find(|w| w["id"].as_u64() == Some(id)).cloned())
                .unwrap_or(Value::Null);
            data::to_lua(lua, &found, true)
        })?,
    )?;
    m.set(
        "focused",
        lua.create_function(|lua, ()| {
            let snap = snapshot(lua);
            let focus = snap["focus"].as_u64();
            let found = snap["windows"]
                .as_array()
                .and_then(|ws| {
                    ws.iter()
                        .find(|w| focus.is_some() && w["id"].as_u64() == focus)
                        .cloned()
                })
                .unwrap_or(Value::Null);
            data::to_lua(lua, &found, true)
        })?,
    )?;
    m.set(
        "outputs",
        lua.create_function(|lua, ()| data::to_lua(lua, &snapshot(lua)["outputs"], true))?,
    )?;
    m.set(
        "workspaces",
        lua.create_function(|lua, output: Option<String>| {
            let snap = snapshot(lua);
            let list: Vec<Value> = snap["outputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|o| output.as_deref().is_none_or(|n| o["name"] == n))
                .flat_map(|o| o["workspaces"].as_array().cloned().unwrap_or_default())
                .collect();
            data::to_lua(lua, &Value::Array(list), true)
        })?,
    )?;
    m.set(
        "matches",
        lua.create_function(|_, (pattern, value): (String, Option<String>)| {
            let p = Pattern::parse(&pattern).map_err(rt)?;
            Ok(p.matches(value.as_deref().unwrap_or("")))
        })?,
    )?;

    // Commanding ---------------------------------------------------------

    m.set(
        "focus",
        lua.create_function(|lua, w: LuaValue| command(lua, ScriptCommand::Focus(window_arg(&w)?)))?,
    )?;
    m.set(
        "close",
        lua.create_function(|lua, w: LuaValue| command(lua, ScriptCommand::Close(window_arg(&w)?)))?,
    )?;
    m.set(
        "move_to_workspace",
        lua.create_function(|lua, (w, ws, output): (LuaValue, LuaValue, Option<String>)| {
            command(
                lua,
                ScriptCommand::MoveToWorkspace {
                    window: window_arg(&w)?,
                    workspace: workspace_target(&ws)?,
                    output,
                },
            )
        })?,
    )?;
    m.set(
        "float",
        lua.create_function(|lua, (w, on): (LuaValue, LuaValue)| {
            command(
                lua,
                ScriptCommand::Float {
                    window: window_arg(&w)?,
                    on: opt_bool(&on)?.unwrap_or(true),
                },
            )
        })?,
    )?;
    m.set(
        "set_size",
        lua.create_function(|lua, (w, width, height): (LuaValue, f64, f64)| {
            if !(width.is_finite() && height.is_finite() && width >= 1.0 && height >= 1.0) {
                return Err(rt("set_size: a width and a height of at least 1"));
            }
            command(
                lua,
                ScriptCommand::SetSize {
                    window: window_arg(&w)?,
                    size: Size::new(width.min(1e6) as i32, height.min(1e6) as i32),
                },
            )
        })?,
    )?;
    m.set(
        "set_position",
        lua.create_function(|lua, (w, x, y): (LuaValue, f64, f64)| {
            if !(x.is_finite() && y.is_finite()) {
                return Err(rt("set_position: two finite numbers"));
            }
            command(
                lua,
                ScriptCommand::SetPosition {
                    window: window_arg(&w)?,
                    at: Point::new(x.clamp(-1e6, 1e6) as i32, y.clamp(-1e6, 1e6) as i32),
                },
            )
        })?,
    )?;
    m.set(
        "set_layout",
        lua.create_function(|lua, (name, ws): (String, LuaValue)| {
            let kind = Kind::from_name(&name).ok_or_else(|| rt(format!("no layout \"{name}\"")))?;
            let workspace = match ws {
                LuaValue::Nil => None,
                other => Some(workspace_target(&other)?),
            };
            command(lua, ScriptCommand::SetLayout { workspace, kind })
        })?,
    )?;
    m.set(
        "maximize",
        lua.create_function(|lua, (w, on): (LuaValue, LuaValue)| {
            command(
                lua,
                ScriptCommand::Maximize {
                    window: window_arg(&w)?,
                    on: opt_bool(&on)?,
                },
            )
        })?,
    )?;
    m.set(
        "fullscreen",
        lua.create_function(|lua, (w, on): (LuaValue, LuaValue)| {
            command(
                lua,
                ScriptCommand::Fullscreen {
                    window: window_arg(&w)?,
                    on: opt_bool(&on)?,
                },
            )
        })?,
    )?;
    m.set(
        "minimize",
        lua.create_function(|lua, w: LuaValue| command(lua, ScriptCommand::Minimize(window_arg(&w)?)))?,
    )?;
    m.set(
        "spawn",
        lua.create_function(|lua, args: mlua::Variadic<LuaValue>| {
            // spawn("foot", "-e", "top") or spawn({"foot", "-e", "top"}).
            let mut words: Vec<String> = Vec::new();
            for a in args.iter() {
                match a {
                    LuaValue::String(s) => words.push(s.to_string_lossy()),
                    LuaValue::Table(t) => {
                        for w in t.sequence_values::<String>() {
                            words.push(w?);
                        }
                    }
                    other => return Err(rt(format!("spawn takes words, not a {}", other.type_name()))),
                }
            }
            let action = actions::parse("spawn", &words).map_err(rt)?;
            order(lua, Order::Run(crate::bindings::Bound::Action(action)))
        })?,
    )?;
    m.set(
        "run",
        lua.create_function(|lua, (name, args): (String, mlua::Variadic<String>)| {
            // A script's action is looked up when it runs.
            let action = super::parse_action(&name, &args).map_err(rt)?;
            order(lua, Order::Run(action))
        })?,
    )?;

    // Its own --------------------------------------------------------------

    let store = match store {
        Some(v @ Value::Object(_)) => data::to_lua(lua, v, false)?,
        _ => LuaValue::Table(lua.create_table()?),
    };
    m.set("store", store)?;
    m.set("script", name)?;
    m.set("version", env!("CARGO_PKG_VERSION"))?;

    let g = lua.globals();
    g.set("metator", m)?;
    g.set(
        "print",
        lua.create_function(|lua, args: mlua::Variadic<LuaValue>| {
            let text: Vec<String> = args
                .iter()
                .map(|v| match v {
                    LuaValue::String(s) => s.to_string_lossy(),
                    LuaValue::Nil => "nil".into(),
                    LuaValue::Boolean(b) => b.to_string(),
                    LuaValue::Integer(i) => i.to_string(),
                    LuaValue::Number(n) => n.to_string(),
                    other => data::from_lua(other)
                        .map(|v| v.to_string())
                        .unwrap_or_else(|_| format!("<{}>", other.type_name())),
                })
                .collect();
            let mut outbox = lua.app_data_mut::<Outbox>().ok_or_else(|| rt("no outbox"))?;
            if outbox.prints.len() < 256 {
                let mut line = text.join("\t");
                line.truncate(2000);
                outbox.prints.push(line);
            }
            Ok(())
        })?,
    )?;
    Ok(())
}

/// What a plugin's script is given beyond a loose script's
/// (victi-session's docs/plugins.md, §6): its options, and the parts of
/// the `metator` table its `[permissions] wm` grants. Layouts, rules,
/// hooks, timers and reading the state every script has.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PluginGrant {
    /// The plugin's id: what its `spawn` starts runs as this plugin's.
    pub id: String,
    /// `metator.options`, read-only.
    pub options: Value,
    /// `control`, `bindings`, `spawn`.
    pub wm: Vec<String>,
    /// The programs `spawn` may start (`[permissions] run`).
    pub run: Vec<String>,
}

/// The commands `control` grants.
const CONTROL: [&str; 10] = [
    "focus",
    "close",
    "move_to_workspace",
    "float",
    "set_size",
    "set_position",
    "set_layout",
    "maximize",
    "fullscreen",
    "minimize",
];

/// The `metator` table of a plugin's script, cut to its grants.
fn restrict(lua: &Lua, g: &PluginGrant) -> mlua::Result<()> {
    let m: Table = lua.globals().get("metator")?;
    m.set("options", data::to_lua(lua, &g.options, true)?)?;
    let has = |w: &str| g.wm.iter().any(|x| x == w);
    // Whether the words of an action may run: `spawn` only with its grant,
    // and only a command line an entry of `run` allows whole (its first
    // words for an entry ending in `…`), matched as victi-config checked
    // it; never a program that runs any other (`sh`, `timeout`), nor words
    // that make one run another (`git -c`, `find -exec`).
    let run = g.run.clone();
    let spawn = has("spawn");
    // An action by its name: one of VictiDE's, or one this script defined
    // itself. Another script's action (the person's own) is theirs: a
    // plugin naming it, with words of its choosing, would make it do what
    // the person wrote it for with what the plugin chose (start a program
    // the plugin names, with the person's whole session).
    let allowed = move |lua: &Lua, name: &str, args: &[String]| -> mlua::Result<()> {
        if name == "spawn" {
            let prog = args.first().map(String::as_str).unwrap_or("");
            if !spawn || !victi_config::run::allows(&run, args) || victi_config::run::command_refused(args).is_some() {
                return Err(rt(format!(
                    "this plugin has no permission to start \"{prog}\" with these words (\"{}\")",
                    args.join(" ")
                )));
            }
            return Ok(());
        }
        if let Ok(crate::bindings::Bound::Script(super::Call::Action { name, .. })) = super::parse_action(name, args)
            && !registry(lua)?.actions.iter().any(|(n, _)| *n == name)
        {
            return Err(rt(format!(
                "\"{name}\" is not one of this plugin's actions: a plugin runs VictiDE's actions and its own"
            )));
        }
        Ok(())
    };
    if !has("control") {
        for k in CONTROL {
            m.set(k, LuaValue::Nil)?;
        }
        m.set("run", LuaValue::Nil)?;
    } else {
        let orig: Function = m.get("run")?;
        let ok = allowed.clone();
        m.set(
            "run",
            lua.create_function(move |lua, (name, args): (String, mlua::Variadic<String>)| {
                ok(lua, &name, &args)?;
                orig.call::<()>((name, args))
            })?,
        )?;
    }
    if !has("bindings") {
        m.set("bind", LuaValue::Nil)?;
        m.set("action", LuaValue::Nil)?;
    } else {
        let orig: Function = m.get("bind")?;
        let ok = allowed.clone();
        m.set(
            "bind",
            lua.create_function(
                move |lua, (chord, what, args): (LuaValue, LuaValue, mlua::Variadic<String>)| {
                    // A plugin's shortcut never takes a key from typing (a
                    // letter, a digit, Space, Return without Super, Ctrl or
                    // Alt): bound, every press of it would reach the plugin
                    // instead of the window, as the shell's plugins' keys.
                    if let LuaValue::String(c) = &chord {
                        victi_config::plugin::keys::shortcut(&c.to_string_lossy()).map_err(rt)?;
                    }
                    if let LuaValue::String(s) = &what {
                        let name = s.to_string_lossy();
                        // A key bound to `spawn` by name would start the
                        // program as metator's own bindings do; a function
                        // that calls `metator.spawn` starts it as the
                        // plugin's.
                        if name == "spawn" {
                            return Err(rt(
                                "a plugin binds a function that calls metator.spawn, not the action spawn itself",
                            ));
                        }
                        ok(lua, &name, &args)?;
                    }
                    orig.call::<LuaValue>((chord, what, args))
                },
            )?,
        )?;
    }
    if !spawn {
        m.set("spawn", LuaValue::Nil)?;
    } else {
        let orig: Function = m.get("spawn")?;
        m.set(
            "spawn",
            lua.create_function(move |lua, args: mlua::Variadic<LuaValue>| {
                // Every word, as `spawn` reads them: the whole command line
                // is what is checked.
                let mut words: Vec<String> = Vec::new();
                for a in args.iter() {
                    match a {
                        LuaValue::String(s) => words.push(s.to_string_lossy()),
                        LuaValue::Table(t) => {
                            for w in t.clone().sequence_values::<String>() {
                                words.push(w?);
                            }
                        }
                        _ => {}
                    }
                }
                allowed(lua, "spawn", &words)?;
                orig.call::<LuaValue>(args)
            })?,
        )?;
    }
    Ok(())
}

/// A sandboxed VM with the `metator` table, nothing run in it yet.
fn vm(
    settings: &Settings,
    budget: &Arc<Budget>,
    name: &str,
    store: Option<&Value>,
    plugin: Option<&PluginGrant>,
) -> mlua::Result<Lua> {
    let libs = StdLib::COROUTINE
        | StdLib::TABLE
        | StdLib::STRING
        | StdLib::UTF8
        | StdLib::BIT
        | StdLib::MATH
        | StdLib::BUFFER
        | StdLib::VECTOR;
    let lua = Lua::new_with(libs, LuaOptions::default())?;
    lua.set_memory_limit(settings.memory)?;
    let g = lua.globals();
    // What reaches files or loads code: mlua's Luau has a `require` that
    // reads files.
    for name in [
        "require",
        "loadstring",
        "load",
        "dofile",
        "loadfile",
        "getfenv",
        "setfenv",
        "os",
        "io",
        "debug",
        "package",
    ] {
        g.raw_set(name, LuaValue::Nil)?;
    }
    // The same random numbers every time: the same inputs, the same outputs.
    lua.load("math.randomseed(0)")
        .set_name("=seed")
        .set_mode(mlua::chunk::ChunkMode::Text)
        .exec()?;
    lua.set_app_data(Registry::default());
    lua.set_app_data(Outbox::default());
    install(&lua, name, store)?;
    if let Some(g) = plugin {
        lua.set_app_data(PluginOrigin(g.id.clone(), g.wm.iter().any(|w| w == "control")));
        restrict(&lua, g)?;
    }
    lua.sandbox(true)?;
    let b = budget.clone();
    lua.set_interrupt(move |lua| match b.check() {
        Ok(()) => Ok(VmState::Continue),
        Err(why) => Err(rt(match location(lua) {
            Some(at) => format!("{at}: {why}"),
            None => why,
        })),
    });
    Ok(lua)
}

/// Why a script that is compiled Luau is refused.
const BYTECODE: &str = "compiled Luau (bytecode), not its text: a script runs only from its source";

/// Whether `text` is compiled Luau rather than source: bytecode starts with
/// its version byte, below a tab, and source holds no NUL.
fn bytecode(text: &str) -> bool {
    text.bytes().next().is_some_and(|b| b < b'\t') || text.contains('\0')
}

impl Script {
    /// Loads a script: a VM with the `metator` table, then the file's top
    /// level within the load budget. A script that fails to load is kept
    /// with its error (status `Failed`) and does nothing.
    pub fn load(
        name: &str,
        path: Option<PathBuf>,
        source: String,
        settings: &Settings,
        store: Option<&Value>,
        now: Instant,
    ) -> Script {
        Script::load_with(name, path, source, settings, store, now, None)
    }

    /// The same for a plugin's script, with its grants.
    pub fn load_with(
        name: &str,
        path: Option<PathBuf>,
        source: String,
        settings: &Settings,
        store: Option<&Value>,
        now: Instant,
        plugin: Option<&PluginGrant>,
    ) -> Script {
        let budget = Arc::new(Budget::new());
        let mut script = Script {
            name: name.to_owned(),
            path,
            source,
            plugin: plugin.is_some(),
            control: plugin.is_some_and(|g| g.wm.iter().any(|w| w == "control")),
            lua: None,
            budget: budget.clone(),
            status: Status::Running,
            failures: 0,
            calls: 0,
            errors: 0,
            time: Duration::ZERO,
            last_error: None,
            prints: Vec::new(),
            orders: Vec::new(),
        };
        let t0 = Instant::now();
        let result = vm(settings, &budget, name, store, plugin).and_then(|lua| {
            lua.set_app_data(Clock(now));
            // Compiled Luau (bytecode) runs as it is, unchecked: a script is
            // only ever its source, refused with the reason before Luau's
            // own text mode would refuse it.
            if bytecode(&script.source) {
                return Err(mlua::Error::runtime(BYTECODE));
            }
            budget.start(settings.load_budget, settings.steps.saturating_mul(10));
            let run = lua
                .load(script.source.as_str())
                .set_name(format!("@{name}.luau"))
                .set_mode(mlua::chunk::ChunkMode::Text)
                .exec();
            budget.stop();
            run.map(|()| lua)
        });
        script.time = t0.elapsed();
        match result {
            Ok(lua) => {
                script.lua = Some(lua);
                script.collect();
            }
            Err(e) => {
                let why = describe(&e);
                script.last_error = Some(why.clone());
                script.status = Status::Failed(why);
            }
        }
        script
    }

    pub fn running(&self) -> bool {
        self.status == Status::Running && self.lua.is_some()
    }

    /// Turns the script off: its VM goes, with everything it registered.
    pub fn disable(&mut self, why: String) {
        self.lua = None;
        self.status = Status::Disabled(why);
    }

    /// What its VM keeps, while it runs.
    pub(crate) fn with_registry<R>(&self, f: impl FnOnce(&Registry) -> R) -> Option<R> {
        let lua = self.lua.as_ref()?;
        let reg = lua.app_data_ref::<Registry>()?;
        Some(f(&reg))
    }

    pub(crate) fn with_registry_mut<R>(&self, f: impl FnOnce(&mut Registry) -> R) -> Option<R> {
        let lua = self.lua.as_ref()?;
        let mut reg = lua.app_data_mut::<Registry>()?;
        Some(f(&mut reg))
    }

    /// Takes what the last calls printed and asked for into the script's
    /// own lists.
    fn collect(&mut self) {
        if let Some(lua) = &self.lua
            && let Some(mut outbox) = lua.app_data_mut::<Outbox>()
        {
            self.prints.append(&mut outbox.prints);
            self.orders.append(&mut outbox.orders);
        }
    }

    /// Calls into the script within the call budget. `pick` chooses the
    /// function and makes the arguments in the VM; `None` from it means the
    /// script has nothing there. Errors count as failures (the host decides
    /// when that disables it).
    pub(crate) fn call(
        &mut self,
        settings: &Settings,
        now: Instant,
        model: Option<&Value>,
        pick: impl FnOnce(&Lua) -> mlua::Result<Option<(Function, Vec<LuaValue>)>>,
    ) -> Called {
        let Some(lua) = self.lua.clone().filter(|_| self.status == Status::Running) else {
            return Called::Missing;
        };
        lua.set_app_data(Clock(now));
        if let Some(model) = model {
            lua.set_app_data(Snapshot(model.clone()));
        }
        let t0 = Instant::now();
        self.budget.start(settings.budget, settings.steps);
        let result = pick(&lua).and_then(|picked| match picked {
            None => Ok(None),
            Some((f, args)) => f.call::<LuaValue>(args.into_iter().collect::<MultiValue>()).map(Some),
        });
        self.budget.stop();
        if result.is_err() {
            // What the failed call left (a heap filled up) goes now, not
            // at the next call's first allocation.
            let _ = lua.gc_collect();
        }
        let result = match result {
            Ok(None) => return Called::Missing,
            Ok(Some(v)) => data::from_lua(&v).map_err(|e| format!("{}.luau: the result: {e}", self.name)),
            Err(e) => Err(describe(&e)),
        };
        self.time += t0.elapsed();
        self.calls += 1;
        self.collect();
        match result {
            Ok(v) => {
                self.failures = 0;
                Called::Done(v)
            }
            Err(why) => {
                self.fail(why.clone());
                Called::Failed(why)
            }
        }
    }

    /// A failure that is the script's though it happened outside a call (a
    /// result that could not be used).
    pub fn fail(&mut self, why: String) {
        self.failures += 1;
        self.errors += 1;
        self.last_error = Some(why);
    }

    /// The script's `metator.store`, as data (to keep it in the state
    /// file); none while it does not run.
    pub fn store(&self) -> Option<Value> {
        let lua = self.lua.as_ref()?;
        let m: Table = lua.globals().get("metator").ok()?;
        let store: LuaValue = m.get("store").ok()?;
        data::from_lua(&store).ok()
    }

    /// Memory its VM uses now.
    pub fn memory(&self) -> usize {
        self.lua.as_ref().map_or(0, Lua::used_memory)
    }

    /// Runs a piece of code in the script's VM (`script eval`), within the
    /// call budget, and returns its value.
    pub fn eval(&mut self, settings: &Settings, now: Instant, model: Option<&Value>, code: &str) -> Called {
        let code = code.to_owned();
        self.call(settings, now, model, move |lua| {
            if bytecode(&code) {
                return Err(mlua::Error::runtime(BYTECODE));
            }
            let f = lua
                .load(code.as_str())
                .set_name("=eval")
                .set_mode(mlua::chunk::ChunkMode::Text)
                .into_function()?;
            Ok(Some((f, Vec::new())))
        })
    }
}
