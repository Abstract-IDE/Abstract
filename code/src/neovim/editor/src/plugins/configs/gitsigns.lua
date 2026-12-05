--[[
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
─────────────────────────────────────────────────
Plugin: gitsigns.nvim
Source: https://github.com/lewis6991/gitsigns.nvim

Deep buffer integration for Git

       ┃ ┃ │  ┆
─────────────────────────────────────────────────
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
--]]

return {
    "lewis6991/gitsigns.nvim",
    lazy = {
        event = { "BufReadPre", "BufNewFile", "InsertEnter" },
    },
    opts = {
        signs = {
            add = { text = "│" },
            change = { text = "│" },
            delete = { text = "_" },
            topdelete = { text = "‾" },
            changedelete = { text = "~" },
            untracked = { text = "┆" },
        },
        signcolumn = true,
        numhl = false,
        linehl = false,
        word_diff = false,
        watch_gitdir = {
            follow_files = true,
        },
        auto_attach = true,
        attach_to_untracked = false,
        current_line_blame = false,
        current_line_blame_opts = {
            virt_text = true,
            virt_text_pos = "eol",
            delay = 1000,
            ignore_whitespace = false,
            virt_text_priority = 100,
        },
        current_line_blame_formatter = "<author>, <author_time:%R> - <summary>",
        sign_priority = 6,
        update_debounce = 100,
        status_formatter = nil,
        max_file_length = 40000,
        preview_config = {
            border = "single",
            style = "minimal",
            relative = "cursor",
            row = 0,
            col = 1,
        },
    },
    config = function(_, opts)
        require("gitsigns").setup(opts)
        -- The working tree's diff (`:Gitsigns diff`, no revision or paths) is
        -- the explorer's review: the same tree, keys and look as the rest of
        -- Abstract. A revision, paths or `--commit` still go to gitsigns.
        local actions = require("gitsigns.actions")
        local diff = actions.diff
        actions.diff = function(revision, paths, diff_opts, callback)
            if type(paths) == "function" then
                callback = paths
            elseif type(diff_opts) == "function" then
                callback = diff_opts
            end
            local plain = revision == nil
                and (type(paths) ~= "table" or #paths == 0)
                and not (type(diff_opts) == "table" and diff_opts.commit)
            if plain then
                require("explorer").review()
                if type(callback) == "function" then callback() end
                return
            end
            return diff(revision, paths, diff_opts, callback)
        end
    end,
}
