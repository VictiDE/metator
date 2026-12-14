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
    assert_eq!(
        order(&[w(1), w(3), w(2)], &[w(1), w(2), w(3), w(4)]),
        [w(2), w(3), w(1), w(4)]
    );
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
    assert_eq!(s.pick(0), Outcome::Picked(WindowId(1)));
}

#[test]
fn hovering_selects_and_a_click_commits() {
    let mut s = Switcher::default();
    s.step(|| entries(&[1, 2, 3]), true, mask::ALT);
    assert_eq!(s.hover(2), Outcome::Changed);
    assert_eq!(s.hover(2), Outcome::None);
    assert_eq!(s.pick(9), Outcome::None, "past the list");
    assert_eq!(s.pick(0), Outcome::Picked(WindowId(1)));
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
        [
            Item::Minimize,
            Item::Maximize,
            Item::Fullscreen,
            Item::Float,
            Item::WorkspaceDown,
            Item::Close
        ]
    );
    assert_eq!(
        menu::items(true, true, false, true, false),
        [
            Item::Minimize,
            Item::Restore,
            Item::Fullscreen,
            Item::WorkspaceUp,
            Item::Close
        ]
    );
    assert!(Item::Close.danger());
}

#[test]
fn cards_place_and_hit_test() {
    let card = Card::menu(11.0);
    assert_eq!(card.row, 32);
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

/// A row's thumbnail goes into the box the scene keeps for it, as large as
/// fits with the window's proportions (a recognisable miniature), centred,
/// never larger than the window.
#[test]
fn thumbnails_fit_their_box() {
    use metator::chrome::menu::Card;
    use metator::chrome::sizes::SwitcherSizes;
    use metator::chrome::switcher::{fit, thumb_box};
    use metator::geom::{IRect, Size};
    let sizes = SwitcherSizes::default();
    let card = Card::switcher_with(&sizes, 11.0);
    let b = thumb_box(&sizes, 11.0, &card, 1);
    assert_eq!((b.w, b.h), (96, 60));
    assert_eq!(b.x, card.pad + 8);
    assert_eq!(b.y, card.pad + card.row + (card.row - 60) / 2);
    // A wide window fills the width, a tall one the height.
    let wide = fit(b, Size::new(1600, 900));
    assert_eq!(wide.w, 96);
    assert_eq!(wide.h, 54);
    assert_eq!(wide.y, b.y + 3);
    let tall = fit(b, Size::new(912, 1076));
    assert_eq!(tall.h, 60);
    assert_eq!(tall.w, 51);
    assert_eq!(tall.x, b.x + (96 - 51) / 2);
    // A small window keeps its size.
    assert_eq!(fit(b, Size::new(40, 20)), IRect::new(b.x + 28, b.y + 20, 40, 20));
    // Larger text, larger thumbnails.
    let big = thumb_box(&sizes, 22.0, &Card::switcher_with(&sizes, 22.0), 0);
    assert_eq!((big.w, big.h), (192, 120));
}

/// A look's row of cards (`sw_cards`): cards side by side with the gap
/// between, padding round them and a band for the title under them; as
/// many as fit across the output less 48 pixels on either side; a point
/// picks the card under it (not the gap); each card's picture box is at its
/// top, inset; everything grows with the text. Without the token, the list.
#[test]
fn a_row_of_cards_is_laid_out_across_the_output() {
    use metator::chrome::sizes::{Sizes, SwitcherSizes};
    use metator::chrome::stage::Kind;
    use metator::chrome::switcher::Layout;
    let list = Layout::new(&SwitcherSizes::default(), 11.0);
    assert!(list.cards.is_none());
    assert_eq!(
        list.size(3),
        Card::switcher_with(&SwitcherSizes::default(), 11.0).size(3)
    );

    let sizes = Sizes::read(|kind, name| match (kind, name) {
        (Kind::Switcher, "sw_cards") => Some(1.0),
        (Kind::Switcher, "sw_card_w") => Some(150.0),
        (Kind::Switcher, "sw_card_h") => Some(135.0),
        (Kind::Switcher, "sw_card_gap") => Some(8.0),
        (Kind::Switcher, "sw_card_inset") => Some(10.0),
        (Kind::Switcher, "sw_card_thumb_h") => Some(79.0),
        (Kind::Switcher, "sw_card_title") => Some(30.0),
        _ => None,
    })
    .switcher;
    assert!(sizes.cards);
    let row = Layout::new(&sizes, 11.0);
    let c = row.cards.expect("a row of cards");
    assert_eq!((c.w, c.h, c.gap, c.pad), (150, 135, 8, 8));
    assert_eq!(row.size(3), Size::new(2 * 8 + 3 * 150 + 2 * 8, 2 * 8 + 135 + 30));
    // 1920 wide: (1920 - 96 - 16 + 8) / 158 = 11 cards.
    assert_eq!(row.fit(IRect::new(0, 0, 1920, 1080)), 11);
    assert_eq!(row.fit(IRect::new(0, 0, 200, 1080)), 1, "at least one");
    assert_eq!(row.item_at(3, 8.0 + 10.0, 50.0), Some(0));
    assert_eq!(row.item_at(3, 8.0 + 158.0 + 1.0, 50.0), Some(1));
    assert_eq!(row.item_at(3, 8.0 + 152.0, 50.0), None, "the gap");
    assert_eq!(row.item_at(3, 8.0 + 2.0 * 158.0 + 10.0, 50.0), Some(2));
    assert_eq!(row.item_at(2, 8.0 + 2.0 * 158.0 + 10.0, 50.0), None, "past the last");
    assert_eq!(row.item_at(3, 20.0, 8.0 + 136.0), None, "the title's band");
    assert_eq!(
        row.thumb_box(&sizes, 11.0, 2),
        IRect::new(8 + 2 * 158 + 10, 18, 130, 79)
    );
    assert!(row.has_thumbs(&sizes));
    let big = Layout::new(&sizes, 22.0).cards.unwrap();
    assert_eq!((big.w, big.h, big.thumb_h), (300, 270, 158));
}

/// Each window's card or row, as the state says it.
#[test]
fn the_items_of_the_list_and_of_the_row() {
    use metator::chrome::sizes::{Sizes, SwitcherSizes};
    use metator::chrome::stage::Kind;
    use metator::chrome::switcher::Layout;
    let list = Layout::new(&SwitcherSizes::default(), 11.0);
    let l = list.list;
    assert_eq!(
        list.item_rect(2, 520),
        IRect::new(l.pad, l.pad + 2 * l.row, 520 - 2 * l.pad, l.row)
    );
    let sizes = Sizes::read(|kind, name| match (kind, name) {
        (Kind::Switcher, "sw_cards") => Some(1.0),
        _ => None,
    })
    .switcher;
    let row = Layout::new(&sizes, 11.0);
    let c = row.cards.unwrap();
    assert_eq!(row.item_rect(1, 0), IRect::new(c.pad + c.w + c.gap, c.pad, c.w, c.h));
    let (card, thumb) = (row.item_rect(1, 0), row.thumb_box(&sizes, 11.0, 1));
    assert!(thumb.x > card.x && thumb.y > card.y);
    assert!(thumb.x + thumb.w < card.x + card.w && thumb.y + thumb.h < card.y + card.h);
}
