--!strict
-- centred-master.luau: the master windows in a column in the middle, the
-- others split between a column on each side (the first on the right).
-- grow-column / shrink-column (and a Super + right drag) change how wide
-- the middle is; increase-masters / decrease-masters how many it holds.

metator.layout("centred-master", {
	state = { ratio = 0.5, masters = 1 },
	arrange = function(ctx)
		local a, n = ctx.area, ctx.count
		local m = math.clamp(math.floor(ctx.state.masters or 1), 0, n)
		local ratio = math.clamp(ctx.state.ratio or 0.5, 0.1, 0.9)
		local out = {}
		-- Windows first..last one below the other in a column.
		local function column(x: number, w: number, first: number, last: number)
			local k = last - first + 1
			for i = first, last do
				out[i] = { x = x, y = a.y + a.h / k * (i - first), w = w, h = a.h / k }
			end
		end
		if m == 0 or m == n then
			-- One kind only: side by side.
			for i = 1, n do
				out[i] = { x = a.x + a.w / n * (i - 1), y = a.y, w = a.w / n, h = a.h }
			end
			return out
		end
		local mw = a.w * ratio
		local rest = n - m
		if rest == 1 then
			-- Master on the left, one beside it.
			column(a.x, mw, 1, m)
			column(a.x + mw, a.w - mw, n, n)
			return out
		end
		local side = (a.w - mw) / 2
		column(a.x + side, mw, 1, m)
		local right = math.ceil(rest / 2)
		column(a.x + side + mw, side, m + 1, m + right)
		column(a.x, side, m + right + 1, n)
		return out
	end,
	-- Growing a master widens the middle; growing a side window narrows it.
	resize = function(ctx, axis, delta)
		if axis ~= "width" then
			return nil
		end
		local state = table.clone(ctx.state)
		local master = ctx.active ~= nil and ctx.active <= (state.masters or 1)
		state.ratio = math.clamp((state.ratio or 0.5) + (if master then delta else -delta), 0.1, 0.9)
		return { state = state }
	end,
})
