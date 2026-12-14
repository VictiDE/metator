//! The sizes metator needs from the scenes before it draws them: how thick
//! a frame's border is (it is part of the window's box), how large the
//! switcher's card, its rows and thumbnails are (metator makes the surface
//! and places the live thumbnails), the menu's rows (metator hit-tests
//! them), the overview's grid, and the gap between the workspaces of the
//! overview of every workspace.
//!
//! They are the scenes' own: each scene says them as `let`s at its top
//! (`wm/frame/frame.scn`: `frame_border`…; `wm/switcher/switcher.scn`:
//! `sw_width`…), and metator reads them when the stage starts, before any
//! instance, with `Scene::let_value`. A `let` is worked out with the facts
//! a scene starts with, so these are the sizes at the default font size
//! (11 pt); the ones that follow the text are multiplied by `ui`
//! (font size / 11) here, as the scenes do with theirs. The values below
//! stand in for a scene that does not say (an older victi-shell); they are
//! the scenes' values when this was written.

use super::stage::Kind;

/// A frame's sizes, in logical pixels; they do not follow the font size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSizes {
    /// The sides and the bottom of a titled frame.
    pub border: i32,
    /// Every side of a tiled window's border.
    pub tiled_border: i32,
    /// The invisible margin with the resize edges.
    pub reach: i32,
    /// The outer radius of the top corners.
    pub radius: f64,
    /// And of the bottom ones.
    pub radius_bottom: f64,
    /// The title bar's height where metator.toml leaves `[frames]
    /// title_height` at its default (a look's, `frame_title_bar`); `None`:
    /// the setting's.
    pub title_height: Option<i32>,
    /// Between a title bar button and the title bar's top and bottom.
    pub button_inset: i32,
    /// Between two buttons.
    pub button_gap: i32,
}

impl Default for FrameSizes {
    fn default() -> FrameSizes {
        FrameSizes {
            border: 2,
            tiled_border: 2,
            reach: 8,
            radius: 12.0,
            radius_bottom: 12.0,
            title_height: None,
            button_inset: 4,
            button_gap: 4,
        }
    }
}

/// A list card (the window menu), at 11 pt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardSizes {
    pub width: f64,
    pub row: f64,
    pub pad: f64,
}

impl Default for CardSizes {
    fn default() -> CardSizes {
        CardSizes {
            width: 228.0,
            row: 32.0,
            pad: 6.0,
        }
    }
}

/// The switcher's card, at 11 pt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwitcherSizes {
    pub width: f64,
    pub row: f64,
    pub pad: f64,
    /// The box a row's live thumbnail is fitted into.
    pub thumb_w: f64,
    pub thumb_h: f64,
    /// The thumbnail box's left edge from the card's padding.
    pub thumb_x: f64,
    /// The thumbnail's corner radius.
    pub thumb_radius: f64,
    /// A row of cards instead of a list (a look's `sw_cards`): the sizes
    /// below, the others unused.
    pub cards: bool,
    /// A card's width and height, and the gap between two cards.
    pub card_w: f64,
    pub card_h: f64,
    pub card_gap: f64,
    /// The live picture's box in a card: in from the card's edges, and
    /// its height (as wide as the card less the inset on both sides).
    pub card_inset: f64,
    pub card_thumb_h: f64,
    /// The band under the row where the selected card's title is.
    pub card_title: f64,
}

impl Default for SwitcherSizes {
    fn default() -> SwitcherSizes {
        SwitcherSizes {
            width: 520.0,
            row: 76.0,
            pad: 8.0,
            thumb_w: 96.0,
            thumb_h: 60.0,
            thumb_x: 8.0,
            thumb_radius: 4.0,
            cards: false,
            card_w: 150.0,
            card_h: 135.0,
            card_gap: 8.0,
            card_inset: 10.0,
            card_thumb_h: 79.0,
            card_title: 30.0,
        }
    }
}

