# Lists

Places in the code, in lists: diagnostics, symbols, what the language server
knows about the word under the cursor, the quickfix and location lists. As you
move through one, the place shows over the window it would open in, without
loading the file.

```
 Diagnostics  E 2  W 1
  setup.rs src 3
 ├╴E cannot find value `x`  rustc(E0425)  12:5
 ├╴E mismatched types  rustc(E0308)  30:9
 ╰╴W unused variable: `y`  rustc  8:9
```

- **Diagnostics**, of the project or of the current buffer: the worst first.
  The list closes when all are solved.
- **Symbols** of the current buffer (the language server's, or else the syntax
  tree's), on the right; it goes along with the cursor.
- **LSP**: definitions, references, implementations, type definitions,
  declarations and calls, both ways, of what the cursor is on. On the right
  too; asked again when the cursor rests somewhere else.
- **Quickfix** and **location list**, by file.

Neovim's own quickfix and location list windows show the places too, are only
as high as their list needs, and have more keys; `?` lists them, in every list.

## Using it

- `:AbstractLists diagnostics | buffer_diagnostics | symbols | lsp | quickfix |
  location | close`; again, it closes
- `require("lists")` has a function for each. From Rust,
  `wp_lists::toggle(List::Symbols)`, `open`, `close`

In a list:

| Key                       | What it does                                  |
| ------------------------- | --------------------------------------------- |
| `<CR>`, `o`               | go there; and close the list                  |
| `<C-s>`, `<C-v>`, `<C-t>` | in a split, a vertical split, a tab           |
| `}`, `{`                  | next, previous item                           |
| `p`, `P`                  | preview; while moving, or not                 |
| `<C-f>`, `<C-b>`          | scroll the preview                            |
| `s`, `gb`                 | only errors, warnings, …; only this file's    |
| `za`, `zo`, `zc`, `zM`, … | open and close, as folds                      |
| `r`, `R`                  | refresh; keep it up to date, or not           |
| `<Esc>`, `q`, `?`         | back to the file; close; the keys             |

In the quickfix window:

| Key                       | What it does                                  |
| ------------------------- | --------------------------------------------- |
| `<CR>`                    | go there                                      |
| `o`, `O`                  | and close the list; `o` where it is open already |
| `<C-s>`, `<C-v>`, `<C-t>` | in a split, a vertical split, a tab           |
| `t`, `T`                  | in a new tab; and stay                        |
| `<C-n>`, `<C-p>`          | next, previous file                           |
| `<Tab>`, `<S-Tab>`, `z<Tab>` | mark and go down, up; unmark all           |
| `zn`, `zN`                | a new list of the marked; of the others       |
| `zf`                      | find an entry by typing                       |
| `<`, `>`                  | the list before, after                        |
| `p`, `P`, `<C-f>`, `<C-b>` | as above                                     |
| `q`, `?`                  | close; the keys                               |

## Options

`wp_lists::setup(Config)`, or from Lua, over the current ones:

```lua
require("lists").setup({
  height = 10,              -- of the lists at the bottom
  width = 40,               -- of those on the right
  preview = true,           -- show the place the cursor is on
  symbol_kinds = { "Class", "Function", .. },  -- LSP's names
  quickfix = true,          -- the keys and the preview in its window too
  quickfix_height = 10,     -- at most; fewer items take less. 0: as it is
})
```

The icons of the severities are the signs' (`vim.diagnostic.config()`); the
filetype is `abstract_lists`.

## Inside

| File                   | What                                              |
| ---------------------- | ------------------------------------------------- |
| `tree.rs`              | things in things, folded, as rows (no Neovim)     |
| `sources.rs`           | what is in each list                              |
| `calls.rs`, `calls.lua` | the calls of a function                          |
| `stack.rs`             | reading and changing the quickfix lists           |
| `view.rs`              | the windows of the lists and their keys           |
| `quickfix.rs`          | Neovim's quickfix window                          |
| `preview.rs`           | the place shown over its window                   |
| `place.rs`             | a place, and going there                          |

The preview is a copy of the text with its colours: no buffer is loaded, no
autocommand runs and no language server attaches while you look around.
