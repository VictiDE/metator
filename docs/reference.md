# metator: reference

The detail that the [README](../README.md) leaves out, as it stood in the README before 0.3.0: every feature at length, options, and how the tests are run. Where this page and the code disagree, the code is right.

The VictiDE window manager: a separate process that tells `limen` where windows go. Three modes with one switch for the whole system: scrolling columns (the default), tiling layouts and stacking (free windows); per-monitor workspaces. It also draws window frames, the overview and the window switcher.

- Design: [docs/architecture.md](architecture.md)

## Status

Tested against an in-process fake compositor, and end to end against headless limen:

- Binds `limen_window_manager_v1`, mirrors windows, outputs, seats and layer surfaces, and runs the update sequence; rebuilds its state from what the compositor announces, so it can be restarted, and takes windows over where they are (stacking, node positions and focus as limen reports them). What windows' tags cannot hold (earlier layouts of each workspace, back and forth, the focused output with nothing focused, the mode and layouts of workspaces without windows) is kept in a private state file in the runtime directory, of this compositor session only (`$XDG_RUNTIME_DIR/metator-<display>.state`).
- Scrolling columns (niri-like) with gaps, sized by their windows' size hints (a column at least as wide as its widest minimum and at most its narrowest maximum, heights shared within each window's minimum and maximum), per-output workspaces (always one empty at the end), focus, a system-wide mode (scrolling, tiling, stacking: `toggle-mode`, `set-mode`; docs/architecture.md, "Three modes") with free geometry remembered per window, floating single windows.
- Window nodes get position targets, proposed sizes, tiled states, stacking order and show / hide per workspace, moved by a critically damped spring (`src/motion.rs`).
- Switching workspace is one transition of both workspaces (`[motion] workspace` of limen.toml: `slide`, `fade` or `none`, with `[motion]`'s spring; at once with reduced motion): docs/architecture.md, "Switching workspace, drawn".
- Key bindings from `metator.toml` (through victi-config); configuration changes apply live. Every action victi-config defines is implemented: focus, close, move / consume / expel / grow / shrink columns, switch workspace, move the focused window to the workspace above or below (the view follows it), focus the output to the left or right (by position), mode and floating toggles, spawn. Key names and keysyms come from victi-config (`Chord::keysym`); metator only converts modifiers to the protocol's mask.

- Moving and resizing with the pointer (Super + left / right drag, and the windows' own move and resize requests): free windows in direct mode with edges by grab position and size hints; tiled windows dragged to another column or into one (with a drop hint), columns and window heights resized.
- Maximize and fullscreen (actions, window requests, rules), restoring the previous geometry; fullscreen hides the bar's layer while focus is on the window, and a fullscreen column stays a column of the strip that focus, swipes and the switcher go past and back to (as in niri).
- Dialogs and windows that cannot be resized float centred over their parent; floating windows stay above tiled ones. Size hints that contradict each other or exceed the output, and sizes of 0 × 0 or 1 × 1 that clients commit while they start, are taken with sense; no window is ever tiled into a rectangle of no size, also on an output too small for its windows.
- Window rules by app id and title (glob or regex): floating, size, position, workspace, output, column width, fullscreen, maximized, focus, opacity. Rules, the focus options and the pointer bindings are `[[rules]]`, `[focus]` and `[[pointer_bindings]]` in `metator.toml` (schema in victi-config's `docs/architecture.md`); they reload live with the rest of the file.
- Touchpad gestures: three fingers across scroll the strip with the fingers and focus the column they leave in the middle, up and down switch workspaces; four fingers up and down open and close the overview (fixed, see docs/architecture.md).
- Hot corners (`[hot_corners]`, none by default): the pointer resting in a monitor's corner runs any binding's action, once per entry, never with a button held, over a fullscreen window (unless asked), at the lock screen, or at a corner two monitors share (unless `inner = true`, and then only on its last pixel column). limen tells metator only when the pointer enters or leaves a declared corner (`pointer_regions`), so they cost nothing while the pointer is elsewhere (docs/architecture.md, "Hot corners").
- Focus history per workspace, activation policy (`[focus] on_activation`) and urgency, which limen reports (`activation_requested`, `urgent`). Focus follows the mouse (`[focus] follows_mouse`, off by default) through limen's pointer tracking, switched on with the setting. The pointer follows a focus a key binding moved (`[focus] warp_pointer`, off by default) through `limen_seat_v1.warp_pointer`.
- Several outputs, known by connector name (as limen reports it) and by the monitor's identity: windows of an unplugged output come back when it returns; moving windows between outputs. Each workspace's strip of columns is confined to its own output, so scrolled-out columns are never drawn on the neighbouring monitor. The primary output (`[[output]] primary = true` in limen.toml) is where the session starts and where workspaces go when their output is unplugged and no other has focus.
- Keyboard layouts: the socket reports them (`keyboard` state and event) and `switch-layout` (`next` or a number) switches, as a `[[bindings]]` action (no default chord) and as `metator msg action switch-layout`. Every window on the socket has the client's `pid` (scripts get it too).
- A socket for the shell with the workspaces, focus and mode, events and actions: [docs/ipc.md](ipc.md), and `metator msg`.

- Layouts per workspace as modules: scrolling columns (scrolling mode: centring, preset widths, tabbed columns), and tiling mode's master and stack, monocle, grid, spiral, dwindle ([docs/layouts.md](layouts.md)). The layouts, snapping, remembered places and named workspaces are `[layout]`, `[columns]`, `[stacking]` and `[[workspaces]]` in `metator.toml`, and the actions that drive them are `[[bindings]]` actions with default chords (all in victi-config, `docs/architecture.md`); they apply live.
- Free windows snap to halves, quarters and maximized (pointer with a preview, and keyboard), have magnetic edges, open where their app's last window was, stay on screen when an output changes; windows can be kept on top or on all workspaces.

- User scripts in Luau (`~/.config/victi/metator/*.luau`, live reload): layouts selectable by name, rules after `[[rules]]`, hooks on windows, focus, workspaces and outputs, key bindings, actions for the socket, timers, a store kept in the state file; sandboxed, with a memory cap and a budget per call, disabled after repeated failures with the built-in behaviour as fallback ([docs/scripting.md](scripting.md), types in `scripts/metator.d.luau`, examples in `scripts/examples/`).

Frames, the window menu, the switcher, the overview and the drop hint are drawn with victi-shell's `wm/` scenes (see docs/architecture.md), on metator's own connection with one registry. On AT-SPI the selection of the switcher, the overview and the window menu is the focus, as it moves.

```
metator [--config-dir DIR]      # METATOR_LOG=debug for more logging
metator msg state               # ask the running metator (docs/ipc.md)
cargo test                      # VICTI_LIMEN and VICTI_STUB_CLIENT also run tests/e2e against limen
cargo clippy --all-targets -- -D warnings
```
