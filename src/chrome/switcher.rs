//! The window switcher's state (Alt+Tab), as plain data.
//!
//! The binding that opens it (`switcher-next`, Alt+Tab by default) opens it
//! with the windows of the focused output's shown workspace in focus-history
//! order and the one before the focused window selected; pressed again it
//! moves on (`switcher-previous` moves back). Releasing the binding's
//! modifiers commits: the selected window gets focus. Escape cancels, Return
//! commits, a click on a row picks it. A binding without modifiers stays
//! open until one of those.

use super::keys::Key;
use crate::geom::{IRect, Size};
use crate::model::WindowId;

/// One window in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub window: WindowId,
    pub title: String,
    pub app_id: String,
    pub minimized: bool,
}

/// What a step of the switcher asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing changed.
    None,
    /// It opened, or the selection or the list changed: redraw.
    Changed,
    /// Done: focus this window.
    Commit(WindowId),
    /// Done, nothing changes.
    Cancel,
}

#[derive(Debug, Clone, PartialEq)]
struct Open {
    entries: Vec<Entry>,
    selected: usize,
    /// Modifiers that keep it open while any of them is held.
    hold: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Switcher {
    open: Option<Open>,
}

impl Switcher {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn entries(&self) -> &[Entry] {
        self.open.as_ref().map_or(&[], |o| &o.entries)
    }

    pub fn selected(&self) -> Option<usize> {
        self.open.as_ref().map(|o| o.selected)
    }

    /// The binding was pressed: opens with `entries` (only asked for when
    /// it is not open) or moves the selection. `hold` is the binding's
    /// modifier mask. With nothing to switch to it stays closed.
    pub fn step(&mut self, entries: impl FnOnce() -> Vec<Entry>, forward: bool, hold: u32) -> Outcome {
        match &mut self.open {
            Some(open) => {
                let n = open.entries.len();
                open.selected = if forward { (open.selected + 1) % n } else { (open.selected + n - 1) % n };
                Outcome::Changed
            }
            None => {
                let entries = entries();
                if entries.is_empty() {
                    return Outcome::None;
                }
                let n = entries.len();
                let selected = match (forward, n) {
                    (_, 1) => 0,
                    (true, _) => 1,
                    (false, _) => n - 1,
                };
                self.open = Some(Open { entries, selected, hold });
                Outcome::Changed
            }
        }
    }

    /// The modifiers now held (`wl_keyboard.modifiers`, depressed). With
    /// none of the binding's modifiers held any more, it commits.
    pub fn modifiers(&mut self, depressed: u32) -> Outcome {
        match &self.open {
            Some(open) if open.hold != 0 && depressed & open.hold == 0 => self.commit(),
            _ => Outcome::None,
        }
    }

    /// A key pressed while the switcher has the keyboard.
    pub fn key(&mut self, key: Key, shift: bool) -> Outcome {
        let Some(open) = &mut self.open else {
            return Outcome::None;
        };
        let n = open.entries.len();
        match key {
            Key::Escape => self.cancel(),
            Key::Return | Key::Space => self.commit(),
            Key::Tab if shift => {
                open.selected = (open.selected + n - 1) % n;
                Outcome::Changed
            }
            Key::Tab | Key::Right | Key::Down => {
                open.selected = (open.selected + 1) % n;
                Outcome::Changed
            }
            Key::Left | Key::Up => {
                open.selected = (open.selected + n - 1) % n;
                Outcome::Changed
            }
            Key::Home => {
                open.selected = 0;
                Outcome::Changed
            }
            Key::End => {
                open.selected = n - 1;
                Outcome::Changed
            }
            Key::Digit(_) => Outcome::None,
        }
    }

    /// A row was clicked: that one is chosen.
    pub fn pick(&mut self, index: usize) -> Outcome {
        match &mut self.open {
            Some(open) if index < open.entries.len() => {
                open.selected = index;
                self.commit()
            }
            _ => Outcome::None,
        }
    }

    /// Hovered: the selection follows the pointer.
    pub fn hover(&mut self, index: usize) -> Outcome {
        match &mut self.open {
            Some(open) if index < open.entries.len() && open.selected != index => {
                open.selected = index;
                Outcome::Changed
            }
            _ => Outcome::None,
        }
    }

    pub fn commit(&mut self) -> Outcome {
        match self.open.take() {
            Some(open) => Outcome::Commit(open.entries[open.selected].window),
            None => Outcome::None,
        }
    }

    pub fn cancel(&mut self) -> Outcome {
        match self.open.take() {
            Some(_) => Outcome::Cancel,
            None => Outcome::None,
        }
    }

    /// Windows that went away leave the list; an empty list closes it.
    pub fn retain(&mut self, alive: impl Fn(WindowId) -> bool) -> Outcome {
        let Some(open) = &mut self.open else {
            return Outcome::None;
        };
        let before = open.entries.len();
        let chosen = open.entries[open.selected].window;
        open.entries.retain(|e| alive(e.window));
        if open.entries.is_empty() {
            self.open = None;
            return Outcome::Cancel;
        }
        if open.entries.len() == before {
            return Outcome::None;
        }
        open.selected = open
            .entries
            .iter()
            .position(|e| e.window == chosen)
            .unwrap_or(open.selected.min(open.entries.len() - 1));
        Outcome::Changed
    }
}

/// The order the switcher lists a workspace's windows in: the most recently
/// focused first (`history` has the most recent last), then the windows that
/// never had focus, in the order they arrived.
pub fn order(history: &[WindowId], windows: &[WindowId]) -> Vec<WindowId> {
    let mut out: Vec<WindowId> = history.iter().rev().filter(|w| windows.contains(w)).copied().collect();
    out.extend(windows.iter().filter(|w| !history.contains(w)));
    out
}

/// The corner radius of a thumbnail.
pub const THUMB_RADIUS: f64 = 4.0;

/// Where the live thumbnail of row `row` (among those shown) of a switcher
/// card at `card_rect` goes, for content of `content` size: inside the
/// square `wm/switcher/switcher.scn` keeps for the row's icon (a side of
/// the row's height less 20, `space_2` = 8 in from the card's padding),
/// keeping the window's proportions, centred in it.
pub fn thumbnail(card: &super::menu::Card, card_rect: IRect, row: usize, content: Size) -> IRect {
    let side = (card.row - 20).max(1);
    let x = card_rect.x + card.pad + 8;
    let y = card_rect.y + card.pad + row as i32 * card.row + (card.row - side) / 2;
    let scale = (f64::from(side) / f64::from(content.w.max(1))).min(f64::from(side) / f64::from(content.h.max(1)));
    let w = ((f64::from(content.w) * scale).round() as i32).max(1);
    let h = ((f64::from(content.h) * scale).round() as i32).max(1);
    IRect::new(x + (side - w) / 2, y + (side - h) / 2, w, h)
}
