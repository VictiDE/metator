//! The look's effects at limen's hooks (limen's `docs/animation-shaders.md`,
//! victi-config's `fx`): which windows each hook applies to (the effects'
//! `windows`, matched as window rules match), why a window is hidden or
//! shown (minimised, restored, sent to another workspace), and whether a
//! switch of workspace is limen's to draw (`[motion] workspace = "look"`).
//!
//! The plan is the file `[motion] look_effects` of limen.toml names (the
//! shell writes it when it applies a look); limen draws, metator only
//! tells. Only to a compositor whose capabilities have `effect_hooks`.

use std::collections::BTreeMap;

use limen_protocols::window_management::client::limen_window_manager_v1::Capabilities;

use crate::conn::Wm;
use crate::model::{OutputId, Targets, WindowId, WindowInfo, WorkspaceId};
use crate::rules::Pattern;
use crate::switch_motion::{Kind, Params};

/// Hook indices (limen-protocols' `effects::Hook`).
pub const MINIMIZE: u32 = 3;
pub const RESTORE: u32 = 4;
pub const TO_WORKSPACE: u32 = 5;
pub const WORKSPACE: u32 = 7;

/// An app id pattern and a title pattern; none matches any.
type Windows = (Option<Pattern>, Option<Pattern>);

/// The window patterns of each hook that has some.
#[derive(Default, Clone)]
pub struct Plan {
    /// (hook index, patterns): a window gets the hook when one matches.
    limited: Vec<(u32, Vec<Windows>)>,
}

impl Plan {
    /// The plan `motion` names (none when it names none, or it cannot be
    /// read: limen says why).
    pub fn from_motion(motion: &victi_config::MotionConfig) -> Plan {
        let Some(path) = motion.look_effects.as_deref() else {
            return Plan::default();
        };
        let plan = match std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|t| victi_config::fx::Plan::parse(&t))
        {
            Ok(p) => p,
            Err(e) => {
                tracing::debug!("the look's effects ({path}): {e}");
                return Plan::default();
            }
        };
        let mut limited = Vec::new();
        for (hook, planned) in &plan.hooks {
            if planned.windows.is_empty() {
                continue;
            }
            let Some(index) = victi_config::fx::HOOKS.iter().position(|h| h == hook) else {
                continue;
            };
            let compile = |p: &Option<victi_config::Pattern>| p.as_ref().and_then(|p| Pattern::from_config(p).ok());
            let patterns = planned
                .windows
                .iter()
                .map(|w| (compile(&w.app_id), compile(&w.title)))
                .collect();
            limited.push((index as u32, patterns));
        }
        Plan { limited }
    }

    /// The hooks whose effects apply to a window: every hook, but those
    /// whose patterns it does not match.
    pub fn mask(&self, info: &WindowInfo) -> u32 {
        let mut mask = u32::MAX;
        for (hook, patterns) in &self.limited {
            let ok = |p: &Option<Pattern>, v: &Option<String>| {
                p.as_ref().is_none_or(|p| p.matches(v.as_deref().unwrap_or("")))
            };
            if !patterns.iter().any(|(a, t)| ok(a, &info.app_id) && ok(t, &info.title)) {
                mask &= !(1 << hook);
            }
        }
        mask
    }
}

/// What was last seen of each shown window, to say why it is hidden.
#[derive(Default)]
pub struct Seen {
    /// The workspace it was shown on, and that workspace's index on its
    /// output.
    shown: BTreeMap<WindowId, (WorkspaceId, usize)>,
    /// Minimised when it was hidden.
    minimized: BTreeMap<WindowId, bool>,
}

impl Seen {
    /// The window is shown on `ws` (index `index`).
    pub fn shown(&mut self, id: WindowId, ws: WorkspaceId, index: usize) {
        self.shown.insert(id, (ws, index));
    }

    pub fn forget(&mut self, id: WindowId) {
        self.shown.remove(&id);
        self.minimized.remove(&id);
    }

    /// Why window `id` is hidden (`visible` false) or shown now: a hook
    /// and the direction of the other workspace. `ws` and `index` are its
    /// workspace now.
    pub fn transition(
        &mut self,
        id: WindowId,
        visible: bool,
        minimized: bool,
        ws: WorkspaceId,
        index: usize,
    ) -> Option<(u32, i32, i32)> {
        if visible {
            let was = self.minimized.remove(&id).unwrap_or(false);
            return (was && !minimized).then_some((RESTORE, 0, 0));
        }
        self.minimized.insert(id, minimized);
        if minimized {
            return Some((MINIMIZE, 0, 0));
        }
        let (was_ws, was_index) = *self.shown.get(&id)?;
        if was_ws == ws {
            // Its workspace was left (a switch): the switch's to draw.
            return None;
        }
        let dy = if index > was_index { 1 } else { -1 };
        Some((TO_WORKSPACE, 0, dy))
    }
}

/// This part of the connection's state.
#[derive(Default)]
pub struct State {
    /// The plan file read last, and what it says.
    plan_path: Option<String>,
    plan: Plan,
    /// The hooks limen has an effect for (`effect_hooks`).
    pub ready: u32,
    /// The mask sent for each window.
    sent: BTreeMap<WindowId, u32>,
    seen: Seen,
    /// Each output's shown workspace and its index, at the last update.
    shown: BTreeMap<OutputId, (WorkspaceId, usize)>,
}

