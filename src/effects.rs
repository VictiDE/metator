//! Effects over windows (limen draws them; `limen/docs/window-effects.md`):
//! what each window gets, decided here from `[effects]` in `metator.toml`
//! (every window), the effect keys of the rules that match it (that
//! application), what `metator msg window-effect` set for it (that window,
//! kept in its tag across restarts), and its state: whether it has the
//! focus, whether it covers its output, whether it places itself.
//!
//! - Opacity: the node's own (`limen_node_v1.set_opacity`, which limen
//!   animates and applies to the window's popups and frame too): the
//!   window's opacity with the focus, its inactive opacity without.
//! - Everything else goes through `limen_window_effects_v1`, only to a
//!   compositor whose capabilities have `window_effects` (an older limen
//!   gets the opacity alone).
//! - A window that covers its output (fullscreen) gets no effects and its
//!   own opacity unless `[effects] fullscreen = true`: shown as it is, and
//!   limen may scan it out directly.
//! - A window that places itself (an X11 tooltip or override-redirect
//!   window) gets none unless a rule says `override_redirect = true`.
//!
//! Colours not set follow the palette (`[theme.palette]` and what a shell
//! pushed): resolved when the effects are sent ([`Sent::resolve`]).

use victi_config::{Color, EffectsConfig, Palette, RuleTint, ShadowStyle};

/// A window shader, by its place in [`Shaders`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShaderId(pub u32);

/// The window shader files the configuration names (`[effects] shader`
/// and the rules'), with whether each is animated: each is made once.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shaders {
    pub files: Vec<(String, bool)>,
}

impl Shaders {
    /// The id of `path` drawn `animated`, added if new.
    pub fn intern(&mut self, path: &str, animated: bool) -> ShaderId {
        let key = (path.to_owned(), animated);
        match self.files.iter().position(|f| *f == key) {
            Some(i) => ShaderId(i as u32),
            None => {
                self.files.push(key);
                ShaderId(self.files.len() as u32 - 1)
            }
        }
    }

    pub fn find(&self, path: &str, animated: bool) -> Option<ShaderId> {
        self.files
            .iter()
            .position(|(p, a)| p == path && *a == animated)
            .map(|i| ShaderId(i as u32))
    }

    pub fn get(&self, id: ShaderId) -> Option<&(String, bool)> {
        self.files.get(id.0 as usize)
    }
}

/// The effect keys of the rules that match a window, merged (a later rule
/// overrides an earlier one), or what `window-effect` set for a window.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EffectRule {
    pub inactive_opacity: Option<f64>,
    pub blur: Option<f64>,
    pub corner: Option<f64>,
    pub shadow: Option<bool>,
    pub dim: Option<f64>,
    pub tint: Option<RuleTint>,
    /// A path; empty: none.
    pub shader: Option<String>,
    pub shader_animated: Option<bool>,
    pub override_redirect: Option<bool>,
}

impl EffectRule {
    /// `over`'s keys over these.
    pub fn merge(&mut self, over: &EffectRule) {
        macro_rules! take {
            ($($field:ident),*) => {
                $(if over.$field.is_some() { self.$field = over.$field.clone(); })*
            };
        }
        take!(
            inactive_opacity,
            blur,
            corner,
            shadow,
            dim,
            tint,
            shader,
            shader_animated,
            override_redirect
        );
    }

    pub fn is_empty(&self) -> bool {
        *self == EffectRule::default()
    }
}

/// A shadow as metator decides it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub radius: f64,
    pub offset: [i32; 2],
    /// `None`: black.
    pub color: Option<Color>,
    pub opacity: f64,
    /// How much the shape is grown before it is blurred.
    pub spread: f64,
}

impl Shadow {
    /// This shadow with what `style` sets in its place.
    fn with(self, style: &ShadowStyle) -> Shadow {
        Shadow {
            radius: style.radius.unwrap_or(self.radius),
            offset: style.offset.unwrap_or(self.offset),
            color: style.color.or(self.color),
            opacity: style.opacity.unwrap_or(self.opacity),
            spread: style.spread.unwrap_or(self.spread),
        }
    }
}

