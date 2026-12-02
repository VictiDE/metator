//! The invariants of `docs/invariants.md`, checked on a model after an
//! update. Each check returns what it found wrong, in words.

use std::collections::{BTreeMap, BTreeSet};

use metator::geom::IRect;
use metator::model::{Effect, Mode, Model, SeatId, Targets, WindowId, WorkspaceId};
use metator::stack::interact::MIN_SIZE;

use super::harness::Config;

/// The effects of every update so far, as a state machine: pointer
/// operations per seat and direct mode per window must open and close in
/// pairs, and never name a window that is gone (I-E1, I-E2).
#[derive(Debug, Default)]
pub struct Protocol {
    ops: BTreeSet<SeatId>,
    direct: BTreeSet<WindowId>,
}

impl Protocol {
    /// The effects of one update. `gone` are the windows closed in an
    /// earlier update: no effect may name one. (One closed during this
    /// update may still be named: the connection drops what it asks for a
    /// window that is gone.)
    pub fn update(&mut self, effects: &[Effect], model: &Model, gone: &BTreeSet<WindowId>, out: &mut Vec<String>) {
        let live: BTreeSet<WindowId> = model.windows().map(|w| w.id).collect();
        for effect in effects {
            let named = match *effect {
                Effect::Close(w) | Effect::BeginDirect(w) | Effect::DirectPosition(w, _) | Effect::EndDirect(w, _) => {
                    Some(w)
                }
                Effect::StartPointerOp(_) | Effect::EndPointerOp(_) => None,
            };
            if let Some(w) = named
                && gone.contains(&w)
            {
                out.push(format!("I-E1: {effect:?} names a window closed in an earlier update"));
            }
            match *effect {
                Effect::Close(_) => {}
                Effect::StartPointerOp(s) => {
                    if !self.ops.insert(s) {
                        out.push(format!("I-E2: a second pointer operation on {s:?}"));
                    }
                }
                Effect::EndPointerOp(s) => {
                    if !self.ops.remove(&s) {
                        out.push(format!("I-E2: end_pointer_op on {s:?} without an operation"));
                    }
                }
                Effect::BeginDirect(w) => {
                    if !self.direct.insert(w) {
                        out.push(format!("I-E2: begin_direct twice for {w:?}"));
                    }
                }
                Effect::DirectPosition(w, p) => {
                    if !self.direct.contains(&w) {
                        out.push(format!("I-E2: a direct position for {w:?} outside direct mode"));
                    }
                    if !p.x.is_finite() || !p.y.is_finite() {
                        out.push(format!("I-N1: direct position not finite: {effect:?}"));
                    }
                }
                Effect::EndDirect(w, v) => {
                    if !self.direct.remove(&w) {
                        out.push(format!("I-E2: end_direct for {w:?} outside direct mode"));
                    }
                    if !v.x.is_finite() || !v.y.is_finite() {
                        out.push(format!("I-N1: velocity not finite: {effect:?}"));
                    }
                }
            }
        }
        // A window that closed took its node, and its direct mode, along.
        self.direct.retain(|w| live.contains(w));
        match model.grab() {
            Some(grab) => {
                if self.ops != BTreeSet::from([grab.seat]) {
                    out.push(format!(
                        "I-E2: a grab on {:?} but the operations started are {:?}",
                        grab.seat, self.ops
                    ));
                }
                if self.direct.iter().any(|&w| w != grab.window) {
                    out.push(format!("I-E2: direct mode left on {:?}", self.direct));
                }
            }
            None => {
                if !self.ops.is_empty() {
                    out.push(format!("I-E2: no grab but operations still open: {:?}", self.ops));
                }
                if !self.direct.is_empty() {
                    out.push(format!("I-E2: no grab but direct mode still on: {:?}", self.direct));
                }
            }
        }
    }

    pub fn reset(&mut self) {
        *self = Protocol::default();
    }
}

/// Every window's parent chain, with the windows that are in a loop.
fn ancestors(model: &Model) -> (BTreeMap<WindowId, Vec<WindowId>>, BTreeSet<WindowId>) {
    let mut chains = BTreeMap::new();
    let mut looped = BTreeSet::new();
    for window in model.windows() {
        let mut chain = Vec::new();
        let mut at = window.info.parent;
        while let Some(p) = at {
            if p == window.id || chain.contains(&p) {
                looped.insert(window.id);
                break;
            }
            let Some(pw) = model.window(p) else {
                break;
            };
            chain.push(p);
            at = pw.info.parent;
        }
        chains.insert(window.id, chain);
    }
    (chains, looped)
}

/// Whether `window` is `of` or one of its dialogs, down the chain.
pub fn descends(model: &Model, window: WindowId, of: WindowId) -> bool {
    let mut at = Some(window);
    for _ in 0..=model.windows().count() {
        match at {
            Some(w) if w == of => return true,
            Some(w) => at = model.window(w).and_then(|w| w.info.parent),
            None => return false,
        }
    }
    false
}

/// Whether a window's workspace is shown on its output and it is not
/// minimized.
pub fn is_visible(model: &Model, id: WindowId) -> bool {
    let Some(window) = model.window(id) else {
        return false;
    };
    !window.minimized
        && model
            .output_of(window.workspace)
            .is_some_and(|o| o.active_workspace().map(|w| w.id) == Some(window.workspace))
}

