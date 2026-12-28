# Session

What was open in a directory — files, windows, tabs, the cursor in each —
saved when Neovim quits, and loaded again when asked. One session per
directory.

## Using it

`:AbstractSession [what]`, or `require("session").what()`; from Rust,
`wp_session::…`:

| `what`        | Rust          | What                                              |
| ------------- | ------------- | ------------------------------------------------- |
| `pick`        | `pick`        | choose one to load, the last saved first (the default) |
| `here`        | `load_here`   | load the current directory's                      |
| `last`        | `load_last`   | load the one saved last                           |
| `save`        | `save`        | save the current directory's                      |
| `delete`      | `delete`      | choose ones to delete                             |
| `delete_here` | `delete_here` | delete the current directory's                    |
| `actions`     | `actions`     | choose one of these                               |

Loading asks about unsaved changes, saves the session it leaves, and closes
the files open now. Running terminals are kept.

Sessions whose directory isn't there aren't listed, but are kept.

## Options

`wp_session::setup(Config)`, or from Lua, over the current ones:

```lua
require("session").setup({
  dir = vim.fn.stdpath("data") .. "/.cache/sessions",
  autosave = true,  -- when quitting, and before loading another
  ignore_filetypes = { "gitcommit", "gitrebase" },
  options = { "buffers", "curdir", "folds", "globals", "help", "tabpages", "winsize" },
})
```

`options` is 'sessionoptions' while saving; yours is left alone. With no file
open, quitting doesn't save: the session there stays as it was.

## Layout of the code

| File         | What                                                     |
| ------------ | -------------------------------------------------------- |
| `files.rs`   | the session files, their names and order (no Neovim)     |
| `session.rs` | saving, loading, deleting and choosing                   |
| `config.rs`  | `Config`                                                 |
| `setup.rs`   | `:AbstractSession`, `VimLeavePre`, `require("session")`  |
