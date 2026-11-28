//! A window's record: where it lives and its two geometries.

use crate::geom::{IRect, Size};

use super::{WindowId, WorkspaceId};

/// What metator knows and decides about one window.
///
/// A window always has room for both a tiled slot and a free geometry; the
/// mode (and the floating flag) decides which one is in use.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: WindowId,
    /// The workspace the window is on.
    pub workspace: WorkspaceId,
    /// Raised out of the tiled layout: uses its free geometry in tiling mode
    /// too.
    pub floating: bool,
    /// The rectangle the tiled layout gave the window the last time it was
    /// arranged. `None` while the window is not in the layout (floating) or
    /// has never been arranged.
    pub slot: Option<IRect>,
    /// Where the window is when it is free (stacking mode or floating).
    /// `None` until it is first needed; kept from then on, so a window comes
    /// back to the same place.
    pub free: Option<IRect>,
    /// The content size the window last committed, if it has.
    pub size: Option<Size>,
}

impl Window {
    pub fn new(id: WindowId, workspace: WorkspaceId) -> Window {
        Window {
            id,
            workspace,
            floating: false,
            slot: None,
            free: None,
            size: None,
        }
    }
}