impl State {
    pub fn forget(&mut self, id: WindowId) {
        self.sent.remove(&id);
        self.seen.forget(id);
    }
}

/// Whether limen draws effects at hooks.
pub fn supported(capabilities: u32) -> bool {
    capabilities & Capabilities::EffectHooks.bits() != 0
}

impl Wm {
    /// A switch of workspace drawn by limen: with `[motion] workspace =
    /// "look"` and an effect ready there, each output whose shown workspace
    /// changed is told (`switch_effect`) before its windows are hidden and
    /// shown, and the switch itself is a cut. Otherwise `params` (a look's
    /// switch without an effect is a slide).
    pub(crate) fn look_switch(&mut self, params: Params) -> Params {
        let look = self
            .wire
            .motion
            .workspace
            .resolve(&self.wire.motion, self.chrome_appearance())
            == victi_config::WorkspaceMotion::Look;
        let drawn = look
            && supported(self.mirror.capabilities)
            && self.wire.hooks.ready & (1 << WORKSPACE) != 0
            && self.chrome_overview_output().is_none()
            && !self.zoom_active();
        let mut shown = BTreeMap::new();
        for o in self.model.outputs() {
            let Some(ws) = o.workspaces.get(o.active) else {
                continue;
            };
            shown.insert(o.id, (ws.id, o.active));
            let Some(&(was, was_index)) = self.wire.hooks.shown.get(&o.id) else {
                continue;
            };
            let here = o.workspaces.iter().any(|w| w.id == was) || self.model.workspace(was).is_none();
            if !drawn || was == ws.id || !here {
                continue;
            }
            if let Some(out) = self.mirror.outputs.get(&o.id) {
                let dy = if o.active > was_index { 1 } else { -1 };
                self.manager.switch_effect(&out.proxy, 0, dy);
            }
        }
        self.wire.hooks.shown = shown;
        if drawn {
            Params {
                kind: Kind::None,
                ..params
            }
        } else {
            params
        }
    }

    /// Before the windows are synced: each window's hooks (the plan's
    /// `windows`), and why a window is about to be hidden or shown.
    pub(crate) fn sync_hooks(&mut self, targets: &Targets) {
        if !supported(self.mirror.capabilities) {
            return;
        }
        let hooks = &mut self.wire.hooks;
        if hooks.plan_path != self.wire.motion.look_effects {
            hooks.plan_path = self.wire.motion.look_effects.clone();
            hooks.plan = Plan::from_motion(&self.wire.motion);
            hooks.sent.clear();
        }
        let index_of = |ws: WorkspaceId| {
            self.model
                .outputs()
                .iter()
                .find_map(|o| o.workspaces.iter().position(|w| w.id == ws))
                .unwrap_or(0)
        };
        for (id, window) in &self.mirror.windows {
            let (Some(target), Some(model)) = (targets.windows.get(id), self.model.window(*id)) else {
                continue;
            };
            let mask = hooks.plan.mask(&model.info);
            if hooks.sent.get(id) != Some(&mask) {
                window.proxy.set_effect_hooks(mask);
                hooks.sent.insert(*id, mask);
            }
            if window.node.is_none() {
                continue;
            }
            let index = index_of(model.workspace);
            if window.sent.visible != target.visible
                && let Some((hook, dx, dy)) =
                    hooks
                        .seen
                        .transition(*id, target.visible, model.minimized, model.workspace, index)
                && hooks.ready & (1 << hook) != 0
            {
                window.proxy.effect_transition(hook, dx, dy);
            }
            if target.visible {
                hooks.seen.shown(*id, model.workspace, index);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(app: &str) -> WindowInfo {
        WindowInfo {
            app_id: Some(app.to_owned()),
            ..Default::default()
        }
    }

    #[test]
    fn a_hook_with_windows_applies_to_those_alone() {
        let plan = Plan {
            limited: vec![(0, vec![(Some(Pattern::parse("org.example.*").unwrap()), None)])],
        };
        assert_eq!(plan.mask(&info("org.example.editor")), u32::MAX);
        assert_eq!(plan.mask(&info("other")), !1);
        assert_eq!(Plan::default().mask(&info("other")), u32::MAX);
    }

    #[test]
    fn hidden_windows_say_why() {
        let mut s = Seen::default();
        let (a, b) = (WorkspaceId(1), WorkspaceId(2));
        let w = WindowId(7);
        s.shown(w, a, 0);
        assert_eq!(s.transition(w, false, true, a, 0), Some((MINIMIZE, 0, 0)));
        assert_eq!(s.transition(w, true, false, a, 0), Some((RESTORE, 0, 0)));
        s.shown(w, a, 0);
        assert_eq!(s.transition(w, false, false, b, 1), Some((TO_WORKSPACE, 0, 1)));
        assert_eq!(
            s.transition(w, true, false, b, 1),
            None,
            "shown again on its new workspace"
        );
        s.shown(w, b, 1);
        assert_eq!(s.transition(w, false, false, b, 1), None, "a switch is the switch's");
    }
}