/// What one window gets, colours still to be resolved against the palette.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Effects {
    pub corner: f64,
    pub blur: f64,
    pub blur_tint: f64,
    /// `None`: the palette's surface.
    pub blur_tint_color: Option<Color>,
    pub shadow: Option<Shadow>,
    pub dim: f64,
    /// `None`: the palette's surface.
    pub dim_color: Option<Color>,
    pub tint: Option<RuleTint>,
    pub shader: Option<ShaderId>,
}

impl Effects {
    pub fn is_none(&self) -> bool {
        *self == Effects::default()
    }
}

/// The window's state that the effects follow.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WindowState {
    pub focused: bool,
    /// Covers its output (fullscreen and shown so).
    pub covering: bool,
    /// Places itself (`WindowInfo::placed`).
    pub placed: bool,
    /// Free: floating, or in stacking mode (not in the tiled layout).
    pub free: bool,
    /// Shared on its own (a screen cast or a recording of it).
    pub cast: bool,
    /// Its own opacity (a rule's, `window-effect opacity`), with the focus.
    pub opacity: f64,
}

/// The node opacity and the effects of a window: `[effects]`, then the
/// rules (`rule`), then `window-effect` (`over`), in the window's state.
/// `shaders` gives the id of a shader file (the configuration's ids are
/// made when it is read: [`Shaders::intern`]).
pub fn decide(
    config: &EffectsConfig,
    rule: &EffectRule,
    over: &EffectRule,
    state: WindowState,
    shaders: &Shaders,
) -> (f64, Effects) {
    let mut r = rule.clone();
    r.merge(over);
    let own = state.opacity.clamp(0.0, 1.0);
    if state.placed && r.override_redirect != Some(true) {
        return (own, Effects::default());
    }
    if state.covering && !config.fullscreen {
        return (own, Effects::default());
    }
    let opacity = if state.focused {
        own
    } else {
        match r.inactive_opacity {
            Some(o) => o.clamp(0.0, 1.0),
            None => own * config.inactive_opacity.clamp(0.0, 1.0),
        }
    };
    let blur = r.blur.unwrap_or(config.blur).max(0.0);
    // The plain shadow; the focused window's own (`shadow_focused`), or
    // the plain one grown by `shadow_active`; a free window's own without
    // the focus (`shadow_free`).
    // A window being shared always has its mark (`shadow_cast`), over the
    // shadow it has, even where it has none.
    let marked = state.cast && !config.shadow_cast.is_empty();
    let shadow = (r.shadow.unwrap_or(config.shadow) || marked).then(|| {
        let plain = Shadow {
            radius: config.shadow_radius,
            offset: config.shadow_offset,
            color: config.shadow_color,
            opacity: config.shadow_opacity,
            spread: config.shadow_spread,
        };
        if state.focused && !config.shadow_focused.is_empty() {
            plain.with(&config.shadow_focused)
        } else if state.focused {
            let grow = config.shadow_active;
            Shadow {
                radius: plain.radius * grow,
                opacity: (plain.opacity * grow).min(1.0),
                ..plain
            }
        } else if state.free {
            plain.with(&config.shadow_free)
        } else {
            plain
        }
    });
    let shadow = shadow.map(|s| if marked { s.with(&config.shadow_cast) } else { s });
    let dim = if state.focused {
        0.0
    } else {
        r.dim.unwrap_or(config.inactive_dim).clamp(0.0, 1.0)
    };
    let shader = match r.shader.as_deref() {
        Some("") => None,
        Some(path) => shaders.find(path, r.shader_animated.unwrap_or(false)),
        None if !config.shader.is_empty() => {
            shaders.find(&config.shader, r.shader_animated.unwrap_or(config.shader_animated))
        }
        None => None,
    };
    let tint = r
        .tint
        .filter(|t| t.amount > 0.0 || t.saturation != 1.0 || t.brightness != 1.0);
    (
        opacity,
        Effects {
            corner: r
                .corner
                .unwrap_or(match config.corner_radius_free {
                    Some(free) if state.free => free,
                    _ => config.corner_radius,
                })
                .max(0.0),
            blur,
            blur_tint: if blur > 0.0 { config.blur_tint } else { 0.0 },
            blur_tint_color: config.blur_tint_color,
            shadow,
            dim,
            dim_color: config.dim_color,
            tint,
            shader,
        },
    )
}

