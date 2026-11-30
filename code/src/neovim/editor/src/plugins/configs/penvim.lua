--[[
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
────────────────────────────────────────────────
Plugin: penvim
Source: https://github.com/Abstract-IDE/penvim

project's root directory and documents indentation detector with project based config loader
────────────────────────────────────────────────
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
--]]

return {
    "Abstract-IDE/penvim",
    opts = {
        project_env = {
            enable = true,
            config_name = ".__nvim__.lua",
        },
        -- Project roots come from Abstract's own root plugin (src/plugins/root).
        rooter = {
            enable = false,
        },
        indentor = {
            enable = true,
            indent_length = 4,
            indent_type = "auto",
        },
    },
}
