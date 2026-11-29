//! The settings frames, the switcher and the overview take, and the theme.
//!
//! victi-config has no schema for these yet, so they live behind the same
//! kind of seam the rules had before victi-config took them: a file of
//! metator's own, `metator-extra.toml` in the configuration directory, read
//! and watched through victi-config's generic loader ([`ChromeConfig`]
//! implements `ConfigFile`). When victi-config takes these tables into
//! `metator.toml`, only this file changes. The schema, as proposed:
//!
//! ```toml
//! [frames]
//! enabled = true                       # server-side frames at all
//! tiled = "border"                     # tiled windows: "border" | "title" | "none"
//! title-height = 32                    # logical pixels; grows with the font size
//! buttons = ":minimize,maximize,close" # LEFT:RIGHT, each a list of close, maximize, minimize
//!
//! # Every matching rule applies, in order; later ones override.
//! [[frames.rules]]
//! app-id = "org.gnome.*"               # glob, or /regex/, as in [[rules]]
//! title = "*"
//! frame = false                        # true: a frame even if the window prefers its own
//!                                      # (never for one that can only draw its own)
//!
//! # Replaces the defaults (Alt+Tab, Alt+Shift+Tab, Super+Tab).
//! [[key-bindings]]
//! chord = "Alt+Tab"
//! action = "switcher-next"             # "switcher-next" | "switcher-previous" | "toggle-overview"
//! ```
//!
//! The theme (scheme, accent, font, font size, reduced motion, high
//! contrast) is victi-config's shared `victi.toml` (`[appearance]`), as the
//! shell's scenes get it; [`theme_facts`] gives it to a scene under the names
//! `lib/theme.scn` declares.

use serde::Deserialize;
use victi_config::{Appearance, Chord, Scheme};

use super::geometry::{ButtonLayout, TiledLook};
use crate::model::WindowInfo;
use crate::rules::Pattern;

/// What metator's own surfaces do, as the settings say.
#[derive(Debug, Clone, PartialEq)]
pub struct ChromeSettings {
    pub enabled: bool,
    pub tiled: TiledLook,
    pub title_height: i32,
    pub buttons: ButtonLayout,
    pub rules: Vec<FrameRule>,
    pub bindings: Vec<ChromeBinding>,
}

/// A rule that decides whether a window gets a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameRule {
    pub app_id: Option<Pattern>,
    pub title: Option<Pattern>,
    pub frame: Option<bool>,
}

/// One of metator's own actions, bindable in `[[key-bindings]]` and named
/// on the IPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChromeAction {
    SwitcherNext,
    SwitcherPrevious,
    ToggleOverview,
}

