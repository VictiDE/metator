# metator's socket (IPC version 1)

The shell (the bar, a launcher, scripts) learns from metator what the workspaces are, which window has focus and which mode is on, and asks metator to run actions. This is a socket of metator's own; see the end for how it maps to `ext-workspace-v1` later.

Code: `src/ipc/` (server and `metator msg`), `src/state_out.rs` (the state), `src/bindings/actions.rs` (action names).

## The socket

`$XDG_RUNTIME_DIR/metator-<display>.sock`, where `<display>` is the client display the shell connects to (`WAYLAND_DISPLAY` of the shell, for example `limen-0`). metator itself runs with `WAYLAND_DISPLAY` set to limen's window-manager socket (`limen-0-wm`); it drops a trailing `-wm` from the name, so both sides arrive at `metator-limen-0.sock`. A client display given to metator (`--client-display NAME` or `METATOR_CLIENT_DISPLAY`) is used instead, for a window-manager socket not named with `-wm`. A `WAYLAND_DISPLAY` that is a path counts by its file name. `METATOR_SOCKET` (a path) overrides all of this, on both sides.

The runtime directory is private to the user; the socket has no authentication of its own. A socket file left behind by a metator that is gone is replaced; if another metator still answers on it, the new one does not listen (and says so in its log). metator removes the socket when it exits.

## Requests and replies

Text, one request per line. Words are separated by spaces; double quotes group words with spaces (`\"` and `\\` inside quotes). Every reply is one line of JSON: `{"ok":true,...}` or `{"ok":false,"error":"..."}`.

| Request | Reply |
|---|---|
| `state` | `{"ok":true,"state":STATE}` — the state after the last update |
| `version` | `{"ok":true,"version":1,"metator":"0.1.0"}` |
| `subscribe` | `{"ok":true}`, then the connection is an event stream (below); further requests on it are ignored |
| `action NAME [ARGS...]` | `{"ok":true}` once the action is queued; it is applied in the next update (metator asks limen for one). An unknown name or wrong arguments: `{"ok":false,"error":...}`. A name only a script defines (`metator.action`) runs that script's action, answered after the update that runs it; `set-layout NAME` takes scripted layouts too |
| `script list` | `{"ok":true,"scripts":[...]}`: every script, its status, what it defines, its errors (`docs/scripting.md`, "The socket") |
| `script reload`, `script enable NAME`, `script disable NAME` | `{"ok":true}`; reload and enable answered after the update that loads |
| `script eval CODE` | `{"ok":true,"value":...}`, only with `[scripts] eval = true` |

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

