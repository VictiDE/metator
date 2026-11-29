--!strict
-- init.luau: the script that runs first. Key bindings, an action, a timer
-- and the store.

-- metator.toml's [[bindings]] win over a chord bound here; a chord bound
-- here wins over metator's built-in chords.
metator.bind("Super+Shift+G", "set-layout", "grid")
metator.bind("Super+Shift+C", function()
	metator.set_layout("centred-master")
end)

-- `metator msg action gather`: every window of the focused output comes
-- to the focused workspace.
metator.action("gather", function()
	local here = metator.focused()
	if not here then
		return
	end
	for _, win in metator.windows() do
		if win.output == here.output and win.workspace ~= here.workspace and not win.minimized then
			metator.move_to_workspace(win, here.workspace or 1)
		end
	end
end)

-- Kept across restarts when metator has a state file.
metator.store.starts = (metator.store.starts or 0) + 1
print("init.luau: start number " .. metator.store.starts)