/// Every shader file the configuration and these rules name, made into
/// ids (the global one first).
pub fn shaders_of(config: &EffectsConfig, rules: &[&EffectRule]) -> Shaders {
    let mut shaders = Shaders::default();
    if !config.shader.is_empty() {
        shaders.intern(&config.shader, config.shader_animated);
    }
    for rule in rules {
        match rule.shader.as_deref() {
            Some("") => {}
            Some(path) => {
                shaders.intern(path, rule.shader_animated.unwrap_or(false));
            }
            // A rule that only says animated: the global file animated.
            None if !config.shader.is_empty() => {
                if let Some(animated) = rule.shader_animated {
                    shaders.intern(&config.shader, animated);
                }
            }
            None => {}
        }
    }
    shaders
}

/// `0xAARRGGBB`.
pub fn argb(color: Color, alpha: f64) -> u32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    (a << 24) | (u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b)
}

const BLACK: Color = Color::rgb(0, 0, 0);

/// What a window's effects object is sent, colours resolved: compared
/// with what was sent last so that only what changed goes out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sent {
    pub corner: f64,
    /// color, radius, dx, dy, spread.
    pub shadow: (u32, f64, f64, f64, f64),
    /// sigma, tint, saturation.
    pub blur: (f64, u32, f64),
    /// amount, colour.
    pub dim: (f64, u32),
    /// saturation, brightness, tint.
    pub color: (f64, f64, u32),
    pub shader: Option<ShaderId>,
}

/// What a new effects object starts with in limen: nothing changed.
impl Default for Sent {
    fn default() -> Self {
        Sent {
            corner: 0.0,
            shadow: (0, 0.0, 0.0, 0.0, 0.0),
            blur: (0.0, 0, 1.0),
            dim: (0.0, 0),
            color: (1.0, 1.0, 0),
            shader: None,
        }
    }
}

impl Sent {
    /// The effects with the palette's colours where they have none.
    pub fn resolve(effects: &Effects, palette: &Palette, dark: bool) -> Sent {
        let surface = palette.surface.unwrap_or(if dark {
            Color::rgb(0x1c, 0x1f, 0x26)
        } else {
            Color::rgb(0xf2, 0xf3, 0xf5)
        });
        let accent = palette.accent.unwrap_or(Color::rgb(0x5b, 0x8d, 0xef));
        let shadow = match effects.shadow {
            Some(s) if s.opacity > 0.0 && (s.radius > 0.0 || s.spread > 0.0) => (
                argb(s.color.unwrap_or(BLACK), s.opacity),
                s.radius,
                f64::from(s.offset[0]),
                f64::from(s.offset[1]),
                s.spread,
            ),
            _ => (0, 0.0, 0.0, 0.0, 0.0),
        };
        let blur = if effects.blur > 0.0 {
            (
                effects.blur,
                argb(effects.blur_tint_color.unwrap_or(surface), effects.blur_tint),
                1.0,
            )
        } else {
            (0.0, 0, 1.0)
        };
        let dim = if effects.dim > 0.0 {
            (effects.dim, argb(effects.dim_color.unwrap_or(surface), 1.0))
        } else {
            (0.0, 0)
        };
        let color = match effects.tint {
            Some(t) => (t.saturation, t.brightness, argb(t.color.unwrap_or(accent), t.amount)),
            None => (1.0, 1.0, 0),
        };
        Sent {
            corner: effects.corner,
            shadow,
            blur,
            dim,
            color,
            shader: effects.shader,
        }
    }
}

