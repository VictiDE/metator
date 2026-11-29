--!strict
-- focus-new.luau: focus follows a new window wherever it opens, also on a
-- workspace that is not shown (which is then shown) or after a rule said
-- `focus = false`. Dialogs that cannot be resized are left alone.

metator.on("window-opened", function(ev)
	local win = ev.window
	if win and not win.focused and not win.minimized and not win.fixed then
		metator.focus(win)
	end
end)
