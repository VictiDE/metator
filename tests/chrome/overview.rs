use metator::chrome::keys::Key;
use metator::chrome::overview::{Item, MAX_WINDOWS, Metrics, Outcome, Overview, layout};
use metator::geom::{IRect, PointF, Size};
use metator::model::WindowId;

const AREA: IRect = IRect::new(0, 32, 1280, 688);

fn items(sizes: &[(i32, i32)]) -> Vec<Item> {
    sizes
        .iter()
        .enumerate()
        .map(|(i, &(w, h))| Item {
            window: WindowId(i as u64 + 1),
            size: Size::new(w, h),
        })
        .collect()
}

#[test]
fn windows_get_cells_that_do_not_overlap_and_stay_inside() {
    let m = Metrics::default();
    for n in 1..=9 {
        let g = layout(AREA, &items(&vec![(628, 672); n]), 2, &m);
        assert_eq!(g.cells.len(), n);
        for (i, a) in g.cells.iter().enumerate() {
            assert!(AREA.contains_rect(a.rect), "{n}: {a:?} inside");
            assert!(a.rect.y >= AREA.y + m.strip, "{n}: below the strip");
            assert!(a.scale > 0.0 && a.scale <= 1.0);
            // The scaled box has the window's proportions.
            let ratio = f64::from(a.rect.w) / f64::from(a.rect.h);
            assert!((ratio - 628.0 / 672.0).abs() < 0.02, "{n}: {ratio}");
            for b in &g.cells[i + 1..] {
                assert!(!a.rect.intersects(b.rect), "{n}: {a:?} and {b:?}");
                assert!(!a.label.intersects(b.rect));
            }
        }
    }
}

#[test]
fn two_side_by_side_windows_stay_side_by_side() {
    let g = layout(AREA, &items(&[(628, 672), (628, 672)]), 2, &Metrics::default());
    assert_eq!(g.columns, 2);
    assert_eq!(g.cells[0].rect.y, g.cells[1].rect.y);
    assert!(g.cells[0].rect.right() < g.cells[1].rect.x);
}

#[test]
fn small_windows_are_not_enlarged() {
    let g = layout(AREA, &items(&[(200, 100)]), 1, &Metrics::default());
    assert_eq!(g.cells[0].scale, 1.0);
    assert_eq!(g.cells[0].rect.size(), Size::new(200, 100));
}

#[test]
fn the_strip_has_one_pill_per_workspace() {
    let m = Metrics::default();
    let g = layout(AREA, &items(&[(400, 300)]), 3, &m);
    assert_eq!(g.strip.len(), 3);
    assert!(g.strip.iter().all(|r| r.y >= AREA.y && r.bottom() <= AREA.y + m.strip));
    assert!(g.strip[0].right() < g.strip[1].x);
    // Centred.
    let mid = (g.strip[0].x + g.strip[2].right()) / 2;
    assert!((mid - (AREA.x + AREA.w / 2)).abs() <= 1);
    assert_eq!(layout(AREA, &[], 12, &m).strip.len(), 10, "at most ten");
}

#[test]
fn at_most_so_many_windows() {
    let g = layout(AREA, &items(&vec![(300, 200); 30]), 1, &Metrics::default());
    assert_eq!(g.cells.len(), MAX_WINDOWS);
}

#[test]
fn keys_move_the_selection_and_pick() {
    let mut o = Overview::default();
    assert_eq!(o.key(Key::Return), Outcome::None, "closed");
    let g = layout(AREA, &items(&[(600, 400); 4]), 2, &Metrics::default());
    assert_eq!(g.columns, 2);
    o.open(g, Some(WindowId(2)));
    assert_eq!(o.selected, 1, "the focused window");
    assert_eq!(o.key(Key::Down), Outcome::Changed);
    assert_eq!(o.selected, 3);
    assert_eq!(o.key(Key::Down), Outcome::None, "nothing below");
    assert_eq!(o.key(Key::Left), Outcome::Changed);
    assert_eq!(o.key(Key::Up), Outcome::Changed);
    assert_eq!(o.selected, 0);
    assert_eq!(o.key(Key::End), Outcome::Changed);
    assert_eq!(o.key(Key::Return), Outcome::Pick(WindowId(4)));
    assert_eq!(o.key(Key::Digit(2)), Outcome::Workspace(1));
    assert_eq!(o.key(Key::Escape), Outcome::Leave);
}