impl ChromeAction {
    pub const ALL: [(&'static str, ChromeAction); 3] = [
        ("switcher-next", ChromeAction::SwitcherNext),
        ("switcher-previous", ChromeAction::SwitcherPrevious),
        ("toggle-overview", ChromeAction::ToggleOverview),
    ];

    pub fn parse(name: &str) -> Option<ChromeAction> {
        Self::ALL.iter().find(|(n, _)| *n == name).map(|(_, a)| *a)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChromeBinding {
    pub chord: Chord,
    pub action: ChromeAction,
}

/// The default bindings: Alt+Tab, Alt+Shift+Tab, Super+Tab.
pub fn default_bindings() -> Vec<ChromeBinding> {
    [
        ("Alt+Tab", ChromeAction::SwitcherNext),
        ("Alt+Shift+Tab", ChromeAction::SwitcherPrevious),
        ("Super+Tab", ChromeAction::ToggleOverview),
    ]
    .into_iter()
    .map(|(chord, action)| ChromeBinding {
        chord: chord.parse().expect("default chords parse"),
        action,
    })
    .collect()
}

impl Default for ChromeSettings {
    fn default() -> ChromeSettings {
        ChromeSettings {
            enabled: true,
            tiled: TiledLook::Border,
            title_height: super::geometry::TITLE_HEIGHT,
            buttons: ButtonLayout::default(),
            rules: Vec::new(),
            bindings: default_bindings(),
        }
    }
}

impl ChromeSettings {
    /// Whether a window gets a frame: the rules first, then what it says it
    /// supports and prefers. A window that can only draw its own decorations
    /// never gets one.
    pub fn wants_frame(&self, info: &WindowInfo, hint: Option<Hint>) -> bool {
        if !self.enabled {
            return false;
        }
        let hint = hint.unwrap_or(Hint::OnlyClient);
        if hint == Hint::OnlyClient {
            return false;
        }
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
        forced.unwrap_or(matches!(hint, Hint::PrefersServer | Hint::NoPreference))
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

// The file ---------------------------------------------------------------------

/// `metator-extra.toml`, as written.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ChromeConfig {
    pub version: Option<u32>,
    pub frames: FramesEntry,
    /// `None`: the defaults. A list replaces them.
    pub key_bindings: Option<Vec<BindingEntry>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct FramesEntry {
    pub enabled: bool,
    pub tiled: TiledEntry,
    pub title_height: i32,
    pub buttons: String,
    pub rules: Vec<FrameRuleEntry>,
}

impl Default for FramesEntry {
    fn default() -> FramesEntry {
        FramesEntry {
            enabled: true,
            tiled: TiledEntry::Border,
            title_height: super::geometry::TITLE_HEIGHT,
            buttons: ":minimize,maximize,close".into(),
            rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TiledEntry {
    #[default]
    Border,
    Title,
    None,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct FrameRuleEntry {
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub frame: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct BindingEntry {
    pub chord: Chord,
    pub action: String,
}

impl ChromeConfig {
    /// The settings the file describes.
    pub fn settings(&self) -> Result<ChromeSettings, String> {
        let f = &self.frames;
        if !(16..=96).contains(&f.title_height) {
            return Err(format!("frames.title-height must be between 16 and 96, found {}", f.title_height));
        }
        let buttons = ButtonLayout::parse(&f.buttons).map_err(|e| format!("frames.buttons: {e}"))?;
        let rules = f
            .rules
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let pattern = |p: &Option<String>| {
                    p.as_deref()
                        .map(Pattern::parse)
                        .transpose()
                        .map_err(|e| format!("frames.rules[{i}]: {e}"))
                };
                Ok(FrameRule {
                    app_id: pattern(&r.app_id)?,
                    title: pattern(&r.title)?,
                    frame: r.frame,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let bindings = match &self.key_bindings {
            None => default_bindings(),
            Some(list) => list
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let action = ChromeAction::parse(&b.action).ok_or_else(|| {
                        format!(
                            "key-bindings[{i}]: unknown action \"{}\" (switcher-next, switcher-previous, toggle-overview)",
                            b.action
                        )
                    })?;
                    Ok(ChromeBinding {
                        chord: b.chord.clone(),
                        action,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?,
        };
        Ok(ChromeSettings {
            enabled: f.enabled,
            tiled: match f.tiled {
                TiledEntry::Border => TiledLook::Border,
                TiledEntry::Title => TiledLook::Title,
                TiledEntry::None => TiledLook::None,
            },
            title_height: f.title_height,
            buttons,
            rules,
            bindings,
        })
    }
}

impl victi_config::ConfigFile for ChromeConfig {
    const FILE_NAME: &'static str = "metator-extra.toml";
    const DEFAULTS_TOML: &'static str =
        "# metator settings metator.toml cannot hold yet (frames, switcher, overview); see metator's docs/architecture.md.\n";

    fn validate(&self, _source: &str) -> Result<(), (String, usize)> {
        if let Some(v) = self.version
            && v != victi_config::CURRENT_VERSION
        {
            return Err((format!("expected version = {}", victi_config::CURRENT_VERSION), 0));
        }
        self.settings().map(|_| ()).map_err(|e| (e, 0))
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Result<ChromeSettings, String> {
        let c: ChromeConfig = toml_from(source)?;
        c.settings()
    }

    fn toml_from(source: &str) -> Result<ChromeConfig, String> {
        victi_config::load_str(std::path::Path::new("metator-extra.toml"), source).map_err(|e| e.to_string())
    }

    #[test]
    fn the_default_file_is_the_default_settings() {
        assert_eq!(ChromeConfig::default().settings().unwrap(), ChromeSettings::default());
        assert_eq!(parse("").unwrap(), ChromeSettings::default());
    }

    #[test]
    fn every_setting_is_read() {
        let s = parse(
            "[frames]\nenabled = false\ntiled = \"title\"\ntitle-height = 40\nbuttons = \"close:maximize\"\n\
             [[frames.rules]]\napp-id = \"term*\"\nframe = false\n\
             [[key-bindings]]\nchord = \"Super+O\"\naction = \"toggle-overview\"\n",
        )
        .unwrap();
        assert!(!s.enabled);
        assert_eq!(s.tiled, TiledLook::Title);
        assert_eq!(s.title_height, 40);
        assert_eq!(s.buttons.left, [super::super::geometry::Button::Close]);
        assert_eq!(s.rules.len(), 1);
        assert_eq!(s.bindings.len(), 1);
        assert_eq!(s.bindings[0].action, ChromeAction::ToggleOverview);
    }

    #[test]
    fn bad_values_are_refused() {
        assert!(parse("[frames]\ntitle-height = 4\n").is_err());
        assert!(parse("[frames]\nbuttons = \"close,shade\"\n").is_err());
        assert!(parse("[frames]\nbuttons = \"close:close\"\n").is_err());
        assert!(parse("[[key-bindings]]\nchord = \"Alt+Tab\"\naction = \"fly\"\n").is_err());
        assert!(parse("[frames]\nborder = 3\n").is_err());
    }

    #[test]
    fn rules_and_hints_decide_the_frame() {
        let s = parse("[[frames.rules]]\napp-id = \"term*\"\nframe = false\n[[frames.rules]]\napp-id = \"gnome*\"\nframe = true\n")
            .unwrap();
        let info = |app: &str| WindowInfo {
            app_id: Some(app.into()),
            ..WindowInfo::default()
        };
        assert!(s.wants_frame(&info("x"), Some(Hint::PrefersServer)));
        assert!(s.wants_frame(&info("x"), Some(Hint::NoPreference)));
        assert!(!s.wants_frame(&info("x"), Some(Hint::PrefersClient)));
        assert!(!s.wants_frame(&info("x"), None), "windows that say nothing draw their own");
        assert!(!s.wants_frame(&info("terminal"), Some(Hint::PrefersServer)));
        assert!(s.wants_frame(&info("gnome-calc"), Some(Hint::PrefersClient)));
        assert!(!s.wants_frame(&info("gnome-calc"), Some(Hint::OnlyClient)), "never for client-only windows");
    }

    #[test]
    fn theme_facts_are_the_shells() {
        let facts = theme_facts(&Appearance::default());
        assert_eq!(facts[0], ("scheme", "dark".to_owned(), false));
        assert_eq!(facts[1].1, "0.3569");
        assert_eq!(facts.last().unwrap(), &("font", "Inter".to_owned(), true));
    }
}
