# metator architecture

## Role

`metator` holds all window policy: which window is where, on which workspace, in which order, with which focus, and what the keys do. It sets targets; `limen` moves the windows. It never touches a window's pixels.

It is a Wayland client that binds `limen_window_management_v1`. It can be restarted while the session runs; on start it reads the current windows from the compositor and rebuilds its state, taking over where things are (see "Taking over").

## Layout

```
metator/
  Cargo.toml
  src/
    main.rs            arguments, logging, the config watcher; calls conn::run
    lib.rs
    conn.rs            the Wayland connection and the update sequence
    mirror/            what the compositor reports
      window.rs  output.rs  seat.rs  layer.rs
    model/             metator's own state; no Wayland types in here
      mode.rs          tiling or stacking, one value for the system
      workspace.rs     per-output list, created as needed
      window.rs        a window's two states: tiled slot and free geometry
      focus.rs         choosing a free window by direction
    layout/
      mod.rs           the Layout trait: windows + area in, rectangles out
      columns.rs       scrolling columns on an endless strip
      wrap.rs          wrappers: gaps
    stack/
      place.rs         where a new free window appears
      interact.rs      (later) move and resize with the pointer, snapping
    transition.rs      targets for a mode switch (later: for the overview)
    rules.rs           (later) window rules: float, workspace, size, material
    bindings/
      mod.rs  keys.rs  actions.rs     (later: pointer.rs, gestures.rs)
    ui/                (later)
      frames.rs        one decoration surface per window
      overview.rs  switcher.rs
      host.rs          runs scaena scenes on metator's own connection
    state_out.rs       (later) what the shell needs to know (workspaces, focus)
    config.rs          metator.toml values as the parts take them
    motion.rs          the spring every window node moves with
    geom.rs            points, sizes, rectangles
  tests/
    layout/            pure tests: no compositor needed
    model/
    compositor/        metator against an in-process fake compositor
```

## The model

`model` is plain data and functions, with no Wayland in it. Given the same events it produces the same targets. That keeps most of the WM testable without a compositor.

- **Mode** is one value for the whole system. Switching it asks `transition` for a target for every window.
- **A window** always has both a tiled slot and a free geometry. The mode decides which one is in use. A window raised as floating in tiling mode uses its free geometry while the rest stay tiled.
- **Workspaces** belong to an output. There is always one empty workspace at the end. When an output goes away its workspaces move to another and remember where they came from.

## Layouts

A layout holds the arrangement of the tiled windows of one workspace and turns it, with the usable area, into rectangles, plus a set of messages it understands (move column, consume into or expel from a column, resize column). Layouts know nothing about animation, focus history or floating windows: they return where things should be, and the compositor gets them there.

As built (`src/layout/mod.rs`), the trait is stateful, one instance per workspace:

```rust
pub trait Layout: fmt::Debug + Send {
    fn insert(&mut self, window: WindowId);          // next to the active one
    fn remove(&mut self, window: WindowId) -> bool;  // a neighbour becomes active
    fn contains(&self, window: WindowId) -> bool;
    fn windows(&self) -> Vec<WindowId>;
    fn active(&self) -> Option<WindowId>;
    fn set_active(&mut self, window: WindowId);
    fn neighbour(&self, window: WindowId, direction: Direction) -> Option<WindowId>;
    fn message(&mut self, message: Message) -> bool;
    fn set_params(&mut self, params: &LayoutParams);
    fn arrange(&self, area: Rect, scroll: f64) -> Arrangement; // tiles + scroll offset
}
```

Scrolling columns is the first. The strip is wider than the screen; `arrange` also returns the scroll offset, which the workspace keeps and passes back, so the view moves only as far as needed to show the active column whole. There is no strip node in the protocol, so the scroll reaches the compositor as new position targets for the windows. Columns have a width that follows `default_width` until a column is resized; windows in a column share its height.

Gaps come from the `Gaps` wrapper, which works for any layout that tiles its area edge to edge: the inner layout gets the area grown or shrunk by `outer_gap - gap / 2`, every tile is shrunk by `gap / 2`. A column of width 0.5 is then half the area including its share of the gap, so two fill the screen exactly.

The model stores each tiled window's last rectangle as its slot; that is the "tiled slot" of the window record.

## Switching between tiling and stacking

- To stacking: each window keeps the size it had in its column and gets a position on screen. Windows that were off-screen (or only partly on screen) on the strip are gathered in a cascade the first time; after that their free geometry is remembered.
- To tiling: windows return to their slots in the strip. Free geometry is kept for next time.

