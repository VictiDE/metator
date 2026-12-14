# metator's socket (IPC version 1)

The shell (the bar, a launcher, scripts) learns from metator what the workspaces are, which window has focus and which mode is on, and asks metator to run actions. This is a socket of metator's own; see the end for how it maps to `ext-workspace-v1` later.

Code: `src/ipc/` (server and `metator msg`), `src/state_out.rs` (the state), `src/bindings/actions.rs` (action names).

## The socket

`$XDG_RUNTIME_DIR/metator-<display>.sock`, where `<display>` is the client display the shell connects to (`WAYLAND_DISPLAY` of the shell, for example `limen-0`). metator itself runs with `WAYLAND_DISPLAY` set to limen's window-manager socket (`limen-0-wm`); it drops a trailing `-wm` from the name, so both sides arrive at `metator-limen-0.sock`. A client display given to metator (`--client-display NAME` or `METATOR_CLIENT_DISPLAY`) is used instead, for a window-manager socket not named with `-wm`. A `WAYLAND_DISPLAY` that is a path counts by its file name. `METATOR_SOCKET` (a path) overrides all of this, on both sides.

A path past the 107 bytes a socket address holds (a long runtime directory) is bound and reached all the same, through a short name of its directory (`src/sockpath.rs`; `metator msg` and victi-shell use the same way).

The runtime directory is private to the user; the socket has no authentication of its own, with one exception: a program a plugin started (it carries `VICTI_PLUGIN_ID`, set by the shell's plugin host and by metator's `spawn` for a plugin's script, or descends from one that does; the peer's process as the kernel names it, `SO_PEERCRED`) may send only `state`, `version`, `subscribe` and `action` of the view's actions (victi-config's `look::manifest::METATOR_ACTIONS`), and is told the state and its events without a secret window's title; anything else is answered `refused` (`src/ipc/mod.rs`, `plugin_may`). Such a program finds no socket by itself (it gets no runtime folder); this holds one that knows the path. Every program a plugin starts runs in a box (victi-config's `run::boxed`: a user, PID and mount namespace of its own, below an anchor process named `victi:plugin` that nothing inside can see, signal or rename), so one that forks twice, leaves its session and clears its environment is still below the box, and the box is the plugin's too; an ancestry that cannot be read to its end is held the same way. A program a look's part ran is in a box of the look's (`victi:look`, scaena starts it so); a process below one may send only `version` and `action` of the view's actions (`look_part_may`), the only `metator msg` a part's `run` may name. What neither box catches: a program another one outside the box started on its behalf (the person's service manager over the session bus), which only a program a plugin's approval says can do anything can ask for. A socket file left behind by a metator that is gone is replaced; if another metator still answers on it, the new one does not listen (and says so in its log). metator removes the socket when it exits.

## Requests and replies

Text, one request per line. Words are separated by spaces; double quotes group words with spaces (`\"` and `\\` inside quotes). Every reply is one line of JSON: `{"ok":true,...}` or `{"ok":false,"error":"..."}`.

