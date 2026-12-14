# Scripting metator

metator runs the user's scripts in [Luau](https://luau.org): layouts, window rules, hooks on what happens, key bindings and actions. The settings stay in `metator.toml`; scripts are for what a setting cannot say. The scene runtime (scaena) runs the shell's logic in the same Luau, built once for both (`mlua` 0.12 with `luau` and `send`).

Code: `src/script/` (`engine.rs` one script's VM, `mod.rs` all of them, `layout.rs` scripted layouts, `validate.rs` what a layout returns, `events.rs` and `run.rs` hooks, `glue.rs` the connection's side), `src/model/script.rs` (the commands). Types: `scripts/metator.d.luau`. Examples: `scripts/examples/`. Tests: `tests/script/`, `tests/compositor/script.rs`, `tests/e2e/script.rs`.

## Where scripts are

Every `*.luau` file in `~/.config/victi/metator/` (`$XDG_CONFIG_HOME/victi/metator`, or `--config-dir DIR` then `DIR/metator`) is a script: `init.luau` first, then the others by name. Files ending in `.d.luau` are type definitions and are not run; metator writes `metator.d.luau` there when the folder exists and has none. A script's name is its file name without `.luau`.

Scripts load when metator starts and again when a file in the folder changes (live reload; the folder is watched, and a folder made later is noticed). What a script keeps in `metator.store` and what each workspace's scripted layout keeps survive a reload.

