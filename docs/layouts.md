# Writing a layout module

A layout decides where the tiled windows of one workspace go. metator has six (`src/layout/`): scrolling columns (`columns.rs`), master and stack (`master.rs`), monocle (`monocle.rs`), a grid (`grid.rs`), spiral and dwindle (`spiral.rs`). Each workspace has its own layout and its own instance of it. Scrolling columns are scrolling mode's (every workspace has them in that mode); the others are tiling mode's, where `set-layout NAME`, `next-layout` and `previous-layout` change the focused workspace's and new workspaces get the default one (see `docs/architecture.md`, "Layouts" and "Three modes").

There are two ways to write one. Both are plain Rust with no Wayland, no animation and no knowledge of floating windows, focus history, frames or the compositor: a layout returns rectangles, the model does the rest.

## The small way: a `Shape`

Most tiling layouts keep only the order of their windows and a few numbers. Such a layout implements `layout::Shape` (`src/layout/ordered.rs`) and is wrapped in `layout::Ordered`, which does everything else:

```rust
pub trait Shape: fmt::Debug + Send {
    fn name(&self) -> &'static str;
    /// One rectangle for each of `n` windows (n ≥ 1), in order, filling
    /// `area` edge to edge; `active` is the active window's index.
    fn rects(&self, n: usize, active: usize, area: Rect) -> Vec<Rect>;

    // All optional:
    fn only_active(&self) -> bool { false }   // the others are hidden (monocle)
    fn sequential(&self) -> bool { false }    // focus/swap go to previous/next, not by position
    fn set_params(&mut self, params: &LayoutParams) {}
    fn message(&mut self, message: Message, n: usize, active: usize) -> bool { false }
    fn share(&self, index: usize, n: usize, across: bool) -> Option<f64> { None }
    fn set_share(&mut self, index: usize, n: usize, across: bool, value: f64) -> bool { false }
    fn info(&self, info: &mut LayoutInfo) {}
}
```

What `Ordered` gives a shape:

- **The order and the active window.** A new window goes right after the active one and becomes active; when the active one goes, the one before it takes over.
- **Focus and swaps by direction.** The neighbour in a direction is worked out from the rectangles (`layout::neighbour_by_tiles`: its centre in that direction, tiles beside the window first, then the nearest), unless the shape is `sequential`. `swap-left` and the others (and `move-column-left` / `-right`) swap the active window with that neighbour.
- **Dragging a window to another place.** The drop goes where the tile under the pointer is (the nearest one over a gap); the hint the drop hint scene draws is the rectangle the window would get there (`Insertion::At(index)`).
- **Maximized windows.** A maximized tiled window gets the whole area and is drawn above the other tiled windows (`Arrangement::raised`); the others keep their places.
- **Hidden windows.** With `only_active`, every window but the active one is in `Arrangement::hidden`, which the model hides (a hidden window that gets focus becomes the active one, so it is shown).
- **Pointer resizes.** A Super + right drag on a tiled window sets the share of its part across (horizontal motion) or down (vertical motion) through `share` / `set_share`: return the window's share of the split it is on, and set the ratio from it. Without them the drag does nothing.
- **Messages.** `grow-column` and `shrink-column` arrive as `Message::ResizeColumn(±0.1)`, `increase-masters` / `decrease-masters` as `Message::MasterCount(±1)`, `rotate-layout` as `Message::Rotate`; a shape takes what it understands and returns whether anything changed.
- **Parameters.** `set_params` gets the settings (`LayoutParams`: `master_ratio`, `masters`, `orientation`, `split_ratio`, gaps...) when the configuration changes. A shape that keeps numbers of its own (a ratio the user changed) should only take the setting when the setting itself changed (see `MasterStack::seen`).
- **What the shell sees.** `info` fills `LayoutInfo` (`ratio`, `masters`, `orientation`); the name, the active window's place and the count are filled in already. The socket's state carries it as `layout_state` of each workspace.

