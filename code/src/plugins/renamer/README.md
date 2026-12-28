# Renamer

Renames the symbol under the cursor everywhere it is used, through the
language server. The prompt opens beside the symbol, holding its name, with
every place it is used in the buffer highlighted.

## Using it

| Key           | Mode   | Does                              |
| ------------- | ------ | --------------------------------- |
| `<Leader>lR`  | normal | rename the symbol under the cursor |

The key is Abstract's. In the prompt, `<CR>` renames. It is edited the Vim way,
like every prompt of Abstract's: it starts in insert mode, `<Esc>` goes to
normal mode (`0`, `$`, `b`, `e`, `u`, `<C-r>`…), and `<Esc>` or `q` there
cancels. An empty or unchanged name does nothing.

- `:AbstractRename [name]` — to `name`, or asks when left out
- `require("renamer").rename(name?)` — the same

From Rust: `wp_renamer::rename()` and `wp_renamer::rename_to(name)`.

## Options

`wp_renamer::setup(Config)`, or from Lua, over the current ones:

```lua
require("renamer").setup({
  title = "Rename",   -- the prompt's title
  min_width = 15,     -- the prompt fits the name, within these
  max_width = 45,
  highlight = true,   -- where the symbol is used, while asking
  quickfix = true,    -- list what changed in the quickfix list
})
```

Highlight groups: `LspReferenceTarget` (the symbol) and `LspReferenceText`
(its other uses), Neovim's own.

## How it works

- **Which server**: those attached that rename are asked in turn whether they
  can here (`prepareRename`); the first that can does all of it. A second
  server's edit would be for text the first has already changed.
- **What it renames** is what the server says (`prepareRename`'s range or
  placeholder), else the word under the cursor.
- **Applying** is Neovim's `vim.lsp.util.apply_workspace_edit`, which also
  renames files when the server asks (a Rust module, say). If the buffer was
  edited after the rename started, nothing is applied: the edit would be for
  the text as it was.
- **Files are changed, not saved**: the changes are in their buffers, and `u`
  undoes them in each. The notification says how many; `:wa` saves them all.
  A file the server renames is the exception: that happens on disk at once,
  so save what refers to it.
- **The quickfix list** gets every place, where it is after the rename. It
  isn't opened (`:copen`); `:colder` brings the list before it back.

## Layout of the code

| File        | What                                                          |
| ----------- | ------------------------------------------------------------- |
| `rename.rs` | the requests, the prompt, the highlights, applying            |
| `edits.rs`  | reading a `WorkspaceEdit`; where each edit ends up            |
| `config.rs` | `Config`                                                      |
| `setup.rs`  | `:AbstractRename`, `require("renamer")`                       |
| `lib.rs`    | the modules and re-exports                                    |
