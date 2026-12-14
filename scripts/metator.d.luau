--!strict
-- metator.d.luau: type definitions for metator's scripts (metator 0.1).
--
-- For luau-lsp, add this file to `luau-lsp.types.definitionFiles`; metator
-- writes it into ~/.config/victi/metator/ when that folder has none. The
-- reference is docs/scripting.md; tests/script/api.rs checks that every
-- field of `metator` below exists at run time and is documented there.

export type Rect = { x: number, y: number, w: number, h: number }
export type Point = { x: number, y: number }
export type Size = { w: number, h: number }
export type Direction = "left" | "right" | "up" | "down"

-- A tiled window as a layout sees it (`ctx.windows`).
export type LayoutWindow = {
	id: number,
	index: number,
	identifier: string?,
	app_id: string?,
	title: string?,
	-- A secret window (a window rule's `secret`, a password prompt): a
	-- plugin's script is told its title empty.
	secret: boolean,
	min: Size,
	max: Size,
	fixed: boolean,
	focused: boolean,
	urgent: boolean,
	active: boolean,
	maximized: boolean,
	state: { [string]: any },
}

-- What a layout function gets. Read-only: copy with table.clone to change.
export type LayoutContext = {
	layout: string,
	area: Rect,
	usable: Rect,
	gaps: { inner: number, outer: number, applied: boolean },
	windows: { LayoutWindow },
	count: number,
	active: number?,
	state: { [string]: any },
	params: {
		default_width: number,
		master_ratio: number,
		masters: number,
		orientation: string,
		split_ratio: number,
	},
}

export type Arrangement = { Rect } | {
	rects: { Rect },
	hidden: { number }?,
	raised: { number }?,
	tabs: { { number } }?,
}

-- What a layout hook may return to change the layout (all optional).
export type LayoutChange = {
	order: { number }?,
	active: number?,
	state: { [string]: any }?,
	windows: { [number]: { [string]: any } }?,
	index: number?,
}

export type LayoutSpec = {
	arrange: (ctx: LayoutContext) -> Arrangement,
	focus: ((ctx: LayoutContext, direction: Direction) -> number?)?,
	move: ((ctx: LayoutContext, direction: Direction) -> LayoutChange?)?,
	resize: ((ctx: LayoutContext, axis: "width" | "height", delta: number) -> LayoutChange?)?,
	message: ((ctx: LayoutContext, name: string, value: any) -> LayoutChange?)?,
	insert: ((ctx: LayoutContext, window: LayoutWindow, near: number?) -> (number | LayoutChange)?)?,
	drop: ((ctx: LayoutContext, window: LayoutWindow, point: Point) -> number?)?,
	state: { [string]: any }?,
	gaps: boolean?,
	sequential: boolean?,
	fallback: ("grid" | "master-stack" | "monocle" | "spiral" | "dwindle")?,
	cycle: boolean?,
}

-- A window as the read API and the events give it.
export type Window = {
	id: number,
	identifier: string?,
	app_id: string?,
	title: string?,
	-- A secret window (a window rule's `secret`, a password prompt): a
	-- plugin's script is told its title empty.
	secret: boolean,
	parent: number?,
	modal: boolean,
	min: Size,
	max: Size,
	fixed: boolean,
	pid: number?,
	output: string?,
	workspace: number?,
	workspace_id: number,
	focused: boolean,
	visible: boolean,
	tiled: boolean,
	floating: boolean,
	maximized: boolean,
	fullscreen: boolean,
	minimized: boolean,
	urgent: boolean,
	always_on_top: boolean,
	all_workspaces: boolean,
	scratchpad: boolean,
	rect: Rect?,
	free: Rect?,
}

export type Workspace = {
	id: number,
	index: number,
	name: string?,
	output: string,
	shown: boolean,
	layout: string,
	windows: { number },
	focused: boolean,
}

export type Output = {
	id: number,
	name: string,
	area: Rect,
	geometry: Rect,
	focused: boolean,
	workspace: number,
	workspaces: { Workspace },
}

export type State = {
	mode: "scrolling" | "tiling" | "stacking",
	focus: number?,
	outputs: { Output },
	windows: { Window },
	layouts: { string },
}

-- A window that opens, as a rule's matcher gets it (it has no place yet).
export type NewWindow = {
	id: number,
	identifier: string?,
	app_id: string?,
	title: string?,
	-- A secret window (a window rule's `secret`, a password prompt): a
	-- plugin's script is told its title empty.
	secret: boolean,
	parent: number?,
	modal: boolean,
	min: Size,
	max: Size,
	fixed: boolean,
	pid: number?,
}

export type RuleProps = {
	floating: boolean?,
	size: Size?,
	position: ("centre" | Point)?,
	workspace: number?,
	output: string?,
	column_width: number?,
	fullscreen: boolean?,
	maximized: boolean?,
	focus: boolean?,
	opacity: number?,
	layout: string?,
	always_on_top: boolean?,
	all_workspaces: boolean?,
	snap: ("left" | "right" | "top-left" | "top-right" | "bottom-left" | "bottom-right" | "maximize")?,
}

export type EventName =
	"window-opened"
	| "window-closed"
	| "focus-changed"
	| "workspace-changed"
	| "output-added"
	| "output-removed"
	| "title-changed"
	| "urgent"
	| "switch"

export type Event = {
	event: EventName,
	window: Window?,
	previous: number?,
	old: string?,
	output: { id: number, name: string }?,
	workspace: { id: number, index: number, name: string? }?,
	-- "switch": which ("lid", "tablet_mode") and whether it is on (the lid
	-- closed, in tablet mode).
	kind: string?,
	on: boolean?,
}

export type WindowRef = number | { id: number }
export type WorkspaceRef = number | string | { id: number }

declare metator: {
	-- Registering (at a script's top level, or later).
	layout: (name: string, spec: LayoutSpec | (ctx: LayoutContext) -> Arrangement) -> (),
	on: (event: EventName, handler: (event: Event) -> ()) -> (),
	rule: (matcher: ((window: NewWindow) -> any) | { app_id: string?, title: string? }, props: RuleProps?) -> (),
	bind: (chord: string, run: (() -> ()) | string, ...string) -> boolean,
	action: (name: string, run: (...string) -> ()) -> (),
	after: (ms: number, run: (id: number) -> ()) -> number,
	every: (ms: number, run: (id: number) -> ()) -> number,
	cancel: (id: number) -> (),

	-- Reading: the model as of this call, read-only.
	state: () -> State,
	windows: () -> { Window },
	window: (window: WindowRef) -> Window?,
	focused: () -> Window?,
	outputs: () -> { Output },
	workspaces: (output: string?) -> { Workspace },
	matches: (pattern: string, value: string?) -> boolean,

	-- Commanding: applied after the call returns, in the same update.
	focus: (window: WindowRef) -> (),
	close: (window: WindowRef) -> (),
	move_to_workspace: (window: WindowRef, workspace: WorkspaceRef, output: string?) -> (),
	float: (window: WindowRef, on: boolean?) -> (),
	set_size: (window: WindowRef, w: number, h: number) -> (),
	set_position: (window: WindowRef, x: number, y: number) -> (),
	set_layout: (name: string, workspace: WorkspaceRef?) -> (),
	maximize: (window: WindowRef, on: boolean?) -> (),
	fullscreen: (window: WindowRef, on: boolean?) -> (),
	minimize: (window: WindowRef) -> (),
	spawn: (...(string | { string })) -> (),
	run: (action: string, ...string) -> (),

	-- Its own.
	store: { [string]: any },
	script: string,
	version: string,
}