/// `window-effect KEY VALUE` from the socket: the key set on `over`, or
/// what is wrong with it. `reset` clears everything.
pub fn set_override(over: &mut EffectRule, key: &str, value: &str) -> Result<(), String> {
    let number = |min: f64, max: f64| -> Result<f64, String> {
        let v: f64 = value
            .parse()
            .map_err(|_| format!("{key}: expected a number, found {value:?}"))?;
        if v.is_finite() && (min..=max).contains(&v) {
            Ok(v)
        } else {
            Err(format!("{key} must be between {min} and {max}, found {v}"))
        }
    };
    let unset = value == "default";
    match key {
        "reset" => *over = EffectRule::default(),
        "inactive-opacity" => over.inactive_opacity = if unset { None } else { Some(number(0.0, 1.0)?) },
        "blur" => over.blur = if unset { None } else { Some(number(0.0, 64.0)?) },
        "corner" => over.corner = if unset { None } else { Some(number(0.0, 64.0)?) },
        "dim" => over.dim = if unset { None } else { Some(number(0.0, 1.0)?) },
        "shadow" => {
            over.shadow = match value {
                "default" => None,
                "on" | "true" => Some(true),
                "off" | "false" => Some(false),
                _ => return Err(format!("shadow: expected on, off or default, found {value:?}")),
            }
        }
        "saturation" | "brightness" => {
            let v = if unset { 1.0 } else { number(0.0, 4.0)? };
            let mut tint = over.tint.unwrap_or_default();
            if key == "saturation" {
                tint.saturation = v;
            } else {
                tint.brightness = v;
            }
            over.tint = Some(tint);
        }
        "tint" => {
            if unset {
                over.tint = None;
            } else {
                // "#rrggbb" or "#rrggbb,AMOUNT".
                let (c, amount) = value.split_once(',').unwrap_or((value, "0.2"));
                let color: Color = c.parse()?;
                let amount: f64 = amount
                    .parse()
                    .ok()
                    .filter(|a: &f64| (0.0..=1.0).contains(a))
                    .ok_or_else(|| format!("tint: the amount must be between 0 and 1, found {amount:?}"))?;
                let mut tint = over.tint.unwrap_or_default();
                tint.color = Some(color);
                tint.amount = amount;
                over.tint = Some(tint);
            }
        }
        "shader" => {
            over.shader = if unset {
                None
            } else {
                Some(if value == "none" {
                    String::new()
                } else {
                    value.to_owned()
                })
            }
        }
        _ => {
            return Err(format!(
                "unknown effect {key:?}: inactive-opacity, blur, corner, shadow, dim, tint, saturation, brightness, shader or reset"
            ));
        }
    }
    Ok(())
}

/// An override as its tag keeps it: `key:value` pairs joined with `/`
/// (no spaces, no `=`), the same keys as `window-effect`.
pub fn tag_text(over: &EffectRule) -> Option<String> {
    if over.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(v) = over.inactive_opacity {
        parts.push(format!("inactive-opacity:{v}"));
    }
    if let Some(v) = over.blur {
        parts.push(format!("blur:{v}"));
    }
    if let Some(v) = over.corner {
        parts.push(format!("corner:{v}"));
    }
    if let Some(v) = over.shadow {
        parts.push(format!("shadow:{}", if v { "on" } else { "off" }));
    }
    if let Some(v) = over.dim {
        parts.push(format!("dim:{v}"));
    }
    if let Some(t) = over.tint {
        if let Some(c) = t.color {
            parts.push(format!("tint:{c},{}", t.amount));
        }
        parts.push(format!("saturation:{}", t.saturation));
        parts.push(format!("brightness:{}", t.brightness));
    }
    if let Some(s) = &over.shader {
        // Paths with spaces or slashes are not kept: the tag is one word.
        if s.is_empty() {
            parts.push("shader:none".to_owned());
        }
    }
    Some(parts.join("/"))
}