Both are one update with new targets for all windows, so the change is one animation.

New windows always get a slot in the layout, also in stacking mode, so they have one when the mode switches; a new free window is placed by a cascade that starts at the centre of the usable area (`stack/place.rs`). While a window is free, the size it commits becomes its free size. Toggling floating in tiling mode takes the window out of the layout and applies the same rule to it alone.

## The update sequence

Between updates, event handlers only record: the mirror keeps what the compositor says, and model inputs and pressed bindings are queued in arrival order. On `update_start`, a pending configuration is applied, outputs that appeared or changed are given to the model, then the queue. Bindings are registered on new seats. The model computes targets, and only what differs from what was last sent goes out: new nodes (with the spring), positions, proposed sizes, tiled states, show / hide, stacking (everything from the first node out of place upwards is put on top), focus, then close requests, then `update_finish`. No update-state request is ever made outside an update. Configuration changes from the watcher are kept and an update is asked for with `update_dirty`.

Window boxes follow the content (`set_size` is never sent): metator proposes sizes, and limen animates the box to the size the window commits.

### Taking over

When metator starts while windows exist, limen announces them in its first update in stacking order, bottom to top, and tells for each placed window what the previous window manager left of its node (`current_node`, `current_clip`) and, on the seat, which window has focus (`focused_window`). metator adopts that instead of assuming:

- windows enter the model in announcement order, so the mirror's stacking order is limen's and nothing is restacked unless the model wants another order (a node made later for such a window, which keeps its old place, makes the next update state the whole order);
- a new node's "last sent" position is the one it keeps, so an unchanged position is not sent again; nodes start shown, also those the previous window manager hid, so a visible window needs no `show`;
- the focused window becomes the model's focus (as a click would) and counts as already sent.

Outputs carry their connector name and identity (make, model, serial number), kept in the mirror (`MirrorOutput`) and not used yet.

## Drawing

Frames, the overview and the switcher are `scaena` scenes from `victi-shell/wm/`. `metator` links `scaena` as a library and runs those scenes on its own Wayland connection, so each frame is a surface it can attach to a window through the protocol.

The overview has no pictures of windows: `metator` sets a smaller scale and a grid position as targets for the real windows, and draws only the backdrop and labels.

## What the shell learns

The bar needs the list of workspaces, the focused window and the mode. `metator` publishes them and accepts commands (switch workspace, toggle mode).

## Tests

- `layout` and `model` are tested as pure code (`tests/layout`, `tests/model`).
- `tests/compositor` runs the whole of metator against a fake compositor in the test process, over a socketpair. The fake is strict about the update sequence (`sequence_order` for update state outside an update) and records every request; the tests script outputs, windows and key presses and check what metator sends.
- End-to-end scenarios run against headless `limen` (they live in `limen/tests` and `victi-session/tests`).

## First milestone

Connect, mirror windows and one output, one workspace, the columns layout with one column, focus follows the newest window, one key binding to close a window, one frame scene per window.

Built so far: all of that except the frame scene, plus more than one workspace and output, the whole default binding set (including consume / expel / grow / shrink column, moving a window to the workspace above or below, and focusing the output to the left or right), the mode switch and floating windows.

Bindings: `keys.rs` takes the keysym of a chord from victi-config (`Chord::keysym`, one table shared by everyone) and only turns `Modifiers` into the protocol's mask. `actions.rs` maps each `Action` to a model `Command`; `grow-column` and `shrink-column` change the active column's width by 0.1 of the usable width. Moving a window to another workspace takes it out of the old layout (a floating window stays floating), puts it next to the active column of the new one, shows that workspace and focuses the window; the workspace it leaves goes away if it is now empty. Focusing an output picks the nearest one whose left edge lies left or right of the current one; with no window there, focus is empty and new windows open on that output. The frame will be created where a window's node is created (`create_node` in `conn.rs`).

## Open

- How the shell gets workspace state: a small socket of metator's own, or `ext-workspace-v1` served by `limen` and fed by `metator` (`state_out.rs` is not written).
- Whether `scaena` runs inside the `metator` process as a library, or as child processes that draw onto surfaces metator hands them.
- Snapping and edge tiling in stacking mode.
- A restarted metator learns where nodes are, the stacking order and the focused window, but not the previous arrangement (column order, which workspace a window was on, free geometry): windows go into columns in the order they are announced, which is their stacking order.
- Outputs are keyed by their wl_output global name, which does not survive unplugging; the connector name and identity are now in the mirror, and keying workspaces by them is the next step.
- Free geometry is in global coordinates; workspaces moved to another output keep it unchanged.
