# Winbar

Along the top of each window: the file it shows, and the symbols the cursor
is in.

```
  setup.rs ●  >  ƒ try_setup
```

- The symbols are the language server's; without one, what the syntax tree
  defines there (functions, classes, modules: not every `if`). In Markdown,
  they are the headings.
- When the window is too narrow, the outer symbols go first.
- A window that has a `'winbar'` of its own keeps it. Floats, sidebars and
  help have none; a terminal's says its title.

## Using it

A click opens a menu: on a symbol, of those beside it; on the file, of those
in its directory. In a symbol's menu, `l` goes to the symbols inside one and
`h` back out; a click on one with a `›` goes in too, on another it goes there.
`<CR>` goes there, `<C-o>` comes back.

- `:AbstractWinbar [toggle | enable | disable | pick]`; `pick` opens the menu
  of the innermost symbol, without the mouse
- `require("winbar")` has a function for each, and `.is_enabled()`. From Rust,
  `wp_winbar::set_enabled(on)`, `wp_winbar::pick()`
- For other plugins: `wp_winbar::symbols(buf)`; `User AbstractSymbolsChanged`
  fires when they are others

## Options

`wp_winbar::setup(Config)`, or from Lua, over the current ones:

```lua
require("winbar").setup({
  symbols = true,           -- false: the file only
  separator = ">",
  ignore_filetypes = {},    -- windows without a bar
})
```

Highlight groups: `AbstractWinbarFile`, `AbstractWinbarModified`,
`AbstractWinbarSeparator`; the rest is `WinBar` and the usual syntax groups.

## Inside

| File             | What                                                    |
| ---------------- | ------------------------------------------------------- |
| `symbols.rs`     | the tree of symbols, where the cursor is in it (no Neovim) |
| `line.rs`        | the bar's text, and what of it fits (no Neovim)         |
| `kinds.rs`       | what a symbol is, its icon and colour                   |
| `source.rs`      | the symbols: asking the server, Markdown's headings     |
| `treesitter.rs`, `treesitter.lua` | the symbols of the syntax tree         |
| `bar.rs`         | the windows' bars, and when they change                 |
| `menu.rs`        | the menus                                               |

A bar is worked out when something it says changes and set as the window's
`'winbar'`: Neovim draws it without asking.
