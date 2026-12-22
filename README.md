<p align="center">
  <img src="docs/pictures/victide-logo.svg" alt="VictiDE logo" height="112">
</p>

<h1 align="center">metator</h1>

<p align="center">The VictiDE window manager: scrolling, tiling and stacking; frames, switcher and overview.</p>

metator is the window manager of VictiDE, a Wayland desktop environment written in Rust. It is a separate process that tells the compositor, [limen](https://github.com/VictiDE/limen), where windows go: which workspace, which place, which focus, and what the keys do. It also draws the window frames, the window menu, the window switcher and the overview, with [scaena](https://github.com/VictiDE/scaena) and the scenes of [victi-shell](https://github.com/VictiDE/victi-shell).

```mermaid
flowchart TD
    victi_session["victi-session<br/>launcher: starts the parts, keeps them running"]
    apps["applications<br/>X11 programs through xwayland-satellite"]
    limen["limen<br/>compositor"]
    limen_protocols["limen-protocols<br/>the limen_* protocol XML that limen and its clients share"]
    metator["metator<br/>window manager"]
    victi_shell["victi-shell<br/>bar, dock, lock, ..."]
    victi_portal["victi-portal<br/>screenshots, screen casts"]
    xdp["xdg-desktop-portal"]
    scaena["scaena<br/>scene runtime: draws their frames, panels and dialogs"]
    victi_settings["victi-settings<br/>the Settings window"]
    victi_config["victi-config<br/>settings schema and defaults"]
    files[("~/.config/victi/*.toml")]

    victi_session -->|"starts"| limen
    victi_session -.->|"starts"| metator
    victi_session -.->|"starts"| victi_shell
    victi_session -.->|"starts"| victi_portal
    apps -->|"Wayland"| limen
    metator -->|"window management, one client only"| limen
    victi_shell -->|"layer shell, glass"| limen
    victi_portal -->|"screen capture"| limen
    victi_portal <-->|"D-Bus"| xdp
    limen --- limen_protocols
    metator -->|"drawn with"| scaena
    victi_shell -->|"drawn with"| scaena
    victi_portal -->|"drawn with"| scaena
    victi_settings -->|"drawn with"| scaena
    victi_settings -->|"writes"| files
    files -->|"read by every part through"| victi_config

    classDef here stroke:#888,stroke-width:4px
    class metator here
```

You are here: **metator** (the node with the thick border). Solid arrows point from a client to what it uses; the launcher starts every part.

## Status

Version 0.3.1 (all nine VictiDE repositories carry the same version and are released together). Linux on Wayland, x86_64. Tested by the project's own suites on software Vulkan (lavapipe) and on one desktop computer: an NVIDIA GeForce RTX 4060 with NVIDIA's proprietary driver, one monitor, an Arch-based system. **Not tested:** AMD and Intel graphics (Mesa's drivers), laptops, more than one real monitor, sleep and resume, and a real screen reader. metator is tested against an in-process fake compositor and end to end against headless limen; several monitors only in those tests.

## What it does

- Three modes with one switch for the whole desktop: scrolling columns (the default), tiling (master and stack, monocle, grid, spiral, dwindle) and stacking (free windows that snap to halves and quarters).
- Workspaces per monitor, dynamic or a fixed number, and named ones; windows of an unplugged monitor come back with it.
- Key and pointer bindings, window rules by app id and title, focus options and hot corners, all from `metator.toml` and applied live.
- Window frames with buttons, a window menu, the switcher (Alt+Tab) with live miniatures and the overview (Super+Tab).
- Touchpad gestures: three fingers scroll the strip and switch workspaces, four open the overview.
- A socket for the shell and for scripts (`metator msg`): state, events, actions.
- User scripts in Luau: layouts, rules, hooks, bindings; sandboxed, with a memory cap and a time budget.
- A restart keeps windows on their workspaces and in their places.

## Install

metator is installed as one of VictiDE's packages, together with the others and at the same version. On Arch Linux, with the installer of the [latest release](https://github.com/VictiDE/victi-session/releases/latest), which installs every part (VictiDE is not in the AUR yet):

```
curl -fLO https://github.com/VictiDE/victi-session/releases/latest/download/install-victi.sh
bash install-victi.sh --dry-run   # checks and downloads; installs nothing
bash install-victi.sh
```

This repository becomes the package `metator`. Building from source and the build dependencies: [victi-session, "Install"](https://github.com/VictiDE/victi-session#install).

From source, the repositories build against each other by relative path, so they sit side by side:

```
git clone https://github.com/VictiDE/victi-session.git
sh victi-session/dev/setup.sh       # clones the other eight repositories next to it
cd metator && cargo build --release
```

## Use

The session launcher starts metator. From a terminal inside the session:

```
metator msg state                       # workspaces, windows, focus and mode, as JSON
metator msg action set-mode tiling      # run an action, as a key binding would
```

`metator --help` and `metator msg --help` list the rest; [docs/ipc.md](docs/ipc.md) describes the socket.

Settings are in `~/.config/victi/metator.toml`. A key binding, for example:

```toml
[[bindings]]
chord = "Super+Q"
action = "close-window"
```

A list of `[[bindings]]` in the file replaces the whole default list; the Settings window takes care of that for you. Scripts go in `~/.config/victi/metator/*.luau` and reload when saved.

## Documentation

| | |
|---|---|
| [docs/architecture.md](docs/architecture.md) | the design: the update sequence, the three modes, frames, hot corners, restarts |
| [docs/reference.md](docs/reference.md) | details kept out of this page: every feature at length |
| [docs/ipc.md](docs/ipc.md) | the socket: requests, events, actions |
| [docs/layouts.md](docs/layouts.md) | the layout modules and how to write one |
| [docs/scripting.md](docs/scripting.md) | user scripts in Luau; types in `scripts/metator.d.luau`, examples in `scripts/examples/` |
| [docs/invariants.md](docs/invariants.md) | what the window manager promises, and the property tests that check it |

## Tests

```
cargo test                                   # unit, property and fake-compositor tests
VICTI_LIMEN=/path/to/limen VICTI_STUB_CLIENT=/path/to/stub-client cargo test    # also end to end against headless limen
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## Known limits

- Touchpad gestures are fixed: no pinch or hold, no settings for them.
- No window swallowing.
- Several real monitors have not been tried, only made-up ones in tests.
- metator works only with a limen of the same version.

## Contributing and security

Report a problem in the issue tracker of the repository it belongs to; when it is not clear which part is at fault, use [victi-session's](https://github.com/VictiDE/victi-session/issues) and attach the output of `victi-session --version --all`. Changes come as pull requests against `main`. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` should pass.

Do not open a public issue for a vulnerability. Use GitHub's private vulnerability reporting on this repository: the Security tab, "Report a vulnerability".

## Licence

GPL-3.0-only: [LICENSE](LICENSE) is the text of the GNU General Public License, version 3. Behaviour and algorithms adapted from other projects are named in [THIRD-PARTY.md](THIRD-PARTY.md).

Logo: the VictiDE logo (`docs/pictures/victide-logo.svg`) is VictiDE's own artwork, Copyright (C) 2026 The VictiDE authors, under the GNU General Public License, version 3, as victi-settings (where it ships) records it.
