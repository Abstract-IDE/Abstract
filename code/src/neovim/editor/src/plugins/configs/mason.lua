--[[
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
────────────────────────────────────────────────
Plugin: mason.nvim
Source: https://github.com/mason-org/mason.nvim

Portable package manager for Neovim: LSP servers, DAP servers, linters and formatters.
────────────────────────────────────────────────
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
--]]

local M = {
    "mason-org/mason.nvim",
    lazy = {
        event = { "CmdlineEnter", "BufRead", "BufNewFile", "InsertEnter" },
    },
    -- configured by this file's config, after mason (see the --[[@rs]] setups below)
    dependencies = {
        { "nvimtools/none-ls.nvim", lazy = true },
        { "mason-org/mason-lspconfig.nvim", lazy = true, dependencies = { "neovim/nvim-lspconfig" } },
        { "jay-babu/mason-null-ls.nvim", lazy = { event = { "BufReadPre", "BufNewFile" } } },
        { "jay-babu/mason-nvim-dap.nvim", lazy = true },
    },
}
M.config = function()
    require("mason").setup({
        log_level = vim.log.levels.INFO,
        max_concurrent_installers = 4,
        ui = {
            check_outdated_packages_on_open = true,
            border = "rounded",
            width = 0.8,
            height = 0.9,
            icons = {
                package_installed = "✓",
                package_pending = "➜",
                package_uninstalled = "✗",
            },
        },
    })

    -- === must be loaded after mason ===
    -- WARN! order matters
    --[[@rs $LSP_SETUP ]]
    --[[@rs $LSPCONFIG_SETUP ]]
    --[[@rs $MASON_NULL_LS_SETUP ]]
    --[[@rs $NVIM_DAP_SETUP ]]
    --[[@rs $NONE_LS_SETUP ]]
end

return M
