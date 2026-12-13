//! The settings frames take, and the theme.
//!
//! `[frames]` and `[[frames.rules]]` of `metator.toml` are victi-config's
//! ([`victi_config::FramesConfig`]; schema and validation are documented
//! there); [`ChromeSettings::from_config`] takes them as the chrome uses
//! them, compiling the regular expressions of the rules (which victi-config
//! leaves to metator). The switcher's and the overview's actions
//! (`switcher-next`, `switcher-previous`, `toggle-overview`) are key bindings
//! of `metator.toml` like the others.
//!
//! The theme (scheme, accent, font, font size, reduced motion, high
//! contrast) is victi-config's shared `victi.toml` (`[appearance]`), as the
//! shell's scenes get it; [`theme_facts`] gives it to a scene under the names
//! `lib/theme.scn` declares.

use victi_config::{Appearance, FrameButton, FramesConfig, FreeFrame, Scheme, TiledFrame};

use super::geometry::{Button, ButtonLayout, FreeLook, TiledLook};
use crate::model::WindowInfo;
use crate::rules::Pattern;

/// What metator's own surfaces do, as the settings say.
#[derive(Debug, Clone, PartialEq)]
pub struct ChromeSettings {
    pub enabled: bool,
    pub tiled: TiledLook,
    /// What a free window's frame shows.
    pub free: FreeLook,
    pub title_height: i32,
    pub buttons: ButtonLayout,
    pub rules: Vec<FrameRule>,
}

/// A rule that decides whether a window gets a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameRule {
    pub app_id: Option<Pattern>,
    pub title: Option<Pattern>,
    pub frame: Option<bool>,
}

/// One of the actions of what metator draws (victi-config's
/// `switcher-next`, `switcher-previous`, `toggle-overview`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChromeAction {
    SwitcherNext,
    SwitcherPrevious,
    ToggleOverview,
    WindowMenu,
}

impl ChromeAction {
    /// The action of a configured one, if it is one of these.
    pub fn of(action: &victi_config::Action) -> Option<ChromeAction> {
        match action {
            victi_config::Action::SwitcherNext => Some(ChromeAction::SwitcherNext),
            victi_config::Action::SwitcherPrevious => Some(ChromeAction::SwitcherPrevious),
            victi_config::Action::ToggleOverview => Some(ChromeAction::ToggleOverview),
            victi_config::Action::WindowMenu => Some(ChromeAction::WindowMenu),
            _ => None,
        }
    }
}

impl Default for ChromeSettings {
    fn default() -> ChromeSettings {
        ChromeSettings {
            enabled: true,
            tiled: TiledLook::Border,
            free: super::geometry::FREE_DEFAULT,
            title_height: super::geometry::TITLE_HEIGHT,
            buttons: ButtonLayout::default(),
            rules: Vec::new(),
        }
    }
}

