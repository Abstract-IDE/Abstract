# Tabline

The tabs, and the files in the current one, along the top once there is more
than one tab (`'showtabline'`):

```
2/3  api   main.rs[1+]   Review                          lib.rs  session/lib.rs
└ which tab, the tabs                                     └ the files in this one
```

- A tab is called by the name given to it, else by the one a plugin gave it
  (the tab variable `name_var`; the explorer's review), else by the file it
  shows, with how many more windows it has. While the cursor is in a float or
  a sidebar, that is the file it was in.
- Files with the same name get as many directories as tell them apart.
- When it gets tight, files are left out first, then the tabs farthest from
  the current one (`‹`, `›`).
- A click goes to a tab, or to a file's window.

Names given to tabs are saved in sessions, by any that save `globals`
(Abstract's do).

## Using it

- `:AbstractTabRename [name]`, `require("tabline").rename(name)`; from Rust,
  `wp_tabline::rename(Some(name))`. Without a name it asks for one; an empty
  answer takes the name back.

## Options

`wp_tabline::setup(Config)`, or from Lua, over the current ones:

```lua
require("tabline").setup({
  ignore_filetypes = {},            -- windows that are no file: a sidebar
  name_var = "abstract_tab_name",   -- the tab variable a tab is named by
  max_name = 40,                    -- longer names are cut
})
```

Highlight groups: Neovim's `TabLine`, `TabLineSel` and `TabLineFill`, and
`TabLineCurrentWin` for the current file (`Title`, unless the colorscheme has
it).

## Layout of the code

| File        | What                                                       |
| ----------- | ---------------------------------------------------------- |
| `line.rs`   | names that can be told apart, what fits (no Neovim)        |
| `render.rs` | reading the tabs and windows                               |
| `names.rs`  | names given to tabs, and keeping them in sessions          |
| `config.rs` | `Config`                                                   |
| `setup.rs`  | `'tabline'`, `:AbstractTabRename`, `require("tabline")`    |
