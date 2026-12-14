//! A layout whose rectangles a script decides: [`Scripted`], one per
//! workspace, like every other [`Layout`].
//!
//! The layout keeps what any list layout keeps (the windows in order, the
//! active one, the maximized ones), the layout's state (a table: `ratio`,
//! `masters`, `orientation` if the script uses them, and whatever else it
//! wants) and a state table per window. A script function gets all of it
//! as data (`ctx`, read-only) and returns data:
//!
//! - `arrange(ctx)`: a rectangle per window, optionally which to hide,
//!   which to raise and which to show as tabs; checked and clamped
//!   ([`super::validate`]). The result is kept until its input changes, so
//!   an update that changes nothing on a workspace calls nothing.
//! - `focus(ctx, direction)`: the window to focus (default: the nearest
//!   tile in that direction, or the previous / next one for a `sequential`
//!   layout).
//! - `move(ctx, direction)`, `resize(ctx, axis, delta)`, `message(ctx,
//!   name, value)`, `insert(ctx, window, near)`, `drop(ctx, window,
//!   point)`: a change (a new order, active window, state, window states),
//!   or nothing. Defaults: swapping with the neighbour by geometry, `ratio`
//!   for resizes, `masters` and `orientation` for their messages, the new
//!   window after the active one, the tile under the pointer.
//!
//! When the script is not there (not loaded yet, disabled, failed) or a
//! call fails, the layout's fallback (`grid` unless it says otherwise)
//! places the windows, so the workspace never goes without a layout.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;

use serde_json::{Map, Value, json};

use crate::geom::{PointF, Rect};
use crate::layout::{
    Arrangement, Direction, Env, Hint, Insertion, Kind, Layout, LayoutInfo, LayoutParams, Message, Orientation, Shape,
    Tabs, Tile, WindowFacts, grid, master, monocle, neighbour_by_tiles, ordered, spiral,
};
use crate::model::WindowId;

use super::{LayoutSpec, Scripts, data, validate};

/// The optional functions of a layout table.
pub const HOOKS: &[&str] = &["focus", "move", "resize", "message", "insert", "drop"];

/// What one arrangement came to.
#[derive(Debug, Clone, PartialEq, Default)]
struct Arranged {
    /// In the area given (gaps applied), one per window.
    rects: Vec<Rect>,
    /// As the script (or the fallback) placed them, before the gaps and
    /// the checks: what neighbours and drops are worked out from, as the
    /// list layouts do.
    raw: Vec<Rect>,
    hidden: Vec<usize>,
    raised: Vec<usize>,
    tabs: Vec<Vec<usize>>,
}

/// Everything an arrangement depends on: the same input, the same
/// result, without asking the script again.
#[derive(Debug, Clone, PartialEq)]
struct Input {
    generation: u64,
    spec: bool,
    order: Vec<WindowId>,
    active: Option<usize>,
    area: Rect,
    facts: Vec<Option<WindowFacts>>,
    maximized: Vec<bool>,
    state: Value,
    window_state: Vec<Option<Value>>,
    params: LayoutParams,
}

/// A scripted layout of one workspace.
pub struct Scripted {
    name: &'static str,
    scripts: Option<Scripts>,
    spec: Option<LayoutSpec>,
    /// The spec's initial state was taken.
    initial: bool,
    windows: Vec<WindowId>,
    active: usize,
    maximized: Vec<WindowId>,
    state: Value,
    window_state: BTreeMap<WindowId, Value>,
    facts: BTreeMap<WindowId, WindowFacts>,
    params: LayoutParams,
    /// The last calls' inputs and what they came to (the arrangement and
    /// a drag's preview), the newest last.
    memo: RefCell<Vec<(Input, Arranged)>>,
    /// The area and tiles of the last arrangement: neighbours, shares.
    last: RefCell<(Rect, Vec<Tile>, Arranged)>,
}

