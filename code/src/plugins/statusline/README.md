# Statusline

Abstract's status line, in Rust (a port of abstract-line):

```
 N  c/s/n/e/s/p/registry.rs  rust  4.65K  rust-rewrite      rust-analyzer      ℓ=13%(106) ℂ59
 └ mode, file, size, venv, git, grapple   └ diagnostics, servers   └ search, position
```

- **Left**: the mode (in its own colour), the file's icon and path (relative
  to the working directory or `~`, directories shortened to their first
  letter), a lock for read-only and a mark for modified buffers, the file's
  size, the Python virtualenv (`$VIRTUAL_ENV`), the git branch with
  added / changed / removed counts (from gitsigns), grapple's tag.
- **Middle**: diagnostic counts and the language servers attached (minus
  `hidden_clients`).
- **Right**: `searchcount()` while a search is highlighted, and the cursor's
  line (as a percentage and the line count) and column.

It is `'statusline'` = `%!v:lua.require'statusline'.render()`: Neovim asks for
it on (almost) every redraw. The window it is for is read through the C API;
what only Lua has (language servers, diagnostics, grapple) is cached per
buffer and dropped when it changes (`LspAttach`, `LspDetach`,
`DiagnosticChanged`, grapple's events, `DirChanged`).

## Floats it ignores

With the global status line (`laststatus=3`), the line describes the window
with the cursor. A float listed in `ignored_floats` doesn't take it over:
while one has the cursor, the line keeps showing the window that was in use,
in the mode it was in. A float is matched by its buffer:

```lua
ignored_floats = {
    { filetype = "seek" },       -- a picker's prompt
    { buftype = "terminal" },    -- terminals have no filetype of their own
}
```

From Rust: `WindowKind::Filetype("seek".into())`, `WindowKind::Buftype(Buftype::Terminal)`.
Abstract lists Seek's prompt (`wp_seek::FILETYPE`).

## Configuration

```lua
require("statusline").setup({
    -- Filetypes that show just the file name (%f).
    exclude_filetypes = { "NvimTree", "Outline", "TelescopePrompt", "Trouble",
        "dashboard", "lir", "neogitstatus", "packer", "spectre_panel", "startify", "toggleterm" },
    hide_filetypes = { "alpha" },     -- a blank line in the editor's background
    hidden_clients = { "null-ls" },   -- language servers not listed
    ignored_floats = {},              -- see above
})
```

`setup()` applies the table over the current options. From Rust,
`wp_statusline::setup(Config)`.

## Highlights

Defined by the plugin on the `StatusLine` background (and again after a
colorscheme change); override them with `:highlight` after that:

`Abstractline` (plain text), `AbstractlineMode`, `AbstractlineModeNormal`,
`AbstractlineModeInsert`, `AbstractlineModeReplace`, `AbstractlineModeVisual`,
`AbstractlineModeOther`, `AbstractlineFilename`, `AbstractlineFilemodify`,
`AbstractlineFilesize`, `AbstractlineVirtualEnv`, `AbstractlineGit`,
`AbstractlineGitAdded`, `AbstractlineGitChanged`, `AbstractlineGitRemoved`,
`AbstractlineLSPDiag{Error,Warn,Info,Hint}`, `AbstractlineLsprovidername`,
`AbstractlineSearch`, `AbstractlineHidden`.
