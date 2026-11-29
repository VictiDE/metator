//! The window menu (a right click on the title bar) and the switcher's
//! card: what they list and where each row is, as plain data. metator hit
//! tests them itself; the scenes only draw what these say.

use super::sizes::{self, CardSizes, SwitcherSizes};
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
    /// Keep the window above the others.
    OnTop,
    /// Stop keeping it above.
    NotOnTop,
    /// Show it on every workspace.
    AllWorkspaces,
    /// Show it on its workspace only.
    OneWorkspace,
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
            Item::OnTop => "Always on top",
            Item::NotOnTop => "Not always on top",
            Item::AllWorkspaces => "On all workspaces",
            Item::OneWorkspace => "Only on this workspace",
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
    let mut out = vec![
        Item::Minimize,
        if maximized { Item::Restore } else { Item::Maximize },
        Item::Fullscreen,
    ];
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

/// The menu with the window's flags too, before Close: kept on top, on
/// every workspace.
pub fn with_flags(mut items: Vec<Item>, on_top: bool, sticky: bool) -> Vec<Item> {
    let at = items.iter().position(|i| *i == Item::Close).unwrap_or(items.len());
    let flags = [
        if on_top { Item::NotOnTop } else { Item::OnTop },
        if sticky {
            Item::OneWorkspace
        } else {
            Item::AllWorkspaces
        },
    ];
    items.splice(at..at, flags);
    items
}

/// Sizes of a list card (the menu, the switcher).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Card {
    pub width: i32,
    pub row: i32,
    pub pad: i32,
}

impl Card {
    /// The window menu's card for the user's font size in points, with
    /// the sizes metator knows when the scene does not say.
    pub fn menu(font_size: f64) -> Card {
        Card::menu_with(&CardSizes::default(), font_size)
    }

    /// The window menu's card with the menu scene's sizes (at 11 pt),
    /// grown with the font.
    pub fn menu_with(s: &CardSizes, font_size: f64) -> Card {
        let ui = sizes::ui(font_size);
        Card {
            width: (s.width * ui).round() as i32,
            row: (s.row * ui).round() as i32,
            pad: (s.pad * ui).round() as i32,
        }
    }

    /// The switcher's card: a row has a live thumbnail, the app's icon and
    /// two lines (title, app id).
    pub fn switcher(font_size: f64) -> Card {
        Card::switcher_with(&SwitcherSizes::default(), font_size)
    }

    /// The switcher's card with the switcher scene's sizes.
    pub fn switcher_with(s: &SwitcherSizes, font_size: f64) -> Card {
        let ui = sizes::ui(font_size);
        Card {
            width: (s.width * ui).round() as i32,
            row: (s.row * ui).round() as i32,
            pad: (s.pad * ui).round() as i32,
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
