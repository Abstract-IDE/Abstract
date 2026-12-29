# Colorizer

Colours written in a text, shown in their own colour:

| What                                   | Where                                  |
| -------------------------------------- | -------------------------------------- |
| `#RGB` `#RGBA` `#RRGGBB` `#RRGGBBAA`   | everywhere (`#123`, only digits, not in prose: it is an issue there) |
| `0xAARRGGBB`                           | everywhere                             |
| `rgb()` `hsl()` `hwb()` `oklch()`      | everywhere, as CSS writes them         |
| names, `tomato`                        | in `name_filetypes`                    |

A transparent one is shown as it looks on the editor's background.

Neovim draws colours too, where a language server finds them (Tailwind's
classes, say). Those stay; where both find one, this one shows, as it follows
the text at once. Turning the plugin off turns off both.

## Using it

- `:AbstractColorizer [toggle | enable | disable]`; `require("colorizer")` has
  a function for each. From Rust, `wp_colorizer::set_enabled(on)`.

## Options

`wp_colorizer::setup(Config)`, or from Lua, over the current ones:

```lua
require("colorizer").setup({
  style = "background",   -- or "foreground"
  hex = true,             -- #RGB #RGBA #RRGGBB #RRGGBBAA
  argb = true,            -- 0xAARRGGBB
  functions = true,       -- rgb() hsl() hwb() oklch()
  name_filetypes = { "css", "less", "sass", "scss" },  -- where names are colours
  ignore_filetypes = {},
})
```

## How it works

Nothing is kept in the buffer. While Neovim redraws, the lines it draws are
searched and marked for that redraw only, so it is always current and costs
nothing off screen; of a very long line, only the part in sight is searched.
A highlight group can't be defined during a redraw: a colour seen for the
first time gets its group right after, and shows on the next one.

## Layout of the code

| File        | What                                                         |
| ----------- | ------------------------------------------------------------ |
| `parse.rs`  | the colours in a line (no Neovim)                            |
| `names.rs`  | those CSS has names for                                      |
| `draw.rs`   | showing them                                                 |
| `config.rs` | `Config`                                                     |
| `setup.rs`  | `:AbstractColorizer`, `require("colorizer")`                 |
