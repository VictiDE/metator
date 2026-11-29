--!strict
-- auto-float.luau: windows whose title says they are a dialog float,
-- centred. Script rules apply after metator.toml's [[rules]]; a pattern
-- between slashes is a regular expression, as in [[rules]].

metator.rule(function(win)
	return win.title ~= nil and metator.matches("/(?i)(preferences|settings|about|properties)/", win.title)
end, { floating = true, position = "centre" })

-- The same by pattern, without a function: every GNOME settings panel.
metator.rule({ app_id = "org.gnome.Settings*" }, { floating = true, size = { w = 900, h = 640 } })