impl fmt::Debug for Scripted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scripted")
            .field("name", &self.name)
            .field("windows", &self.windows)
            .field("active", &self.active)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

fn rect_json(r: Rect) -> Value {
    json!({ "x": r.x, "y": r.y, "w": r.w, "h": r.h })
}

fn direction_name(d: Direction) -> &'static str {
    match d {
        Direction::Left => "left",
        Direction::Right => "right",
        Direction::Up => "up",
        Direction::Down => "down",
    }
}

/// The rectangles a built-in list layout gives `n` windows: the fallback.
pub fn fallback_rects(kind: Kind, n: usize, active: usize, area: Rect, params: &LayoutParams) -> Vec<Rect> {
    if n == 0 {
        return Vec::new();
    }
    match kind {
        Kind::MasterStack => {
            let mut s = master::MasterStack::default();
            s.set_params(params);
            s.rects(n, active, area)
        }
        Kind::Monocle => monocle::Monocle.rects(n, active, area),
        Kind::Spiral | Kind::Dwindle => {
            let mut s = if kind == Kind::Spiral {
                spiral::Spiral::turning()
            } else {
                spiral::Spiral::dwindle()
            };
            s.set_params(params);
            s.rects(n, active, area)
        }
        _ => grid::Grid.rects(n, active, area),
    }
}

impl Scripted {
    pub fn new(name: &'static str, params: &LayoutParams) -> Scripted {
        Scripted {
            name,
            scripts: None,
            spec: None,
            initial: false,
            windows: Vec::new(),
            active: 0,
            maximized: Vec::new(),
            state: Value::Object(Map::new()),
            window_state: BTreeMap::new(),
            facts: BTreeMap::new(),
            params: *params,
            memo: RefCell::new(Vec::new()),
            last: RefCell::new((Rect::new(0.0, 0.0, 1920.0, 1080.0), Vec::new(), Arranged::default())),
        }
    }

    /// The layout's state table.
    pub fn state(&self) -> &Value {
        &self.state
    }

    fn gaps(&self) -> bool {
        self.spec.as_ref().is_none_or(|s| s.gaps)
    }

    fn fallback(&self) -> Kind {
        self.spec.as_ref().map_or(Kind::Grid, |s| s.fallback)
    }

    fn has(&self, hook: &str) -> bool {
        self.spec.as_ref().is_some_and(|s| s.hooks.contains(&hook))
    }

    fn active_index(&self) -> Option<usize> {
        (!self.windows.is_empty()).then(|| self.active.min(self.windows.len() - 1))
    }

    fn index(&self, window: WindowId) -> Option<usize> {
        self.windows.iter().position(|&w| w == window)
    }

    /// The area the script tiles: with gaps, grown or shrunk as `Gaps`
    /// does it, so tiles edge to edge come out `gap` apart.
    fn inner(&self, area: Rect) -> Rect {
        if self.gaps() {
            area.inset(self.params.outer_gap - self.params.gap / 2.0)
        } else {
            area
        }
    }

    fn window_json(&self, i: usize, window: WindowId) -> Value {
        let mut w = match self.facts.get(&window) {
            Some(f) => json!({
                "id": window.0,
                "identifier": f.identifier,
                "app_id": f.app_id,
                "title": f.title,
                "secret": f.secret,
                "min": { "w": f.min.w, "h": f.min.h },
                "max": { "w": f.max.w, "h": f.max.h },
                "fixed": f.fixed,
                "focused": f.focused,
                "urgent": f.urgent,
            }),
            None => json!({ "id": window.0 }),
        };
        let map = w.as_object_mut().expect("an object");
        map.insert("index".into(), json!(i + 1));
        map.insert("active".into(), json!(self.active_index() == Some(i)));
        map.insert("maximized".into(), json!(self.maximized.contains(&window)));
        map.insert(
            "state".into(),
            self.window_state
                .get(&window)
                .cloned()
                .unwrap_or(Value::Object(Map::new())),
        );
        w
    }