#[test]
fn the_pointer_hovers_and_picks() {
    let mut o = Overview::default();
    let g = layout(AREA, &items(&[(600, 400), (600, 400)]), 2, &Metrics::default());
    let second = g.cells[1].rect;
    let pill = g.strip[1];
    o.open(g, None);
    let centre = |r: IRect| PointF::new(f64::from(r.x + r.w / 2), f64::from(r.y + r.h / 2));
    assert_eq!(o.pointer(centre(second)), Outcome::Changed);
    assert_eq!(o.hovered, Some(1));
    assert_eq!(o.selected, 1);
    assert_eq!(o.pointer(centre(second)), Outcome::None);
    // A click: picked when the button comes up where it went down.
    assert_eq!(o.press(centre(second)), Outcome::Changed);
    assert_eq!(o.release(centre(second)), Outcome::Pick(WindowId(2)));
    assert_eq!(o.press(centre(pill)), Outcome::Workspace(1));
    assert_eq!(o.press(PointF::new(2.0, 700.0)), Outcome::Leave, "empty space leaves");
}

#[test]
fn a_new_layout_keeps_the_selection_on_its_window() {
    let m = Metrics::default();
    let mut o = Overview::default();
    o.open(
        layout(AREA, &items(&[(600, 400), (600, 400), (600, 400)]), 1, &m),
        Some(WindowId(3)),
    );
    assert_eq!(o.selected, 2);
    // Window 1 closed.
    let rest: Vec<Item> = items(&[(600, 400), (600, 400), (600, 400)])
        .into_iter()
        .skip(1)
        .collect();
    o.relayout(layout(AREA, &rest, 1, &m));
    assert_eq!(o.selected_window(), Some(WindowId(3)));
    o.close();
    assert!(!o.open);
}

#[test]
fn a_window_dragged_onto_the_strip_moves_to_that_workspace() {
    let mut o = Overview::default();
    let g = layout(AREA, &items(&[(600, 400), (600, 400)]), 3, &Metrics::default());
    let first = g.cells[0].rect;
    let pill = g.strip[2];
    o.open(g, None);
    let centre = |r: IRect| PointF::new(f64::from(r.x + r.w / 2), f64::from(r.y + r.h / 2));
    let from = centre(first);
    o.press(from);
    // A few pixels: still a click.
    assert_eq!(o.pointer(PointF::new(from.x + 3.0, from.y)), Outcome::None);
    assert!(!o.drag.unwrap().moving);
    // Further: it follows the pointer.
    assert_eq!(o.pointer(PointF::new(from.x + 50.0, from.y - 20.0)), Outcome::Changed);
    assert_eq!(o.drag.unwrap().offset(), (50.0, -20.0));
    assert_eq!(o.drag.unwrap().over, None);
    assert_eq!(o.pointer(centre(pill)), Outcome::Changed);
    assert_eq!(o.drag.unwrap().over, Some(2), "the strip's third workspace is lit");
    assert_eq!(o.release(centre(pill)), Outcome::MoveTo(WindowId(1), 2));
    assert_eq!(o.drag, None);

    // Dropped anywhere else: back to its cell, nothing picked.
    o.press(from);
    o.pointer(PointF::new(from.x + 200.0, from.y + 100.0));
    assert_eq!(o.release(PointF::new(from.x + 200.0, from.y + 100.0)), Outcome::Changed);
    assert!(o.open);
}

#[test]
fn a_middle_click_or_delete_closes_a_window() {
    let mut o = Overview::default();
    let g = layout(AREA, &items(&[(600, 400), (600, 400)]), 1, &Metrics::default());
    let second = g.cells[1].rect;
    o.open(g, Some(WindowId(1)));
    let at = PointF::new(f64::from(second.x + 10), f64::from(second.y + 10));
    assert_eq!(o.close_at(at), Outcome::Close(WindowId(2)));
    assert_eq!(o.close_at(PointF::new(2.0, 700.0)), Outcome::None);
    assert_eq!(o.key(Key::Delete), Outcome::Close(WindowId(1)), "the selected one");
}

