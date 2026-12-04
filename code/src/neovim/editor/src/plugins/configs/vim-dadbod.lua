--[[
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
────────────────────────────────────────────────
Plugin: vim-dadbod
Source: https://github.com/tpope/vim-dadbod

Dadbod is a Vim plugin for interacting with databases
────────────────────────────────────────────────
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
--]]

return {
    "tpope/vim-dadbod",
    lazy = {
        cmd = { "DBUI", "DBUIToggle", "DBUIAddConnection", "DBUIFindBuffer" },
    },
    dependencies = {
        "vim-dadbod-ui", -- configs/vim-dadbod-ui.lua
        { "kristijanhusak/vim-dadbod-completion", lazy = { ft = { "sql", "mysql", "plsql" } } },
    },
}
