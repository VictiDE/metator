# What the window manager promises

Statements the design implies, each checked by `tests/properties` (the `properties` test target) after every update of random input sequences, or by a metamorphic or differential check. The identifiers are the ones the tests print when a check fails.

## How the checks run

- **The alphabet** (`tests/properties/arb.rs`): windows opening and closing (size hints, fixed sizes, hints that say nothing, contradict each other or exceed any output, dialogs, modal dialogs, app ids and titles that rules match, windows opened before anything is known of them), what windows commit and say about themselves later (titles, hints, parents, modality), clicks, every request a window makes (move, resize, maximize, fullscreen on an output, minimize), every command a binding or the shell can run (focus, move and swap in four directions, workspaces, outputs, layout switches and messages, tiling and stacking, floating, maximize, fullscreen, minimize, the scratchpad, on top, on all workspaces, keyboard snapping, whole columns, the end of a three-finger swipe across the strip), pointer bindings and operations (whole drags that release, end by the binding's button, are cancelled by a mode switch, floating, fullscreen, minimizing, closing, the output going or a workspace move, or are left running), outputs added (with connector names and monitor identities), removed, replugged within one update, resized, given a bar, renamed, recognised; activation, urgency and the bell; configuration reloads (layout parameters, rules, focus policy, the layout cycle, snapping, named workspaces, remembering); and a restart.
- **The harness** (`harness.rs`) feeds them the way the connection does: an output's identity before the output, its geometry after it, a window's size after the window; motions measured from the press; a new metator, started with the configuration as it is (not the mode the old one had), learns the outputs, then every window in stacking order with the tag the old one kept, written and read as the connection does (`wire::write_tag`, `wire::read_tag`: `metator ws=DP-1:2 v=2 on mode=stacking lay=columns col=0,1 h=1 float free=10,20,800,600 ... name=web`), its size, whether its node was shown, and the focused window; then what the old one kept in the state file (`model::Resume`, through JSON as the file has it).
- **Crowded small outputs** (`crowded_small_outputs_with_extreme_hints`): an output of 320 × 200 down to 2 × 2 with twelve windows whose hints say nothing, contradict each other or exceed it and which commit sizes of nothing or of more than the output, then layouts, gaps, hints, drags, mode switches, output sizes and restarts.
- **Clients** (`settle.rs`): every window has a fake client that answers what the targets propose late (configures pile up until it answers), only the newest of a batch, out of order, rounded to a cell grid, clamped to limits of its own, not at all (it keeps its size), or with sizes of its own, between random steps of the whole alphabet (restarts aside) and time passing; its commits go through the connection's record of proposals (`settle::Proposals`), a late answer reaching the model as `Input::WindowAnswered`. At the end every client answers everything, in order.
- **Restarts with an older state file, or none** (`a_restart_shows_an_empty_workspace_where_it_was`): windows on workspaces 1 to n, workspace k shown and emptied, the restart given the file as it is, as it was before the workspace was emptied (it is written a moment after a change, and a metator killed in that moment leaves the one before), or none.
- **Every update**: the model's targets are computed, the effects of the update checked as a protocol, then every invariant below; then a second update without input must change nothing.
- `METATOR_PROPTEST_CASES=N` sets the number of cases (the defaults keep the target under 30 s; 30 000 cases in release take about ten seconds a property on a laptop).

## Structure

- **I-W1** Every window is on exactly one workspace, and says so (`Window::workspace`); every window has a target and is in the stacking order once.
- **I-W2** Every workspace is in one place: on one output, or without one.
- **I-W3** An output shows one of its workspaces; the last one is empty and unnamed; an empty unnamed workspace elsewhere is the shown one.
- **I-L1** A workspace's layout holds exactly its tiled windows (not floating, not minimized), once each, and its active window is one of them.

## Focus

- **I-F1** Focus is on a live window that is shown: on the shown workspace of its output, not minimized, not hidden by its layout. Without focus, nothing is shown on the focused output's workspace (unless a rule kept a window from taking focus).
- **I-F2** The focused output is the focused window's.
- **I-F3** A workspace's focus history holds its own windows, once each, none minimized; what it remembers as focused is one of its windows.
- **I-F5** Nothing has focus only when the focused output shows no window that can take it (not minimized, not hidden by its layout, not one a rule kept from taking focus when it opened, nor one a restart brought back while nothing had focus: `Model::focus_lost`). The connection checks it after the inputs of every update and repairs it, logging once (found in a soak run); the tests check it without the repair.
- **I-F4** A window with a modal dialog open is not focused (the dialog is). Not asserted for dialogs that became modal, or got their parent, after they opened, nor while rules keep windows from taking focus.

## Geometry

- **I-G2** A tiled window has a slot and is never drawn outside it (smaller: centred in it; larger: clipped to it).
- **I-G10** A tiled window of scrolling columns is proposed a size within its size hints as metator takes them (I-G9: sane, none beyond its output's usable area), in each dimension, unless its output cannot hold its minimum there: wider than the usable area less the outer gaps, or taller than its column's height once every window of the column (a tab: itself) has its minimum. A tiled window of any layout is never proposed more than its maximum (`tests/properties/hints.rs`, also over hinted windows stacked and tabbed in columns with hints changing while they are open; `tests/model/sizing.rs`).
- **I-G3** On a shown workspace, tiles of list layouts stay inside the usable area minus the outer gap; columns keep the strip's height and show the focused column whole when it fits. Not on outputs of a few pixels, where tiles collapse.
- **I-G4** Shown tiles do not overlap (a maximized window in a list layout is laid over the rest on purpose; a window moved with the pointer follows it). Without gaps, edges computed apart may round one pixel into each other. Not for tiles collapsed to a pixel (I-G9) or on outputs of a few pixels.
- **I-G5** A fullscreen window covers its whole output, and the bar's layer there is hidden while it is shown.
- **I-G6** A free resize asks for a size within the window's hints and at least 32 × 32 (after a motion; before one it asks for the size the window has).
- **I-G8** A free window takes a size it commits at most at its output's usable area, in each dimension: a client that commits more than it is told cannot make metator propose it ever more (`tests/model/stacking.rs`; a soak run windows on outputs of mixed scales, whose cause was limen's).
- **I-G9** No window gets a target of no size (a window proposed 0 in a dimension chooses its own size there, which is not tiling it), but a floating window still to commit its first size, which is proposed 0 × 0 on purpose: a slot a layout collapsed on an output too small for its windows is a pixel, anything else of no size takes the size the window committed or a new free window's. Size hints are taken with sense (`WindowInfo::hints`, `hints_within`): a hint of 0 or 1 is none, a maximum below the minimum is dropped, none beyond the output's usable area; a committed size of 0 or 1 in a dimension (some clients commit 1 × 1 while they start) is not taken for the window's size there, and a floating window still to be centred waits for a real one (`tests/model/hints.rs`).
- **I-G7** A window of a tiled strip (not fullscreen, not being moved with the pointer) is in its workspace's strip (`WindowTarget::strip`: the group confined to its output's usable area) and drawn, as far as the model knows (`drawn_rect`, which the hit test uses), only inside it: a column scrolled off its output is on no other.
- **I-N1** No negative size, nothing that overflows, opacity between 0 and 1, finite direct positions and velocities.
- **I-N2** No output, an output of no size, 500 windows: nothing panics, every check holds.

