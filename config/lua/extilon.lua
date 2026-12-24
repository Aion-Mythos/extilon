---@meta
-- SPDX-License-Identifier: GPL-3.0-or-later
-- Describes the configuration of Extilon for the Lua language server.
-- Extilon does not read this file.

---@class extilon.Config
---@field font? extilon.Font
---@field theme? string Name of a file in themes/, without ".lua". Default "catppuccin-mocha".
---@field cursor? extilon.Cursor
---@field scrollback? integer Rows of history per tab. Default 10000.
---@field padding? number Space around the text in pixels. Default 6.
---@field guard? string[] Programs that ask before their tab closes. A name can end in "*", and "git rebase" means git with that command. Replaces the default list.
---@field keys? extilon.Keys
---@field fetch? extilon.Fetch

---@class extilon.Font
---@field family? string Name of the font as `fc-list` shows it. Default "JetBrains Mono NL".
---@field size? number Size in points, from 4 to 96. Default 11.

---@class extilon.Cursor
---@field shape? "block"|"underline"|"bar" Default "block".
---@field blink? boolean Default true.

---Shortcuts such as "Ctrl+Shift+T". `false` switches one off.
---@class extilon.Keys
---@field new_tab? string|false Default "Ctrl+Shift+T".
---@field close_tab? string|false Default "Ctrl+Shift+W".
---@field next_tab? string|false Default "Ctrl+Tab".
---@field previous_tab? string|false Default "Ctrl+Shift+Tab".
---@field copy? string|false Default "Ctrl+Shift+C".
---@field paste? string|false Default "Ctrl+Shift+V".
---@field page_up? string|false Default "Shift+PgUp".
---@field page_down? string|false Default "Shift+PgDown".
---@field fetch? string|false Shows the fetch again. Default "Ctrl+Shift+F".

---@class extilon.Fetch
---@field show? "first-tab"|"every-tab"|"never" Default "first-tab".
---@field logo? string|false Path of a PNG or SVG file, "ascii" for text, or `false` for none.
---@field modules? extilon.FetchModules
---@field custom? (fun(): string?, string?)[] Functions that return a label and a text. They run in the background each time the fetch is shown.

---Set a module to `false` to hide its line.
---@class extilon.FetchModules
---@field os? boolean
---@field kernel? boolean
---@field desktop? boolean
---@field uptime? boolean
---@field packages? boolean
---@field cpu? boolean
---@field gpu? boolean
---@field memory? boolean
---@field disk? boolean
---@field ip? boolean
---@field theme? boolean
---@field font? boolean
---@field renderer? boolean

---What a file in themes/ returns. Colours look like "#89b4fa".
---@class extilon.Theme
---@field foreground string
---@field background string
---@field ansi string[] The 16 terminal colours: eight normal ones, then eight bright ones.
---@field cursor? string
---@field selection? string
---@field surface? string Background of the tab bar and menus.
---@field muted? string Text that matters less.
---@field accent? string Marks the current tab.
---@field warning? string Warnings, and tabs in which a program runs as root.
