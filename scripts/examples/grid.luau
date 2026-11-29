--!strict
-- grid.luau: metator's built-in grid (src/layout/grid.rs) as a script.
-- As many columns as the square root of the number of windows (rounded
-- up), as many rows as needed; the last row, when it is not full, shares
-- its width among fewer windows. tests/script/grid.rs checks that it gives
-- exactly the Rust layout's rectangles, gaps included.

metator.layout("script-grid", {
	arrange = function(ctx)
		local a, n = ctx.area, ctx.count
		local columns = math.ceil(math.sqrt(n))
		local rows = (n + columns - 1) // columns
		local h = a.h / rows
		local out = {}
		for row = 0, rows - 1 do
			local inRow = math.min(n - row * columns, columns)
			local w = a.w / inRow
			for c = 0, inRow - 1 do
				table.insert(out, { x = a.x + w * c, y = a.y + h * row, w = w, h = h })
			end
		end
		return out
	end,
})