## Stacking

- **I-S1** A shown fullscreen window is above every window not its own dialog.
- **I-S2** A dialog is above its parent.
- **I-S3** A window kept on top is above the others (fullscreen windows and dialogs aside).
- **I-S4** In tiling mode, floating windows are above tiled ones.
- **I-P1** The window found under a point is the topmost window drawn there: at the centre of every shown window, the window found is shown and drawn over that point.

## Effects

- **I-E1** No effect names a window closed in an earlier update.
- **I-E2** Pointer operations and direct mode open and close in pairs: one operation per seat, `begin_direct` before positions and `end_direct`, nothing left open without a grab.
- **I-E3** The grabbed window is live, not minimized, not fullscreen.

## Settling and round trips

- **I-D1** A second update without input changes no target and has no effect. (Not on outputs a few pixels wide, where the strip's view may flip between two offsets with nothing on it.)
- **I-D3** After the last external change (any input but what windows commit and say about themselves, any setting; new size hints are an external change, the window's request), one window gets at most `settle::LIMIT` (3) proposals, a new size or new states, whatever its client commits; `Model::settling` (the shell's `settling`) counts exactly them. A client that answers every proposal in order with the size proposed (the second soak's slow stubs) gets at most one, a size it took cut to its usable area (a drag may propose more): a late answer to a proposal replaced since is never proposed back. One that rounds or clamps may have its rounding taken, within the bound (several proposals of one size in flight, answered with a size that coincides with a later one, cannot be told apart from sizes alone). Once every client has answered everything, nothing more is proposed.
- **I-D2** Stating the same fact twice (a size, an area, a connector name, a setting, rules, a layout, a click, a maximize, minimize or fullscreen request) is stating it once.
- **I-M1** Tiling → stacking → tiling (and the other way) gives every window its place back.
- **I-M2** Maximize, fullscreen, a keyboard snap and the opposite arrow undo themselves exactly; minimizing and bringing back a free window too.
- **I-M3** A layout switch and back restores the arrangement, for layouts that keep only the order (grid, monocle) and for those with state of their own (columns, master-stack, spiral, dwindle: each workspace keeps its earlier layouts).
- **I-M4** A move ended early leaves the window where it was before the drag.
- **I-O2** An output that goes and comes back (the same monitor on the same connector, also within one update, or on another connector) gets its own workspaces back in their order, with the free geometry their windows had; another monitor on its connector does not.
- **I-O3** After an output changes, a free window that was on it, at least partly, still is.
- **I-L3** What is done on the focused output leaves the windows of the others where they are.
- **I-R1** A restart puts every window back: per output the same workspaces in the same order with the same windows (named ones by name), the same windows minimized and shown, the same focus.
- **I-R2** A tag says what was written into it: the place, minimized and the name in the form an older metator wrote (still read), and the whole state in the current one.
- **I-R3** A restart is invisible: the mode, the focused output, per output the shown workspace and every workspace's layout, every window's target (where, shown, tiled, maximized, fullscreen), floating and minimized, and the focus are what they were, also when nothing had focus; and what the state file keeps: each workspace's earlier layouts as switching back finds them (their own numbers, scroll, columns with widths, height shares and tabs), the workspace each output showed before, the layout of a named or shown workspace without windows, where an empty shown workspace is, and the scroll a maximized column gives back. A shown empty workspace at any place (the first, in the middle, the one at the end) is shown again at its place and every window keeps its workspace's number, also with an older state file or none (the tags carry it, `show=N`). The tag carries what limen does not know: whether the workspace was shown, the mode, the workspace's layout, the window's column and row with the column's width, its height share, tabs and the active window and row, the strip's scroll, floating, the free geometry from the usable area's corner, a snap zone and the place before it, maximized, fullscreen, on top, on all workspaces, the scratchpad, and its place in the workspace's focus history, and where its output's shown workspace is when that one has no windows. The state file (`model::resume`, `resume_file.rs`) carries what no window's tag can: the mode and the layouts of workspaces without windows, the focused output while no window has focus, the earlier layouts, back and forth.
- **I-K1** Configuration reloads as victi-config gives them, at any point, keep every invariant.
- **I-H1** The events of one update, in any order limen may send them, end in the same targets (the fake compositor, `tests/compositor/takeover.rs`).

## The switcher and the overview (`tests/compositor/frames.rs`)

Not generated: metator's own surfaces against the fake compositor, with a stage that draws or does not (found in a soak run).

- **I-K1** The switcher and the overview's overlay get the keyboard only once their first picture is on screen; one that has not drawn within `KeyHold::FIRST_FRAME` (3 s) of being made closes (the overview leaves), and the focused window kept the keyboard meanwhile.
- **I-K2** One that was given the keyboard and has not had it enter within `KeyHold::ENTER` (1 s) closes; one that loses it (to a lock screen, an exclusive layer) closes. Neither stays open without the keyboard where metator has a keyboard to see it with.
- **I-K3** Closing never waits for a key release: a switcher whose modifiers were let go before it had the keyboard reads them from the modifiers that come with the keyboard's `enter`, and switches.

## The window menu (`tests/compositor/menu.rs`)

Not generated with the model's alphabet: random sequences of right clicks on frames, keys and clicks on the menu, presses elsewhere, the switcher, the overview, a layer surface taking the keyboard exclusively, windows opening and unmapping, outputs, mode switches, fullscreen, a menu scene dying, and stopped scenes letting go of their surfaces late, against the fake compositor's xdg-shell, which posts the errors limen posts.

- **I-U1** No protocol error: never a popup grab beside an open grabbing popup (`not_the_topmost_popup`), never a grab on a mapped popup, never an `xdg_surface` destroyed before its popup, never a configure acked after the role is gone.
- **I-U2** At most one grabbing popup is open (not destroyed, not dismissed) at any time.
- **I-U3** No popup outlives the decoration it is a popup of.

## Layouts on their own (`layout.rs`)

- **I-L2** For any operations: one tile per window in layout order, finite and non-negative; hidden and raised windows are the layout's; the active one is not hidden; tiles inside the area minus the outer gap (a tile thinner than the gap collapses inside its cell); list layouts without maximized windows tile the area exactly; shown tiles do not overlap; arranging again from the returned scroll gives the same.
- **I-L4** Removing the window just inserted gives the arrangement back.
- **I-L5** Twice the area and twice the gaps give twice every rectangle (without swaps or drops, whose half-pixel thresholds do not scale).
- **I-L6** A list layout's rectangles depend on the number of windows only, not on which is where or active.
- **I-L7** The grid equals a plain reference.
- **I-L8** Converting a layout keeps its windows in order and the active one.

## The shell's socket (`ipc.rs`)

- **I-C1** No request line makes the parser panic; every line gets one JSON answer with `ok`.
- **I-C2** A request longer than `ipc::MAX_LINE` (64 KiB) is refused and the connection closed; nothing reads it whole.
- **I-C3** A subscriber that does not read never blocks publishing, and holds at most `ipc::SUBSCRIBER_QUEUE` lines before it is dropped; one that reads gets everything.

## What is not asserted, and why

- **Minimum sizes in list layouts** (master-stack, monocle, grid, spiral, dwindle, scripted): their cells are what the layout says; a window whose minimum is larger than its cell is proposed the cell and, keeping its minimum, clipped (I-G2). Nothing is logged and nothing is proposed again for it. Only columns size their cells by the hints (I-G10).
- **Snapped and maximized free windows** are proposed their zone, whatever their hints say.
- **Free windows the user left partly off an output** stay so; only output changes are checked to keep windows reachable (I-O3).
- **Exact geometry after bringing back a minimized tiled window**: it opens next to the active window, not where it was (a design question below).
- **What the state file names by a window the model never learnt the identifier of** (a window opened before anything was known of it, which limen never does: it sends the identifier before the first update): its workspace is not found again, so the state file's part of I-R3 is not compared then.
- **A restart without the state file** (another session, a file that does not parse, the first metator of a session): the mode without windows, the focused output without focus, earlier layouts and back and forth are lost as before; I-R3 is checked with the file.
- **Restarts with rules**: rules apply again to every window a restarted metator takes over; a rule that puts windows on all workspaces gathers them on the shown one (a design question below).
- **Named workspaces without an output, or away from their output, across a restart**: they are made again where the settings put them (the first output, their own one), so their names are compared only where they are.
- **Windows on all workspaces after their output goes**: they stay with whichever output shows them (a design question below).
- **Scripted layouts** are not generated: the scripts' validator and sandbox are tested in `tests/script`; with no scripts a scripted layout falls back to columns.
- **The pixels**: frames, the overview and the switcher are tested elsewhere (`tests/chrome`, `tests/compositor/frames.rs`, `tests/e2e`).
