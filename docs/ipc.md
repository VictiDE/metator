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
| `action NAME [ARGS...]` | `{"ok":true}` once the action is queued; it is applied in the next update (metator asks limen for one). An unknown name or wrong arguments: `{"ok":false,"error":...}` |

`metator msg REQUEST...` sends one request and prints the reply (for `subscribe`: every event, until interrupted). It exits non-zero on an error reply, with the error on stderr. `metator msg --socket PATH ...` names the socket.

```
$ metator msg action focus-workspace 2
$ metator msg state | jq '.state.focus.title'
$ metator msg subscribe
{"event":"state","state":{...}}
{"event":"focus","focus":{"window":"limen-window-7","app_id":"foot",...}}
```

### Actions

Every action victi-config can bind, by the name `metator.toml` uses (the same names; the actions with arguments take them as words): `close-window`, `focus-left`, `focus-right`, `focus-up`, `focus-down`, `move-column-left`, `move-column-right`, `toggle-mode`, `toggle-floating`, `switch-workspace-up`, `switch-workspace-down`, `consume-into-column-left`, `consume-into-column-right`, `expel-from-column`, `grow-column`, `shrink-column`, `move-window-to-workspace-up`, `move-window-to-workspace-down`, `focus-output-left`, `focus-output-right`, `toggle-maximize`, `toggle-fullscreen`, `move-window-to-output-left`, `move-window-to-output-right`, `switcher-next`, `switcher-previous`, `toggle-overview`, `focus-workspace N` and `spawn PROGRAM [ARGS...]`; and two that only the socket has, for outputs by name: `focus-workspace N OUTPUT` and `focus-output OUTPUT`. `toggle-maximize` and the ones after it do this:

| Action | What it does |
|---|---|
| `toggle-maximize` | the focused window: a free one covers the usable area, a tiled one's column takes the full width; again to restore |
| `toggle-fullscreen` | the focused window covers its whole output, above the bar; again to restore |
| `move-window-to-output-left`, `-right` | the focused window goes to the shown workspace of the nearest output on that side; focus follows |
| `focus-workspace N` | shows workspace N (from 1) of the focused output; past the last, the empty one at the end |
| `focus-workspace N OUTPUT` | the same on the output with that connector name (`DP-1`, as `outputs[].name` says), which takes focus; an unknown name does nothing |
| `focus-output OUTPUT` | focuses the output with that connector name and what had focus on its shown workspace |
| `switcher-next`, `switcher-previous` | opens the window switcher, or moves its selection; from the socket no modifier is held, so it stays open until Return, Escape or a click |
| `toggle-overview` | opens or leaves the overview of the focused output |

metator's own actions, which victi-config cannot bind yet (they have built-in chords, see `docs/architecture.md`, "Settings victi-config does not have yet"), run from the socket by name too:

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
      "rect": [0, 0, 1920, 1080],
      "usable_area": [0, 40, 1920, 1040],
      "workspaces": [
        {"index": 1, "id": 0, "active": true, "occupied": true, "urgent": false, "focused": true, "windows": 2,
         "layout": "monocle", "layout_state": {"index": 2, "count": 2, "tabbed": false}, "name": "web"},
        {"index": 2, "id": 3, "active": false, "occupied": false, "urgent": false, "focused": false, "windows": 0,
         "layout": "columns", "layout_state": {"count": 0, "tabbed": false}, "name": null}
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
  ]
}
```

- `mode`: `tiling` or `stacking`, one for the whole system. `layout`: the layout of the focused output's shown workspace; `layouts`: every layout `set-layout` takes. Each workspace has its own layout: `layout` and `layout_state` of the workspace.
- `outputs`, in the order they appeared. `name` is the connector name when metator could learn it from the output's `wl_output` (version 4, `name`); until then, and on compositors without it, `wl_output-N` (the global's name). `focused`: new windows open here. Rectangles are `[x, y, width, height]` in global logical pixels; `usable_area` is what is left beside the bar.
- `workspaces` of an output, top to bottom. Workspaces are dynamic: there is always exactly one empty workspace at the end, and an empty workspace elsewhere goes away once it is left, so `index` changes as workspaces come and go; `id` does not (ids are never reused). `active`: shown on its output (each output shows one). `occupied`: has windows. `urgent`: a window on it asks for attention. `focused`: holds the focused window.
- `name` of a workspace: its name for a workspace named in the settings (which stays when empty), else `null`.
- `layout_state` of a workspace, what its layout says about itself: `count` (tiled windows; for columns, columns), `index` (the active window's place from 1, for columns the active column's: monocle shows window `index` of `count`), `tabbed` (columns: the active column shows its windows as tabs), and for the layouts that have them `ratio` (master area, first split; two decimals), `masters`, `orientation` (`left`, `top`, `right`, `bottom`). Fields a layout has no notion of are left out.
- `focus`: the focused window, or `null`. `window` is limen's window identifier (`limen_window_v1.identifier`), unique for the compositor's lifetime. `workspace` is the index on its output.
- `attention`: the windows that ask for attention, until they get focus: urgent ones (limen's `urgent`, an activation the focus policy only marks) and ones that rang the bell while another had focus. Each as the `focus` names a window (no states). Their workspaces are also `urgent`.

## Events

After `subscribe`: `{"ok":true}`, then `{"event":"state","state":STATE}` with everything, then one line per change. After every update, metator compares the new state with the last one and sends, in this order, whichever parts changed, each carrying that part whole:

| Event | Fields | When |
|---|---|---|
| `workspaces` | `outputs` (as in the state) | outputs or workspaces changed: one appeared or went, shown, occupied, urgent, focused |
| `focus` | `focus` (as in the state, or `null`) | another window has focus, or the focused one changed title, app id or state |
| `mode` | `mode`, `layout` | the mode or the focused workspace's layout changed |
| `attention` | `attention` (as in the state) | a window began or stopped asking for attention |
| `bell` | `window` (the identifier, or `null` for a bell of no window) | a client rang the bell (`xdg_system_bell_v1`); one per ring, after the update that reported it, with no state of its own |

A client that reads too slowly does not hold metator up: events queue for it; a client that has gone is dropped at the next event.

## Versioning

`version` (in the state and the `version` reply) is 1. Additions that old clients can ignore (a new field, a new event, a new request, a new action) keep the version. Anything that changes or removes what is described here raises it. Clients should ignore fields and events they do not know.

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
