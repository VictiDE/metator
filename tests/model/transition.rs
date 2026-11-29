//! Switching between tiling and stacking, and floating single windows.

use metator::geom::{IRect, Size};
use metator::layout::Direction;
use metator::model::{Command, Input, Mode};

use super::{add, command, model, rect, w};

const W1_SLOT_OFF: IRect = IRect::new(-948, 8, 948, 1064);
const LEFT: IRect = IRect::new(8, 8, 948, 1064);
const RIGHT: IRect = IRect::new(964, 8, 948, 1064);
const OFF_RIGHT: IRect = IRect::new(1920, 8, 948, 1064);

#[test]
fn to_stacking_keeps_visible_windows_and_gathers_the_others() {
    let mut model = model(Mode::Tiling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    let tiled = model.targets();
    assert_eq!(rect(&tiled, 1), W1_SLOT_OFF);
    assert_eq!(rect(&tiled, 2), LEFT);
    assert_eq!(rect(&tiled, 3), RIGHT);

    command(&mut model, Command::ToggleMode);
    assert_eq!(model.mode(), Mode::Stacking);
    let free = model.targets();
    // On screen: same place, same size.
    assert_eq!(rect(&free, 2), LEFT);
    assert_eq!(rect(&free, 3), RIGHT);
    // Off screen: same size, centred.
    assert_eq!(rect(&free, 1), IRect::new(486, 8, 948, 1064));
    assert!(free.windows.values().all(|t| !t.tiled && t.visible));
    assert_eq!(free.focus, Some(w(3)));
    assert_eq!(free.stack, [w(1), w(2), w(3)]);
}

#[test]
fn to_tiling_returns_to_the_slots_and_free_geometry_is_remembered() {
    let mut model = model(Mode::Tiling);
    for n in 1..=3 {
        add(&mut model, n);
    }
    model.targets();
    command(&mut model, Command::ToggleMode);
    model.targets();

    command(&mut model, Command::ToggleMode);
    assert_eq!(model.mode(), Mode::Tiling);
    let tiled = model.targets();
    assert_eq!(rect(&tiled, 1), W1_SLOT_OFF);
    assert_eq!(rect(&tiled, 2), LEFT);
    assert_eq!(rect(&tiled, 3), RIGHT);
    assert!(tiled.windows.values().all(|t| t.tiled));

    // Scroll the strip to the other end, so every slot changes.
    command(&mut model, Command::Focus(Direction::Left));
    command(&mut model, Command::Focus(Direction::Left));
    let tiled = model.targets();
    assert_eq!(rect(&tiled, 1), LEFT);
    assert_eq!(rect(&tiled, 2), RIGHT);
    assert_eq!(rect(&tiled, 3), OFF_RIGHT);

    // Stacking again: everything goes back where it was the first time.
    command(&mut model, Command::ToggleMode);
    let free = model.targets();
    assert_eq!(rect(&free, 1), IRect::new(486, 8, 948, 1064));
    assert_eq!(rect(&free, 2), LEFT);
    assert_eq!(rect(&free, 3), RIGHT);
    // Focus stays, and the focused window comes to the top.
    assert_eq!(free.focus, Some(w(1)));
    assert_eq!(free.stack.last(), Some(&w(1)));
}

#[test]
fn a_free_window_keeps_the_size_it_chose() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    add(&mut model, 2);
    model.targets();
    command(&mut model, Command::ToggleMode);
    model.apply(Input::WindowResized {
        id: w(2),
        size: Size::new(940, 1060),
    });
    assert_eq!(rect(&model.targets(), 2), IRect::new(964, 8, 940, 1060));

    command(&mut model, Command::ToggleMode);
    // Tiled: proposed the slot again, and centred in it until it takes it.
    let back = rect(&model.targets(), 2);
    assert_eq!(back.size(), RIGHT.size(), "tiled: the slot again");
    assert_eq!((back.x, back.y), (RIGHT.x + 4, RIGHT.y + 2));

    // A size reported while tiled does not change the free geometry.
    model.apply(Input::WindowResized {
        id: w(2),
        size: Size::new(944, 1064),
    });
    command(&mut model, Command::ToggleMode);
    assert_eq!(rect(&model.targets(), 2), IRect::new(964, 8, 940, 1060));
}

#[test]
fn new_windows_in_stacking_mode_get_a_slot_for_later() {
    let mut model = model(Mode::Stacking);
    add(&mut model, 1);
    add(&mut model, 2);
    let free = model.targets();
    assert_eq!(rect(&free, 1), IRect::new(480, 135, 960, 810));
    assert_eq!(rect(&free, 2), IRect::new(512, 167, 960, 810));

    command(&mut model, Command::ToggleMode);
    let tiled = model.targets();
    assert_eq!(rect(&tiled, 1), LEFT);
    assert_eq!(rect(&tiled, 2), RIGHT);
}

#[test]
fn a_floating_window_leaves_the_layout_and_stays_above_it() {
    let mut model = model(Mode::Tiling);
    add(&mut model, 1);
    add(&mut model, 2);
    model.targets();

    command(&mut model, Command::ToggleFloating);
    let targets = model.targets();
    assert!(model.window(w(2)).unwrap().floating);
    assert_eq!(rect(&targets, 2), RIGHT, "it floats where it was");
    assert!(!targets.windows[&w(2)].tiled);
    assert_eq!(rect(&targets, 1), LEFT);
    assert!(targets.windows[&w(1)].tiled);
    assert_eq!(targets.stack, [w(1), w(2)]);

    // Focusing the tiled window does not put it above the floating one.
    command(&mut model, Command::Focus(Direction::Left));
    assert_eq!(model.focus(), Some(w(1)));
    assert_eq!(model.targets().stack, [w(1), w(2)]);

    // Back into the layout, next to the active column.
    model.apply(Input::WindowClicked { id: w(2) });
    command(&mut model, Command::ToggleFloating);
    let targets = model.targets();
    assert!(targets.windows[&w(2)].tiled);
    assert_eq!(rect(&targets, 1), LEFT);
    assert_eq!(rect(&targets, 2), RIGHT);
    assert_eq!(model.window(w(2)).unwrap().free, Some(RIGHT), "free geometry is kept");
}
