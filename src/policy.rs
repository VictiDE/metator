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
//! [`Seam`] is the other half: the settings metator has that victi-config
//! has no schema for yet (layouts, metator's own actions and their chords,
//! ...). They are Rust values with built-in defaults until victi-config
//! takes them; `docs/architecture.md` ("Settings victi-config does not have
//! yet") lists the TOML they are meant to have.

use victi_config::{Chord, MetatorConfig, Modifiers};

use crate::bindings::actions::Own;
use crate::geom::{Point, Size};
use crate::layout::{Centre, Direction, Horizontal, Kind, Orientation};
use crate::model::NamedWorkspace;
use crate::model::{Activation, FocusPolicy, PointerAction, Vertical};
use crate::rules::{Pattern, Position, Rule};
use crate::stack::snap::SnapSettings;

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

/// The settings victi-config has no schema for yet, with their defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct Seam {
    /// `[layout] default`: the layout new workspaces get.
    pub default_layout: Kind,
    /// `[layout] cycle`: what `next-layout` goes through (empty: all).
    pub layout_cycle: Vec<Kind>,
    /// `[columns] centre`.
    pub centre: Centre,
    /// `[columns] presets`.
    pub presets: Vec<f64>,
    /// `[layout.master_stack] ratio`, `masters`, `orientation`.
    pub master_ratio: f64,
    pub masters: usize,
    pub orientation: Orientation,
    /// `[layout.spiral] ratio` (spiral and dwindle).
    pub split_ratio: f64,
    /// Built-in chords of metator's own actions (registered when the
    /// configured `[[bindings]]` do not use the chord).
    pub own_bindings: Vec<(&'static str, Own)>,
    /// `[stacking] snap`, `snap_edge`, `snap_corner`, `magnet`.
    pub snap: SnapSettings,
    /// `[stacking] remember`: sizes and places kept per app id.
    pub remember_geometry: bool,
    /// `[stacking] state_file`: where they are kept between runs (none:
    /// only in memory). `METATOR_STATE_FILE` names one too.
    pub state_file: Option<std::path::PathBuf>,
    /// `[[workspaces]]`: named workspaces, which stay when empty.
    pub workspaces: Vec<NamedWorkspace>,
}

impl Default for Seam {
    fn default() -> Self {
        let p = crate::layout::LayoutParams::default();
        Seam {
            default_layout: Kind::Columns,
            layout_cycle: Kind::ALL.to_vec(),
            centre: Centre::Never,
            presets: p.presets.widths().to_vec(),
            master_ratio: p.master_ratio,
            masters: p.masters,
            orientation: p.orientation,
            split_ratio: p.split_ratio,
            own_bindings: vec![
                ("Super+Shift+Space", Own::CycleLayout(true)),
                ("Super+Ctrl+Space", Own::CycleLayout(false)),
                ("Super+Shift+Up", Own::Swap(Direction::Up)),
                ("Super+Shift+Down", Own::Swap(Direction::Down)),
                ("Super+I", Own::MasterCount(1)),
                ("Super+Shift+I", Own::MasterCount(-1)),
                ("Super+O", Own::RotateLayout),
                ("Super+R", Own::CycleColumnWidth(true)),
                ("Super+Shift+R", Own::CycleColumnWidth(false)),
                ("Super+W", Own::ToggleTabbed),
                ("Super+C", Own::CentreColumn),
                ("Super+Ctrl+Page_Up", Own::MoveColumnToWorkspace(Vertical::Up)),
                ("Super+Ctrl+Page_Down", Own::MoveColumnToWorkspace(Vertical::Down)),
                ("Super+Alt+Left", Own::Snap(Direction::Left)),
                ("Super+Alt+Right", Own::Snap(Direction::Right)),
                ("Super+Alt+Up", Own::Snap(Direction::Up)),
                ("Super+Alt+Down", Own::Snap(Direction::Down)),
                ("Super+Shift+T", Own::ToggleOnTop),
                ("Super+Shift+A", Own::ToggleSticky),
                ("Super+Alt+Shift+Left", Own::MoveWorkspaceToOutput(Horizontal::Left)),
                ("Super+Alt+Shift+Right", Own::MoveWorkspaceToOutput(Horizontal::Right)),
                ("Super+grave", Own::FocusWorkspacePrevious),
                ("Super+Shift+minus", Own::MoveToScratchpad),
                ("Super+S", Own::ToggleScratchpad),
            ],
            workspaces: Vec::new(),
            snap: SnapSettings::default(),
            remember_geometry: true,
            state_file: None,
        }
    }
}

impl Seam {
    /// The chords of metator's own actions.
    pub fn chords(&self) -> Vec<(Chord, Own)> {
        self.own_bindings
            .iter()
            .map(|(chord, action)| (chord.parse().expect("built-in chord is valid"), action.clone()))
            .collect()
    }
}

/// The built-in chords of metator's own actions.
pub fn own_bindings() -> Vec<(Chord, Own)> {
    Seam::default().chords()
}

/// Everything metator takes from settings beyond layout and key bindings.
#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub rules: Vec<Rule>,
    pub focus: FocusPolicy,
    pub pointer_bindings: Vec<PointerBinding>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            rules: Vec::new(),
            focus: FocusPolicy::default(),
            pointer_bindings: default_pointer_bindings(),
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
            },
            pointer_bindings: config.pointer_bindings.iter().map(Into::into).collect(),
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
        }),
        workspace: rule.workspace.map(|n| n as usize),
        output: rule.output.clone(),
        column_width: rule.column_width,
        fullscreen: rule.fullscreen,
        maximized: rule.maximized,
        focus: rule.focus,
        opacity: rule.opacity,
        // victi-config's rules have no such keys yet (the seam): see
        // docs/architecture.md, "Settings victi-config does not have yet".
        layout: None,
        always_on_top: None,
        all_workspaces: None,
        snap: None,
    })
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
    }

    #[test]
    fn a_regular_expression_that_does_not_compile_refuses_the_configuration() {
        // victi-config checks the delimiters; compiling is metator's.
        let c = config("[[rules]]\napp_id = \"ok\"\n[[rules]]\ntitle = \"/(/\"\n");
        let e = Policy::from_config(&c).unwrap_err();
        assert!(e.starts_with("rules[1]: invalid regular expression /(/"), "{e}");
    }
}
