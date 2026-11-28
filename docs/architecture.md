# metator architecture

## Role

`metator` holds all window policy: which window is where, on which workspace, in which order, with which focus, and what the keys do. It sets targets; `limen` moves the windows. It never touches a window's pixels.

It is a Wayland client that binds `limen_window_management_v1`. It can be restarted while the session runs; on start it reads the current windows from the compositor and rebuilds its state.

## Layout

```
metator/
  Cargo.toml
  src/
    main.rs
    conn.rs            the Wayland connection and the update sequence
    mirror/            what the compositor reports
      window.rs  output.rs  seat.rs  layer.rs
    model/             metator's own state; no Wayland types in here
      mode.rs          tiling or stacking, one value for the system
      workspace.rs     per-output list, created as needed
      window.rs        a window's two states: tiled slot and free geometry
      focus.rs
    layout/
      mod.rs           the Layout trait: windows + area in, rectangles out
      columns.rs       scrolling columns on an endless strip
      wrap.rs          wrappers: gaps, reserved areas
    stack/
      place.rs         where a new free window appears
      interact.rs      move and resize with the pointer, snapping
    transition.rs      targets for a mode switch and for the overview
    rules.rs           window rules: float, workspace, size, material
    bindings/
      keys.rs  pointer.rs  gestures.rs  actions.rs
    ui/
      frames.rs        one decoration surface per window
      overview.rs  switcher.rs
      host.rs          runs scaena scenes on metator's own connection
    state_out.rs       what the shell needs to know (workspaces, focus)
    config.rs
  tests/
    layout/            pure tests: no compositor needed
    model/
```

## The model

`model` is plain data and functions, with no Wayland in it. Given the same events it produces the same targets. That keeps most of the WM testable without a compositor.

- **Mode** is one value for the whole system. Switching it asks `transition` for a target for every window.
- **A window** always has both a tiled slot and a free geometry. The mode decides which one is in use. A window raised as floating in tiling mode uses its free geometry while the rest stay tiled.
- **Workspaces** belong to an output. There is always one empty workspace at the end. When an output goes away its workspaces move to another and remember where they came from.

## Layouts

A layout is a function from the windows of a workspace and the usable area to rectangles, plus a set of messages it understands (grow, shrink, move column). Layouts know nothing about animation: they return where things should be, and the compositor gets them there.

Scrolling columns is the first. The strip is wider than the screen; the layout also returns the scroll offset as a target.

## Switching between tiling and stacking

- To stacking: each window keeps the size it had in its column and gets a position on screen. Windows that were off-screen on the strip are gathered in a cascade the first time; after that their free geometry is remembered.
- To tiling: windows return to their slots in the strip. Free geometry is kept for next time.

Both are one update with new targets for all windows, so the change is one animation.

## Drawing

Frames, the overview and the switcher are `scaena` scenes from `victi-shell/wm/`. `metator` links `scaena` as a library and runs those scenes on its own Wayland connection, so each frame is a surface it can attach to a window through the protocol.

The overview has no pictures of windows: `metator` sets a smaller scale and a grid position as targets for the real windows, and draws only the backdrop and labels.

## What the shell learns

The bar needs the list of workspaces, the focused window and the mode. `metator` publishes them and accepts commands (switch workspace, toggle mode).

## Tests

- `layout` and `model` are tested as pure code.
- End-to-end scenarios run against headless `limen` (they live in `limen/tests` and `victi-session/tests`).

## First milestone

Connect, mirror windows and one output, one workspace, the columns layout with one column, focus follows the newest window, one key binding to close a window, one frame scene per window.

## Open

- How the shell gets workspace state: a small socket of metator's own, or `ext-workspace-v1` served by `limen` and fed by `metator`.
- Whether `scaena` runs inside the `metator` process as a library, or as child processes that draw onto surfaces metator hands them.
- Snapping and edge tiling in stacking mode.
