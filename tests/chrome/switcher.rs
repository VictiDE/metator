use metator::chrome::keys::{Key, mask};
use metator::chrome::menu::{self, Card, Item};
use metator::chrome::switcher::{Entry, Outcome, Switcher, order};
use metator::geom::{IRect, Point, Size};
use metator::model::WindowId;

fn entries(ids: &[u64]) -> Vec<Entry> {
    ids.iter()
        .map(|&i| Entry {
            window: WindowId(i),
            title: format!("window {i}"),
            app_id: format!("app{i}"),
            minimized: false,
        })
        .collect()
}

#[test]
fn the_list_is_in_focus_history_order() {
    let w = |i| WindowId(i);
    // History has the most recent last; never focused ones come after.
    assert_eq!(order(&[w(1), w(3), w(2)], &[w(1), w(2), w(3), w(4)]), [w(2), w(3), w(1), w(4)]);
    // Windows that left the workspace are not listed.
    assert_eq!(order(&[w(9), w(1)], &[w(1)]), [w(1)]);
}

#[test]
fn alt_tab_selects_the_previous_window_and_commits_on_release() {
    let mut s = Switcher::default();
    assert_eq!(s.step(|| entries(&[1, 2, 3]), true, mask::ALT), Outcome::Changed);
    assert!(s.is_open());
    assert_eq!(s.selected(), Some(1), "the window before the focused one");
    // Tab again, then once more: wraps round.
    s.step(Vec::new, true, mask::ALT);
    assert_eq!(s.selected(), Some(2));
    s.step(Vec::new, true, mask::ALT);
    assert_eq!(s.selected(), Some(0));
    // Shift+Tab goes back.
    s.step(Vec::new, false, mask::ALT);
    assert_eq!(s.selected(), Some(2));
    // Releasing Shift keeps it open; releasing Alt commits.
    assert_eq!(s.modifiers(mask::ALT), Outcome::None);
    assert_eq!(s.modifiers(0), Outcome::Commit(WindowId(3)));
    assert!(!s.is_open());
}

#[test]
fn a_quick_alt_tab_switches_to_the_previous_window() {
    let mut s = Switcher::default();
    s.step(|| entries(&[7, 8]), true, mask::ALT);
    assert_eq!(s.modifiers(0), Outcome::Commit(WindowId(8)));
}

#[test]
fn escape_cancels_and_return_commits() {
    let mut s = Switcher::default();
    s.step(|| entries(&[1, 2]), true, mask::ALT);
    assert_eq!(s.key(Key::Escape, false), Outcome::Cancel);
    assert!(!s.is_open());
    assert_eq!(s.modifiers(0), Outcome::None, "closed: nothing to commit");

    s.step(|| entries(&[1, 2, 3]), true, mask::ALT);
    assert_eq!(s.key(Key::Right, false), Outcome::Changed);
    assert_eq!(s.key(Key::Tab, true), Outcome::Changed);
    assert_eq!(s.selected(), Some(1));
    assert_eq!(s.key(Key::End, false), Outcome::Changed);
    assert_eq!(s.key(Key::Return, false), Outcome::Commit(WindowId(3)));
}

#[test]
fn backwards_first_opens_on_the_last() {
    let mut s = Switcher::default();
    s.step(|| entries(&[1, 2, 3]), false, mask::ALT);
    assert_eq!(s.selected(), Some(2));
}

#[test]
fn one_window_or_none() {
    let mut s = Switcher::default();
    assert_eq!(s.step(Vec::new, true, mask::ALT), Outcome::None, "nothing to switch to");
    assert!(!s.is_open());
    s.step(|| entries(&[5]), true, mask::ALT);
    assert_eq!(s.selected(), Some(0));
}

#[test]
fn a_binding_without_modifiers_waits_for_a_key() {
    let mut s = Switcher::default();
    s.step(|| entries(&[1, 2]), true, 0);
    assert_eq!(s.modifiers(0), Outcome::None);
    assert!(s.is_open());
    assert_eq!(s.pick(0), Outcome::Commit(WindowId(1)));
}