Every action victi-config can bind, by the name `metator.toml` uses (the same names; the actions with arguments take them as words): `close-window`, `focus-left`, `focus-right`, `focus-up`, `focus-down`, `move-column-left`, `move-column-right`, `toggle-mode`, `toggle-floating`, `switch-workspace-up`, `switch-workspace-down`, `consume-into-column-left`, `consume-into-column-right`, `expel-from-column`, `grow-column`, `shrink-column`, `move-window-to-workspace-up`, `move-window-to-workspace-down`, `focus-output-left`, `focus-output-right`, `toggle-maximize`, `toggle-fullscreen`, `move-window-to-output-left`, `move-window-to-output-right`, `switcher-next`, `switcher-previous`, `toggle-overview`, `focus-workspace N`, `spawn PROGRAM [ARGS...]` and `switch-layout [next|N]` (a binding's `keyboard_layout`); and two that only the socket has, for outputs by name: `focus-workspace N OUTPUT` and `focus-output OUTPUT`. `toggle-maximize` and the ones after it do this:

| Action | What it does |
|---|---|
| `toggle-maximize` | the focused window: a free one covers the usable area, a tiled one's column takes the full width; again to restore |
| `toggle-fullscreen` | the focused window covers its whole output, above the bar; again to restore |
| `move-window-to-output-left`, `-right` | the focused window goes to the shown workspace of the nearest output on that side; focus follows |
| `focus-workspace N` | shows workspace N (from 1) of the focused output; past the last, the empty one at the end |
| `focus-workspace N OUTPUT` | the same on the output with that connector name (`DP-1`, as `outputs[].name` says), which takes focus; an unknown name does nothing |
| `focus-output OUTPUT` | focuses the output with that connector name and what had focus on its shown workspace |
| `switch-layout next` / `switch-layout N` | the keyboard's next layout (after the last, the first; also `switch-layout` alone), or layout N (from 0, as `keyboard.layout` counts; one past the last is ignored), for every client (`limen_seat_v1.set_keyboard_layout`) |
| `switcher-next`, `switcher-previous` | opens the window switcher, or moves its selection; from the socket no modifier is held, so it stays open until Return, Escape or a click |
| `toggle-overview` | opens or leaves the overview of the focused output |

The strip's, the outputs' and the floating windows' actions (`docs/architecture.md`, "Actions of the strip") run from the socket by name too, their arguments as words: `focus-column N`, `move-column-to-index N`, `move-window-to-workspace N|NAME`, `move-column-to-workspace N|NAME`, `move-workspace-to-index N`, `move-window-to-output NAME`, `move-column-to-output NAME`, `move-workspace-to-output NAME` (a connector name), `set-column-width SIZE` and `set-window-height SIZE` (`50%`, `+10%`, `-10%`); the rest without arguments. `focus-output OUTPUT` is the socket's, above, and a binding's action now too.

The layout, column, snapping, workspace and scratchpad actions are `[[bindings]]` actions of `metator.toml` like the others (default chords in victi-config's `defaults/metator.toml`, listed in `docs/architecture.md`, "Layouts, stacking and named workspaces"), and run from the socket by name too:

| Action | What it does |
|---|---|
| `set-layout NAME` | the focused workspace takes the layout `NAME` (one of `layouts` in the state); its tiled windows keep their order |
| `next-layout`, `previous-layout` | the next or previous layout of the cycle on the focused workspace |
| `swap-left`, `swap-right`, `swap-up`, `swap-down` | the focused window changes places with its neighbour on that side (columns: left and right move the column, up and down move the window in its column) |
| `increase-masters`, `decrease-masters` | master and stack: one more or one fewer window in the master area |
| `rotate-layout` | master and stack: the master area a quarter turn on (left, top, right, bottom); spiral and dwindle: the first split across or down |
| `cycle-column-width`, `cycle-column-width-back` | columns: the next or previous preset width (a third, a half, two thirds, the full width) for the focused column |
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
  "layout": "columns",
  "layouts": ["columns", "master-stack", "monocle", "grid", "spiral", "dwindle"],
  "outputs": [
    {
      "name": "DP-1",
      "focused": true,
      "primary": true,
      "pointer": true,
      "rect": [0, 0, 1920, 1080],
      "usable_area": [0, 40, 1920, 1040],
      "workspaces": [
        {"index": 1, "id": 0, "active": true, "occupied": true, "urgent": false, "focused": true, "windows": 2,
         "layout": "monocle", "layout_state": {"index": 2, "count": 2, "tabbed": false}, "name": "web",
         "window_ids": ["limen-window-3", "limen-window-7"]},
        {"index": 2, "id": 3, "active": false, "occupied": false, "urgent": false, "focused": false, "windows": 0,
         "layout": "columns", "layout_state": {"count": 0, "tabbed": false}, "name": null, "window_ids": []}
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
     "pid": 4711}
  ]
}
```

- `mode`: `tiling` or `stacking`, one for the whole system. `layout`: the layout of the focused output's shown workspace; `layouts`: every layout `set-layout` takes. Each workspace has its own layout: `layout` and `layout_state` of the workspace.
- `outputs`, in the order they appeared. `name` is the connector name when metator could learn it from the output's `wl_output` (version 4, `name`); until then, and on compositors without it, `wl_output-N` (the global's name). `focused`: new windows open here. `primary`: the compositor's primary output (limen.toml `[[output]] primary = true`, else the one at the layout's origin): the session starts there, and workspaces whose output goes move there when no other output has focus. `pointer`: the pointer is on it (or, past every output's edge, it is the nearest), as limen last said where the pointer is: limen sends the position with every update it starts, so with the update that carries a key binding's press (the shell opens the launcher a key summons where the pointer is), a click on a window, a window that comes or goes; a move alone starts none (unless `[focus] follows_mouse`, whose pointer tracking starts one when the window under the pointer changes), so between updates it is where the pointer was at the last one. A program a binding (or a script) starts during an update is started once that update's state is published, so one that asks for the state at once (`victi-shell msg launcher toggle`) finds the pointer of its own key's update. False on every output until limen first said; while the session is locked limen does not say it, and it stays where it was. Rectangles are `[x, y, width, height]` in global logical pixels; `usable_area` is what is left beside the bar.
- `workspaces` of an output, top to bottom. Workspaces are dynamic: there is always exactly one empty workspace at the end, and an empty workspace elsewhere goes away once it is left, so `index` changes as workspaces come and go; `id` does not (ids are never reused). `active`: shown on its output (each output shows one). `occupied`: has windows. `urgent`: a window on it asks for attention. `focused`: holds the focused window.
- `name` of a workspace: its name for a workspace named in the settings (which stays when empty), else `null`.
- `layout_state` of a workspace, what its layout says about itself: `count` (tiled windows; for columns, columns), `index` (the active window's place from 1, for columns the active column's: monocle shows window `index` of `count`), `tabbed` (columns: the active column shows its windows as tabs), and for the layouts that have them `ratio` (master area, first split; two decimals), `masters`, `orientation` (`left`, `top`, `right`, `bottom`). Fields a layout has no notion of are left out.
- `focus`: the focused window, or `null`. `window` is limen's window identifier (`limen_window_v1.identifier`), unique for the compositor's lifetime. `workspace` is the index on its output.
- `windows`: every window, output by output, workspace by workspace (as `outputs` lists them), in each the layout's order and then the free ones. `id` is limen's identifier (as `focus.window`), `workspace` the index on its output (from 1) and `workspace_id` the workspace's `id`. `rect` is the box drawn on screen, frame included, `content` the window's own surface inside its frame (the same without a frame), both `[x, y, width, height]` in global logical pixels, or `null` while the window has no place yet (no output). A tiled window larger than its slot is drawn clipped to it, and so is `rect`. While the overview is open the windows are drawn scaled on its grid; `rect` stays where they are outside it. `visible`: on screen (its workspace shown, not minimized, not hidden by its layout: monocle's others, a tabbed column's other tabs). The flags: `tiled` (in the layout, tiling mode), `floating`, `maximized`, `fullscreen`, `minimized`, `urgent`, `always_on_top`, `all_workspaces`, `snapped` (the zone of a snapped free window: `left`, `right`, `top-left`, `top-right`, `bottom-left`, `bottom-right`, or `null`), `tabbed` (one of a tabbed column's tabs), `scratchpad` (in the scratchpad; hidden while `minimized`). `pid`: the process id of the window's client as limen read it from the connection (`limen_window_v1.pid`), or `null` when limen does not say it: for a sandboxed client (its connection is the sandbox's proxy); for an X11 window it is xwayland-satellite's. What a screenshot tool needs for "this window" is `content` (or `rect` with the frame).
- `window_ids` of a workspace: its windows' `id`s in the order of `windows`.
- `settling`: how far the windows are from settling (`docs/architecture.md`, "Settling"): `limit`, the most proposals (a new size or new states) metator sends one window after the last external change (an output, the layout, a key or the pointer, a window's request, the settings), and `windows`, by window `id`, the proposals each window that got any has had since. Never above `limit`; a window at `limit` is one whose own commits metator stopped following until something else changes. For tests and the soak: a window whose count keeps rising while nothing happens is one that does not settle. Not sent as an event.
- `keyboard`: the keyboard's layouts as xkb names them (`layouts`, for example `["English (US)", "Russian"]`), the active one's index from 0 (`layout`) and its name (`name`); `null` until limen has said them (`limen_seat_v1.keyboard_layouts`). Caps lock and num lock are not in limen's window-management protocol, so not here.
- `attention`: the windows that ask for attention, until they get focus: urgent ones (limen's `urgent`, an activation the focus policy only marks) and ones that rang the bell while another had focus. Each as the `focus` names a window (no states). Their workspaces are also `urgent`.

## Events

After `subscribe`: `{"ok":true}`, then `{"event":"state","state":STATE}` with everything, then one line per change. After every update, metator compares the new state with the last one and sends, in this order, whichever parts changed, each carrying that part whole:

| Event | Fields | When |
|---|---|---|
| `workspaces` | `outputs` (as in the state) | outputs or workspaces changed: one appeared or went, shown, occupied, urgent, focused; the pointer crossed to another output (not a move on one) |
| `focus` | `focus` (as in the state, or `null`) | another window has focus, or the focused one changed title, app id or state |
| `mode` | `mode`, `layout` | the mode or the focused workspace's layout changed |
| `attention` | `attention` (as in the state) | a window began or stopped asking for attention |
| `windows` | `windows` (as in the state) | a window came or went, moved, was resized, or a flag changed; sent after the others of the same update |
| `keyboard` | `keyboard` (as in the state) | the active layout changed (`switch-layout`, the keymap's own switching keys) or the layouts did |
| `bell` | `window` (the identifier, or `null` for a bell of no window) | a client rang the bell (`xdg_system_bell_v1`); one per ring, after the update that reported it, with no state of its own |
| `script` | `script`, `level` (`error`, `warning`, `info`, `print`, `disabled`), `message` | a script loaded, failed, printed, was warned about or disabled (`docs/scripting.md`) |

A client that reads too slowly does not hold metator up: events queue for it; a client that has gone is dropped at the next event.

## Versioning

`version` (in the state and the `version` reply) is 1. Additions that old clients can ignore (a new field, a new event, a new request, a new action) keep the version. Added within version 1 so far: `layouts`, `windows[].pid`, `settling`, `switch-layout` without an argument, each workspace's `layout`, `layout_state`, `name` and `window_ids`, `windows` and its event, metator's own actions, `focus-workspace NAME`, `script` requests and events, scripts' actions and layouts by name, the strip's, the outputs' and the floating windows' actions. Anything that changes or removes what is described here raises it. Clients should ignore fields and events they do not know.

## Later: `ext-workspace-v1`

`ext-workspace-v1` is a Wayland protocol served by the compositor, so with it the bar needs no socket of metator's: limen would serve it and metator would feed it through `limen_window_management_v1` (a request to describe workspace groups and workspaces, and an event for the bar's requests). The mapping:

| ext-workspace-v1 | here |
|---|---|
| `ext_workspace_group_handle_v1` | an output (`output_enter` with its `wl_output`) |
| `ext_workspace_handle_v1` | a workspace; `id` → `id`, `name` → the index as text |
| `state`: `active` | `active` |
| `state`: `urgent` | `urgent` |
| `state`: `hidden` | the empty workspace at the end, if the bar should not show it |
| `capabilities`: `activate` | `focus-workspace N` (and `activate` → the same) |
| `create_workspace`, `remove`, `assign` | not offered: workspaces are dynamic and belong to one output |

The rest (focus, title, mode) has no place in `ext-workspace-v1`; focus and title are what `ext-foreign-toplevel-list-v1` / `zwlr-foreign-toplevel-management-v1` carry, and the mode stays on this socket. So the socket remains for the mode and for actions even then.