/// All checks of one update. `config` is what the harness configured.
pub fn check(model: &Model, targets: &Targets, config: &Config) -> Vec<String> {
    let mut out = Vec::new();
    membership(model, targets, &mut out);
    if !out.is_empty() {
        // The rest assumes the structure holds.
        return out;
    }
    layouts(model, &mut out);
    focus(model, targets, config, &mut out);
    geometry(model, targets, config, &mut out);
    super::hints::check(model, targets, &mut out);
    stacking(model, targets, &mut out);
    hit_test(model, targets, &mut out);
    workspaces(model, config, &mut out);
    fixed_numbers(model, &mut out);
    strips(model, targets, &mut out);
    // I-D3: a window gets a bounded number of proposals after the last
    // external change, whatever it commits (`settle.rs` has the clients).
    for window in model.windows() {
        let n = model.settling(window.id);
        if n > metator::settle::LIMIT {
            out.push(format!(
                "I-D3: window {} got {n} proposals since the last external change",
                window.id.0
            ));
        }
    }
    out
}

/// I-W1..I-W4: every window on exactly one workspace, every workspace on
/// one output (or none), the workspace list in shape.
fn membership(model: &Model, targets: &Targets, out: &mut Vec<String>) {
    let all: BTreeSet<WindowId> = model.windows().map(|w| w.id).collect();
    let targeted: BTreeSet<WindowId> = targets.windows.keys().copied().collect();
    if all != targeted {
        out.push(format!("I-W1: targets for {targeted:?}, windows {all:?}"));
    }
    let stacked: BTreeSet<WindowId> = targets.stack.iter().copied().collect();
    if stacked != all || targets.stack.len() != all.len() {
        out.push(format!("I-W1: the stack {:?} is not every window once", targets.stack));
    }
    let mut seen_ws = BTreeSet::new();
    let mut seen_win: BTreeMap<WindowId, WorkspaceId> = BTreeMap::new();
    let mut outputs = BTreeSet::new();
    let lists = model
        .outputs()
        .iter()
        .flat_map(|o| o.workspaces.iter())
        .chain(model.homeless().iter());
    for ws in lists {
        if !seen_ws.insert(ws.id) {
            out.push(format!("I-W2: workspace {:?} is in two places", ws.id));
        }
        for &w in &ws.windows {
            if let Some(other) = seen_win.insert(w, ws.id) {
                out.push(format!("I-W1: {w:?} is on {other:?} and {:?}", ws.id));
            }
            match model.window(w) {
                None => out.push(format!("I-W1: {:?} lists {w:?}, which is gone", ws.id)),
                Some(win) if win.workspace != ws.id => out.push(format!(
                    "I-W1: {w:?} is listed on {:?} but says {:?}",
                    ws.id, win.workspace
                )),
                Some(_) => {}
            }
        }
    }
    for w in &all {
        if !seen_win.contains_key(w) {
            out.push(format!("I-W1: {w:?} is on no workspace"));
        }
    }
    for output in model.outputs() {
        if !outputs.insert(output.id) {
            out.push(format!("I-W2: output {:?} twice", output.id));
        }
        let n = output.workspaces.len();
        if n == 0 || output.active >= n {
            out.push(format!("I-W3: output {:?} shows {} of {n}", output.id, output.active));
            continue;
        }
        // I-W7: fixed workspaces: by number on each output, no empty
        // unnumbered one but a shown one (I-W6 below: the numbers).
        if model.fixed_count() > 0 {
            let numbers: Vec<usize> = output.workspaces.iter().filter_map(|w| w.number()).collect();
            if !numbers.is_sorted() {
                out.push(format!(
                    "I-W7: output {:?} lists its workspaces as {numbers:?}",
                    output.id
                ));
            }
            for (i, ws) in output.workspaces.iter().enumerate() {
                if ws.is_disposable() && i != output.active {
                    out.push(format!(
                        "I-W7: output {:?} keeps an empty unnumbered workspace at {i}",
                        output.id
                    ));
                }
            }
            continue;
        }
        if !output.workspaces[n - 1].is_disposable() {
            out.push(format!(
                "I-W3: output {:?} has no empty workspace at the end",
                output.id
            ));
        }
        for (i, ws) in output.workspaces.iter().enumerate() {
            if ws.is_disposable() && i != n - 1 && i != output.active {
                out.push(format!(
                    "I-W3: output {:?} keeps an empty workspace at {i} of {n} (showing {})",
                    output.id, output.active
                ));
            }
        }
    }
}

/// I-L1: a workspace's layout holds exactly its windows that are tiled
/// (not floating, not minimized), once each. I-L11: the layouts are the
/// mode's: scrolling columns on every workspace in scrolling mode, a
/// tiling layout (never columns) on every one in tiling mode; stacking
/// keeps those of the mode it came from (`Model::arrangement`).
fn layouts(model: &Model, out: &mut Vec<String>) {
    let lists = model
        .outputs()
        .iter()
        .flat_map(|o| o.workspaces.iter())
        .chain(model.homeless().iter());
    let arrangement = model.arrangement();
    if !arrangement.tiled() || (model.mode().tiled() && model.mode() != arrangement) {
        out.push(format!("I-L11: mode {:?} over {arrangement:?}", model.mode()));
    }
    for ws in lists {
        let columns = ws.layout().name() == "columns";
        if columns != (arrangement == Mode::Scrolling) {
            out.push(format!(
                "I-L11: {:?} has {} in {:?} over {arrangement:?}",
                ws.id,
                ws.layout().name(),
                model.mode()
            ));
        }
        let in_layout = ws.layout().windows();
        let set: BTreeSet<WindowId> = in_layout.iter().copied().collect();
        if set.len() != in_layout.len() {
            out.push(format!("I-L1: {:?}'s layout has a window twice: {in_layout:?}", ws.id));
        }
        let tiled: BTreeSet<WindowId> = ws
            .windows
            .iter()
            .copied()
            .filter(|w| model.window(*w).is_some_and(|w| !w.floating && !w.minimized))
            .collect();
        if set != tiled {
            out.push(format!(
                "I-L1: {:?}'s layout holds {set:?}, its tiled windows are {tiled:?}",
                ws.id
            ));
        }
        if let Some(active) = ws.layout().active()
            && !set.contains(&active)
        {
            out.push(format!(
                "I-L1: {:?}'s layout's active window {active:?} is not in it",
                ws.id
            ));
        }
    }
}

