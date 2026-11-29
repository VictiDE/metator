//! Settings that victi-config does not have a schema for yet: window rules,
//! the focus policy and pointer bindings.
//!
//! This is the seam. [`Policy`] is what the rest of metator takes; today it
//! is read from `metator-extra.toml` in the configuration directory
//! ([`ExtraConfig`], loaded and watched through victi-config's generic
//! loader). When victi-config gains these tables in `metator.toml`, only
//! [`crate::config`] changes: it builds the [`Policy`] from
//! `MetatorConfig` instead. The TOML accepted here is the schema proposed
//! for that (see `docs/architecture.md`):
//!
//! ```toml
//! [focus]
//! follows-mouse = false          # focus the window under the pointer
//! on-activation = "smart"        # "focus" | "smart" | "urgent"
//!
//! # Replaces the default list (Super+MouseLeft moves, Super+MouseRight resizes).
//! [[pointer-bindings]]
//! chord = "Super+MouseLeft"      # modifiers + MouseLeft|MouseRight|MouseMiddle|MouseBack|MouseForward
//! action = "move-window"         # "move-window" | "resize-window"
//!
//! [[rules]]
//! app-id = "org.gnome.Calculator"  # glob (* ?), or /regex/
//! title = "*"                      # same
//! floating = true
//! size = [400, 600]
//! position = "centre"              # or [x, y] from the usable area's corner
//! workspace = 2                    # from 1, on the output
//! output = "DP-1"
//! column-width = 0.33
//! fullscreen = false
//! maximized = false
//! focus = true                     # take focus when it opens
//! opacity = 0.95
//! ```

use serde::Deserialize;
use victi_config::Modifiers;

use crate::geom::{Point, Size};
use crate::model::{Activation, FocusPolicy, PointerAction};
use crate::rules::{Pattern, Position, Rule};

/// Linux input event codes of the pointer buttons (`BTN_*`).
pub mod button {
    pub const LEFT: u32 = 0x110;
    pub const RIGHT: u32 = 0x111;
    pub const MIDDLE: u32 = 0x112;
    pub const SIDE: u32 = 0x113;
    pub const EXTRA: u32 = 0x114;
}

/// Button names accepted in a pointer chord.
const BUTTONS: &[(&str, u32)] = &[
    ("MouseLeft", button::LEFT),
    ("MouseRight", button::RIGHT),
    ("MouseMiddle", button::MIDDLE),
    ("MouseBack", button::SIDE),
    ("MouseForward", button::EXTRA),
];

/// One pointer binding: a button with exact modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PointerBinding {
    pub button: u32,
    pub modifiers: Modifiers,
    pub action: PointerAction,
}

impl PointerBinding {
    /// Parses `Super+MouseLeft` and the like.
    pub fn parse(chord: &str, action: PointerAction) -> Result<PointerBinding, String> {
        let parts: Vec<&str> = chord.split('+').map(str::trim).collect();
        let (name, mods) = parts.split_last().expect("split yields one part");
        let button = BUTTONS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, b)| *b)
            .ok_or_else(|| {
                format!("unknown button \"{name}\" in pointer chord \"{chord}\" (MouseLeft, MouseRight, MouseMiddle, MouseBack, MouseForward)")
            })?;
        let mut modifiers = Modifiers::NONE;
        for m in mods {
            let bit = match m.to_ascii_lowercase().as_str() {
                "super" => Modifiers::SUPER,
                "ctrl" => Modifiers::CTRL,
                "alt" => Modifiers::ALT,
                "shift" => Modifiers::SHIFT,
                _ => return Err(format!("unknown modifier \"{m}\" in pointer chord \"{chord}\"")),
            };
            modifiers = modifiers.union(bit);
        }
        Ok(PointerBinding {
            button,
            modifiers,
            action,
        })
    }
}

/// The default pointer bindings: Super + left drag moves, Super + right
/// drag resizes.
pub fn default_pointer_bindings() -> Vec<PointerBinding> {
    vec![
        PointerBinding {
            button: button::LEFT,
            modifiers: Modifiers::SUPER,
            action: PointerAction::Move,
        },
        PointerBinding {
            button: button::RIGHT,
            modifiers: Modifiers::SUPER,
            action: PointerAction::Resize,
        },
    ]
}

/// Everything metator takes from settings beyond `MetatorConfig`.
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

// The file ---------------------------------------------------------------------

