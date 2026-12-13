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
use super::sizes::SwitcherSizes;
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
    /// Done: focus this window (chosen with the keys).
    Commit(WindowId),
    /// Done: focus this window, clicked.
    Picked(WindowId),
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
                open.selected = if forward {
                    (open.selected + 1) % n
                } else {
                    (open.selected + n - 1) % n
                };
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
                self.open = Some(Open {
                    entries,
                    selected,
                    hold,
                });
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
            Key::Digit(_) | Key::Backspace | Key::Delete => Outcome::None,
        }
    }

    /// A row was clicked: that one is chosen.
    pub fn pick(&mut self, index: usize) -> Outcome {
        match &mut self.open {
            Some(open) if index < open.entries.len() => {
                let window = open.entries[index].window;
                self.open = None;
                Outcome::Picked(window)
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

/// The box a row's live thumbnail is fitted into, in a card of `card`
/// sizes at `font_size`: `sw_thumb_w` × `sw_thumb_h` of
/// `wm/switcher/switcher.scn`, `sw_thumb_x` in from the card's padding,
/// centred on the row (relative to the card's top-left corner).
pub fn thumb_box(s: &SwitcherSizes, font_size: f64, card: &super::menu::Card, row: usize) -> IRect {
    let ui = super::sizes::ui(font_size);
    let (w, h) = ((s.thumb_w * ui).round() as i32, (s.thumb_h * ui).round() as i32);
    let x = card.pad + (s.thumb_x * ui).round() as i32;
    let y = card.pad + row as i32 * card.row + (card.row - h) / 2;
    IRect::new(x, y, w.max(1), h.max(1))
}

/// Where the live thumbnail of content of `content` size goes in a
/// thumbnail box: as large as fits, with the window's proportions, never
/// larger than the window, centred in the box.
pub fn fit(boxed: IRect, content: Size) -> IRect {
    let scale = (f64::from(boxed.w) / f64::from(content.w.max(1)))
        .min(f64::from(boxed.h) / f64::from(content.h.max(1)))
        .min(1.0);
    let w = ((f64::from(content.w) * scale).round() as i32).clamp(1, boxed.w.max(1));
    let h = ((f64::from(content.h) * scale).round() as i32).clamp(1, boxed.h.max(1));
    IRect::new(boxed.x + (boxed.w - w) / 2, boxed.y + (boxed.h - h) / 2, w, h)
}

/// The switcher's surface laid out: a column of rows (the list, `Card`) or
/// a row of cards (a look's `sw_cards`), at the user's font size. The
/// cards' sizes follow the text as the rows' do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub list: super::menu::Card,
    /// `None`: the list.
    pub cards: Option<Cards>,
}

/// A row of cards: each `w` × `h`, `gap` apart, `pad` round them, the live
/// picture's box `inset` in from a card's edges and `thumb_h` high, and a
/// band of `title` under the row for the selected card's title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cards {
    pub w: i32,
    pub h: i32,
    pub gap: i32,
    pub pad: i32,
    pub inset: i32,
    pub thumb_h: i32,
    pub title: i32,
}

impl Layout {
    pub fn new(s: &SwitcherSizes, font_size: f64) -> Layout {
        let ui = super::sizes::ui(font_size);
        let px = |v: f64| (v * ui).round() as i32;
        let list = super::menu::Card::switcher_with(s, font_size);
        let cards = s.cards.then(|| Cards {
            w: px(s.card_w).max(1),
            h: px(s.card_h).max(1),
            gap: px(s.card_gap),
            pad: list.pad,
            inset: px(s.card_inset),
            thumb_h: px(s.card_thumb_h).max(1),
            title: px(s.card_title),
        });
        Layout { list, cards }
    }

    /// How many windows fit in `area` (at least one), leaving 48 pixels on
    /// either side as the list leaves above and below.
    pub fn fit(&self, area: IRect) -> usize {
        match self.cards {
            Some(c) => ((area.w - 96 - 2 * c.pad + c.gap) / (c.w + c.gap)).max(1) as usize,
            None => ((area.h - 96 - 2 * self.list.pad) / self.list.row).max(1) as usize,
        }
    }

    /// The surface's size with `n` windows shown.
    pub fn size(&self, n: usize) -> Size {
        match self.cards {
            Some(c) => {
                let n = n.max(1) as i32;
                Size::new(2 * c.pad + n * c.w + (n - 1) * c.gap, 2 * c.pad + c.h + c.title)
            }
            None => self.list.size(n),
        }
    }

    /// The window shown at a point of the surface, among `n`.
    pub fn item_at(&self, n: usize, x: f64, y: f64) -> Option<usize> {
        let Some(c) = self.cards else {
            return self.list.row_at(n, x, y);
        };
        let (cx, cy) = (x - f64::from(c.pad), y - f64::from(c.pad));
        if cx < 0.0 || cy < 0.0 || cy >= f64::from(c.h) {
            return None;
        }
        let step = f64::from(c.w + c.gap);
        let i = (cx / step).floor() as usize;
        (i < n && cx - i as f64 * step < f64::from(c.w)).then_some(i)
    }

    /// The `i`th window's card, or its row, in a surface `width` wide
    /// (relative to the surface's top-left corner).
    pub fn item_rect(&self, i: usize, width: i32) -> IRect {
        match self.cards {
            Some(c) => IRect::new(c.pad + i as i32 * (c.w + c.gap), c.pad, c.w, c.h),
            None => {
                let l = &self.list;
                IRect::new(l.pad, l.pad + i as i32 * l.row, width - 2 * l.pad, l.row)
            }
        }
    }

    /// The box the live picture of the `i`th window shown is fitted into
    /// (relative to the surface's top-left corner).
    pub fn thumb_box(&self, s: &SwitcherSizes, font_size: f64, i: usize) -> IRect {
        match self.cards {
            Some(c) => IRect::new(
                c.pad + i as i32 * (c.w + c.gap) + c.inset,
                c.pad + c.inset,
                (c.w - 2 * c.inset).max(1),
                c.thumb_h,
            ),
            None => thumb_box(s, font_size, &self.list, i),
        }
    }

    /// Whether there are live pictures at all (a look's list has none).
    pub fn has_thumbs(&self, s: &SwitcherSizes) -> bool {
        self.cards.is_some() || s.thumb_w >= 1.0
    }
}
