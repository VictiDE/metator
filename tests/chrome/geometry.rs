use metator::chrome::geometry::{
    Button, ButtonLayout, Hit, Insets, Look, LookState, Metrics, TiledLook, button_centre, buttons, clip, edges, hit,
    look, look_with, placement, title_span,
};
use metator::geom::{IRect, Point, Size};

fn m() -> Metrics {
    Metrics::default()
}

#[test]
fn looks_follow_the_window_state() {
    let free = LookState::default();
    let tiled = LookState {
        tiled: true,
        ..LookState::default()
    };
    let maximized = LookState {
        maximized: true,
        ..LookState::default()
    };
    let fullscreen = LookState {
        fullscreen: true,
        tiled: true,
        ..LookState::default()
    };
    assert_eq!(look(free, TiledLook::Border), Look::Full);
    assert_eq!(look(tiled, TiledLook::Border), Look::Border);
    assert_eq!(look(tiled, TiledLook::Title), Look::Full);
    assert_eq!(look(tiled, TiledLook::None), Look::None);
    assert_eq!(
        look(maximized, TiledLook::Border),
        Look::Full,
        "a maximized free window keeps its title bar"
    );
    let tiled_maximized = LookState {
        maximized: true,
        tiled: true,
        ..LookState::default()
    };
    assert_eq!(look(tiled_maximized, TiledLook::Title), Look::Full);
    assert_eq!(look(tiled_maximized, TiledLook::Border), Look::Border);
    assert_eq!(look(fullscreen, TiledLook::Title), Look::None);
}

#[test]
fn free_windows_may_have_a_border_only_or_nothing() {
    let free = LookState::default();
    let maximized = LookState {
        maximized: true,
        ..LookState::default()
    };
    let tiled = LookState {
        tiled: true,
        ..LookState::default()
    };
    let fullscreen = LookState {
        fullscreen: true,
        ..LookState::default()
    };
    // The title bar unless the setting says otherwise.
    assert_eq!(look_with(free, TiledLook::Border, TiledLook::Title), Look::Full);
    assert_eq!(look_with(free, TiledLook::Border, TiledLook::Border), Look::Border);
    assert_eq!(look_with(free, TiledLook::Border, TiledLook::None), Look::None);
    // A maximized free window follows it too: no title bar to take it out
    // again, Super and a drag do.
    assert_eq!(look_with(maximized, TiledLook::Title, TiledLook::None), Look::None);
    // Tiled windows keep theirs, fullscreen ones have none.
    assert_eq!(look_with(tiled, TiledLook::Border, TiledLook::None), Look::Border);
    assert_eq!(look_with(fullscreen, TiledLook::Title, TiledLook::Title), Look::None);
    // A frame with no title bar has no buttons and no title.
    let m = m();
    assert!(buttons(Look::Border, &m, &ButtonLayout::default(), 400).is_empty());
    assert_eq!(Insets::of(Look::None, &m), Insets::NONE);
}

#[test]
fn insets_make_the_outer_box() {
    let m = m();
    let full = Insets::of(Look::Full, &m);
    assert_eq!(
        full,
        Insets {
            left: 2,
            top: 32,
            right: 2,
            bottom: 2
        }
    );
    assert_eq!(
        Insets::of(Look::Border, &m),
        Insets {
            left: 2,
            top: 2,
            right: 2,
            bottom: 2
        }
    );
    assert_eq!(Insets::of(Look::None, &m), Insets::NONE);

    // Layouts place the outer box; the client gets the inner size.
    let outer = IRect::new(100, 50, 640, 480);
    let inner = full.inner_rect(outer);
    assert_eq!(inner, IRect::new(102, 82, 636, 446));
    assert_eq!(full.outer_rect(inner), outer);
    assert_eq!(full.outer(Size::new(636, 446)), Size::new(640, 480));

    // "The window chooses" stays that; nothing shrinks below one pixel.
    assert_eq!(full.inner(Size::new(0, 0)), Size::new(0, 0));
    assert_eq!(full.inner(Size::new(0, 300)), Size::new(0, 266));
    assert_eq!(full.inner(Size::new(3, 10)), Size::new(1, 1));

    // Size hints: no limit stays no limit.
    assert_eq!(full.outer_hint(Size::new(0, 100)), Size::new(0, 134));
}

