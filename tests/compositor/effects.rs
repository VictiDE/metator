//! Effects over windows (`metator::effects`): what metator sends a
//! compositor with `window_effects` (and an older one without), in every
//! mode, as focus moves, for a fullscreen window, with rules, and for a
//! window shader limen refuses.

use victi_config::{EffectsConfig, MetatorConfig, Mode};

use super::*;

const KEY_LEFT: u32 = 0xff51;

fn effects(log: &[Req], name: &str) -> Vec<String> {
    log.iter()
        .filter_map(|r| match r {
            Req::Effect(n, text) if n == name => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn opacities(log: &[Req], name: &str) -> Vec<f64> {
    log.iter()
        .filter_map(|r| match r {
            Req::Opacity(n, o) if n == name => Some(*o),
            _ => None,
        })
        .collect()
}

/// An opacity as the wire carries it (fixed point).
fn near(o: Option<&f64>, want: f64) -> bool {
    o.is_some_and(|o| (o - want).abs() < 0.01)
}

fn config(mode: Mode) -> MetatorConfig {
    MetatorConfig {
        mode,
        effects: EffectsConfig {
            inactive_opacity: 0.8,
            inactive_dim: 0.25,
            dim_color: Some(victi_config::Color::rgb(0, 0, 0)),
            corner_radius: 10.0,
            shadow: true,
            ..EffectsConfig::default()
        },
        ..MetatorConfig::default()
    }
}

/// Two windows, the second focused.
fn two_windows(h: &mut Harness, config: MetatorConfig) -> Vec<Req> {
    h.connect(config, None);
    desktop(h);
    h.add_window("w1");
    h.update();
    h.add_window("w2");
    h.update()
}

/// In every mode: the window without the focus is dimmed and lighter, both
/// are rounded and have a shadow (the focused one's larger); moving the
/// focus moves the dim and the opacity, and sends nothing else.
#[test]
fn effects_follow_the_focus_in_every_mode() {
    for mode in [Mode::Scrolling, Mode::Tiling, Mode::Stacking] {
        let mut h = Harness::new();
        h.fake.window_effects = true;
        two_windows(&mut h, config(mode));
        let log = h.fake.log.clone();
        assert!(log.contains(&Req::GetEffects(s("w1"))), "{mode:?}: {log:#?}");
        let w1 = effects(&log, "w1");
        let w2 = effects(&log, "w2");
        assert!(w1.contains(&s("corner 10")), "{mode:?}: {w1:?}");
        assert!(w2.contains(&s("corner 10")), "{mode:?}: {w2:?}");
        assert!(w1.iter().any(|t| t == "dim 0.25 ff000000"), "{mode:?}: {w1:?}");
        assert!(!w2.iter().any(|t| t.starts_with("dim 0.25")), "{mode:?}: {w2:?}");
        // Shadows: 24 for the window without focus, 30 for the focused one.
        assert!(
            w1.iter().any(|t| t.starts_with("shadow") && t.contains(" 24 ")),
            "{w1:?}"
        );
        assert!(
            w2.iter().any(|t| t.starts_with("shadow") && t.contains(" 30 ")),
            "{w2:?}"
        );
        assert!(near(opacities(&log, "w1").last(), 0.8), "{mode:?}");
        assert!(!near(opacities(&log, "w2").last(), 0.8), "{mode:?}");

        // The focus goes back to w1.
        h.press(KEY_LEFT, SUPER);
        let log = h.update();
        if log.contains(&Req::Focus(s("w1"))) {
            assert!(effects(&log, "w1").contains(&s("dim 0 00000000")), "{mode:?}: {log:#?}");
            assert!(
                effects(&log, "w2").contains(&s("dim 0.25 ff000000")),
                "{mode:?}: {log:#?}"
            );
            assert!(near(opacities(&log, "w2").last(), 0.8), "{mode:?}");
            assert!(near(opacities(&log, "w1").last(), 1.0), "{mode:?}");
            // No corner again: only what changed is sent.
            assert!(!effects(&log, "w1").iter().any(|t| t.starts_with("corner")));
        }
        assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
        assert!(h.fake.violations.is_empty(), "{:?}", h.fake.violations);
    }
}

/// A compositor without `window_effects` (a limen older than effects over
/// windows): no effects object, no request it would not know; the
/// opacities still work through the nodes.
#[test]
fn an_older_limen_gets_the_opacity_alone() {
    let mut h = Harness::new();
    two_windows(&mut h, config(Mode::Scrolling));
    let log = h.fake.log.clone();
    assert!(
        !log.iter()
            .any(|r| matches!(r, Req::GetEffects(..) | Req::Effect(..) | Req::CreateShader(..))),
        "{log:#?}"
    );
    assert!(near(opacities(&log, "w1").last(), 0.8));
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// The defaults: no effects object at all, the opacities untouched.
#[test]
fn the_defaults_send_nothing() {
    let mut h = Harness::new();
    h.fake.window_effects = true;
    two_windows(&mut h, MetatorConfig::default());
    let log = h.fake.log.clone();
    assert!(
        !log.iter().any(|r| matches!(r, Req::GetEffects(..) | Req::Effect(..))),
        "{log:#?}"
    );
    assert!(opacities(&log, "w1").is_empty());
}

/// A fullscreen window gets no effects (it may be scanned out) and its own
/// opacity; out of fullscreen, they are back.
#[test]
fn a_fullscreen_window_is_shown_as_it_is() {
    let mut h = Harness::new();
    h.fake.window_effects = true;
    two_windows(&mut h, config(Mode::Scrolling));
    h.window("w2").fullscreen_requested(None);
    let log = h.update();
    let w2 = effects(&log, "w2");
    assert!(w2.contains(&s("corner 0")), "{log:#?}");
    assert!(w2.iter().any(|t| t.starts_with("shadow 00000000")), "{w2:?}");
    h.window("w2").exit_fullscreen_requested();
    let log = h.update();
    assert!(effects(&log, "w2").contains(&s("corner 10")), "{log:#?}");
}

/// A rule's effects for an application, over `[effects]`: blur and a tint
/// for the windows it matches only, and a rule that takes the shadow off.
#[test]
fn rules_give_effects_to_their_windows() {
    let mut c = config(Mode::Scrolling);
    c.rules.push(victi_config::Rule {
        title: Some(victi_config::Pattern::Glob("w1*".into())),
        blur: Some(12.0),
        shadow: Some(false),
        tint: Some(victi_config::RuleTint {
            color: Some(victi_config::Color::rgb(0xff, 0, 0)),
            amount: 0.5,
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut h = Harness::new();
    h.fake.window_effects = true;
    two_windows(&mut h, c);
    let log = h.fake.log.clone();
    let w1 = effects(&log, "w1");
    let w2 = effects(&log, "w2");
    assert!(w1.iter().any(|t| t.starts_with("blur 12")), "{w1:?}");
    assert!(w1.contains(&s("color 1 1 80ff0000")), "{w1:?}");
    assert!(!w1.iter().any(|t| t.starts_with("shadow")), "{w1:?}");
    assert!(
        !w2.iter().any(|t| t.starts_with("blur") || t.starts_with("color")),
        "{w2:?}"
    );
}

/// A window shader: made once from its file and set on every window; when
/// limen refuses it, a notification says why, and the windows are sent
/// none.
#[test]
fn a_refused_window_shader_is_said_and_dropped() {
    let dir = std::env::temp_dir().join(format!("metator-fx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("look.wgsl");
    let source =
        "fn window_effect(coords: vec2<f32>, w: WindowEffect) -> vec4<f32> { return window_picture(coords); }\n";
    std::fs::write(&path, source).unwrap();
    let mut c = MetatorConfig::default();
    c.effects.shader = path.to_string_lossy().into_owned();
    let mut h = Harness::new();
    h.fake.window_effects = true;
    h.fake.shader_answer = Some("frames drawing it took more than 6.0 ms".into());
    two_windows(&mut h, c);
    let log = h.fake.log.clone();
    assert_eq!(count(&log, |r| matches!(r, Req::CreateShader(..))), 1, "{log:#?}");
    assert!(log.contains(&Req::CreateShader(source.len() as u32, false)));
    assert!(effects(&log, "w1").contains(&s("shader some")));
    // The answer reaches metator (in the update after it comes, which may
    // be one of the two above): the windows are sent none, and a
    // notification says why.
    h.pump_until("metator to ask for an update", |f| f.dirty_requests > 0);
    h.update();
    let log = h.fake.log.clone();
    let last_shader = |name: &str| effects(&log, name).into_iter().rfind(|t| t.starts_with("shader"));
    assert_eq!(last_shader("w1").as_deref(), Some("shader none"), "{log:#?}");
    // w2 may have come after the answer: then it was never given one.
    assert!(
        matches!(last_shader("w2").as_deref(), None | Some("shader none")),
        "{log:#?}"
    );
    let spawned = h.spawned.lock().unwrap().clone();
    assert!(
        spawned
            .iter()
            .any(|c| c[0] == "notify-send" && c.iter().any(|a| a.contains("6.0 ms"))),
        "{spawned:?}"
    );
    // Not made again.
    let log = h.update();
    assert!(!log.iter().any(|r| matches!(r, Req::CreateShader(..))));
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&dir).unwrap();
}
