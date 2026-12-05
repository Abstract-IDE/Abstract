--[[
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
────────────────────────────────────────────────
Plugin: noice.nvim
Source: https://github.com/folke/noice.nvim

💥 Highly experimental plugin that completely replaces
the UI for messages, cmdline and the popupmenu.
────────────────────────────────────────────────
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
--]]

-- Noice's `notify` view (vim.notify, errors, warnings, long messages) shown
-- by Abstract's notifier (src/plugins/notifier): a noice backend calling
-- `require("notifier")`, modelled on noice's own notify backends.
local function notifier_backend()
    local Manager = require("noice.message.manager")
    local Util = require("noice.util")
    local View = require("noice.view")

    local defaults = {
        title = "Notification",
        merge = false,
        level = nil,
        replace = false,
    }

    ---@class AbstractNotifierView: NoiceView
    ---@field notif_id? string|number
    local M = View:extend("AbstractNotifierView")

    function M.dismiss()
        require("notifier").hide()
    end

    function M:is_available()
        return package.loaded["notifier"] ~= nil
    end

    function M:update_options()
        self._opts = vim.tbl_deep_extend("force", defaults, self._opts)
    end

    function M:_notify(msg)
        local opts = {
            title = msg.title or self._opts.title,
            timeout = self._opts.timeout,
            id = self._opts.replace and self.notif_id or nil,
            -- Kept while Neovim waits at a prompt.
            keep = function()
                return Util.is_blocking() and true or false
            end,
        }
        if msg.opts then
            opts = vim.tbl_deep_extend("force", opts, msg.opts)
            if msg.opts.id then
                local m = Manager.get_by_id(msg.opts.id)
                opts.id = m and m.opts.notify_id or msg.opts.id
                if type(opts.id) == "table" and opts.id.id then
                    opts.id = opts.id.id
                end
            end
            -- `replace` (nvim-notify's) holds what noice's vim.notify returned:
            -- a noice message (or its id). Its notification is the one to
            -- replace; a message without one replaces nothing.
            opts.replace = nil
            local replace = msg.opts.replace
            local rid = type(replace) == "table" and replace.id or replace
            if type(rid) == "number" then
                local m = Manager.get_by_id(rid)
                if m and m.opts.notify_id ~= nil then
                    opts.id = m.opts.notify_id
                end
            end
        end
        self.notif_id = require("notifier").notify(msg.content or "", self._opts.level or msg.level, opts)
        for _, m in ipairs(msg.messages) do
            m.opts.notify_id = self.notif_id
        end
    end

    function M:show()
        local todo = {}
        if self._opts.merge then
            table.insert(todo, { content = self:content(), messages = self._messages })
        else
            for _, m in ipairs(self._messages) do
                table.insert(todo, {
                    content = m:content(),
                    messages = { m },
                    title = m.opts.title,
                    level = m.level,
                    opts = m.opts,
                })
            end
        end
        self:clear()
        for _, msg in ipairs(todo) do
            self:_notify(msg)
        end
    end

    function M:hide()
        if self._opts.merge and self.notif_id then
            require("notifier").hide(self.notif_id)
            self.notif_id = nil
        end
    end

    return M
end

return {
    "folke/noice.nvim",
    lazy = {
        event = "VeryLazy",
    },
    opts = {
        lsp = {
            signature = { enabled = false },
            hover = { enabled = false },
        },
        presets = {
            bottom_search = false,
            command_palette = true,
            long_message_to_split = true,
            inc_rename = false,
            lsp_doc_border = true,
        },
        health = {
            checker = false,
        },
        cmdline = {
            enabled = true,
            view = "cmdline",
        },
        views = {
            notify = { backend = "abstract_notifier" },
        },
    },
    config = function(_, opts)
        package.preload["noice.view.backend.abstract_notifier"] = notifier_backend
        require("noice").setup(opts)
    end,
}
