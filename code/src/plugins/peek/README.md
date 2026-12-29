# Peek

Where the symbol under the cursor is defined, implemented or used, in a window
over the text. It is the file itself: edit it, save it, or peek further from
inside it (the windows stack).

## Using it

| Key           | Shows                                 |
| ------------- | ------------------------------------- |
| `<Leader>lpd` | the definition                        |
| `<Leader>lpt` | the definition of its type            |
| `<Leader>lpi` | its implementation                    |
| `<Leader>lpD` | its declaration                       |
| `<Leader>lpr` | its references                        |
| `<Leader>lpQ` | (closes every one of these windows)   |

In the window, `q` closes it and `<CR>` shows the file in the window below
instead, at the cursor (`<C-o>` comes back). These two are the buffer's only
while the cursor is in the window; what they did before is back outside.

When there are several places, they are listed first (`vim.ui.select`), each
with a preview.

A file opened only for this is closed with the window, unless you changed it.

The keys are Abstract's.

- `:AbstractPeek definition | type_definition | implementation | declaration |
  references | close`; `require("peek")` has a function for each
- From Rust: `wp_peek::peek(Kind::Definition)`, `wp_peek::close_all()`, and
  `wp_peek::open(buf, row, col)` for any place

## Options

`wp_peek::setup(Config)`, or from Lua, over the current ones:

```lua
require("peek").setup({
  width = 80,          -- of the text, when there is room
  height = 15,
  close_key = "q",     -- in the window; "" for none
  open_key = "<CR>",   -- show it in the window below instead
})
```

## Inside

| File        | What                                             |
| ----------- | ------------------------------------------------ |
| `lsp.rs`    | asking the servers, the list of several places   |
| `window.rs` | the windows, their keys, and closing them        |