#[test]
fn the_title_bar_grows_with_the_font() {
    assert_eq!(Metrics::new(32, 11.0).title, 32);
    assert_eq!(Metrics::new(24, 11.0).title, 31, "the setting cannot cut the title");
    let big = Metrics::new(32, 24.0);
    assert!(big.title > 32 && big.title >= (24.0 * 1.3333 * 0.875) as i32 + 18);
    assert_eq!(big.button, big.title - 8);
}

#[test]
fn the_decoration_surrounds_the_content_with_its_reach() {
    let m = m();
    let p = placement(Look::Full, &m, Size::new(400, 300));
    // The surface starts reach + insets above and left of the content.
    assert_eq!(p.offset, Point::new(-10, -40));
    assert_eq!(p.size, Size::new(400 + 4 + 16, 300 + 34 + 16));
    let none = placement(Look::None, &m, Size::new(400, 300));
    assert_eq!(none.offset, Point::new(0, 0));
    assert_eq!(none.size, Size::new(400, 300));
}

#[test]
fn the_clip_is_concentric_with_the_frame() {
    let m = m();
    let c = clip(Look::Full, &m, Size::new(400, 300)).unwrap();
    assert_eq!(c.size, Size::new(400, 300));
    assert_eq!(
        c.radii,
        [0.0, 0.0, 10.0, 10.0],
        "square under the title bar, rounded below"
    );
    let b = clip(Look::Border, &m, Size::new(400, 300)).unwrap();
    assert_eq!(b.radii, [10.0; 4]);
    assert!(clip(Look::None, &m, Size::new(400, 300)).is_none());
}

/// A look's frame tokens (`frame_radius_top`, `frame_radius_bottom`,
/// `frame_title_height`), as the frame scene says them: the top and the
/// bottom corners apart, and its title bar height where metator.toml keeps
/// the default; VictiDE's own sizes give what they always did.
#[test]
fn a_look_s_frame_sizes_shape_the_frame() {
    use metator::chrome::geometry::TITLE_HEIGHT;
    use metator::chrome::sizes::FrameSizes;
    let victi = Metrics::with(&FrameSizes::default(), TITLE_HEIGHT, 11.0);
    assert_eq!(victi, Metrics::default(), "the default is unchanged");
    assert_eq!((victi.title, victi.radius, victi.radius_bottom), (32, 12.0, 12.0));

    let planum = FrameSizes {
        border: 1,
        radius: 3.0,
        radius_bottom: 0.0,
        title_height: Some(30),
        ..FrameSizes::default()
    };
    let m = Metrics::with(&planum, TITLE_HEIGHT, 11.0);
    // 30 px, grown so an 11 pt title fits (9 px above and below it).
    assert_eq!(m.title, 31);
    assert_eq!((m.radius, m.radius_bottom), (3.0, 0.0));
    assert_eq!(clip(Look::Full, &m, Size::new(400, 300)).unwrap().radii, [0.0; 4]);
    let tiled = clip(Look::Border, &m, Size::new(400, 300)).unwrap();
    assert_eq!(tiled.radii, [1.0, 1.0, 0.0, 0.0]);
    assert_eq!(m.corner(), m.reach + 3, "the corner zones reach past the larger radius");
    // A title bar height of the person's own wins over the look's.
    assert_eq!(Metrics::with(&planum, 40, 11.0).title, 40);
    let rounder = FrameSizes {
        radius_bottom: 20.0,
        ..planum
    };
    assert_eq!(Metrics::with(&rounder, TITLE_HEIGHT, 11.0).corner(), m.reach + 20);
}

#[test]
fn button_layouts_parse() {
    assert_eq!(
        ButtonLayout::parse(":minimize,maximize,close").unwrap(),
        ButtonLayout::default()
    );
    let l = ButtonLayout::parse("close:maximize").unwrap();
    assert_eq!(l.left, [Button::Close]);
    assert_eq!(l.right, [Button::Maximize]);
    assert_eq!(ButtonLayout::parse("close").unwrap().right, [Button::Close]);
    assert!(ButtonLayout::parse("close,close").is_err());
    assert!(ButtonLayout::parse("shade").is_err());
    assert!(ButtonLayout::parse("").unwrap().right.is_empty());
}

