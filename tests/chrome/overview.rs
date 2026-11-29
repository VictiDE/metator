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
    assert_eq!(o.press(centre(second)), Outcome::Pick(WindowId(2)));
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
