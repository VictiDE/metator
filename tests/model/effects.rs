//! Effects over windows in the model (`metator::effects`): what each
//! window's target says, in every mode, and what a restart keeps.

use metator::model::{Input, Mode, Model};
use victi_config::EffectsConfig;

use super::*;

fn with_effects(mode: Mode) -> Model {
    let mut m = model(mode);
    m.apply(Input::Effects(Box::new(EffectsConfig {
        inactive_opacity: 0.8,
        inactive_dim: 0.3,
        corner_radius: 10.0,
        shadow: true,
        ..EffectsConfig::default()
    })));
    add(&mut m, 1);
    add(&mut m, 2);
    m
}

/// In scrolling, tiling and stacking alike: the focused window is opaque,
/// undimmed and has the larger shadow; the other is lighter and dimmed;
/// both are rounded. The mode changes none of it.
#[test]
fn every_mode_gives_the_same_effects() {
    for mode in [Mode::Scrolling, Mode::Tiling, Mode::Stacking] {
        let mut m = with_effects(mode);
        let t = m.targets();
        let (one, two) = (&t.windows[&w(1)], &t.windows[&w(2)]);
        assert_eq!(m.focus(), Some(w(2)), "{mode:?}");
        assert_eq!((one.opacity, two.opacity), (0.8, 1.0), "{mode:?}");
        assert_eq!((one.effects.dim, two.effects.dim), (0.3, 0.0), "{mode:?}");
        assert_eq!((one.effects.corner, two.effects.corner), (10.0, 10.0), "{mode:?}");
        let (s1, s2) = (one.effects.shadow.unwrap(), two.effects.shadow.unwrap());
        assert!(s2.radius > s1.radius, "{mode:?}: {s1:?} {s2:?}");
        // Into stacking and back: the same.
        toggle_stacking(&mut m);
        let again = m.targets();
        assert_eq!(again.windows[&w(1)].effects, one.effects, "{mode:?}");
        assert_eq!(again.windows[&w(1)].opacity, 0.8, "{mode:?}");
    }
}

/// Without `[effects]`, a window's target has none and its opacity is 1
/// (the rules' `opacity` apart).
#[test]
fn the_defaults_give_nothing() {
    let mut m = model(Mode::Scrolling);
    add(&mut m, 1);
    add(&mut m, 2);
    let t = m.targets();
    for n in [1, 2] {
        assert!(t.windows[&w(n)].effects.is_none());
        assert_eq!(t.windows[&w(n)].opacity, 1.0);
    }
}

/// `window-effect` for one window is kept in its tag; the next metator
/// (a new model, the window restored with what the tag saved) gives the
/// window the same effect, and its other windows none.
#[test]
fn a_window_effect_survives_a_restart() {
    let mut m = model(Mode::Tiling);
    add(&mut m, 1);
    add(&mut m, 2);
    m.apply(Input::WindowEffect {
        id: Some(w(1)),
        key: "blur".into(),
        value: "8".into(),
    });
    m.apply(Input::WindowEffect {
        id: None,
        key: "corner".into(),
        value: "6".into(),
    });
    let t = m.targets();
    assert_eq!(t.windows[&w(1)].effects.blur, 8.0);
    assert_eq!(t.windows[&w(2)].effects.corner, 6.0, "the focused window");
    assert_eq!(t.windows[&w(1)].effects.corner, 0.0);
    let tag = m.tag_of(w(1)).unwrap();
    let text = metator::wire::write_tag(&tag);
    let back = metator::wire::read_tag(&text).expect("the tag reads back");
    assert!(text.contains("fx="), "{text}");

    let mut next = model(Mode::Tiling);
    next.apply(Input::WindowAdded { id: w(1) });
    next.apply(Input::Restore {
        id: w(1),
        place: Some((back.output.clone(), back.index)),
        name: None,
        shown: true,
        minimized: false,
        saved: back.saved.clone().map(Box::new),
    });
    add(&mut next, 2);
    let t = next.targets();
    assert_eq!(t.windows[&w(1)].effects.blur, 8.0);
    assert!(t.windows[&w(2)].effects.is_none());

    // `reset` takes it back to the configuration's, and the tag says none.
    next.apply(Input::WindowEffect {
        id: Some(w(1)),
        key: "reset".into(),
        value: String::new(),
    });
    assert!(next.targets().windows[&w(1)].effects.is_none());
    let text = metator::wire::write_tag(&next.tag_of(w(1)).unwrap());
    assert!(!text.contains("fx="), "{text}");
}
