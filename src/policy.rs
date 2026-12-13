//! What metator takes from `metator.toml` beyond the layout and the key
//! bindings: window rules, the focus policy and pointer bindings.
//!
//! [`Policy`] is built from victi-config's [`MetatorConfig`] by
//! [`Policy::from_config`]. The only thing victi-config leaves to metator is
//! compiling the regular expressions of rules (it has no regex dependency),
//! so that is where a configuration can still be refused; metator then keeps
//! the policy it had, as with any other invalid file.
//!
//! The schema is documented in victi-config (`docs/architecture.md`, "Window
//! rules, pointer bindings and focus in `metator.toml`") and in the
//! defaults file `victi-config defaults metator` prints.
//!
//! The other settings (`[layout]`, `[columns]`, `[stacking]`, `[[workspaces]]`
//! and the key bindings) are turned into what the model and the bindings take
//! in `config.rs` and `bindings/`.

use victi_config::{MetatorConfig, Modifiers};

use crate::geom::{Point, Size};
use crate::model::{Activation, FocusPolicy, PointerAction};
use crate::rules::{Pattern, Position, Rule};

/// Linux input event codes of the pointer buttons (`BTN_*`), as victi-config
/// gives them (`PointerButton::code`).
pub mod button {
    pub const LEFT: u32 = 0x110;
    pub const RIGHT: u32 = 0x111;
    pub const MIDDLE: u32 = 0x112;
    pub const SIDE: u32 = 0x113;
    pub const EXTRA: u32 = 0x114;
}

/// One pointer binding: a button with exact modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PointerBinding {
    pub button: u32,
    pub modifiers: Modifiers,
    pub action: PointerAction,
}

impl From<&victi_config::PointerBinding> for PointerBinding {
    fn from(binding: &victi_config::PointerBinding) -> PointerBinding {
        PointerBinding {
            button: binding.chord.button.code(),
            modifiers: binding.chord.modifiers,
            action: match binding.action {
                victi_config::PointerAction::MoveWindow => PointerAction::Move,
                victi_config::PointerAction::ResizeWindow => PointerAction::Resize,
            },
        }
    }
}

/// The default pointer bindings (victi-config's): Super + left drag moves,
/// Super + right drag resizes.
pub fn default_pointer_bindings() -> Vec<PointerBinding> {
    MetatorConfig::default()
        .pointer_bindings
        .iter()
        .map(Into::into)
        .collect()
}

/// Everything metator takes from settings beyond layout and key bindings.
#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub rules: Vec<Rule>,
    pub focus: FocusPolicy,
    pub pointer_bindings: Vec<PointerBinding>,
    /// `[effects]` (`crate::effects`).
    pub effects: victi_config::EffectsConfig,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            // The default rules: the password managers' windows, secret
            // (plain globs: they always compile).
            rules: victi_config::default_rules()
                .iter()
                .filter_map(|r| rule(r).ok())
                .collect(),
            focus: FocusPolicy::default(),
            pointer_bindings: default_pointer_bindings(),
            effects: Default::default(),
        }
    }
}

impl Policy {
    /// The policy a configuration describes. Fails when a regular
    /// expression of a rule does not compile.
    pub fn from_config(config: &MetatorConfig) -> Result<Policy, String> {
        let rules = config
            .rules
            .iter()
            .enumerate()
            .map(|(i, r)| rule(r).map_err(|e| format!("rules[{i}]: {e}")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Policy {
            rules,
            focus: FocusPolicy {
                follows_mouse: config.focus.follows_mouse,
                on_activation: match config.focus.on_activation {
                    victi_config::Activation::Focus => Activation::Focus,
                    victi_config::Activation::Smart => Activation::Smart,
                    victi_config::Activation::Urgent => Activation::Urgent,
                },
                back_and_forth: config.focus.workspace_back_and_forth,
                warp_pointer: config.focus.warp_pointer,
            },
            pointer_bindings: config.pointer_bindings.iter().map(Into::into).collect(),
            effects: config.effects.clone(),
        })
    }
}

fn rule(rule: &victi_config::Rule) -> Result<Rule, String> {
    let pattern = |p: &Option<victi_config::Pattern>| p.as_ref().map(Pattern::from_config).transpose();
    Ok(Rule {
        app_id: pattern(&rule.app_id)?,
        title: pattern(&rule.title)?,
        floating: rule.floating,
        size: rule.size.map(|s| Size::new(s.width as i32, s.height as i32)),
        position: rule.position.map(|p| match p {
            victi_config::RulePosition::Centre => Position::Centre,
            victi_config::RulePosition::At { x, y } => Position::At(Point::new(x, y)),
            victi_config::RulePosition::From { corner, x, y } => Position::From(corner, Point::new(x, y)),
        }),
        workspace: rule.workspace.map(|n| n as usize),
        output: rule.output.clone(),
        column_width: rule.column_width,
        fullscreen: rule.fullscreen,
        maximized: rule.maximized,
        focus: rule.focus,
        opacity: rule.opacity,
        layout: rule.layout.map(Into::into),
        always_on_top: rule.always_on_top,
        all_workspaces: rule.all_workspaces,
        snap: rule.snap.map(Into::into),
        secret: rule.secret,
        from_look: rule.look.is_some(),
        effects: crate::effects::EffectRule {
            inactive_opacity: rule.inactive_opacity,
            blur: rule.blur,
            corner: rule.corner,
            shadow: rule.shadow,
            dim: rule.dim,
            tint: rule.tint,
            shader: rule.shader.as_deref().map(expand_home),
            shader_animated: rule.shader_animated,
            override_redirect: rule.override_redirect,
        },
    })
}

/// A path written with `~/` at its start, from the home directory.
pub fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => std::path::Path::new(&home).join(rest).to_string_lossy().into_owned(),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(source: &str) -> MetatorConfig {
        victi_config::load_str(std::path::Path::new("metator.toml"), source).expect("valid configuration")
    }