/// The override a tag kept ([`tag_text`]); what does not read is left out.
pub fn from_tag(text: &str) -> EffectRule {
    let mut over = EffectRule::default();
    for part in text.split('/') {
        if let Some((key, value)) = part.split_once(':') {
            let _ = set_override(&mut over, key, value);
        }
    }
    over
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(focused: bool) -> WindowState {
        WindowState {
            focused,
            opacity: 1.0,
            ..Default::default()
        }
    }

    #[test]
    fn the_defaults_change_nothing() {
        let c = EffectsConfig::default();
        let none = EffectRule::default();
        for focused in [true, false] {
            let (opacity, fx) = decide(&c, &none, &none, state(focused), &Shaders::default());
            assert_eq!(opacity, 1.0);
            assert!(fx.is_none(), "{fx:?}");
            // Nothing to send either: a new object would be sent nothing.
            assert_eq!(Sent::resolve(&fx, &Palette::default(), true), Sent::default());
        }
    }

    #[test]
    fn inactive_windows_are_dimmed_and_lighter() {
        let c = EffectsConfig {
            inactive_opacity: 0.8,
            inactive_dim: 0.3,
            shadow: true,
            corner_radius: 10.0,
            ..Default::default()
        };
        let none = EffectRule::default();
        let (a, fa) = decide(&c, &none, &none, state(true), &Shaders::default());
        let (i, fi) = decide(&c, &none, &none, state(false), &Shaders::default());
        assert_eq!((a, i), (1.0, 0.8));
        assert_eq!((fa.dim, fi.dim), (0.0, 0.3));
        assert_eq!((fa.corner, fi.corner), (10.0, 10.0));
        // The focused window's shadow is larger.
        assert!(fa.shadow.unwrap().radius > fi.shadow.unwrap().radius);
    }

    #[test]
    fn the_focused_and_the_free_windows_have_shadows_of_their_own() {
        // vitrum's: 40/2/y8 at 33 %, focused 50/4/y12 at 44 %, a free
        // window without the focus 60/4/y18 at 46 %; corners 12 and 20.
        let c = EffectsConfig {
            shadow: true,
            shadow_radius: 40.0,
            shadow_offset: [0, 8],
            shadow_opacity: 0.33,
            shadow_spread: 2.0,
            shadow_focused: ShadowStyle {
                radius: Some(50.0),
                offset: Some([0, 12]),
                opacity: Some(0.44),
                spread: Some(4.0),
                color: None,
            },
            shadow_free: ShadowStyle {
                radius: Some(60.0),
                offset: Some([0, 18]),
                opacity: Some(0.46),
                spread: Some(4.0),
                color: None,
            },
            corner_radius: 12.0,
            corner_radius_free: Some(20.0),
            ..Default::default()
        };
        let none = EffectRule::default();
        let fx = |focused: bool, free: bool| {
            decide(
                &c,
                &none,
                &none,
                WindowState { free, ..state(focused) },
                &Shaders::default(),
            )
            .1
        };
        let shadow = |f: Effects| {
            let s = f.shadow.unwrap();
            (s.radius, s.offset, s.opacity, s.spread)
        };
        assert_eq!(shadow(fx(false, false)), (40.0, [0, 8], 0.33, 2.0));
        assert_eq!(shadow(fx(true, false)), (50.0, [0, 12], 0.44, 4.0));
        assert_eq!(shadow(fx(true, true)), (50.0, [0, 12], 0.44, 4.0), "focus wins");
        assert_eq!(shadow(fx(false, true)), (60.0, [0, 18], 0.46, 4.0));
        assert_eq!((fx(true, false).corner, fx(false, true).corner), (12.0, 20.0));
        // shadow_active does not grow a shadow of its own.
        let grown = EffectsConfig {
            shadow_active: 2.0,
            ..c.clone()
        };
        assert_eq!(
            decide(&grown, &none, &none, state(true), &Shaders::default())
                .1
                .shadow
                .unwrap()
                .radius,
            50.0
        );
        // The spread reaches limen; a rule's corner still wins.
        assert_eq!(
            Sent::resolve(&fx(false, false), &Palette::default(), true).shadow.4,
            2.0
        );
        let square = EffectRule {
            corner: Some(0.0),
            ..Default::default()
        };
        let free = WindowState {
            free: true,
            ..state(false)
        };
        assert_eq!(decide(&c, &square, &none, free, &Shaders::default()).1.corner, 0.0);
        // A shadow of spread alone is drawn.
        let spread_only = Effects {
            shadow: Some(Shadow {
                radius: 0.0,
                offset: [0, 0],
                color: None,
                opacity: 0.5,
                spread: 3.0,
            }),
            ..Default::default()
        };
        assert_ne!(Sent::resolve(&spread_only, &Palette::default(), true).shadow.0, 0);
    }

    #[test]
    fn a_window_being_shared_has_its_mark() {
        let red = Color::rgb(0xff, 0x45, 0x3a);
        let mut c = EffectsConfig {
            shadow_cast: ShadowStyle {
                color: Some(red),
                opacity: Some(0.6),
                ..Default::default()
            },
            ..Default::default()
        };
        let none = EffectRule::default();
        let cast = WindowState {
            cast: true,
            ..state(false)
        };
        // Even without shadows: the mark, the plain shadow's size.
        let s = decide(&c, &none, &none, cast, &Shaders::default()).1.shadow.unwrap();
        assert_eq!((s.color, s.opacity, s.radius), (Some(red), 0.6, 24.0));
        // Over the shadow it has (here the focused one).
        c.shadow = true;
        c.shadow_focused.radius = Some(50.0);
        let focused = WindowState {
            cast: true,
            ..state(true)
        };
        let s = decide(&c, &none, &none, focused, &Shaders::default()).1.shadow.unwrap();
        assert_eq!((s.color, s.radius), (Some(red), 50.0));
        // Not shared, or no mark set: as before.
        assert_eq!(
            decide(&c, &none, &none, state(false), &Shaders::default())
                .1
                .shadow
                .unwrap()
                .color,
            None
        );
        c.shadow = false;
        c.shadow_cast = ShadowStyle::default();
        assert!(decide(&c, &none, &none, cast, &Shaders::default()).1.shadow.is_none());
    }

    #[test]
    fn rules_then_overrides_win() {
        let c = EffectsConfig {
            blur: 8.0,
            ..Default::default()
        };
        let rule = EffectRule {
            blur: Some(20.0),
            corner: Some(6.0),
            inactive_opacity: Some(0.5),
            ..Default::default()
        };
        let mut over = EffectRule::default();
        set_override(&mut over, "corner", "0").unwrap();
        let (i, fx) = decide(&c, &rule, &over, state(false), &Shaders::default());
        assert_eq!(i, 0.5);
        assert_eq!((fx.blur, fx.corner), (20.0, 0.0));
    }

    #[test]
    fn fullscreen_and_self_placed_windows_get_none() {
        let c = EffectsConfig {
            inactive_opacity: 0.8,
            shadow: true,
            blur: 4.0,
            ..Default::default()
        };
        let none = EffectRule::default();
        let covering = WindowState {
            covering: true,
            ..state(false)
        };
        let (o, fx) = decide(&c, &none, &none, covering, &Shaders::default());
        assert_eq!(o, 1.0);
        assert!(fx.is_none());
        let on = EffectsConfig {
            fullscreen: true,
            ..c.clone()
        };
        assert!(!decide(&on, &none, &none, covering, &Shaders::default()).1.is_none());
        let placed = WindowState {
            placed: true,
            ..state(false)
        };
        assert!(decide(&c, &none, &none, placed, &Shaders::default()).1.is_none());
        let allowed = EffectRule {
            override_redirect: Some(true),
            ..Default::default()
        };
        assert!(!decide(&c, &allowed, &none, placed, &Shaders::default()).1.is_none());
    }

    #[test]
    fn shaders_are_interned_once() {
        let c = EffectsConfig {
            shader: "/a.wgsl".into(),
            ..Default::default()
        };
        let r1 = EffectRule {
            shader: Some("/b.wgsl".into()),
            ..Default::default()
        };
        let r2 = EffectRule {
            shader: Some("".into()),
            ..Default::default()
        };
        let shaders = shaders_of(&c, &[&r1, &r2, &r1]);
        assert_eq!(shaders.files.len(), 2);
        let none = EffectRule::default();
        assert_eq!(
            decide(&c, &none, &none, state(true), &shaders).1.shader,
            Some(ShaderId(0))
        );
        assert_eq!(
            decide(&c, &r1, &none, state(true), &shaders).1.shader,
            Some(ShaderId(1))
        );
        assert_eq!(decide(&c, &r2, &none, state(true), &shaders).1.shader, None);
    }

    #[test]
    fn colours_follow_the_palette() {
        let fx = Effects {
            dim: 0.5,
            blur: 4.0,
            blur_tint: 0.25,
            ..Default::default()
        };
        let palette = Palette {
            surface: Some(Color::rgb(0x10, 0x20, 0x30)),
            ..Default::default()
        };
        let sent = Sent::resolve(&fx, &palette, true);
        assert_eq!(sent.dim, (0.5, 0xff10_2030));
        assert_eq!(sent.blur.1, 0x4010_2030);
    }

    #[test]
    fn overrides_go_through_the_tag() {
        let mut over = EffectRule::default();
        for (k, v) in [
            ("blur", "12"),
            ("corner", "8"),
            ("shadow", "off"),
            ("dim", "0.25"),
            ("tint", "#ff0000,0.5"),
            ("inactive-opacity", "0.7"),
            ("shader", "none"),
        ] {
            set_override(&mut over, k, v).unwrap();
        }
        let text = tag_text(&over).unwrap();
        assert!(!text.contains(' ') && !text.contains('='), "{text}");
        assert_eq!(from_tag(&text), over);
        assert!(set_override(&mut over, "blur", "100").is_err());
        assert!(set_override(&mut over, "glow", "1").is_err());
        set_override(&mut over, "reset", "").unwrap();
        assert_eq!(tag_text(&over), None);
    }
}
