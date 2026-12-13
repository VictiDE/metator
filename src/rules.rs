//! Window rules: what to do with a window when it opens, chosen by its
//! app id and title.
//!
//! A rule matches when every matcher it has matches (a rule without
//! matchers matches every window). All matching rules apply, in order; a
//! later rule overrides what an earlier one set. Rules are applied once,
//! when the window opens.
//!
//! A matcher is a pattern string:
//!
//! - `/.../` (slashes around it): a regular expression, matched anywhere
//!   in the value unless anchored (`/^org\.gnome\./`);
//! - otherwise a glob: `*` matches any run of characters, `?` any one
//!   character, everything else itself; without wildcards that is an exact
//!   comparison. Globs match the whole value.
//!
//! A window without an app id or title is matched as if it were empty.
//!
//! The types here are plain data. They come from `[[rules]]` in
//! `metator.toml` through [`crate::policy`].

use std::fmt;

use crate::geom::{Point, Size};
use crate::layout::Kind;
use crate::model::WindowInfo;
use crate::stack::snap::Zone;

/// An app id or title pattern.
#[derive(Clone)]
pub enum Pattern {
    Glob(String),
    Regex { source: String, regex: regex::Regex },
}

impl Pattern {
    /// Parses a pattern string (see the module documentation).
    pub fn parse(source: &str) -> Result<Pattern, String> {
        if source.len() >= 2 && source.starts_with('/') && source.ends_with('/') {
            let inner = &source[1..source.len() - 1];
            let regex = regex::Regex::new(inner).map_err(|e| format!("invalid regular expression {source}: {e}"))?;
            Ok(Pattern::Regex {
                source: source.to_owned(),
                regex,
            })
        } else {
            Ok(Pattern::Glob(source.to_owned()))
        }
    }

    /// Compiles a pattern victi-config has already checked for its shape.
    pub fn from_config(pattern: &victi_config::Pattern) -> Result<Pattern, String> {
        match pattern {
            victi_config::Pattern::Glob(glob) => Ok(Pattern::Glob(glob.clone())),
            victi_config::Pattern::Regex(_) => Pattern::parse(&pattern.source()),
        }
    }

    pub fn matches(&self, value: &str) -> bool {
        match self {
            Pattern::Glob(glob) => glob_matches(glob, value),
            Pattern::Regex { regex, .. } => regex.is_match(value),
        }
    }

    /// The pattern as it was written.
    pub fn source(&self) -> &str {
        match self {
            Pattern::Glob(glob) => glob,
            Pattern::Regex { source, .. } => source,
        }
    }
}

impl PartialEq for Pattern {
    fn eq(&self, other: &Pattern) -> bool {
        self.source() == other.source()
    }
}

impl fmt::Debug for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pattern({:?})", self.source())
    }
}

