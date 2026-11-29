# metator architecture

## Role

`metator` holds all window policy: which window is where, on which workspace, in which order, with which focus, and what the keys do. It sets targets; `limen` moves the windows. It never touches a window's pixels.

It is a Wayland client that binds `limen_window_management_v1`. It can be restarted while the session runs; on start it reads the current windows from the compositor and rebuilds its state.

## Layout

```
metator/
  Cargo.toml
  docs/
    architecture.md    this
    ipc.md             the shell's socket
  src/
    main.rs            arguments, logging, the config watchers, `metator msg`; calls conn::run
    lib.rs
    conn.rs            the Wayland connection and the update sequence
    wire.rs            the connection's side of everything newer: feeding the
                       model, extra targets, effects, node and wl_output events
    mirror/            what the compositor reports
      window.rs  output.rs  seat.rs  layer.rs
    model/             metator's own state; no Wayland types in here
      mode.rs          tiling or stacking, one value for the system
      workspace.rs     per-output list, created as needed; focus history
      window.rs        a window's two states, what it says about itself
      focus.rs         focus policy, choosing a free window by direction
      open.rs          where a new window goes: rules, dialogs
      grab.rs          moving and resizing with the pointer
    layout/
      mod.rs           the Layout trait: windows + area in, rectangles out
      columns.rs       scrolling columns on an endless strip
      wrap.rs          wrappers: gaps
    stack/
      place.rs         where a new free window appears
      interact.rs      the geometry of pointer moves and resizes (later: snapping)
    transition.rs      targets for a mode switch (later: for the overview)
    rules.rs           window rules: matching and merging
    policy.rs          the settings victi-config has no schema for yet (the seam)
    bindings/
      mod.rs  keys.rs  actions.rs  pointer.rs     (later: gestures.rs)
    ipc/               the shell's socket: server, `metator msg`
    inbox.rs           messages from other threads to the main loop
    state_out.rs       what the shell needs to know (workspaces, focus, mode)
    ui/                (later)
      frames.rs        one decoration surface per window
      overview.rs  switcher.rs
      host.rs          runs scaena scenes on metator's own connection
    config.rs          metator.toml values as the parts take them
    motion.rs          the spring every window node moves with
    geom.rs            points, sizes, rectangles
  tests/
    layout/            pure tests: no compositor needed
    model/
    compositor/        metator against an in-process fake compositor
    e2e/               metator against the real limen, headless
```

## The model

`model` is plain data and functions, with no Wayland in it. Given the same events it produces the same targets. That keeps most of the WM testable without a compositor.