/// I-F1..I-F4.
fn focus(model: &Model, targets: &Targets, config: &Config, out: &mut Vec<String>) {
    let has_outputs = !model.outputs().is_empty();
    if targets.focus != model.focus() {
        out.push("I-F1: targets' focus is not the model's".into());
    }
    match model.focus() {
        Some(f) => match model.window(f) {
            None => out.push(format!("I-F1: focus on {f:?}, which is gone")),
            Some(window) if has_outputs => {
                if window.minimized {
                    out.push(format!("I-F1: focus on minimized {f:?}"));
                }
                if !is_visible(model, f) {
                    out.push(format!("I-F1: focus on {f:?}, whose workspace is not shown"));
                } else if !targets.windows[&f].visible {
                    out.push(format!("I-F1: focus on {f:?}, which its layout hides"));
                }
                let output = model.output_of(window.workspace).map(|o| o.id);
                if output.is_some() && output != model.focused_output() {
                    out.push(format!(
                        "I-F2: focus on {f:?} of {output:?} but the focused output is {:?}",
                        model.focused_output()
                    ));
                }
                if !config.quiet
                    && let Some(dialog) = model.modal_dialog(f).filter(|d| !config.late_modal.contains(d))
                {
                    out.push(format!("I-F4: focus on {f:?}, which has modal {dialog:?} open"));
                }
                // I-F6: the focused window is seen: no window that covers
                // its output (fullscreen there) hides it, but the one it is
                // a dialog of (down the chain).
                for other in model.windows() {
                    if other.id != f
                        && model.covers_output(other.id)
                        && model.output_of(other.workspace).map(|o| o.id) == output
                        && !descends(model, f, other.id)
                    {
                        out.push(format!(
                            "I-F6: focus on {f:?}, hidden under {:?}, fullscreen on its output",
                            other.id
                        ));
                    }
                }
                // And as limen is told it: no fullscreen window (covering
                // its output or shown in its own place) is stacked above
                // the focused one where that one's middle is drawn, among
                // free windows or over tiled ones (the soak's finding: a
                // floating fullscreen window over a new window that took
                // focus).
                let pos = |w: WindowId| targets.stack.iter().position(|&x| x == w);
                let middle = model.drawn_rect(f).filter(|r| r.w > 0 && r.h > 0).map(|r| {
                    metator::geom::PointF::new(
                        f64::from(r.x) + f64::from(r.w) / 2.0,
                        f64::from(r.y) + f64::from(r.h) / 2.0,
                    )
                });
                if targets.windows[&f].visible
                    && let Some(middle) = middle
                {
                    for other in model.windows() {
                        let over = other.id != f
                            && other.fullscreen
                            && targets.windows[&other.id].visible
                            && model.output_of(other.workspace).map(|o| o.id) == output
                            && !descends(model, f, other.id)
                            // (Its own dialog is above it, as any; a dialog
                            // stays above its parent, which places it.)
                            && !descends(model, other.id, f)
                            && other.info.parent.is_none_or(|p| model.window(p).is_none())
                            && pos(other.id) > pos(f)
                            && model.drawn_rect(other.id).is_some_and(|r| r.contains(middle));
                        if over {
                            out.push(format!(
                                "I-F6: focus on {f:?}, under fullscreen {:?} in the stacking order ({:?} over {:?})",
                                other.id,
                                model.drawn_rect(other.id),
                                model.drawn_rect(f)
                            ));
                        }
                    }
                }
            }
            Some(_) => {}
        },
        None if has_outputs => {
            // Rules may keep (or have kept) a new window from taking focus.
            let quiet = config.quiet;
            let output = model
                .focused_output()
                .and_then(|f| model.outputs().iter().find(|o| o.id == f))
                .or(model.outputs().first());
            if !quiet && let Some(ws) = output.and_then(|o| o.active_workspace()) {
                let shown: Vec<WindowId> = ws
                    .windows
                    .iter()
                    .copied()
                    .filter(|w| targets.windows[w].visible)
                    .collect();
                if !shown.is_empty() {
                    out.push(format!(
                        "I-F1: no focus while {shown:?} are shown on the focused output's workspace"
                    ));
                }
            }
        }
        None => {}
    }
    // I-F5: what the connection checks at run time (and repairs): no focus
    // while the focused output shows a window that can take it, rules or
    // not (a window a rule kept from focus is not one).
    if has_outputs && let Some(w) = model.focus_lost() {
        out.push(format!("I-F5: nothing has focus, {w:?} could have it"));
    }
    let lists = model
        .outputs()
        .iter()
        .flat_map(|o| o.workspaces.iter())
        .chain(model.homeless().iter());
    for ws in lists {
        let mut seen = BTreeSet::new();
        for w in &ws.history {
            if !seen.insert(*w) {
                out.push(format!("I-F3: {w:?} twice in {:?}'s history", ws.id));
            }
            if !ws.windows.contains(w) {
                out.push(format!("I-F3: {:?}'s history has {w:?}, which is not there", ws.id));
            } else if model.window(*w).is_some_and(|win| win.minimized) {
                out.push(format!("I-F3: {:?}'s history has minimized {w:?}", ws.id));
            }
        }
        if let Some(f) = ws.focus
            && !ws.windows.contains(&f)
        {
            out.push(format!(
                "I-F3: {:?} remembers focus on {f:?}, which is not there",
                ws.id
            ));
        }
    }
}

