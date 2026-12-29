-- The few windows nvim-java makes with nui.nvim (its profile editor and its
-- test report), without nui.nvim: just the parts of `nui.popup`, `nui.menu`,
-- `nui.layout` and `nui.utils.autocmd` it calls.

local api = vim.api

local function class(parent)
    local c = setmetatable({}, {
        __index = parent,
        __call = function(c, ...)
            local self = setmetatable({}, { __index = c })
            self:init(...)
            return self
        end,
    })
    return c
end

---A size or place given in cells, or as "50%" (or 0.5) of `whole`.
local function cells(size, whole)
    if type(size) == "string" and size:sub(-1) == "%" then
        return math.floor(whole * tonumber(size:sub(1, -2)) / 100)
    end
    size = tonumber(size) or 0
    return size > 0 and size < 1 and math.floor(whole * size) or size
end

---Where a box of `size` goes on the screen, borders and all.
---@return { row: integer, col: integer, width: integer, height: integer }
local function place(position, size, border)
    local cols, rows = vim.o.columns, vim.o.lines - math.max(vim.o.cmdheight, 1)
    if type(size) ~= "table" then
        size = { width = size, height = size }
    end
    if type(position) ~= "table" then
        position = { row = position or "50%", col = position or "50%" }
    end
    local width = math.min(cells(size.width or "50%", cols) + border, cols)
    local height = math.min(cells(size.height or "50%", rows) + border, rows)
    return {
        row = math.max(cells(position.row, rows - height), 0),
        col = math.max(cells(position.col, cols - width), 0),
        width = width,
        height = height,
    }
end

-- ── Popup ──────────────────────────────────────────────────────────────

local Popup = class()

function Popup:init(opts)
    self.opts = opts or {}
    self.bufnr = api.nvim_create_buf(false, true)
end

local function has_border(opts)
    local style = opts.border and (type(opts.border) == "table" and opts.border.style or opts.border)
    return style and style ~= "none" and style or nil
end

---@param box? table its place, borders and all; without it, the options'
function Popup:mount(box)
    if self.winid then
        return
    end
    local opts = self.opts
    local style = has_border(opts)
    local border = style and 2 or 0
    box = box or place(opts.position, opts.size, border)
    local text = type(opts.border) == "table" and opts.border.text or {}
    self.winid = api.nvim_open_win(self.bufnr, opts.enter or false, {
        relative = "editor",
        row = box.row,
        col = box.col,
        width = math.max(box.width - border, 1),
        height = math.max(box.height - border, 1),
        style = "minimal",
        border = style or "none",
        title = style and text.top or nil,
        title_pos = style and text.top and (text.top_align or "center") or nil,
        footer = style and text.bottom or nil,
        footer_pos = style and text.bottom and (text.bottom_align or "center") or nil,
        focusable = opts.focusable ~= false,
        zindex = opts.zindex or 50,
    })
    for name, value in pairs(opts.win_options or {}) do
        api.nvim_set_option_value(name, value, { win = self.winid, scope = "local" })
    end
    for name, value in pairs(opts.buf_options or {}) do
        api.nvim_set_option_value(name, value, { buf = self.bufnr })
    end
    -- Closed some other way (`:q`).
    self.closed = api.nvim_create_autocmd("WinClosed", {
        pattern = tostring(self.winid),
        once = true,
        callback = function()
            self.closed = nil
            vim.schedule(function()
                self:unmount()
            end)
        end,
    })
end

function Popup:unmount()
    if self.closed then
        pcall(api.nvim_del_autocmd, self.closed)
        self.closed = nil
    end
    local win, buf = self.winid, self.bufnr
    self.winid = nil
    local function close()
        if win and api.nvim_win_is_valid(win) then
            api.nvim_win_close(win, true)
        end
        if buf and api.nvim_buf_is_valid(buf) then
            api.nvim_buf_delete(buf, { force = true })
        end
    end
    -- Not while Neovim is leaving it.
    if not pcall(close) then
        vim.schedule(function()
            pcall(close)
        end)
    end
    if self.on_unmount then
        self.on_unmount()
    end
end

function Popup:map(mode, lhs, rhs, opts)
    opts = vim.tbl_extend("force", { silent = true, nowait = true }, opts or {}, { buffer = self.bufnr })
    opts.noremap = nil
    vim.keymap.set(mode, lhs, rhs, opts)
end

function Popup:on(events, callback, opts)
    api.nvim_create_autocmd(events, {
        buffer = self.bufnr,
        once = opts and opts.once,
        callback = function()
            callback()
        end,
    })
end

-- ── Menu ───────────────────────────────────────────────────────────────

local Menu = class(Popup)

function Menu.item(text, data)
    return vim.tbl_extend("keep", { text = text }, data or {})
end

function Menu.separator(text)
    return { text = text or "", separator = true }
