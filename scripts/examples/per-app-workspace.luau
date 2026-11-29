--!strict
-- per-app-workspace.luau: some apps open on their own workspace, without
-- taking focus. A number is a workspace of the focused output (from 1); a
-- name is a workspace named in the settings, which a rule cannot name, so
-- a hook moves the window there once it has opened.

local placement: { [string]: number | string } = {
	["firefox"] = 2,
	["org.mozilla.Thunderbird"] = 3,
	["Slack"] = "chat",
}

metator.rule(function(win)
	local to = placement[win.app_id or ""]
	if typeof(to) == "number" then
		return { workspace = to, focus = false }
	end
	return nil
end)

metator.on("window-opened", function(ev)
	local win = ev.window
	local to = if win then placement[win.app_id or ""] else nil
	if win and typeof(to) == "string" then
		metator.move_to_workspace(win, to)
	end
end)
