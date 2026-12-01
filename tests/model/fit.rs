//! Tiled windows that keep another size than their slot's, and modal
//! dialogs.

use metator::geom::{IRect, Size};
use metator::model::{Input, Mode, WindowInfo, centred_in_slot};

use super::{add, model, rect, w};

#[test]
fn a_window_smaller_than_its_slot_is_centred_in_it() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    let slot = rect(&model.targets(), 1);
    assert_eq!(slot, IRect::new(8, 8, 948, 1064));
    // A dialog that keeps its own size (zenity's 322 × 226).
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(322, 226),
    });
    let targets = model.targets();
    let at = rect(&targets, 1);
    assert_eq!((at.x, at.y), (8 + (948 - 322) / 2, 8 + (1064 - 226) / 2));
    assert_eq!(at.size(), slot.size(), "it is still proposed its slot");
    assert_eq!(targets.windows[&w(1)].clip, None);
    // What is drawn there is what hit testing finds.
    assert_eq!(model.shown_rect(w(1)), Some(IRect::new(at.x, at.y, 322, 226)));

    // A terminal a few pixels short in one dimension: centred in that one.
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(948, 1060),
    });
    assert_eq!(rect(&model.targets(), 1), IRect::new(8, 10, 948, 1064));
}

#[test]
fn a_window_larger_than_its_slot_is_clipped_to_it() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    // Window 1 keeps a minimum width wider than its column.
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(1200, 900),
    });
    let targets = model.targets();
    // Not shifted left past its slot; centred where it is smaller (height).
    assert_eq!(rect(&targets, 1), IRect::new(8, 8 + (1064 - 900) / 2, 948, 1064));
    assert_eq!(targets.windows[&w(1)].clip, Some(Size::new(948, 900)));
    // Taking its slot's size again lifts the clip.
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(948, 1064),
    });
    assert_eq!(model.targets().windows[&w(1)].clip, None);
}

#[test]
fn free_windows_are_neither_centred_nor_clipped() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    let before = rect(&model.targets(), 1);
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(300, 200),
    });
    let targets = model.targets();
    assert_eq!((rect(&targets, 1).x, rect(&targets, 1).y), (before.x, before.y));
    assert_eq!(targets.windows[&w(1)].clip, None);
}

#[test]
fn centring_keeps_the_slot_without_a_size() {
    let slot = IRect::new(10, 20, 300, 400);
    assert_eq!(centred_in_slot(slot, None), slot);
    assert_eq!(centred_in_slot(slot, Some(Size::new(500, 500))), slot);
    assert_eq!(
        centred_in_slot(slot, Some(Size::new(100, 400))),
        IRect::new(110, 20, 300, 400)
    );
}

fn dialog(parent: u64, modal: bool) -> WindowInfo {
    WindowInfo {
        parent: Some(w(parent)),
        modal,
        ..WindowInfo::default()
    }
}

#[test]
fn a_modal_dialog_keeps_the_focus_from_its_parent() {
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    add(&mut model, 2);
    model.apply(Input::WindowOpened {
        id: w(3),
        info: dialog(1, true),
    });
    assert_eq!(model.focus(), Some(w(3)));
    // Focus elsewhere, then a click on the parent: the dialog gets it.
    model.apply(Input::WindowClicked { id: w(2) });
    assert_eq!(model.focus(), Some(w(2)));
    model.apply(Input::WindowClicked { id: w(1) });
    assert_eq!(model.focus(), Some(w(3)), "the parent hands focus to its modal dialog");
    let targets = model.targets();
    let at = |id| targets.stack.iter().position(|x| *x == w(id)).unwrap();
    assert!(at(3) > at(1), "the dialog stays above its parent");

    // No longer modal (or gone): the parent takes focus again.
    model.apply(Input::WindowInfo {
        id: w(3),
        info: dialog(1, false),
    });
    model.apply(Input::WindowClicked { id: w(1) });
    assert_eq!(model.focus(), Some(w(1)));
}

#[test]
fn a_dialog_that_is_not_modal_lets_its_parent_have_focus() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    model.apply(Input::WindowOpened {
        id: w(2),
        info: dialog(1, false),
    });
    model.apply(Input::WindowClicked { id: w(1) });
    assert_eq!(model.focus(), Some(w(1)));
}

#[test]
fn a_small_window_stays_where_it_is_when_it_leaves_the_layout() {
    use metator::model::Command;
    let mut model = model(Mode::Scrolling);
    add(&mut model, 1);
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(322, 226),
    });
    model.targets();
    let shown = model.shown_rect(w(1)).unwrap();
    // To stacking: it stays where it was shown, not at its slot's corner.
    super::toggle_stacking(&mut model);
    assert_eq!(rect(&model.targets(), 1), shown);
    // Floated in tiling mode, likewise.
    let mut model = super::model(Mode::Scrolling);
    add(&mut model, 1);
    model.apply(Input::WindowResized {
        id: w(1),
        size: Size::new(322, 226),
    });
    model.targets();
    let shown = model.shown_rect(w(1)).unwrap();
    model.apply(Input::Command(Command::ToggleFloating));
    assert_eq!(rect(&model.targets(), 1), shown);
}