Gaps are not the shape's business: `layout::make` wraps every layout in `Gaps`, which hands it the area grown or shrunk so that tiles touching edge to edge come out `gap` apart and `outer_gap` from the edges.

Example: a layout that puts every window in one row.

```rust
#[derive(Debug, Default)]
pub struct Row;

impl Shape for Row {
    fn name(&self) -> &'static str { "row" }
    fn rects(&self, n: usize, _active: usize, area: Rect) -> Vec<Rect> {
        ordered::split_even(area, n, true)
    }
}
```

## The full way: `Layout`

A layout that keeps more structure than a list (columns with windows in them, a tree) implements `layout::Layout` (`src/layout/mod.rs`) itself, as `Columns` does. Required: `name`, `insert`, `remove`, `contains`, `windows`, `active`, `set_active`, `neighbour`, `message`, `set_params`, `arrange`. The rest have defaults: `set_maximized`, `column_width` and `window_height` (what a pointer resize starts from), `hint` and `insert_at` (dragging), `group` (the windows that move with one to another workspace: a column), `tabs` (the windows shown as tabs with it, for its frame), `info`.

`arrange(area, scroll)` returns an `Arrangement`: a rectangle per window in layout order (they may lie outside the area, as columns off the screen do), the scroll offset to feed back next time (0 for a layout without a strip), the windows to hide, and the windows to draw above the other tiled ones.

## Registering it

Add a variant to `layout::Kind` with its name, put it in `Kind::ALL` and `Kind::TILING` (the order `next-layout` goes through by default in tiling mode) and in `layout::make`. Nothing else in metator names layouts: `set-layout`, the cycle, the shell's state and the rules take it from there. (victi-config names the built-in layouts too, `LayoutKind`, with `From` both ways in `config.rs`: a new built-in layout needs a variant there as well. Scripted layouts are `Kind::Script` and need none.)

## Tests

Layouts are tested as pure code in `tests/layout/` (`layouts.rs` for the list layouts): insert windows, `arrange` on a 1920 × 1080 area through `layout::make` (gaps 8), compare the rounded rectangles. Through the model (`tests/model/layouts.rs`) for what the model does with them: hidden and raised windows, floating windows above, focus, dragging.

## In Luau: scripted layouts

A layout can also be a script: `metator.layout(name, { arrange = function(ctx) ... end })` in a `.luau` file of `~/.config/victi/metator/` (`docs/scripting.md`). It is `Kind::Script(name)` and a `script::layout::Scripted` per workspace, a `Layout` like the others: it keeps the order, the active and maximized windows, a state table of the layout's and one per window; the script's `arrange` gets them with the area and the gaps as read-only data and returns a rectangle per window (and optionally hidden, raised and tab groups), which metator checks and clamps (`script::validate`). Focus, swaps, resizes, messages, inserts and drops have hooks with defaults from the rectangles, as `Ordered` gives a `Shape`. A result is kept until its input changes. A script that is missing, failing or disabled leaves the workspace to the layout's fallback (`grid` unless it names another). `scripts/examples/grid.luau` is `grid.rs` in Luau, checked to give the same rectangles.

**Rust or Luau?**

- **Luau** for a layout of your own: a different split, a rule of thumb about which app goes where in it, an experiment. It loads without building metator, reloads when saved, cannot take metator down (a sandbox, a memory cap, a budget per call, the fallback when it fails), and sees what a layout needs (app id, title, size hints, its own state). It costs a call into a VM when its input changes (`docs/scripting.md`, "Cost").
- **Rust** for a layout metator ships: one everybody gets by default, one that keeps structure a list does not have (columns with windows in them, a strip that scrolls, `Arrangement::scroll`), one that the pointer drives in detail (`hint` with thin bars between columns, `Insertion::InColumn`), or one whose every update must cost nothing. A scripted layout is a list with rectangles: it has no scroll offset and no insertion inside a group.

A layout that proved itself as a script can be moved to Rust as a `Shape` without changing what it does: the grid's two versions are tested against each other.
