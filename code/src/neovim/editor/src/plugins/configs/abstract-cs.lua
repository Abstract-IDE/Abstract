--[[
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
─────────────────────────────────────────────────
Plugin: Abstract-cs
Source: https://github.com/Abstract-IDE/Abstract-cs

Colorscheme for (neo)vim written in lua,
specially made for roshnivim with Tree-sitter support.
─────────────────────────────────────────────────
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
--]]

local spec = {
    "Abstract-IDE/Abstract-cs",
    branch = "rewrite-2",
    lazy = false,
    priority = 1000,
}


spec.config = function()
    require("abstract_cs").setup()
    -- setup() clears and sets the highlights itself, not through
    -- `:colorscheme`, so no ColorScheme event fires: whatever redefines its
    -- groups on it (ab-nui's backdrop and derived groups) would miss this.
    vim.api.nvim_exec_autocmds("ColorScheme", { pattern = vim.g.colors_name, modeline = false })
end

return spec