fn fits_i32(r: IRect) -> bool {
    r.x.checked_add(r.w).is_some() && r.y.checked_add(r.h).is_some()
}

/// I-G1..I-G7.
fn geometry(model: &Model, targets: &Targets, config: &Config, out: &mut Vec<String>) {
    let params = model.params();
    for (id, target) in &targets.windows {
        let window = model.window(*id).expect("checked");
        if let Some(r) = target.rect
            && (r.w < 0 || r.h < 0 || !fits_i32(r))
        {
            out.push(format!("I-N1: {id:?} gets {r:?}"));
        }
        // I-G9: never a rectangle of no size (a window proposed 0 chooses
        // its own size), but for a floating window still to commit its
        // first one, which is proposed 0 × 0 on purpose.
        if let Some(r) = target.rect
            && (r.w < 1 || r.h < 1)
            && !(window.centre_on_commit && r.w == 0 && r.h == 0)
        {
            out.push(format!("I-G9: {id:?} gets {r:?}"));
        }
        if !target.opacity.is_finite() || !(0.0..=1.0).contains(&target.opacity) {
            out.push(format!("I-N1: {id:?} has opacity {}", target.opacity));
        }
        let output = model.output_of(window.workspace);
        // I-G5: fullscreen covers its whole output (on an output of no
        // size it is at its corner with some size: I-G9), unless it is a
        // column of the strip that focus has left: then it is at its slot,
        // with the output's size, cut to the slot, the bar not hidden for
        // it.
        let covers = |r: Option<IRect>, g: IRect| match r {
            Some(r) if g.w <= 0 || g.h <= 0 => r.origin() == g.origin(),
            r => r == Some(g),
        };
        let on = model.fullscreen_on(window);
        if let Some(o) = output
            && on
            && !covers(target.rect, o.geometry)
        {
            out.push(format!(
                "I-G5: fullscreen {id:?} at {:?}, its output is {:?}",
                target.rect, o.geometry
            ));
        }
        if let Some(o) = output
            && window.fullscreen
            && !on
            && !window.minimized
        {
            // Its workspace's focus is elsewhere: in its own place (its
            // slot, or its free geometry), still proposed the output.
            let free = model.mode() == Mode::Stacking || window.floating;
            let place = if free {
                window.free.filter(|f| f.w > 0 && f.h > 0)
            } else {
                window.slot
            };
            let sized = target.rect.is_some_and(|r| r.size() == o.geometry.size());
            if o.geometry.w > 0 && o.geometry.h > 0 && !sized {
                out.push(format!(
                    "I-G5: fullscreen {id:?} not covering its output is proposed {:?}, its output is {:?}",
                    target.rect, o.geometry
                ));
            }
            if let (Some(place), Some(drawn)) = (place, model.drawn_rect(*id))
                && !place.contains_rect(drawn)
            {
                out.push(format!(
                    "I-G5: fullscreen {id:?} not covering its output drawn at {drawn:?}, outside its place {place:?}"
                ));
            }
        }
        if target.visible && on && output.is_some_and(|o| !targets.cover.contains(&o.id)) {
            out.push(format!("I-G5: fullscreen {id:?} shown but the bar is not hidden"));
        }
        if target.visible && model.covers_output(*id) != (on && !window.minimized) {
            out.push(format!("I-G5: {id:?} shown, covers_output disagrees"));
        }
        if let Some(o) = output
            && targets.cover.contains(&o.id)
            && !model
                .windows()
                .any(|w| model.covers_output(w.id) && model.output_of(w.workspace).map(|x| x.id) == Some(o.id))
        {
            out.push(format!(
                "I-G5: the bar of {:?} is hidden with nothing covering it",
                o.id
            ));
        }
        // I-G7: a tiled fullscreen window stays in its strip.
        let free = model.mode() == Mode::Stacking || window.floating;
        let moved = model.grab().is_some_and(|g| g.window == *id && !g.is_resize());
        if window.fullscreen && !free && !moved && output.is_some() && target.strip != Some(window.workspace) {
            out.push(format!(
                "I-G7: tiled fullscreen {id:?} is not in its workspace's strip ({:?})",
                target.strip
            ));
        }
        // Minimized windows are out of the layout (and keep no slot).
        if !target.tiled || output.is_none() || window.minimized {
            continue;
        }
        // I-G7: a strip's window is in its workspace's strip (drawn
        // relative to the group, confined to its output's usable area) and
        // drawn, as the model knows it, nowhere outside that area.
        if let Some(o) = output {
            let moved = model.grab().is_some_and(|g| g.window == *id && !g.is_resize());
            if !moved && target.strip != Some(window.workspace) {
                out.push(format!(
                    "I-G7: tiled {id:?} is not in its workspace's strip ({:?})",
                    target.strip
                ));
            }
            if !moved && targets.strips.get(&window.workspace).map(|s| s.output) != Some(o.id) {
                out.push(format!("I-G7: the strip of {id:?}'s workspace is not on its output"));
            }
            if let Some(drawn) = model.drawn_rect(*id)
                && !moved
                && !o.area.contains_rect(drawn)
            {
                out.push(format!(
                    "I-G7: tiled {id:?} drawn at {drawn:?}, outside its output's area {:?}",
                    o.area
                ));
            }
        }
        // I-G2: a tiled window has a slot and never draws outside it.
        let Some(slot) = window.slot else {
            out.push(format!("I-G2: tiled {id:?} has no slot"));
            continue;
        };
        if let Some(drawn) = model.drawn_rect(*id)
            && !slot.contains_rect(drawn)
        {
            out.push(format!(
                "I-G2: tiled {id:?} drawn at {drawn:?}, outside its slot {slot:?}"
            ));
        }
        if let (Some(size), Some(clip)) = (window.size, target.clip)
            && (clip.w > slot.w || clip.h > slot.h || clip.w > size.w || clip.h > size.h)
        {
            out.push(format!(
                "I-G2: {id:?} clipped to {clip:?}, slot {slot:?}, size {size:?}"
            ));
        }
    }
    // Slots inside the area and not overlapping, on shown workspaces.
    for output in model.outputs() {
        let Some(ws) = output.active_workspace() else {
            continue;
        };
        let area = output.area;
        let columns = ws.layout().name() == "columns";
        // On outputs of a few pixels tiles collapse; nothing is to be seen.
        let roomy = f64::from(area.w) > 2.0 * params.outer_gap + params.gap + 64.0
            && f64::from(area.h) > 2.0 * params.outer_gap + params.gap + 64.0;
        // A tiled window being moved follows the pointer, over the others.
        let dragged = model.grab().filter(|g| !g.is_resize()).map(|g| g.window);
        let tiled: Vec<(WindowId, IRect)> = ws
            .windows
            .iter()
            .copied()
            .filter(|w| targets.windows[w].tiled && targets.windows[w].visible && Some(*w) != dragged)
            .filter_map(|w| Some((w, model.window(w)?.slot?)))
            .collect();
        // I-L10: no tile below the minimum each way (or the area within
        // the outer gap, where that is less), to the output's pixel grid:
        // its edges and the gap snapped to it may take up to two steps off
        // (20 logical pixels at 1.1, 8 at 1.25; 2 at an integer scale).
        let span = |len: i32| {
            let inner = f64::from(len) - 2.0 * params.outer_gap;
            if inner > 0.0 { inner } else { f64::from(len.max(0)) }
        };
        let step = f64::from(metator::grid::step_of(output.scale));
        let least = |len: i32| (metator::layout::MIN_TILE.min(span(len)) - 2.0 * step - 1.0).floor() as i32;
        for &(w, slot) in &tiled {
            let window = model.window(w).expect("listed");
            if !(window.maximized || window.fullscreen) && (slot.w < least(area.w) || slot.h < least(area.h)) {
                out.push(format!(
                    "I-L10: {w:?}'s slot {slot:?} is below the minimum tile in {area:?}"
                ));
            }
        }
        for &(w, slot) in &tiled {
            // (A tile on an output of a few pixels is a pixel: I-G9.)
            if !roomy || slot.w <= 1 || slot.h <= 1 {
                continue;
            }
            let window = model.window(w).expect("listed");
            let inside_y = slot.y >= area.y - 1 && slot.bottom() <= area.bottom() + 1;
            let inside_x = slot.x >= area.x - 1 && slot.right() <= area.right() + 1;
            // I-G3: list layouts keep every tile in the area; columns keep
            // the strip's height and show the active column whole.
            if !inside_y || (!columns && !inside_x) {
                out.push(format!("I-G3: {w:?}'s slot {slot:?} leaves the usable area {area:?}"));
            }
            if columns && model.focus() == Some(w) && slot.w <= area.w && !inside_x && !window.maximized {
                out.push(format!(
                    "I-G3: focused {w:?} at {slot:?} is not shown whole in {area:?}"
                ));
            }
            // I-G14: every edge of the tile (and so every gap between two)
            // is a whole physical pixel of its output: `(x - output.x) ×
            // scale / 120` an integer. A maximized window fills the area
            // as limen gives it, edges off the grid included.
            // In scrolling columns a maximized or fullscreen column's
            // neighbours touch it: that strip is not on the grid.
            let strip_off_grid = columns
                && ws
                    .layout()
                    .windows()
                    .iter()
                    .any(|w| model.window(*w).is_some_and(|w| w.maximized || w.fullscreen));
            // An axis is on the grid for every tile of the layout or for
            // none: not when a tile is within two steps of its window's
            // minimum, or a few steps long (`PixelGrid::fits`).
            if !(window.maximized || columns && window.fullscreen || strip_off_grid) {
                let whole =
                    |v: i32, origin: i32| (i64::from(v) - i64::from(origin)) * i64::from(output.scale) % 120 == 0;
                let (ox, oy) = (output.geometry.x, output.geometry.y);
                let step = metator::grid::step_of(output.scale);
                let near = |len: i32, min: i32| {
                    step > 1 && (min > 0 && len <= min + 2 * step || len <= metator::grid::TINY_STEPS * step)
                };
                let off = |axis: fn(IRect) -> i32, min: fn(metator::geom::Size) -> i32| {
                    ws.layout().windows().iter().any(|w| {
                        model.window(*w).is_some_and(|w| {
                            w.slot
                                .is_some_and(|s| near(axis(s), min(w.info.hints_within(Some(area)).0)))
                        })
                    })
                };
                let x_ok = off(|r| r.w, |s| s.w) || whole(slot.x, ox) && whole(slot.right(), ox);
                let y_ok = off(|r| r.h, |s| s.h) || whole(slot.y, oy) && whole(slot.bottom(), oy);
                if !(x_ok && y_ok) {
                    out.push(format!(
                        "I-G14: {w:?}'s slot {slot:?} is off the physical pixel grid of {:?} at scale {}/120",
                        output.geometry, output.scale
                    ));
                }
            }
        }
        // I-G4: tiles do not overlap (list layouts draw maximized windows
        // over the others on purpose). Not on outputs of a few pixels,
        // where tiles collapse to a pixel each (I-G9) and may lie on each
        // other.
        for (i, &(a, ra)) in tiled.iter().enumerate().filter(|_| roomy) {
            for &(b, rb) in &tiled[i + 1..] {
                let max = |w: WindowId| model.window(w).is_some_and(|w| w.maximized);
                if !columns && (max(a) || max(b)) {
                    continue;
                }
                // Tiles held at the minimum (cells smaller than it: more
                // windows than the area has room for, I-L10) may lie on
                // each other, to the grid's rounding.
                let held = metator::layout::MIN_TILE as i32 + 2 * metator::grid::step_of(output.scale) + 1;
                let collapsed = |r: IRect| r.w <= held || r.h <= held;
                if collapsed(ra) || collapsed(rb) {
                    continue;
                }
                // (Without gaps, edges computed apart may round a pixel
                // into each other: docs/invariants.md.)
                let shrunk = |r: IRect| IRect::new(r.x + 1, r.y + 1, (r.w - 2).max(0), (r.h - 2).max(0));
                let hit = if params.gap < 2.0 {
                    shrunk(ra).intersects(shrunk(rb))
                } else {
                    ra.intersects(rb)
                };
                if hit {
                    out.push(format!(
                        "I-G4: {a:?} {ra:?} and {b:?} {rb:?} overlap ({})",
                        ws.layout().name()
                    ));
                }
            }
        }
    }
    // I-G6: a free resize asks for a size within the window's hints (and
    // at least the minimum), as of the last motion (before any it asks
    // for the size the window has; hints that change later count from the
    // next).
    if let Some(grab) = model.grab()
        && grab.is_resize()
        && !grab.tiled
        && config.moved
        && (grab.delta.x != 0.0 || grab.delta.y != 0.0)
        && let Some(window) = model.window(grab.window)
    {
        // The hints as metator takes them: sane, and none beyond the
        // output's usable area (I-G9).
        let area = model.output_of(window.workspace).map(|o| o.area);
        let (min, max) = window.info.hints_within(area);
        let ok = |v: i32, lo: i32, hi: i32, floor: i32| v >= floor && v >= lo && (hi <= 0 || v <= hi.max(floor));
        if !ok(grab.size.w, min.w, max.w, MIN_SIZE.w) || !ok(grab.size.h, min.h, max.h, MIN_SIZE.h) {
            out.push(format!("I-G6: resize asks {:?}, hints {min:?}..{max:?}", grab.size));
        }
    }
    // The grabbed window is one that can be grabbed. (Switching workspaces
    // does not end a drag.)
    if let Some(grab) = model.grab() {
        if model.window(grab.window).is_none_or(|w| w.minimized) {
            out.push(format!("I-E3: a grab on {:?}, which is minimized", grab.window));
        }
        if model.window(grab.window).is_some_and(|w| w.fullscreen) {
            out.push(format!("I-E3: a grab on fullscreen {:?}", grab.window));
        }
        // I-E5: a window being moved is on the workspace its output shows:
        // it goes along to one shown meanwhile, seen under the pointer.
        if !grab.is_resize()
            && let Some(window) = model.window(grab.window)
            && let Some(output) = model.output_of(window.workspace)
            && output.active_workspace().map(|w| w.id) != Some(window.workspace)
        {
            out.push(format!(
                "I-E5: {:?} is moved on a workspace its output does not show",
                grab.window
            ));
        }
        if !grab.is_resize() && targets.windows.get(&grab.window).is_some_and(|t| !t.visible) {
            out.push(format!("I-E5: {:?} is moved but not shown", grab.window));
        }
    }
}