/// `metator-extra.toml`, as written.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ExtraConfig {
    pub version: Option<u32>,
    pub focus: FocusEntry,
    /// `None`: the defaults. A list replaces them entirely.
    pub pointer_bindings: Option<Vec<PointerBindingEntry>>,
    pub rules: Vec<RuleEntry>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct FocusEntry {
    pub follows_mouse: bool,
    pub on_activation: ActivationEntry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActivationEntry {
    Focus,
    #[default]
    Smart,
    Urgent,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct PointerBindingEntry {
    pub chord: String,
    pub action: PointerActionEntry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PointerActionEntry {
    MoveWindow,
    ResizeWindow,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum PositionEntry {
    Named(String),
    At([i32; 2]),
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct RuleEntry {
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub floating: Option<bool>,
    pub size: Option<[i32; 2]>,
    pub position: Option<PositionEntry>,
    pub workspace: Option<usize>,
    pub output: Option<String>,
    pub column_width: Option<f64>,
    pub fullscreen: Option<bool>,
    pub maximized: Option<bool>,
    pub focus: Option<bool>,
    pub opacity: Option<f64>,
}

impl RuleEntry {
    fn rule(&self, index: usize) -> Result<Rule, String> {
        let at = |what: &str| format!("rules[{index}]: {what}");
        let pattern = |p: &Option<String>| p.as_deref().map(Pattern::parse).transpose().map_err(|e| at(&e));
        let size = match self.size {
            Some([w, h]) if w > 0 && h > 0 => Some(Size::new(w, h)),
            Some(_) => return Err(at("size must be two positive numbers, [width, height]")),
            None => None,
        };
        let position = match &self.position {
            Some(PositionEntry::Named(n)) if n == "centre" || n == "center" => Some(Position::Centre),
            Some(PositionEntry::Named(n)) => {
                return Err(at(&format!("position \"{n}\": expected \"centre\" or [x, y]")));
            }
            Some(PositionEntry::At([x, y])) => Some(Position::At(Point::new(*x, *y))),
            None => None,
        };
        if self.workspace == Some(0) {
            return Err(at("workspace counts from 1"));
        }
        if let Some(w) = self.column_width
            && !(0.1..=1.0).contains(&w)
        {
            return Err(at(&format!("column-width must be between 0.1 and 1, found {w}")));
        }
        if let Some(o) = self.opacity
            && !(0.0..=1.0).contains(&o)
        {
            return Err(at(&format!("opacity must be between 0 and 1, found {o}")));
        }
        Ok(Rule {
            app_id: pattern(&self.app_id)?,
            title: pattern(&self.title)?,
            floating: self.floating,
            size,
            position,
            workspace: self.workspace,
            output: self.output.clone(),
            column_width: self.column_width,
            fullscreen: self.fullscreen,
            maximized: self.maximized,
            focus: self.focus,
            opacity: self.opacity,
        })
    }
}

impl ExtraConfig {
    /// The policy the file describes.
    pub fn policy(&self) -> Result<Policy, String> {
        let rules = self
            .rules
            .iter()
            .enumerate()
            .map(|(i, r)| r.rule(i))
            .collect::<Result<Vec<_>, _>>()?;
        let pointer_bindings = match &self.pointer_bindings {
            None => default_pointer_bindings(),
            Some(list) => list
                .iter()
                .map(|b| {
                    let action = match b.action {
                        PointerActionEntry::MoveWindow => PointerAction::Move,
                        PointerActionEntry::ResizeWindow => PointerAction::Resize,
                    };
                    PointerBinding::parse(&b.chord, action)
                })
                .collect::<Result<Vec<_>, _>>()?,
        };
        let focus = FocusPolicy {
            follows_mouse: self.focus.follows_mouse,
            on_activation: match self.focus.on_activation {
                ActivationEntry::Focus => Activation::Focus,
                ActivationEntry::Smart => Activation::Smart,
                ActivationEntry::Urgent => Activation::Urgent,
            },
        };
        Ok(Policy {
            rules,
            focus,
            pointer_bindings,
        })
    }
}

impl victi_config::ConfigFile for ExtraConfig {
    const FILE_NAME: &'static str = "metator-extra.toml";
    const DEFAULTS_TOML: &'static str =
        "# metator settings that metator.toml cannot hold yet; see metator's docs/architecture.md.\n";

    fn validate(&self, _source: &str) -> Result<(), (String, usize)> {
        if let Some(v) = self.version
            && v != victi_config::CURRENT_VERSION
        {
            return Err((format!("expected version = {}", victi_config::CURRENT_VERSION), 0));
        }
        self.policy().map(|_| ()).map_err(|e| (e, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_chords_parse() {
        let b = PointerBinding::parse("Super+Shift+MouseLeft", PointerAction::Move).unwrap();
        assert_eq!(b.button, button::LEFT);
        assert_eq!(b.modifiers, Modifiers::SUPER.union(Modifiers::SHIFT));
        assert_eq!(
            PointerBinding::parse("mouseright", PointerAction::Resize)
                .unwrap()
                .modifiers,
            Modifiers::NONE
        );
        assert!(PointerBinding::parse("Super+Left", PointerAction::Move).is_err());
        assert!(PointerBinding::parse("Hyper+MouseLeft", PointerAction::Move).is_err());
    }

    #[test]
    fn the_default_policy_is_the_default_file() {
        assert_eq!(ExtraConfig::default().policy().unwrap(), Policy::default());
    }

    #[test]
    fn rule_values_are_checked() {
        let rule = |r: RuleEntry| {
            ExtraConfig {
                rules: vec![r],
                ..ExtraConfig::default()
            }
            .policy()
        };
        assert!(
            rule(RuleEntry {
                workspace: Some(0),
                ..RuleEntry::default()
            })
            .is_err()
        );
        assert!(
            rule(RuleEntry {
                size: Some([0, 10]),
                ..RuleEntry::default()
            })
            .is_err()
        );
        assert!(
            rule(RuleEntry {
                opacity: Some(1.5),
                ..RuleEntry::default()
            })
            .is_err()
        );
        assert!(
            rule(RuleEntry {
                column_width: Some(0.05),
                ..RuleEntry::default()
            })
            .is_err()
        );
        assert!(
            rule(RuleEntry {
                position: Some(PositionEntry::Named("left".into())),
                ..RuleEntry::default()
            })
            .is_err()
        );
        let ok = rule(RuleEntry {
            position: Some(PositionEntry::Named("center".into())),
            ..RuleEntry::default()
        })
        .unwrap();
        assert_eq!(ok.rules[0].position, Some(Position::Centre));
    }
}