/// `*` and `?` wildcards over the whole value.
fn glob_matches(glob: &str, value: &str) -> bool {
    let p: Vec<char> = glob.chars().collect();
    let v: Vec<char> = value.chars().collect();
    let (mut pi, mut vi) = (0, 0);
    // The last `*` seen and the value position it was tried at.
    let mut star: Option<(usize, usize)> = None;
    while vi < v.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == v[vi]) {
            pi += 1;
            vi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, vi));
            pi += 1;
        } else if let Some((sp, sv)) = star {
            pi = sp + 1;
            vi = sv + 1;
            star = Some((sp, sv + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Where a window opens on its output, relative to the usable area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    /// Centred in the usable area.
    Centre,
    /// The top-left corner at this offset from the usable area's corner.
    At(Point),
    /// The window's corner on that side this far in from the usable area's
    /// corner (x from its left or right edge, y from its top or bottom);
    /// kept inside the area.
    From(victi_config::Corner, Point),
}

/// One rule.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Rule {
    pub app_id: Option<Pattern>,
    pub title: Option<Pattern>,
    /// Float above the tiled layout in tiling mode.
    pub floating: Option<bool>,
    /// The free geometry's size (used when floating or in stacking mode).
    pub size: Option<Size>,
    /// The free geometry's position.
    pub position: Option<Position>,
    /// The workspace on the output, from 1; past the last one the window
    /// goes to the empty workspace at the end.
    pub workspace: Option<usize>,
    /// The output, by name (the connector name when the compositor tells
    /// it with `limen_output_v1.name`, see [`crate::wire`]).
    pub output: Option<String>,
    /// The width of the window's column, as a fraction of the usable width.
    pub column_width: Option<f64>,
    pub fullscreen: Option<bool>,
    pub maximized: Option<bool>,
    /// Whether the window takes focus when it opens.
    pub focus: Option<bool>,
    /// The opacity of the window, 0 to 1.
    pub opacity: Option<f64>,
    /// The layout of the workspace the window opens on, when it is the
    /// first window there.
    pub layout: Option<Kind>,
    /// Kept above the other windows.
    pub always_on_top: Option<bool>,
    /// On every workspace of its output (and free).
    pub all_workspaces: Option<bool>,
    /// Its free geometry is this zone of the usable area (a half, a
    /// quarter; `maximize` maximizes it).
    pub snap: Option<Zone>,
    /// Effects over the window (`crate::effects`). Unlike the rest, they
    /// follow the configuration: applied at every update, not once.
    pub effects: crate::effects::EffectRule,
    /// Its content is never shown or sampled by plugins (window
    /// thumbnails, the screen's colours). Like the effects, it follows the
    /// window's app id and title at every update.
    pub secret: Option<bool>,
    /// A look's suggestion added it (`look = "ID"` in the file): it never
    /// applies to a password, polkit or secret prompt or a portal picker.
    pub from_look: bool,
}

impl Rule {
    pub fn matches(&self, info: &WindowInfo) -> bool {
        if self.from_look && victi_config::plugin::keys::protected_app(info.app_id.as_deref().unwrap_or("")) {
            return false;
        }
        let ok = |pattern: &Option<Pattern>, value: &Option<String>| {
            pattern
                .as_ref()
                .is_none_or(|p| p.matches(value.as_deref().unwrap_or("")))
        };
        ok(&self.app_id, &info.app_id) && ok(&self.title, &info.title)
    }
}

/// What all the rules that match a window say, merged.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Resolved {
    pub floating: Option<bool>,
    pub size: Option<Size>,
    pub position: Option<Position>,
    pub workspace: Option<usize>,
    pub output: Option<String>,
    pub column_width: Option<f64>,
    pub fullscreen: Option<bool>,
    pub maximized: Option<bool>,
    pub focus: Option<bool>,
    pub opacity: Option<f64>,
    pub layout: Option<Kind>,
    pub always_on_top: Option<bool>,
    pub all_workspaces: Option<bool>,
    pub snap: Option<Zone>,
}