/// I-P1: the window found under a point is the topmost window drawn
/// there: at the centre of every shown window, the window found is shown
/// and drawn over that point.
fn hit_test(model: &Model, targets: &Targets, out: &mut Vec<String>) {
    for (id, target) in &targets.windows {
        if !target.visible {
            continue;
        }
        let Some(r) = model.drawn_rect(*id).filter(|r| r.w > 0 && r.h > 0) else {
            continue;
        };
        let p = metator::geom::PointF::new(
            f64::from(r.x) + f64::from(r.w) / 2.0,
            f64::from(r.y) + f64::from(r.h) / 2.0,
        );
        match model.window_at(p) {
            None => out.push(format!("I-P1: nothing found at {p:?}, the centre of shown {id:?}")),
            Some(found) => {
                let drawn = model.drawn_rect(found);
                if !targets.windows[&found].visible || drawn.is_none_or(|d| !d.contains(p)) {
                    out.push(format!(
                        "I-P1: at {p:?} (centre of {id:?} {r:?}) the window found is {found:?}, drawn at {drawn:?}, shown {}",
                        targets.windows[&found].visible
                    ));
                }
            }
        }
    }
}

/// I-S1..I-S4: the stacking order.
fn stacking(model: &Model, targets: &Targets, out: &mut Vec<String>) {
    let pos: BTreeMap<WindowId, usize> = targets.stack.iter().enumerate().map(|(i, &w)| (w, i)).collect();
    let (chains, looped) = ancestors(model);
    // Fullscreen windows that cover their output (a column of the strip
    // that focus has left is stacked as the other tiled windows).
    let fullscreen: BTreeSet<WindowId> = model
        .windows()
        .filter(|w| model.fullscreen_on(w) && is_visible(model, w.id))
        .map(|w| w.id)
        .collect();
    let under_fullscreen = |w: WindowId| fullscreen.contains(&w) || chains[&w].iter().any(|a| fullscreen.contains(a));
    // I-S1: shown fullscreen windows (and their dialogs) above everything.
    for &f in &fullscreen {
        for window in model.windows() {
            let x = window.id;
            if !under_fullscreen(x) && !looped.contains(&x) && pos[&x] > pos[&f] {
                out.push(format!("I-S1: {x:?} is above fullscreen {f:?}"));
            }
        }
    }
    // I-S1: a fullscreen window its workspace's focus left is below
    // every window but its dialogs (and others like it); one that is a
    // dialog itself stays above its parent.
    let sunk = |w: &metator::model::Window| w.fullscreen && !model.fullscreen_on(w);
    for g in model.windows().filter(|w| sunk(w) && chains[&w.id].is_empty()) {
        for x in model.windows() {
            if x.id != g.id
                && !sunk(x)
                && !descends(model, x.id, g.id)
                && !descends(model, g.id, x.id)
                && !looped.contains(&x.id)
                && pos[&x.id] < pos[&g.id]
            {
                out.push(format!(
                    "I-S1: {:?} is below free fullscreen {:?}, which does not cover its output",
                    x.id, g.id
                ));
            }
        }
    }
    // I-S2: dialogs above their parents.
    for window in model.windows() {
        if looped.contains(&window.id) {
            continue;
        }
        if let Some(p) = window.info.parent
            && model.window(p).is_some()
            && pos[&window.id] < pos[&p]
        {
            out.push(format!("I-S2: dialog {:?} is below its parent {p:?}", window.id));
        }
    }
    // Windows that only the general order places.
    let plain: Vec<&metator::model::Window> = model
        .windows()
        .filter(|w| chains[&w.id].is_empty() && !looped.contains(&w.id) && !under_fullscreen(w.id) && !w.fullscreen)
        .filter(|w| !model.windows().any(|c| c.info.parent == Some(w.id)))
        .collect();
    for a in &plain {
        for b in &plain {
            // I-S3: on top above the rest.
            if a.on_top && !b.on_top && pos[&a.id] < pos[&b.id] {
                out.push(format!("I-S3: {:?} is kept on top but below {:?}", a.id, b.id));
            }
            // I-S4: floating above tiled in scrolling and tiling mode.
            if model.mode().tiled() && a.on_top == b.on_top && a.floating && !b.floating && pos[&a.id] < pos[&b.id] {
                out.push(format!("I-S4: floating {:?} is below tiled {:?}", a.id, b.id));
            }
        }
    }
}

