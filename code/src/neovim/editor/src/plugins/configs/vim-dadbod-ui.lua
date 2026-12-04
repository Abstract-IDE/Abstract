--[[
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
────────────────────────────────────────────────
Plugin: vim-dadbod-ui
Source: https://github.com/kristijanhusak/vim-dadbod-ui

Simple UI for vim-dadbod (https://github.com/tpope/vim-dadbod),
the Vim plugin for interacting with databases.
────────────────────────────────────────────────
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
--]]

return {
    "kristijanhusak/vim-dadbod-ui",
    lazy = true,
    -- Before its plugin/ script, which reads it.
    init = function()
        vim.g.db_ui_use_nerd_fonts = 1
    end,
}