- **Mode** is one value for the whole system. Switching it asks `transition` for a target for every window.
- **A window** always has both a tiled slot and a free geometry. The mode decides which one is in use. A window raised as floating in tiling mode uses its free geometry while the rest stay tiled.
- **Workspaces** belong to an output. There is always one empty workspace at the end. When an output goes away its workspaces move to another and remember where they came from.
- **What a window says about itself** (identifier, app id, title, parent, size hints) is part of its record; the connection gives it with the window (`WindowOpened`) and again when it changes (`WindowInfo`).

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
    // With defaults, for layouts that have no such notion:
    fn set_maximized(&mut self, windows: &[WindowId]);
    fn column_width(&self, window: WindowId) -> Option<f64>;
    fn window_height(&self, window: WindowId) -> Option<f64>;
    fn hint(&self, window: WindowId, area: Rect, scroll: f64, point: PointF) -> Option<Hint>;
    fn insert_at(&mut self, window: WindowId, at: Insertion);
}
```

The last five serve maximizing and the pointer: a column holding a maximized window takes the full width and keeps its own width for later; `SetColumnWidth` and `SetWindowHeight` messages set a column's width and a window's share of its column's height directly (windows share a column equally until one is resized); `hint` says where a dragged window would land (a new column between two, or a place in a column, with a thin rectangle to draw there later) and `insert_at` puts it there.

Scrolling columns is the first. The strip is wider than the screen; `arrange` also returns the scroll offset, which the workspace keeps and passes back, so the view moves only as far as needed to show the active column whole. There is no strip node in the protocol, so the scroll reaches the compositor as new position targets for the windows. Columns have a width that follows `default_width` until a column is resized; windows in a column share its height.

Gaps come from the `Gaps` wrapper, which works for any layout that tiles its area edge to edge: the inner layout gets the area grown or shrunk by `outer_gap - gap / 2`, every tile is shrunk by `gap / 2`. A column of width 0.5 is then half the area including its share of the gap, so two fill the screen exactly.

The model stores each tiled window's last rectangle as its slot; that is the "tiled slot" of the window record.

## Switching between tiling and stacking

- To stacking: each window keeps the size it had in its column and gets a position on screen. Windows that were off-screen (or only partly on screen) on the strip are gathered in a cascade the first time; after that their free geometry is remembered.
- To tiling: windows return to their slots in the strip. Free geometry is kept for next time.

Both are one update with new targets for all windows, so the change is one animation.

New windows always get a slot in the layout, also in stacking mode, so they have one when the mode switches; a new free window is placed by a cascade that starts at the centre of the usable area (`stack/place.rs`). While a window is free, the size it commits becomes its free size. Toggling floating in tiling mode takes the window out of the layout and applies the same rule to it alone.

## Opening a window

`model/open.rs`, in this order:

1. Window rules are merged for the window (below).
2. The workspace: a dialog (a window with a parent) opens on its parent's workspace; otherwise a rule's output and workspace, or the shown workspace of the focused output.
3. Floating: a rule says so, or the window is a dialog, or it cannot be resized (minimum size = maximum size). Floating windows stay out of the tiled layout and above it.
4. Free geometry: a rule's size and position; else, for a floating window, centred over its parent (or its output): until it commits its first size it is proposed 0 × 0 (it picks its own) and centred again on that commit, which limen shows in the same frame as the first buffer. Other windows get a cascade place when they first need one.
5. Focus: the new window takes focus if its workspace is shown and no rule says otherwise. On a hidden workspace it is remembered there. Without focus, the view does not scroll to it and in stacking mode it opens behind the focused window.

## Maximize and fullscreen

Both are flags of the window, set by actions (`toggle-maximize`, `toggle-fullscreen`), by the window's requests (`maximize_requested`, `fullscreen_requested` with an optional output, which moves the window there first) and by rules. Neither touches the free geometry or the slot, so leaving the state restores the window exactly.

- **Maximized**: a free window (stacking mode, floating) covers the usable area of its output; a tiled window's column takes the full width of the strip (its windows keep their height shares), as in niri, so the neighbours stay a column away. States: `maximized` (and `tiled_*` for the tiled case).
- **Fullscreen**: in both modes the window covers its whole output (the output's geometry, not the usable area), above every other window, with its dialogs above it. limen draws top-layer surfaces (the bar) above all nodes, and the protocol offers `limen_layer_v1.hide` for exactly this, so while a fullscreen window is shown on an output, metator hides the top-layer surfaces on that output (`Targets::cover`); overlay surfaces (notifications) stay. The bar's exclusive zone still counts, which is why the window covers the geometry rather than the usable area. State: `fullscreen`.
- Dragging a maximized free window takes it out of the state: it gets its own size back under the pointer, at the same relative place across (`stack/interact.rs`).

## Pointer operations

`model/grab.rs` and `stack/interact.rs`. A grab starts from a pointer binding (Super + left drag moves, Super + right drag resizes by default) on the window under the pointer, or from the window's own `move_requested` / `resize_requested` (its client-side title bar or edges). Both go through the same code. limen reports the pointer position before the update that reports the press; the model finds the topmost shown window there.

The model asks for `start_pointer_op` on the seat and, where the window follows the pointer, `begin_direct` on its node; each update then carries the pointer's total motion (`pointer_op_motion`) and the model answers with `set_direct_position`. Releasing every button (`pointer_op_release`, or the binding's `released` if the operation never saw one) ends it: the landing target, `end_direct` and `end_pointer_op` in one update.

- **Free windows**: a move follows the pointer exactly and lands where it is dropped (on the output under the pointer, whose workspace it joins), with no velocity, so it stays put. A resize takes the edges by where the window was grabbed (the outer thirds take that edge, a corner in the corners, the middle takes the nearest corner), within the size hints and at least 32 × 32. The edges that are not dragged stay put: the position is computed from the size the client commits, and since limen holds a buffer of a new size until the update that reported it is finished, the new position and the new buffer appear in the same frame. The window is told `resizing` meanwhile.
- **Tiled windows**: a move drags the window out of its slot while the layout keeps the slot; the drop place (`Grab::hint`) is recomputed with every motion, on the output under the pointer. On release the window moves there (another workspace or output included) and flies into its new slot with the pointer's velocity. Drawing the hint comes with the frames. A resize changes the column's width (horizontal motion, as a fraction of the usable width) and the window's share of the column's height (vertical motion); no direct mode.

A grab ends early, leaving the window at its target, when the mode switches, the window goes floating or fullscreen, moves to another workspace or output, or its output goes away; when the window closes, only the operation ends.

## Window rules, pointer bindings and focus options

`rules.rs` holds the rules as plain data; `policy.rs` builds them, together with the focus policy and the pointer bindings, from victi-config's `MetatorConfig` (`Policy::from_config`). They are tables of `metator.toml` like the rest: `[focus]`, `[[pointer_bindings]]` and `[[rules]]`. The schema and its validation (ranges, chord grammar, duplicate pointer chords, a rule needs `app_id` or `title`, the delimiters of `/regex/`) are victi-config's, documented in its `docs/architecture.md`; `victi-config defaults metator` prints the commented file. Keys are snake_case like the rest of the file (`follows_mouse`, `app_id`, `column_width`), values kebab-case. They apply live: a changed file is read by the watcher like any other change, and the update that applies it replaces the rules, the focus policy and the pointer bindings (the pointer bindings are destroyed and created again on every seat, like key bindings).

```toml
[focus]
follows_mouse = false            # focus the window under the pointer (no raise)
on_activation = "smart"          # "focus" | "smart" | "urgent"

