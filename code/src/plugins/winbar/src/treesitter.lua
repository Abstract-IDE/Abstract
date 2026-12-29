-- What a syntax tree defines around a place. `kind(type)` tells whether a
-- node of that type defines something.
local ts = vim.treesitter

local function text(node, buf)
    return (ts.get_node_text(node, buf):gsub("%s+", " "))
end

-- The name of what `node` defines, and the node that has it.
local function name(node, buf)
    local trait, type = node:field("trait")[1], node:field("type")[1]
    if trait and type then
        return text(trait, buf) .. " for " .. text(type, buf), type
    end
    local named = node:field("name")[1]
    if not named then
        -- C: `int *name(..)` has it inside declarators.
        local inner = node:field("declarator")[1]
        while inner do
            named, inner = inner, inner:field("declarator")[1]
        end
    end
    -- Rust's `impl Type`.
    named = named or node:type() == "impl_item" and type
    if named then
        return text(named, buf), named
    end
end

local function symbol(node, buf, kind)
    if not kind(node:type()) then
        return
    end
    local title, named = name(node, buf)
    if not title or title == "" then
        return
    end
    local sr, sc, er, ec = node:range()
    local nr, nc = named:range()
    return { name = title, type = node:type(), sr = sr, sc = sc, er = er, ec = ec, nr = nr, nc = nc }
end

-- The symbols around a place, from the outermost, and their nodes.
local function around(buf, row, col, kind)
    local parser = ts.get_parser(buf, nil, { error = false })
    if not parser then
        return {}, {}
    end
    parser:parse()
    local symbols, nodes = {}, {}
    local node = ts.get_node({ bufnr = buf, pos = { row, col }, ignore_injections = true })
    while node do
        local found = symbol(node, buf, kind)
        if found then
            table.insert(symbols, 1, found)
            table.insert(nodes, 1, node)
        end
        node = node:parent()
    end
    return symbols, nodes
end

-- The symbols right inside a node; `deep`: and those in them.
local function inside(node, buf, kind, out, deep)
    for child in node:iter_children() do
        local found = child:named() and symbol(child, buf, kind)
        if found then
            out[#out + 1] = found
        end
        if child:named() and (deep or not found) then
            inside(child, buf, kind, out, deep)
        end
    end
    return out
end

return {
    all = function(buf, kind)
        local parser = ts.get_parser(buf, nil, { error = false })
        local tree = parser and parser:parse()[1]
        return tree and inside(tree:root(), buf, kind, {}, true) or {}
    end,
    around = function(buf, row, col, kind)
        return (around(buf, row, col, kind))
    end,
    -- Those beside the symbol of `depth` (1: the outermost).
    beside = function(buf, row, col, kind, depth)
        local _, nodes = around(buf, row, col, kind)
        if not nodes[depth] then
            return {}
        end
        return inside(nodes[depth - 1] or nodes[1]:tree():root(), buf, kind, {})
    end,
}