/// I-W6: fixed workspaces: each number from 1 to N on exactly one
/// workspace (on an output or without one), and none past N on a
/// workspace without windows.
fn fixed_numbers(model: &Model, out: &mut Vec<String>) {
    let n = model.fixed_count();
    if n == 0 {
        for ws in model
            .outputs()
            .iter()
            .flat_map(|o| o.workspaces.iter())
            .chain(model.homeless())
        {
            if ws.number().is_some() {
                out.push(format!(
                    "I-W6: {:?} keeps number {:?} with dynamic workspaces",
                    ws.id,
                    ws.number()
                ));
            }
        }
        return;
    }
    let mut seen = vec![0usize; n + 1];
    for ws in model
        .outputs()
        .iter()
        .flat_map(|o| o.workspaces.iter())
        .chain(model.homeless())
    {
        match ws.number() {
            Some(k) if (1..=n).contains(&k) => seen[k] += 1,
            Some(k) => out.push(format!("I-W6: {:?} is numbered {k}, past {n}", ws.id)),
            None => {}
        }
    }
    for (k, count) in seen.iter().enumerate().skip(1) {
        if *count != 1 {
            out.push(format!("I-W6: workspace {k} of {n} is on {count} workspaces"));
        }
    }
}

/// I-W5, I-L9, I-M5: workspace names, column widths and
/// the scroll kept for maximized columns.
fn workspaces(model: &Model, config: &Config, out: &mut Vec<String>) {
    let all = || {
        model
            .outputs()
            .iter()
            .flat_map(|o| o.workspaces.iter().map(move |w| (Some(o), w)))
            .chain(model.homeless().iter().map(|w| (None, w)))
    };
    // I-W5: a name is on one workspace and is one the settings give
    // (names are compared as written: victi-config takes "Web" and "web"
    // for two names, where niri takes them for one).
    let mut names: BTreeMap<String, WorkspaceId> = BTreeMap::new();
    for (_, ws) in all() {
        let Some(name) = &ws.name else { continue };
        if let Some(other) = names.insert(name.clone(), ws.id) {
            out.push(format!("I-W5: {:?} and {other:?} are both named {name:?}", ws.id));
        }
        if !config.named.iter().any(|n| &n.name == name) {
            out.push(format!(
                "I-W5: {:?} is named {name:?}, which the settings do not name",
                ws.id
            ));
        }
    }
    for (_, ws) in all() {
        // I-L9: every column's own width (the one it keeps, a preset or a
        // resize; without one, the default) is as wide as columns may be.
        // The width it is shown with may differ where its windows' hints
        // hold it (I-G13: a maximum below the narrowest column).
        let layout = ws.layout();
        if layout.name() == "columns" {
            for w in layout.windows() {
                if let Some(f) = layout.placed(w).and_then(|p| p.width)
                    && !(metator::layout::columns::MIN_WIDTH - 1e-9..=metator::layout::columns::MAX_WIDTH + 1e-9)
                        .contains(&f)
                {
                    out.push(format!("I-L9: {w:?}'s column on {:?} is {f} of the width", ws.id));
                }
            }
        }
    }
    // I-M5: a strip keeps the scroll to give back only for its maximized
    // and fullscreen windows (one may float meanwhile, and gives it back
    // when it is tiled again; what the state file says of it is what it
    // keeps).
    let ident: BTreeMap<String, WindowId> = model
        .windows()
        .filter_map(|w| Some((w.info.identifier.clone()?, w.id)))
        .collect();
    for o in model.resume_state().outputs {
        for ws in o.workspaces {
            for (name, _) in ws.before_max {
                let Some(window) = ident.get(&name).and_then(|w| model.window(*w)) else {
                    continue;
                };
                if !window.maximized && !window.fullscreen {
                    out.push(format!(
                        "I-M5: a scroll is kept for {:?}, which is neither maximized nor fullscreen (floating {}, minimized {}, scratchpad {})",
                        window.id, window.floating, window.minimized, window.scratch
                    ));
                }
            }
        }
    }
}