impl ChromeSettings {
    /// The settings `[frames]` of `metator.toml` describes. Fails when a
    /// regular expression of a rule does not compile.
    pub fn from_config(frames: &FramesConfig) -> Result<ChromeSettings, String> {
        let button = |b: &FrameButton| match b {
            FrameButton::Close => Button::Close,
            FrameButton::Maximize => Button::Maximize,
            FrameButton::Minimize => Button::Minimize,
        };
        let rules = frames
            .rules
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let pattern = |p: &Option<victi_config::Pattern>| {
                    p.as_ref()
                        .map(Pattern::from_config)
                        .transpose()
                        .map_err(|e| format!("frames.rules[{i}]: {e}"))
                };
                Ok(FrameRule {
                    app_id: pattern(&r.app_id)?,
                    title: pattern(&r.title)?,
                    frame: Some(r.frame),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(ChromeSettings {
            enabled: frames.enabled,
            tiled: match frames.tiled {
                TiledFrame::Border => TiledLook::Border,
                TiledFrame::Title => TiledLook::Title,
                TiledFrame::None => TiledLook::None,
            },
            free: match frames.free {
                FreeFrame::Title => TiledLook::Title,
                FreeFrame::Border => TiledLook::Border,
                FreeFrame::None => TiledLook::None,
            },
            title_height: frames.title_height as i32,
            buttons: ButtonLayout {
                left: frames.buttons.left.iter().map(button).collect(),
                right: frames.buttons.right.iter().map(button).collect(),
            },
            rules,
        })
    }

    /// Whether a window gets a frame: the rules first, then what it says it
    /// supports and prefers. A window that can only draw its own decorations
    /// never gets one.
    pub fn wants_frame(&self, info: &WindowInfo, hint: Option<Hint>) -> bool {
        if !self.enabled || info.placed.is_some() {
            return false;
        }
        let hint = hint.unwrap_or(Hint::OnlyClient);
        if hint == Hint::OnlyClient {
            return false;
        }
        self.forced(info)
            .unwrap_or(matches!(hint, Hint::PrefersServer | Hint::NoPreference))
    }

    /// What the last matching rule says about a frame, if one does.
    pub fn forced(&self, info: &WindowInfo) -> Option<bool> {
        let mut forced = None;
        for rule in &self.rules {
            let app = rule
                .app_id
                .as_ref()
                .is_none_or(|p| info.app_id.as_deref().is_some_and(|a| p.matches(a)));
            let title = rule
                .title
                .as_ref()
                .is_none_or(|p| info.title.as_deref().is_some_and(|t| p.matches(t)));
            if app && title && rule.frame.is_some() {
                forced = rule.frame;
            }
        }
        forced
    }

    /// Whether a tiled window that draws its own decorations gets the
    /// tiled border round them all the same, as its focus ring: with
    /// `tiled = "border"` or `"title"` (it has a title bar of its own), not
    /// with `"none"`, nor when a rule says `frame = false`.
    pub fn wants_ring(&self, info: &WindowInfo) -> bool {
        self.enabled && info.placed.is_none() && self.tiled != TiledLook::None && self.forced(info) != Some(false)
    }
}

/// What a window says about decorations (`limen_window_v1.decoration_hint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hint {
    OnlyClient,
    PrefersClient,
    PrefersServer,
    NoPreference,
}

// The theme ----------------------------------------------------------------------

/// The theme facts of `lib/theme.scn`, as (name, value, is_text): the same
/// values victi-shell's supervisor pushes into the shell's scenes.
pub fn theme_facts(a: &Appearance) -> Vec<(&'static str, String, bool)> {
    let channel = |v: u8| format!("{:.4}", f64::from(v) / 255.0);
    let font: String = a.font.chars().filter(|c| !c.is_control()).collect();
    vec![
        (
            "scheme",
            match a.scheme {
                Scheme::Dark => "dark",
                Scheme::Light => "light",
            }
            .to_owned(),
            false,
        ),
        ("accent_r", channel(a.accent.r), false),
        ("accent_g", channel(a.accent.g), false),
        ("accent_b", channel(a.accent.b), false),
        ("font_size", format!("{}", a.font_size), false),
        ("reduced_motion", a.reduced_motion.to_string(), false),
        ("high_contrast", a.high_contrast.to_string(), false),
        ("font", font, true),
    ]
}

/// The palette facts of `lib/theme.scn`, as (name, value, is_text): for
/// each colour (`victi_config::Palette::NAMES`) `palette_NAME_set` and its
/// channels `palette_NAME_r`, `_g`, `_b` from 0 to 1 (0 while not set: the
/// scene keeps the scheme's colour).
pub fn palette_facts(p: &victi_config::Palette) -> Vec<(&'static str, String, bool)> {
    let channel = |v: u8| format!("{:.4}", f64::from(v) / 255.0);
    let mut out = Vec::new();
    for (i, name) in victi_config::Palette::NAMES.iter().enumerate() {
        let color = p.get(name);
        let [set, r, g, b] = PALETTE_FACTS[i];
        let (rv, gv, bv) = color.map_or((0, 0, 0), |c| (c.r, c.g, c.b));
        out.push((set, color.is_some().to_string(), false));
        out.push((r, channel(rv), false));
        out.push((g, channel(gv), false));
        out.push((b, channel(bv), false));
    }
    out
}

/// The facts' names, in the order of `Palette::NAMES`.
const PALETTE_FACTS: [[&str; 4]; 7] = [
    [
        "palette_surface_set",
        "palette_surface_r",
        "palette_surface_g",
        "palette_surface_b",
    ],
    ["palette_text_set", "palette_text_r", "palette_text_g", "palette_text_b"],
    [
        "palette_border_active_set",
        "palette_border_active_r",
        "palette_border_active_g",
        "palette_border_active_b",
    ],
    [
        "palette_border_inactive_set",
        "palette_border_inactive_r",
        "palette_border_inactive_g",
        "palette_border_inactive_b",
    ],
    [
        "palette_accent_set",
        "palette_accent_r",
        "palette_accent_g",
        "palette_accent_b",
    ],
    [
        "palette_accent2_set",
        "palette_accent2_r",
        "palette_accent2_g",
        "palette_accent2_b",
    ],
    [
        "palette_urgent_set",
        "palette_urgent_r",
        "palette_urgent_g",
        "palette_urgent_b",
    ],
];

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Result<ChromeSettings, String> {
        let c: victi_config::MetatorConfig =
            victi_config::load_str(std::path::Path::new("metator.toml"), source).map_err(|e| e.to_string())?;
        ChromeSettings::from_config(&c.frames)
    }