/// The overview's grid, at 11 pt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverviewSizes {
    pub margin: f64,
    pub gap: f64,
    /// A window's label under it.
    pub label: f64,
    /// The workspace strip above the grid.
    pub strip: f64,
    pub pill_w: f64,
    pub pill_h: f64,
}

impl Default for OverviewSizes {
    fn default() -> OverviewSizes {
        OverviewSizes {
            margin: 32.0,
            gap: 24.0,
            label: 32.0,
            strip: 60.0,
            pill_w: 48.0,
            pill_h: 36.0,
        }
    }
}

/// The overview of every workspace (`wm/zoom/zoom.scn`), in logical
/// pixels on screen when it is open.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomSizes {
    /// Between two workspaces (`ov_ws_gap`, a look's token).
    pub gap: f64,
    /// Round a workspace's tile on its surface, for its shadow
    /// (`ov_tile_margin`).
    pub margin: f64,
    /// The band of a workspace's name above its tile, at 11 pt
    /// (`ov_label_band`).
    pub label: f64,
}

impl Default for ZoomSizes {
    fn default() -> ZoomSizes {
        ZoomSizes {
            gap: 48.0,
            margin: 24.0,
            label: 32.0,
        }
    }
}

/// Everything, read from the scenes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sizes {
    pub frame: FrameSizes,
    pub menu: CardSizes,
    pub switcher: SwitcherSizes,
    pub overview: OverviewSizes,
    pub zoom: ZoomSizes,
}

impl Sizes {
    /// Reads each size with `get` (a scene's `let`, by scene and name), the
    /// default where a scene does not say. Says in the log which were not
    /// found.
    pub fn read(mut get: impl FnMut(Kind, &str) -> Option<f64>) -> Sizes {
        // Newer than the others: a scene without them is not told of.
        let lower = get(Kind::Frame, "frame_radius_lower").filter(|v| v.is_finite() && *v >= 0.0);
        let bar = get(Kind::Frame, "frame_title_bar").filter(|v| v.is_finite() && (16.0..=96.0).contains(v));
        // The switcher's row of cards, newer still: an older scene has a
        // list, and is not told of.
        let cards = get(Kind::Switcher, "sw_cards").is_some_and(|v| v > 0.5);
        let s0 = SwitcherSizes::default();
        let mut card = |name: &str, default: f64, at_least: f64| {
            get(Kind::Switcher, name)
                .filter(|v| v.is_finite() && *v >= at_least)
                .unwrap_or(default)
        };
        let card_sizes = (
            card("sw_card_w", s0.card_w, 32.0),
            card("sw_card_h", s0.card_h, 32.0),
            card("sw_card_gap", s0.card_gap, 0.0),
            card("sw_card_inset", s0.card_inset, 0.0),
            card("sw_card_thumb_h", s0.card_thumb_h, 0.0),
            card("sw_card_title", s0.card_title, 0.0),
        );
        let mut missing = Vec::new();
        let mut num = |kind: Kind, name: &'static str, default: f64| -> f64 {
            match get(kind, name).filter(|v| v.is_finite() && *v >= 0.0) {
                Some(v) => v,
                None => {
                    missing.push(name);
                    default
                }
            }
        };
        let (f, m, s, o) = (
            FrameSizes::default(),
            CardSizes::default(),
            SwitcherSizes::default(),
            OverviewSizes::default(),
        );
        let z = ZoomSizes::default();
        let px = |v: f64| v.round() as i32;
        let radius = num(Kind::Frame, "frame_radius", f.radius);
        let sizes = Sizes {
            frame: FrameSizes {
                border: px(num(Kind::Frame, "frame_border_width", f64::from(f.border))),
                tiled_border: px(num(Kind::Frame, "frame_tiled_border_width", f64::from(f.tiled_border))),
                reach: px(num(Kind::Frame, "frame_reach", f64::from(f.reach))),
                radius,
                // An older scene with one radius: the same at the bottom.
                radius_bottom: lower.unwrap_or(radius),
                title_height: bar.map(px),
                button_inset: px(num(Kind::Frame, "frame_button_inset", f64::from(f.button_inset))),
                button_gap: px(num(Kind::Frame, "frame_button_gap", f64::from(f.button_gap))),
            },
            menu: CardSizes {
                width: num(Kind::Menu, "menu_width", m.width),
                row: num(Kind::Menu, "menu_row", m.row),
                pad: num(Kind::Menu, "menu_pad", m.pad),
            },
            switcher: SwitcherSizes {
                width: num(Kind::Switcher, "sw_width", s.width),
                row: num(Kind::Switcher, "sw_row", s.row),
                pad: num(Kind::Switcher, "sw_pad", s.pad),
                thumb_w: num(Kind::Switcher, "sw_thumb_w", s.thumb_w),
                thumb_h: num(Kind::Switcher, "sw_thumb_h", s.thumb_h),
                thumb_x: num(Kind::Switcher, "sw_thumb_x", s.thumb_x),
                thumb_radius: num(Kind::Switcher, "sw_thumb_radius", s.thumb_radius),
                cards,
                card_w: card_sizes.0,
                card_h: card_sizes.1,
                card_gap: card_sizes.2,
                card_inset: card_sizes.3,
                card_thumb_h: card_sizes.4,
                card_title: card_sizes.5,
            },
            overview: OverviewSizes {
                margin: num(Kind::Overview, "ov_margin", o.margin),
                gap: num(Kind::Overview, "ov_gap", o.gap),
                label: num(Kind::Overview, "ov_label", o.label),
                strip: num(Kind::Overview, "ov_strip", o.strip),
                pill_w: num(Kind::Overview, "ov_pill_w", o.pill_w),
                pill_h: num(Kind::Overview, "ov_pill_h", o.pill_h),
            },
            zoom: ZoomSizes {
                gap: num(Kind::Zoom, "ov_ws_gap", z.gap),
                margin: num(Kind::Zoom, "ov_tile_margin", z.margin),
                label: num(Kind::Zoom, "ov_label_band", z.label),
            },
        };
        if !missing.is_empty() {
            tracing::info!(
                "chrome: the scenes do not say {}; using metator's own",
                missing.join(", ")
            );
        }
        sizes
    }
}