| Request | Reply |
|---|---|
| `state` | `{"ok":true,"state":STATE}` — the state after the last update |
| `version` | `{"ok":true,"version":1,"metator":"0.3.0"}`: `version` is the IPC version (it is raised only for a change older clients cannot read; fields are added without it), `metator` the program's, which is VictiDE's (`metator --version`) |
| `subscribe` | `{"ok":true}`, then the connection is an event stream (below); further requests on it are ignored |
| `action NAME [ARGS...]` | `{"ok":true}` once the action is queued; it is applied in the next update (metator asks limen for one). An unknown name or wrong arguments: `{"ok":false,"error":...}`. A name only a script defines (`metator.action`) runs that script's action, answered after the update that runs it; `set-layout NAME` takes scripted layouts too. `action overview ...` answers with what it does (below) |
| `script list` | `{"ok":true,"scripts":[...]}`: every script, its status, what it defines, its errors (`docs/scripting.md`, "The socket") |
| `script reload`, `script enable NAME`, `script disable NAME` | `{"ok":true}`; reload and enable answered after the update that loads |
| `script eval CODE` | `{"ok":true,"value":...}`, only with `[scripts] eval = true` |
| `corners` | `{"ok":true,"corners":CORNERS}` — the hot corners as the state has them (below) |
| `set-struts NAME OUTPUT LEFT TOP RIGHT BOTTOM` | `{"ok":true}`: room kept free at the sides of output `OUTPUT` (its connector name; `*` for every output), in logical pixels (0 to 2048 each), held under `NAME` by **the process that asked** while it runs: when it ends, they go (so a shell that dies leaves no room behind; metator learns the process from the socket's credentials and sleeps on its pidfd, nothing polled). A request from metator's own process (tests) or one whose process cannot be watched is held by its connection instead, until it closes. Another `set-struts` with the same `NAME` and output replaces them (from any process, which then holds them); all zero drops them. The same as an action, in the order victi-hypr (`hyprctl` for compat shells) sends it: `action set-struts TOP RIGHT BOTTOM LEFT [OUTPUT]` (CSS order; named after the asking process, `process PID`). Struts add to `[columns] outer_gap`, which the layouts keep inside the usable area: Hyprland's `gaps_out` is struts plus `outer_gap`. Struts of every name and `[layout.struts]` of `metator.toml` add up per side; windows are laid out in the usable area limen reports (what panels' exclusive zones leave) less them, and `outputs[].usable_area` says the result (struts that would leave less than a quarter of a side are cut). For a frame round the screen that is one surface: one `set-struts` with all four sides, instead of four thin layer surfaces |
| `clear-struts NAME` | `{"ok":true}`: drops the struts of `NAME` |
| `window-effect [--window ID] KEY VALUE`, `window-effect [--window ID] KEY default`, `window-effect [--window ID] reset` | `{"ok":true}`: an effect over one window (the focused one without `--window`; `ID` is the window's identifier, as `windows[].id`), over what `[effects]` and the window rules of `metator.toml` say, applied with the next update (`docs/architecture.md`, "Effects over windows"). `KEY` is `inactive-opacity` (0 to 1), `blur` (σ, 0 to 64), `corner` (0 to 64), `shadow` (`on`, `off`), `dim` (0 to 1, while the window has no focus), `tint` (`#rrggbb` or `#rrggbb,AMOUNT`), `saturation`, `brightness` (0 to 4) or `shader` (a WGSL file, or `none`); `default` takes the key back to the configuration's, `reset` all of them. Kept in the window's tag, so across a restart of metator (a shader file by path is not: it is the session's) |
| `plugin-keys [CHORD PLUGIN ACTION]...` | `{"ok":true}`: the enabled plugins' shortcuts, from the shell (victi-shell, which has checked each against the configuration and the session's reserved chords, victi-config's `plugin::keys`), replacing the last ones; none: there are none. Registered in the next update after `[[bindings]]` and the scripts' bindings, never on a chord either uses, with no repeat, not at the lock screen and inhibitable. A press is the `plugin-key` event, nothing else. At most 256 |
| `plugin-mode PLUGIN TIMEOUT_MS end\|swallow [KEY ACTION]...` | `{"ok":true,"output":NAME}` or an error: a plugin's keyboard mode, from the shell (victi-shell, which asks for it only inside the plugin's own action, with the table of its manifest, victi-config's `plugin::keys::ModeSpec`). KEY is a keysym's name, with `Shift+` for an upper level; ACTION an action's name. Refused while locked, while another mode is active (the first wins), while the switcher, the overview or the window menu is open, while a layer in top or overlay takes the keyboard exclusively, while a password, polkit, secret or portal-picker window (victi-config's `plugin::keys::PROTECTED_APPS`) has the focus, with a table of more than 32 keys, one with Escape, or a timeout outside 1 to 60 s. While it lasts metator holds the keyboard on a surface of its own on the focused output, and only bindings that are not inhibitable (the lock, the session menu, the inhibitor's switch) stay: listed keys are the `plugin-mode` event, Escape ends the mode, others end it (`end`) or are swallowed (`swallow`). It ends at its timeout, on Escape, at the lock, when the focused output changes, when a protected window takes the focus, when its surface loses the keyboard, and on `plugin-mode-end` |
| `plugin-remaps [PLUGIN APP LAYER[@ACTION] FROM>TO,...]...` | `{"ok":true}` or an error: the enabled plugins' approved key remap tables, from the shell (victi-shell, from each plugin's approved manifest, victi-config's `plugin::remap`), replacing the last ones; none: there are none. Groups of four words: the plugin, a window rule's glob of the app ids it is for (`*`: every window), `base` or a named layer with the plugin's shortcut action that switches it, and the rules (`CapsLock>Escape`, `Ctrl+h>BackSpace`: physical keys as a US keyboard names them). Checked again here and refused whole: a modifier key, a combination the session keeps (Escape with modifiers, Ctrl+Alt with F1 to F12, Delete or BackSpace, Alt+Print, Super+L), more than 64 rules in a group or 512 in all. From the next update on, the rules for the window that has focus go to limen (`set_key_remaps`) with the focus (`src/remaps.rs`): none while metator holds the keyboard or a password, polkit or secret prompt has the focus. A press of a layer's action switches that layer on or off at once (before the `plugin-key` event) |
| `plugin-mode-end PLUGIN\|*` | `{"ok":true}`: ends the mode of PLUGIN (any mode with `*`), if one is active; the shell says it when the plugin stops, is turned off or does not answer |
| `set-palette NAME=#rrggbb...`, `set-palette NAME=default...`, `set-palette reset` | `{"ok":true}`: the window frames' colours, over victi.toml's `[theme.palette]` (`victi-config`), applied with the next update to every frame (and metator's other scenes, which read the same facts). `NAME` is one of `surface`, `text`, `border_active`, `border_inactive`, `accent`, `accent2`, `urgent`; `default` takes a colour back to the file's (or the scheme's), `reset` all of them. Kept until changed, `reset` or metator's end (not tied to the connection: a shell that themes itself from its wallpaper pushes it again when it starts) |
| `corner trigger OUTPUT CORNER` | runs the hot corner `CORNER` (`top-left`, `top-right`, `bottom-left`, `bottom-right`) of the output named `OUTPUT` at once, as if the pointer had rested there (for tests and scripts), in the next update: `{"ok":true,"fired":true,"action":NAME}`, or `{"ok":true,"fired":false,"why":...}` when no such corner is configured or declared (an inner corner without `inner = true`), corners are off, or something keeps it (the lock, a window moved with the pointer, the switcher or the window menu, a fullscreen window over that output without `in_fullscreen`) |
| `gpu-memory [json]`, `gpu-memory table` | what metator's scenes (the window frames, the overview, the switcher, the window menu) hold on the card, item by item, as scaena reports it (`scaena/victi/memory.md`, "Video memory"): `{"ok":true,"gpu_memory":REPORT}` with `allocated` and `reserved` (wgpu's allocator), `ours_outside` (frames of our own made as dmabufs outside it), `shared_frames` (frames in shared memory), `ours_total`, `by_kind` and each item's `owner` (the scene and instance: `frame #3`), `kind`, `what`, `size` and `bytes`. `table`: the same for people, printed as it is by `metator msg`. Answered on the socket's thread: it never waits for an update. `kill -USR2` on metator writes the same next to the socket, `SOCKET.gpu-memory.txt` and `.json` (mode 0600) |
| `memory [trim]` | `{"ok":true,"trimmed":BOOL,"gpu":{...}}`: the GPU memory's totals (as `gpu-memory`); with `trim`, what the scenes can give back is given back first (what wgpu let go of is destroyed, malloc's free pages go back to the system). `victi-shell msg memory trim` sends it too, after its scene hosts, and prints `metator: the scenes hold N bytes on the card` from `gpu.ours_total` |

Limits, so no client holds up the window manager or its memory: a request line is at most 64 KiB (a longer one, or one that is not UTF-8, is answered with an error and the connection closed); a subscriber that does not read falls behind by at most 1024 event lines and is then dropped (its connection closes; it subscribes again and starts with the whole state); a client that does not read its replies for 5 s is dropped. Publishing never waits for a subscriber.

`metator msg REQUEST...` sends one request and prints the reply (for `subscribe`: every event, until interrupted). It exits non-zero on an error reply, with the error on stderr. `metator msg --socket PATH ...` names the socket.

```
$ metator msg action focus-workspace 2
$ metator msg state | jq '.state.focus.title'
$ metator msg subscribe
{"event":"state","state":{...}}
{"event":"focus","focus":{"window":"limen-window-7","app_id":"foot",...}}
```

### Actions

Every action victi-config can bind, by the name `metator.toml` uses (the same names; the actions with arguments take them as words): `close-window`, `focus-left`, `focus-right`, `focus-up`, `focus-down`, `move-column-left`, `move-column-right`, `toggle-mode` (the next mode: scrolling, tiling, stacking, scrolling), `set-mode MODE` (`scrolling`, `tiling` or `stacking`), `toggle-floating`, `switch-workspace-up`, `switch-workspace-down`, `consume-into-column-left`, `consume-into-column-right`, `expel-from-column`, `grow-column`, `shrink-column`, `move-window-to-workspace-up`, `move-window-to-workspace-down`, `focus-output-left`, `focus-output-right`, `toggle-maximize`, `toggle-fullscreen`, `move-window-to-output-left`, `move-window-to-output-right`, `switcher-next`, `switcher-previous`, `toggle-overview`, `window-menu`, `focus-workspace N`, `spawn PROGRAM [ARGS...]` (started with `VICTI_LAUNCH_OUTPUT` and `VICTI_LAUNCH_TIME` naming the focused output: "Where a started program's windows open", below) and `switch-layout [next|N]` (a binding's `keyboard_layout`); and the ones only the socket has, for outputs by name: `focus-workspace N OUTPUT` and `focus-output OUTPUT`; and for windows by their `id` (as `windows[].id` says): `focus-window ID`, `close-window ID` and `minimize-window ID` (what they do in each mode: "The dock's actions" below), and `move-window-to-workspace WORKSPACE --window ID [--follow[=true|false]]` (below); and the overview of an output or of programs: `overview [--app APP_ID]... [--output NAME] [--name TEXT]`. `toggle-maximize` and the ones after it do this:

| Action | What it does |
|---|---|
| `toggle-maximize` | the focused window: a free one covers the usable area, a tiled one's column takes the full width; again to restore |
| `toggle-fullscreen` | the focused window covers its whole output, above the bar, while focus is on it (elsewhere it stays fullscreen in its place); again to restore |
| `move-window-to-output-left`, `-right` | the focused window goes to the shown workspace of the nearest output on that side; focus follows |
| `focus-workspace N` | shows workspace N (from 1) of the focused output, as the workspaces are numbered now; past the last, the empty one at the end. N again while the workspace it showed is still shown does nothing, also when the workspace shown before went with that press (it was left empty) and N names the next one now: the same binding twice lands where it landed once. Only while the places are the ones that press left: once they moved for another reason (a workspace emptied and went, one was made), N is the workspace at that place now |
| `focus-workspace N OUTPUT` | workspace N of the output with that connector name (`DP-1`, as `outputs[].name` says), which takes focus; an unknown name does nothing. N is always the workspace at that place now (`outputs[].workspaces[].index`), also right after a press that moved the places: what a pager or a script that read the state names is what it gets |
| `focus-output OUTPUT` | focuses the output with that connector name and what had focus on its shown workspace |
| `focus-window ID` | that window: its workspace is shown on its output, it is brought back if it is minimized, and it takes focus (what the switcher and the overview do); an unknown id does nothing |
| `close-window ID` | asks that window to close (`xdg_toplevel.close`, so it may ask to save first); `close-window` alone is the focused window's |
| `minimize-window ID` | hides that window as its own request to be minimized would (in any mode: it leaves the tiled layout; its workspace keeps it); `focus-window ID` brings it back |
| `switch-layout next` / `switch-layout N` | the keyboard's next layout (after the last, the first; also `switch-layout` alone), or layout N (from 0, as `keyboard.layout` counts; one past the last is ignored), for every client (`limen_seat_v1.set_keyboard_layout`) |
| `switcher-next`, `switcher-previous` | opens the window switcher, or moves its selection; from the socket no modifier is held, so it stays open until Return, Escape or a click |
| `toggle-overview` | opens or leaves the overview of the focused output |
| `window-menu` | opens the focused window's menu (or closes the open one): under the pointer when it is on the window, else at the window's top left corner; a shell surface metator places, also for a window without a frame (`[frames] free = "none"`), closed by Escape, a pick or a press elsewhere |
| `toggle-keyboard-shortcuts-inhibit` | the window with the keyboard, if it inhibits keyboard shortcuts (a virtual machine, a remote desktop), lets the desktop's bindings work again, or takes every key again (`limen_seat_v1.toggle_shortcuts_inhibitor`, applied after the update's focus); its default chord, Super+Shift+Escape, works over such a window (`allow_inhibiting = false`) |
| `overview [--app APP_ID]... [--output NAME] [--name TEXT]` | opens the overview (it does not toggle) on the output named `NAME` (`outputs[].name`), else on the focused one. With `--app` (again for more ids: a program may have several), only the windows whose `app_id` is one of them (exactly, as `windows[].app_id` says), from every workspace of that output (windows of other outputs are not in it), minimized ones too (not the scratchpad's hidden ones); each output's dock asks for its own output. They are laid out as the overview lays out windows (at most 24), in workspace order, and the overview shows `--name` (the program's name; without it, the app ids) in a pill at the top. A click or Return on a window leaves and focuses it (as `focus-window ID`: its workspace is shown, a minimized one is brought back); Escape (or a click on nothing) leaves with nothing changed; typing narrows the program's windows by title or app id as in the overview; 1 to 9 and the workspace strip show that workspace of the output, as ever. Without `--app`: the shown workspace's windows, as `toggle-overview` opens it. Open already, it starts again with what is asked. Each value may also be written `--app=ID`. Replies, at once: `{"ok":true,"overview":"open","output":NAME,"windows":N}` (N laid out, opened in the next update); with `--app` and no such window on the output `{"ok":true,"overview":"none","output":NAME,"windows":0}` and nothing happens; with exactly one `{"ok":true,"overview":"focused","output":NAME,"windows":1,"window":ID}`: no overview, that window is focused as `focus-window ID` does. An unknown output, a word that is not one of these options, or no scenes to draw with (`metator --no-scenes`): `{"ok":false,"error":...}` |

### A window to a workspace, by id

`action move-window-to-workspace WORKSPACE --window ID [--follow[=true|false]|--no-follow]` moves the window whose `id` is `ID` (wherever it is: another workspace, another output, minimized) to a workspace: `WORKSPACE` is its place on the window's output (`outputs[].workspaces[].index`; past the last, the empty one at the end), its name, or `id:K` for the workspace whose `id` is K (on any output: the window goes to that output). With fixed workspaces, a number is the workspace with that number, wherever it is. Without `--follow` (the default here; `--follow=false` says it) nothing else changes: the output keeps showing what it shows, and if the window had focus, the window that had it before it there takes it (what an overview's drag of a thumbnail onto a workspace wants). With `--follow` the workspace is shown on its output, that output takes focus, and so does the window (brought back if it was minimized). The window keeps its place in the layout's order as a new window would get it (tiled windows join the target's layout as its active window; free ones keep their geometry, carried to another output's usable area). An unknown `ID` or workspace does nothing (the reply is still `{"ok":true}`); a window on every workspace (`all_workspaces`) does not move. Without `--window` it is the focused window's action of victi-config (it follows; `[[bindings]]` can bind it). Tested in `tests/model/fixed.rs`.

### The dock's actions

`focus-window ID`, `close-window ID` and `minimize-window ID` act on a window by its `id`, wherever it is, in any mode. An id metator does not know (a window that has just closed) does nothing (the reply is still `{"ok":true}`: actions are answered when queued). Tested in `tests/model/dock.rs` and `tests/compositor/dock.rs`.

| Action | Scrolling and tiling mode | Stacking mode |
|---|---|---|
| `minimize-window ID` | the window is hidden and leaves the tiled layout (the columns close up); it stays on its workspace (`minimized: true`, `tiled: false`); if it had focus, focus goes back as when it closes (the window focused before it on that workspace) | the window is hidden where it is; its free geometry is kept; focus as in tiling. Minimizing a minimized window does nothing |
| `focus-window ID` on a minimized window | brought back into the layout (as a new column next to the active one, not where it was), shown and focused | brought back at its free geometry, on top, focused |
| `close-window ID` | asks the window to close (`xdg_toplevel.close`: it may ask to save first, or refuse); nothing else changes until it goes; a minimized window is asked as it is, not brought back | the same |

`focus-window ID`, besides bringing back a minimized window:

- **On another workspace** of its output: that workspace is shown (the one shown before is left as it is) and the window focused; in scrolling the strip scrolls to show it, in stacking it is raised.
- **On another output**: that output takes focus (`outputs[].focused`), shows the window's workspace, and the window is focused; the other outputs keep what they show.
- **A fullscreen window**: shown (its workspace, as above) and focused, still fullscreen over its whole output with the bar's layer hidden; a fullscreen window minimized (`minimize-window ID`) gives the bar back until it is brought back, fullscreen again.
- **A window on a workspace where another window is fullscreen** (shown on the same output): the window asked for is focused and seen. A tiled fullscreen window (a column of the strip, a tile of another layout) stays fullscreen in its place while focus is elsewhere, the bar back, and covers the output again when it is focused again; a free one (stacking mode, floating) has no place to stand in and leaves fullscreen (back to its free geometry); so does a column for a window of its own column. Not when the window asked for is a dialog of the fullscreen one (it comes up above it), and a fullscreen window on another output or another workspace stays as it is. The switcher's and the overview's picks, activation and the focus keys are the same and do the same (docs/architecture.md, "Maximize and fullscreen").
- **A window with a modal dialog**: the dialog takes focus (`docs/architecture.md`, "Focus").
- A window of the scratchpad: shown on its workspace like a minimized window (`toggle-scratchpad` is what shows it on the focused output).

The strip's, the outputs' and the floating windows' actions (`docs/architecture.md`, "Actions of the strip") run from the socket by name too, their arguments as words: `focus-column N`, `move-column-to-index N`, `move-window-to-workspace N|NAME`, `move-column-to-workspace N|NAME`, `move-workspace-to-index N`, `move-window-to-output NAME`, `move-column-to-output NAME`, `move-workspace-to-output NAME` (a connector name), `set-column-width SIZE` and `set-window-height SIZE` (`50%`, `+10%`, `-10%`); the rest without arguments. `focus-output OUTPUT` is the socket's, above, and a binding's action now too.

The layout, column, snapping, workspace and scratchpad actions are `[[bindings]]` actions of `metator.toml` like the others (default chords in victi-config's `defaults/metator.toml`, listed in `docs/architecture.md`, "Layouts, stacking and named workspaces"), and run from the socket by name too:

| Action | What it does |
|---|---|
| `set-layout NAME` | a tiling layout (one of `layouts` in the state but `columns`): the focused workspace takes it as its tiling layout, and tiling mode comes on if it is not (from scrolling or stacking); its tiled windows keep their order. `columns`: scrolling mode, as `set-mode scrolling` (the name a binding or script from before scrolling was a mode uses) |
| `next-layout`, `previous-layout` | tiling mode: the next or previous layout of the cycle (`[layout] cycle`, tiling layouts only) on the focused workspace. In scrolling and stacking mode nothing: a cycle key never leaves the mode it is pressed in |
| `set-mode MODE` | `scrolling`, `tiling` or `stacking`, for every workspace at once (`toggle-mode` goes to the next). Scrolling gives every workspace scrolling columns, tiling each workspace its own tiling layout (the one it had last; new ones `[layout] default`); what the layout a workspace leaves knew (columns, widths, tabs, a ratio) comes back with it while its windows are the same. Stacking keeps the layouts of the mode it came from. Windows keep their order and focus |
| `swap-left`, `swap-right`, `swap-up`, `swap-down` | the focused window changes places with its neighbour on that side (columns: left and right move the column, up and down move the window in its column) |
| `increase-masters`, `decrease-masters` | master and stack: one more or one fewer window in the master area |
| `rotate-layout` | master and stack: the master area a quarter turn on (left, top, right, bottom); spiral and dwindle: the first split across or down |
| `cycle-column-width`, `cycle-column-width-back` | columns: the next or previous preset width (a third, a half, two thirds, the full width) for the focused column |
| `cycle-window-height`, `cycle-window-height-back` | columns: the next or previous preset height (`[columns] height_presets`: a third, a half, two thirds) for the focused window in its column of two or more |
| `toggle-tabbed-column` | columns: the focused column's windows as tabs (one shown, its frame naming all), or stacked again |
| `centre-column` | columns: scrolls the strip so the focused column is in the middle |
| `move-column-to-workspace-up`, `-down` | the focused window's column (in the other layouts: the window) to the workspace above or below; the view follows |
| `move-column-to-output-left`, `-right` | the same to the shown workspace of the output on that side; focus follows |
| `snap-left`, `snap-right`, `snap-up`, `snap-down` | the focused free window to a half, a quarter, maximized, or back to where it was |
| `toggle-always-on-top` | the focused window is kept above the others (below fullscreen ones), or not |
| `toggle-on-all-workspaces` | the focused window is shown on every workspace of its output (it becomes free), or not |
| `focus-workspace NAME` | a word that is not a number: the workspace with that name (named in the settings), wherever it is; nothing if there is none |
| `focus-workspace-previous` | the workspace the focused output showed before (back and forth) |
| `move-workspace-to-output-left`, `-right` | the focused output's shown workspace to the output on that side, shown there; focus stays on its window |
| `move-to-scratchpad` | the focused window into the scratchpad: free and hidden |
| `toggle-scratchpad` | shows the scratchpad's last window on the focused output (centred, focused), or hides it again |

## The state

```json
{
  "version": 1,
  "mode": "tiling",
  "layout": "monocle",
  "layouts": ["columns", "master-stack", "monocle", "grid", "spiral", "dwindle"],
  "outputs": [
    {
      "name": "DP-1",
      "focused": true,
      "primary": true,
      "pointer": true,
      "rect": [0, 0, 1920, 1080],
      "usable_area": [0, 40, 1920, 1040],
      "scale": 1.25,
      "transform": "normal",
      "mode": {"width": 2400, "height": 1350, "refresh": 143.998, "preferred": true},
      "modes": [{"width": 2400, "height": 1350, "refresh": 143.998, "preferred": true},
                {"width": 1920, "height": 1080, "refresh": 60.0, "preferred": false}],
      "workspaces": [
        {"index": 1, "id": 0, "active": true, "occupied": true, "urgent": false, "focused": true, "windows": 2,
         "layout": "monocle", "layout_state": {"index": 2, "count": 2, "tabbed": false}, "name": "web",
         "window_ids": ["limen-window-3", "limen-window-7"]},
        {"index": 2, "id": 3, "active": false, "occupied": false, "urgent": false, "focused": false, "windows": 0,
         "layout": "master-stack", "layout_state": {"count": 0, "masters": 1, "orientation": "left", "ratio": 0.55}, "name": null, "window_ids": []}
      ]
    }
  ],
  "focus": {
    "window": "limen-window-7",
    "app_id": "foot",
    "title": "~",
    "output": "DP-1",
    "workspace": 1,
    "floating": false,
    "maximized": false,
    "fullscreen": false
  },
  "attention": [
    {"window": "limen-window-9", "app_id": "org.gnome.Calendar", "title": "Calendar", "output": "DP-1", "workspace": 2}
  ],
  "windows": [
    {"id": "limen-window-7", "app_id": "foot", "title": "~", "output": "DP-1", "workspace": 1, "workspace_id": 0,
     "rect": [8, 48, 948, 1024], "content": [10, 50, 944, 1020], "visible": true, "focused": true,
     "tiled": true, "floating": false, "maximized": false, "fullscreen": false, "minimized": false, "urgent": false,
     "always_on_top": false, "all_workspaces": false, "snapped": null, "tabbed": false, "scratchpad": false,
     "pid": 4711, "focused_at": 12, "secret": false, "capture": "limen-capture-7"}
  ],
  "overlays": {
    "switcher": {"open": false, "output": null},
    "overview": {"open": true, "output": "DP-1", "apps": ["org.gnome.Nautilus"], "name": "Files"},
    "menu": {"open": false, "output": null, "window": null}
  },
  "corners": {
    "enabled": true, "available": true,
    "regions": [{"output": "HDMI-A-1", "corner": "top-left", "rect": [0, 0, 3, 3], "inner": false,
                 "action": "toggle-overview", "delay": 200, "in_fullscreen": false}],
    "pointer": {"output": "HDMI-A-1", "corner": "top-left", "block": 0, "spent": true},
    "fired": 3,
    "last": {"output": "HDMI-A-1", "corner": "top-left", "action": "toggle-overview"}
  },
  "switcher": null,
  "fixed_workspaces": 0,
  "capture": {"outputs": 1, "windows": 0}
}
```

- `mode`: `scrolling`, `tiling` or `stacking`, one for the whole system. In scrolling mode every workspace's `layout` is `columns`; in tiling mode each workspace has its own tiling layout (never `columns`); in stacking mode the workspaces keep the layouts of the mode it came from (where their windows go back to). A client that wants to know whether windows are tiled asks `mode != "stacking"` (a window's own `tiled` says it for that window). Until 2026-12-01 there were two modes, and scrolling columns were tiling mode's default layout: such a metator said `"tiling"` with `layout` `"columns"` where this one says `"scrolling"`. `layout`: the layout of the focused output's shown workspace; `layouts`: every layout `set-layout` takes (`columns` first, which is scrolling mode; the others are tiling layouts, the scripted ones last). Each workspace has its own layout: `layout` and `layout_state` of the workspace.
- `outputs`, in the order they appeared. `name` is the connector name when metator could learn it from the output's `wl_output` (version 4, `name`); until then, and on compositors without it, `wl_output-N` (the global's name). `focused`: new windows open here, unless their program says it was started from another output (`VICTI_LAUNCH_OUTPUT`, below). `primary`: the compositor's primary output (limen.toml `[[output]] primary = true`, else the one at the layout's origin): the session starts there, and workspaces whose output goes move there when no other output has focus. `pointer`: the pointer is on it (or, past every output's edge, it is the nearest), as limen last said where the pointer is: limen sends the position with every update it starts, so with the update that carries a key binding's press (the shell opens the launcher a key summons where the pointer is), a click on a window, a window that comes or goes; a move alone starts none (unless `[focus] follows_mouse`, whose pointer tracking starts one when the window under the pointer changes), so between updates it is where the pointer was at the last one. A program a binding (or a script) starts during an update is started once that update's state is published, so one that asks for the state at once (`victi-shell msg launcher toggle`) finds the pointer of its own key's update. False on every output until limen first said; while the session is locked limen does not say it, and it stays where it was. Rectangles are `[x, y, width, height]` in global logical pixels; `usable_area` is what is left beside the bar.
- `scale` of an output: physical pixels per logical pixel, as limen draws it (exact in 120ths: 1.25, 1.5). `transform`: how its content is turned on the monitor, `normal`, `90`, `180`, `270`, `flipped`, `flipped-90`, `flipped-180`, `flipped-270`. `mode`: the current mode, `width` and `height` in physical pixels before the transform, `refresh` in Hz (0 for none) and whether it is the monitor's `preferred` one; `modes`: every mode the monitor offers, the same way (on limen's headless backend, the ones it was given). `mode` is null and `modes` empty until limen says them (limen's capability `output_details`, which metator enables when it binds; a compositor without it leaves them so, and `transform` `normal`). What `wlr-randr` says, without asking it; changing them is victi-settings' (limen.toml) or a `wlr-output-management` client's.
- `refresh` of an output: the current mode's refresh rate in Hz (0 until limen says it), the same as `mode.refresh`.
- `pointer`: where limen said the pointer was with the last update (`x`, `y` in global logical pixels, and the `output` it is on), or null before it said; a move alone starts no update, so it is not followed between updates (what `outputs[].pointer` says, with the place). A client that needs the pointer live (a wallpaper that follows it) asks limen (`limen_pointer_position_v1`, unsandboxed clients only), as scaena's `cursor.x` does.
- `fixed_workspaces`: `[fixed_workspaces] count` of `metator.toml`, 0 for dynamic workspaces. With fixed workspaces (N > 0) the desktop has exactly N workspaces numbered 1 to N across all outputs (Hyprland's way): each lives on one output and keeps its number wherever it goes; an output's `workspaces` are the ones living there, by number, and their `index` is that number (so `focus-workspace N` and `index` agree; the output's list need not start at 1 or be without gaps); empty ones stay; `focus-workspace N` shows workspace N where it lives and focuses that output (also with an output named); moving a window to workspace N moves it there, whatever output that is; a new output takes the lowest-numbered empty workspace that no output shows; reordering (`move-workspace-*`, `move-workspace-to-index`) does nothing. `windows[].workspace`, `focus.workspace` and `attention[].workspace` are the number too. See `docs/architecture.md`, "Workspaces".
- `workspaces` of an output, top to bottom. Workspaces are dynamic (unless `fixed_workspaces`, above): there is always exactly one empty workspace at the end, and an empty workspace elsewhere goes away once it is left, so `index` changes as workspaces come and go; `id` does not (ids are never reused). `active`: shown on its output (each output shows one). `occupied`: has windows. `urgent`: a window on it asks for attention. `focused`: holds the focused window.
- `name` of a workspace: its name for a workspace named in the settings (which stays when empty), else `null`.
- `layout_state` of a workspace, what its layout says about itself: `count` (tiled windows; for columns, columns), `index` (the active window's place from 1, for columns the active column's: monocle shows window `index` of `count`), `tabbed` (columns: the active column shows its windows as tabs), and for the layouts that have them `ratio` (master area, first split; two decimals), `masters`, `orientation` (`left`, `top`, `right`, `bottom`). Fields a layout has no notion of are left out.
- `focus`: the focused window, or `null`. `window` is limen's window identifier (`limen_window_v1.identifier`), unique for the compositor's lifetime. `workspace` is the index on its output.
- `windows`: every window, output by output, workspace by workspace (as `outputs` lists them), in each the layout's order and then the free ones. `id` is limen's identifier (as `focus.window`), `workspace` the index on its output (from 1) and `workspace_id` the workspace's `id`. `rect` is the box drawn on screen, frame included, `content` the window's own surface inside its frame (the same without a frame), both `[x, y, width, height]` in global logical pixels, or `null` while the window has no place yet (no output). A tiled window larger than its slot is drawn clipped to it, and so is `rect`. While the overview is open the windows are drawn scaled on its grid; `rect` stays where they are outside it. `visible`: on screen (its workspace shown, not minimized, not hidden by its layout: monocle's others, a tabbed column's other tabs). The flags: `tiled` (in the layout: scrolling or tiling mode), `floating`, `maximized`, `fullscreen`, `minimized`, `urgent`, `always_on_top`, `all_workspaces`, `snapped` (the zone of a snapped free window: `left`, `right`, `top-left`, `top-right`, `bottom-left`, `bottom-right`, or `null`), `tabbed` (one of a tabbed column's tabs), `scratchpad` (in the scratchpad; hidden while `minimized`). `pid`: the process id of the window's client as limen read it from the connection (`limen_window_v1.pid`), or `null` when limen does not say it: for a sandboxed client (its connection is the sandbox's proxy); for an X11 window it is xwayland-satellite's. What a screenshot tool needs for "this window" is `content` (or `rect` with the frame). `focused_at`: when the window last took focus, as metator's count of focus changes since it started: larger is more recent, 0 for a window that never had focus (one that opened without it, or on a hidden workspace); sorting the windows by it, largest first, is the most-recently-used order across workspaces and outputs (the switcher's order within a workspace is its own focus history). It does not change while focus stays on one window, and a restarted metator starts counting again (windows it takes over are 0 until they are focused).
- `secret` of a window: its content and its title must never be shown to a plugin (a plugin's program reading this state, a plugin's metator script: its `title` is empty there; the person's own clients get it) (victi-shell's window thumbnails make it a blank plate; limen, told by metator with `limen_window_v1.set_secret`, counts it as grey in the screen's colours): a window rule says `secret = true` for it, or it is a password, polkit or secret prompt or a portal picker (victi-config's `PROTECTED_APPS`). Rules' `secret` is read anew with each update, so a rule added while the window is open applies at once. `capture`: the identifier limen's capture protocols give the window (`limen_window_v1.capture_identifier`, limen-protocols' capability `capture_identifiers`: the same string as its `ext_foreign_toplevel_handle_v1.identifier`), left out until limen says it; the shell captures a window's thumbnail by it. Neither is given to a plugin (victi-shell's `windows` read has `id`, `app_id`, `title`, `output` and `visible` only).
- `window_ids` of a workspace: its windows' `id`s in the order of `windows`.
- Windows that place themselves (X11 notifications, menus and override-redirect windows, Steam's toasts: `docs/architecture.md`) are in none of `windows`, `window_ids`, a workspace's `windows` count or `occupied`, `focus` or `attention`.
- `settling`: how far the windows are from settling (`docs/architecture.md`, "Settling"): `limit`, the most proposals (a new size or new states) metator sends one window after the last external change (an output, the layout, a key or the pointer, a window's request, the settings), and `windows`, by window `id`, the proposals each window that got any has had since. Never above `limit`; a window at `limit` is one whose own commits metator stopped following until something else changes. For tests and the soak: a window whose count keeps rising while nothing happens is one that does not settle. Not sent as an event.
- `keyboard`: the keyboard's layouts as xkb names them (`layouts`, for example `["English (US)", "Russian"]`), the active one's index from 0 (`layout`) and its name (`name`), and whether Caps Lock and Num Lock are on (`caps_lock`, `num_lock`, as the keyboard's lights show them: `limen_seat_v1.keyboard_locks`; false until limen says); `null` until limen has said the layouts (`limen_seat_v1.keyboard_layouts`).
- `switches`: the seat's switches as limen last said them (`limen_seat_v1.switch_toggled`): `lid` (true while a laptop's lid is closed) and `tablet_mode` (true in tablet mode), each `null` when no device of the seat has that switch (a desktop has no lid).
- `overlays`: which of metator's own overlays are open, for the shell to hide what would be in their way (the dock). `switcher` (Alt+Tab) and `menu` (a window frame's menu) have `open` and the `output` they are on (`outputs[].name`; `null` while closed); `menu` also the `window` (`id`) whose menu it is. `overview`: `open`, its `output`, `apps` (the app ids it was opened for with `action overview --app`; empty for the ordinary overview) and `name` (what it shows for them, `null` without `apps`). The switcher and the overview close the menu when they open, and the overview closes the switcher. The switcher is on the focused output, the overview where it was asked for, the menu on its window's output.
- `corners`: the hot corners (`[hot_corners]` of `metator.toml`; docs/architecture.md, "Hot corners"). `enabled` (`[hot_corners] enabled`), `available` (limen can report the pointer in them: capability `pointer_regions`; without it no corner runs). `regions`: each corner declared, output by output (top-left, top-right, bottom-left, bottom-right), its `rect` in global logical pixels (an inner corner, between two monitors, is a pixel thick on the shared side), `inner`, the `action` by name, its `delay` in ms and `in_fullscreen`; a corner with no entry, or an inner one whose entry does not say `inner = true`, is not there. `pointer`: the corner the pointer is in as limen last said it, with `block` (what holds the pointer: 1 a button or a pointer operation, 2 a popup grab or an overlay surface, 4 a pointer constraint, 8 the lock) and `spent` (it ran, or something held the pointer, since it came in: nothing more until it leaves), or `null`. `fired`: how many corners ran since metator started; `last`: the last one, or `null`. Not sent as an event: it changes with the updates the corners start, and the state has it.
- `switcher`: the open switcher as it shows the windows, or `null` while it is closed. `layout`: `list` (a column of rows) or `cards` (a row of cards, where the look asks for one: `sw_cards`); `rect`: where it is, `[x, y, width, height]` in global logical pixels; `windows`: the ones shown, in their order, each with its `window` (`id`), the number of its `workspace` (as `workspaces[].index` counts it; 0 when it has none) `secret` (a secret window in a row of cards: shown as a plain plate, never its live picture; the list shows every window's miniature, as the overview shows the window), its card's (or row's) `rect` and its live picture's (or plate's) `picture` in it (`null` without one: a look's list, a window that has not drawn); `selected`: the selected window's `id`. Not sent as an event: it changes with every press of Tab, and `overlays` says when it opens and closes.
- `capture`: how many captures are live, as limen counts them (`limen_window_manager_v1.screen_capture`, capability `capture_state`, which metator enables when it binds): `outputs`, of whole outputs (a region of one counts as the output), and `windows`, of single windows; one program capturing one of them counts once, whatever protocol it uses (ext-image-copy-capture, wlr-screencopy, the portal's screen casts through them), and a capture goes on counting a few seconds after it ended, so a single screenshot is seen too. Both 0 on a compositor without the capability. The shell shows it to the person whatever look is applied (victi-shell's privacy indicator); `[effects] shadow_cast` marks a window shared alone, from limen's per-window count.
- `attention`: the windows that ask for attention, until they get focus: urgent ones (limen's `urgent`, an activation the focus policy only marks) and ones that rang the bell while another had focus. Each as the `focus` names a window (no states). Their workspaces are also `urgent`.

## Events

After `subscribe`: `{"ok":true}`, then `{"event":"state","state":STATE}` with everything, then one line per change. After every update, metator compares the new state with the last one and sends, in this order, whichever parts changed, each carrying that part whole:

| Event | Fields | When |
|---|---|---|
| `workspaces` | `outputs` (as in the state) | outputs or workspaces changed: one appeared or went, shown, occupied, urgent, focused; the pointer crossed to another output (not a move on one) |
| `focus` | `focus` (as in the state, or `null`) | another window has focus, or the focused one changed title, app id or state |
| `mode` | `mode`, `layout` | the mode (`scrolling`, `tiling`, `stacking`) or the focused workspace's layout changed |
| `attention` | `attention` (as in the state) | a window began or stopped asking for attention |
| `windows` | `windows` (as in the state) | a window came or went, moved, was resized, or a flag changed; sent after the others of the same update |
| `keyboard` | `keyboard` (as in the state) | the active layout changed (`switch-layout`, the keymap's own switching keys) or the layouts did, or Caps Lock or Num Lock went on or off |
| `switches` | `switches` (as in the state) | a lid closed or opened, tablet mode went on or off (several changes within one update: the state after them; scripts hear each, `docs/scripting.md`) |
| `overlays` | `overlays` (as in the state) | the switcher, the overview or the window menu opened or closed, moved to another output, or the overview's programs changed; after the update that did it |
| `capture` | `capture` (as in the state) | the number of live captures of outputs or of windows changed (a screen cast, a recording or a screenshot began, or ended a few seconds ago) |
| `bell` | `window` (the identifier, or `null` for a bell of no window) | a client rang the bell (`xdg_system_bell_v1`); one per ring, after the update that reported it, with no state of its own |
| `script` | `script`, `level` (`error`, `warning`, `info`, `print`, `disabled`), `message` | a script loaded, failed, printed, was warned about or disabled (`docs/scripting.md`) |
| `plugin-key` | `plugin` (the plugin's id), `action` (its action's name) | a plugin's shortcut (`plugin-keys`) was pressed; one per press, never repeated, at once. The key itself is not said |
| `plugin-mode-start` | `plugin`, `output` | a plugin's keyboard mode (`plugin-mode`) took the keyboard |
| `plugin-mode` | `plugin`, `action` | a key listed in the mode's table was pressed; one per press, never repeated. The key itself is not said |
| `plugin-mode-end` | `plugin`, `why` (`escape`, `timeout`, `unlisted`, `lock`, `focus`, `protected`, `ended`, `no-keyboard`, `panic`) | the mode ended |
| `plugin-keys-panic` | | the person pressed the panic combination, Ctrl+Alt+Shift+Escape (limen's `key_panic`): every remap table is dropped (until the shell sends `plugin-remaps` again) and a keyboard mode ends (`why` `panic`) |

A client that reads too slowly does not hold metator up: events queue for it; a client that has gone is dropped at the next event.

## Versioning

`version` (in the state and the `version` reply) is 1. Additions that old clients can ignore (a new field, a new event, a new request, a new action) keep the version. Added within version 1 so far: the mode `scrolling` and `set-mode` (2026-12-01: what was tiling mode with scrolling columns; clients that compared `mode` with `"tiling"` to know whether windows are tiled compare with `"stacking"` now), `layouts`, `overview` (the action), `overlays` and its event, `windows[].focused_at`, `focus-window ID`, `close-window ID`, `minimize-window ID`, `windows[].pid`, `settling`, `switch-layout` without an argument, each workspace's `layout`, `layout_state`, `name` and `window_ids`, `windows` and its event, metator's own actions, `focus-workspace NAME`, `script` requests and events, scripts' actions and layouts by name, the strip's, the outputs' and the floating windows' actions, `toggle-keyboard-shortcuts-inhibit`, `keyboard.caps_lock` and `keyboard.num_lock`, `switches` and its event, `corners` (the state's and the request) and `corner trigger`; `outputs[].scale`, `transform`, `mode`, `modes` and `refresh`, `pointer`, `fixed_workspaces`, `move-window-to-workspace ... --window ID`, `set-struts`, `clear-struts` and `set-palette` (2026-12-02); `window-effect` (2026-12-06); `plugin-keys` and its event (2026-12-09); `plugin-mode`, `plugin-mode-end` and their three events (2026-12-10); `plugin-remaps`, the event `plugin-keys-panic` and the `why` `panic` (2026-12-10); `capture` and its event (2026-12-13). Anything that changes or removes what is described here raises it. Clients should ignore fields and events they do not know.

## `ext-workspace-v1` and taskbars

Bars and taskbars of other projects (waybar's `ext/workspaces` and `wlr/taskbar`, `wlrctl`, `lswt`, scaena's `workspaces` and `window` services) need no socket of metator's: limen serves `ext-workspace-v1` and `wlr-foreign-toplevel-management-unstable-v1`, and metator feeds them through `limen_window_management_v1` (capabilities `workspaces` and `toplevel_management`; `src/clients.rs`). The workspaces, as bars see them:

| ext-workspace-v1 | here |
|---|---|
| `ext_workspace_group_handle_v1` | an output (`output_enter` with its `wl_output`); capabilities none |
| `ext_workspace_handle_v1` | a workspace, one object for as long as it exists (its index may change; the object stays, so a bar's button follows it) |
| `id` | `number-N` with fixed workspaces, `named-NAME` for a named one; none for a dynamic one (the protocol keeps ids for workspaces stable across sessions; a dynamic one is temporary) |
| `name` | the workspace's name, else `index` as text (the number with fixed workspaces) |
| `coordinates` | one: `index` − 1, so a bar sorts them as here |
| `state`: `active`, `urgent` | `active`, `urgent` |
| `state`: `hidden` | the empty workspace at the end of dynamic workspaces, while it is not shown |
| `activate` | shows that workspace on its output and focuses the output, with what had focus there (`Command::FocusWorkspaceId`) |
| `assign` | moves the workspace to the output of that group, shown there (`Command::MoveWorkspaceIdToOutput`); not offered for the empty one at the end, nor for an output's only fixed workspace |
| `deactivate`, `remove`, `create_workspace` | not offered: every output always shows one workspace; dynamic workspaces go by themselves once empty and left, fixed ones stay |

A taskbar's requests of a window reach metator as `limen_window_v1.taskbar_request` and run what the bindings and this socket run, by the mode's rules: activate and unminimize as `focus-window ID` (shown on its workspace, brought back, focused), close as `close-window ID`, minimize as `minimize-window ID`, maximize and fullscreen (and back) as `toggle-maximize` and `toggle-fullscreen` do for the focused window. Windows tell taskbars they are minimized (`minimized` in their states). Tested in `tests/compositor/clients.rs`.

The rest (the mode, layouts, the overview, metator's actions) stays on this socket.

## Where a started program's windows open

A program started from a launcher, a dock or a key opens its windows on the
output it was started from, even when the focus moved to another output
before its first window came (a program that takes a moment, a click
elsewhere meanwhile). Whatever starts it puts two variables in its
environment: `VICTI_LAUNCH_OUTPUT`, the output's name (`outputs[].name`),
and `VICTI_LAUNCH_TIME`, when, in milliseconds since the Unix epoch.
metator reads them from the window's process (`/proc/PID/environ`, the pid
limen says for the window) when the window appears and opens it on that
output's shown workspace, if the output is there and the start was less
than a minute ago. A window rule's `output` and a dialog's parent win over
it; without the variables (a program that hands its window to a copy of
itself already running, a sandboxed program whose pid limen does not say,
an X11 program, whose pid is xwayland-satellite's) the window opens on the
focused output when it appears.

Whose environment counts: the window's process first, the one that made
the Wayland connection, as it was started (`/proc/PID/environ` is the
environment given to `execve`; what a program sets afterwards is not
there). If it says neither variable, its parent is asked, then that one's,
at most four above it: a program that connects from a child it started
with another environment, or a sandbox (`bwrap`, flatpak) that starts the
program with an environment of its own making, still opens where it was
started. The search goes only through processes of the same user as the
window's process, never to pid 1, never to metator or above it; the first
process that says both variables decides, even when its start is more than
a minute old (then: the focused output); a process whose environment cannot
be read (another user's, one that made itself unreadable, one that has
ended) ends it with nothing. Not reached, so on the focused output: a
program whose environment was emptied in place (`env -i program` is the
same process, and its parent is the launcher), and one that detached from
what started it before it connected. The pid is read when the window
appears; a client keeps its connection while it has windows, so another
process is read under that pid only if the client passed its connection on
and ended, and a hint found that way must still be less than a minute old.

Who sets them: metator's own `spawn` (key bindings, `action spawn`), the
focused output at that moment, unless the command names others (`env
VICTI_LAUNCH_OUTPUT=NAME VICTI_LAUNCH_TIME=MS ...`); scaena, for every
program a scene starts (`apps.launch`, which VictiDE's launcher, dock and
widgets use, and a scene logic's `run` and `spawn`), the output of the
scene's surface last pressed or typed into and the time of that press; a
shell look's `hyprctl dispatch exec` (victi-hypr), the output its scene
said (so the one where its launcher, dock or bar was used), else the one
Hyprland would call focused; victi-shell's supervisor, for a file opened
from the launcher, the output the launcher was shown on.
The code: `src/launch.rs`; tested in `tests/model/opening.rs` and
`tests/compositor/launch.rs`.
