# metator architecture

## Role

`metator` holds all window policy: which window is where, on which workspace, in which order, with which focus, and what the keys do. It sets targets; `limen` moves the windows. It never touches a window's pixels.

It is a Wayland client that binds `limen_window_management_v1`. It can be restarted while the session runs; on start it reads the current windows from the compositor and rebuilds its state, taking over where things are (see "Taking over").

## Layout

```
metator/
  Cargo.toml
  docs/
    architecture.md    this
    ipc.md             the shell's socket
    layouts.md         how to write a layout module
  src/
    main.rs            arguments, logging, the config watchers, `metator msg`; calls conn::run
    lib.rs
    conn.rs            the Wayland connection and the update sequence
    wire.rs            the connection's side of everything newer: feeding the
                       model, extra targets, effects, node events
    mirror/            what the compositor reports
      window.rs  output.rs  seat.rs  layer.rs
    model/             metator's own state; no Wayland types in here
      mode.rs          tiling or stacking, one value for the system
      workspace.rs     per-output list, created as needed; focus history
      window.rs        a window's two states, what it says about itself
      focus.rs         focus policy, choosing a free window by direction
      open.rs          where a new window goes: rules, dialogs
      grab.rs          moving and resizing with the pointer, snapping
      stacking.rs      free windows: keyboard snapping, remembered places,
                       keeping on screen, on top, on all workspaces
      saved.rs         what a window's tag keeps for a restarted metator,
                       and putting it back
    layout/
      mod.rs           the Layout trait: windows + area in, rectangles out;
                       the layouts by name (Kind), make, convert
      columns.rs       scrolling columns on an endless strip
      ordered.rs       Shape: a list of windows and a rectangle each (the
                       small way to write a layout), Ordered does the rest
      master.rs  monocle.rs  grid.rs  spiral.rs     the list layouts
      wrap.rs          wrappers: gaps
    stack/
      place.rs         where a new free window appears
      interact.rs      the geometry of pointer moves and resizes
      snap.rs          snap zones, the arrows between them, magnetic edges
    transition.rs      targets for a mode switch (later: for the overview)
    rules.rs           window rules: matching and merging
    script/            the user's Luau scripts (docs/scripting.md)
      mod.rs           all scripts: loading, what they define, failures, the store
      engine.rs        one script: its sandboxed VM, budgets, the metator table
      layout.rs        a scripted layout (Kind::Script)
      validate.rs      what a layout returns, read and made safe
      events.rs  run.rs  snapshot.rs   hooks: what changed, rounds, what scripts read
      glue.rs          the connection's side: bindings, the socket, reload, timers
      watch.rs  settings.rs  data.rs   live reload and timers; [scripts]; Lua <-> data
    config.rs          what the parts take from `MetatorConfig`: layout parameters, snapping, named workspaces
    policy.rs          rules, focus and pointer bindings from `MetatorConfig`
    bindings/
      mod.rs  keys.rs  actions.rs  pointer.rs  gesture.rs
    ipc/               the shell's socket: server, `metator msg`
    inbox.rs           messages from other threads to the main loop
    state_out.rs       what the shell needs to know (workspaces, focus, mode)
    state_file.rs      the remembered places of free windows between runs
    watchdog.rs        says when an update runs long; stacks.rs: every
                       thread's stack for it
    chrome/            what metator draws, with scaena scenes from victi-shell's wm/
      mod.rs           frames, the window menu, the switcher, the overview, the
                       drop hint: their surfaces and their place in the update
      geometry.rs      insets, inner and outer boxes, decoration placement,
                       clip, buttons, hit zones (plain data)
      switcher.rs  overview.rs  menu.rs   their state and layout (plain data)
      hold.rs          when the switcher and the overview get the keyboard,
                       and close without it
      settings.rs      [frames] of metator.toml as the chrome takes it, and the theme
      sizes.rs         the sizes the scenes decide, read from their lets
      icons.rs         a window's icon: its pictures, its icon name, its desktop entry
      revive.rs        starting a scene again after it stopped, with pauses
      lookup.rs        where the scenes are
      stage.rs         the scene runtime as a trait; scaena.rs: scaena embedded
      input.rs         pointer and keyboard on metator's own surfaces
      bindings.rs  keys.rs                 the switcher's held modifiers; keys by code (text is scaena's)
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

A layout holds the arrangement of the tiled windows of one workspace and turns it, with the usable area, into rectangles, plus a set of messages it understands (move column, consume into or expel from a column, resize column, swap, ratio, master count, rotate). Layouts know nothing about animation, focus history or floating windows: they return where things should be, and the compositor gets them there. `docs/layouts.md` says how to write one.

Each workspace has its own layout, by name (`layout::Kind`): `columns`, `master-stack`, `monocle`, `grid`, `spiral`, `dwindle`. New workspaces get the default one (`[layout] default`, `columns`), `set-layout NAME` gives the focused workspace (the focused window's, else the focused output's shown one) another, and `next-layout` / `previous-layout` go round the cycle (`[layout] cycle`, all six by default). A workspace that changes layout hands its tiled windows over in their order with the same active window (`layout::convert`). The layout it leaves is kept with the workspace (`Workspace::stash`, one per name, with its scroll offset), so going back to a layout finds what only that layout knew (columns and their widths, tabs, a ratio changed by hand) again, brought up to date with the windows that came and went meanwhile (`layout::reconcile`: the ones gone are removed, the new ones inserted after their neighbour in the order, the active window kept).

As built (`src/layout/mod.rs`), the trait is stateful, one instance per workspace:

```rust
pub trait Layout: fmt::Debug + Send {
    fn name(&self) -> &'static str;
    fn insert(&mut self, window: WindowId);          // next to the active one
    fn remove(&mut self, window: WindowId) -> bool;  // a neighbour becomes active
    fn contains(&self, window: WindowId) -> bool;
    fn windows(&self) -> Vec<WindowId>;
    fn active(&self) -> Option<WindowId>;
    fn set_active(&mut self, window: WindowId);
    fn neighbour(&self, window: WindowId, direction: Direction) -> Option<WindowId>;
    fn message(&mut self, message: Message) -> bool;
    fn set_params(&mut self, params: &LayoutParams);
    fn arrange(&self, area: Rect, scroll: f64) -> Arrangement; // tiles, scroll, hidden, raised
    // With defaults, for layouts that have no such notion:
    fn set_maximized(&mut self, windows: &[WindowId]);
    fn column_width(&self, window: WindowId) -> Option<f64>;
    fn window_height(&self, window: WindowId) -> Option<f64>;
    fn hint(&self, window: WindowId, area: Rect, scroll: f64, point: PointF) -> Option<Hint>;
    fn insert_at(&mut self, window: WindowId, at: Insertion);
    fn group(&self, window: WindowId) -> Vec<WindowId>;   // what moves with it (a column)
    fn tabs(&self, window: WindowId) -> Option<Tabs>;     // shown as tabs with it
    fn info(&self) -> LayoutInfo;                         // for the shell
}
```

The five after `arrange` serve maximizing and the pointer: a column holding a maximized window takes the full width and keeps its own width for later; `SetColumnWidth` and `SetWindowHeight` messages set a column's width and a window's share of its column's height directly (windows share a column equally until one is resized); `hint` says where a dragged window would land (a new column between two, or a place in a column, with a thin rectangle to draw there later) and `insert_at` puts it there.

What scrolling columns needed for the others was little: a name, `Insertion::At` (a place in a list, taken as a new column), `Arrangement::hidden` and `raised` (left empty, `hidden` is used by tabbed columns now), and ignoring the messages that are not theirs. The other layouts are lists of windows with a rectangle each: they implement the smaller `layout::Shape` (`rects(n, active, area)` plus optional messages and shares), and `layout::Ordered` gives them the rest of the trait: the order, new windows after the active one, focus and swaps by direction from the rectangles (`neighbour_by_tiles`), drops where the tile under the pointer is (the hint is the rectangle the window would get), a maximized window over the whole area above the others (`raised`), pointer resizes through the shape's ratio. `Shape` is the extension point the scripted (Luau) layouts are meant to plug into later.

- **master-stack**: a master area of `master_ratio` (0.55) on one side (`orientation`, left by default) with `masters` (1) windows, the rest in a stack beside it; each part split equally. `grow-column` / `shrink-column` change the ratio, a Super + right drag on the edge between master and stack sets it, `increase-masters` / `decrease-masters` and `rotate-layout` (left, top, right, bottom).
- **monocle**: every window covers the area, only the active one is shown (the others are hidden: `Arrangement::hidden`, which the model turns into `visible = false`, never for a window used free, fullscreen or dragged); focus left/up and right/down go to the previous and next window. The shell sees which of how many (`layout_state.index`, `count`).
- **grid**: columns = ⌈√n⌉, rows as needed; the last row shares its width among fewer.
- **spiral** and **dwindle**: each window but the last takes `split_ratio` (0.5) of what is left, splits turning between across and down; spiral goes round inwards (left, top, right, bottom), dwindle always left/top. `rotate-layout` starts with a split down; the ratio as for master-stack.

The model keeps `hidden` and `raised` of each workspace's last arrangement: hidden tiled windows get `visible = false` (their frames go with them), raised ones are stacked above the other tiled windows, below floating ones.

Scrolling columns is the first (and the default). The strip is wider than the screen; `arrange` also returns the scroll offset, which the workspace keeps and passes back, so the view moves only as far as needed to show the active column whole. There is no strip node in the protocol, so the scroll reaches the compositor as new position targets for the windows. Columns have a width that follows `default_width` until a column is resized; windows in a column share its height.

- **Centring.** `[columns] centre`: `never` (default) scrolls as little as possible; `always` keeps the active column in the middle, also at the strip's ends (niri's "always"); `on-overflow` centres it only when it would not be shown whole, as near the middle as the strip allows. `centre-column` centres the active column once.
- **Preset widths.** `cycle-column-width` / `-back` step the active column through `[columns] presets` (a third, a half, two thirds, the full width); past the last it starts again.
- **Consume and expel.** `consume-into-column-left` / `-right` put the focused window at the bottom of the neighbouring column, `expel-from-column` takes it out into a new column on the right (these were there).
- **Tabbed columns.** `toggle-tabbed-column` makes the active column's windows tabs: each as large as the column, only the active one shown (the others are `Arrangement::hidden`), focus up and down from tab to tab. The shown window's frame gets a title bar (as `tiled = "title"`, whatever `[frames] tiled` says) naming every tab (`Layout::tabs`; facts `frame.tabs`, `frame.tab_sel`, `frame.tab.N`), and a press on a tab (the scene's `wm_tab(N)`) shows and focuses that window. victi-shell's `wm/frame/frame.scn` draws the tabs; the tab facts are only sent to a frame scene that declares `frame.tabs` (`Stage::declares`, `chrome::Can`), so a frame scene without them shows a tabbed column's window with an ordinary title bar.
- **Whole columns elsewhere.** `move-column-to-workspace-up` / `-down` and `move-column-to-output-left` / `-right` move the focused window's column (`Layout::group`) next to the active column there, in order, tabbed if it was; the view and focus follow. In the list layouts the group is the window alone.
- **Touchpad scrolling.** Built: three fingers scroll the strip and switch workspaces, four open the overview, through gesture bindings on `limen_seat_v1` that limen delivers to metator alone (see Touchpad gestures below). Pinch and hold gestures are not used, and the gestures are not configurable.

Gaps come from the `Gaps` wrapper, which works for any layout that tiles its area edge to edge: the inner layout gets the area grown or shrunk by `outer_gap - gap / 2`, every tile is shrunk by `gap / 2`. A column of width 0.5 is then half the area including its share of the gap, so two fill the screen exactly.

The model stores each tiled window's last rectangle as its slot; that is the "tiled slot" of the window record.

A tiled window is proposed its slot's size, but may keep another: a dialog that ignores the size it is proposed (zenity's message keeps 322 × 226), a terminal that rounds to its cells. One that is smaller than its slot is centred in it, in each dimension where it is smaller (`model::centred_in_slot`; its frame goes round it, so the frame hugs the window), and is still proposed the slot's size. One that is larger stays at the slot's corner and shows only the slot (`WindowTarget::clip`, the node's clip; its frame goes round what shows), so it never covers its neighbours. While a column is resized the window catches up a commit later, so it is centred meanwhile and grows from the middle. A window that leaves the layout (to stacking, floated) keeps the place it was shown at (`model::shown_in_slot`), not its slot's corner. Windows that cannot be resized (minimum size = maximum size) and dialogs (a parent) float centred from the start, as before.

## Switching between tiling and stacking

- To stacking: each window keeps the size it had in its column and gets a position on screen. Windows that were off-screen (or only partly on screen) on the strip are gathered in a cascade the first time; after that their free geometry is remembered.
- To tiling: windows return to their slots in the strip. Free geometry is kept for next time.

Both are one update with new targets for all windows, so the change is one animation.

New windows always get a slot in the layout, also in stacking mode, so they have one when the mode switches; a new free window is placed by a cascade that starts at the centre of the usable area (`stack/place.rs`). While a window is free, the size it commits becomes its free size, at most its output's usable area in each dimension (`model::window::Growth`, logged once per window): an X11 window on outputs of mixed scales once committed every size it was told times the output's scale (limen reported its size without the viewport, a soak run, fixed in limen), and following that fed it back without end. A size the user drags is always followed. Toggling floating in tiling mode takes the window out of the layout and applies the same rule to it alone.

## Free windows

What stacking mode (and floating windows) do beyond a place and a size (`stack/snap.rs`, `model/stacking.rs`, `model/grab.rs`):

- **Snapping.** A free window dragged so the pointer comes within 8 px of its output's left or right edge takes that half of the usable area, in the top or bottom quarter of the edge's height a quarter (a corner), at the top edge (or within 8 px of the usable area's top, below a bar) the whole of it: maximized. While the pointer is in a zone the drop hint shows it (`Grab::snap`, `Grab::preview`; the hint scene draws the whole zone, lighter where it knows `hint.area`: victi-shell's `wm/hint/hint.scn`). A snapped window keeps the rectangle it had (`Window::snapped`); dragged away it takes that size back under the pointer, as a maximized one does. When its output's usable area changes it takes its zone of the new one.
- **The keyboard.** `snap-left`, `snap-right`, `snap-up`, `snap-down` (built-in Super+Alt+arrows; victi-config binds Super+arrows to focus) go between the zones as Windows does: left or right halves, up from a half to its top quarter and from nothing to maximized, down from a top quarter to the half and from maximized back, the arrow away from the side it is on back to the rectangle it had (`snap::keyboard`).
- **Magnetic edges.** While a free window is moved, an edge within 12 px of the usable area's edge, or of another shown free window's edge beside it, sticks to it (`snap::magnet_move`; the direct position and the landing place both); while it is resized, the dragged edges do (`snap::magnet_resize`). Not while a snap zone is shown.
- **Cascade.** A new free window is placed by `stack/place.rs`: the first centred, each further one 32 px down and right of a taken corner (there before; tested in `tests/model/stacking.rs`).
- **Remembered sizes and places.** When a free window with an app id closes (not a dialog, not maximized or fullscreen; a snapped one as it was before), its size and its place from the usable area's corner are kept by app id (`Model::remembered`); the next window of that app opens there, kept inside the usable area, unless a rule says where. With a state file (`[stacking] state_file`, else `METATOR_STATE_FILE`) they are read at start and written after an update that changed them (`state_file.rs`, JSON, written through a temporary file).
- **Keeping windows on screen.** When an output's usable area changes (a resolution, a bar), free windows no longer wholly on it are moved back onto it, and shrunk if larger; windows of an output that goes away were already carried over and kept inside (see Outputs).
- **On top.** `toggle-always-on-top` (and the window menu's "Always on top"): the window is stacked above every other window, fullscreen ones excepted (and its dialogs above it).
- **On all workspaces.** `toggle-on-all-workspaces` (the menu's "On all workspaces"): the window goes along to whichever workspace of its output is shown (`Model::carry_sticky`, at the start of every `targets`); such a window is free (it is taken out of the tiled layout in tiling mode). Tiling it again ends it.
- **The scratchpad.** `move-to-scratchpad` takes the focused window out of the layout (free) and hides it (minimized, but not listed by the switcher and the overview); `toggle-scratchpad` brings the scratchpad's last window to the focused output's shown workspace, centred at its size, on top and focused, and hides it again when pressed with it shown there. Tiling it again takes it out of the scratchpad.
- **A window's process.** limen says the pid of a window's client (`limen_window_v1.pid`, from its socket's credentials, before the window's first update; not for sandboxed clients, and an X11 window's is xwayland-satellite's). It is `WindowInfo::pid`, the socket's `windows[].pid`, and `pid` of a window for scripts (`metator.state()`, the windows rule functions get). `[[rules]]` do not match on it: a pid is not something a configuration file can name.
- **Window swallowing** (a terminal's tile taken by the window it started, given back when that closes) is not built, though the pid would now tell metator which window started which (`/proc/PID/stat` up to a terminal's window). What it needs beyond that is not small: a way to put one window in another's exact place in every layout (a `Layout::replace`; inserting next to the active window and removing the terminal does not give the same place in a column of several windows or in master and stack), a hidden state of its own that the invariants know (I-L1 and I-F1 hold for minimized windows only), the terminal's place kept across a restart (the tag), and answers for what a swallowed terminal does when it is moved, minimized, closed or put on another workspace while hidden. Until then a script can read `pid`.

## Opening a window

`model/open.rs`, in this order:

1. Window rules are merged for the window (below).
2. The workspace: a dialog (a window with a parent) opens on its parent's workspace; otherwise a rule's output and workspace, or the shown workspace of the focused output.
3. Floating: a rule says so, or the window is a dialog, or it cannot be resized (minimum size = maximum size). Floating windows stay out of the tiled layout and above it.
4. Free geometry: a rule's size and position; else, for an app seen before, where its last free window was (see "Free windows"); else, for a floating window, centred over its parent (or its output): until it commits its first size it is proposed 0 × 0 (it picks its own) and centred again on that commit, which limen shows in the same frame as the first buffer. Other windows get a cascade place when they first need one.
   A rule's `snap` puts it in that zone (or maximizes it), `always_on_top` and `all_workspaces` set those flags (the latter makes it free), and `layout` gives its workspace that layout when it is the first window there.
5. Focus: the new window takes focus if its workspace is shown and no rule says otherwise. On a hidden workspace it is remembered there. Without focus, the view does not scroll to it and in stacking mode it opens behind the focused window.

## Maximize and fullscreen

Both are flags of the window, set by actions (`toggle-maximize`, `toggle-fullscreen`), by the window's requests (`maximize_requested`, `fullscreen_requested` with an optional output, which moves the window there first) and by rules. Neither touches the free geometry or the slot, so leaving the state restores the window exactly.

- **Maximized**: a free window (stacking mode, floating) covers the usable area of its output; a tiled window's column takes the full width of the strip (its windows keep their height shares), as in niri, so the neighbours stay a column away. States: `maximized` (and `tiled_*` for the tiled case).
- **Fullscreen**: in both modes the window covers its whole output (the output's geometry, not the usable area), above every other window, with its dialogs above it. limen draws top-layer surfaces (the bar) above all nodes, and the protocol offers `limen_layer_v1.hide` for exactly this, so while a fullscreen window is shown on an output, metator hides the top-layer surfaces on that output (`Targets::cover`); overlay surfaces (notifications) stay. The bar's exclusive zone still counts, which is why the window covers the geometry rather than the usable area. State: `fullscreen`.
- Dragging a maximized free window takes it out of the state: it gets its own size back under the pointer, at the same relative place across (`stack/interact.rs`). Only once the pointer has moved 4 px with the button held (`grab::UNSTICK`; a snapped window likewise): a press, a click or a double click on the title bar never takes it out by accident, and a drag released before that leaves it maximized where it was.

## Pointer operations

`model/grab.rs` and `stack/interact.rs`. A grab starts from a pointer binding (Super + left drag moves, Super + right drag resizes by default) on the window under the pointer, or from the window's own `move_requested` / `resize_requested` (its client-side title bar or edges). Both go through the same code. limen reports the pointer position before the update that reports the press; the model finds the topmost shown window there.

The model asks for `start_pointer_op` on the seat and, where the window follows the pointer, `begin_direct` on its node. limen then takes the pointer from whatever had it (it gets `wl_pointer.leave`, its implicit grab ends) and says where the operation starts (`pointer_op_started`: the press of the held button, also carried by `move_requested` and `resize_requested`), which becomes the grab's start point; each update then carries the pointer's total motion from there (`pointer_op_motion`) and the model answers with `set_direct_position`. Because the motion is measured from the press, the point grabbed stays under the pointer even when the operation starts some pixels later (a title-bar drag starts after 4 px). Releasing every button (`pointer_op_release`, or the binding's `released` if the operation never saw one) ends it: the landing target, `end_direct` and `end_pointer_op` in one update.

- **Free windows**: a move follows the pointer exactly and lands where it is dropped (on the output under the pointer, whose workspace it joins), with no velocity, so it stays put. A resize takes the edges by where the window was grabbed (the outer thirds take that edge, a corner in the corners, the middle takes the nearest corner), within the size hints and at least 32 × 32. The edges that are not dragged stay put: the position is computed from the size the client commits, and since limen holds a buffer of a new size until the update that reported it is finished, the new position and the new buffer appear in the same frame. The window is told `resizing` meanwhile.
- **Tiled windows**: a move drags the window out of its slot while the layout keeps the slot; the drop place (`Grab::hint`) is recomputed with every motion, on the output under the pointer. On release the window moves there (another workspace or output included) and flies into its new slot with the pointer's velocity. The hint is drawn by `chrome/` (`wm/hint/hint.scn`). A resize changes the column's width (horizontal motion, as a fraction of the usable width) and the window's share of the column's height (vertical motion); no direct mode.

A grab ends early, leaving the window at its target, when the mode switches, the window goes floating or fullscreen, moves to another workspace or output, or its output goes away; when the window closes, only the operation ends.

## Touchpad gestures

`bindings/gesture.rs`. metator makes two swipe bindings on every seat (`limen_seat_v1.get_gesture_binding`, without modifiers): three fingers and four. limen gives such a gesture to metator alone, from begin to end, as totals since the begin with the updates.

| Gesture | What it does |
|---|---|
| three fingers left or right | the focused output's strip of scrolling columns follows the fingers: its group (see Outputs) is in direct mode and put where the fingers have moved it, held back past either end (it moves a third as far there). On release the view stays where the fingers left it, carried on by the release speed (0.12 s of it), and the column then in the middle of the view takes focus (its window that had focus last); the view then shows that column whole as it always does, and `end_direct` hands the group to its spring with the fingers' speed (`Command::ScrollStrip`). In the other layouts and in stacking mode nothing follows the fingers: a swipe of 80 px, or a shorter one released at 600 px/s or faster, focuses the window on the side the fingers bring in (fingers to the right: the one on the left) |
| three fingers up or down | the workspace below (up: the content follows the fingers) or above, past the same thresholds |
| four fingers up | opens the overview of the focused output; down closes it |

A swipe's axis is decided once the fingers have moved 16 px, and kept. A cancelled gesture (a finger more or less) does nothing, and a strip it moved springs back. While the overview or the switcher is open, three fingers do nothing. Gestures act on the focused output, as the keys do, not on the one under the pointer. A gesture that begins while the strip is still moving starts from the strip's target, so it may jump there first. There is no place for gestures in `metator.toml` yet, so they are fixed; the thresholds are constants in `bindings/gesture.rs`.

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

Four more rule keys (`rules::Rule` has them, `policy.rs` takes them from victi-config's `Rule`):

```toml
layout = "monocle"               # the layout of the workspace it opens on, when it is the first window there
always_on_top = true             # kept above the other windows
all_workspaces = true            # on every workspace of its output (and free)
snap = "left"                    # its free geometry: "left" | "right" | "top-left" | "top-right" | "bottom-left" | "bottom-right" | "maximize"
```

Regular expressions are compiled here, not in victi-config, which has no regex dependency and only checks their delimiters. So a configuration that victi-config accepts can still be refused by metator when an expression does not compile (`rules[N]: invalid regular expression ...`). It is then treated like any invalid file: at start metator uses the default configuration, on a reload it keeps the last good one, and the error is logged. A rule that matches every window is written `app_id = "*"` (victi-config requires a matcher).

Rules apply once, when a window opens, with the app id and title it has then (limen sends both before the update that announces the window). Matching by glob covers almost every real rule and is what people write without thinking; regular expressions (between slashes) are there for the rest.

`toggle-maximize`, `toggle-fullscreen`, `move-window-to-output-left`, `move-window-to-output-right` and `focus-workspace` are bindable actions of `metator.toml` like the others (`focus-workspace` takes `workspace = N`, from 1, as `spawn` takes `command`), and run from the shell's socket too. Default chords: `Super+M` maximize, `Super+Shift+F` fullscreen, `Super+Ctrl+Shift+Left|Right` move the window to the output on that side (beside `Super+Ctrl+Left|Right`, which focus it), `Super+1` to `Super+9` show workspace 1 to 9.

## Layouts, stacking, named workspaces and their actions

These are tables and actions of `metator.toml` like the rest, defined by victi-config (its `docs/architecture.md`, "Layouts, stacking and named workspaces in `metator.toml`", has the schema, the ranges and the defaults; `victi-config defaults metator` prints the commented file). `config.rs` turns them into what the model takes (`layout_params`, `layouts`, `snap_settings`, `named_workspaces`, `state_file`), at start and again whenever the watcher delivers a changed file:

| Setting | Taken by | A live change |
|---|---|---|
| `[columns]`, `[layout.master_stack]`, `[layout.spiral]` | `LayoutParams` of the model (`Input::Params`) | every workspace's layout takes the new parameters |
| `[layout] default`, `cycle` | `Model::set_layouts` | the empty workspace at the end of each output takes the new default; workspaces that exist keep their layout |
| `[stacking] snap`, `snap_edge`, `snap_corner`, `magnet`, `remember` | `Model::set_snap`, `set_remember` | applies to the next drag |
| `[stacking] state_file` | `Wm::state_file` (else `METATOR_STATE_FILE`) | the new file is read when it exists and written from the next change; none stops writing |
| `[[workspaces]]` | `Model::set_named_workspaces` | new names are made; a workspace whose name went from the file is an ordinary one again (and goes when empty) |
| `[[rules]]` `layout`, `always_on_top`, `all_workspaces`, `snap` | `rules::Rule` (`policy.rs`) | applies to the windows that open after |

The actions are `victi_config::Action` variants: `bindings::actions::dispatch` maps each to a model command, a program, one of the chrome's (switcher, overview) or a workspace by name, and `bindings::actions::parse` gives the same names to the shell's socket (`docs/ipc.md`). Their default chords are victi-config's (`Super+Shift+Space` and `Super+Ctrl+Space` for `next-layout` and `previous-layout`, `Super+Shift+Up` and `Down` for `swap-up` and `-down` since left and right are `move-column-left` and `-right`, `Super+I`, `Super+Shift+I`, `Super+O`, `Super+R`, `Super+Shift+R`, `Super+W`, `Super+C`, `Super+Ctrl+Page_Up` and `Page_Down`, `Super+Alt` and an arrow for the four snaps, `Super+Shift+T`, `Super+Shift+A`, `Super+Alt+Shift+Left` and `Right`, `Super+grave`, `Super+Shift+minus`, `Super+S`); `swap-left`, `swap-right`, `move-column-to-output-left` and `-right` have none, and `set-layout` takes `layout = "grid"` and `focus-workspace` a number or `workspace = "web"`. A `[[bindings]]` list in the file replaces all of them, as it replaces the others; metator adds no chord of its own.

## Starting programs

`spawn` starts a program detached from metator: no standard input, its own process group, and a thread that reaps it when it exits. metator is a client of limen's window-manager socket, the privileged one that serves `limen_window_management_v1`. A program it starts must not inherit that socket, so its environment is changed:

- `WAYLAND_DISPLAY` is the socket of ordinary clients: `--client-display NAME` if given, else `METATOR_CLIENT_DISPLAY`, else metator's own `WAYLAND_DISPLAY` without a trailing `-wm` (limen's default name for the window-manager socket is the client socket's with `-wm` appended, so `limen-0-wm` gives `limen-0`). Without any of these (an own display that does not end in `-wm`), the program gets no `WAYLAND_DISPLAY`, and metator logs a warning at start.
- `WAYLAND_SOCKET`, `LIMEN_WM_DISPLAY` and every `METATOR_*` variable (`METATOR_SOCKET`, `METATOR_CLIENT_DISPLAY`, `METATOR_LOG`, ...) are removed.
- The rest of metator's environment is passed on.
- No descriptor but standard output and error (and standard input, which is `/dev/null`): between fork and exec every descriptor from 3 up is marked close-on-exec (`close_range` with `CLOSE_RANGE_CLOEXEC`, one by one on kernels without it). metator holds descriptors libraries opened without close-on-exec (a Vulkan driver's `/dev/udmabuf`, memfds, pipes) and, started by the session launcher, its privileged connection (`WAYLAND_SOCKET`); none of them reaches a program. Scripts' `spawn` and the socket's `action spawn` take the same path. The cost: with code between fork and exec, std forks metator instead of using `posix_spawn`, which copies its page tables while its other threads wait; programs are started on a key, a script's call or the socket, not in a loop, so that is paid rarely.

A started `metator msg` finds metator's socket from `WAYLAND_DISPLAY`, as the shell does; a `METATOR_SOCKET` that names another path does not reach it. A launcher that names the window-manager socket some other way passes `--client-display` or `METATOR_CLIENT_DISPLAY`. The client display also names the shell's socket (`metator-<client display>.sock`, see [docs/ipc.md](ipc.md)). The client display is worked out once, at start (`actions::client_display`); `actions::child_env` builds a program's environment.

## Focus

- **Modal dialogs** (`limen_window_v1.modal`, `WindowInfo::modal`): while a window has a modal dialog open (on its workspace, not minimized), focusing the window (a click, the switcher, the overview, focus moving back) focuses the dialog; the window comes up with it in stacking mode, and the dialog stays above it (dialogs are stacked above their parents). The parent is not dimmed.
- **History**: each workspace keeps the order in which its windows had focus. When the focused window closes, the one that had focus before it on that workspace takes it back (a dialog's parent, the window you came from); only without one does the tiled neighbour or the top free window take it. Showing a workspace again focuses what had focus there last.
- **Focus follows mouse** (`[focus] follows-mouse`): when the pointer position changes, the window under it gets focus, without being raised and only if it is wholly on its output, so the strip never scrolls under the pointer. limen reports the pointer position only with an update ("a pointer move alone starts no update"), so focus follows when the next update comes, not at once; see the protocol needs below.
- **Activation** (`[focus] on-activation`): `focus` always focuses and shows the window's workspace; `smart` (default) focuses a window on the shown workspace of the focused output and marks any other urgent; `urgent` only marks. Urgency is cleared when the window gets focus. limen reports activation and urgency (`activation_requested`, `urgent`; `Input::Activation`, `Input::Urgent`).
- **The bell** (`limen_window_manager_v1.bell`, `xdg_system_bell_v1`): the window's frame flashes (the frame scene's `bell` event); a window that does not have focus asks for attention until it gets it (`Input::Bell`). The shell hears every ring (a `bell` event on the socket) and sees the windows that ask for attention (`attention` in the state, `urgent` per workspace); see [docs/ipc.md](ipc.md). A window asking for attention has its frame's outline in the warning colour, a dot in the switcher and a ring in the overview.

## Workspaces

Workspaces are dynamic per output (above, "The model"). Besides:

- **Named workspaces** (`[[workspaces]]`, below): made when their output appears (by connector name, the first output without one), at the top of it in the order named, with their own layout if given. They stay when empty; the empty one at the end is never a named one. A named workspace goes with its output's windows when the output goes and comes back with them. `focus-workspace NAME` (a word that is not a number) shows it wherever it is; the shell sees `name`.
- **Moving a workspace to another output**: `move-workspace-to-output-left` / `-right` take the focused output's shown workspace (not the empty one at the end) to the output on that side, before its empty one, and show it there; free geometry moves along, focus stays on its window.
- **Back and forth**: each output remembers the workspace it showed before the one it shows (`Output::previous`, noted at every update); `focus-workspace-previous` (Super+grave) shows that one, so pressing it again comes back.

## Outputs

Outputs are keyed by a name that survives unplugging: the connector name (`DP-1`) that limen sends with each output (`limen_output_v1.name`), which is the key the model gets the output with (`MirrorOutput::key`); a name that changes later goes in as `Input::OutputKey`. Without a name (another compositor) the key is `wl_output-N`. A key that changes pulls back the workspaces that came from an output with that key. The monitor's make, model and serial number (`limen_output_v1.identity`) are its identity when a serial number is there (`MirrorOutput::identity`; two monitors of one kind without serial numbers cannot be told apart, so they have none); it reaches the model as `Input::OutputIdentity`, before the output is added. A workspace that left with its output remembers both; a known identity decides where it goes back: to the same monitor on any connector (moved to another port), never to another monitor plugged into its old connector. Without an identity on either side the connector name decides.

When an output goes away, its workspaces move to the focused output (before its empty workspace, not shown), remembering where they came from; free geometry moves along (the same offset from the usable area's corner, kept inside it) and the original geometry is saved. When an output with that key appears again, its workspaces come back (except one the user is looking at on the other output), with the free geometry they had there, and an output that shows nothing shows the first of them. `move-window-to-output-left/right` and dropping a dragged window on another output move single windows; focus follows.

**A strip stays on its output.** A workspace's tiled windows live in global layout coordinates, and scrolling columns put most of them past their output's edges; limen draws a node wherever it is, so before this the columns scrolled out of the left monitor were drawn on the right one (the maintainer's first session: "scrolling is not really infinite like in niri, my windows go onto the second monitor"). Each workspace on an output now has a strip (`Targets::strips`): one group node (`limen_window_manager_v1.get_group`) placed at the strip's scroll and confined to the output's usable area (`limen_node_v1.set_output(output, usable_area)`; the whole output while the overview is open there, the bar being hidden then). The strip's tiled windows (not fullscreen, not being moved with the pointer, whose drop decides the output) are in the group (`set_group`) and placed relative to it, so scrolling moves the group alone, and limen cuts whatever lies past the output's edge, decorations included, also while the group or a window moves with its spring: nothing of one output's strip is drawn or takes input on another. A window that leaves the strip (floating, fullscreen, dragged, another workspace) leaves the group in the same update; where its own position changes frame of reference, a moment of direct mode moves it there without moving it on screen (`begin_direct`, `set_direct_position`, `end_direct(0, 0)`), and a window dropped into a strip has its held position moved likewise, so it flies on from where it was let go. A workspace without an output is confined to nothing (`set_output(null)`); a group goes with its workspace. Free and floating windows are never confined. The model's hit test and the shell's socket cut the same way (`Model::drawn_rect`, invariant I-G7), so a column off its output is under no pointer anywhere. `tests/e2e/strip.rs` scrolls five columns on the left of two outputs and finds nothing of them on the right one, at rest and in every frame limen drew there meanwhile.

## The update sequence

Between updates, event handlers only record: the mirror keeps what the compositor says, and model inputs and pressed bindings are queued in arrival order. On `update_start`, a pending configuration is applied, outputs that appeared or changed are given to the model, then what `wire.rs` adds (a pending policy from a new configuration, output geometry and connector names, changed window properties), then the queue (new windows completed with what the mirror knows about them). Bindings are registered on new seats. The model computes targets, and only what differs from what was last sent goes out: new nodes (with the spring), positions, proposed sizes, states (tiled, maximized, fullscreen, resizing), show / hide, stacking (everything from the first node out of place upwards is put on top), focus, pointer bindings on new seats, opacity, hiding the bar under a fullscreen window, then the model's effects (close requests, pointer operations, direct mode), then `update_finish`, then the new state for the shell. No update-state request is ever made outside an update. Configuration changes from the watchers and actions from the shell's socket are kept and an update is asked for with `update_dirty`. The main loop polls the Wayland socket, the `metator.toml` watcher's wake socket and the inbox (`inbox.rs`: the shell's socket).

### Nothing slow inside an update

limen ends a window manager whose update stays open 10 s (`unresponsive`), and the main loop blocked anywhere holds up the next update just the same. So metator's thread never waits on anything unbounded or slow, inside an update or between two; each wait it does have is bounded far below limen's limit:

| What | Where it runs | Its bound in an update |
|---|---|---|
| a frame redrawn in step (`Commit::wait`) | main thread | 250 ms for all frames of the update together (`METATOR_FRAME_WAIT_MS`, capped under limen's 300 ms hold); a frame that misses it catches up later |
| a script's call (layout, rule, hook, binding) | main thread | 100 ms a call (`[scripts] budget_ms`), a file's top level 1 s when it is (re)loaded (`load_budget_ms`); hooks run at most 4 rounds an update. The sum is not bounded by the number of scripts: an update costs at most 1 s per file reloaded plus 100 ms per call (each scripted layout arranged, each rule, each hook in each round); the watchdog names the step (`the scripts' start of the update`, `the scripts' hooks`, `the targets` for layouts) |
| starting a scene (`Scene::start`, `Instance::attach`: a Vulkan surface, the first one makes the graphics instance and asks the driver for its cards) | a thread per start (`metator-scene`) | none: `Stage::start` returns at once; what is asked of the scene meanwhile waits in its slot, a redraw asked for meanwhile is a ticket the update waits for within the 250 ms above |
| stopping a scene (`detach`, 2 s a sheet at most; dropping the instance joins its render thread, unbounded) | a thread per stop | none: the role (decoration, shell surface and its node, the menu's `xdg_popup` and `xdg_surface`) is destroyed at once, the `wl_surface` once the render let go of it; a scene stopped while it still starts lets go of its surfaces once its starting thread is done with them (`Stage::stop` keeps the closure for that thread), never under it |
| an icon looked up (scaena reads the icon theme folders, again for a name not found) | `metator-icons` | none: the letter until it is found, the answer asks for an update |

The first real session showed why. Under a load average of 30 on 12 threads (two 1080p monitors, an RTX 4060), limen ended metator 516 s in: an update stayed open 10 s. Measured since on the same machine and load with the scenario of `tests/e2e/stall.rs` (eight windows a round, two outputs, a terminal running `btop`, the switcher and the overview), metator as installed kept updates open up to 5.3 s; the steps were exactly those of the table, run on the main thread: stopping the switcher's and the overview's scenes (detach up to 2 s a sheet, then the join, up to 1.5 s more), looking up the icons of the switcher's windows (up to 1.6 s each, again every 5 s for a name not found), starting and attaching a frame's scene (up to 0.7 s). None of them has a bound that keeps their sum under 10 s. With them off the main thread the longest update in the same run was 0.58 s.

The watchdog (`watchdog.rs`) is the check that this holds: the main loop says which step it is in, and a thread of its own logs an error with that step once an update has been open 2 s (and every 2 s after), and a warning with the slowest step when a finished update took over 500 ms. Once an update has been open 1 s it also logs every thread's stack, once (`stacks.rs`: each thread is sent a signal whose handler records its return addresses with glibc's `backtrace` into a buffer set aside for that, and the watchdog's thread names them from metator's symbol table and the libraries' dynamic symbols; a thread that does not answer in 100 ms is listed with its state and wait channel), so the next stall like a soak run (an update held 10 s once in 3000 window openings on the GPU, with metator as it was before the table above) says what held it. `METATOR_TEST_BREAK=KIND:hang` makes the first scene of a kind take 30 s to start and 30 s to stop, as a render that does not answer would; `tests/e2e/stall.rs` opens and closes the overview and the switcher that way, opens a window meanwhile and checks that it is framed within 5 s, that no update was open 2 s (sampled through limen's debug socket all along) and that limen kept metator. Before, limen ended metator in that test exactly as in the session.

Window boxes follow the content (`set_size` is never sent): metator proposes sizes, and limen animates the box to the size the window commits.

### Taking over

When metator starts while windows exist, limen announces them in its first update in stacking order, bottom to top, and tells for each placed window what the previous window manager left of its node (`current_node`, `current_clip`) and, on the seat, which window has focus (`focused_window`). metator adopts that instead of assuming:

- windows enter the model in announcement order, so the mirror's stacking order is limen's and nothing is restacked unless the model wants another order (a node made later for such a window, which keeps its old place, makes the next update state the whole order);
- a new node's "last sent" position is the one it keeps, so an unchanged position is not sent again; nodes start shown, also those the previous window manager hid, so a visible window needs no `show`; a scale, opacity or clip the previous one left on a node (its overview, a frame) is reset when the node is made;
- the focused window becomes the model's focus (as a click would) and counts as already sent;
- windows go back to their workspaces: metator keeps with every window where it is (`limen_window_v1.set_tag`: `metator ws=DP-1:2`, plus `min` when minimized and `name=web` on a named workspace, which takes it back by name), limen tells the next window manager (`tag`), and the model (`Input::Restore`, right after the window opens) puts it on that output's workspace of that index, the workspaces made again in the order of their indices (so an index whose windows are gone leaves no gap) and the shown one being the one its tag says its output showed (an older tag: the one a shown window was on); minimized ones come back minimized.
- and as they were (`model/saved.rs`, `wire::write_tag`; A restart used to move the shown workspace, tile floating windows and forget stacking mode). After `v=2` the tag carries the rest of the window's state that limen does not keep: `on` (its workspace was the shown one), the mode, its workspace's layout (`lay=`), its place in it (`col=COLUMN,ROW`, the column's own width `w=`, its height share `h=`, `tab`, `cact` for the active row of its column, `act` for the layout's active window) and the strip's scroll (`sc=`), `float`, its free geometry from the usable area's corner (`free=X,Y,W,H`), a snap zone and the place it had before (`snap=left:X,Y,W,H`), `max`, `full`, `top`, `all`, `scratch`, and its place in the workspace's focus history (`seen=`). The name stays last and is cut so the tag stays within the protocol's 1024 bytes. A restarted metator puts each window back with all of it: the mode from the first tag, each workspace's layout, the columns made again as they were among the windows restored (`Layout::placed`, `Layout::restore`), the scroll, the history; the targets it computes are the ones the old metator had (invariant I-R3), so nothing moves. An older metator reads the workspace and `min` of such a tag and passes over the rest; a tag an older metator wrote is read as before. A window the previous window manager hid without a tag of metator's (nothing says why) comes back minimized, so it does not cover the shown workspace and the switcher and the overview bring it back.

Outputs carry their connector name and identity (make, model, serial number), kept in the mirror (`MirrorOutput`); the identity recognises a monitor that comes back on another connector (see Outputs).

## Drawing

Frames, the window menu, the switcher, the overview and the drop hint of a tiled drag are `scaena` scenes from `victi-shell/wm/` (`frame/`, `menu/`, `switcher/`, `overview/`, `hint/`). metator links scaena as a library (`pleamar::embed`, scaena's `victi/library.md`) and runs them on its own Wayland connection (`chrome/`): one `Host` on the connection, one `Events` queue whose descriptor the main loop polls, each scene file compiled once, one instance per frame and per open menu, switcher, overview (two: backdrop and overlay) and drop hint.

Where the scenes are (`chrome/lookup.rs`), the places the rest of the session looks, in order: `--scenes DIR`, `METATOR_SCENES`, `VICTI_SCENES` (what the session launcher gives every part), `PREFIX/share/victi/scenes` for a metator installed as `PREFIX/bin/metator` (where `just install` puts them), `$XDG_DATA_HOME/victi/scenes`, then `victi/scenes` in each folder of `$XDG_DATA_DIRS` (`/usr/local/share:/usr/share` when unset). A folder counts when it has `wm/frame/frame.scn`; one named explicitly (the option, `METATOR_SCENES`) is taken even without it. The log says which folder and why (`scenes: DIR (from VICTI_SCENES)`), or every place looked in and that frames, the switcher and the overview are off. Without scenes (none found, `--no-scenes`) nothing is drawn and windows keep their own decorations.

**Sizes from the scenes** (`chrome/sizes.rs`). What metator needs before it draws (a frame's border and reach, which make the window's box; the switcher's card, rows and thumbnail box; the menu's rows; the overview's grid) are the scenes' own `let`s (`frame_border_width`, `sw_row`, `ov_label`...; the list is in victi-shell's `docs/architecture.md`), read with `Scene::let_value` when the stage starts, before any instance. A `let` is worked out with the facts the scene starts with, so these are the sizes at 11 pt; the ones that follow the text are multiplied by `font_size / 11` (the scenes' `ui`). A scene that does not say one gets metator's own default (`sizes.rs`), and the log says which.

### Frames

- **Who gets one.** A window whose `decoration_hint` is `prefers_server` or `no_preference` gets server-side decorations (`set_decoration_mode(server)`); `[[frames.rules]]` can force a frame on or off (never on a window that only draws its own). `[frames] enabled = false` turns them off. A tiled window that draws its own decorations keeps them, and gets the tiled border round them all the same (the `border` look on a decoration, its decoration mode left alone): every tiled window shows focus the same way. Not with `tiled = "none"` or a rule `frame = false`; a free one gets nothing (it has its own title bar and shadow).
- **Looks.** A free window (stacking mode, floating) has a title bar (title, minimize, maximize, close; `buttons` chooses which and on which side) and 2 px sides; a tiled one, by default, only a 2 px border that shows focus (`tiled = "border"`; `"title"` gives it the title bar, `"none"` nothing); a maximized window keeps its frame, with square corners (a free one its title bar: double click restores, a drag on it pulls the window out under the pointer, so the mouse always has a way out; the frame is part of the box that fills the usable area, so the title bar lies below the bar), and only a fullscreen window has none. (Before, a maximized window lost its frame: a framed window whose app draws no title of its own then had nothing left to drag or double click, and in the first real session its owner saw the title "go up behind the bar".) The title bar is `title_height` (32) high and grows with the font size. Rounded corners (12 px outside); the window's content gets a node clip with the concentric radius (10 px), square under the title bar.
- **The box.** The frame is part of the window's box: layouts and free geometry place the outer box; `chrome_prepare` turns each target into the content box (position plus the insets, proposed size minus them, a proposed 0 stays 0), and what windows report goes the other way (committed size and size hints plus the insets, direct positions shifted by the content's offset). The model knows nothing of frames.
- **The decoration** is a `limen_decoration_v1` below the window: the outer box plus an 8 px *reach* on every side, invisible, where the resize edges are (limen draws the content above the decoration, so the decoration only gets the pointer outside the content). Offset `(-reach - left, -reach - top)`. scaena sets the surface's input region to the scene's zones, and limen hit-tests by input regions, so the reach takes the pointer only where the scene has a resize zone. Over an edge the scene names a resize cursor, which metator sets with `wp_cursor_shape_manager_v1` (limen serves it on the window manager's socket too).
- **In step.** A frame is drawn for the size the window committed (`dimensions`): in the update that reports a new size, metator redraws the frame at that size with `before_commit(sync_next_commit)` and waits for it (250 ms at most, under limen's 300 ms hold, which counts from the `update_start` that reports the size) before `update_finish`, so limen shows the window's new buffer and its new frame in the same frame. On a GPU scaena's frame commit carries an explicit-sync acquire point; limen keeps the window's buffer held until that commit is ready, so explicit sync stays on. A look change (maximize, a mode switch) redraws the frame round the current size in the update that changes it, before the client has resized. A redraw that misses its update catches up at the next one without waiting.
- **A new window shows with its frame.** limen shows a new window with the update that follows its first `dimensions`; its frame's first picture at that size is drawn in that update with `sync_next_commit`, as for a resize. If that picture misses the update (the frame's first picture takes up to 350 ms on lavapipe: a new instance, the first in the process), metator hides the window's node in that same update (`chrome.held`; the window is not on screen yet, so nothing flickers) and shows it in the first update after the frame's picture at that size was committed (`Stage::presented`), so the first frame on screen has both. A window is held at most 1.5 s (`HOLD_FOR_FRAME`), then shown without its frame rather than not at all (logged). Measured with every frame limen draws (`record-frames`): before this, 1 or 2 frames on screen showed a new window without its frame on lavapipe; since, none.
- **Facts.** The scene gets every length from metator (`frame.*`, see `wm/frame/frame.scn`), the window's title, app id and states, and the theme facts of `lib/theme.scn` from victi-config's `victi.toml` (`[appearance]`: scheme, accent, font, font size, reduced motion, high contrast), live.
- **What the frame asks** (scaena's typed `wm_*` events): close (`close`), maximize (a double click on the title bar, or the button; toggles), minimize (the window is hidden and leaves the tiled layout until the switcher or the overview brings it back), the window menu (a right click), move (a press on the title bar) and resize (a press on an edge or corner).
- **Moves and resizes from a frame are pointer operations of limen's**, as Super + drag and windows' own move and resize requests are (`Input::FrameGrab`, from the press on the frame). A move starts once the pointer has moved 4 px with the button held, so a double click reaches the frame as two clicks. Earlier metator drove these grabs itself from the frame's own pointer events, because limen's operation left the frame's implicit grab behind; now that limen ends that grab, sends `leave` and measures the motion from the press (`pointer_op_started`), its operation tracks exactly too and is the one path for every drag: the frame hears nothing of the drag (its scene gets the button's release with the `leave`), the window is in direct mode, the release velocity is limen's.

### When a scene stops

A scene instance can die: its render thread panics (scaena reports `Event::Failed`; a `Surface::configure` that failed under load on lavapipe killed the overview's backdrop about once in ten runs). metator then starts that part again (`chrome/revive.rs`): the frame of a window, the overview's backdrop or overlay, the switcher, the window menu, the drop hint. The dead instance is stopped and its surface let go of; the part is made again in the next update (a frame drawn in step at the window's size; the overlay focused again; the menu's scene started anew on its popup, which keeps its grab), and a frame's old decoration keeps its last picture until the new frame has drawn, so the window is never without one. The first restart is immediate; one that fails again within 30 s waits 250 ms, then twice as long each time, at most 5 s, and never gives up (a timer through the inbox wakes the loop). The log says which part stopped, why, and when it starts again. `METATOR_TEST_BREAK=frame,overview,...` (and `KIND:hang`, see "Nothing slow inside an update") breaks the first instance of each kind named on purpose (it is asked for a size no card draws, so its render fails as it would by itself), for the end-to-end test; only for scenes that draw through a swapchain (everything on lavapipe, the shell surfaces on a GPU): a frame painting into dmabufs of its own would hand limen a buffer it cannot import, a protocol error that ends the connection.

When the connection itself goes (limen closed it, or ended the window manager with a protocol error), every scene finds its surface gone at once, and scaena's render threads used to stop with panics about a missing graphics driver (found in a soak run). metator now ends with one line saying the compositor closed or ended the connection and that the session starts it again; it leaves the scenes as they are rather than stopping them (stopping one joins its render thread, which may be stuck in the driver), and its panic hook says a scene thread's panic after the connection went at debug level only (`conn::connection_gone`, which also polls the connection's descriptor for a hang-up, so a render thread that notices first is covered).

### The window menu, the switcher, the overview, the drop hint

They are `limen_shell_surface_v1`s; metator places their nodes (no motion), gives them the keyboard (`focus_shell_surface`) and gives it back to the focused window when they close. metator lays them out and hit-tests pointer and keys itself (`menu.rs`, `switcher.rs`, `overview.rs`); the scenes draw what the facts say.

- **Window menu** (right click on a title bar): Minimize, Maximize or Restore, Fullscreen, Float or Tile (tiling mode), Move to the workspace above or below (when there is one), Close. Up, Down, Home, End, Return, Escape; the pointer selects and clicks. An `xdg_popup` of the window's frame (`limen_decoration_v1.get_popup`), anchored at the pointer, kept on the output by its positioner (slide, flip), grabbed (`xdg_popup.grab`) with the serial of the right click: limen gives it the keyboard and dismisses it (`popup_done`) on a press anywhere else, a window, a layer or the bare desktop, and gives the keyboard back to the focused window. It also closes on Escape, a choice or a press on another of metator's surfaces (same client: limen's grab lets those through). The scene starts on the popup's surface once its first configure is acked. There is never more than one: opening the menu while one is open (a second right click on the title bar, another window's frame, a window on another output) closes the open one first, and closing destroys the `xdg_popup` and its `xdg_surface` at once, in the same flush and before the new popup's grab, while only the `wl_surface` waits for the scene to let go of it. (In the released packages the popup itself waited for the scene's thread, so the new popup grabbed beside a popup still holding the grab; limen, with smithay, answers that with `xdg_wm_base.not_the_topmost_popup`, "xdg_popup was not created on the topmost popup", and ends the connection: a second right click bounced the whole window manager.) The menu also goes before its frame does (fullscreen, a look without a frame, the frame's scene dying, the window closing), never outliving the decoration it is a popup of. `popup_done` may come at any time and closes the menu: a press elsewhere, a grab limen refuses at once (while a layer surface has the keyboard exclusively, or without a press of metator's), the window unmapping. The switcher and the overview close it when they open. `tests/compositor/menu.rs` runs random sequences of all of this against a fake that answers as limen does; `tests/e2e/menu.rs` runs them under limen. Without xdg-shell on metator's connection it falls back to a card-sized shell surface metator places and dismisses itself.
- **The keyboard** (`hold.rs`). The switcher and the overview's overlay take the keyboard only once their first picture is on screen (an overlay of 0 × 0 that a scene could not draw on a rotated fractional output once held it, invisible); one that has not drawn within 3 s closes. One given the keyboard that the keyboard has not entered within 1 s closes, and one that loses it (`wl_keyboard.leave`: a lock screen, an exclusive layer, a window that took focus) closes, so neither stays on screen where Escape cannot reach it. A switcher never waits for the release of its modifiers to close: the modifiers that come with the keyboard's `enter` say whether they are still held, and a quick Alt+Tab switches even if Alt was up before the card had drawn.
- **Switcher** (`switcher-next`, Alt+Tab; `switcher-previous`, Alt+Shift+Tab): the windows of the focused output's shown workspace, most recently focused first (minimized ones too), the one before the focused window selected. While Alt is held, Tab and Shift+Tab move (each is the binding again); releasing the binding's modifiers focuses the selected window (it is shown again if minimized; seen through `wl_keyboard.modifiers` on the switcher's surface); Escape cancels, Return or a click picks. A centred card; each row a live miniature of the window, the app's icon, two lines (title, app id). The miniature is a `limen_view_v1` of the window, its node fitted with the window's proportions (as large as fits, never larger than the window) into the box the scene keeps (`sw_thumb_w` × `sw_thumb_h`, 96 × 60 at 11 pt) and stacked above the card (minimized windows too: a view shows a window whose own node is hidden); the scene draws a tile of the miniature's size behind it. Views take no input, so clicks reach the card. Views show dmabuf and shm windows alike (Firefox on the GPU, foot, zenity); a terminal's miniature is as dark as the terminal.
- **Icons** (`chrome/icons.rs`), in the switcher and on the overview's windows: the pictures the window gave for its icon (`icon_image`, the largest, written as a PNG in `$XDG_RUNTIME_DIR/metator-icons/IDENTIFIER.png` and given with a version, `?N`, so a new icon under the same name is read again; removed when the window closes), else the icon name it gave (`icon`), else the `Icon=` of the desktop entry its app id names (`APP_ID.desktop`, or the entry whose `StartupWMClass` is the app id), else the app id as an icon name. Names, desktop entries and app ids are looked up with the scene runtime's own lookup (`pleamar::embed::icon`: the GTK theme and what it inherits, hicolor and the common themes, pixmaps; at 48 px for scale 2), and the scene gets the file found; a name nothing installs (foot names its app id) finds none. A miss is asked again after 5 s at the earliest, so a program installed meanwhile gets its icon. Without an icon, the app id's first letter on a plate.
- **Overview** (`toggle-overview`, Super+Tab): the live windows themselves. metator gives each window of the focused output's shown workspace (minimized ones too, at most 24) a position and a scale on a grid (`set_scale`; the compositor animates them, with the window spring) and shows the scene twice: a backdrop below every window (the desktop frosted and darkened) and an overlay above them (each window's app icon on its bottom edge, labels, the selection ring, the workspace strip). The overlay takes the pointer and the keys: arrows move the selection, Return or a click picks a window (leaves and focuses it; picked when the button comes up where it went down), Escape or a click on nothing leaves, 1 to 9 or a click on the strip shows that workspace without leaving. With reduced motion the windows go to the grid and back without motion, and the scene appears at once.
- **Dragging a window to another workspace.** A window pressed and dragged more than 8 px follows the pointer (its node moves with its cell's offset, drawn above the other windows); over a workspace of the strip that pill lights (`ws.drop`), and let go there the window moves to that workspace (`Command::MoveWindowTo`, without following it: the overview stays on its workspace and lays out again). Let go anywhere else it goes back to its cell.
- **Typing to filter.** Text typed on the overlay (made by scaena with the keymap limen sends on metator's own `wl_keyboard`, composed: a dead key and the letter after it, Compose sequences, any layout) filters the grid to the windows whose title or app id has it, ignoring case (`overview::matches`); the others are hidden while it lasts. Backspace takes a character back; Escape clears the filter first and leaves only when there is none; while something is typed, digits and Space are text, not workspaces and picks. The scene shows the filter (`ov.filter`, `ov.filtering`).
- **Closing from the overview.** A middle click on a window, or Delete for the selected one, asks it to close; the grid closes the gap when it goes.
- The overview's new facts (`ov.filter`, `ov.filtering`, `ws.drop`, `ws.K.name`, `ws.K.named`) are only sent to an overview scene that declares them (`chrome::Can`); victi-shell's `wm/overview/overview.scn` has them, with a workspace's name in its pill instead of its number.
- **What is above the overview.** The overview is the whole output: while it is open the output's top-layer surfaces (the bar) are hidden, as under a fullscreen window (`Targets::cover`, `limen_layer_v1.hide`; the protocol has no request to stack a layer below a shell surface, so hiding is what it offers), and the grid uses the output's whole geometry. Overlay-layer surfaces (notifications) stay above it: they are short-lived and may matter now. Leaving shows exactly what the overview hid (a bar hidden for a fullscreen window stays hidden). The bar goes in the update that opens the overview and comes back in the one that leaves it, at once with or without reduced motion: limen cannot fade a layer surface.
- **Drop hint**: while a tiled window is dragged, a glass bar where the layout would put it, on an output-sized shell surface stacked just below the dragged window; it springs from place to place in the scene (at once with reduced motion) and fades out on release.

Keys on metator's surfaces are read by their Linux code (Escape, Return, Tab, arrows, Home, End, Backspace, Delete, digits): the same on every layout. What a key types is scaena's to make (`Stage::key`): metator hands its `wl_keyboard`'s keymap, modifiers and repeat to the `Host` (`Host::keymap`, `modifiers`, `repeat_info`) and each key to the sheet with the keyboard (`Sheet::key_event`), which gives it to the scene (its rules and logic hear it, with its keysym) and returns the text it typed, composed with the locale's compose table (dead keys, Compose); a key for a scene still starting is made with the host's keys (`Host::keys().translate`) and handed over with what waits for it, so each key is made once. metator links no xkbcommon of its own. The keyboard layouts the shell is told of are limen's (`limen_seat_v1`), not scaena's.

**Assistive technologies.** Each scene with something to read or press is a window of metator's on AT-SPI (`Instance::expose`, scaena's `victi/library.md`, "Assistive technologies"), lazy: on the bus only while an assistive technology listens (a screen reader has a listener from its start), so many frames cost nothing otherwise. A frame is "frame of" its window's title (its app id while it has none), renamed when the title changes, its buttons named by the scene (Close, Maximize, Minimize, the title bar, the resize edges) and pressed over AT-SPI as a hand would (the scene's `wm_close` reaches metator); metator says where the frame's surface is on the screen (`set_screen_position`: the content's corner plus the decoration's offset) as the window moves. The window menu is the dialog "Window menu", the switcher the dialog "Switch windows", the overview's overlay the window "Overview" (its windows as items by title, the workspace pills); the overview's backdrop and the drop hint are not told (nothing to read). The keyboard focus each has is AT-SPI's active window (`keyboard_focus`). metator's own selection in the menu, the switcher and the overview (`selected:` in the scenes) is not the runtime's keyboard focus (`focus.*`, scaena's `victi/focus.md`): metator keeps it, because it decides what a released Alt, Return or a click picks and the scenes only draw it.

### Settings

The frames' settings are `[frames]` and `[[frames.rules]]` of `metator.toml` (victi-config's `FramesConfig`, documented there; `victi-config defaults metator` prints them), live like the rest of the file; `ChromeSettings::from_config` compiles the rules' regular expressions, so a rule victi-config accepts can still be refused, and then the whole file is not applied, as for `[[rules]]`:

```toml
[frames]
enabled = true                       # server-side frames at all
tiled = "border"                     # tiled windows: "border" | "title" | "none"
title_height = 32                    # logical pixels; grows with the font size
buttons = ":minimize,maximize,close" # LEFT:RIGHT, each a list of close, maximize, minimize