    #[test]
    fn the_default_policy_is_the_default_configuration() {
        assert_eq!(
            Policy::from_config(&MetatorConfig::default()).unwrap(),
            Policy::default()
        );
        let pointer = default_pointer_bindings();
        assert_eq!(pointer.len(), 2);
        assert_eq!(
            (pointer[0].button, pointer[0].modifiers),
            (button::LEFT, Modifiers::SUPER)
        );
        assert_eq!(pointer[0].action, PointerAction::Move);
        assert_eq!(
            (pointer[1].button, pointer[1].modifiers),
            (button::RIGHT, Modifiers::SUPER)
        );
        assert_eq!(pointer[1].action, PointerAction::Resize);
    }

    #[test]
    fn button_codes_are_the_ones_victi_config_gives() {
        for (name, code) in [
            ("MouseLeft", button::LEFT),
            ("MouseRight", button::RIGHT),
            ("MouseMiddle", button::MIDDLE),
            ("MouseBack", button::SIDE),
            ("MouseForward", button::EXTRA),
        ] {
            assert_eq!(name.parse::<victi_config::PointerChord>().unwrap().button.code(), code);
        }
    }

    #[test]
    fn pointer_bindings_and_focus_come_from_the_configuration() {
        let c = config(
            "[focus]\nfollows_mouse = true\non_activation = \"urgent\"\n\
             [[pointer_bindings]]\nchord = \"Super+Shift+MouseLeft\"\naction = \"resize-window\"\n",
        );
        let policy = Policy::from_config(&c).unwrap();
        assert!(policy.focus.follows_mouse);
        assert_eq!(policy.focus.on_activation, Activation::Urgent);
        assert_eq!(
            policy.pointer_bindings,
            [PointerBinding {
                button: button::LEFT,
                modifiers: Modifiers::SUPER.union(Modifiers::SHIFT),
                action: PointerAction::Resize,
            }]
        );
    }

    #[test]
    fn rules_become_model_rules() {
        let c = config(
            "[[rules]]\napp_id = \"calc*\"\ntitle = \"/^Calc/\"\nfloating = true\nsize = [400, 600]\n\
             position = [10, -20]\nworkspace = 2\noutput = \"DP-1\"\ncolumn_width = 0.4\nfullscreen = false\n\
             maximized = true\nfocus = false\nopacity = 0.5\n\
             [[rules]]\ntitle = \"x\"\nposition = \"center\"\n",
        );
        let rules = Policy::from_config(&c).unwrap().rules;
        assert_eq!(rules.len(), 2);
        let r = &rules[0];
        assert_eq!(r.app_id, Some(Pattern::parse("calc*").unwrap()));
        assert!(r.title.as_ref().unwrap().matches("Calculator"));
        assert!(!r.title.as_ref().unwrap().matches("My Calculator"));
        assert_eq!(r.floating, Some(true));
        assert_eq!(r.size, Some(Size::new(400, 600)));
        assert_eq!(r.position, Some(Position::At(Point::new(10, -20))));
        assert_eq!(r.workspace, Some(2));
        assert_eq!(r.output.as_deref(), Some("DP-1"));
        assert_eq!(r.column_width, Some(0.4));
        assert_eq!(
            (r.fullscreen, r.maximized, r.focus),
            (Some(false), Some(true), Some(false))
        );
        assert_eq!(r.opacity, Some(0.5));
        assert_eq!(rules[1].position, Some(Position::Centre));
        assert_eq!(rules[1].app_id, None);
        assert_eq!(
            (r.layout, r.always_on_top, r.all_workspaces, r.snap),
            (None, None, None, None)
        );
    }

    #[test]
    fn the_rules_of_layout_stacking_and_workspaces_become_model_rules() {
        use crate::layout::Kind;
        use crate::stack::snap::Zone;
        let c = config(
            "[[rules]]\napp_id = \"vault\"\nlayout = \"monocle\"\nalways_on_top = true\n\
             all_workspaces = true\nsnap = \"bottom-left\"\n\
             [[rules]]\napp_id = \"x\"\nalways_on_top = false\nsnap = \"maximize\"\nlayout = \"dwindle\"\n",
        );
        let rules = Policy::from_config(&c).unwrap().rules;
        let r = &rules[0];
        assert_eq!(r.layout, Some(Kind::Monocle));
        assert_eq!(r.always_on_top, Some(true));
        assert_eq!(r.all_workspaces, Some(true));
        assert_eq!(r.snap, Some(Zone::BottomLeft));
        assert_eq!(rules[1].always_on_top, Some(false));
        assert_eq!(rules[1].snap, Some(Zone::Maximize));
        assert_eq!(rules[1].layout, Some(Kind::Dwindle));
    }

    #[test]
    fn a_regular_expression_that_does_not_compile_refuses_the_configuration() {
        // victi-config checks the delimiters; compiling is metator's.
        let c = config("[[rules]]\napp_id = \"ok\"\n[[rules]]\ntitle = \"/(/\"\n");
        let e = Policy::from_config(&c).unwrap_err();
        assert!(e.starts_with("rules[1]: invalid regular expression /(/"), "{e}");
    }
}