# Replaces the default list.
[[pointer_bindings]]
chord = "Super+MouseLeft"        # Super/Ctrl/Alt/Shift + MouseLeft|MouseRight|MouseMiddle|MouseBack|MouseForward
action = "move-window"           # "move-window" | "resize-window"

[[pointer_bindings]]
chord = "Super+MouseRight"
action = "resize-window"

[[rules]]                        # every matching rule applies, in order; later ones override
app_id = "org.gnome.*"           # glob (* and ?, whole value), or /regex/ (anywhere unless anchored)
title = "/Preferences$/"         # all given matchers must match; at least one is required
floating = true
size = [800, 600]                # free geometry size, logical pixels
position = "centre"              # or [x, y] from the usable area's top-left corner
workspace = 2                    # from 1, on the output; past the last: the empty one at the end
output = "DP-1"                  # by connector name
column_width = 0.33              # 0.1 to 1
fullscreen = false
maximized = false
focus = true                     # take focus when it opens
opacity = 0.95                   # 0 to 1
```

Regular expressions are compiled here, not in victi-config, which has no regex dependency and only checks their delimiters. So a configuration that victi-config accepts can still be refused by metator when an expression does not compile (`rules[N]: invalid regular expression ...`). It is then treated like any invalid file: at start metator uses the default configuration, on a reload it keeps the last good one, and the error is logged. A rule that matches every window is written `app_id = "*"` (victi-config requires a matcher).

Rules apply once, when a window opens, with the app id and title it has then (limen sends both before the update that announces the window). Matching by glob covers almost every real rule and is what people write without thinking; regular expressions (between slashes) are there for the rest.

`toggle-maximize`, `toggle-fullscreen`, `move-window-to-output-left`, `move-window-to-output-right` and `focus-workspace` are bindable actions of `metator.toml` like the others (`focus-workspace` takes `workspace = N`, from 1, as `spawn` takes `command`), and run from the shell's socket too. Default chords: `Super+M` maximize, `Super+Shift+F` fullscreen, `Super+Ctrl+Shift+Left|Right` move the window to the output on that side (beside `Super+Ctrl+Left|Right`, which focus it), `Super+1` to `Super+9` show workspace 1 to 9.

## Focus

- **History**: each workspace keeps the order in which its windows had focus. When the focused window closes, the one that had focus before it on that workspace takes it back (a dialog's parent, the window you came from); only without one does the tiled neighbour or the top free window take it. Showing a workspace again focuses what had focus there last.
- **Focus follows mouse** (`[focus] follows-mouse`): when the pointer position changes, the window under it gets focus, without being raised and only if it is wholly on its output, so the strip never scrolls under the pointer. limen reports the pointer position only with an update ("a pointer move alone starts no update"), so focus follows when the next update comes, not at once; see the protocol needs below.
- **Activation** (`[focus] on-activation`): `focus` always focuses and shows the window's workspace; `smart` (default) focuses a window on the shown workspace of the focused output and marks any other urgent; `urgent` only marks. Urgency is cleared when the window gets focus, and the shell sees it per workspace. The protocol does not report activation or urgency yet, so this is built and tested in the model only (`Input::Activation`, `Input::Urgent`).

## Outputs

Outputs are keyed by a name that survives unplugging. limen names the wl_output global of each output (`limen_output_v1.wl_output`); metator binds that wl_output (version 4) to learn its connector name (`DP-1`) and gives it to the model as the output's key (`Input::OutputKey`). Until the name arrives (one roundtrip; metator asks for an update when it does) and on compositors without `wl_output.name`, the key is `wl_output-N`. A key that changes pulls back the workspaces that came from an output with that key.

When an output goes away, its workspaces move to the focused output (before its empty workspace, not shown), remembering where they came from; free geometry moves along (the same offset from the usable area's corner, kept inside it) and the original geometry is saved. When an output with that key appears again, its workspaces come back (except one the user is looking at on the other output), with the free geometry they had there, and an output that shows nothing shows the first of them. `move-window-to-output-left/right` and dropping a dragged window on another output move single windows; focus follows.

## The update sequence

Between updates, event handlers only record: the mirror keeps what the compositor says, and model inputs and pressed bindings are queued in arrival order. On `update_start`, a pending configuration is applied, outputs that appeared or changed are given to the model, then what `wire.rs` adds (a pending policy from a new configuration, output geometry and connector names, changed window properties), then the queue (new windows completed with what the mirror knows about them). Bindings are registered on new seats. The model computes targets, and only what differs from what was last sent goes out: new nodes (with the spring), positions, proposed sizes, states (tiled, maximized, fullscreen, resizing), show / hide, stacking (everything from the first node out of place upwards is put on top; in the first update every node, because windows that were there before metator keep the stacking they had and the protocol does not report it), focus, pointer bindings on new seats, opacity, hiding the bar under a fullscreen window, then the model's effects (close requests, pointer operations, direct mode), then `update_finish`, then the new state for the shell. No update-state request is ever made outside an update. Configuration changes from the watchers and actions from the shell's socket are kept and an update is asked for with `update_dirty`. The main loop polls the Wayland socket, the `metator.toml` watcher's wake socket and the inbox (`inbox.rs`: the shell's socket).

Window boxes follow the content (`set_size` is never sent): metator proposes sizes, and limen animates the box to the size the window commits.

## Drawing

Frames, the overview and the switcher are `scaena` scenes from `victi-shell/wm/`. `metator` links `scaena` as a library and runs those scenes on its own Wayland connection, so each frame is a surface it can attach to a window through the protocol.

The overview has no pictures of windows: `metator` sets a smaller scale and a grid position as targets for the real windows, and draws only the backdrop and labels.

## What the shell learns

The bar needs the list of workspaces, the focused window and the mode. metator serves them on a socket of its own, `$XDG_RUNTIME_DIR/metator-<display>.sock`: line-delimited JSON with `state`, `subscribe` (an event stream of what changed after each update) and `action NAME [ARGS...]` for every action, versioned; `metator msg ...` is its command-line client. [docs/ipc.md](ipc.md) describes it and how it maps to `ext-workspace-v1` once limen serves that. The socket's threads never touch the model: the main loop publishes a snapshot (`state_out.rs`) after every update, and actions reach the main loop through the inbox.

## Tests

- `layout` and `model` are tested as pure code (`tests/layout`, `tests/model`).
- `tests/compositor` runs the whole of metator against a fake compositor in the test process, over a socketpair. The fake is strict about the update sequence (`sequence_order` for update state outside an update) and direct mode (`direct_state`), records every request, and can serve wl_output globals with connector names; the tests script outputs, windows, layers, key and pointer bindings, pointer operations and window requests, and check what metator sends and what the shell's socket says.
- `tests/e2e` runs metator against the real headless limen with stub clients, driven through limen's debug socket: the shell's state and events, a rule-floated window, a tiled window dragged to another column, a free window moved and resized with Super + drag, fullscreen hiding the bar, maximize. It takes `VICTI_LIMEN` and `VICTI_STUB_CLIENT` from the environment and skips (with the reason printed) without them. limen's headless backend has one output, so several outputs are tested against the fake only.
- Wider scenarios run against headless `limen` in `limen/tests` and `victi-session/tests`.

## First milestone

Connect, mirror windows and one output, one workspace, the columns layout with one column, focus follows the newest window, one key binding to close a window, one frame scene per window.

Built so far: all of that except the frame scene, plus more than one workspace and output, the whole default binding set (including consume / expel / grow / shrink column, moving a window to the workspace above or below, and focusing the output to the left or right), the mode switch and floating windows.

Bindings: `keys.rs` takes the keysym of a chord from victi-config (`Chord::keysym`, one table shared by everyone) and only turns `Modifiers` into the protocol's mask. `actions.rs` maps each `Action` to a model `Command`; `grow-column` and `shrink-column` change the active column's width by 0.1 of the usable width. Moving a window to another workspace takes it out of the old layout (a floating window stays floating), puts it next to the active column of the new one, shows that workspace and focuses the window; the workspace it leaves goes away if it is now empty. Focusing an output picks the nearest one whose left edge lies left or right of the current one; with no window there, focus is empty and new windows open on that output. The frame will be created where a window's node is created (`create_node` in `conn.rs`).

## What the protocol lacks

Each item is built on metator's side as far as it can be and tested against the fake compositor or in the model.

- **Pointer focus changes start no update.** Focus follows mouse acts only when something else starts an update. Proposed: `limen_seat_v1.set_pointer_tracking(uint mode)` (update state; `none` (default), `windows`): with `windows`, the compositor starts an update when the window under the pointer changes and sends, before it, a new event `pointer_window(object<limen_window_v1> window, allow-null)` with the window under the pointer.
- **A pointer binding does not say what was under the pointer.** metator hit-tests the targets it set, which differ from what is drawn while a window is still moving. Proposed: `limen_pointer_binding_v1.pressed` gains `window` (`object`, `limen_window_v1`, allow-null) and `x`, `y` (`fixed`, the pointer position), or a v2 event `pressed_on` with them.
- **Activation and urgency are not reported.** Proposed: `limen_window_v1.activation_requested(object<limen_seat_v1> seat, allow-null)` — "the window asked to be activated, for example with an xdg_activation_v1 token; the compositor checked the token; the window manager may focus it, mark it urgent or ignore it" — and `limen_window_v1.urgent(uint urgent)` — "the window asks for attention (1) or no longer does (0), for example the X11 urgency hint or a token without a valid serial".
- **Output identity beyond the connector.** The connector name (through `wl_output.name`) tells monitors apart only by port: two monitors swapped between ports are confused, and a dock that renumbers ports loses them. Proposed: `limen_output_v1.identity(string make, string model, string serial)` (sent once, before the first update; empty strings when unknown, from the EDID). The connector name could also be sent directly, `limen_output_v1.name(string name)`, so the window manager need not bind wl_output.
- **A pointer operation started after the button is already up never ends by itself.** The window manager can only end it on the binding's `released` (which metator does); for `move_requested` / `resize_requested` there is no binding. Proposed: `start_pointer_op` sends `pointer_op_release` at once if no button is held.
- **Minimize** has no meaning in metator yet (`minimize_requested` is ignored); it would need a place to show minimized windows (the overview).

## Open

- Whether `scaena` runs inside the `metator` process as a library, or as child processes that draw onto surfaces metator hands them.
- Snapping and edge tiling in stacking mode; drawing the drop hint of a tiled drag (with the frames).
- A restarted metator cannot learn the previous arrangement (column order, focus, stacking, which workspace a window was on): the protocol reports neither current node boxes, the stacking order nor the focused window, so windows are put into columns in the order they are announced and the first update states the stacking in full.
- Rules apply once, at open; rules that follow a later title change (a browser tab) would need a policy for windows already placed.