/// I-G8 and I-G11: what free windows are proposed (pending: not among the
/// checks after every update yet, `model::pending_free_windows_are_asked_within_reason`).
pub fn proposals(model: &Model, targets: &Targets, config: &Config, out: &mut Vec<String>) {
    for (id, t) in &targets.windows {
        let window = model.window(*id).expect("checked");
        let Some(r) = t.rect else { continue };
        let free = model.mode() == Mode::Stacking || window.floating;
        let grabbed = model.grab().is_some_and(|g| g.window == *id);
        let handled = config.handled.contains(id);
        if !free || t.tiled || t.maximized || t.fullscreen || window.snapped.is_some() || grabbed || handled {
            continue;
        }
        let Some(area) = model.output_of(window.workspace).map(|o| o.area) else {
            continue;
        };
        // Outputs smaller than the least size a window is given.
        if area.w < MIN_SIZE.w || area.h < MIN_SIZE.h || (r.w == 0 && r.h == 0) {
            continue;
        }
        // A size it is asked to take: not the one it has, which it chose
        // (and keeps after a drag that did not resize it, or across a move
        // to a smaller output).
        let asked = window.size != Some(r.size());
        // Its own size cut to the usable area (I-G8) is its choice too.
        let cut = window
            .size
            .map(|s| metator::geom::Size::new(s.w.min(area.w), s.h.min(area.h)));
        let made_up = asked && cut != Some(r.size());
        // I-G8: never more than its output's usable area.
        if asked && (r.w > area.w || r.h > area.h) {
            out.push(format!(
                "I-G8: free {id:?} is proposed {r:?}, its output's usable area is {area:?}"
            ));
        }
        // I-G11: within its hints as metator takes them.
        let (min, max) = window.info.hints_within(Some(area));
        let within = |v: i32, lo: i32, hi: i32| v >= lo && (hi <= 0 || v <= hi);
        // For a client that keeps to its own hints (one that commits a
        // size outside them, or of nothing, is taken at its word: I-G9).
        let sane = window
            .size
            .is_none_or(|s| s.w > 1 && s.h > 1 && within(s.w, min.w, max.w) && within(s.h, min.h, max.h));
        if sane && made_up && (!within(r.w, min.w, max.w) || !within(r.h, min.h, max.h)) {
            out.push(format!(
                "I-G11: free {id:?} is proposed {:?}, its hints are {min:?}..{max:?}, it has {:?}",
                r.size(),
                window.size
            ));
        }
    }
}

