--!strict
-- fibonacci.luau: each window but the last takes the golden share of what
-- is left, the splits turning round inwards: left, top, right, bottom.
-- grow-column / shrink-column change the share (state.ratio).

metator.layout("fibonacci", {
	state = { ratio = 0.618 },
	arrange = function(ctx)
		local r = math.clamp(ctx.state.ratio or 0.618, 0.1, 0.9)
		local rest = table.clone(ctx.area)
		local out = {}
		for i = 1, ctx.count do
			if i == ctx.count then
				out[i] = rest
				break
			end
			local turn = (i - 1) % 4
			local part
			if turn == 0 then
				part = { x = rest.x, y = rest.y, w = rest.w * r, h = rest.h }
				rest = { x = rest.x + part.w, y = rest.y, w = rest.w - part.w, h = rest.h }
			elseif turn == 1 then
				part = { x = rest.x, y = rest.y, w = rest.w, h = rest.h * r }
				rest = { x = rest.x, y = rest.y + part.h, w = rest.w, h = rest.h - part.h }
			elseif turn == 2 then
				part = { x = rest.x + rest.w * (1 - r), y = rest.y, w = rest.w * r, h = rest.h }
				rest = { x = rest.x, y = rest.y, w = rest.w - part.w, h = rest.h }
			else
				part = { x = rest.x, y = rest.y + rest.h * (1 - r), w = rest.w, h = rest.h * r }
				rest = { x = rest.x, y = rest.y, w = rest.w, h = rest.h - part.h }
			end
			out[i] = part
		end
		return out
	end,
})
