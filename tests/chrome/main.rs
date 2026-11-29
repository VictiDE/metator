//! What metator draws, as plain data: frame geometry (insets, inner and
//! outer boxes, where the decoration goes, clips, buttons, hit zones), the
//! switcher's and the overview's state machines and layouts, the menu's
//! card. No compositor needed.

mod geometry;
mod lookup;
mod overview;
mod switcher;
