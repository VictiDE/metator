//! The window menu (a right click on the title bar) and the switcher's
//! card: what they list and where each row is, as plain data. metator hit
//! tests them itself; the scenes only draw what these say.

use crate::geom::{IRect, Point, Size};

/// One entry of the window menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Item {
    Minimize,
    Maximize,
    Restore,
    Fullscreen,
    Float,
    Tile,
    WorkspaceUp,
    WorkspaceDown,
    Close,
}

impl Item {
    pub fn label(self) -> &'static str {
        match self {
            Item::Minimize => "Minimize",
            Item::Maximize => "Maximize",
            Item::Restore => "Restore",
            Item::Fullscreen => "Fullscreen",
            Item::Float => "Float",
            Item::Tile => "Tile",
            Item::WorkspaceUp => "Move to workspace above",
            Item::WorkspaceDown => "Move to workspace below",
            Item::Close => "Close",
        }
    }

    /// Drawn as a warning (red), and after a separator.
    pub fn danger(self) -> bool {
        self == Item::Close
    }
}

/// What the menu offers for a window in this state.
pub fn items(maximized: bool, floating: bool, tiling: bool, above: bool, below: bool) -> Vec<Item> {
    let mut out = vec![Item::Minimize, if maximized { Item::Restore } else { Item::Maximize }, Item::Fullscreen];
    if tiling {
        out.push(if floating { Item::Tile } else { Item::Float });
    }
    if above {
        out.push(Item::WorkspaceUp);
    }
    if below {
        out.push(Item::WorkspaceDown);
    }
    out.push(Item::Close);
    out
}

/// Sizes of a list card (the menu, the switcher).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Card {
    pub width: i32,
    pub row: i32,
    pub pad: i32,
}

impl Card {
    /// The window menu's card for the user's font size in points.
    pub fn menu(font_size: f64) -> Card {
        let text = (font_size * 1.3333).ceil() as i32;
        Card {
            width: (text * 15).max(200),
            row: text + 16,
            pad: 6,
        }
    }

    /// The switcher's card: two lines a row (title, app id).
    pub fn switcher(font_size: f64) -> Card {
        let text = (font_size * 1.3333).ceil() as i32;
        Card {
            width: (text * 30).max(360),
            row: text * 2 + 22,
            pad: 8,
        }
    }

    pub fn size(&self, rows: usize) -> Size {
        Size::new(self.width, 2 * self.pad + rows as i32 * self.row)
    }

    /// The row at a point of the card (card coordinates).
    pub fn row_at(&self, rows: usize, x: f64, y: f64) -> Option<usize> {
        if x < 0.0 || x >= f64::from(self.width) || y < f64::from(self.pad) {
            return None;
        }
        let i = ((y - f64::from(self.pad)) / f64::from(self.row)).floor() as usize;
        (i < rows).then_some(i)
    }
}

/// Where a card opened at `at` goes: below and right of the point, moved
/// back inside `area` where it would leave it.
pub fn place(at: Point, size: Size, area: IRect) -> IRect {
    IRect::new(at.x, at.y, size.w, size.h).clamped_into(area)
}

/// The rows of a list of `n` the card shows when at most `fit` fit, so the
/// selected one is seen: the first shown.
pub fn first_shown(n: usize, fit: usize, selected: usize) -> usize {
    if n <= fit || fit == 0 {
        return 0;
    }
    selected.saturating_sub(fit / 2).min(n - fit)
}