#[test]
fn buttons_sit_in_the_title_bar() {
    let m = m();
    let layout = ButtonLayout::default();
    let placed = buttons(Look::Full, &m, &layout, 404);
    assert_eq!(placed.len(), 3);
    let (close, r) = placed[0];
    assert_eq!(close, Button::Close, "the last one written is outermost");
    // 8 reach, 404 wide, a margin of (32 - 24) / 2 + 2 = 6 from the side.
    assert_eq!(r, IRect::new(8 + 404 - 6 - 24, 8 + 4, 24, 24));
    assert_eq!(placed[1].0, Button::Maximize);
    assert_eq!(placed[1].1.x, r.x - 28);
    assert!(buttons(Look::Border, &m, &layout, 404).is_empty());

    // A narrow bar keeps the outermost buttons.
    let narrow = buttons(Look::Full, &m, &layout, 70);
    assert_eq!(narrow.iter().map(|(b, _)| *b).collect::<Vec<_>>(), [Button::Close]);

    let (t0, t1) = title_span(Look::Full, &m, &layout, 404);
    assert!(t0 < t1 && t1 < placed[2].1.x);
}

#[test]
fn hit_zones() {
    let m = m();
    let layout = ButtonLayout::default();
    let inner = Size::new(400, 300);
    let at = |x: f64, y: f64| hit(Look::Full, &m, &layout, inner, x, y);
    // Surface: 420 × 350; content at (10, 40).
    assert_eq!(at(200.0, 200.0), Hit::Content);
    assert_eq!(at(150.0, 20.0), Hit::Title);
    assert_eq!(at(150.0, 9.0), Hit::Edge(edges::TOP), "the top 3 px of the bar resize");
    assert_eq!(at(150.0, 12.0), Hit::Title);
    assert_eq!(at(3.0, 200.0), Hit::Edge(edges::LEFT));
    assert_eq!(at(9.0, 200.0), Hit::Edge(edges::LEFT), "the border too");
    assert_eq!(at(415.0, 200.0), Hit::Edge(edges::RIGHT));
    assert_eq!(at(200.0, 346.0), Hit::Edge(edges::BOTTOM));
    assert_eq!(at(2.0, 2.0), Hit::Edge(edges::LEFT | edges::TOP));
    assert_eq!(at(418.0, 348.0), Hit::Edge(edges::RIGHT | edges::BOTTOM));
    assert_eq!(at(5.0, 340.0), Hit::Edge(edges::LEFT | edges::BOTTOM));
    assert_eq!(at(-1.0, 10.0), Hit::Nothing);
    assert_eq!(at(420.0, 10.0), Hit::Nothing);

    let (cx, cy) = button_centre(Look::Full, &m, &layout, inner, Button::Close).unwrap();
    // In content coordinates: above the content (negative y), at its right.
    assert_eq!((cx, cy), (404.0 - 6.0 - 12.0 - 2.0, -16.0));
    assert_eq!(at(cx + 10.0, cy + 40.0), Hit::Button(Button::Close));
    let (mx, my) = button_centre(Look::Full, &m, &layout, inner, Button::Maximize).unwrap();
    assert_eq!(at(mx + 10.0, my + 40.0), Hit::Button(Button::Maximize));
    assert!(button_centre(Look::Border, &m, &layout, inner, Button::Close).is_none());

    // A border frame: edges all round, nothing else.
    let b = |x: f64, y: f64| hit(Look::Border, &m, &layout, inner, x, y);
    assert_eq!(b(200.0, 4.0), Hit::Edge(edges::TOP));
    assert_eq!(b(200.0, 9.5), Hit::Edge(edges::TOP));
    assert_eq!(b(200.0, 150.0), Hit::Content);
    // No frame: nothing but the content.
    assert_eq!(hit(Look::None, &m, &layout, inner, 5.0, 5.0), Hit::Content);
}