[[frames.rules]]                     # every matching rule applies, in order
app_id = "org.gnome.*"               # glob or /regex/, as in [[rules]]
title = "*"
frame = false                        # true: a frame even if the window prefers its own
```

`switcher-next`, `switcher-previous` and `toggle-overview` are actions of `[[bindings]]` like every other (defaults Alt+Tab, Alt+Shift+Tab, Super+Tab); a press of one goes to the chrome with the chord's modifiers, which keep the switcher open while held. The same three run from the shell's socket (`action toggle-overview`), with no modifier held.

### What drawing needed from elsewhere

What the first frames asked of limen and its protocol, and where it stands (limen-protocols' third revision):

- **Done.** A synced frame commit with an explicit-sync acquire point keeps the window's buffer held until it is ready (the end-to-end test runs limen with explicit sync on a GPU). A pointer operation sends `leave` and ends the implicit grab of the press; `pointer_op_started` says where it starts. `wp_cursor_shape_manager_v1` on the window manager's socket. Input regions in hit testing (already so; tested for decorations, shell surfaces and layers). Popup grabs for popups of decorations and shell surfaces, with the keyboard given back to the focused window. A second view of a window (`limen_view_v1`), for the switcher. Tags kept with windows for a restarted window manager. Modality, the window's own icon (a name, and its images in a file descriptor) and the bell are reported, and used (focus, icons, attention; above).
- **scaena**: one glyph cache and atlas for all instances (each instance has its own, from 2 MB).

### What it costs

Measured on the test machine (a dev build with optimized dependencies, headless limen 1280 × 720, stub windows), metator's resident memory: 15 MB without scenes, whatever the number of windows. With frames on the GPU (RTX 4060, NVIDIA's driver; buffers in video memory, not counted here): 181 MB with one framed window (the driver, the device and scaena's pipelines, once per process), 190 MB with 5, 192 MB with 10, 197 MB with 20, so under 1 MB of resident memory per further frame, and two threads per frame (its render and its workshop). On lavapipe (software Vulkan, buffers in system memory): 159, 205, 257 and 364 MB, about 11 MB per further frame. A frame's first picture comes 71 ms after its instance starts for the first one in the process on the GPU (350 ms on lavapipe), then 5 to 10 ms (7 to 110 ms on lavapipe). A redraw at a new size is committed 2 to 50 ms after it is asked for on the GPU, 10 to 90 ms on lavapipe.

**Late redraws on lavapipe.** Measured in the end-to-end resize (24 steps of a Super + right drag, the test reading limen's state as fast as it can, metator, scaena and limen all rendering on the CPU): the time from asking for a redraw to its commit had a median of 46 to 140 ms and a 90th percentile of 210 to 250 ms over runs, so a few redraws hit metator's 250 ms wait. Two causes, and what was done:

1. *limen's hold ran from the commit.* During a resize the window commits its next size while metator is still in the update that waits for the previous frame, so up to 250 ms of the 300 ms hold were gone before metator even heard of the size; limen then released the buffer in the next update, while the frame was still being drawn ("hold timed out" 1 to 5 times a run). limen now counts the hold from the `update_start` that reports the size (at most four hold times from the commit, for a window manager stuck in an earlier update). Since then no hold times out in these runs, and most runs have no state with frame and window apart.
2. *The scene's own redraw is slower than the budget under load.* What is left is a redraw that takes more than 250 ms of CPU time; metator then finishes the update without it, limen shows the window's buffer, and the frame catches up at the next update (logged as `TimedOut`). That bound must stay: the hold is the window's own content frozen at its old size, and waiting longer for a renderer that cannot keep up makes the resize stutter for every window instead of drawing one frame late. metator cannot prepare earlier either: the frame is drawn for the size the client commits, which is known only with `dimensions` (a terminal rounds it to its cells), and scaena cannot draw a sheet without committing it. On a GPU none of this happens (0 late frames, 0 states apart in the same test).

## What the shell learns

The bar needs the list of workspaces (with their layouts and names), the focused window and the mode; the screenshot tool needs every window's geometry as drawn. metator serves them on a socket of its own, `$XDG_RUNTIME_DIR/metator-<display>.sock`: line-delimited JSON with `state`, `subscribe` (an event stream of what changed after each update) and `action NAME [ARGS...]` for every action, versioned; `metator msg ...` is its command-line client. [docs/ipc.md](ipc.md) describes it and how it maps to `ext-workspace-v1` once limen serves that. The socket's threads never touch the model: the main loop publishes a snapshot (`state_out.rs`) after every update, and actions reach the main loop through the inbox. Every window is in it with its box as drawn (`Model::drawn_rect`: where it is shown, a tiled window clipped to its slot) and its content inside the frame (`Chrome::content_of`, the frame's insets), with its flags.

## Scripts

The user's scripts (`~/.config/victi/metator/*.luau`) define layouts, rules, hooks, key bindings and actions in Luau, each in a sandboxed VM of its own with a memory cap and a budget per call; [docs/scripting.md](scripting.md) is the reference. They run only inside updates (layouts while the model arranges, rules in `open_window`, hooks after the update's inputs through `script::run::hooks`, bindings and actions where the update applies them) and for their own timers; what they ask for is data the model applies (`model::ScriptCommand`). `metator.toml` comes first: its `[[rules]]` apply before the scripts' rules, its `[[bindings]]` win a chord a script also binds.

## Tests

- `layout` and `model` are tested as pure code (`tests/layout`, `tests/model`): `tests/layout/layouts.rs` every list layout's rectangles, focus, swaps, drops, maximize and ratios, and what columns gained (presets, centring, tabs); `tests/model/layouts.rs` layouts per workspace through the model (monocle hiding, raised windows, dragging in a grid, whole columns to another workspace or output), `stacking.rs` snapping by pointer and keyboard, magnetic edges, the cascade, remembered places, outputs that shrink, on top, on all workspaces, the scratchpad, `named.rs` named workspaces, a workspace to another output, back and forth, the windows the shell sees, `opening.rs` the new rule keys.
- `tests/properties` (proptest) runs random input sequences over the whole model alphabet, restarts and configuration reloads included, and checks the invariants of [docs/invariants.md](invariants.md) after every update, with metamorphic checks (round trips, involutions, locality, idempotence), the layouts against their own updates and a reference grid, and the shell's socket under hostile input; `regressions.rs` keeps the minimal case of everything it found. `METATOR_PROPTEST_CASES=N` runs more cases.
- `tests/compositor` runs the whole of metator against a fake compositor in the test process, over a socketpair. The fake is strict about the update sequence (`sequence_order` for update state outside an update) and direct mode (`direct_state`), records every request, and reports outputs with connector names; the tests script outputs, windows, layers, key and pointer bindings, pointer operations and window requests, and check what metator sends and what the shell's socket says.
- `tests/chrome` tests what metator draws as plain data: frame geometry (insets, inner and outer boxes, decoration placement, clips, buttons, hit zones), the switcher's and the overview's state machines and layouts, the menu's card, the thumbnail box and fit, where the scenes are looked for, the restart pauses, icons (letters, pixels, desktop entries, which names exist).
- `tests/compositor/frames.rs` runs metator with a scene runtime that draws nothing (it commits the surfaces itself) against the fake, which then also serves `wl_compositor`, decorations, shell surfaces and views and posts `no_commit` for a `sync_next_commit` without a commit before `update_finish`: decoration mode, decoration offset, the redraw in step, the clip, a frame's requests (maximize, close, minimize), frames going with their windows, the switcher's and the overview's shell surfaces, the switcher's thumbnails, focus and scales. `tests/compositor/main.rs` also checks the tags metator keeps with windows and a restart that puts windows back by them. And what the first full session showed wrong: a new window whose frame's first picture is late stays hidden until it is drawn (never hidden when it is in time); a frame or the overview's backdrop whose scene stops is made again (the frame in step, its old decoration until then, a pause after a second failure); the overview hides the bar and not the notifications, and leaves a bar hidden for a fullscreen window hidden; a tiled window smaller than its slot is centred and one larger is clipped, with the frame round what shows; a window that draws its own decorations gets the tiled border; the switcher's icons (pictures written as a PNG, names, the letter); the bell flashing the frame; a modal dialog keeping the focus.
- `tests/e2e` runs metator against the real headless limen with stub clients, driven through limen's debug socket: the shell's state and events, a rule-floated window, a tiled window dragged to another column, a free window moved and resized with Super + drag, fullscreen hiding the bar, maximize, a program spawned from the shell's socket that opens its window on the client socket and gets none of metator's variables. It takes `VICTI_LIMEN` and `VICTI_STUB_CLIENT` from the environment and skips (with the reason printed) without them. `tests/e2e/frames.rs` also needs `VICTI_SCENES` (a victi-shell checkout) and draws the real scenes: pictures of two framed windows (focused and not) tiled and stacked, a resize during which every state read from limen has the frame at its window's size, a drag on the title bar (through limen's pointer operation, landing exactly as far as the pointer went), the resize cursor on a frame edge, a resize from the left edge, a double click that maximizes, the window menu as a popup of the frame (Escape closes it, a click on the desktop dismisses it), Alt+Tab with a live thumbnail per row, the overview and a pick, the close button. `VICTI_SCENARIO_GPU=hardware` runs it on the GPU, with limen's explicit sync on; the default is lavapipe, where a frame redraw sometimes takes longer than metator's wait under the test's load (see "What it costs"), so the resize check there only allows frames out of step after a redraw metator logged as late. `tests/e2e/outputs.rs` runs limen with several headless outputs (`--outputs`, two and three of different sizes and scales) and plugs them in and out through the debug socket (`output-add`, `output-remove`): workspaces per output, focus and windows moved between outputs, fullscreen on its own output, an unplugged monitor's windows moved over and back (by connector name, and by identity on another connector, not to another monitor on the old one), windows dragged across outputs in tiling and stacking mode; `frames.rs` has frames on two outputs (one at scale 1.5) and the switcher and the overview on the focused one. `tests/e2e/polish.rs`: every frame limen draws while three windows open (`record-frames`) has the window with its frame (it failed on lavapipe before the hold: 1 or 2 frames each run); the first frame's scene and the overview's first backdrop broken on purpose (`METATOR_TEST_BREAK`) come back; the overview hides a top layer and not an overlay one, and gives the bar back.
- `tests/e2e/stall.rs`: the first real session's sequence (a bar, windows opening and closing, a terminal printing as fast as it can when `E2E_STALL_FOOT` names foot, the switcher, the overview, the window menu) with limen's `wm.in_update` sampled all along from a second debug connection, no update open 2 s; and scenes that hang 30 s as they start and stop (`METATOR_TEST_BREAK=overview:hang,switcher:hang`) while a new window is framed within 5 s and limen keeps metator. `E2E_METATOR` runs another metator binary (an installed one) in any of these tests. `tests/e2e/maximize.rs`: a maximized window under a 40 px bar keeps its title bar below it (double click there and back, Super+M, a drag out under the pointer, the top edge, fullscreen alone over the bar, the bar restarting; a tiled window with the `title` look). `tests/e2e/strip.rs`: two outputs side by side, five columns on the left one scrolled both ways: the right output shows nothing of them, in screenshots at rest and in every frame limen drew there while they moved.
- `tests/compositor/wm2.rs`: layouts from the socket and a binding with the shell's view of them, a window snapped by a drag and back by the keyboard with its place written to a state file and read by the next metator, named workspaces with back and forth and a workspace moved to another output; `frames.rs` a tabbed column's frame (tab facts, a press on a tab) and the framed window's box and content on the socket.
- `tests/e2e/wm2.rs` (real limen, real scenes): every layout with 1, 3 and 6 windows (pictures, nothing overlapping or off the screen) and a drag in a grid, the socket's windows matching what limen draws; a tabbed column and a press on its tab; snapping by dragging to the left edge and the top edge with the preview on screen, the keyboard's quarter and back, a window kept on top; the overview: a window dragged onto the strip, typing to filter (scaena's text with limen's keymap), Escape, a middle click that closes. `tests/e2e/a11y.rs`: with limen's keymap US international a dead acute and an e filter by é, with a Russian one the keys filter in Cyrillic; on a private session bus with AT-SPI's launcher (skipped without dbus-daemon, at-spi-bus-launcher or python3 with Atspi), frames are on the bus only while a listener is, named "frame of" the title, with Close, Maximize and Minimize where limen shows them on the screen, Close pressed over AT-SPI closes the window, and the overview is a window "Overview" with the windows as items. With `VICTI_SCENES` pointing at victi-shell the tabs, the lighter snap preview and the overview's filter and drop target are drawn.
- `tests/script` tests the scripts as pure code: the sandbox (blocked globals, the memory cap, loops cut by steps and by time, through `pcall`, inside pattern matching), errors with file and line, disabling after repeated failures, garbage layout results (from Rust and from a script) never placing a window outside its area, `scripts/examples/grid.luau` against `grid.rs` on random inputs, scripted layouts, rules, hooks, actions, bindings, timers and the store through the model, the API against `metator.d.luau` and `docs/scripting.md`. `tests/compositor/script.rs`: script bindings registered and pressed, the configuration winning a chord, the socket's `script` requests, actions and events. `tests/e2e/script.rs`: under limen, the shipped centred-master chosen from the socket, a scripted rule floating a window, a script added while metator runs (pictures).
- Wider scenarios run against headless `limen` in `limen/tests` and `victi-session/tests`.

## First milestone

Connect, mirror windows and one output, one workspace, the columns layout with one column, focus follows the newest window, one key binding to close a window, one frame scene per window.

Built so far: all of that, frames included (`chrome/`), plus the window menu, the switcher, the overview, the drop hint, minimizing, and more than one workspace and output, the whole default binding set (including consume / expel / grow / shrink column, moving a window to the workspace above or below, and focusing the output to the left or right), the mode switch and floating windows; then (second round) the list layouts, the columns' polish, snapping and the rest of free windows, named workspaces, the overview's drag, filter and close, the scratchpad, and the windows on the socket.

Bindings: `keys.rs` takes the keysym of a chord from victi-config (`Chord::keysym`, one table shared by everyone) and only turns `Modifiers` into the protocol's mask. `actions.rs` maps each `Action` to a model `Command`; `grow-column` and `shrink-column` change the active column's width by 0.1 of the usable width. Moving a window to another workspace takes it out of the old layout (a floating window stays floating), puts it next to the active column of the new one, shows that workspace and focuses the window; the workspace it leaves goes away if it is now empty. Focusing an output picks the nearest one whose left edge lies left or right of the current one; with no window there, focus is empty and new windows open on that output. A window's frame is made in the update that creates its node.

## Protocol support that is not used yet

The protocol revision of 2026-11-29 added what metator asked for; metator receives it, and the logic that uses it is wired step by step.

- **The fourth revision.** Used: node groups and `set_output` (each workspace's strip, see Outputs), the primary output (`limen_output_v1.primary`: the session starts on it, workspaces whose output goes move to it when no other output has focus, the socket's `outputs[].primary`), keyboard layouts (`keyboard_layouts`, `keyboard_layout_name`, `keyboard_layout`, `set_keyboard_layout`: the socket's `keyboard` state and event, and `switch-layout`, an action of `[[bindings]]` with `keyboard_layout = "next"` or `N` and of the socket as `action switch-layout next|N`; no default chord, as xkb options already switch layouts), gesture bindings (see Touchpad gestures) and window pids (`windows[].pid` on the socket, `pid` for scripts). Not yet: window swallowing (see Free windows), pinch and hold gestures.

- **Focus follows mouse.** `limen_seat_v1.set_pointer_tracking(windows)` makes limen start an update with `pointer_window` when the window under the pointer changes. The mirror keeps `pointer_window` per seat; metator does not switch tracking on yet, so focus follows mouse still acts only when something else starts an update.
- **What is under a pointer binding.** `limen_pointer_binding_v1.pressed` carries the window under the pointer and the position, as drawn; metator still hit-tests its own targets.
- **Activation and urgency.** `activation_requested` and `urgent` on `limen_window_v1` go to the model as `Input::Activation` and `Input::Urgent`.
- **Pointer operations started after the button is up** get `pointer_op_release` at once from limen, so a `move_requested` whose button is already up ends.
- **Minimize** hides the window and takes it out of the tiled layout (`minimize_requested`, the frame's button, the window menu); the switcher and the overview list minimized windows and bring them back (`Command::FocusWindow`).

## Open

- A restarted metator places windows by their current node position, which with frames is the content's: a framed window then moves by its insets once.
- A restarted metator gets the arrangement back from the tags (see Taking over), but not what each workspace kept of its earlier layouts (`Workspace::stash`), a list layout's ratio or masters changed by hand, the scroll a maximized column will give back, or which workspace an output showed before (`focus-workspace-previous`).
- Rules apply once, at open; rules that follow a later title change (a browser tab) would need a policy for windows already placed.
- Window swallowing: the protocol says a window's process now; what is missing is metator's (see Free windows).
- Gestures are not configurable (`metator.toml` has no table for them), and act on the focused output rather than the one under the pointer.