    #[test]
    fn the_default_file_is_the_default_settings() {
        assert_eq!(parse("").unwrap(), ChromeSettings::default());
    }

    #[test]
    fn every_setting_is_read() {
        let s = parse(
            "[frames]\nenabled = false\ntiled = \"title\"\nfree = \"none\"\ntitle_height = 40\nbuttons = \"close:maximize\"\n\
             [[frames.rules]]\napp_id = \"term*\"\nframe = false\n",
        )
        .unwrap();
        assert!(!s.enabled);
        assert_eq!(s.tiled, TiledLook::Title);
        assert_eq!(s.free, TiledLook::None);
        assert_eq!(s.title_height, 40);
        assert_eq!(s.buttons.left, [Button::Close]);
        assert_eq!(s.buttons.right, [Button::Maximize]);
        assert_eq!(s.rules.len(), 1);
    }

    #[test]
    fn bad_values_are_refused() {
        assert!(parse("[frames]\ntitle_height = 4\n").is_err());
        assert!(parse("[frames]\nbuttons = \"close,shade\"\n").is_err());
        assert!(parse("[frames]\nbuttons = \"close:close\"\n").is_err());
        assert!(parse("[frames]\nborder = 3\n").is_err());
        assert!(parse("[[frames.rules]]\napp_id = \"/(/\"\nframe = false\n").is_err());
    }

    #[test]
    fn rules_and_hints_decide_the_frame() {
        let s = parse("[[frames.rules]]\napp_id = \"term*\"\nframe = false\n[[frames.rules]]\napp_id = \"gnome*\"\nframe = true\n")
            .unwrap();
        let info = |app: &str| WindowInfo {
            app_id: Some(app.into()),
            ..WindowInfo::default()
        };
        assert!(s.wants_frame(&info("x"), Some(Hint::PrefersServer)));
        assert!(s.wants_frame(&info("x"), Some(Hint::NoPreference)));
        assert!(!s.wants_frame(&info("x"), Some(Hint::PrefersClient)));
        assert!(
            !s.wants_frame(&info("x"), None),
            "windows that say nothing draw their own"
        );
        assert!(!s.wants_frame(&info("terminal"), Some(Hint::PrefersServer)));
        assert!(s.wants_frame(&info("gnome-calc"), Some(Hint::PrefersClient)));
        assert!(
            !s.wants_frame(&info("gnome-calc"), Some(Hint::OnlyClient)),
            "never for client-only windows"
        );
    }

    #[test]
    fn palette_facts_say_what_is_set() {
        let mut p = victi_config::Palette::default();
        p.set("border_active", Some(victi_config::Color::rgb(255, 0, 51)));
        let facts = palette_facts(&p);
        assert_eq!(facts.len(), 28);
        let get = |n: &str| facts.iter().find(|f| f.0 == n).unwrap().1.clone();
        assert_eq!(get("palette_border_active_set"), "true");
        assert_eq!(get("palette_border_active_r"), "1.0000");
        assert_eq!(get("palette_border_active_b"), "0.2000");
        assert_eq!(get("palette_surface_set"), "false");
    }

    #[test]
    fn theme_facts_are_the_shells() {
        let facts = theme_facts(&Appearance::default());
        assert_eq!(facts[0], ("scheme", "dark".to_owned(), false));
        assert_eq!(facts[1].1, "0.3569");
        assert_eq!(facts.last().unwrap(), &("font", "Inter".to_owned(), true));
    }
}