    /// What a script function gets: the area, the gaps, the windows in
    /// `order`, the active one, the state.
    fn ctx(&self, order: &[WindowId], active: Option<usize>, area: Rect) -> Value {
        let inner = self.inner(area);
        let windows: Vec<Value> = order.iter().enumerate().map(|(i, &w)| self.window_json(i, w)).collect();
        json!({
            "layout": self.name,
            "area": rect_json(inner),
            "usable": rect_json(area),
            "gaps": { "inner": self.params.gap, "outer": self.params.outer_gap, "applied": self.gaps() },
            "windows": windows,
            "count": order.len(),
            "active": active.map(|i| i + 1),
            "state": self.state,
            "params": {
                "default_width": self.params.default_width,
                "master_ratio": self.params.master_ratio,
                "masters": self.params.masters,
                "orientation": self.params.orientation.name(),
                "split_ratio": self.params.split_ratio,
            },
        })
    }

    fn call(&self, hook: &str, args: Vec<Value>) -> Option<Value> {
        self.scripts.as_ref()?.layout_call(self.name, hook, args)
    }

    /// The rectangles for windows `order` (active `active`) in `area`,
    /// script or fallback, checked; in the usable area's coordinates, gaps
    /// applied.
    ///
    /// A plugin's layout places every window but a secret one (a password,
    /// polkit or secret prompt, a portal picker, a window marked secret):
    /// that one keeps the place the fallback layout gives it, is never
    /// hidden nor in a tab group, and is drawn above the others, so what
    /// the person types into it is never typed into something unseen.
    fn keep_secret_windows(&self, order: &[WindowId], arranged: &mut Arranged) {
        let secret: Vec<usize> = (0..order.len()).filter(|&i| self.secret(order[i])).collect();
        if secret.is_empty() {
            return;
        }
        arranged.hidden.retain(|i| !secret.contains(i));
        arranged.tabs.retain(|g| !g.iter().any(|i| secret.contains(i)));
        arranged.raised.retain(|i| !secret.contains(i));
        arranged.raised.extend(&secret);
    }

    fn secret(&self, window: WindowId) -> bool {
        self.facts.get(&window).is_some_and(|f| f.secret)
    }

