return function(data, repo)
    vim.g.ABSTRACT_DATA = data
    vim.g.ABSTRACT_ROOT = repo

    -- The library calls Neovim's C functions directly, and their signatures
    -- change between minor versions: on another one Neovim would segfault
    -- without a word. Keep in step with nvim-oxi's feature in code/Cargo.toml.
    if vim.fn.has("nvim-0.13") == 0 or vim.fn.has("nvim-0.14") == 1 then
        vim.notify(
            "[Abstract] Not loaded: built for Neovim 0.13, this is " .. tostring(vim.version()),
            vim.log.levels.ERROR
        )
        return
    end

    local code = repo .. "/code"
    -- local profile = "debug"
    local profile = "release"
    local lib_ext = vim.fn.has("mac") == 1 and "dylib" or "so"
    local lib_path = code .. "/target/" .. profile .. "/libabstract." .. lib_ext

    if vim.fn.filereadable(lib_path) == 0 then
        vim.notify("[Abstract] Building (" .. profile .. ")...", vim.log.levels.INFO)
        local cmd = profile == "release" and "cargo build --release" or "cargo build"
        local result = vim.fn.system("cd " .. code .. " && " .. cmd .. " 2>&1")
        if vim.v.shell_error ~= 0 then
            vim.notify("[Abstract] Build failed:\n" .. result, vim.log.levels.ERROR)
            return
        end
    end

    package.cpath = package.cpath .. ";" .. code .. "/target/" .. profile .. "/?." .. lib_ext
    require("libabstract")
end