#[test]
fn typing_filters_and_escape_clears_before_it_leaves() {
    use metator::chrome::overview::matches;
    assert!(matches("", "anything", ""));
    assert!(matches("FIRE", "Mozilla Firefox", "firefox"));
    assert!(matches("foot", "~", "foot"));
    assert!(!matches("calc", "~", "foot"));

    let mut o = Overview::default();
    o.open(layout(AREA, &items(&[(600, 400)]), 2, &Metrics::default()), None);
    // Digits show a workspace while nothing is typed; then they are text.
    assert!(o.takes(Key::Digit(2)));
    assert_eq!(o.text("f"), Outcome::Changed);
    assert_eq!(o.text("\u{8}"), Outcome::None, "no control characters");
    assert!(!o.takes(Key::Digit(2)) && !o.takes(Key::Space));
    assert_eq!(o.text("2"), Outcome::Changed);
    assert_eq!(o.filter, "f2");
    assert_eq!(o.key(Key::Backspace), Outcome::Changed);
    assert_eq!(o.filter, "f");
    assert_eq!(o.key(Key::Escape), Outcome::Changed, "the filter goes first");
    assert_eq!(o.filter, "");
    assert_eq!(o.key(Key::Backspace), Outcome::None);
    assert_eq!(o.key(Key::Escape), Outcome::Leave);
}

/// The text the overview is typed with is what scaena makes from the
/// compositor's keymap (`Stage::key`, through `pleamar::embed::Keys` as the
/// stage's host has it): a dead key composes with the letter after it, a
/// non-Latin layout types its own letters, Shift its capitals.
#[test]
fn keys_make_composed_text_with_the_keymap() {
    use pleamar::embed::{KeyState, Keys};
    const KEY_A: u32 = 30;
    const KEY_E: u32 = 18;
    const KEY_1: u32 = 2;
    const KEY_ESC: u32 = 1;
    const KEY_APOSTROPHE: u32 = 40;
    let keys = Keys::default();
    if keys.keymap_names("us", "intl", None).is_err() {
        crate::skip::skipped(format_args!("no xkb data here: skipped"));
        return;
    }
    let mut o = Overview::default();
    o.open(layout(AREA, &items(&[(600, 400)]), 2, &Metrics::default()), None);
    fn press(keys: &Keys, o: &mut Overview, code: u32) -> pleamar::embed::Typed {
        let t = keys.translate(code, KeyState::Pressed).expect("a keymap");
        let _ = keys.translate(code, KeyState::Released);
        if let Some(text) = &t.text {
            o.text(text);
        }
        t
    }
    // ' then e: é, one letter; the dead key alone types nothing.
    let dead = press(&keys, &mut o, KEY_APOSTROPHE);
    assert!(dead.composing && dead.text.is_none(), "{dead:?}");
    assert_eq!(press(&keys, &mut o, KEY_E).text.as_deref(), Some("é"));
    assert_eq!(press(&keys, &mut o, KEY_A).text.as_deref(), Some("a"));
    assert_eq!(press(&keys, &mut o, KEY_1).text.as_deref(), Some("1"));
    assert_eq!(press(&keys, &mut o, KEY_ESC).text, None, "no text for Escape");
    keys.modifiers(1, 0, 0, 0);
    assert_eq!(press(&keys, &mut o, KEY_A).text.as_deref(), Some("A"), "with Shift");
    keys.modifiers(0, 0, 0, 0);
    assert_eq!(o.filter, "éa1A");
    // A non-Latin layout: д, о, м on L, J, V.
    keys.keymap_names("ru", "", None).expect("the ru layout");
    for code in [38, 36, 47] {
        press(&keys, &mut o, code);
    }
    assert_eq!(o.filter, "éa1Aдом");
}

#[test]
fn opened_for_programs_it_takes_their_app_ids_exactly() {
    use metator::chrome::overview::of_apps;
    let apps = ["org.gnome.Nautilus".to_owned(), "nautilus".to_owned()];
    assert!(of_apps(&apps, Some("nautilus")));
    assert!(of_apps(&apps, Some("org.gnome.Nautilus")));
    assert!(!of_apps(&apps, Some("Nautilus")), "exactly, as the shell reads them");
    assert!(!of_apps(&apps, Some("org.gnome")));
    assert!(!of_apps(&apps, None), "a window without an app id is no program's");
    assert!(
        of_apps(&[], Some("foot")) && of_apps(&[], None),
        "for none: every window"
    );
    // Leaving forgets the programs.
    let mut o = Overview {
        apps: apps.to_vec(),
        label: "Files".into(),
        ..Overview::default()
    };
    o.close();
    assert!(o.apps.is_empty() && o.label.is_empty());
}