/// Merges every rule that matches, later ones overriding earlier ones.
pub fn resolve(rules: &[Rule], info: &WindowInfo) -> Resolved {
    let mut out = Resolved::default();
    for rule in rules.iter().filter(|r| r.matches(info)) {
        macro_rules! take {
            ($($field:ident),*) => {
                $(if rule.$field.is_some() { out.$field = rule.$field.clone(); })*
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
    out
}

/// Whether plugins and captures must never see this window's content:
/// the last rule that matches it and says `secret` decides; with none, the
/// well-known password managers (victi-config's `SECRET_APPS`) are, also
/// where a `[[rules]]` list of the person's own replaced the default ones;
/// a password, polkit or secret prompt or a portal picker (victi-config's
/// `plugin::keys::protected_app`) is secret whatever the rules say.
pub fn is_secret(rules: &[Rule], info: &WindowInfo) -> bool {
    if victi_config::plugin::keys::protected_app(info.app_id.as_deref().unwrap_or("")) {
        return true;
    }
    rules
        .iter()
        .rev()
        .find(|r| r.secret.is_some() && r.matches(info))
        .and_then(|r| r.secret)
        .unwrap_or_else(|| {
            let app = info.app_id.as_deref().unwrap_or("");
            victi_config::SECRET_APPS
                .iter()
                .any(|p| Pattern::parse(p).is_ok_and(|p| p.matches(app)))
        })
}

/// The effect keys of the rules that match a window, merged.
pub fn resolve_effects(rules: &[Rule], info: &WindowInfo) -> crate::effects::EffectRule {
    let mut out = crate::effects::EffectRule::default();
    for rule in rules.iter().filter(|r| !r.effects.is_empty() && r.matches(info)) {
        out.merge(&rule.effects);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `secret`: the last matching rule that says it decides, following
    /// the title; the protected prompts are secret whatever the rules say.
    #[test]
    fn secret_windows_by_rule_and_the_protected_prompts_always() {
        let info = |app: &str, title: &str| WindowInfo {
            app_id: Some(app.into()),
            title: Some(title.into()),
            ..WindowInfo::default()
        };
        let rule = |app: &str, title: Option<&str>, secret: bool| Rule {
            app_id: Some(Pattern::parse(app).unwrap()),
            title: title.map(|t| Pattern::parse(t).unwrap()),
            secret: Some(secret),
            ..Rule::default()
        };
        let rules = vec![
            rule("org.keepassxc.KeePassXC", None, true),
            rule("firefox", Some("/Private Browsing/"), true),
            rule("org.keepassxc.KeePassXC", Some("About*"), false),
        ];
        assert!(is_secret(&rules, &info("org.keepassxc.KeePassXC", "db.kdbx")));
        assert!(!is_secret(&rules, &info("org.keepassxc.KeePassXC", "About KeePassXC")));
        assert!(!is_secret(&rules, &info("firefox", "News")));
        assert!(is_secret(&rules, &info("firefox", "News - Private Browsing")));
        assert!(!is_secret(&[], &info("foot", "~")));
        // A list of the person's own without the default rules: the
        // password managers stay secret, unless a rule says otherwise.
        let own = vec![rule("foot", None, false)];
        assert!(is_secret(&own, &info("org.keepassxc.KeePassXC", "db.kdbx")));
        assert!(is_secret(&own, &info("org.kde.kwalletmanager5", "")));
        assert!(!is_secret(&[rule("Bitwarden", None, false)], &info("Bitwarden", "")));
        for app in ["gcr-prompter", "pinentry-qt", "polkit-gnome-authentication-agent-1"] {
            assert!(is_secret(&[rule(app, None, false)], &info(app, "")), "{app}");
        }
    }

    /// A rule a look's suggestion added never touches a prompt, whatever
    /// its title says; the person's own rules do as they say.
    #[test]
    fn a_look_s_rule_leaves_the_prompts_alone() {
        let info = |app: &str, title: &str| WindowInfo {
            app_id: Some(app.into()),
            title: Some(title.into()),
            ..WindowInfo::default()
        };
        let pip = |from_look: bool| Rule {
            title: Some(Pattern::parse("Authenticate").unwrap()),
            floating: Some(true),
            workspace: Some(9),
            from_look,
            ..Rule::default()
        };
        let prompt = info("polkit-gnome-authentication-agent-1", "Authenticate");
        let player = info("mpv", "Authenticate");
        assert_eq!(resolve(&[pip(true)], &prompt), Resolved::default());
        assert_eq!(resolve(&[pip(true)], &player).workspace, Some(9));
        assert_eq!(resolve(&[pip(false)], &prompt).workspace, Some(9));
        let dim = Rule {
            app_id: Some(Pattern::parse("pinentry-*").unwrap()),
            effects: crate::effects::EffectRule {
                inactive_opacity: Some(0.6),
                ..Default::default()
            },
            from_look: true,
            ..Rule::default()
        };
        assert!(resolve_effects(&[dim], &info("pinentry-qt", "PIN")).is_empty());
    }

    #[test]
    fn globs_match_the_whole_value() {
        assert!(glob_matches("firefox", "firefox"));
        assert!(!glob_matches("firefox", "firefox-esr"));
        assert!(glob_matches("org.gnome.*", "org.gnome.Calculator"));
        assert!(glob_matches("*.Calc*", "org.gnome.Calculator"));
        assert!(glob_matches("a?c", "abc"));
        assert!(!glob_matches("a?c", "ac"));
        assert!(glob_matches("*", ""));
        assert!(glob_matches("a*b*c", "aXXbYYc"));
        assert!(!glob_matches("a*b*c", "aXXbYY"));
    }

    #[test]
    fn slashes_make_a_regular_expression() {
        let p = Pattern::parse("/^Pref.*s$/").unwrap();
        assert!(p.matches("Preferences"));
        assert!(!p.matches("My Preferences"));
        assert!(Pattern::parse("/(/").is_err());
        assert!(matches!(Pattern::parse("/"), Ok(Pattern::Glob(_))));
    }
}
