# metator

The VictiDE window manager: a separate process that tells `limen` where windows go. Tiling and stacking with one switch for the whole system, scrolling columns as the main layout, per-monitor workspaces. It also draws window frames, the overview and the window switcher.

- License: GPL-3.0
- Design: [docs/architecture.md](docs/architecture.md)

## Status

First version for milestone 1, tested against an in-process fake compositor (limen does not serve `limen_window_management_v1` yet):

- Binds `limen_window_manager_v1`, mirrors windows, outputs, seats and layer surfaces, and runs the update sequence; rebuilds its state from what the compositor announces, so it can be restarted, and takes windows over where they are (stacking, node positions and focus as limen reports them).
- Scrolling columns (niri-like) with gaps, per-output workspaces (always one empty at the end), focus, a system-wide tiling / stacking switch with free geometry remembered per window, floating single windows.
- Window nodes get position targets, proposed sizes, tiled states, stacking order and show / hide per workspace, moved by a critically damped spring (`src/motion.rs`).
- Key bindings from `metator.toml` (through victi-config); configuration changes apply live. Every action victi-config defines is implemented: focus, close, move / consume / expel / grow / shrink columns, switch workspace, move the focused window to the workspace above or below (the view follows it), focus the output to the left or right (by position), mode and floating toggles, spawn. Key names and keysyms come from victi-config (`Chord::keysym`); metator only converts modifiers to the protocol's mask.

Not built yet: frames and the overview (`ui/`, scaena), moving and resizing with the pointer, window rules, what the shell learns (`state_out.rs`).

```
metator [--config-dir DIR]      # METATOR_LOG=debug for more logging
cargo test
cargo clippy --all-targets -- -D warnings
```