end

function Menu:init(opts, menu)
    Popup.init(self, vim.tbl_extend("force", opts, { enter = true }))
    self.menu = menu
    -- The list may have a hole: nvim-java leaves the first place for the
    -- active profile, and there may be none.
    self.items = {}
    local places = vim.tbl_keys(menu.lines)
    table.sort(places)
    for _, i in ipairs(places) do
        self.items[#self.items + 1] = menu.lines[i]
    end
    self.tree = {
        get_node = function()
            local item = self.winid and self.items[api.nvim_win_get_cursor(self.winid)[1]]
            return item and not item.separator and item or nil
        end,
    }
end

---To the next item, or the one before; round the ends.
function Menu:step(by)
    local row = api.nvim_win_get_cursor(self.winid)[1]
    for _ = 1, #self.items do
        row = (row - 1 + by) % #self.items + 1
        if not self.items[row].separator then
            api.nvim_win_set_cursor(self.winid, { row, 0 })
            return
        end
    end
end

function Menu:mount()
    local style = has_border(self.opts)
    local width = place(self.opts.position, self.opts.size, style and 2 or 0).width - (style and 2 or 0)
    local lines = vim.tbl_map(function(item)
        return item.separator and item.text == "" and ("─"):rep(width) or item.text
    end, self.items)
    api.nvim_buf_set_lines(self.bufnr, 0, -1, false, lines)
    vim.bo[self.bufnr].modifiable = false
    Popup.mount(self)
    vim.wo[self.winid].cursorline = true

    local keys = self.menu.keymap or {}
    local function map(lhs, rhs)
        for _, key in ipairs(type(lhs) == "table" and lhs or { lhs }) do
            self:map("n", key, rhs)
        end
    end
    map(keys.focus_next or { "j", "<Down>", "<Tab>" }, function()
        self:step(1)
    end)
    map(keys.focus_prev or { "k", "<Up>", "<S-Tab>" }, function()
        self:step(-1)
    end)
    map(keys.close or { "<Esc>", "<C-c>" }, function()
        self:unmount()
        if self.menu.on_close then
            self.menu.on_close()
        end
    end)
    map(keys.submit or { "<CR>" }, function()
        local item = self.tree:get_node()
        if item then
            self:unmount()
            if self.menu.on_submit then
                self.menu.on_submit(item)
            end
        end
    end)
    if self.items[1] and self.items[1].separator then
        self:step(1)
    end
    -- What it is on, for whoever follows the cursor.
    api.nvim_exec_autocmds("CursorMoved", { buffer = self.bufnr, modeline = false })
end

-- ── Layout ─────────────────────────────────────────────────────────────

local Layout = class()

---Boxes in a row (or a column: `dir = "col"`), or a popup.
function Layout.Box(content, opts)
    return { content = content, opts = opts or {} }
end

function Layout:init(opts, box)
    self.opts, self.box, self.popups = opts, box, {}
end

function Layout:mount()
    local entered
    local function open(box, at)
        if box.content.mount then
            box.content:mount(at)
            box.content.on_unmount = function()
                self:unmount()
            end
            table.insert(self.popups, box.content)
            entered = entered or box.content.opts.enter and box.content.winid
            return
        end
        local down = box.opts.dir == "col"
        local whole, start = down and at.height or at.width, down and at.row or at.col
        local grow, taken = 0, 0
        for _, child in ipairs(box.content) do
            grow = grow + (child.opts.grow or 0)
            taken = taken + (child.opts.size and cells(child.opts.size, whole) or 0)
        end
        local left = whole - taken
        for i, child in ipairs(box.content) do
            local size = child.opts.size and cells(child.opts.size, whole)
                or math.floor((whole - taken) * (child.opts.grow or 0) / math.max(grow, 0.01) + 0.5)
            if not child.opts.size then
                -- The last takes what rounding left.
                size = i == #box.content and left or math.min(size, left)
                left = left - size
            end
            open(child, {
                row = down and start or at.row,
                col = down and at.col or start,
                width = down and at.width or size,
                height = down and size or at.height,
            })
            start = start + size
        end
    end
    open(self.box, place(self.opts.position, self.opts.size, 0))
    if entered then
        api.nvim_set_current_win(entered)
    end
end

---Closes them all; so does closing any of them.
function Layout:unmount()
    local popups = self.popups
    self.popups = {}
    for _, popup in ipairs(popups) do
        popup.on_unmount = nil
        popup:unmount()
    end
end

return {
    ["nui.popup"] = Popup,
    ["nui.menu"] = Menu,
    ["nui.layout"] = Layout,
    -- Events go by their own names.
    ["nui.utils.autocmd"] = {
        event = setmetatable({}, {
            __index = function(_, name)
                return name
            end,
        }),
    },
}