#[test]
fn hovering_selects_and_a_click_commits() {
    let mut s = Switcher::default();
    s.step(|| entries(&[1, 2, 3]), true, mask::ALT);
    assert_eq!(s.hover(2), Outcome::Changed);
    assert_eq!(s.hover(2), Outcome::None);
    assert_eq!(s.pick(9), Outcome::None, "past the list");
    assert_eq!(s.pick(0), Outcome::Commit(WindowId(1)));
}

#[test]
fn windows_that_close_leave_the_list() {
    let mut s = Switcher::default();
    s.step(|| entries(&[1, 2, 3]), true, mask::ALT);
    s.key(Key::Right, false);
    assert_eq!(s.selected(), Some(2));
    assert_eq!(s.retain(|w| w != WindowId(1)), Outcome::Changed);
    assert_eq!(s.entries().len(), 2);
    assert_eq!(s.selected(), Some(1), "the selection stays on window 3");
    assert_eq!(s.retain(|_| true), Outcome::None);
    assert_eq!(s.retain(|_| false), Outcome::Cancel);
    assert!(!s.is_open());
}

#[test]
fn the_menu_offers_what_applies() {
    assert_eq!(
        menu::items(false, false, true, false, true),
        [Item::Minimize, Item::Maximize, Item::Fullscreen, Item::Float, Item::WorkspaceDown, Item::Close]
    );
    assert_eq!(
        menu::items(true, true, false, true, false),
        [Item::Minimize, Item::Restore, Item::Fullscreen, Item::WorkspaceUp, Item::Close]
    );
    assert!(Item::Close.danger());
}

#[test]
fn cards_place_and_hit_test() {
    let card = Card::menu(11.0);
    assert_eq!(card.row, 15 + 16);
    let size = card.size(4);
    assert_eq!(size, Size::new(card.width, 2 * card.pad + 4 * card.row));
    assert_eq!(card.row_at(4, 10.0, f64::from(card.pad) + 1.0), Some(0));
    assert_eq!(card.row_at(4, 10.0, f64::from(card.pad + card.row) + 1.0), Some(1));
    assert_eq!(card.row_at(4, 10.0, 2.0), None, "the padding");
    assert_eq!(card.row_at(4, 10.0, f64::from(size.h) - 1.0), None);
    assert_eq!(card.row_at(4, -1.0, 20.0), None);
    // Kept inside the output.
    let area = IRect::new(0, 32, 1280, 688);
    assert_eq!(menu::place(Point::new(1200, 700), size, area).right(), 1280);
    assert_eq!(menu::place(Point::new(10, 40), size, area).origin(), Point::new(10, 40));
    // A long list scrolls to show the selection.
    assert_eq!(menu::first_shown(20, 5, 0), 0);
    assert_eq!(menu::first_shown(20, 5, 10), 8);
    assert_eq!(menu::first_shown(20, 5, 19), 15);
    assert_eq!(menu::first_shown(3, 5, 2), 0);
}

/// A row's thumbnail goes into the square the scene keeps for the row's
/// icon, with the window's proportions, centred.
#[test]
fn thumbnails_fit_the_icon_square() {
    use metator::chrome::menu::Card;
    use metator::chrome::switcher::thumbnail;
    use metator::geom::{IRect, Size};
    let card = Card::switcher(11.0);
    let rect = IRect::new(100, 200, card.width, card.size(3).h);
    let side = card.row - 20;
    let wide = thumbnail(&card, rect, 1, Size::new(1600, 900));
    assert_eq!(wide.w, side);
    assert!(wide.h < side && wide.h > 0);
    assert_eq!(wide.x, 100 + card.pad + 8);
    let square_y = 200 + card.pad + card.row + (card.row - side) / 2;
    assert_eq!(wide.y, square_y + (side - wide.h) / 2);
    let tall = thumbnail(&card, rect, 0, Size::new(300, 900));
    assert_eq!(tall.h, side);
    assert!(tall.w < side);
}