    fn compute(&self, order: &[WindowId], active: Option<usize>, area: Rect) -> Arranged {
        let n = order.len();
        let key = Input {
            generation: self.scripts.as_ref().map_or(0, Scripts::generation),
            spec: self.spec.is_some(),
            order: order.to_vec(),
            active,
            area,
            facts: order.iter().map(|w| self.facts.get(w).cloned()).collect(),
            maximized: order.iter().map(|w| self.maximized.contains(w)).collect(),
            state: self.state.clone(),
            window_state: order.iter().map(|w| self.window_state.get(w).cloned()).collect(),
            params: self.params,
        };
        if let Some((_, a)) = self.memo.borrow().iter().find(|(k, _)| *k == key) {
            return a.clone();
        }
        let inner = self.inner(area);
        let fallback = fallback_rects(self.fallback(), n, active.unwrap_or(0), inner, &self.params);
        let ctx = self.ctx(order, active, area);
        let ids: Vec<u64> = order.iter().map(|w| w.0).collect();
        let result = if self.spec.is_some() {
            self.call("arrange", vec![ctx])
        } else {
            None
        };
        let parsed = match result {
            Some(result) => match validate::parse(&result, &ids) {
                Ok(parsed) => Some(parsed),
                Err(why) => {
                    if let Some(s) = &self.scripts {
                        s.layout_failed(self.name, &why);
                    }
                    None
                }
            },
            None => None,
        };
        let mut warnings = Vec::new();
        let half = if self.gaps() { self.params.gap / 2.0 } else { 0.0 };
        let mut rects = Vec::with_capacity(n);
        let mut raw = Vec::with_capacity(n);
        let plugin = self.spec.as_ref().is_some_and(|s| s.plugin);
        for (i, &window) in order.iter().enumerate() {
            // A secret window keeps the fallback's place in a plugin's
            // layout (`keep_secret_windows`).
            let from_script = parsed
                .as_ref()
                .and_then(|p| p.rects[i])
                .filter(|_| !(plugin && self.secret(window)));
            let r = from_script.unwrap_or(fallback[i]);
            raw.push(r);
            let r = if half > 0.0 { r.inset(half) } else { r };
            // Never below the minimum tile, as in every layout.
            let (gap, outer) = if self.gaps() {
                (self.params.gap, self.params.outer_gap)
            } else {
                (0.0, 0.0)
            };
            let r = crate::layout::hold_minimum(r, area, gap, outer);
            let min = self.facts.get(&window).map_or_else(Default::default, |f| f.min);
            let (r, why) = validate::clamp(r, area, min);
            if let (Some(why), true) = (why, from_script.is_some()) {
                warnings.push(format!("window {} ({}): {why}", window.0, i + 1));
            }
            rects.push(r);
        }
        let arranged = match parsed {
            Some(p) => {
                warnings.extend(p.warnings);
                let mut arranged = Arranged {
                    rects,
                    raw,
                    hidden: p.hidden,
                    raised: p.raised,
                    tabs: p.tabs,
                };
                if plugin {
                    self.keep_secret_windows(order, &mut arranged);
                }
                arranged
            }
            None => Arranged {
                hidden: if self.fallback() == Kind::Monocle {
                    (0..n).filter(|&i| Some(i) != active).collect()
                } else {
                    Vec::new()
                },
                raised: if self.fallback() == Kind::Monocle {
                    active.into_iter().collect()
                } else {
                    Vec::new()
                },
                rects,
                raw,
                tabs: Vec::new(),
            },
        };
        if let Some(s) = &self.scripts {
            for w in warnings {
                s.layout_warning(self.name, &w);
            }
        }
        let mut memo = self.memo.borrow_mut();
        if memo.len() >= 2 {
            memo.remove(0);
        }
        memo.push((key, arranged.clone()));
        arranged
    }

    /// Applies a change a hook returned: `order`, `active`, `state`,
    /// `windows` (window id → its state). Whether anything changed.
    fn apply(&mut self, change: &Value) -> bool {
        let Value::Object(map) = change else {
            return false;
        };
        let mut changed = false;
        if let Some(order) = map.get("order") {
            match data::list(order).map(|l| l.into_iter().filter_map(data::id).map(WindowId).collect::<Vec<_>>()) {
                Some(order)
                    if order.len() == self.windows.len()
                        && self.windows.iter().all(|w| order.contains(w))
                        && order != self.windows =>
                {
                    let active = self.active_index().map(|i| self.windows[i]);
                    self.windows = order;
                    if let Some(a) = active.and_then(|a| self.index(a)) {
                        self.active = a;
                    }
                    changed = true;
                }
                Some(_) => {}
                None => self.warn("a change's order is not a list of the layout's windows"),
            }
        }
        if let Some(active) = map
            .get("active")
            .and_then(data::id)
            .and_then(|id| self.index(WindowId(id)))
        {
            changed |= self.active != active;
            self.active = active;
        }
        if let Some(state) = map.get("state") {
            if state.is_object() {
                changed |= *state != self.state;
                self.state = state.clone();
            } else {
                self.warn("a change's state is not a table");
            }
        }
        if let Some(Value::Object(windows)) = map.get("windows") {
            for (k, v) in windows {
                if let Some(w) = k.parse::<u64>().ok().map(WindowId).filter(|w| self.windows.contains(w)) {
                    changed |= self.window_state.get(&w) != Some(v);
                    self.window_state.insert(w, v.clone());
                }
            }
        }
        changed
    }

    fn warn(&self, message: &str) {
        if let Some(s) = &self.scripts {
            s.layout_warning(self.name, message);
        }
    }

