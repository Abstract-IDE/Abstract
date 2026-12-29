-- The language servers and the files: they are asked before a file is
-- created, renamed or deleted (their edits come back: other files' imports),
-- and told after.
local TIMEOUT_MS = 1000

local function wanted(client, method, item)
    local where = vim.tbl_get(client, "server_capabilities", "workspace", "fileOperations", method)
    for _, filter in ipairs(type(where) == "table" and where.filters or {}) do
        local pattern = filter.pattern
        local kind = pattern.matches
        if
            (filter.scheme == nil or filter.scheme == "file")
            and (kind == nil or kind == (item.dir and "folder" or "file"))
        then
            local ignore_case = pattern.options and pattern.options.ignoreCase
            local glob = ignore_case and pattern.glob:lower() or pattern.glob
            local ok, matcher = pcall(vim.glob.to_lpeg, glob)
            if ok and matcher:match(ignore_case and item.path:lower() or item.path) then
                return true
            end
        end
    end
    return false
end

local function tell(when, items)
    for _, client in ipairs(vim.lsp.get_clients()) do
        for _, kind in ipairs({ "Create", "Rename", "Delete" }) do
            local files = {}
            for _, item in ipairs(items) do
                if item.kind == kind and wanted(client, when .. kind, item) then
                    local uri = vim.uri_from_fname(item.path)
                    files[#files + 1] = item.to and { oldUri = uri, newUri = vim.uri_from_fname(item.to) }
                        or { uri = uri }
                end
            end
            local method = ("workspace/%s%sFiles"):format(when, kind)
            if #files > 0 and when == "did" then
                client:notify(method, { files = files })
            elseif #files > 0 then
                local answer = client:request_sync(method, { files = files }, TIMEOUT_MS)
                if answer and type(answer.result) == "table" then
                    vim.lsp.util.apply_workspace_edit(answer.result, client.offset_encoding)
                end
            end
        end
    end
end

return {
    tell = tell,
    announce = function()
        vim.lsp.config("*", {
            capabilities = {
                workspace = {
                    fileOperations = {
                        willCreate = true,
                        didCreate = true,
                        willRename = true,
                        didRename = true,
                        willDelete = true,
                        didDelete = true,
                    },
                },
            },
        })
    end,
}
