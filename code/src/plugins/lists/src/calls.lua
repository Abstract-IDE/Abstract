-- Who calls what the cursor of `win` is on (`incoming`), or what that calls:
-- `done` gets a list of places. One request leads to the next, for each
-- client.
local PREPARE = "textDocument/prepareCallHierarchy"

return function(win, incoming, done)
    local buf = vim.api.nvim_win_get_buf(win)
    local method = incoming and "callHierarchy/incomingCalls" or "callHierarchy/outgoingCalls"
    local clients = vim.lsp.get_clients({ bufnr = buf, method = PREPARE })
    local out, left = {}, #clients
    local function finish()
        left = left - 1
        if left <= 0 then
            vim.schedule(function()
                done(out)
            end)
        end
    end
    if left == 0 then
        return finish()
    end
    for _, client in ipairs(clients) do
        local encoding = client.offset_encoding
        local function answer(_, calls)
            for _, call in ipairs(type(calls) == "table" and calls or {}) do
                local at = call.from or call.to
                -- Where it is called; of what this calls, where that is.
                for _, r in ipairs(incoming and call.fromRanges or { at.selectionRange }) do
                    out[#out + 1] = {
                        name = at.name,
                        kind = at.kind,
                        file = vim.uri_to_fname(at.uri),
                        row = r.start.line + 1,
                        col = r.start.character,
                        end_row = r["end"].line + 1,
                        end_col = r["end"].character,
                        encoding = encoding,
                    }
                end
            end
            finish()
        end
        local asked = client:request(PREPARE, vim.lsp.util.make_position_params(win, encoding), function(_, items)
            local item = type(items) == "table" and items[1]
            if not item or not client:request(method, { item = item }, answer, buf) then
                finish()
            end
        end, buf)
        if not asked then
            finish()
        end
    end
end