    fn last_area(&self) -> Rect {
        self.last.borrow().0
    }

    /// The last arrangement's tiles as placed (before gaps).
    fn tiles(&self) -> Vec<Tile> {
        let last = self.last.borrow();
        self.windows
            .iter()
            .zip(&last.2.raw)
            .map(|(&window, &rect)| Tile { window, rect })
            .collect()
    }

    /// The neighbour by geometry (or order, for a sequential layout).
    fn default_neighbour(&self, index: usize, direction: Direction) -> Option<usize> {
        let n = self.windows.len();
        if self.spec.as_ref().is_some_and(|s| s.sequential) {
            return match direction {
                Direction::Left | Direction::Up => index.checked_sub(1),
                Direction::Right | Direction::Down => (index + 1 < n).then_some(index + 1),
            };
        }
        let mut tiles = self.tiles();
        if tiles.len() != n {
            let area = self.last_area();
            let a = self.compute(&self.windows, self.active_index(), area);
            tiles = self
                .windows
                .iter()
                .zip(a.raw)
                .map(|(&window, rect)| Tile { window, rect })
                .collect();
        }
        let to = neighbour_by_tiles(&tiles, self.windows[index], direction)?;
        self.index(to)
    }

    fn number(&self, key: &str) -> Option<f64> {
        self.state.get(key).and_then(data::num)
    }

    fn set_state(&mut self, key: &str, value: Value) -> bool {
        let map = match &mut self.state {
            Value::Object(map) => map,
            other => {
                *other = Value::Object(Map::new());
                other.as_object_mut().expect("just made")
            }
        };
        let changed = map.get(key) != Some(&value);
        map.insert(key.into(), value);
        changed
    }

    /// The default for a resize: `state.ratio` grows across for a window in
    /// the first part (left of the middle), shrinks for one in the second.
    fn default_resize(&mut self, axis: &str, delta: f64) -> bool {
        let Some(ratio) = self.number("ratio") else {
            return false;
        };
        if axis != "width" {
            return false;
        }
        let area = self.last_area();
        let first = self
            .active_index()
            .and_then(|i| {
                self.tiles()
                    .get(i)
                    .map(|t| t.rect.x + t.rect.w / 2.0 < area.x + area.w / 2.0)
            })
            .unwrap_or(true);
        let new = ordered::ratio(if first { ratio + delta } else { ratio - delta });
        self.set_state("ratio", json!(new))
    }

    fn share(&self, window: WindowId, across: bool) -> Option<f64> {
        let i = self.index(window)?;
        let last = self.last.borrow();
        let tile = last.1.get(i)?;
        let area = last.0;
        Some(if across {
            tile.rect.w / area.w.max(1.0)
        } else {
            tile.rect.h / area.h.max(1.0)
        })
    }

    /// A hook that changes the layout, with its default when the script has
    /// none (or it returned nothing usable).
    fn hook_change(&mut self, hook: &str, args: Vec<Value>, default: impl FnOnce(&mut Self) -> bool) -> bool {
        if self.has(hook) {
            let ctx = self.ctx(&self.windows, self.active_index(), self.last_area());
            let mut all = vec![ctx];
            all.extend(args);
            if let Some(change) = self.call(hook, all) {
                return self.apply(&change);
            }
        }
        default(self)
    }

    fn swap(&mut self, direction: Direction) -> bool {
        let Some(from) = self.active_index() else {
            return false;
        };
        let Some(to) = self.default_neighbour(from, direction) else {
            return false;
        };
        self.windows.swap(from, to);
        self.active = to;
        true
    }
}