/// I-G10 and I-E4: the strip of columns, and what a swipe moves.
fn strips(model: &Model, targets: &Targets, out: &mut Vec<String>) {
    let params = model.params();
    // I-E4: the strip a swipe moves is the focused output's shown one.
    if let Some(view) = model.strip_view() {
        let shown = model
            .focused_output()
            .and_then(|f| model.outputs().iter().find(|o| o.id == f))
            .and_then(|o| o.active_workspace())
            .map(|w| w.id);
        if shown != Some(view.workspace) {
            out.push(format!(
                "I-E4: a swipe would move {view:?}, the focused output shows {shown:?}"
            ));
        }
        if !(view.scroll.is_finite() && view.min.is_finite() && view.max.is_finite() && view.min <= view.max) {
            out.push(format!("I-E4: the strip's view is {view:?}"));
        }
    }
    // I-G10: centred always: a focused tiled window whose column fits is
    // in the middle of the usable area, at the strip's ends too.
    if params.centre != metator::layout::Centre::Always || model.mode() != Mode::Scrolling {
        return;
    }
    let Some(f) = model.focus() else { return };
    let Some(window) = model.window(f) else { return };
    let Some(output) = model.output_of(window.workspace) else {
        return;
    };
    let Some(ws) = output.active_workspace().filter(|w| w.id == window.workspace) else {
        return;
    };
    let t = &targets.windows[&f];
    if ws.layout().name() != "columns" || !t.tiled || !t.visible || window.maximized {
        return;
    }
    let (Some(slot), area) = (window.slot, output.area) else {
        return;
    };
    if area.w < 64 || slot.w + 2 * params.outer_gap as i32 > area.w {
        return;
    }
    // Within a pixel, and within the step of its output's grid of whole
    // physical pixels (I-G14) at a fractional scale: each edge goes to the
    // nearest line, the area's own edges may be off it.
    let step = metator::grid::step_of(output.scale);
    let centre = |x: i32, w: i32| 2 * x + w;
    if (centre(slot.x, slot.w) - centre(area.x, area.w)).abs() > 2 * step.max(1) {
        out.push(format!("I-G10: focused {f:?} at {slot:?} is not centred in {area:?}"));
    }
}
