# Third-party code in metator

## niri

- Project: niri, https://github.com/YaLTeR/niri
- Commit: 0e0d706c3bb7efec978ae4d16190a1c85755dbea (2026-11-28, niri 26.4.0)
- Licence: GPL-3.0-or-later (metator is GPL-3.0-only, which that allows)
- Copyright: the niri authors

Behaviour and algorithms adapted from niri's `src/layout/scrolling.rs`
(`view_offset_gesture_end`, `compute_new_view_offset_for_column`), its
touchpad deceleration (`src/input/swipe_tracker.rs`) and rubber band
(`src/rubber_band.rs`), rewritten for metator's layout (scroll offsets of a
strip of fractional columns, no animation state):

- `src/layout/view.rs`: the `on-overflow` centring rule, the snap points of
  a flick and the column it focuses, the projection of a flick's speed, the
  rubber band.

No other file of metator contains code taken from niri. Two rules were
written anew from niri's behaviour, without its code: the view going back
after a quick window closes (`src/layout/columns.rs`, `Return`; niri keeps an
offset relative to the previous column and drops it when the active column
changes, `scrolling.rs` `add_column` and `remove_column_by_idx`; metator keeps
a stack of them and drops it on any move of focus, the view or the columns),
and the verbs of `src/model/strip.rs` (their names and what they do, from
niri's action list and wiki, over metator's own model operations).