impl Layout for Scripted {
    fn name(&self) -> &'static str {
        self.name
    }

    fn prepare(&mut self, env: &Env<'_>) {
        if self.scripts.is_none() {
            self.scripts = env.scripts.cloned();
        }
        self.facts = self
            .windows
            .iter()
            .filter_map(|&w| (env.facts)(w).map(|f| (w, f)))
            .collect();
        let spec = self.scripts.as_ref().and_then(|s| s.layout_spec(self.name));
        if let Some(spec) = &spec
            && !self.initial
        {
            // The state the layout starts with; keys set meanwhile stay.
            if let (Value::Object(initial), Value::Object(now)) = (&spec.state, &mut self.state) {
                for (k, v) in initial {
                    now.entry(k.clone()).or_insert_with(|| v.clone());
                }
            }
            self.initial = true;
        }
        self.spec = spec;
    }

    fn insert(&mut self, window: WindowId) {
        if self.contains(window) {
            return;
        }
        let near = self.active_index();
        let after = near.map_or(0, |a| a + 1);
        let mut at = after;
        if self.has("insert") {
            let ctx = self.ctx(&self.windows, near, self.last_area());
            let new = self.window_json(self.windows.len(), window);
            let near_id = near.map_or(Value::Null, |i| json!(self.windows[i].0));
            match self.call("insert", vec![ctx, new, near_id]) {
                Some(Value::Number(n)) => {
                    at = n
                        .as_f64()
                        .filter(|f| f.is_finite())
                        .map_or(after, |f| (f.max(1.0) as usize) - 1);
                }
                Some(change @ Value::Object(_)) => {
                    if let Some(i) = change.get("index").and_then(data::num) {
                        at = (i.max(1.0) as usize) - 1;
                    }
                    self.windows.insert(at.min(self.windows.len()), window);
                    self.active = at.min(self.windows.len() - 1);
                    self.apply(&change);
                    return;
                }
                _ => {}
            }
        }
        let at = at.min(self.windows.len());
        self.windows.insert(at, window);
        self.active = at;
    }

    fn remove(&mut self, window: WindowId) -> bool {
        let Some(i) = self.index(window) else {
            return false;
        };
        self.windows.remove(i);
        self.maximized.retain(|&w| w != window);
        self.window_state.remove(&window);
        self.facts.remove(&window);
        if i < self.active || (i == self.active && self.active > 0) {
            self.active -= 1;
        }
        self.active = self.active.min(self.windows.len().saturating_sub(1));
        true
    }

    fn contains(&self, window: WindowId) -> bool {
        self.index(window).is_some()
    }

    fn windows(&self) -> Vec<WindowId> {
        self.windows.clone()
    }

    fn active(&self) -> Option<WindowId> {
        self.active_index().map(|i| self.windows[i])
    }

    fn set_active(&mut self, window: WindowId) {
        if let Some(i) = self.index(window) {
            self.active = i;
        }
    }

    fn neighbour(&self, window: WindowId, direction: Direction) -> Option<WindowId> {
        let i = self.index(window)?;
        if self.has("focus") {
            let ctx = self.ctx(&self.windows, Some(i), self.last_area());
            if let Some(v) = self.call("focus", vec![ctx, json!(direction_name(direction))]) {
                return data::id(&v).map(WindowId).filter(|w| self.contains(*w) && *w != window);
            }
        }
        self.default_neighbour(i, direction).map(|j| self.windows[j])
    }

    fn message(&mut self, message: Message) -> bool {
        if self.windows.is_empty() {
            return false;
        }
        let side = |h: crate::layout::Horizontal| direction_name(h.direction());
        match message {
            Message::MoveColumn(h) => {
                let d = h.direction();
                self.hook_change("move", vec![json!(side(h))], |s| s.swap(d))
            }
            Message::Swap(d) => self.hook_change("move", vec![json!(direction_name(d))], |s| s.swap(d)),
            Message::ResizeColumn(delta) => self.hook_change("resize", vec![json!("width"), json!(delta)], |s| {
                s.default_resize("width", delta)
            }),
            Message::SetColumnWidth(v) => {
                let now = self.active().and_then(|a| self.share(a, true)).unwrap_or(v);
                let delta = v - now;
                self.hook_change("resize", vec![json!("width"), json!(delta)], |s| {
                    s.default_resize("width", delta)
                })
            }
            Message::SetWindowHeight(v) => {
                let now = self.active().and_then(|a| self.share(a, false)).unwrap_or(v);
                let delta = v - now;
                self.hook_change("resize", vec![json!("height"), json!(delta)], |s| {
                    s.default_resize("height", delta)
                })
            }
            Message::MasterCount(by) => self.hook_change("message", vec![json!("masters"), json!(by)], |s| {
                match s.number("masters") {
                    Some(m) => s.set_state("masters", json!((m + f64::from(by)).clamp(0.0, 64.0))),
                    None => false,
                }
            }),
            Message::Rotate => self.hook_change("message", vec![json!("rotate"), Value::Null], |s| {
                let turned = s
                    .state
                    .get("orientation")
                    .and_then(Value::as_str)
                    .and_then(Orientation::from_name)
                    .map(Orientation::turned);
                match turned {
                    Some(o) => s.set_state("orientation", json!(o.name())),
                    None => false,
                }
            }),
            Message::CyclePresetWidth(forward) => {
                self.hook_change("message", vec![json!("preset"), json!(forward)], |_| false)
            }
            Message::CyclePresetHeight(forward) => {
                self.hook_change("message", vec![json!("preset-height"), json!(forward)], |_| false)
            }
            Message::ToggleTabbed => self.hook_change("message", vec![json!("tabbed"), Value::Null], |_| false),
            Message::CentreColumn => self.hook_change("message", vec![json!("centre"), Value::Null], |_| false),
            Message::ConsumeIntoColumn(h) => {
                self.hook_change("message", vec![json!("consume"), json!(side(h))], |_| false)
            }
            Message::ExpelFromColumn => self.hook_change("message", vec![json!("expel"), Value::Null], |_| false),
            Message::MoveColumnTo(index) => {
                self.hook_change("message", vec![json!("move-to"), json!(index + 1)], |s| {
                    let Some(from) = s.active_index() else {
                        return false;
                    };
                    let to = index.min(s.windows.len() - 1);
                    if to == from {
                        return false;
                    }
                    let window = s.windows.remove(from);
                    s.windows.insert(to, window);
                    s.active = to;
                    true
                })
            }
            Message::ConsumeOrExpel(h) => {
                self.hook_change("message", vec![json!("consume-or-expel"), json!(side(h))], |_| false)
            }
            Message::CentreVisible => {
                self.hook_change("message", vec![json!("centre-visible"), Value::Null], |_| false)
            }
            Message::ExpandColumn => self.hook_change("message", vec![json!("expand"), Value::Null], |_| false),
            Message::ResetWindowHeight => {
                self.hook_change("message", vec![json!("reset-height"), Value::Null], |_| false)
            }
        }
    }

    fn set_params(&mut self, params: &LayoutParams) {
        self.params = *params;
    }

    fn arrange(&self, area: Rect, _scroll: f64) -> Arrangement {
        if self.windows.is_empty() {
            *self.last.borrow_mut() = (area, Vec::new(), Arranged::default());
            return Arrangement::default();
        }
        let active = self.active_index();
        let arranged = self.compute(&self.windows, active, area);
        let mut tiles: Vec<Tile> = self
            .windows
            .iter()
            .zip(&arranged.rects)
            .map(|(&window, &rect)| Tile { window, rect })
            .collect();
        let mut out = Arrangement {
            hidden: arranged.hidden.iter().map(|&i| self.windows[i]).collect(),
            raised: arranged.raised.iter().map(|&i| self.windows[i]).collect(),
            ..Arrangement::default()
        };
        // A maximized window takes the whole area, above the others.
        let whole = {
            let inner = self.inner(area);
            if self.gaps() {
                inner.inset(self.params.gap / 2.0)
            } else {
                inner
            }
        };
        for tile in &mut tiles {
            if self.maximized.contains(&tile.window) {
                tile.rect = whole;
                if !out.raised.contains(&tile.window) {
                    out.raised.push(tile.window);
                }
            }
        }
        if let Some(a) = active.map(|i| self.windows[i])
            && let Some(i) = out.raised.iter().position(|&w| w == a)
        {
            let w = out.raised.remove(i);
            out.raised.push(w);
        }
        *self.last.borrow_mut() = (area, tiles.clone(), arranged);
        out.tiles = tiles;
        out
    }

    fn set_maximized(&mut self, windows: &[WindowId]) {
        self.maximized = self.windows.iter().copied().filter(|w| windows.contains(w)).collect();
    }

    fn column_width(&self, window: WindowId) -> Option<f64> {
        self.share(window, true)
    }

    fn window_height(&self, window: WindowId) -> Option<f64> {
        self.share(window, false)
    }

    fn hint(&self, window: WindowId, area: Rect, _scroll: f64, point: PointF) -> Option<Hint> {
        let rest: Vec<WindowId> = self.windows.iter().copied().filter(|&w| w != window).collect();
        let mut at = None;
        if self.has("drop") {
            let ctx = self.ctx(&rest, None, area);
            let new = self.window_json(rest.len(), window);
            if let Some(v) = self.call("drop", vec![ctx, new, json!({ "x": point.x, "y": point.y })]) {
                at = data::num(&v).map(|f| (f.max(1.0) as usize - 1).min(rest.len()));
            }
        }
        let at = at.unwrap_or_else(|| {
            // The tile under the pointer (the nearest over a gap).
            let distance = |r: &Rect| {
                let dx = (r.x - point.x).max(point.x - (r.x + r.w)).max(0.0);
                let dy = (r.y - point.y).max(point.y - (r.y + r.h)).max(0.0);
                dx * dx + dy * dy
            };
            let tiles = self.tiles();
            tiles
                .iter()
                .enumerate()
                .min_by(|a, b| distance(&a.1.rect).total_cmp(&distance(&b.1.rect)))
                .map_or(0, |(i, _)| i)
                .min(rest.len())
        });
        let mut order = rest;
        order.insert(at, window);
        let arranged = self.compute(&order, Some(at), area);
        Some(Hint {
            insertion: Insertion::At(at),
            rect: arranged.rects[at],
        })
    }

    fn insert_at(&mut self, window: WindowId, at: Insertion) {
        if self.contains(window) {
            return;
        }
        let index = match at {
            Insertion::At(i) | Insertion::Column(i) => i,
            Insertion::InColumn { column, .. } => column,
        }
        .min(self.windows.len());
        self.windows.insert(index, window);
        self.active = index;
    }

    fn group(&self, window: WindowId) -> Vec<WindowId> {
        self.tabs(window).map_or_else(|| vec![window], |t| t.windows)
    }

    fn tabs(&self, window: WindowId) -> Option<Tabs> {
        let i = self.index(window)?;
        let last = self.last.borrow();
        let group = last.2.tabs.iter().find(|g| g.contains(&i))?;
        let windows: Vec<WindowId> = group.iter().filter_map(|&j| self.windows.get(j).copied()).collect();
        let shown = group
            .iter()
            .position(|&j| Some(j) == self.active_index())
            .or_else(|| group.iter().position(|j| !last.2.hidden.contains(j)))
            .unwrap_or(0);
        Some(Tabs { windows, active: shown })
    }

    fn info(&self) -> LayoutInfo {
        LayoutInfo {
            name: self.name,
            index: self.active_index(),
            count: self.windows.len(),
            ratio: self.number("ratio"),
            masters: self.number("masters").map(|m| m.max(0.0) as usize),
            orientation: self
                .state
                .get("orientation")
                .and_then(Value::as_str)
                .and_then(Orientation::from_name),
            tabbed: self.active().is_some_and(|a| self.tabs(a).is_some()),
        }
    }
}