**Editor support.** With [luau-lsp](https://github.com/JohnnyMorganz/luau-lsp), add the file to the definition files, e.g. in VS Code `"luau-lsp.types.definitionFiles": ["~/.config/victi/metator/metator.d.luau"]`; `--!strict` at the top of a script then checks it against metator's API.

## Plugins' scripts

A plugin (victi-session's `docs/plugins.md`) can carry scripts of its own: a layout plugin, or an automation (`[metator] scripts` in its `plugin.toml`). When the plugin is enabled in victi.toml (`[plugins] enabled`) and its files are approved, metator loads them after the folder's, each named `plugin:ID` (`plugin:ID/NAME` when it has several), with the same sandbox, budgets and failures as a loose script. A change of `[plugins]` loads every script again in the next update.

A plugin's script differs in these ways:

- `metator.options` is its options as they are in effect (read-only): the schema in its manifest, the values in victi.toml `[plugins.options.ID]`.
- Its `metator` table has only what its `[permissions] wm` grants. Layouts, rules, hooks, timers, the store and reading the model every script has; `control` adds the commands (`focus`, `close`, `move_to_workspace`, `float`, `set_size`, `set_position`, `set_layout`, `maximize`, `fullscreen`, `minimize`) and `run`, of VictiDE's actions and the plugin's own (never a loose script's or another plugin's action, which may start what it is given); `bindings` adds `bind` and `action`, a key with Super, Ctrl or Alt or a function or media key only (never a key that types; victi-config's `plugin::keys::shortcut`), never bound to `spawn` by name; `spawn` adds `spawn`, for the programs its `[permissions] run` lists only (`run("spawn", …)` is held to the same list).
- It is never told a secret window's title (a window rule's `secret`, a password, polkit or secret prompt, a portal picker: `secret` in the window's data): `state()`, `windows()`, `window()`, `focused()`, every hook's window (`title-changed`'s `old` too, and its `secret` says the window was secret before or after the change), what a layout arranges; no rule of the plugin's is matched against a secret window at all (see below). The person's own scripts are told it. Proved by `plugins.rs`: `a_plugins_script_is_never_told_a_secret_windows_title`.
- It never decides how a secret window opens or where it is (a password, polkit or secret prompt, a portal picker, a window a rule marks secret): no rule of the plugin's applies to one, by pattern or by function, so it opens as metator's own rules and the person's place it, with the keyboard; a layout of the plugin's gives it the place the layout's fallback gives it, never hides it nor puts it in a tab group, and draws it above the other windows; and nothing the plugin asks (a command, an action it runs) is applied while a secret window has the focus, nor to a secret window. Proved by `plugins.rs`: `a_plugins_rule_does_nothing_to_a_password_prompt`, `a_plugins_layout_never_hides_a_password_prompt`, `a_plugin_cannot_take_the_keyboard_from_a_password_prompt`.
- Without `control` its rules only arrange: `floating`, `size`, `column_width` and `layout`. What decides where typing goes or what is seen needs `control`: `focus` (a window opened without the keyboard leaves what is typed with the one before), `always_on_top`, `fullscreen`, `maximized`, `opacity`, `position`, `snap`, `workspace`, `output`, `all_workspaces`. A rule by a table that sets one of those keeps the script from loading; a rule function's answer that does is its script's failure. The table of every property and every entry of `metator`, with the word each needs and what it can do, is in `src/script/engine.rs` (`RULE_PROPERTIES`, `PLUGIN_API`); a property or an entry added without a line there fails `plugins.rs`'s `every_entry_of_metator_has_the_word_that_opens_it` or does not build. Proved by `a_plugins_rule_without_control_only_arranges`.
- What its `spawn` starts runs as a plugin's program, as the shell's plugin host runs one (`conn::Options::plugin_spawn`, `bindings::actions::plugin_process`): the program found in the system's folders only (`victi_config::run::SYSTEM_PATH`, never the session's PATH), started in the home folder with an environment of the language, the time zone and the home folder only, and `VICTI_PLUGIN_ID` set to the plugin's id: no runtime folder, no session bus, no display (it cannot open a window), no look token. Its standard streams go nowhere, it cannot gain privileges, it gets none of metator's open files. It runs in a box of its own (victi-config's `run::boxed`): whatever it starts stays below it, even a program that forks twice and leaves its session, and the box ends when metator does. A program carrying `VICTI_PLUGIN_ID`, or descending from one that does, is held on metator's socket to reading the state (without a secret window's title) and the view's actions (`docs/ipc.md`, "The socket"); the shell's socket holds it the same way. Proved by `a_plugins_program_gets_none_of_the_sessions_sockets`, `a_plugins_spawn_is_the_plugins` and `ipc.rs`: `a_plugins_program_reads_no_secret_title_and_starts_nothing`, `a_plugins_program_that_leaves_its_parents_is_still_the_plugins`.

## A script's life

Each script has a VM of its own. At its top level it registers what it does (`metator.layout`, `metator.on`, `metator.rule`, `metator.bind`, `metator.action`, `metator.after`); metator then calls those functions when their time comes, always inside an update (layouts while the model arranges, rules while a window opens, hooks after the update's inputs, bindings and actions where the update applies them) except a script's own timers. Given the same inputs, a script gets the same calls with the same data; `math.random` starts from the same seed in every VM.

Functions get **data** and return **data**: tables, numbers, strings, booleans. What they get is read-only (copy with `table.clone` to change it); what they return is read and checked by metator. Commands (`metator.float(win)` and the rest) are collected and applied after the function returns, in the same update.

## Safety

A script cannot crash, hang or corrupt metator:

| Measure | What | Proved by |
|---|---|---|
| Sandbox | Only the base library, `string`, `table`, `math`, `coroutine`, `utf8`, `bit32`, `buffer`, `vector`. No `io`, `os`, `debug`, `require`, `loadstring`, `load`, `dofile`, `getfenv`, `setfenv`, no native modules. Libraries and `metator` are read-only (Luau's sandbox); a script's globals are its own. | `sandbox.rs`: `a_script_reaches_no_files_no_system_and_no_way_to_load_code` |
| Memory | Each VM's heap is capped (`memory_mb`, 64 MB as scaena's scene logic). Past it the allocation fails inside the script; the VM goes on. | `a_script_that_takes_too_much_memory_fails_alone` |
| Budget per call | Every call has a step budget (`steps`, loop turns and calls counted by Luau's interrupt: the same cut on any machine) and a deadline (`budget_ms`, 100 ms; the file's top level `load_budget_ms`). The interrupt runs at every loop turn and call, inside string matching and the garbage collector; past the budget it keeps failing until the call returns, so `pcall` cannot escape it. | `a_loop_that_never_ends_is_cut_by_time_within_the_budget`, `..._by_steps_the_same_on_any_machine`, `slow_library_calls_and_coroutines_are_cut_too` |
| Errors | Caught at the call, logged with file and line (`script NAME: NAME.luau:12: ...`), sent to the shell's socket as a `script` event. One script's error is that script's. | `errors_name_the_file_and_line_and_stay_with_their_script` |
| Repeated failures | After `max_failures` (3) failed calls in a row (errors, cuts, a layout result that cannot be used) the script is disabled: its VM goes, its layouts use their fallback, its hooks, rules, bindings and actions are gone; logged and a `script` event with level `disabled`. It comes back when its file changes, on `script reload` or `script enable NAME`. | `a_script_that_keeps_failing_is_disabled_and_its_layout_falls_back`, `a_success_between_failures_starts_the_count_again` |
| Results | A layout's rectangles are checked: no NaN or infinity, at least the window's minimum size and 1 × 1, at most the area, inside it; what is changed is warned about once. Missing ones come from the fallback. | `validate.rs`: garbage from Rust and from a script that returns random tables |
| Built-in fallback | A scripted layout whose script is missing, disabled or failing places its windows with its `fallback` (default `grid`). | `layouts.rs`: `a_layout_whose_script_is_missing_or_broken_uses_its_fallback` |
| No reentrance | Scripts never call into metator while a call runs; a call that would find the scripts busy gets the built-in behaviour instead of a deadlock. | by construction (`Scripts::with` uses `try_lock`) |
| Bounded hooks | Hooks whose commands cause more events run at most 4 rounds per update. | `hooks.rs`: `hooks_that_answer_each_other_stop_after_a_few_rounds` |

## Layouts

```lua
metator.layout("centred-master", {
    state = { ratio = 0.5, masters = 1 },   -- the layout's state, per workspace
    arrange = function(ctx) ... return rects end,
    -- optional:
    focus = function(ctx, direction) return window_id end,
    move = function(ctx, direction) return change end,
    resize = function(ctx, axis, delta) return change end,
    message = function(ctx, name, value) return change end,
    insert = function(ctx, window, near) return index end,
    drop = function(ctx, window, point) return index end,
    gaps = true,          -- metator puts the gaps in (default); false: ctx.area is the usable area
    sequential = false,   -- focus and swaps go to the previous / next window, not by geometry
    fallback = "grid",    -- grid, master-stack, monocle, spiral or dwindle
    cycle = true,         -- in next-layout's cycle (when the cycle is the built-in one)
})
```

`metator.layout(name, spec)` defines a layout (`spec` may be the `arrange` function alone). Its name (lowercase letters, digits, dashes, not a built-in one) is selectable by name: `set-layout NAME` on the socket (`metator msg action set-layout NAME`), `metator.bind(chord, "set-layout", NAME)`, `metator.set_layout`, `metator.run("set-layout", NAME)`, a script rule's `layout`, and `next-layout` in tiling mode (after the built-in ones, when `[layout] cycle` is the default). Where `metator.toml` names a layout (`[layout] default` and `cycle`, `[[workspaces]] layout`, `[[rules]] layout`, `[[bindings]] action = "set-layout"`) it goes through victi-config's `LayoutKind`, a closed enum of the six built-in layouts, so a scripted name is refused there until victi-config takes free-form layout names (metator then maps an unknown name to `layout::Kind::script(name)`, which uses the fallback until a script defines it). The shell's state lists the scripted layouts in `layouts`. Two scripts that define the same name: the later one is used (logged).

**`arrange(ctx)`** returns a rectangle per window in `ctx.windows`' order, `{x=, y=, w=, h=}` (or `{x, y, w, h}`), tiling `ctx.area` edge to edge: metator shrinks every tile by half the gap and grows or shrinks the area by `outer - inner / 2`, as for the built-in layouts, so tiles that touch come out `inner` apart and `outer` from the edges. Or a table:

```lua
return {
    rects = { ... },
    hidden = { id, ... },     -- not shown (monocle's others, a tab behind)
    raised = { id, ... },     -- drawn above the other tiled windows, bottom to top
    tabs = { { id, id }, ... },  -- shown as tabs together: their frame names them all, they move together
}
```

A maximized tiled window gets the whole area above the others whatever `arrange` says. The result is kept until `ctx` changes: an update that changes nothing on the workspace calls nothing.

**`ctx`** (read-only):

| Field | |
|---|---|
| `layout` | the layout's name |
| `area` | `{x, y, w, h}` to tile (gaps applied unless `gaps = false`) |
| `usable` | the output's usable area |
| `gaps` | `{inner, outer, applied}` |
| `windows` | the tiled windows in the layout's order: `id`, `index` (from 1), `identifier`, `app_id`, `title`, `min` and `max` (`{w, h}`, 0 for no limit), `fixed` (cannot be resized), `focused`, `urgent`, `active`, `maximized`, `state` (the window's own, see changes) |
| `count`, `active` | how many; the active window's index |
| `state` | the layout's state on this workspace: starts as `spec.state`; `ratio`, `masters` and `orientation` are what the shell's state shows and what the defaults below change |
| `params` | the settings: `default_width`, `master_ratio`, `masters`, `orientation`, `split_ratio` |

**The hooks** run where a built-in layout would decide; each is optional, and without it the default derived from geometry applies:

| Hook | When | Returns | Default |
|---|---|---|---|
| `focus(ctx, direction)` | `focus-left` and the rest | a window id, or nil for none | the nearest tile that way (`sequential`: previous / next) |
| `move(ctx, direction)` | `move-column-left/right`, `swap-*` | a change, or nil | swap with that neighbour |
| `resize(ctx, axis, delta)` | `grow-column`, `shrink-column` (`"width"`, ±0.1), a Super + right drag (`"width"` / `"height"`, the share change) | a change | `state.ratio` grows by `delta` for a window left of the middle, shrinks for one right of it (0.1 to 0.9) |
| `message(ctx, name, value)` | `"masters"` (±1), `"rotate"`, `"preset"` (true/false), `"preset-height"` (true/false), `"tabbed"`, `"centre"`, `"consume"` (`"left"`/`"right"`), `"expel"`, `"move-to"` (a place from 1), `"consume-or-expel"` (`"left"`/`"right"`), `"centre-visible"`, `"expand"`, `"reset-height"` | a change | `masters` and `orientation` in the state change; `move-to` moves the active window to that place of the order; the rest do nothing |
| `insert(ctx, window, near)` | a window joins the layout (`near`: the active one's id) | its index (from 1), or a change with `index` | after the active one |
| `drop(ctx, window, point)` | a tiled window is dragged over the workspace (`point` `{x, y}`) | the index it would take | where the tile under the pointer is |

A **change** is a table with any of `order` (every window's id in a new order), `active` (an id), `state` (the new layout state, whole), `windows` (`{[id] = state}`: windows' own state tables, given back in `ctx.windows[i].state`).

The Rust grid written as a script is `scripts/examples/grid.luau` (`tests/script/grid.rs` checks that it gives the same rectangles as `src/layout/grid.rs`).

## Rules

```lua
metator.rule({ app_id = "org.gnome.*", title = "/Preferences$/" }, { floating = true })
metator.rule(function(win) return win.title and win.title:find("Picture") end, { always_on_top = true })
metator.rule(function(win)
    if win.app_id == "firefox" then return { workspace = 2, focus = false } end
end)
```

`metator.rule(matcher, props)`: the matcher is a table of patterns (`app_id`, `title`: globs, or `/regular expressions/`, as `[[rules]]` has them) or a function of the window that opens (`id`, `identifier`, `app_id`, `title`, `parent`, `modal`, `min`, `max`, `fixed`, `pid`) that says yes (anything but nil and false). Without `props` the function returns them itself. The properties are `[[rules]]`' keys: `floating`, `size` (`{w, h}`), `position` (`"centre"` or `{x, y}` from the usable area's corner), `workspace`, `output`, `column_width`, `fullscreen`, `maximized`, `focus`, `opacity`, and `layout` (any layout, scripted ones too), `always_on_top`, `all_workspaces`, `snap`.

**Precedence.** `metator.toml`'s `[[rules]]` apply first, in their order; then the scripts' rules, scripts in load order (`init.luau` first), each script's in the order it registered them. Every matching rule applies; a later one overrides what an earlier one set. So a script's rule wins over the configuration where both set the same property. Like `[[rules]]`, rules apply once, when the window opens; a hook (`title-changed`) can act later.

## Hooks

```lua
metator.on("window-opened", function(ev)
    if ev.window.app_id == "mpv" then metator.float(ev.window) end
end)
```

`metator.on(event, handler)`: the handler gets a read-only table with `event` and:

| Event | Fields |
|---|---|
| `window-opened` | `window` (as `metator.window` gives it) |
| `window-closed` | `window`: `id`, `app_id`, `title`, `identifier` (it is gone) |
| `focus-changed` | `window` (nil when nothing has focus), `previous` (an id) |
| `workspace-changed` | `output` (`{id, name}`), `workspace` (`{id, index, name}`), `previous` (an id): an output shows another workspace |
| `output-added`, `output-removed` | `output` |
| `title-changed` | `window`, `old` |
| `urgent` | `window`: it began asking for attention |
| `switch` | `kind` (`"lid"`, `"tablet_mode"`), `on` (the lid closed, in tablet mode): a switch of the seat's devices changed (`limen_seat_v1.switch_toggled`); every change in order, a lid closed and opened within one update too. What to do on it is the script's: `metator.on("switch", function(e) if e.kind == "lid" and e.on then metator.spawn("victi-lock") end end)`. limen turns a closed laptop's panel off by itself when another output is on |

After an update's inputs are applied metator compares the model with how it was at the update's start and runs the handlers for what changed, in this order: outputs added, windows opened, titles, urgent, focus, workspaces shown, windows closed, outputs removed (by id within each). What their commands change is heard in a next round, at most 4 per update.

## Commands

A hook, an action, a binding, a timer or `script eval` may ask (after the call returns, in the same update):

| | |
|---|---|
| `metator.focus(win)` | focus it: its workspace is shown, a minimized window comes back |
| `metator.close(win)` | ask it to close |
| `metator.move_to_workspace(win, ws, output?)` | to workspace `ws` (an index from 1 on its output or the one named, past the last the empty one at the end; a name; a workspace table) without following it |
| `metator.float(win, on?)` | float it (`on` false: tile it again) |
| `metator.set_size(win, w, h)`, `metator.set_position(win, x, y)` | its free geometry (used while it floats, or in stacking mode), the position from its usable area's corner |
| `metator.set_layout(name, ws?)` | a workspace's tiling layout (the focused one's), as `set-layout` does: tiling mode comes on if it is not; `"columns"` is scrolling mode |
| `metator.maximize(win, on?)`, `metator.fullscreen(win, on?)` | set, or toggle without `on` |
| `metator.minimize(win)` | |
| `metator.spawn(...)` | start a program: `spawn("foot", "-e", "top")` or `spawn({"foot"})`, through the `spawn` action (the client socket, none of metator's variables) |
| `metator.run(action, ...)` | any action by its name, as bindings and the socket run it (`run("toggle-mode")`, `run("focus-workspace", "3")`, a script's action) |

`win` is a window's `id` or a window table; a command about a window that is gone does nothing.

## Reading the model

`metator.state()` is everything as of the call: `mode` (`"scrolling"`, `"tiling"` or `"stacking"`), `focus` (an id), `outputs` (each with `id`, `name`, `area`, `geometry`, `focused`, `workspace` (the shown one's index) and `workspaces`: `id`, `index`, `name`, `output`, `shown`, `layout`, `windows` (ids in the layout's order), `focused`), `windows` (each: `id`, `identifier`, `app_id`, `title`, `parent`, `modal`, `min`, `max`, `fixed`, `pid` (the client's process id, nil when limen does not say it: a sandboxed client; an X11 window's is xwayland-satellite's), `output`, `workspace`, `workspace_id`, `focused`, `visible`, `tiled`, `floating`, `maximized`, `fullscreen`, `minimized`, `urgent`, `always_on_top`, `all_workspaces`, `scratchpad`, `rect` (as drawn), `free`), `layouts`. Shortcuts: `metator.windows()`, `metator.window(id)`, `metator.focused()`, `metator.outputs()`, `metator.workspaces(output?)`. All read-only. `metator.matches(pattern, value)` matches a glob or `/regex/` as rules do. `metator.script` is the script's own name, `metator.version` metator's version.

## Key bindings and actions

```lua
metator.bind("Super+Shift+G", function() metator.set_layout("script-grid") end)
metator.bind("Super+Shift+M", "set-layout", "monocle")      -- an action by name
metator.action("gather", function(...) ... end)             -- metator msg action gather
```

`metator.bind(chord, fn | action, args...)` takes victi-config's chord grammar. `metator.action(name, fn)` defines an action the shell's socket runs (`metator msg action gather a b`, the words as arguments) and other scripts with `metator.run`; a built-in action's name is refused. From `metator.toml`, until victi-config's `Action` names script actions, bind one through the socket: `action = "spawn", command = ["metator", "msg", "action", "gather"]`.

**Conflicts.** `metator.toml`'s `[[bindings]]` win: a script's binding of a chord the configuration uses is not registered (logged, and a `script` warning event). victi-config's default `[[bindings]]` carry the chords of metator's own actions too, so with the default list a script can only take chords it does not use; a `metator.toml` that writes its own `[[bindings]]` frees the rest. Of two scripts that bind a chord, the later one (logged). The configuration wins because it is the declarative source of truth and the place a user can always fix a broken script's grab from.

## Timers

`metator.after(ms, fn)` once, `metator.every(ms, fn)` repeatedly (at least 10 ms), each returning an id for `metator.cancel(id)`; at most 64 per script. A thread wakes the main loop when one is due; it runs in the next update.

## The store

`metator.store` is a table of the script's own (change its fields; replacing it is refused), kept across reloads and, with a state file (`[stacking] state_file`, or `METATOR_STATE_FILE`), across runs: written into that file's `scripts` object by script name after an update in which it changed. Data only (tables, numbers, strings, booleans).

## The socket

| Request | |
|---|---|
| `script list` | every script: `name`, `path`, `status` (`running`, `failed`, `disabled`), `why`, what it defines (`layouts`, `hooks`, `rules`, `bindings`, `actions`, `timers`), `calls`, `errors`, `failures` (in a row), `last_error`, `time_ms` (spent in it), `memory` |
| `script reload` | load every script again (answered after) |
| `script disable NAME`, `script enable NAME` | |
| `script eval CODE` | run Luau in a VM of its own with the same API, answer `{"ok": true, "value": ...}`; only with `[scripts] eval = true` (off by default: the socket has no authentication of its own) |
| `action NAME ARGS...` | a script's action, when no built-in one has the name |

`metator msg script list` and the others print the reply. Subscribers get `{"event": "script", "script": NAME, "level": "error" | "warning" | "info" | "print" | "disabled", "message": ...}` for loads, errors, warnings, `print` and a script disabled; the log has the same.

## Settings

Until victi-config has a schema for them, `script::Settings` holds them with these defaults (`src/script/settings.rs`); the TOML they are meant to have:

```toml
[scripts]
enabled = true          # load the scripts at all
dir = "~/.config/victi/metator"
watch = true            # live reload
eval = false            # metator msg script eval
budget_ms = 100         # the longest one call may run
steps = 2000000         # interrupt checks (loop turns, calls) per call
load_budget_ms = 1000   # a file's top level (steps: ten times)
memory_mb = 64          # each script's heap
max_failures = 3        # failed calls in a row before a script is disabled
```

## Cost

Measured on the test machine (shared, load 15; `tests/script/bench.rs`, `cargo test --test script -- --ignored --nocapture cost`), arranging 20 windows with a new area each time, so every call reaches the script:

| | metator optimized (`CARGO_PROFILE_DEV_OPT_LEVEL=3`) | dev build (as the tests run) |
|---|---|---|
| `grid` (Rust) | 0.3 µs | 4 µs |
| `script-grid` (Luau, `scripts/examples/grid.luau`) | 150 to 210 µs | 310 to 450 µs |
| `centred-master` (Luau) | 140 µs | 450 µs |
| a scripted layout whose input did not change | 0.5 µs | 4 µs |

Of a scripted arrangement, about 13 µs is the call itself (the budget, the VM's entry and exit) and about 15 µs per window is building `ctx`: mlua makes every table write a protected call while a VM has a memory limit, and the cap is not given up for speed. The script's own work is small (Luau runs a million loop turns, interrupt checks included, in 28 ms). Since a result is kept until its input changes, a scripted layout costs this only when its workspace changes (a window opens, closes, is focused, a ratio changes), well within an update.

## Examples

All in `scripts/examples/`, loaded by `tests/script/api.rs`:

- **A centred-master layout** (`centred-master.luau`): masters in a middle column, the others on both sides; a `resize` hook makes growing a master widen the middle.
- **Auto-float by title pattern** (`auto-float.luau`): `metator.rule(function(win) return metator.matches("/(?i)(preferences|settings|about)/", win.title) end, { floating = true, position = "centre" })`.
- **Per-app workspace assignment** (`per-app-workspace.luau`): a rule's `workspace` for numbers, a `window-opened` hook with `metator.move_to_workspace` for named workspaces.
- **A "fibonacci" layout** (`fibonacci.luau`): each window takes the golden share of what is left, turning round inwards.
- **Focus follows a new window** (`focus-new.luau`): `metator.on("window-opened", function(ev) if not ev.window.focused then metator.focus(ev.window) end end)`.
- **The grid** (`grid.luau`) and **bindings, an action, the store** (`init.luau`).
