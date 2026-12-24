-- SPDX-License-Identifier: GPL-3.0-or-later
-- The configuration of Extilon. Changes apply as soon as you save.
-- Everything here is optional; these are the defaults.
-- types/extilon.lua describes every setting, and editors with the Lua
-- language server show it while you type.

---@type extilon.Config
return {
  font = { family = "JetBrains Mono NL", size = 11 },

  -- The name of a file in themes/, without ".lua".
  theme = "catppuccin-mocha",

  fetch = {
    show = "first-tab", -- or "every-tab" or "never"

    -- Switch single lines off:
    -- modules = { gpu = false, renderer = false },

    -- Add lines of your own:
    -- custom = {
    --   function() return "Editor", os.getenv("EDITOR") or "none" end,
    -- },
  },
}
