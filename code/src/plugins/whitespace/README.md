# Whitespace

Shows spaces, tabs, no-break spaces and line ends — by default only inside
the visual selection, the way VS Code does. Select some lines and you see what
they are indented with and what trails them; leave visual mode and the text
is plain again.

Nothing is written to the buffer and `list` / `listchars` are not touched: a
decoration provider lays the glyphs over the text while Neovim redraws, so
they follow the selection as it moves and cost nothing off screen. It runs on
every redraw, so it calls Neovim through neovim-rs (the C API), not through
Lua.

Inspired by mcauley-penney/visual-whitespace.nvim. Replaces
abstract-plugs.nvim's `whitespace` module.

## What is drawn

| Whitespace                     | Glyph field | Default |
| ------------------------------ | ----------- | ------- |
| a space between words          | `space`     | `·`     |
| a space before the line's text | `lead`      | `‹`     |
| a space after the line's text  | `trail`     | `›`     |
| a tab                          | `tab`       | `↦`     |
| a no-break space               | `nbsp`      | the no-break space itself |
| the line end, `fileformat=unix` | `eol_unix` | `↲`     |
| the line end, `fileformat=dos`  | `eol_dos`  | `↙`     |
| the line end, `fileformat=mac`  | `eol_mac`  | `←`     |

- A line holding only spaces is all leading spaces.
- Only the **current window** is drawn.
- In the visual modes (`v`, `V`, `<C-v>`) only the selection is drawn, and the
  line end only where the selection reaches it. In any other mode listed in
  `modes`, every line of the window is.
- Buffers whose `filetype` is in `ignore_filetypes` or `buftype` in
  `ignore_buftypes`, and `binary` buffers, are never drawn.

## Using it

It is on once set up.

- `:AbstractWhiteSpace toggle | enable | disable` — turns it on or off, and
  says which in a notification

```lua
require("whitespace").toggle()
require("whitespace").enable()
require("whitespace").disable()
require("whitespace").state("toggle")  -- "toggle" | "enable" | "disable" (abstract-plugs' form)
```

From Rust: `wp_whitespace::set_enabled(Switch::On | Switch::Off | Switch::Toggle)`
and `wp_whitespace::config()` (the config in use).

Abstract binds no key to it.

## Configuration

```lua
require("whitespace").setup({
    modes = { "v", "V", "\22" },   -- modes (as mode() reports them) that show whitespace; visual ones: the selection only
    glyphs = {
        space = "·",               -- a space between words
        tab = "↦",                 -- a tab
        nbsp = "\194\160",         -- a no-break space (drawn as itself)
        lead = "‹",                -- a space before the line's text
        trail = "›",               -- a space after the line's text
        eol_unix = "↲",            -- line end, fileformat=unix
        eol_dos = "↙",             -- line end, fileformat=dos
        eol_mac = "←",             -- line end, fileformat=mac
    },
    ignore_filetypes = { "help", "markdown" }, -- never drawn in these
    ignore_buftypes = { "terminal", "prompt" },
})
```

`"\22"` is `<C-v>` (blockwise visual). To see whitespace in normal mode too,
on every line of the current window, add `"n"`:
`modes = { "n", "v", "V", "\22" }`.

`setup()` applies the table over the current options: fields you give
replace, the rest stay (each glyph on its own; a list replaces the whole
list). Lists may also be written as sets: `{ v = true, V = true }`. Whether
it is on or off is kept. From Rust, `wp_whitespace::setup(Config)` takes the
whole config (`Config { modes, glyphs: Glyphs { .. }, ignore_filetypes,
ignore_buftypes }`); Abstract passes `Default::default()`, and
`require("whitespace").setup{}` adds yours on top.

## Highlight

The glyphs are drawn with `AbstractWhitespace`, linked to `Whitespace` by
default (`default = true`, so yours wins) and linked again after a
`ColorScheme`. They combine with the highlight of the text under them.

## Layout of the code

| File        | What                                                             |
| ----------- | ---------------------------------------------------------------- |
| `lib.rs`    | setup, `:AbstractWhiteSpace`, `require("whitespace")`, the decoration provider and the selection |
| `marks.rs`  | which glyph goes where on one line (pure Rust, tested)           |
| `config.rs` | options                                                          |