/// The factor of the sizes that follow the text: 1 at 11 pt, as the
/// scenes' `ui`.
pub fn ui(font_size: f64) -> f64 {
    if font_size.is_finite() && font_size > 0.0 {
        font_size / 11.0
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_s_frame_sizes_are_read_and_an_older_scene_s_kept() {
        // The frame scene of a look: its own radii and title bar.
        let planum = Sizes::read(|kind, name| match (kind, name) {
            (Kind::Frame, "frame_radius") => Some(3.0),
            (Kind::Frame, "frame_radius_lower") => Some(0.0),
            (Kind::Frame, "frame_title_bar") => Some(30.0),
            (Kind::Frame, "frame_border_width") => Some(1.0),
            _ => None,
        });
        assert_eq!(planum.frame.radius, 3.0);
        assert_eq!(planum.frame.radius_bottom, 0.0);
        assert_eq!(planum.frame.title_height, Some(30));
        assert_eq!(planum.frame.border, 1);
        // A scene with one radius and no title bar of its own.
        let older = Sizes::read(|kind, name| match (kind, name) {
            (Kind::Frame, "frame_radius") => Some(8.0),
            _ => None,
        });
        assert_eq!(older.frame.radius_bottom, 8.0);
        assert_eq!(older.frame.title_height, None);
        // Out of range: none.
        let odd = Sizes::read(|_, name| (name == "frame_title_bar").then_some(4.0));
        assert_eq!(odd.frame.title_height, None);
        assert_eq!(Sizes::read(|_, _| None), Sizes::default());
    }
}
