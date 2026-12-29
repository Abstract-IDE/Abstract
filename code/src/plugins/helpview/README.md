# Helpview

Help pages (`:help`) that are easier to read:

- tags, links, options, keys, arguments and code each on a background of
  their own colour, without the `*`, `|` and `` ` `` around them
- a line across the window above chapters and sections, their titles in bold
- code blocks on a background, with their language, and the key that runs
  them where Neovim has one (`g==`, for Lua and Vimscript)
- notes, warnings and deprecations in the diagnostics' colours
- an icon in place of a URL's `https://`

Everything Neovim does in a help page (`<C-]>`, `gO`, `]]`, `g==`) works as
before. A help file being written is left alone: only `:help`'s windows are
styled.

## Using it

- `:AbstractHelpview [toggle | enable | disable]`; `require("helpview")` has a
  function for each. From Rust, `wp_helpview::set_enabled(on)`.

## Options

`wp_helpview::setup(Config)`, or from Lua, over the current ones:

```lua
require("helpview").setup({
  rule = "─",        -- drawn across the window; "" for as written
  code_label = true, -- the language of a code block, and how to run it
  short_urls = true, -- an icon in place of https://
})
```

Highlight groups, in the colorscheme's colours unless it defines them:
`AbstractHelpview` and `Tag`, `Link`, `Option`, `Code`, `Argument`, `Key`,
`Note`, `Warning`, `Deprecated`, `Url`, `UrlIcon`, `Chapter`, `Section`,
`Rule`, `CodeBlock`, `Label`, `Modeline`.

## How it works

The page is read when it is first drawn, and again only if it changes. The
lines in sight are marked while Neovim redraws, for that redraw only, so the
buffer isn't touched. The markup that is hidden leaves a blank behind: columns
stay where the page lined them up. Hiding is up to `'conceallevel'` and
`'concealcursor'`, which Neovim sets in help windows.

## Layout of the code

| File        | What                                                         |
| ----------- | ------------------------------------------------------------ |
| `parse.rs`  | a page's markup (no Neovim)                                  |
| `draw.rs`   | styling it, and the highlight groups                         |
| `config.rs` | `Config`                                                     |
| `setup.rs`  | `:AbstractHelpview`, `require("helpview")`                   |
